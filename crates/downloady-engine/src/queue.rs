//! File d'attente des téléchargements (ex-`DownloadQueue.ts`).
//!
//! Un seul acteur possède l'état : commandes de l'interface, événements des
//! processus et minuteurs arrivent dans le même canal et sont traités dans
//! l'ordre. Aucun verrou, aucune course entre un kill et une fin de processus.

use crate::events::{Emit, EngineEvent};
use crate::ytdlp::{DlEvent, DownloadHandle, StartOptions, YtDlp};
use downloady_core::errors::{classify_error, is_permanent, is_retriable, user_message, ErrorKind};
use downloady_core::formats::{expected_ext, merge_format_for};
use downloady_core::{now_ms, ActionType, DownloadItem, DownloadProgress, DownloadRequest, DownloadStatus, MediaProfile};
use downloady_store::db::ProgressRow;
use downloady_store::{DownloadsDb, Logger, SettingsStore, RETRY_MESSAGE_PREFIX};
use once_cell::sync::Lazy;
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

const PROGRESS_EMIT: Duration = Duration::from_millis(250);
const PROGRESS_PERSIST: Duration = Duration::from_millis(1000);
const KILL_WAIT: Duration = Duration::from_secs(5);
const STREAM_RETRY_MAX: u32 = 4;
const DEGRADED_RATIO: f64 = 0.75;

#[derive(Debug)]
pub enum Cmd {
    Add(DownloadRequest, oneshot::Sender<DownloadItem>),
    Pause(String),
    PauseAll,
    Resume(String),
    ResumeAll,
    Retry(String),
    RetryFailed,
    Cancel(String),
    ClearCompleted,
    Kick,
    Shutdown(oneshot::Sender<()>),
}

enum Msg {
    Cmd(Cmd),
    Job { id: String, token: u64, ev: DlEvent },
    RetryDue { id: String, gen: u64 },
    Closed { id: String, gen: u64 },
    H264 { id: String, path: String, result: Result<bool, String> },
}

#[derive(Clone)]
pub struct QueueHandle {
    tx: mpsc::UnboundedSender<Msg>,
}

impl QueueHandle {
    pub fn send(&self, c: Cmd) {
        let _ = self.tx.send(Msg::Cmd(c));
    }
    pub async fn add(&self, req: DownloadRequest) -> Option<DownloadItem> {
        let (tx, rx) = oneshot::channel();
        self.send(Cmd::Add(req, tx));
        rx.await.ok()
    }
    pub async fn shutdown(&self) {
        let (tx, rx) = oneshot::channel();
        self.send(Cmd::Shutdown(tx));
        let _ = rx.await;
    }
}

#[derive(Default)]
struct Runtime {
    client_index: usize,
    auto_retry_count: u32,
    retry_gen: Option<u64>,
    cookie_file: Option<String>,
    user_agent: Option<String>,
    last_percent: f64,
    finished_streams: u32,
    expected_streams: u32,
    temp_paths: Vec<String>,
    last_emit: Option<Instant>,
    last_status: Option<DownloadStatus>,
    last_persist: Option<Instant>,
    stream_retries: u32,
    ref_height: Option<u32>,
    name_rank: Option<u32>,
    final_path: Option<String>,
}

struct Active {
    handle: DownloadHandle,
    token: u64,
}

pub struct QueueDeps {
    pub ytdlp: Arc<YtDlp>,
    pub db: Arc<DownloadsDb>,
    pub settings: Arc<SettingsStore>,
    pub logger: Arc<Logger>,
    pub emit: Emit,
    pub default_dir: PathBuf,
    pub ffmpeg: Arc<crate::ffmpeg::Ffmpeg>,
}

struct Actor {
    d: QueueDeps,
    tx: mpsc::UnboundedSender<Msg>,
    active: HashMap<String, Active>,
    runtime: HashMap<String, Runtime>,
    closing: HashMap<String, u64>,
    after_close: HashMap<String, (Vec<String>, Option<String>)>,
    seq: u64,
}

