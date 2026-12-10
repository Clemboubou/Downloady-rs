//! Filtrage et normalisation des réglages (ex-`Settings.sanitize/normalize`).
//!
//! Un patch est un objet JSON : chaque clé est vérifiée séparément, une valeur
//! refusée laisse l'ancienne en place et est signalée dans `refused`.

use crate::formats::{AudioFormat, MediaProfile, VideoContainer};
use crate::types::{SettingsData, Theme, YtdlpChannel};
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{Map, Value};

static PROXY_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^(https?|socks4a?|socks5h?)://\S+$").unwrap());
pub const SPEED_LIMIT_MAX_KBPS: u32 = 1_000_000;
pub const BROWSERS: [&str; 8] = ["", "firefox", "chrome", "edge", "brave", "chromium", "opera", "vivaldi"];

/// Un segment « .. » sortirait du dossier de sortie.
pub fn contient_remontee(p: &str) -> bool {
    p.split(['\\', '/']).any(|seg| seg == "..")
}

/// Chemin absolu Windows (`C:\…`, `\\serveur\…`) ou POSIX (`/…`).
pub fn is_absolute(p: &str) -> bool {
    let b = p.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/'))
        || p.starts_with("\\\\")
        || p.starts_with('/')
        || p.starts_with('\\')
}

/// Résultat d'un filtrage : les valeurs acceptées et les clés refusées.
#[derive(Debug, Default)]
pub struct Sanitized {
    pub accepted: Map<String, Value>,
    pub refused: Vec<String>,
}

fn enum_ok(key: &str, v: &str) -> bool {
    match key {
        "ytdlpChannel" => matches!(v, "stable" | "nightly"),
        "cookiesFromBrowser" => BROWSERS.contains(&v),
        "mediaProfile" => matches!(v, "compatible" | "max"),
        "audioFormat" => matches!(v, "mp3" | "m4a"),
        "videoContainer" => matches!(v, "mp4" | "mkv"),
        "theme" => matches!(v, "system" | "light" | "dark"),
        "language" => matches!(v, "fr" | "en"),
        _ => false,
    }
}

const NUMBERS: [&str; 5] = ["concurrency", "concurrentFragments", "autoRetryIntervalSec", "autoRetryMaxAttempts", "speedLimitKbps"];
const BOOLS: [&str; 8] = [
    "autoUpdateYtdlp",
    "autoRetryEnabled",
    "youtubeClientFallback",
    "embedMetadata",
    "embedThumbnail",
    "sponsorBlockRemove",
    "notifyOnComplete",
    "minimizeToTray",
];
const ENUMS: [&str; 7] = ["ytdlpChannel", "cookiesFromBrowser", "mediaProfile", "audioFormat", "videoContainer", "theme", "language"];

/// Filtre un patch clé par clé. Les clés inconnues sont ignorées.
pub fn sanitize(patch: &Value) -> Sanitized {
    let mut out = Sanitized::default();
    let Some(src) = patch.as_object() else { return out };
    let refuse = |k: &str, out: &mut Sanitized| out.refused.push(k.to_string());

    if let Some(v) = src.get("downloadDir") {
        match v {
            Value::Null => {
                out.accepted.insert("downloadDir".into(), Value::Null);
            }
            Value::String(s) if s.is_empty() => {
                out.accepted.insert("downloadDir".into(), Value::Null);
            }
            Value::String(s) if is_absolute(s) && !contient_remontee(s) => {
                out.accepted.insert("downloadDir".into(), v.clone());
            }
            _ => refuse("downloadDir", &mut out),
        }
    }
    if let Some(v) = src.get("filenameTemplate") {
        match v.as_str() {
            Some(s) if s.contains("%(ext)s") && !is_absolute(s) && !contient_remontee(s) => {
                out.accepted.insert("filenameTemplate".into(), v.clone());
            }
            _ => refuse("filenameTemplate", &mut out),
        }
    }
    if let Some(v) = src.get("proxy") {
        match v.as_str() {
            Some(s) if s.trim().is_empty() || PROXY_RE.is_match(s.trim()) => {
                out.accepted.insert("proxy".into(), Value::String(s.trim().to_string()));
            }
            _ => refuse("proxy", &mut out),
        }
    }
    for k in NUMBERS {
        if let Some(v) = src.get(k) {
            match v.as_f64() {
                Some(n) if n.is_finite() => {
                    out.accepted.insert(k.into(), v.clone());
                }
                _ => refuse(k, &mut out),
            }
        }
    }
    for k in BOOLS {
        if let Some(v) = src.get(k) {
            if v.is_boolean() {
                out.accepted.insert(k.into(), v.clone());
            } else {
                refuse(k, &mut out);
            }
        }
    }
    for k in ENUMS {
        if let Some(v) = src.get(k) {
            match v.as_str() {
                Some(s) if enum_ok(k, s) => {
                    out.accepted.insert(k.into(), v.clone());
                }
                _ => refuse(k, &mut out),
            }
        }
    }
    out
}

fn clamp(v: Option<&Value>, lo: u32, hi: u32, def: u32) -> u32 {
    match v.and_then(Value::as_f64) {
        Some(n) if n.is_finite() => (n.round().max(lo as f64).min(hi as f64)) as u32,
        _ => def,
    }
}

