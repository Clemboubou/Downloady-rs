//! Validation des entrées venant de l'interface (ex-`ipcValidation.ts`).
//!
//! Tout finit en argument de yt-dlp/ffmpeg, en requête SQL ou en chemin : on
//! revalide ici, même si l'interface est dans le même process.

use crate::compress::{COMPRESS_MAX_BYTES, COMPRESS_MIN_BYTES};
use crate::types::{DownloadRequest, TrimRequest};
use once_cell::sync::Lazy;
use regex::Regex;

pub const MAX_URL_LENGTH: usize = 8192;
pub const MAX_BULK_URLS: usize = 2000;

static ID: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[A-Za-z0-9_-]{1,64}$").unwrap());
static EXT: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[A-Za-z0-9]{1,16}$").unwrap());
static SUB: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[A-Za-z0-9_.,*-]{1,64}$").unwrap());
static SECTION: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^(\d{1,6}(?:\.\d{1,3})?)-(\d{1,6}(?:\.\d{1,3})?)$").unwrap());

fn controle(c: char) -> bool {
    (c as u32) < 0x20 || c as u32 == 0x7f
}

pub fn as_id(v: &str) -> Option<&str> {
    ID.is_match(v).then_some(v)
}

/// URL http(s) bien formée et bornée.
pub fn as_http_url(v: &str) -> Option<String> {
    let s = v.trim();
    if s.is_empty() || s.len() > MAX_URL_LENGTH || s.chars().any(controle) {
        return None;
    }
    let u = url::Url::parse(s).ok()?;
    matches!(u.scheme(), "http" | "https").then(|| s.to_string())
}

/// Texte libre borné : contrôles remplacés par des espaces.
pub fn as_text(v: &str, max: usize) -> String {
    let mut out = String::with_capacity(v.len());
    let mut prev_ctrl = false;
    for c in v.chars() {
        if controle(c) {
            if !prev_ctrl {
                out.push(' ');
            }
            prev_ctrl = true;
        } else {
            out.push(c);
            prev_ctrl = false;
        }
    }
    out.chars().take(max).collect()
}

pub fn as_trim_request(t: &TrimRequest) -> Option<TrimRequest> {
    let jour7 = 7.0 * 86_400.0;
    let ok = |n: f64| n.is_finite() && (0.0..=jour7).contains(&n);
    (ok(t.start) && ok(t.end) && ok(t.fade_in) && ok(t.fade_out)).then_some(*t)
}

pub fn as_compress_target(v: f64) -> Option<u64> {
    (v.is_finite() && v >= COMPRESS_MIN_BYTES && v <= COMPRESS_MAX_BYTES).then(|| v.floor() as u64)
}

/// Section « début-fin » valide, ou `Err(())`.
pub fn as_section(v: Option<&str>) -> Result<Option<String>, ()> {
    match v {
        None | Some("") => Ok(None),
        Some(s) => {
            let c = SECTION.captures(s).ok_or(())?;
            let a: f64 = c[1].parse().map_err(|_| ())?;
            let b: f64 = c[2].parse().map_err(|_| ())?;
            if b <= a { Err(()) } else { Ok(Some(s.to_string())) }
        }
    }
}

/// Requête de téléchargement venant de l'UI. `cookie_file` et `user_agent`
/// sont toujours retirés (lecture/suppression de fichier arbitraire sinon).
pub fn as_download_request(r: &DownloadRequest) -> Option<DownloadRequest> {
    let url = as_http_url(&r.url)?;
    let selector = r.format_selector.trim();
    if selector.is_empty() || selector.len() > 1000 || selector.starts_with('-') || selector.chars().any(controle) {
        return None;
    }
    if !EXT.is_match(&r.ext) {
        return None;
    }
    let subtitle_lang = match r.subtitle_lang.as_deref() {
        None | Some("") => None,
        Some(s) if SUB.is_match(s) && !s.starts_with('-') => Some(s.to_string()),
        Some(_) => return None,
    };
    let section = as_section(r.section.as_deref()).ok()?;
    let title = as_text(&r.title, 500).trim().to_string();
    let title = if title.is_empty() { url.clone() } else { title };
    let thumbnail = r.thumbnail.as_deref().and_then(as_http_url);
    Some(DownloadRequest {
        url,
        title,
        thumbnail,
        format_selector: selector.to_string(),
        ext: r.ext.clone(),
        action_type: r.action_type,
        subtitle_lang,
        section,
        cookie_file: None,
        user_agent: None,
    })
}

/// Liste d'URL en lot : positions conservées, entrée invalide → chaîne vide.
pub fn as_url_list(v: &[String]) -> Vec<String> {
    v.iter()
        .take(MAX_BULK_URLS)
        .map(|u| if u.len() <= MAX_URL_LENGTH { u.trim().to_string() } else { String::new() })
        .collect()
}

/// Garde-fou avant de passer une URL à yt-dlp (ex-`assertSafeUrl`).
pub fn assert_safe_url(url: &str) -> Result<String, String> {
    let s = url.trim();
    if s.is_empty() {
        return Err("URL vide".into());
    }
    if s.starts_with('-') {
        return Err("URL invalide : seules les adresses http(s) sont acceptées".into());
    }
    as_http_url(s).ok_or_else(|| "URL invalide : seules les adresses http(s) sont acceptées".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::ActionType;

    fn req(section: Option<&str>) -> DownloadRequest {
        DownloadRequest {
            url: "https://www.twitch.tv/videos/1".into(),
            title: "t".into(),
            thumbnail: None,
            format_selector: "best".into(),
            ext: "mp4".into(),
            action_type: ActionType::Video,
            subtitle_lang: None,
            section: section.map(String::from),
            cookie_file: Some("C:\\secret".into()),
            user_agent: Some("ua".into()),
        }
    }

    #[test]
    fn requete_valide_l_extrait() {
        assert_eq!(as_download_request(&req(Some("60-120.5"))).unwrap().section.as_deref(), Some("60-120.5"));
        assert_eq!(as_download_request(&req(None)).unwrap().section, None);
        assert!(as_download_request(&req(Some("120-60"))).is_none());
        assert!(as_download_request(&req(Some("-o x"))).is_none());
        assert!(as_download_request(&req(Some("0:10-0:20"))).is_none());
    }

    #[test]
    fn cookies_retires() {
        let r = as_download_request(&req(None)).unwrap();
        assert_eq!(r.cookie_file, None);
        assert_eq!(r.user_agent, None);
    }

    #[test]
    fn selecteur_option_refuse() {
        let mut r = req(None);
        r.format_selector = "--exec calc".into();
        assert!(as_download_request(&r).is_none());
    }

    #[test]
    fn urls_sures() {
        assert!(assert_safe_url("").is_err());
        assert!(assert_safe_url("--exec=calc.exe").is_err());
        assert!(assert_safe_url("file:///C:/Windows/win.ini").is_err());
        assert!(assert_safe_url("javascript:alert(1)").is_err());
        assert!(assert_safe_url("https://www.youtube.com/watch?v=abc").is_ok());
    }

    #[test]
    fn bornes() {
        assert_eq!(as_compress_target(999_999.0), None);
        assert_eq!(as_compress_target(2_500_000.7), Some(2_500_000));
        assert!(as_trim_request(&TrimRequest { start: -1.0, end: 2.0, fade_in: 0.0, fade_out: 0.0 }).is_none());
        assert_eq!(as_id("3f2a9c1e-7b4"), Some("3f2a9c1e-7b4"));
        assert_eq!(as_id("../x"), None);
        assert_eq!(as_text("a\u{0}\u{1}b", 10), "a b");
    }
}