pub fn spawn(d: QueueDeps) -> QueueHandle {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut a = Actor { d, tx: tx.clone(), active: HashMap::new(), runtime: HashMap::new(), closing: HashMap::new(), after_close: HashMap::new(), seq: 0 };
    tokio::spawn(async move {
        while let Some(m) = rx.recv().await {
            if a.handle(m) {
                break;
            }
        }
    });
    QueueHandle { tx }
}

static EXT_TEMPLATE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\.%\(ext\)s$").unwrap());
static RANG: Lazy<Regex> = Lazy::new(|| Regex::new(r"\((\d+)\)(?:\.f\d+)?\.[^.\\/]+$").unwrap());
static RESIDU: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)\.(part(-Frag\d+(\.part)?)?|ytdl)$").unwrap());
static FRAGMENT: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)\.f\d+\.").unwrap());

fn rang(path: &str) -> Option<u32> {
    RANG.captures(path).and_then(|c| c[1].parse().ok())
}

fn ext_lower(p: &str) -> String {
    Path::new(p).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Supprime les résidus (.part, .ytdl, fragments .fNNN) laissés par yt-dlp.
pub fn cleanup_residues(temp_paths: &[String], logger: &Logger) {
    for cible in temp_paths {
        let p = Path::new(cible);
        let Some(dir) = p.parent() else { continue };
        let base = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let prefixe = match base.rfind('.') {
            Some(i) => base[..i].to_string(),
            None => base.clone(),
        };
        if prefixe.is_empty() {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(dir) else { continue };
        for e in rd.flatten() {
            let nom = e.file_name().to_string_lossy().to_string();
            if !nom.starts_with(&format!("{prefixe}.")) {
                continue;
            }
            if !RESIDU.is_match(&nom) && !FRAGMENT.is_match(&nom) {
                continue;
            }
            match std::fs::remove_file(e.path()) {
                Ok(()) => logger.info("file", &format!("résidu supprimé après annulation : {}", e.path().display())),
                Err(err) => logger.warn("file", &format!("résidu non supprimé : {} ({err})", e.path().display())),
            }
        }
    }
}

impl Actor {
    /// Rend `true` à l'arrêt.
    fn handle(&mut self, m: Msg) -> bool {
        match m {
            Msg::Cmd(c) => return self.command(c),
            Msg::Job { id, token, ev } => self.job_event(&id, token, ev),
            Msg::RetryDue { id, gen } => {
                let due = self.runtime.get(&id).and_then(|r| r.retry_gen) == Some(gen);
                if due {
                    if let Some(r) = self.runtime.get_mut(&id) {
                        r.retry_gen = None;
                    }
                    if self.d.db.get(&id).map(|i| i.status) == Some(DownloadStatus::Error) {
                        self.d.db.set_status(&id, DownloadStatus::Pending, None);
                        self.emit_updated(&id);
                        self.tick();
                    }
                }
            }
            Msg::H264 { id, path, result } => self.h264_done(&id, &path, result),
            Msg::Closed { id, gen } => {
                if self.closing.get(&id) == Some(&gen) {
                    self.closing.remove(&id);
                    if let Some((residus, cookie)) = self.after_close.remove(&id) {
                        cleanup_residues(&residus, &self.d.logger);
                        if let Some(c) = cookie {
                            let _ = std::fs::remove_file(c);
                        }
                    }
                    self.tick();
                }
            }
        }
        false
    }

    fn command(&mut self, c: Cmd) -> bool {
        match c {
            Cmd::Add(req, reply) => {
                let item = self.add(req);
                let _ = reply.send(item);
            }
            Cmd::Pause(id) => {
                if self.pause_one(&id) {
                    self.tick();
                }
            }
            Cmd::PauseAll => {
                let mut ids: Vec<String> = self.d.db.by_status(&[DownloadStatus::Pending, DownloadStatus::Downloading]).into_iter().map(|i| i.id).collect();
                ids.extend(self.runtime.iter().filter(|(_, r)| r.retry_gen.is_some()).map(|(k, _)| k.clone()));
                for id in ids {
                    self.pause_one(&id);
                }
                self.tick();
            }
            Cmd::Resume(id) => {
                if self.resume_one(&id) {
                    self.tick();
                }
            }
            Cmd::ResumeAll => {
                for i in self.d.db.by_status(&[DownloadStatus::Paused]) {
                    self.resume_one(&i.id);
                }
                self.tick();
            }
            Cmd::Retry(id) => {
                if self.retry_one(&id) {
                    self.tick();
                }
            }
            Cmd::RetryFailed => {
                for i in self.d.db.by_status(&[DownloadStatus::Error]) {
                    self.retry_one(&i.id);
                }
                self.tick();
            }
            Cmd::Cancel(id) => self.cancel(&id),
            Cmd::ClearCompleted => self.d.db.clear_completed(),
            Cmd::Kick => self.tick(),
            Cmd::Shutdown(reply) => {
                for r in self.runtime.values_mut() {
                    r.retry_gen = None;
                }
                for a in self.active.values() {
                    a.handle.kill();
                }
                self.active.clear();
                let _ = reply.send(());
                return true;
            }
        }
        false
    }

    fn settings(&self) -> downloady_core::SettingsData {
        self.d.settings.get_all()
    }

    fn download_dir(&self) -> PathBuf {
        self.settings().download_dir.map(PathBuf::from).unwrap_or_else(|| self.d.default_dir.clone())
    }

    fn emit_updated(&self, id: &str) {
        if let Some(i) = self.d.db.get(id) {
            (self.d.emit)(EngineEvent::Updated(i));
        }
    }

    fn add(&mut self, req: DownloadRequest) -> DownloadItem {
        let item = DownloadItem {
            id: uuid::Uuid::new_v4().simple().to_string()[..12].to_string(),
            url: req.url,
            title: req.title,
            thumbnail: req.thumbnail,
            ext: req.ext,
            format_selector: req.format_selector,
            action_type: req.action_type.as_str().into(),
            subtitle_lang: req.subtitle_lang,
            section: req.section,
            status: DownloadStatus::Pending,
            progress: 0.0,
            downloaded_bytes: 0,
            total_bytes: None,
            speed: None,
            eta: None,
            file_path: None,
            error_message: None,
            created_at: now_ms(),
            completed_at: None,
        };
        self.d.db.insert(&item);
        self.runtime.insert(item.id.clone(), Runtime { cookie_file: req.cookie_file, user_agent: req.user_agent, expected_streams: 1, ..Default::default() });
        (self.d.emit)(EngineEvent::Updated(item.clone()));
        self.tick();
        item
    }

    fn pause_one(&mut self, id: &str) -> bool {
        let Some(item) = self.d.db.get(id) else { return false };
        let attend = item.status == DownloadStatus::Error && self.runtime.get(id).map_or(false, |r| r.retry_gen.is_some());
        if !self.active.contains_key(id) && item.status != DownloadStatus::Pending && !attend {
            return false;
        }
        self.clear_retry(id);
        self.stop_process(id);
        self.d.db.set_status(id, DownloadStatus::Paused, None);
        self.emit_updated(id);
        true
    }

    fn resume_one(&mut self, id: &str) -> bool {
        let Some(item) = self.d.db.get(id) else { return false };
        if item.status != DownloadStatus::Paused || item.is_edit_row() {
            return false;
        }
        self.d.db.set_status(id, DownloadStatus::Pending, None);
        self.emit_updated(id);
        true
    }

    fn retry_one(&mut self, id: &str) -> bool {
        let Some(item) = self.d.db.get(id) else { return false };
        if item.status != DownloadStatus::Error || item.is_edit_row() || self.active.contains_key(id) {
            return false;
        }
        self.clear_retry(id);
        let prev = self.runtime.remove(id).unwrap_or_default();
        self.runtime.insert(
            id.into(),
            Runtime { cookie_file: prev.cookie_file, user_agent: prev.user_agent, temp_paths: prev.temp_paths, expected_streams: 1, ..Default::default() },
        );
        self.d.db.set_status(id, DownloadStatus::Pending, None);
        self.emit_updated(id);
        true
    }

    fn cancel(&mut self, id: &str) {
        self.clear_retry(id);
        let rt = self.runtime.remove(id);
        let mut residus: Vec<String> = rt.as_ref().map(|r| r.temp_paths.clone()).unwrap_or_default();
        for p in self.d.db.temp_paths(id) {
            if !residus.contains(&p) {
                residus.push(p);
            }
        }
        let cookie = rt.and_then(|r| r.cookie_file);
        let en_vie = self.stop_process(id);
        self.d.db.remove(id);
        (self.d.emit)(EngineEvent::Removed(id.into()));
        self.tick();
        if en_vie {
            self.after_close.insert(id.into(), (residus, cookie));
        } else {
            cleanup_residues(&residus, &self.d.logger);
            if let Some(c) = cookie {
                let _ = std::fs::remove_file(c);
            }
        }
    }

    /// Tue le processus ; rend `true` tant que sa mort n'est pas constatée.
    fn stop_process(&mut self, id: &str) -> bool {
        let Some(job) = self.active.remove(id) else { return self.closing.contains_key(id) };
        job.handle.kill();
        self.seq += 1;
        let gen = self.seq;
        self.closing.insert(id.into(), gen);
        let tx = self.tx.clone();
        let id = id.to_string();
        tokio::spawn(async move {
            let _ = tokio::time::timeout(KILL_WAIT, job.handle.closed()).await;
            let _ = tx.send(Msg::Closed { id, gen });
        });
        true
    }

    fn release_cookies(&mut self, id: &str) {
        if let Some(r) = self.runtime.get_mut(id) {
            if let Some(c) = r.cookie_file.take() {
                let _ = std::fs::remove_file(c);
            }
        }
    }

    fn clear_retry(&mut self, id: &str) {
        if let Some(r) = self.runtime.get_mut(id) {
            r.retry_gen = None;
        }
    }

    fn tick(&mut self) {
        let max = self.settings().concurrency.max(1) as usize;
        if self.active.len() >= max {
            return;
        }
        for item in self.d.db.by_status(&[DownloadStatus::Pending]) {
            if self.active.len() >= max {
                break;
            }
            if self.active.contains_key(&item.id) || self.closing.contains_key(&item.id) {
                continue;
            }
            self.start_job(item);
        }
    }

    fn name_suffix(&mut self, item: &DownloadItem) -> String {
        let suffixe = |n: u32| if n > 1 { format!(" ({n})") } else { String::new() };
        if let Some(n) = self.runtime.get(&item.id).and_then(|r| r.name_rank) {
            return suffixe(n);
        }
        let mut propres: Vec<String> = self.runtime.get(&item.id).map(|r| r.temp_paths.clone()).unwrap_or_default();
        propres.extend(self.d.db.temp_paths(&item.id));
        let n = if !propres.is_empty() {
            propres.iter().find_map(|p| rang(p)).unwrap_or(1)
        } else {
            let ext = |i: &DownloadItem| i.file_path.as_deref().map(ext_lower).unwrap_or_else(|| i.ext.to_lowercase());
            let autres: Vec<DownloadItem> = self.d.db.all().into_iter().filter(|o| o.id != item.id && o.url == item.url && ext(o) == ext(item)).collect();
            if autres.is_empty() {
                1
            } else {
                let mut pris: HashSet<u32> = HashSet::from([1]);
                for o in &autres {
                    if let Some(r) = self.runtime.get(&o.id).and_then(|r| r.name_rank) {
                        pris.insert(r);
                    }
                    let mut chemins = vec![o.file_path.clone().unwrap_or_default()];
                    chemins.extend(self.d.db.temp_paths(&o.id));
                    for p in chemins {
                        if let Some(n) = rang(&p) {
                            pris.insert(n);
                        }
                    }
                }
                let mut n = 2;
                while pris.contains(&n) {
                    n += 1;
                }
                n
            }
        };
        if let Some(r) = self.runtime.get_mut(&item.id) {
            r.name_rank = Some(n);
        }
        suffixe(n)
    }

    fn start_job(&mut self, item: DownloadItem) {
        let s = self.settings();
        self.runtime.entry(item.id.clone()).or_insert_with(|| Runtime { expected_streams: 1, ..Default::default() });
        let suffix = self.name_suffix(&item);
        let template = EXT_TEMPLATE.replace(&s.filename_template, format!("{suffix}.%(ext)s").as_str()).to_string();
        let output_template = self.download_dir().join(template).to_string_lossy().to_string();
        let action = ActionType::parse(&item.action_type).unwrap_or(ActionType::Video);
        let merge = merge_format_for(action, s.media_profile, s.video_container).map(String::from);
        let rt = self.runtime.get_mut(&item.id).expect("runtime");
        rt.expected_streams = if merge.is_some() && item.format_selector.contains('+') { 2 } else { 1 };
        rt.last_percent = 0.0;
        rt.finished_streams = 0;
        rt.last_emit = None;
        rt.last_status = None;
        rt.last_persist = None;
        rt.final_path = None;
        let opts = StartOptions {
            url: item.url.clone(),
            format_selector: item.format_selector.clone(),
            output_template,
            merge_format: merge,
            audio_only: Some(action == ActionType::Audio),
            subtitle_lang: item.subtitle_lang.clone(),
            section: item.section.clone(),
            client_index: rt.client_index,
            cookie_file: rt.cookie_file.clone(),
            user_agent: rt.user_agent.clone(),
        };
        self.d.db.set_status(&item.id, DownloadStatus::Downloading, None);
        self.emit_updated(&item.id);
        self.seq += 1;
        let token = self.seq;
        let tx = self.tx.clone();
        let id = item.id.clone();
        match self.d.ytdlp.start(opts, move |ev| {
            let _ = tx.send(Msg::Job { id: id.clone(), token, ev });
        }) {
            Ok(handle) => {
                self.active.insert(item.id.clone(), Active { handle, token });
            }
            Err(m) => {
                self.d.logger.error("file", &format!("{} — lancement impossible : {m}", item.title));
                self.release_cookies(&item.id);
                self.d.db.set_status(&item.id, DownloadStatus::Error, Some(&format!("Lancement impossible : {m}")));
                self.emit_updated(&item.id);
            }
        }
    }

    fn job_event(&mut self, id: &str, token: u64, ev: DlEvent) {
        let courant = self.active.get(id).map(|a| a.token) == Some(token);
        match ev {
            DlEvent::TempPath(p) => {
                if let Some(r) = self.runtime.get_mut(id) {
                    if !r.temp_paths.contains(&p) {
                        r.temp_paths.push(p.clone());
                        self.d.db.add_temp_path(id, &p);
                    }
                }
            }
            _ if !courant => {}
            DlEvent::FilePath(p) => {
                if let Some(r) = self.runtime.get_mut(id) {
                    r.final_path = Some(p);
                }
            }
            DlEvent::Warning(m) => {
                let t = self.d.db.get(id).map(|i| i.title).unwrap_or_default();
                self.d.logger.warn("file", &format!("{t}\n{m}"));
            }
            DlEvent::Progress(p) => self.on_progress(id, p),
            DlEvent::Resolution(h) => {
                let Some(r) = self.runtime.get_mut(id) else { return };
                match r.ref_height {
                    None => r.ref_height = Some(h),
                    Some(rh) if h >= rh => r.ref_height = Some(h),
                    Some(rh) if (h as f64) >= rh as f64 * DEGRADED_RATIO => {}
                    Some(rh) => {
                        let t = self.d.db.get(id).map(|i| i.title).unwrap_or_default();
                        self.d.logger.warn("file", &format!("{t} — {h}p proposé au lieu de {rh}p : tentative refusée"));
                        self.stop_process(id);
                        self.reject_degraded(id, h, rh);
                    }
                }
            }
            DlEvent::Done => {
                self.active.remove(id);
                self.release_cookies(id);
                let chemin = self.runtime.get(id).and_then(|r| r.final_path.clone()).unwrap_or_default();
                let Some(item) = self.d.db.get(id) else { return };
                let action = ActionType::parse(&item.action_type).unwrap_or(ActionType::Video);
                if let Some(pb) = self.validate_output(&chemin, action) {
                    self.d.logger.error("file", &format!("{} — {pb}", item.title));
                    self.handle_error(id, &pb);
                    return;
                }
                // Profil compatible : certains sites livrent du HEVC sans l'annoncer (clips Twitch).
                if action != ActionType::Audio && self.settings().media_profile == MediaProfile::Compatible && self.d.ffmpeg.bin.has_ffprobe() {
                    self.d.db.set_status(id, DownloadStatus::Processing, None);
                    self.emit_updated(id);
                    let (ff, tx, idc, p) = (self.d.ffmpeg.clone(), self.tx.clone(), id.to_string(), chemin.clone());
                    tokio::spawn(async move {
                        let result = ff.ensure_h264(&idc, std::path::Path::new(&p)).await;
                        let _ = tx.send(Msg::H264 { id: idc, path: p, result });
                    });
                    self.tick();
                    return;
                }
                self.finish(id, &chemin);
            }
            DlEvent::Error(m) => {
                self.active.remove(id);
                self.handle_error(id, &m);
            }
        }
    }

    fn finish(&mut self, id: &str, chemin: &str) {
        let Some(item) = self.d.db.get(id) else { return };
        self.d.db.set_completed(id, chemin);
        if let Some(r) = self.runtime.remove(id) {
            cleanup_residues(&r.temp_paths, &self.d.logger);
        }
        self.d.logger.info("file", &format!("{} — fichier livré : {chemin}", item.title));
        if let Some(i) = self.d.db.get(id) {
            (self.d.emit)(EngineEvent::Updated(i.clone()));
            (self.d.emit)(EngineEvent::Finished(i));
        }
        self.tick();
    }

    fn h264_done(&mut self, id: &str, path: &str, result: Result<bool, String>) {
        // Ligne annulée ou retirée pendant la conversion : rien à livrer.
        if self.d.db.get(id).map_or(true, |i| i.status != DownloadStatus::Processing) {
            return;
        }
        if let Err(e) = result {
            self.d.logger.warn("file", &format!("{path} — conversion H.264 impossible, fichier d'origine gardé : {e}"));
        }
        self.finish(id, path);
    }

    fn on_progress(&mut self, id: &str, p: crate::ytdlp::RawProgress) {
        let Some(rt) = self.runtime.get_mut(id) else { return };
        let total = p.total_bytes;
        let fraction = total.filter(|t| *t > 0).map(|t| (p.downloaded_bytes as f64 / t as f64).min(1.0));
        let flux = rt.expected_streams.max(rt.finished_streams + 1) as f64;
        let brut = match fraction {
            None => rt.last_percent,
            Some(f) => (rt.finished_streams as f64 + f) / flux * 100.0,
        };
        let percent = rt.last_percent.max(brut).min(100.0);
        rt.last_percent = percent;
        let fini = p.status == "finished";
        if fini {
            rt.finished_streams += 1;
        }
        let status = if fini && rt.finished_streams >= rt.expected_streams { DownloadStatus::Processing } else { DownloadStatus::Downloading };
        let prog = DownloadProgress { id: id.into(), status, progress: percent, downloaded_bytes: p.downloaded_bytes, total_bytes: total, speed: p.speed, eta: p.eta };
        let now = Instant::now();
        let important = Some(status) != rt.last_status || fini;
        let mut persist = false;
        if important || rt.last_emit.map_or(true, |t| now - t >= PROGRESS_EMIT) {
            rt.last_emit = Some(now);
            rt.last_status = Some(status);
            (self.d.emit)(EngineEvent::Progress(prog.clone()));
        }
        if important || rt.last_persist.map_or(true, |t| now - t >= PROGRESS_PERSIST) {
            rt.last_persist = Some(now);
            persist = true;
        }
        if persist {
            self.d.db.update_progress(
                id,
                &ProgressRow { status, progress: percent, downloaded_bytes: p.downloaded_bytes, total_bytes: total, speed: p.speed, eta: p.eta },
            );
            self.tick();
        }
    }

    fn validate_output(&self, path: &str, action: ActionType) -> Option<String> {
        if path.is_empty() {
            return Some("Aucun fichier produit : yt-dlp n’a renvoyé aucun chemin.".into());
        }
        let ext = ext_lower(path);
        if ext == "part" || ext == "ytdl" {
            return Some(format!("Téléchargement incomplet (résidu .{ext})."));
        }
        let Ok(meta) = std::fs::metadata(path) else {
            return Some(format!("Fichier introuvable après téléchargement : {path}"));
        };
        if meta.len() == 0 {
            return Some(format!("Fichier vide (0 octet) : {path}"));
        }
        if ext.is_empty() {
            return Some(format!("Fichier sans extension : {path}"));
        }
        let s = self.settings();
        let attendu = expected_ext(action, s.media_profile, s.audio_format, s.video_container);
        if attendu != "auto" && ext != attendu {
            self.d.logger.warn("file", &format!("conteneur inattendu : attendu .{attendu}, obtenu .{ext} ({path})"));
        }
        None
    }

    fn handle_error(&mut self, id: &str, message: &str) {
        let Some(item) = self.d.db.get(id) else {
            self.tick();
            return;
        };
        if !matches!(item.status, DownloadStatus::Downloading | DownloadStatus::Processing) {
            self.tick();
            return;
        }
        let kind = classify_error(message);
        let low = message.to_lowercase();
        let client_count = self.d.ytdlp.fallback_client_count(&item.url);
        let s = self.settings();
        let rt = self.runtime.entry(id.into()).or_insert_with(|| Runtime { expected_streams: 1, ..Default::default() });

        let relance = |me: &mut Self| {
            me.d.db.set_status(id, DownloadStatus::Pending, None);
            me.emit_updated(id);
            me.tick();
        };
        if low.contains("unable to download video data") && low.contains("http error 403") && rt.stream_retries < STREAM_RETRY_MAX {
            rt.stream_retries += 1;
            let n = rt.stream_retries;
            self.d.logger.info("file", &format!("{} — flux coupé (403), reprise {n}/{STREAM_RETRY_MAX}", item.title));
            return relance(self);
        }
        if kind == ErrorKind::Crash && rt.stream_retries == 0 {
            rt.stream_retries += 1;
            self.d.logger.warn("file", &format!("{} — yt-dlp n'a pas démarré, nouvelle tentative", item.title));
            return relance(self);
        }
        if is_retriable(kind) && rt.client_index + 1 < client_count {
            rt.client_index += 1;
            return relance(self);
        }
        let plafond = s.auto_retry_max_attempts;
        if s.auto_retry_enabled && !is_permanent(kind) && rt.auto_retry_count < plafond {
            rt.auto_retry_count += 1;
            rt.client_index = 0;
            self.seq += 1;
            let gen = self.seq;
            rt.retry_gen = Some(gen);
            let n = rt.auto_retry_count;
            self.d.db.set_status(id, DownloadStatus::Error, Some(&format!("{RETRY_MESSAGE_PREFIX}{n}/{plafond}…")));
            self.emit_updated(id);
            let tx = self.tx.clone();
            let idc = id.to_string();
            let delay = Duration::from_secs(s.auto_retry_interval_sec as u64);
            tokio::spawn(async move {
                tokio::time::sleep(delay).await;
                let _ = tx.send(Msg::RetryDue { id: idc, gen });
            });
            self.tick();
            return;
        }
        self.release_cookies(id);
        self.d.db.set_status(id, DownloadStatus::Error, Some(&user_message(kind, message)));
        self.emit_updated(id);
        self.tick();
    }

    fn reject_degraded(&mut self, id: &str, height: u32, attendu: u32) {
        let Some(item) = self.d.db.get(id) else { return };
        let count = self.d.ytdlp.fallback_client_count(&item.url);
        let rt = self.runtime.entry(id.into()).or_default();
        if rt.client_index + 1 < count {
            rt.client_index += 1;
            self.d.db.set_status(id, DownloadStatus::Pending, None);
        } else {
            self.release_cookies(id);
            self.d.db.set_status(
                id,
                DownloadStatus::Error,
                Some(&format!("YouTube n’a proposé que du {height}p au lieu de {attendu}p. Réessayer dans quelques minutes.")),
            );
        }
        self.emit_updated(id);
        self.tick();
    }
}
