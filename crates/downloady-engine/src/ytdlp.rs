//! Pilotage de yt-dlp (ex-`YtDlp.ts`) : analyse, lots, playlists, téléchargement.

use crate::binaries::BinaryManager;
use crate::h264;
use crate::process::{run_to_end, CancelToken, Exit, Killer, Line, ProcessRunner, SpawnSpec};
use downloady_core::errors::{is_retriable, is_youtube, to_ytdlp_error, user_message, ErrorKind, YtDlpError};
use downloady_core::formats::{
    build_audio_selector, build_video_selector, is_audio_only_selector, needs_h264_transcode, supports_embedded_thumbnail, Prefer,
};
use downloady_core::{
    BulkAnalyzeResult, BulkStatus, FormatKind, MediaFormat, MediaInfo, MediaProfile, PlaylistEntry, PlaylistExpansion, PlaylistItem,
    SettingsData, SubtitleTrack,
};
use downloady_store::{Logger, SettingsStore};
use futures_util::StreamExt;
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;

pub const PROGRESS_TEMPLATE: &str = "download:DLPROG;%(progress.status)s;%(progress.downloaded_bytes)s;%(progress.total_bytes)s;%(progress.total_bytes_estimate)s;%(progress.speed)s;%(progress.eta)s;%(progress.fragment_index)s;%(progress.fragment_count)s";
const PROGRESS_PREFIX: &str = "DLPROG;";
const ANALYZE_TIMEOUT: Duration = Duration::from_secs(120);
const PLAYLIST_TIMEOUT: Duration = Duration::from_secs(180);
const BULK_CONCURRENCY: usize = 4;
const MAX_PATH_WINDOWS: usize = 260;
const MARGE_SUFFIXES: usize = 20;

/// Clients YouTube essayés en secours (le premier = défaut de yt-dlp).
pub const YT_CLIENT_FALLBACK: [&str; 4] = ["", "web_embedded", "tv,mweb", "android_vr,web_safari"];

#[derive(Debug, Clone, PartialEq)]
pub struct RawProgress {
    pub status: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub speed: Option<f64>,
    pub eta: Option<f64>,
}

fn num(v: Option<&str>) -> Option<f64> {
    let v = v?;
    if v.is_empty() || v == "NA" || v == "None" {
        return None;
    }
    v.parse::<f64>().ok().filter(|n| n.is_finite() && *n >= 0.0)
}

/// Décode une ligne DLPROG ; estime le total par fragments en HLS/DASH.
pub fn parse_progress(line: &str) -> Option<RawProgress> {
    let p: Vec<&str> = line.split(';').collect();
    let status = *p.get(1)?;
    let dl = num(p.get(2).copied()).unwrap_or(0.0);
    let mut total = num(p.get(3).copied()).or(num(p.get(4).copied()));
    if total.is_none() {
        if let (Some(i), Some(n)) = (num(p.get(7).copied()), num(p.get(8).copied())) {
            if i > 0.0 && n > 0.0 && dl > 0.0 {
                total = Some(dl * n / i.min(n));
            }
        }
    }
    Some(RawProgress {
        status: if status.is_empty() { "downloading".into() } else { status.into() },
        downloaded_bytes: dl as u64,
        total_bytes: total.map(|t| t.round() as u64),
        speed: num(p.get(5).copied()),
        eta: num(p.get(6).copied()),
    })
}

/// Valeur de `--trim-filenames` : plafond sur le CHEMIN COMPLET (ShellExecute refuse > 260).
pub fn trim_filenames_for(output_template: &str) -> usize {
    let dir = Path::new(output_template).parent().map(|d| d.to_string_lossy().chars().count()).unwrap_or(0);
    (dir + 40).max(MAX_PATH_WINDOWS - MARGE_SUFFIXES)
}

static BEST_WORST: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)best|worst").unwrap());
static WORST: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)worst").unwrap());
static HEIGHT_CAP: Lazy<Regex> = Lazy::new(|| Regex::new(r"height<=(\d+)").unwrap());
static SECTION_OK: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\d+(?:\.\d+)?-\d+(?:\.\d+)?$").unwrap());

fn height_of(selector: &str) -> Option<u32> {
    HEIGHT_CAP.captures(selector).and_then(|c| c[1].parse().ok()).filter(|h| *h > 0)
}

/// Dernier rempart : contraint les codecs selon le profil, sauf sélecteur explicite.
pub fn apply_codec_policy(selector: &str, audio_only: bool, profile: MediaProfile) -> String {
    if !BEST_WORST.is_match(selector) {
        return selector.to_string();
    }
    if audio_only {
        return build_audio_selector(profile, if WORST.is_match(selector) { Prefer::Worst } else { Prefer::Best });
    }
    build_video_selector(profile, height_of(selector))
}

fn speed_limit(s: &SettingsData) -> u32 {
    if s.speed_limit_kbps == 0 {
        0
    } else {
        s.speed_limit_kbps.clamp(1, 10_000_000)
    }
}

