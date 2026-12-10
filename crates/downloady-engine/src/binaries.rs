//! yt-dlp, ffmpeg, ffprobe et Deno dans `userData\bin` (ex-`BinaryManager.ts`).
//!
//! Règle d'or : un binaire neuf est téléchargé, vérifié (SHA-256 publié),
//! exécuté une fois À CÔTÉ, puis seulement mis en place. yt-dlp n'est remplacé
//! que quand aucun processus ne l'utilise (bundle PyInstaller lu à la volée).

use crate::http::{self, describe_fs_error, download_file, fetch_text, parse_sha256, sha256_file, DownloadError, DownloadOptions};
use crate::process::{run_to_end, ProcessRunner, SpawnSpec};
use downloady_core::{BinPhase, BinProgress, BinaryName, BinaryStatus, YtdlpChannel};
use downloady_store::Logger;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MIN_YTDLP_BYTES: u64 = 1024 * 1024;
const MIN_FFMPEG_ZIP_BYTES: u64 = 20 * 1024 * 1024;
const MIN_DENO_ZIP_BYTES: u64 = 5 * 1024 * 1024;
const FIRST_RUN_TIMEOUT: Duration = Duration::from_secs(90);
const VERSION_TIMEOUT: Duration = Duration::from_secs(30);
const SWAP_ATTEMPTS: u32 = 6;

fn ytdlp_release_url(channel: YtdlpChannel) -> &'static str {
    match channel {
        YtdlpChannel::Stable => "https://github.com/yt-dlp/yt-dlp/releases/latest/download",
        YtdlpChannel::Nightly => "https://github.com/yt-dlp/yt-dlp-nightly-builds/releases/latest/download",
    }
}
const YTDLP_ASSET: &str = "yt-dlp.exe";
const FFMPEG_BASE: &str = "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest";
const FFMPEG_ARCHIVE: &str = "ffmpeg-master-latest-win64-gpl.zip";
const DENO_BASE: &str = "https://github.com/denoland/deno/releases/latest/download";
const DENO_ARCHIVE: &str = "deno-x86_64-pc-windows-msvc.zip";

#[derive(Debug, Clone)]
struct Staged {
    path: PathBuf,
    version: String,
    sha256: String,
}

#[derive(Default)]
struct State {
    ytdlp_users: u32,
    staged: Option<Staged>,
    versions: HashMap<PathBuf, (String, String)>,
}

pub type ProgressSink = Arc<dyn Fn(BinProgress) + Send + Sync>;

pub struct BinaryManager {
    dir: PathBuf,
    runner: Arc<dyn ProcessRunner>,
    logger: Arc<Logger>,
    client: reqwest::Client,
    state: Arc<Mutex<State>>,
    ensure_lock: tokio::sync::Mutex<()>,
    update_lock: tokio::sync::Mutex<()>,
    deno_lock: tokio::sync::Mutex<()>,
    sink: Mutex<Option<ProgressSink>>,
}

/// Bail sur yt-dlp : tant qu'il en existe un, le fichier ne change pas.
pub struct YtdlpLease {
    state: Arc<Mutex<State>>,
    exe: PathBuf,
    logger: Arc<Logger>,
}

impl Drop for YtdlpLease {
    fn drop(&mut self) {
        let staged = {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            s.ytdlp_users = s.ytdlp_users.saturating_sub(1);
            if s.ytdlp_users > 0 {
                return;
            }
            s.staged.clone()
        };
        if staged.is_some() {
            let state = self.state.clone();
            let exe = self.exe.clone();
            let logger = self.logger.clone();
            let job = move || {
                if let Err(e) = commit_staged_blocking(&state, &exe) {
                    logger.warn("binaires", &format!("mise en place de yt-dlp impossible : {e}"));
                }
            };
            match tokio::runtime::Handle::try_current() {
                Ok(h) => {
                    h.spawn_blocking(job);
                }
                Err(_) => job(),
            }
        }
    }
}

