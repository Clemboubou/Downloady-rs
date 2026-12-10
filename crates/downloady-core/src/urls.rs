//! Outils d'URL de l'accueil et du mode en masse (ex-`homeTools.ts`).

use once_cell::sync::Lazy;
use regex::Regex;
use std::collections::HashSet;

static TRIM_EDGES: Lazy<Regex> = Lazy::new(|| Regex::new(r#"^["'<]+|["'>,;]+$"#).unwrap());
static HAS_SCHEME: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^[a-z][a-z0-9+.-]*:").unwrap());
static BARE_DOMAIN: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[\w-]+(\.[\w-]+)+([/?#:]|$)").unwrap());
static CELL_HTTP: Lazy<Regex> = Lazy::new(|| Regex::new(r#"(?i)^["'<]*https?://"#).unwrap());
static CELL_SPLIT: Lazy<Regex> = Lazy::new(|| Regex::new(r"[\s,;|]+").unwrap());

/// URL http(s) propre, ou `None`. Accepte « youtube.com/watch?v=… » sans schéma.
pub fn normalize_url(raw: &str) -> Option<String> {
    let first = TRIM_EDGES.replace_all(raw.trim(), "");
    let mut value = first.trim().to_string();
    if value.is_empty() || value.chars().any(char::is_whitespace) {
        return None;
    }
    if !HAS_SCHEME.is_match(&value) {
        if !BARE_DOMAIN.is_match(&value) {
            return None;
        }
        value = format!("https://{value}");
    }
    let u = url::Url::parse(&value).ok()?;
    if u.scheme() != "http" && u.scheme() != "https" {
        return None;
    }
    let host = u.host_str()?;
    if !host.contains('.') && host != "localhost" {
        return None;
    }
    Some(u.to_string())
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParsedUrlList {
    /// URL valides, dans l'ordre, sans doublon.
    pub urls: Vec<String>,
    /// Lignes non vides sans URL.
    pub invalid: Vec<String>,
    pub duplicates: usize,
}

/// Lit un collage multi-lignes ou un CSV : chaque cellule URL est gardée.
pub fn parse_url_list(text: &str) -> ParsedUrlList {
    let mut seen = HashSet::new();
    let mut out = ParsedUrlList::default();
    let mut push = |url: String, out: &mut ParsedUrlList| {
        if seen.contains(&url) {
            out.duplicates += 1;
        } else {
            seen.insert(url.clone());
            out.urls.push(url);
        }
    };
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut found = false;
        for cell in CELL_SPLIT.split(trimmed) {
            if !CELL_HTTP.is_match(cell) {
                continue;
            }
            if let Some(url) = normalize_url(cell) {
                found = true;
                push(url, &mut out);
            }
        }
        if !found {
            match normalize_url(trimmed) {
                Some(url) => push(url, &mut out),
                None => out.invalid.push(trimmed.to_string()),
            }
        }
    }
    out
}

/// L'URL désigne-t-elle une playlist YouTube entière ?
pub fn is_playlist_url(url: &str) -> bool {
    let Ok(u) = url::Url::parse(url) else { return false };
    let host = u.host_str().unwrap_or("").to_ascii_lowercase();
    (host == "youtube.com" || host.ends_with(".youtube.com"))
        && u.path() == "/playlist"
        && u.query_pairs().any(|(k, _)| k == "list")
}

/// Vidéo ouverte depuis une playlist (`watch?v=…&list=…`).
pub fn has_playlist_param(url: &str) -> bool {
    let Ok(u) = url::Url::parse(url) else { return false };
    u.query_pairs().any(|(k, _)| k == "list") && !is_playlist_url(url)
}

/// Nom d'hôte sans `www.`.
pub fn host_of(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.strip_prefix("www.").unwrap_or(h).to_string()))
        .unwrap_or_else(|| url.to_string())
}

static ERROR_LINE: Lazy<Regex> = Lazy::new(|| Regex::new(r"ERROR:\s*(.+)").unwrap());
static ERR_PREFIX: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\[[^\]]+\]\s*\S+:\s*").unwrap());

/// Message utile d'un échec d'analyse : dernière ligne `ERROR:` nettoyée.
pub fn analyze_error_message(raw: &str) -> String {
    if raw.trim().is_empty() {
        return String::new();
    }
    if let Some(last) = ERROR_LINE.captures_iter(raw).last() {
        let l = last[1].trim();
        return ERR_PREFIX.replace(l, "").chars().take(300).collect();
    }
    if raw.starts_with("Command failed") { String::new() } else { raw.chars().take(300).collect() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalisation() {
        assert_eq!(normalize_url("youtube.com/watch?v=abc").as_deref(), Some("https://youtube.com/watch?v=abc"));
        assert_eq!(normalize_url("\"https://x.fr/a\",").as_deref(), Some("https://x.fr/a"));
        assert_eq!(normalize_url("https://x"), None);
        assert_eq!(normalize_url("ftp://x.fr"), None);
        assert_eq!(normalize_url("a b.fr"), None);
        assert_eq!(normalize_url("http://localhost/v").as_deref(), Some("http://localhost/v"));
    }

    #[test]
    fn liste() {
        let p = parse_url_list("titre;https://a.fr/1;x\nhttps://a.fr/1\n\nyoutube.com/watch?v=2\nnimporte quoi");
        assert_eq!(p.urls, vec!["https://a.fr/1".to_string(), "https://youtube.com/watch?v=2".to_string()]);
        assert_eq!(p.duplicates, 1);
        assert_eq!(p.invalid, vec!["nimporte quoi".to_string()]);
    }

    #[test]
    fn playlists() {
        assert!(is_playlist_url("https://www.youtube.com/playlist?list=PL1"));
        assert!(!is_playlist_url("https://www.youtube.com/watch?v=a&list=PL1"));
        assert!(has_playlist_param("https://www.youtube.com/watch?v=a&list=PL1"));
    }

    #[test]
    fn erreur_analyse() {
        assert_eq!(analyze_error_message("Command failed: yt-dlp ...\nERROR: [youtube] abc: Video unavailable"), "Video unavailable");
        assert_eq!(analyze_error_message("Command failed: x"), "");
    }
}
