//! Politique de codecs (ex-`shared/formats.ts`).
//!
//! Le profil « compatible » contraint le SÉLECTEUR (H.264 + AAC) et impose une
//! extraction audio ; le profil « max » laisse yt-dlp choisir les flux bruts.

use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaProfile {
    Compatible,
    Max,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AudioFormat {
    Mp3,
    M4a,
}

impl AudioFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            AudioFormat::Mp3 => "mp3",
            AudioFormat::M4a => "m4a",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VideoContainer {
    Mp4,
    Mkv,
}

impl VideoContainer {
    pub fn as_str(self) -> &'static str {
        match self {
            VideoContainer::Mp4 => "mp4",
            VideoContainer::Mkv => "mkv",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ActionType {
    Video,
    Audio,
    Progressive,
}

impl ActionType {
    pub fn as_str(self) -> &'static str {
        match self {
            ActionType::Video => "video",
            ActionType::Audio => "audio",
            ActionType::Progressive => "progressive",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "video" => Some(Self::Video),
            "audio" => Some(Self::Audio),
            "progressive" => Some(Self::Progressive),
            _ => None,
        }
    }
}

/// Hauteur maximale servie en H.264 par YouTube et la plupart des sites.
pub const H264_MAX_HEIGHT: u32 = 1080;

/// Convertir en H.264 après téléchargement ? Oui quand le profil compatible
/// demande explicitement plus que 1080p.
pub fn needs_h264_transcode(profile: MediaProfile, height: Option<u32>) -> bool {
    profile == MediaProfile::Compatible && height.map_or(false, |h| h > H264_MAX_HEIGHT)
}

/// Sélecteur vidéo. Ne jamais y ajouter de borne de hauteur implicite :
/// `YtDlp::apply_codec_policy` relit `height<=N` comme le choix de l'utilisateur.
pub fn build_video_selector(profile: MediaProfile, height: Option<u32>) -> String {
    let cap = height.map(|h| format!("[height<={h}]")).unwrap_or_default();
    if profile == MediaProfile::Max {
        return format!("bestvideo{cap}+bestaudio/best{cap}");
    }
    if needs_h264_transcode(profile, height) {
        let haut = format!("bestvideo{cap}[height>{H264_MAX_HEIGHT}]");
        return format!(
            "{haut}[dynamic_range=SDR]+bestaudio[ext=m4a]/{haut}+bestaudio[ext=m4a]/{haut}+bestaudio/{}",
            build_video_selector(profile, Some(H264_MAX_HEIGHT))
        );
    }
    // Le H.264 s'annonce « avc1… » (YouTube, Twitch VOD) ou « h264 » (TikTok).
    let h264 = "[vcodec~='^(avc|h264)']";
    // Vidéo verticale (TikTok, Shorts) : la hauteur dépasse la borne, la largeur non.
    let vertical = match height {
        Some(h) => format!("/bestvideo{h264}[width<={h}]+bestaudio[ext=m4a]/best{h264}[width<={h}]"),
        None => String::new(),
    };
    format!("bestvideo{h264}{cap}+bestaudio[ext=m4a]/best{h264}{cap}{vertical}/bestvideo{cap}+bestaudio/best{cap}")
}

/// Le codec vidéo annoncé est-il du H.264 ?
pub fn is_h264_codec(vcodec: Option<&str>) -> bool {
    match vcodec {
        Some(v) => {
            let l = v.to_ascii_lowercase();
            l.starts_with("avc") || l.starts_with("h264")
        }
        None => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prefer {
    Best,
    Worst,
}

/// Sélecteur audio : en compatible, l'AAC/m4a passe avant Opus.
pub fn build_audio_selector(profile: MediaProfile, prefer: Prefer) -> String {
    let (base, p) = match prefer {
        Prefer::Worst => ("worstaudio", "worst"),
        Prefer::Best => ("bestaudio", "best"),
    };
    if profile == MediaProfile::Max {
        return format!("{base}/{p}");
    }
    format!("{base}[ext=m4a]/{base}/{p}")
}

/// Conteneur de fusion (`--merge-output-format`) ; `None` pour l'audio seul.
pub fn merge_format_for(action: ActionType, profile: MediaProfile, container: VideoContainer) -> Option<&'static str> {
    if action == ActionType::Audio {
        return None;
    }
    Some(if profile == MediaProfile::Max { "mkv" } else { container.as_str() })
}

/// Extension attendue, pour l'affichage avant téléchargement.
pub fn expected_ext(action: ActionType, profile: MediaProfile, audio: AudioFormat, container: VideoContainer) -> String {
    if action == ActionType::Audio {
        return if profile == MediaProfile::Max { "auto".into() } else { audio.as_str().into() };
    }
    if profile == MediaProfile::Max { "mkv".into() } else { container.as_str().into() }
}

/// Le conteneur accepte-t-il une pochette intégrée ?
pub fn supports_embedded_thumbnail(ext: Option<&str>) -> bool {
    matches!(ext.map(|e| e.to_ascii_lowercase()).as_deref(), Some("mp4" | "mkv" | "m4a" | "mp3"))
}

static AUDIO_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)audio").unwrap());
static VIDEO_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)video|height|avc1").unwrap());

/// Un sélecteur ne demande-t-il QUE de l'audio ?
pub fn is_audio_only_selector(selector: &str) -> bool {
    AUDIO_RE.is_match(selector) && !VIDEO_RE.is_match(selector)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn h264_reconnu_selon_les_sites() {
        assert!(is_h264_codec(Some("avc1.64001F")));
        assert!(is_h264_codec(Some("h264")));
        assert!(!is_h264_codec(Some("h265")));
        assert!(!is_h264_codec(Some("bytevc1")));
        assert!(!is_h264_codec(Some("unknown")));
        assert!(!is_h264_codec(None));
    }

    #[test]
    fn selecteur_compatible_filtre_avc_et_h264() {
        assert!(build_video_selector(MediaProfile::Compatible, None).contains("[vcodec~='^(avc|h264)']"));
    }

    #[test]
    fn selecteur_sans_hauteur_sans_borne() {
        assert!(!build_video_selector(MediaProfile::Compatible, None).contains("height"));
    }

    #[test]
    fn selecteur_h264_vertical() {
        let s = build_video_selector(MediaProfile::Compatible, Some(1080));
        assert!(s.contains("[vcodec~='^(avc|h264)'][width<=1080]"));
        let i = s.find("[width<=1080]").unwrap();
        let repli = s.find("/bestvideo[height<=1080]+bestaudio").unwrap();
        assert!(i < repli);
    }

    #[test]
    fn selecteur_contient_aac() {
        let s = build_video_selector(MediaProfile::Compatible, Some(1080));
        assert!(s.contains("m4a"));
        assert!(s.contains("[height<=1080]"));
    }

    #[test]
    fn selecteur_audio_ecarte_opus() {
        assert_eq!(build_audio_selector(MediaProfile::Compatible, Prefer::Best), "bestaudio[ext=m4a]/bestaudio/best");
        assert_eq!(build_audio_selector(MediaProfile::Max, Prefer::Worst), "worstaudio/worst");
    }

    #[test]
    fn transcodage_au_dela_de_1080() {
        assert!(needs_h264_transcode(MediaProfile::Compatible, Some(1440)));
        assert!(!needs_h264_transcode(MediaProfile::Compatible, Some(1080)));
        assert!(!needs_h264_transcode(MediaProfile::Max, Some(2160)));
        let s = build_video_selector(MediaProfile::Compatible, Some(2160));
        assert!(s.starts_with("bestvideo[height<=2160][height>1080][dynamic_range=SDR]"));
    }

    #[test]
    fn extension_attendue() {
        assert_eq!(expected_ext(ActionType::Audio, MediaProfile::Compatible, AudioFormat::Mp3, VideoContainer::Mp4), "mp3");
        assert_eq!(expected_ext(ActionType::Audio, MediaProfile::Max, AudioFormat::Mp3, VideoContainer::Mp4), "auto");
        assert_eq!(expected_ext(ActionType::Video, MediaProfile::Max, AudioFormat::Mp3, VideoContainer::Mp4), "mkv");
        assert_eq!(merge_format_for(ActionType::Audio, MediaProfile::Compatible, VideoContainer::Mp4), None);
    }

    #[test]
    fn selecteur_audio_seul() {
        assert!(is_audio_only_selector("bestaudio/best"));
        assert!(!is_audio_only_selector("bestvideo+bestaudio"));
    }
}