/// Remplacement synchrone : l'ancien exe est écarté en `.old-<ms>`.
fn swap_ytdlp(src: &Path, dest: &Path) -> std::io::Result<()> {
    let aside = PathBuf::from(format!("{}.old-{}", dest.display(), downloady_core::now_ms()));
    let had_old = dest.exists();
    if had_old {
        std::fs::rename(dest, &aside)?;
    }
    if let Err(e) = std::fs::rename(src, dest) {
        if had_old {
            let _ = std::fs::rename(&aside, dest);
        }
        return Err(e);
    }
    if had_old {
        let _ = std::fs::remove_file(&aside);
    }
    Ok(())
}

fn commit_staged_blocking(state: &Mutex<State>, exe: &Path) -> Result<(), String> {
    for attempt in 1..=SWAP_ATTEMPTS {
        {
            let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
            let Some(staged) = s.staged.clone() else { return Ok(()) };
            if s.ytdlp_users > 0 {
                return Ok(());
            }
            match swap_ytdlp(&staged.path, exe) {
                Ok(()) => {
                    s.staged = None;
                    s.versions.remove(exe);
                    return Ok(());
                }
                Err(e) if http::is_lock_error(&e) && attempt < SWAP_ATTEMPTS => {}
                Err(e) => return Err(describe_fs_error(&e, "yt-dlp").map(|d| d.message).unwrap_or_else(|| e.to_string())),
            }
        }
        std::thread::sleep(Duration::from_millis(300 * attempt as u64));
    }
    Ok(())
}

fn msg(e: &DownloadError) -> String {
    e.to_string()
}

impl BinaryManager {
    pub fn new(dir: PathBuf, runner: Arc<dyn ProcessRunner>, logger: Arc<Logger>) -> Self {
        Self {
            dir,
            runner,
            logger,
            client: http::client(),
            state: Default::default(),
            ensure_lock: Default::default(),
            update_lock: Default::default(),
            deno_lock: Default::default(),
            sink: Mutex::new(None),
        }
    }

    pub fn set_progress_sink(&self, sink: ProgressSink) {
        *self.sink.lock().unwrap() = Some(sink);
    }

    fn emit(&self, binary: &str, phase: BinPhase, received: Option<u64>, total: Option<u64>) {
        if let Some(s) = self.sink.lock().unwrap().clone() {
            s(BinProgress { binary: binary.into(), phase, received, total });
        }
    }

    pub fn runner(&self) -> &dyn ProcessRunner {
        &*self.runner
    }
    pub fn dir(&self) -> &Path {
        &self.dir
    }
    pub fn ytdlp_path(&self) -> PathBuf {
        self.dir.join("yt-dlp.exe")
    }
    pub fn ffmpeg_path(&self) -> PathBuf {
        self.dir.join("ffmpeg.exe")
    }
    pub fn ffprobe_path(&self) -> PathBuf {
        self.dir.join("ffprobe.exe")
    }
    pub fn deno_path(&self) -> PathBuf {
        self.dir.join("deno.exe")
    }
    fn candidate_path(&self) -> PathBuf {
        self.dir.join("yt-dlp.new.exe")
    }
    fn backup_path(&self) -> PathBuf {
        self.dir.join("yt-dlp.bak")
    }
    pub fn has_ytdlp(&self) -> bool {
        self.ytdlp_path().exists()
    }
    pub fn has_ffmpeg(&self) -> bool {
        self.ffmpeg_path().exists()
    }
    pub fn has_ffprobe(&self) -> bool {
        self.ffprobe_path().exists()
    }
    pub fn has_deno(&self) -> bool {
        self.deno_path().exists()
    }
    /// Tout l'indispensable est-il là ?
    pub fn ready(&self) -> bool {
        self.has_ytdlp() && self.has_ffmpeg() && self.has_ffprobe()
    }

    /// Nombre de baux yt-dlp en cours.
    pub fn ytdlp_users(&self) -> u32 {
        self.state.lock().unwrap().ytdlp_users
    }

    pub fn acquire_ytdlp(&self) -> YtdlpLease {
        self.state.lock().unwrap().ytdlp_users += 1;
        YtdlpLease { state: self.state.clone(), exe: self.ytdlp_path(), logger: self.logger.clone() }
    }