/// Fusionne `base` et un patch déjà filtré, puis borne chaque valeur.
pub fn apply(base: &SettingsData, accepted: &Map<String, Value>) -> SettingsData {
    let d = SettingsData::default();
    let mut s = base.clone();
    let get = |k: &str| accepted.get(k);
    let b = |k: &str, cur: bool| get(k).and_then(Value::as_bool).unwrap_or(cur);
    let st = |k: &str| get(k).and_then(Value::as_str);

    if let Some(v) = get("downloadDir") {
        s.download_dir = v.as_str().map(String::from);
    }
    if let Some(v) = st("filenameTemplate") {
        s.filename_template = v.to_string();
    }
    if s.filename_template.trim().is_empty() {
        s.filename_template = d.filename_template.clone();
    }
    if let Some(v) = st("proxy") {
        s.proxy = v.to_string();
    }
    let num = |k: &str, cur: u32, lo: u32, hi: u32, def: u32| -> u32 {
        if get(k).is_some() { clamp(get(k), lo, hi, def) } else { cur.clamp(lo, hi) }
    };
    s.concurrency = num("concurrency", s.concurrency, 1, 10, 3);
    s.concurrent_fragments = num("concurrentFragments", s.concurrent_fragments, 1, 16, 4);
    s.auto_retry_interval_sec = num("autoRetryIntervalSec", s.auto_retry_interval_sec, 5, 3600, 30);
    s.auto_retry_max_attempts = num("autoRetryMaxAttempts", s.auto_retry_max_attempts, 1, 20, 3);
    s.speed_limit_kbps = num("speedLimitKbps", s.speed_limit_kbps, 0, SPEED_LIMIT_MAX_KBPS, 0);
    s.auto_update_ytdlp = b("autoUpdateYtdlp", s.auto_update_ytdlp);
    s.auto_retry_enabled = b("autoRetryEnabled", s.auto_retry_enabled);
    s.youtube_client_fallback = b("youtubeClientFallback", s.youtube_client_fallback);
    s.embed_metadata = b("embedMetadata", s.embed_metadata);
    s.embed_thumbnail = b("embedThumbnail", s.embed_thumbnail);
    s.sponsor_block_remove = b("sponsorBlockRemove", s.sponsor_block_remove);
    s.notify_on_complete = b("notifyOnComplete", s.notify_on_complete);
    s.minimize_to_tray = b("minimizeToTray", s.minimize_to_tray);
    if let Some(v) = st("ytdlpChannel") {
        s.ytdlp_channel = if v == "nightly" { YtdlpChannel::Nightly } else { YtdlpChannel::Stable };
    }
    if let Some(v) = st("cookiesFromBrowser") {
        s.cookies_from_browser = v.to_string();
    }
    if let Some(v) = st("mediaProfile") {
        s.media_profile = if v == "max" { MediaProfile::Max } else { MediaProfile::Compatible };
    }
    if let Some(v) = st("audioFormat") {
        s.audio_format = if v == "m4a" { AudioFormat::M4a } else { AudioFormat::Mp3 };
    }
    if let Some(v) = st("videoContainer") {
        s.video_container = if v == "mkv" { VideoContainer::Mkv } else { VideoContainer::Mp4 };
    }
    if let Some(v) = st("theme") {
        s.theme = match v {
            "system" => Theme::System,
            "light" => Theme::Light,
            _ => Theme::Dark,
        };
    }
    if let Some(v) = st("language") {
        s.language = v.to_string();
    }
    s
}

/// Lecture d'un `settings.json` existant : même filtre qu'un patch, valeurs manquantes → défaut.
pub fn from_file_json(v: &Value) -> SettingsData {
    apply(&SettingsData::default(), &sanitize(v).accepted)
}

/// Patch typé vers objet JSON (pour l'interface).
pub fn to_patch(s: &SettingsData) -> Value {
    serde_json::to_value(s).unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn valeurs_refusees_ignorees() {
        let r = sanitize(&json!({
            "downloadDir": "..\\x", "filenameTemplate": "%(title)s", "proxy": "bad",
            "concurrency": "3", "embedMetadata": "true", "theme": "rose", "inconnu": 1
        }));
        assert!(r.accepted.is_empty());
        assert_eq!(r.refused.len(), 6);
    }

    #[test]
    fn bornes_et_arrondis() {
        let s = from_file_json(&json!({ "concurrency": 2.6, "concurrentFragments": 99, "speedLimitKbps": -5 }));
        assert_eq!(s.concurrency, 3);
        assert_eq!(s.concurrent_fragments, 16);
        assert_eq!(s.speed_limit_kbps, 0);
    }

    #[test]
    fn dossier_et_proxy() {
        let r = sanitize(&json!({ "downloadDir": "C:\\Videos", "proxy": " socks5://127.0.0.1:9050 " }));
        let s = apply(&SettingsData::default(), &r.accepted);
        assert_eq!(s.download_dir.as_deref(), Some("C:\\Videos"));
        assert_eq!(s.proxy, "socks5://127.0.0.1:9050");
        let s2 = apply(&s, &sanitize(&json!({ "downloadDir": "" })).accepted);
        assert_eq!(s2.download_dir, None);
    }

    #[test]
    fn fichier_partiel_garde_les_defauts() {
        let s = from_file_json(&json!({ "language": "en", "embedThumbnail": "oui" }));
        assert_eq!(s.language, "en");
        assert!(!s.embed_thumbnail);
        assert_eq!(s.concurrency, 3);
    }

    #[test]
    fn json_camel_case() {
        let v = to_patch(&SettingsData::default());
        assert_eq!(v["filenameTemplate"], "%(title).200B [%(id)s].%(ext)s");
        assert_eq!(v["mediaProfile"], "compatible");
        assert_eq!(v["downloadDir"], Value::Null);
    }
}
