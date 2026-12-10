//! Types partagés entre le moteur et l'interface (ex-`shared/ipc.ts`).
//!
//! Les noms sérialisés restent en camelCase : `settings.json` garde le même
//! format que la version Electron.

use serde::{Deserialize, Serialize};

pub use crate::formats::{ActionType, AudioFormat, MediaProfile, VideoContainer};

/// Écran à l'origine d'une analyse : « Annuler » n'arrête que les siennes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AnalyzeScope {
    Home,
    Bulk,
}

/// Cible d'une conversion depuis « Mes fichiers ».
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConvertTarget {
    Mp3,
    M4a,
    Wav,
    Mp4,
}

impl ConvertTarget {
    pub fn as_str(self) -> &'static str {
        match self {
            ConvertTarget::Mp3 => "mp3",
            ConvertTarget::M4a => "m4a",
            ConvertTarget::Wav => "wav",
            ConvertTarget::Mp4 => "mp4",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "mp3" => Some(Self::Mp3),
            "m4a" => Some(Self::M4a),
            "wav" => Some(Self::Wav),
            "mp4" => Some(Self::Mp4),
            _ => None,
        }
    }
}

/// Caractéristiques d'un fichier, lues par ffprobe.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaProbe {
    pub duration_sec: Option<f64>,
    pub size_bytes: Option<u64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f64>,
    pub vcodec: Option<String>,
    pub acodec: Option<String>,
    /// Débit global en kbit/s.
    pub bitrate_kbps: Option<u64>,
    pub container: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateStatus {
    Idle,
    Checking,
    Available,
    Downloading,
    Ready,
    Error,
    None,
}

/// État des mises à jour de l'application.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UpdateState {
    pub status: UpdateStatus,
    pub version: Option<String>,
    pub progress: f64,
    pub message: Option<String>,
}

impl Default for UpdateState {
    fn default() -> Self {
        Self { status: UpdateStatus::Idle, version: None, progress: 0.0, message: None }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BinaryName {
    #[serde(rename = "yt-dlp")]
    YtDlp,
    #[serde(rename = "ffmpeg")]
    Ffmpeg,
    #[serde(rename = "ffprobe")]
    Ffprobe,
    #[serde(rename = "deno")]
    Deno,
}

impl BinaryName {
    pub fn as_str(self) -> &'static str {
        match self {
            BinaryName::YtDlp => "yt-dlp",
            BinaryName::Ffmpeg => "ffmpeg",
            BinaryName::Ffprobe => "ffprobe",
            BinaryName::Deno => "deno",
        }
    }
}

/// État d'un binaire géré par l'application.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BinaryStatus {
    pub name: BinaryName,
    pub installed: bool,
    pub version: Option<String>,
    pub path: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BinPhase {
    Download,
    Extract,
    Done,
}

/// Progression d'une installation de binaire.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BinProgress {
    pub binary: String,
    pub phase: BinPhase,
    pub received: Option<u64>,
    pub total: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum YtdlpChannel {
    Stable,
    Nightly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    System,
    Light,
    Dark,
}

/// Réglages persistés (`settings.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsData {
    /// Dossier de sortie ; `None` = <Téléchargements>/Downloady.
    pub download_dir: Option<String>,
    pub concurrency: u32,
    pub concurrent_fragments: u32,
    pub filename_template: String,
    pub ytdlp_channel: YtdlpChannel,
    pub auto_update_ytdlp: bool,
    pub auto_retry_enabled: bool,
    pub auto_retry_interval_sec: u32,
    pub auto_retry_max_attempts: u32,
    pub proxy: String,
    pub cookies_from_browser: String,
    pub youtube_client_fallback: bool,
    pub media_profile: MediaProfile,
    pub audio_format: AudioFormat,
    pub video_container: VideoContainer,
    /// Kio/s ; 0 = illimité.
    pub speed_limit_kbps: u32,
    pub embed_metadata: bool,
    pub embed_thumbnail: bool,
    pub sponsor_block_remove: bool,
    pub notify_on_complete: bool,
    pub minimize_to_tray: bool,
    pub theme: Theme,
    pub language: String,
}