    pub async fn status(&self) -> Vec<BinaryStatus> {
        let yt = self.ytdlp_version().await;
        let ff = self.ffmpeg_version().await;
        let p = |b: bool, path: PathBuf| if b { Some(path.to_string_lossy().to_string()) } else { None };
        vec![
            BinaryStatus { name: BinaryName::YtDlp, installed: self.has_ytdlp(), version: yt, path: p(self.has_ytdlp(), self.ytdlp_path()) },
            BinaryStatus { name: BinaryName::Ffmpeg, installed: self.has_ffmpeg(), version: ff, path: p(self.has_ffmpeg(), self.ffmpeg_path()) },
            BinaryStatus { name: BinaryName::Ffprobe, installed: self.has_ffprobe(), version: None, path: p(self.has_ffprobe(), self.ffprobe_path()) },
            BinaryStatus { name: BinaryName::Deno, installed: self.has_deno(), version: None, path: p(self.has_deno(), self.deno_path()) },
        ]
    }

    async fn run_stdout(&self, file: &Path, args: &[&str], timeout: Duration) -> Result<String, String> {
        let out = run_to_end(&*self.runner, SpawnSpec::new(file, args.iter().map(|s| s.to_string()).collect()), timeout, None).await;
        if out.ok() {
            Ok(out.stdout)
        } else if out.timed_out {
            Err("délai dépassé".into())
        } else {
            Err(format!("{:?} {}", out.exit, out.stderr.trim()))
        }
    }

    async fn cached_version(&self, file: &Path, args: &[&str], parse: fn(&str) -> String) -> Result<String, String> {
        let meta = std::fs::metadata(file).map_err(|e| e.to_string())?;
        let stamp = format!("{}:{:?}", meta.len(), meta.modified().ok());
        if let Some((s, v)) = self.state.lock().unwrap().versions.get(file) {
            if *s == stamp {
                return Ok(v.clone());
            }
        }
        let v = parse(&self.run_stdout(file, args, VERSION_TIMEOUT).await?);
        if !v.is_empty() {
            self.state.lock().unwrap().versions.insert(file.to_path_buf(), (stamp, v.clone()));
        }
        Ok(v)
    }

    pub async fn ytdlp_version(&self) -> Option<String> {
        if !self.has_ytdlp() {
            return None;
        }
        let _lease = self.acquire_ytdlp();
        match self.cached_version(&self.ytdlp_path(), &["--version"], |o| o.trim().to_string()).await {
            Ok(v) => Some(v),
            Err(e) => {
                self.logger.warn("binaires", &format!("yt-dlp --version a échoué : {e}"));
                None
            }
        }
    }

    pub async fn ffmpeg_version(&self) -> Option<String> {
        if !self.has_ffmpeg() {
            return None;
        }
        let parse = |o: &str| {
            let first = o.lines().next().unwrap_or("");
            first.strip_prefix("ffmpeg version ").and_then(|r| r.split_whitespace().next()).unwrap_or(first.trim()).to_string()
        };
        match self.cached_version(&self.ffmpeg_path(), &["-version"], parse).await {
            Ok(v) => Some(v),
            Err(e) => {
                self.logger.warn("binaires", &format!("ffmpeg -version a échoué : {e}"));
                None
            }
        }
    }

    /// Télécharge ce qui manque (yt-dlp + ffmpeg + ffprobe). Idempotent.
    pub async fn ensure_all(self: &Arc<Self>) -> Result<(), String> {
        let _g = self.ensure_lock.lock().await;
        self.prepare_dir()?;
        self.restore_backup();
        if !self.has_ytdlp() {
            let staged = self.stage_ytdlp(YtdlpChannel::Stable).await?;
            self.commit_staged()?;
            self.logger.info("binaires", &format!("yt-dlp {} installé (stable)", staged.version));
        }
        if !self.has_ffmpeg() || !self.has_ffprobe() {
            self.install_ffmpeg().await?;
        }
        let me = self.clone();
        tokio::spawn(async move { me.ensure_deno().await });
        Ok(())
    }