/// Arguments communs dérivés des réglages.
pub fn settings_args(s: &SettingsData, bin_dir: &Path, skip_cookies: bool) -> Vec<String> {
    let mut a = vec!["--ffmpeg-location".to_string(), bin_dir.to_string_lossy().to_string()];
    if !s.proxy.is_empty() {
        a.extend(["--proxy".into(), s.proxy.clone()]);
    }
    if !s.cookies_from_browser.is_empty() && !skip_cookies {
        a.extend(["--cookies-from-browser".into(), s.cookies_from_browser.clone()]);
    }
    // Avec une limite de débit, pas de fragments parallèles (la limite est par connexion).
    if s.concurrent_fragments > 1 && speed_limit(s) == 0 {
        a.extend(["--concurrent-fragments".into(), s.concurrent_fragments.to_string()]);
    }
    a
}

fn client_args(url: &str, client: &str) -> Vec<String> {
    if client.is_empty() || !is_youtube(url) {
        return vec![];
    }
    vec!["--extractor-args".into(), format!("youtube:player_client={client}")]
}

pub fn clients(url: &str, s: &SettingsData) -> Vec<&'static str> {
    if is_youtube(url) && s.youtube_client_fallback {
        YT_CLIENT_FALLBACK.to_vec()
    } else {
        vec![""]
    }
}

// ── Normalisation du JSON d'analyse ──

fn s_of(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}
fn f_of(v: &Value) -> Option<f64> {
    v.as_f64()
}
fn u_of(v: &Value) -> Option<u64> {
    v.as_f64().filter(|n| *n >= 0.0).map(|n| n as u64)
}

static YT_ID: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[\w-]{11}$").unwrap());