impl Default for SettingsData {
    fn default() -> Self {
        Self {
            download_dir: None,
            concurrency: 3,
            concurrent_fragments: 4,
            filename_template: "%(title).200B [%(id)s].%(ext)s".into(),
            ytdlp_channel: YtdlpChannel::Stable,
            auto_update_ytdlp: true,
            auto_retry_enabled: false,
            auto_retry_interval_sec: 30,
            auto_retry_max_attempts: 3,
            proxy: String::new(),
            cookies_from_browser: String::new(),
            youtube_client_fallback: true,
            media_profile: MediaProfile::Compatible,
            audio_format: AudioFormat::Mp3,
            video_container: VideoContainer::Mp4,
            speed_limit_kbps: 0,
            embed_metadata: true,
            embed_thumbnail: false,
            sponsor_block_remove: false,
            notify_on_complete: true,
            minimize_to_tray: false,
            theme: Theme::Dark,
            language: "fr".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FormatKind {
    Video,
    Audio,
    Progressive,
}

/// Un format téléchargeable exposé par yt-dlp.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaFormat {
    pub format_id: String,
    pub ext: String,
    pub note: Option<String>,
    pub vcodec: Option<String>,
    pub acodec: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f64>,
    pub filesize: Option<u64>,
    pub tbr: Option<f64>,
    pub abr: Option<f64>,
    pub protocol: Option<String>,
    pub resolution: Option<String>,
    pub kind: FormatKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubtitleTrack {
    pub lang: String,
    pub name: String,
    pub auto: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaylistEntry {
    pub id: String,
    pub title: String,
    pub url: String,
    pub duration: Option<f64>,
}

/// Métadonnées d'une URL analysée.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaInfo {
    pub id: String,
    pub title: String,
    pub uploader: Option<String>,
    pub duration: Option<f64>,
    pub thumbnail: Option<String>,
    pub webpage_url: String,
    pub extractor: Option<String>,
    pub is_playlist: bool,
    pub playlist_count: Option<u64>,
    pub formats: Vec<MediaFormat>,
    pub subtitles: Vec<SubtitleTrack>,
    pub entries: Vec<PlaylistEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BulkStatus {
    Ok,
    Error,
}

/// Résultat léger d'analyse d'une URL en lot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BulkAnalyzeResult {
    pub url: String,
    pub status: BulkStatus,
    pub title: Option<String>,
    pub thumbnail: Option<String>,
    pub heights: Vec<u32>,
    pub has_audio: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaylistItem {
    pub url: String,
    pub title: String,
    pub duration: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaylistExpansion {
    pub title: String,
    pub entries: Vec<PlaylistItem>,
}

/// Requête de démarrage d'un téléchargement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadRequest {
    pub url: String,
    pub title: String,
    pub thumbnail: Option<String>,
    pub format_selector: String,
    pub ext: String,
    pub action_type: ActionType,
    pub subtitle_lang: Option<String>,
    /// « début-fin » en secondes ; `None` = média entier.
    pub section: Option<String>,
    /// Fichier cookies Netscape (interne seulement, jamais fourni par l'UI).
    #[serde(skip)]
    pub cookie_file: Option<String>,
    #[serde(skip)]
    pub user_agent: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DownloadStatus {
    Pending,
    Downloading,
    Paused,
    Processing,
    Completed,
    Error,
}

impl DownloadStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            DownloadStatus::Pending => "pending",
            DownloadStatus::Downloading => "downloading",
            DownloadStatus::Paused => "paused",
            DownloadStatus::Processing => "processing",
            DownloadStatus::Completed => "completed",
            DownloadStatus::Error => "error",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "pending" => Self::Pending,
            "downloading" => Self::Downloading,
            "paused" => Self::Paused,
            "processing" => Self::Processing,
            "completed" => Self::Completed,
            "error" => Self::Error,
            _ => return None,
        })
    }
    /// Le job occupe encore la file (ni terminé, ni en échec).
    pub fn is_active(self) -> bool {
        matches!(self, Self::Pending | Self::Downloading | Self::Paused | Self::Processing)
    }
}

/// Ligne de téléchargement telle que persistée et affichée.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadItem {
    pub id: String,
    pub url: String,
    pub title: String,
    pub thumbnail: Option<String>,
    pub ext: String,
    pub format_selector: String,
    /// video | audio | progressive | convert | trim | compress | import
    pub action_type: String,
    pub subtitle_lang: Option<String>,
    pub section: Option<String>,
    pub status: DownloadStatus,
    pub progress: f64,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub speed: Option<f64>,
    pub eta: Option<f64>,
    pub file_path: Option<String>,
    pub error_message: Option<String>,
    pub created_at: i64,
    pub completed_at: Option<i64>,
}

impl DownloadItem {
    /// Ligne d'édition (conversion, découpe, compression, import) : jamais confiée à yt-dlp.
    pub fn is_edit_row(&self) -> bool {
        matches!(self.action_type.as_str(), "convert" | "trim" | "compress")
            || self.format_selector.is_empty()
    }
}

/// Options de découpe.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrimRequest {
    pub start: f64,
    pub end: f64,
    pub fade_in: f64,
    pub fade_out: f64,
}

/// Progression poussée pendant un téléchargement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgress {
    pub id: String,
    pub status: DownloadStatus,
    pub progress: f64,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub speed: Option<f64>,
    pub eta: Option<f64>,
}

/// Instant présent en millisecondes depuis l'époque Unix.
pub fn now_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}