    /// Deno est optionnel (résolution nsig de YouTube) : échec non fatal.
    pub async fn ensure_deno(&self) {
        if self.has_deno() {
            return;
        }
        let _g = self.deno_lock.lock().await;
        if self.has_deno() {
            return;
        }
        if let Err(e) = self.install_deno().await {
            self.logger.warn("binaires", &format!("installation de Deno échouée : {e}"));
        }
    }

    /// Met yt-dlp à jour ; rend la version installée ou à venir.
    pub async fn update_ytdlp(&self, channel: YtdlpChannel) -> Result<Option<String>, String> {
        let _g = self.update_lock.lock().await;
        self.prepare_dir()?;
        self.restore_backup();
        let base = ytdlp_release_url(channel);
        let published = self.published_sha256(&format!("{base}/SHA2-256SUMS"), YTDLP_ASSET).await;
        if self.has_ytdlp() {
            let Some(published) = &published else {
                return Err("Mise à jour de yt-dlp impossible : GitHub ne répond pas. Réessayez plus tard.".into());
            };
            if sha256_file(&self.ytdlp_path()).await.ok().as_deref() == Some(published.as_str()) {
                self.state.lock().unwrap().staged = None;
                let _ = std::fs::remove_file(self.candidate_path());
                return Ok(self.ytdlp_version().await);
            }
        }
        if let Some(s) = self.state.lock().unwrap().staged.clone() {
            if Some(&s.sha256) == published.as_ref() {
                return Ok(Some(s.version));
            }
        }
        let before = self.ytdlp_version().await;
        match self.stage_ytdlp(channel).await.and_then(|s| self.commit_staged().map(|_| s)) {
            Ok(staged) => {
                let pending = self.state.lock().unwrap().staged.is_some();
                self.logger.info(
                    "binaires",
                    &if pending {
                        format!("yt-dlp {} prêt, en attente de la fin des process en cours", staged.version)
                    } else {
                        format!("yt-dlp {} → {} ({channel:?})", before.as_deref().unwrap_or("?"), staged.version)
                    },
                );
                Ok(Some(staged.version))
            }
            Err(e) => {
                let Some(b) = before else { return Err(e) };
                self.logger.warn("binaires", &format!("mise à jour de yt-dlp abandonnée : {e}"));
                Err(format!("Mise à jour de yt-dlp impossible : {e} La version actuelle ({b}) reste utilisable."))
            }
        }
    }

    // ── Mécanique commune ──