pub fn normalize(raw: &Value, url: &str) -> MediaInfo {
    let is_playlist = raw["_type"] == "playlist" || raw["entries"].is_array();
    let formats = raw["formats"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter(|f| !f["url"].is_null() || !f["format_id"].is_null())
                .filter(|f| f["protocol"] != "mhtml" && f["ext"] != "mhtml")
                .filter(|f| !(f["vcodec"] == "none" && f["acodec"] == "none"))
                .map(|f| {
                    let codec = |k: &str| f[k].as_str().filter(|c| *c != "none" && !c.is_empty()).map(String::from);
                    let (vc, ac) = (codec("vcodec"), codec("acodec"));
                    let kind = match (&vc, &ac) {
                        (Some(_), Some(_)) => FormatKind::Progressive,
                        (Some(_), None) => FormatKind::Video,
                        _ => FormatKind::Audio,
                    };
                    let height = u_of(&f["height"]).map(|h| h as u32);
                    let width = u_of(&f["width"]).map(|w| w as u32);
                    MediaFormat {
                        format_id: s_of(&f["format_id"]).unwrap_or_default(),
                        ext: f["ext"].as_str().unwrap_or("").to_string(),
                        note: f["format_note"].as_str().map(String::from),
                        vcodec: vc,
                        acodec: ac,
                        width,
                        height,
                        fps: f_of(&f["fps"]),
                        filesize: u_of(&f["filesize"]).or(u_of(&f["filesize_approx"])),
                        tbr: f_of(&f["tbr"]),
                        abr: f_of(&f["abr"]),
                        protocol: f["protocol"].as_str().map(String::from),
                        resolution: f["resolution"].as_str().map(String::from).or_else(|| {
                            height.map(|h| format!("{}x{h}", width.map(|w| w.to_string()).unwrap_or_else(|| "null".into())))
                        }),
                        kind,
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let mut subtitles = Vec::new();
    for (key, auto) in [("subtitles", false), ("automatic_captions", true)] {
        if let Some(obj) = raw[key].as_object() {
            for (lang, tracks) in obj {
                let name = tracks.get(0).and_then(|t| t["name"].as_str()).filter(|n| !n.is_empty()).unwrap_or(lang);
                subtitles.push(SubtitleTrack { lang: lang.clone(), name: name.to_string(), auto });
            }
        }
    }

    let id = s_of(&raw["id"]).unwrap_or_default();
    let youtube = raw["extractor_key"].as_str().map_or(false, |k| k.eq_ignore_ascii_case("youtube")) && YT_ID.is_match(&id);
    let thumbnail = if youtube {
        Some(format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg"))
    } else if let Some(last) = raw["thumbnails"].as_array().and_then(|t| t.last()) {
        last["url"].as_str().map(String::from)
    } else {
        raw["thumbnail"].as_str().map(String::from)
    };

    let entries = if is_playlist {
        raw["entries"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter(|e| e.is_object())
                    .map(|e| PlaylistEntry {
                        id: s_of(&e["id"]).unwrap_or_default(),
                        title: e["title"].as_str().unwrap_or("").into(),
                        url: e["url"].as_str().or(e["webpage_url"].as_str()).unwrap_or("").into(),
                        duration: f_of(&e["duration"]),
                    })
                    .collect()
            })
            .unwrap_or_default()
    } else {
        vec![]
    };

    MediaInfo {
        title: raw["title"].as_str().map(String::from).or_else(|| s_of(&raw["id"])).unwrap_or_else(|| "Sans titre".into()),
        id,
        uploader: raw["uploader"].as_str().or(raw["channel"].as_str()).map(String::from),
        duration: f_of(&raw["duration"]),
        thumbnail,
        webpage_url: raw["webpage_url"].as_str().unwrap_or(url).into(),
        extractor: raw["extractor_key"].as_str().or(raw["extractor"].as_str()).map(String::from),
        is_playlist,
        playlist_count: u_of(&raw["playlist_count"]),
        formats,
        subtitles,
        entries,
    }
}

pub fn expansion_of(raw: &Value) -> PlaylistExpansion {
    PlaylistExpansion {
        title: raw["title"].as_str().unwrap_or("Playlist").into(),
        entries: raw["entries"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter(|e| e.is_object())
                    .map(|e| PlaylistItem {
                        url: e["url"].as_str().or(e["webpage_url"].as_str()).unwrap_or("").into(),
                        title: e["title"].as_str().map(String::from).or_else(|| s_of(&e["id"])).unwrap_or_default(),
                        duration: f_of(&e["duration"]),
                    })
                    .filter(|e| !e.url.is_empty())
                    .collect()
            })
            .unwrap_or_default(),
    }
}

pub fn bulk_result(url: &str, r: &Result<MediaInfo, YtDlpError>) -> BulkAnalyzeResult {
    match r {
        Ok(info) => {
            let heights: BTreeSet<u32> = info
                .formats
                .iter()
                .filter(|f| matches!(f.kind, FormatKind::Video | FormatKind::Progressive))
                .filter_map(|f| f.height)
                .collect();
            BulkAnalyzeResult {
                url: url.into(),
                status: BulkStatus::Ok,
                title: Some(info.title.clone()),
                thumbnail: info.thumbnail.clone(),
                heights: heights.into_iter().rev().collect(),
                has_audio: info.formats.iter().any(|f| matches!(f.kind, FormatKind::Audio | FormatKind::Progressive)),
                error: None,
            }
        }
        Err(e) => BulkAnalyzeResult {
            url: url.into(),
            status: BulkStatus::Error,
            title: None,
            thumbnail: None,
            heights: vec![],
            has_audio: false,
            error: Some(e.message.clone()),
        },
    }
}

// ── Téléchargement ──

#[derive(Debug, Clone, Default)]
pub struct StartOptions {
    pub url: String,
    pub format_selector: String,
    pub output_template: String,
    pub merge_format: Option<String>,
    pub audio_only: Option<bool>,
    pub subtitle_lang: Option<String>,
    pub section: Option<String>,
    pub client_index: usize,
    pub cookie_file: Option<String>,
    pub user_agent: Option<String>,
}

/// Post-traitements de confort : ils ne doivent jamais coûter un téléchargement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Confort {
    pub thumbnail: bool,
    pub sponsorblock: bool,
}

/// Arguments complets d'un téléchargement (fonction pure, testée).
pub fn build_download_args(o: &StartOptions, s: &SettingsData, bin_dir: &Path, confort: Confort, encoder: &[String]) -> Vec<String> {
    let profile = s.media_profile;
    let cl = clients(&o.url, s);
    let client = cl[o.client_index.min(cl.len() - 1)];
    let audio_only = o.audio_only.unwrap_or_else(|| is_audio_only_selector(&o.format_selector));
    let selector = apply_codec_policy(&o.format_selector, audio_only, profile);
    let limite = speed_limit(s);
    let mut a: Vec<String> = [
        "--newline",
        "--encoding",
        "utf-8",
        "--progress",
        "--progress-template",
        PROGRESS_TEMPLATE,
        "--print",
        "after_move:DLFILE;%(filepath)s",
        "--print",
        "before_dl:DLTEMP;%(filename)s",
        "--print",
        "before_dl:DLRES;%(height)s",
    ]
    .iter()
    .map(|x| x.to_string())
    .collect();
    a.extend(["--trim-filenames".into(), trim_filenames_for(&o.output_template).to_string(), "-f".into(), selector.clone()]);
    a.extend(
        ["--no-playlist", "-c", "--retries", "10", "--fragment-retries", "20", "--retry-sleep", "exp=1:20", "--retry-sleep", "fragment:exp=1:10"]
            .iter()
            .map(|x| x.to_string()),
    );
    a.extend(settings_args(s, bin_dir, o.cookie_file.is_some()));
    a.extend(client_args(&o.url, client));
    a.extend(["-o".into(), o.output_template.clone()]);
    if audio_only && profile == MediaProfile::Compatible {
        a.extend(["-x".into(), "--audio-format".into(), s.audio_format.as_str().into(), "--audio-quality".into(), "0".into()]);
    }
    let conversion = !audio_only && needs_h264_transcode(profile, height_of(&selector));
    if conversion {
        let cible = if o.merge_format.as_deref() == Some("mkv") { "mkv" } else { "mp4" };
        let mut pp: Vec<String> = encoder.to_vec();
        pp.extend(["-c:a", "aac", "-b:a", "192k"].iter().map(|x| x.to_string()));
        a.extend([
            "--merge-output-format".into(),
            "mkv".into(),
            "--recode-video".into(),
            cible.into(),
            "--postprocessor-args".into(),
            format!("VideoConvertor:{}", pp.join(" ")),
        ]);
    } else if let (Some(m), false) = (&o.merge_format, audio_only) {
        a.extend(["--merge-output-format".into(), m.clone()]);
    }
    if let Some(l) = o.subtitle_lang.as_deref().filter(|l| !l.is_empty()) {
        a.extend(["--write-subs".into(), "--sub-langs".into(), l.into(), "--embed-subs".into()]);
    }
    if let Some(sec) = o.section.as_deref().filter(|s| SECTION_OK.is_match(s)) {
        a.extend(["--download-sections".into(), format!("*{sec}")]);
    }
    if limite > 0 {
        a.extend(["--limit-rate".into(), format!("{limite}K")]);
    }
    if s.embed_metadata {
        a.push("--embed-metadata".into());
    }
    if let Some(c) = &o.cookie_file {
        a.extend(["--cookies".into(), c.clone()]);
    }
    if let Some(ua) = &o.user_agent {
        a.extend(["--user-agent".into(), ua.clone()]);
    }
    if confort.thumbnail {
        a.extend(["--embed-thumbnail".into(), "--convert-thumbnails".into(), "jpg".into()]);
    }
    if confort.sponsorblock {
        a.extend(["--sponsorblock-remove".into(), "sponsor".into()]);
    }
    a.extend(["--".into(), o.url.clone()]);
    a
}

/// Confort demandé pour ce téléchargement.
pub fn confort_for(o: &StartOptions, s: &SettingsData) -> Confort {
    let audio_only = o.audio_only.unwrap_or_else(|| is_audio_only_selector(&o.format_selector));
    let container = if audio_only {
        if s.media_profile == MediaProfile::Compatible {
            Some(s.audio_format.as_str().to_string())
        } else {
            None
        }
    } else {
        o.merge_format.clone()
    };
    Confort {
        thumbnail: s.embed_thumbnail && supports_embedded_thumbnail(container.as_deref()),
        sponsorblock: s.sponsor_block_remove && is_youtube(&o.url),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum DlEvent {
    Progress(RawProgress),
    FilePath(String),
    TempPath(String),
    Resolution(u32),
    Warning(String),
    Done,
    Error(String),
}

/// Décode une ligne de sortie standard.
pub fn line_event(line: &str) -> Option<DlEvent> {
    let line = line.trim();
    if line.starts_with(PROGRESS_PREFIX) {
        return parse_progress(line).map(DlEvent::Progress);
    }
    if let Some(p) = line.strip_prefix("DLFILE;") {
        return Some(DlEvent::FilePath(p.trim().into()));
    }
    if let Some(h) = line.strip_prefix("DLRES;") {
        return h.trim().parse::<f64>().ok().filter(|h| *h > 0.0).map(|h| DlEvent::Resolution(h as u32));
    }
    if let Some(t) = line.strip_prefix("DLTEMP;") {
        let t = t.trim();
        if !t.is_empty() && t != "NA" {
            return Some(DlEvent::TempPath(t.into()));
        }
    }
    None
}

/// Téléchargement en cours.
#[derive(Clone)]
pub struct DownloadHandle {
    killed: Arc<AtomicBool>,
    current: Arc<Mutex<Option<Killer>>>,
    closed: watch::Receiver<bool>,
}

impl DownloadHandle {
    /// Après un kill, plus aucun événement Done/Error n'est émis.
    pub fn kill(&self) {
        self.killed.store(true, Ordering::SeqCst);
        if let Some(k) = self.current.lock().unwrap().as_ref() {
            k.kill();
        }
    }
    /// Résolu quand le processus est réellement mort.
    pub async fn closed(&self) {
        let mut rx = self.closed.clone();
        let _ = rx.wait_for(|v| *v).await;
    }
}

fn tail_push(tail: &mut String, s: &str, max: usize) {
    tail.push_str(s);
    tail.push('\n');
    let n = tail.chars().count();
    if n > max {
        *tail = tail.chars().skip(n - max).collect();
    }
}

/// Réparation d'un yt-dlp qui ne démarre plus ; remplaçable dans les tests.
pub type RepairHook = Arc<dyn Fn() + Send + Sync>;

pub struct YtDlp {
    pub bin: Arc<BinaryManager>,
    settings: Arc<SettingsStore>,
    runner: Arc<dyn ProcessRunner>,
    logger: Arc<Logger>,
    repair: Mutex<Option<RepairHook>>,
}

impl YtDlp {
    pub fn new(bin: Arc<BinaryManager>, settings: Arc<SettingsStore>, runner: Arc<dyn ProcessRunner>, logger: Arc<Logger>) -> Self {
        Self { bin, settings, runner, logger, repair: Mutex::new(None) }
    }

    /// Remplace la mise à jour réseau utilisée pour réparer yt-dlp.
    pub fn set_repair_hook(&self, hook: RepairHook) {
        *self.repair.lock().unwrap() = Some(hook);
    }

    fn spec(&self, args: Vec<String>) -> SpawnSpec {
        SpawnSpec { exe: self.bin.ytdlp_path(), args, path_prepend: Some(self.bin.dir().to_path_buf()), ..Default::default() }
    }

    pub fn fallback_client_count(&self, url: &str) -> usize {
        clients(url, &self.settings.get_all()).len()
    }

    async fn exec_json(&self, scope: &str, url: &str, args: Vec<String>, timeout: Duration, cancel: Option<&CancelToken>) -> Result<Value, YtDlpError> {
        let annule = || YtDlpError::new(ErrorKind::Unknown, "Analyse annulée.");
        if cancel.map_or(false, |c| c.is_cancelled()) {
            return Err(annule());
        }
        let exe = self.bin.ytdlp_path();
        self.logger.command(scope, &exe.to_string_lossy(), &args);
        let out = {
            let _lease = self.bin.acquire_ytdlp();
            run_to_end(&*self.runner, self.spec(args), timeout, cancel).await
        };
        if out.cancelled {
            return Err(annule());
        }
        if !out.ok() {
            let detail = if out.stderr.trim().is_empty() { format!("{:?}", out.exit) } else { out.stderr.trim().to_string() };
            self.logger.error(scope, &format!("{url} — {detail}"));
            if out.timed_out {
                return Err(YtDlpError::new(ErrorKind::Timeout, user_message(ErrorKind::Timeout, "")));
            }
            if let Exit::SpawnFailed(m) = &out.exit {
                if m.contains("ENOENT") {
                    return Err(YtDlpError::new(ErrorKind::Binary, user_message(ErrorKind::Binary, "")));
                }
                return Err(to_ytdlp_error(m));
            }
            return Err(to_ytdlp_error(&detail));
        }
        serde_json::from_str::<Value>(&out.stdout).map_err(|_| {
            self.logger.error(scope, &format!("{url} — JSON illisible ({} caractères)", out.stdout.len()));
            YtDlpError::new(ErrorKind::Unknown, "Réponse de yt-dlp illisible. Réessaie, ou mets yt-dlp à jour.")
        })
    }

    /// Un yt-dlp qui meurt au démarrage est réparé, puis relancé une fois.
    async fn run_json(&self, scope: &str, url: &str, args: Vec<String>, timeout: Duration, cancel: Option<&CancelToken>) -> Result<Value, YtDlpError> {
        match self.exec_json(scope, url, args.clone(), timeout, cancel).await {
            Err(e) if e.kind == ErrorKind::Crash && !cancel.map_or(false, |c| c.is_cancelled()) => {
                let hook = self.repair.lock().unwrap().clone();
                match hook {
                    Some(h) => h(),
                    None => {
                        if let Err(err) = self.bin.update_ytdlp(self.settings.get_all().ytdlp_channel).await {
                            self.logger.warn(scope, &format!("réparation de yt-dlp impossible : {err}"));
                        }
                    }
                }
                self.exec_json(scope, url, args, timeout, cancel).await
            }
            r => r,
        }
    }

    /// Analyse une URL, en essayant les clients YouTube de secours.
    pub async fn analyze(&self, url: &str, cancel: Option<&CancelToken>) -> Result<MediaInfo, YtDlpError> {
        let url = downloady_core::validation::assert_safe_url(url).map_err(|m| YtDlpError::new(ErrorKind::Unknown, m))?;
        if self.bin.has_ffmpeg() {
            let (r, ff, log) = (self.runner.clone(), self.bin.ffmpeg_path(), self.logger.clone());
            tokio::spawn(async move {
                if let Some(nom) = h264::detect(&*r, &ff).await {
                    log.info("ffmpeg", &format!("encodeur H.264 retenu pour les conversions : {nom}"));
                }
            });
        }
        let s = self.settings.get_all();
        let mut last = None;
        for client in clients(&url, &s) {
            let mut args: Vec<String> = ["--dump-single-json", "--flat-playlist", "--encoding", "utf-8", "--no-warnings", "--no-playlist"]
                .iter()
                .map(|x| x.to_string())
                .collect();
            args.extend(settings_args(&s, self.bin.dir(), false));
            args.extend(client_args(&url, client));
            args.extend(["--".into(), url.clone()]);
            match self.run_json("yt-dlp/analyze", &url, args, ANALYZE_TIMEOUT, cancel).await {
                Ok(raw) => return Ok(normalize(&raw, &url)),
                Err(e) => {
                    let stop = !is_retriable(e.kind) || cancel.map_or(false, |c| c.is_cancelled());
                    last = Some(e);
                    if stop {
                        break;
                    }
                }
            }
        }
        Err(last.unwrap_or_else(|| YtDlpError::new(ErrorKind::Unknown, "Analyse impossible")))
    }

    /// Analyse un lot (4 à la fois) ; les résultats gardent l'ordre reçu.
    pub async fn analyze_many(&self, urls: &[String], on_result: &(dyn Fn(usize, BulkAnalyzeResult) + Send + Sync), cancel: Option<&CancelToken>) -> Vec<BulkAnalyzeResult> {
        let mut positions: HashMap<String, Vec<usize>> = HashMap::new();
        let mut uniques = Vec::new();
        for (i, u) in urls.iter().enumerate() {
            let e = positions.entry(u.clone()).or_default();
            if e.is_empty() {
                uniques.push(u.clone());
            }
            e.push(i);
        }
        let mut results: Vec<Option<BulkAnalyzeResult>> = vec![None; urls.len()];
        let mut stream = futures_util::stream::iter(uniques.into_iter().map(|u| async move {
            let r = if cancel.map_or(false, |c| c.is_cancelled()) {
                Err(YtDlpError::new(ErrorKind::Unknown, "Analyse annulée."))
            } else {
                self.analyze(&u, cancel).await
            };
            (u, r)
        }))
        .buffer_unordered(BULK_CONCURRENCY);
        while let Some((u, r)) = stream.next().await {
            let res = bulk_result(&u, &r);
            for &i in &positions[&u] {
                on_result(i, res.clone());
                results[i] = Some(res.clone());
            }
        }
        results.into_iter().map(|r| r.expect("résultat")).collect()
    }

    pub async fn expand_playlist(&self, url: &str, cancel: Option<&CancelToken>) -> Result<PlaylistExpansion, YtDlpError> {
        let url = downloady_core::validation::assert_safe_url(url).map_err(|m| YtDlpError::new(ErrorKind::Unknown, m))?;
        let s = self.settings.get_all();
        let mut args: Vec<String> = ["--flat-playlist", "--dump-single-json", "--encoding", "utf-8", "--no-warnings"].iter().map(|x| x.to_string()).collect();
        args.extend(settings_args(&s, self.bin.dir(), false));
        args.extend(["--".into(), url.clone()]);
        let raw = self.run_json("yt-dlp/playlist", &url, args, PLAYLIST_TIMEOUT, cancel).await?;
        Ok(expansion_of(&raw))
    }

    /// Démarre un téléchargement ; `sink` reçoit les événements, au plus un Done/Error.
    pub fn start(&self, o: StartOptions, sink: impl Fn(DlEvent) + Send + Sync + 'static) -> Result<DownloadHandle, String> {
        downloady_core::validation::assert_safe_url(&o.url)?;
        let s = self.settings.get_all();
        let mut confort = confort_for(&o, &s);
        let killed = Arc::new(AtomicBool::new(false));
        let current: Arc<Mutex<Option<Killer>>> = Arc::new(Mutex::new(None));
        let (ctx, crx) = watch::channel(false);
        let handle = DownloadHandle { killed: killed.clone(), current: current.clone(), closed: crx };
        let lease = self.bin.acquire_ytdlp();
        let runner = self.runner.clone();
        let logger = self.logger.clone();
        let exe: PathBuf = self.bin.ytdlp_path();
        let bin_dir = self.bin.dir().to_path_buf();
        tokio::spawn(async move {
            let _lease = lease;
            loop {
                if killed.load(Ordering::SeqCst) {
                    break;
                }
                let args = build_download_args(&o, &s, &bin_dir, confort, &h264::encoder_args());
                logger.command("yt-dlp/download", &exe.to_string_lossy(), &args);
                let mut p = runner.spawn(SpawnSpec { exe: exe.clone(), args, path_prepend: Some(bin_dir.clone()), ..Default::default() });
                *current.lock().unwrap() = Some(p.killer.clone());
                if killed.load(Ordering::SeqCst) {
                    p.killer.kill();
                }
                let mut tail = String::new();
                let mut warnings: Vec<String> = Vec::new();
                while let Some(l) = p.lines.recv().await {
                    match l {
                        Line::Out(s) => {
                            if let Some(ev) = line_event(&s) {
                                if !killed.load(Ordering::SeqCst) {
                                    sink(ev);
                                }
                            }
                        }
                        Line::Err(s) => {
                            tail_push(&mut tail, &s, 4000);
                            let t = s.trim();
                            if t.starts_with("WARNING:") && warnings.len() < 20 && !warnings.iter().any(|w| w == t) {
                                warnings.push(t.to_string());
                            }
                        }
                    }
                }
                let exit = p.exit.await.unwrap_or(Exit::Killed);
                if killed.load(Ordering::SeqCst) || exit == Exit::Killed {
                    break;
                }
                let code = match exit {
                    Exit::SpawnFailed(m) => {
                        logger.error("yt-dlp/download", &format!("{} — {m}", o.url));
                        sink(DlEvent::Error(m));
                        break;
                    }
                    Exit::Code(c) => c,
                    Exit::Killed => break,
                };
                if code != 0 {
                    let erreurs: Vec<&str> = tail.lines().filter(|l| l.trim().starts_with("ERROR:")).collect();
                    let erreurs = erreurs.join("\n");
                    let low = erreurs.to_lowercase();
                    let fautif = if confort.sponsorblock && low.contains("sponsorblock") {
                        confort.sponsorblock = false;
                        Some("sponsorblock")
                    } else if confort.thumbnail && (low.contains("thumbnail") || low.contains("postprocessing") || low.contains("conversion failed")) {
                        confort.thumbnail = false;
                        Some("thumbnail")
                    } else {
                        None
                    };
                    if let Some(f) = fautif {
                        let m = format!("Option « {f} » abandonnée après échec, nouvelle tentative sans elle.\n{erreurs}");
                        logger.warn("yt-dlp/download", &format!("{}\n{m}", o.url));
                        sink(DlEvent::Warning(m));
                        continue;
                    }
                }
                if !warnings.is_empty() {
                    let m = warnings.join("\n");
                    logger.warn("yt-dlp/download", &format!("{}\n{m}", o.url));
                    sink(DlEvent::Warning(m));
                }
                if code == 0 {
                    logger.info("yt-dlp/download", &format!("terminé (code 0) — {}", o.url));
                    sink(DlEvent::Done);
                } else {
                    logger.error("yt-dlp/download", &format!("code {code} — {}\n{}", o.url, tail.trim()));
                    let t = tail.trim();
                    sink(DlEvent::Error(if t.is_empty() { format!("yt-dlp a quitté avec le code {code}") } else { t.to_string() }));
                }
                break;
            }
            let _ = ctx.send(true);
        });
        Ok(handle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::{FakeRunner, FakeScript, Line};
    use std::sync::atomic::AtomicUsize;

    const PLANTAGE: &str = "Traceback (most recent call last):\nzlib.error: Error -3 while decompressing data: incorrect header check";

    fn outils(dir: &std::path::Path, runner: Arc<FakeRunner>) -> (YtDlp, Arc<AtomicUsize>) {
        let logger = Arc::new(Logger::null());
        let bin = Arc::new(BinaryManager::new(dir.join("bin"), runner.clone(), logger.clone()));
        let settings = Arc::new(SettingsStore::open(dir.join("settings.json"), logger.clone()));
        let y = YtDlp::new(bin, settings, runner, logger);
        let reparations = Arc::new(AtomicUsize::new(0));
        let r2 = reparations.clone();
        y.set_repair_hook(Arc::new(move || {
            r2.fetch_add(1, Ordering::SeqCst);
        }));
        (y, reparations)
    }

    fn plante() -> FakeScript {
        FakeScript { lines: vec![Line::Err(PLANTAGE.into())], exit: Exit::Code(1), hold: Duration::ZERO }
    }

    #[tokio::test]
    async fn ytdlp_mort_repare_puis_reussite() {
        let dir = tempfile::tempdir().unwrap();
        let n = Arc::new(AtomicUsize::new(0));
        let n2 = n.clone();
        let runner = Arc::new(FakeRunner::new(move |_| {
            if n2.fetch_add(1, Ordering::SeqCst) == 0 {
                plante()
            } else {
                FakeScript::ok(vec![Line::Out(r#"{"id":"x","title":"Titre","webpage_url":"https://example.com/v","formats":[]}"#.into())])
            }
        }));
        let (y, reparations) = outils(dir.path(), runner);
        let info = y.analyze("https://example.com/v", None).await.unwrap();
        assert_eq!(info.title, "Titre");
        assert_eq!(reparations.load(Ordering::SeqCst), 1);
        assert_eq!(y.bin.ytdlp_users(), 0);
    }

    #[tokio::test]
    async fn deux_plantages_erreur_crash_une_reparation() {
        let dir = tempfile::tempdir().unwrap();
        let runner = Arc::new(FakeRunner::new(|_| plante()));
        let (y, reparations) = outils(dir.path(), runner.clone());
        let e = y.analyze("https://example.com/v", None).await.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Crash);
        assert!(e.message.starts_with("yt-dlp n’a pas pu démarrer"), "{}", e.message);
        assert_eq!(reparations.load(Ordering::SeqCst), 1);
        assert_eq!(runner.calls().len(), 2);
        assert_eq!(y.bin.ytdlp_users(), 0);
    }

    #[tokio::test]
    async fn start_garde_le_bail_jusqu_a_la_fermeture() {
        let dir = tempfile::tempdir().unwrap();
        let runner = Arc::new(FakeRunner::new(|_| FakeScript { lines: vec![], exit: Exit::Code(0), hold: Duration::from_secs(30) }));
        let (y, _) = outils(dir.path(), runner);
        let o = StartOptions {
            url: "https://example.com/v".into(),
            format_selector: "best".into(),
            output_template: dir.path().join("%(title)s.%(ext)s").to_string_lossy().into(),
            merge_format: None,
            audio_only: Some(false),
            subtitle_lang: None,
            section: None,
            client_index: 0,
            cookie_file: None,
            user_agent: None,
        };
        let h = y.start(o, |_| {}).unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(y.bin.ytdlp_users(), 1);
        h.kill();
        h.closed().await;
        for _ in 0..100 {
            if y.bin.ytdlp_users() == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(y.bin.ytdlp_users(), 0);
    }

    use serde_json::json;

    #[test]
    fn progression() {
        let p = parse_progress("DLPROG;downloading;500;NA;NA;100.5;3;5;10").unwrap();
        assert_eq!(p.total_bytes, Some(1000));
        assert_eq!(p.speed, Some(100.5));
        let q = parse_progress("DLPROG;finished;10;20;NA;NA;NA;NA;NA").unwrap();
        assert_eq!((q.status.as_str(), q.total_bytes), ("finished", Some(20)));
        assert!(parse_progress("DLPROG").is_none());
        assert_eq!(line_event("DLTEMP;NA"), None);
        assert_eq!(line_event("DLRES;1080"), Some(DlEvent::Resolution(1080)));
    }

    #[test]
    fn politique_de_codecs() {
        assert_eq!(apply_codec_policy("137+140", false, MediaProfile::Compatible), "137+140");
        assert_eq!(
            apply_codec_policy("bestvideo[height<=720]+bestaudio/best", false, MediaProfile::Compatible),
            build_video_selector(MediaProfile::Compatible, Some(720))
        );
        assert_eq!(apply_codec_policy("worstaudio", true, MediaProfile::Max), "worstaudio/worst");
        assert_eq!(trim_filenames_for("C:\\x\\%(title)s.%(ext)s"), 240);
    }

    #[test]
    fn arguments_de_telechargement() {
        let mut s = SettingsData::default();
        s.speed_limit_kbps = 500;
        s.concurrent_fragments = 4;
        s.embed_thumbnail = true;
        let o = StartOptions {
            url: "https://www.youtube.com/watch?v=abcdefghijk".into(),
            format_selector: build_video_selector(MediaProfile::Compatible, Some(2160)),
            output_template: "C:\\out\\%(title)s.%(ext)s".into(),
            merge_format: Some("mp4".into()),
            section: Some("10-20".into()),
            ..Default::default()
        };
        let c = confort_for(&o, &s);
        assert!(c.thumbnail);
        let a = build_download_args(&o, &s, Path::new("C:\\bin"), c, &h264::logiciel());
        let j = a.join(" ");
        assert!(j.contains("--recode-video mp4"));
        assert!(j.contains("--limit-rate 500K"));
        assert!(!j.contains("--concurrent-fragments"));
        assert!(j.contains("--download-sections *10-20"));
        assert!(j.contains("--embed-thumbnail"));
        assert_eq!(&a[a.len() - 2..], &["--".to_string(), o.url.clone()]);
    }

    #[test]
    fn normalisation() {
        let raw = json!({
            "id": "abcdefghijk", "extractor_key": "Youtube", "title": "T",
            "formats": [
                {"format_id": "137", "vcodec": "avc1", "acodec": "none", "height": 1080, "width": 1920},
                {"format_id": "140", "vcodec": "none", "acodec": "mp4a"},
                {"format_id": "sb", "vcodec": "none", "acodec": "none"},
                {"format_id": "m", "ext": "mhtml", "protocol": "mhtml"}
            ],
            "subtitles": {"fr": [{"name": "Français"}]}
        });
        let m = normalize(&raw, "u");
        assert_eq!(m.formats.len(), 2);
        assert_eq!(m.thumbnail.as_deref(), Some("https://i.ytimg.com/vi/abcdefghijk/mqdefault.jpg"));
        assert_eq!(m.subtitles[0].name, "Français");
        let b = bulk_result("u", &Ok(m));
        assert_eq!((b.heights, b.has_audio), (vec![1080], true));
        let pl = expansion_of(&json!({"title": "P", "entries": [null, {"url": "https://a", "id": "1"}, {"id": "2"}]}));
        assert_eq!(pl.entries.len(), 1);
    }
}