    fn prepare_dir(&self) -> Result<(), String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| describe_fs_error(&e, "bin").map(|d| d.message).unwrap_or_else(|| e.to_string()))?;
        if let Ok(rd) = std::fs::read_dir(&self.dir) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().to_string();
                let old = n.ends_with(".old") || n.rsplit_once(".old-").map_or(false, |(_, d)| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()));
                if old {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        Ok(())
    }

    fn restore_backup(&self) {
        let bak = self.backup_path();
        if !bak.exists() {
            return;
        }
        if !self.has_ytdlp() {
            match std::fs::rename(&bak, self.ytdlp_path()) {
                Ok(()) => {
                    self.logger.warn("binaires", "yt-dlp restauré depuis la copie de secours");
                    return;
                }
                Err(e) => self.logger.warn("binaires", &format!("restauration de yt-dlp impossible : {e}")),
            }
        }
        let _ = std::fs::remove_file(bak);
    }

    /// Exécution de contrôle d'un binaire neuf, avant de remplacer quoi que ce soit.
    async fn probe(&self, file: &Path, args: &[&str], label: &str) -> Result<String, String> {
        match self.run_stdout(file, args, FIRST_RUN_TIMEOUT).await {
            Ok(o) if !o.trim().is_empty() => Ok(o.trim().to_string()),
            r => {
                let e = r.err().unwrap_or_else(|| "sortie vide".into());
                self.logger.warn("binaires", &format!("contrôle de {label} échoué : {e}"));
                Err(format!(
                    "{label} a été téléchargé mais ne démarre pas. L'antivirus l'a peut-être bloqué : autorisez le dossier de Downloady, puis réessayez."
                ))
            }
        }
    }

    async fn replace_file(&self, src: &Path, dest: &Path, label: &str) -> Result<(), String> {
        let r: std::io::Result<()> = async {
            match http::rename_with_retry(src, dest, 3).await {
                Ok(()) => Ok(()),
                Err(e) if !dest.exists() => Err(e),
                Err(_) => {
                    let aside = PathBuf::from(format!("{}.old-{}", dest.display(), downloady_core::now_ms()));
                    std::fs::rename(dest, &aside)?;
                    if let Err(e2) = http::rename_with_retry(src, dest, 6).await {
                        let _ = std::fs::rename(&aside, dest);
                        return Err(e2);
                    }
                    let _ = std::fs::remove_file(&aside);
                    Ok(())
                }
            }
        }
        .await;
        self.state.lock().unwrap().versions.remove(dest);
        r.map_err(|e| describe_fs_error(&e, label).map(|d| d.message).unwrap_or_else(|| e.to_string()))
    }

    async fn published_sha256(&self, sums_url: &str, file_name: &str) -> Option<String> {
        match fetch_text(&self.client, sums_url, 1024 * 1024, 2).await {
            Ok(t) => {
                let s = parse_sha256(&t, file_name);
                if s.is_none() {
                    self.logger.warn("binaires", &format!("somme SHA-256 de {file_name} absente de {sums_url}"));
                }
                s
            }
            Err(e) => {
                self.logger.warn("binaires", &format!("somme SHA-256 de {file_name} illisible : {}", msg(&e)));
                None
            }
        }
    }

    async fn fetch(&self, url: &str, dest: &Path, label: &'static str, sha: Option<String>, min: u64) -> Result<(), String> {
        let progress = |r: u64, t: Option<u64>| self.emit(label, BinPhase::Download, Some(r), t);
        let logger = self.logger.clone();
        let retry = move |e: &DownloadError, attempt: u32, delay: u64| {
            logger.warn("binaires", &format!("{label} : nouvelle tentative n°{attempt} dans {} s — {}", delay / 1000, msg(e)));
        };
        download_file(
            &self.client,
            url,
            dest,
            DownloadOptions { sha256: sha, min_size: Some(min), on_progress: Some(&progress), on_retry: Some(&retry), ..Default::default() },
        )
        .await
        .map_err(|e| e.message)
    }

    // ── yt-dlp ──

    async fn stage_ytdlp(&self, channel: YtdlpChannel) -> Result<Staged, String> {
        let base = ytdlp_release_url(channel);
        let candidate = self.candidate_path();
        self.state.lock().unwrap().staged = None;
        let r: Result<Staged, String> = async {
            let sha = self.published_sha256(&format!("{base}/SHA2-256SUMS"), YTDLP_ASSET).await;
            self.fetch(&format!("{base}/{YTDLP_ASSET}"), &candidate, "yt-dlp", sha, MIN_YTDLP_BYTES).await?;
            let version = self.probe(&candidate, &["--version"], "yt-dlp").await?;
            let sha256 = sha256_file(&candidate).await.map_err(|e| e.to_string())?;
            let staged = Staged { path: candidate.clone(), version, sha256 };
            self.state.lock().unwrap().staged = Some(staged.clone());
            self.emit("yt-dlp", BinPhase::Done, None, None);
            Ok(staged)
        }
        .await;
        if r.is_err() {
            let _ = std::fs::remove_file(&candidate);
        }
        r
    }

    fn commit_staged(&self) -> Result<(), String> {
        commit_staged_blocking(&self.state, &self.ytdlp_path())
    }

    // ── ffmpeg / ffprobe ──

    async fn install_ffmpeg(&self) -> Result<(), String> {
        let zip_path = self.dir.join(FFMPEG_ARCHIVE);
        let tmp = self.dir.join("ffmpeg-tmp");
        let r: Result<(), String> = async {
            let sha = self.published_sha256(&format!("{FFMPEG_BASE}/checksums.sha256"), FFMPEG_ARCHIVE).await;
            self.fetch(&format!("{FFMPEG_BASE}/{FFMPEG_ARCHIVE}"), &zip_path, "ffmpeg", sha, MIN_FFMPEG_ZIP_BYTES).await?;
            self.emit("ffmpeg", BinPhase::Extract, None, None);
            extract_named(&zip_path, &tmp, &["ffmpeg.exe", "ffprobe.exe"], "ffmpeg").await?;
            let (ff, fp) = (tmp.join("ffmpeg.exe"), tmp.join("ffprobe.exe"));
            if !ff.exists() || !fp.exists() {
                return Err("L'archive ffmpeg téléchargée n'a pas le contenu attendu (ffmpeg.exe et ffprobe.exe introuvables). Réessayez plus tard.".to_string());
            }
            self.probe(&ff, &["-version"], "ffmpeg").await?;
            self.probe(&fp, &["-version"], "ffprobe").await?;
            self.replace_file(&fp, &self.ffprobe_path(), "ffprobe").await?;
            self.replace_file(&ff, &self.ffmpeg_path(), "ffmpeg").await?;
            self.logger.info("binaires", &format!("ffmpeg + ffprobe installés dans {}", self.dir.display()));
            Ok(())
        }
        .await;
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_file(&zip_path);
        r?;
        self.emit("ffmpeg", BinPhase::Done, None, None);
        Ok(())
    }

    // ── Deno ──

    async fn install_deno(&self) -> Result<(), String> {
        self.prepare_dir()?;
        let zip_path = self.dir.join(DENO_ARCHIVE);
        let tmp = self.dir.join("deno-tmp");
        let r: Result<(), String> = async {
            let sha = self.published_sha256(&format!("{DENO_BASE}/{DENO_ARCHIVE}.sha256sum"), DENO_ARCHIVE).await;
            self.fetch(&format!("{DENO_BASE}/{DENO_ARCHIVE}"), &zip_path, "deno", sha, MIN_DENO_ZIP_BYTES).await?;
            extract_named(&zip_path, &tmp, &["deno.exe"], "deno").await?;
            let c = tmp.join("deno.exe");
            self.probe(&c, &["--version"], "deno").await?;
            self.replace_file(&c, &self.deno_path(), "deno").await?;
            self.logger.info("binaires", &format!("Deno installé dans {}", self.dir.display()));
            Ok(())
        }
        .await;
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_file(&zip_path);
        r?;
        self.emit("deno", BinPhase::Done, None, None);
        Ok(())
    }
}

/// Extrait de l'archive les seuls fichiers dont le NOM figure dans `wanted`,
/// à plat dans `dir`. Aucun chemin de l'archive n'est réutilisé : rien ne peut
/// sortir de `dir` (« .. », chemins absolus, liens symboliques ignorés).
pub async fn extract_named(zip_path: &Path, dir: &Path, wanted: &[&str], label: &str) -> Result<(), String> {
    let (zp, d) = (zip_path.to_path_buf(), dir.to_path_buf());
    let wanted: Vec<String> = wanted.iter().map(|s| s.to_ascii_lowercase()).collect();
    let label = label.to_string();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let illisible = || format!("L'archive de {label} est illisible (téléchargement abîmé ?). Réessayez.");
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
        let f = std::fs::File::open(&zp).map_err(|e| e.to_string())?;
        let mut z = zip::ZipArchive::new(f).map_err(|_| illisible())?;
        for i in 0..z.len() {
            let mut entry = z.by_index(i).map_err(|_| illisible())?;
            if !entry.is_file() || entry.is_symlink() {
                continue;
            }
            let Some(safe) = entry.enclosed_name() else { continue };
            let Some(base) = safe.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()) else { continue };
            if !wanted.contains(&base) {
                continue;
            }
            let mut out = std::fs::File::create(d.join(&base)).map_err(|e| describe_fs_error(&e, &label).map(|x| x.message).unwrap_or_else(|| e.to_string()))?;
            let mut buf = vec![0u8; 1 << 16];
            loop {
                let n = entry.read(&mut buf).map_err(|_| illisible())?;
                if n == 0 {
                    break;
                }
                std::io::Write::write_all(&mut out, &buf[..n]).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn manager(dir: &Path) -> BinaryManager {
        let runner: Arc<dyn ProcessRunner> = Arc::new(crate::process::FakeRunner::new(|_| crate::process::FakeScript::ok(vec![])));
        BinaryManager::new(dir.to_path_buf(), runner, Arc::new(Logger::null()))
    }

    fn stage(m: &BinaryManager, contenu: &str) {
        let p = m.dir.join("yt-dlp.new.exe");
        std::fs::write(&p, contenu).unwrap();
        m.state.lock().unwrap().staged = Some(Staged { path: p, version: "2099.01.01".into(), sha256: "x".into() });
    }

    #[test]
    fn version_en_attente_appliquee_sans_process_actif() {
        let dir = tempfile::tempdir().unwrap();
        let m = manager(dir.path());
        std::fs::write(m.ytdlp_path(), "ancien").unwrap();
        stage(&m, "nouveau");
        m.commit_staged().unwrap();
        assert_eq!(std::fs::read_to_string(m.ytdlp_path()).unwrap(), "nouveau");
        assert!(m.state.lock().unwrap().staged.is_none());
        let restes: Vec<String> = std::fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        assert_eq!(restes, vec!["yt-dlp.exe".to_string()]);
    }

    #[test]
    fn remplacement_a_la_derniere_liberation() {
        let dir = tempfile::tempdir().unwrap();
        let m = manager(dir.path());
        std::fs::write(m.ytdlp_path(), "ancien").unwrap();
        let a = m.acquire_ytdlp();
        let b = m.acquire_ytdlp();
        stage(&m, "nouveau");
        m.commit_staged().unwrap();
        assert_eq!(std::fs::read_to_string(m.ytdlp_path()).unwrap(), "ancien");
        drop(a);
        assert_eq!(m.ytdlp_users(), 1);
        assert_eq!(std::fs::read_to_string(m.ytdlp_path()).unwrap(), "ancien");
        drop(b);
        assert_eq!(m.ytdlp_users(), 0);
        assert_eq!(std::fs::read_to_string(m.ytdlp_path()).unwrap(), "nouveau");
        assert!(m.state.lock().unwrap().staged.is_none());
    }

    #[tokio::test]
    async fn extraction_sure() {
        let dir = tempfile::tempdir().unwrap();
        let zp = dir.path().join("a.zip");
        {
            let f = std::fs::File::create(&zp).unwrap();
            let mut z = zip::ZipWriter::new(f);
            let o = zip::write::SimpleFileOptions::default();
            z.start_file("root/bin/ffmpeg.exe", o).unwrap();
            z.write_all(b"ff").unwrap();
            z.start_file("../../evil/ffprobe.exe", o).unwrap();
            z.write_all(b"evil").unwrap();
            z.start_file("root/bin/ffprobe.exe", o).unwrap();
            z.write_all(b"fp").unwrap();
            z.start_file("root/doc.txt", o).unwrap();
            z.write_all(b"x").unwrap();
            z.finish().unwrap();
        }
        let out = dir.path().join("out");
        extract_named(&zp, &out, &["ffmpeg.exe", "ffprobe.exe"], "ffmpeg").await.unwrap();
        assert_eq!(std::fs::read(out.join("ffmpeg.exe")).unwrap(), b"ff");
        assert_eq!(std::fs::read(out.join("ffprobe.exe")).unwrap(), b"fp");
        assert!(!out.join("doc.txt").exists());
        assert!(!dir.path().join("evil").exists());
    }

    #[test]
    fn swap_garde_l_ancien_si_echec() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("yt-dlp.exe");
        std::fs::write(&dest, b"old").unwrap();
        assert!(swap_ytdlp(&dir.path().join("absent"), &dest).is_err());
        assert_eq!(std::fs::read(&dest).unwrap(), b"old");
        let src = dir.path().join("new");
        std::fs::write(&src, b"new").unwrap();
        swap_ytdlp(&src, &dest).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"new");
    }
}
