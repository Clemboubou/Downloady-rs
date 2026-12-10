//! Téléchargements HTTPS des binaires : reprise, contrôle d'intégrité, nouvelles tentatives.

use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DlCode {
    Offline,
    Timeout,
    RateLimit,
    Http,
    Incomplete,
    Integrity,
    Locked,
    Disk,
    Network,
}

#[derive(Debug, Clone)]
pub struct DownloadError {
    pub code: DlCode,
    pub message: String,
    pub detail: String,
    pub retryable: bool,
    pub retry_after_ms: Option<u64>,
}

impl DownloadError {
    fn new(code: DlCode, message: impl Into<String>, detail: impl Into<String>, retryable: bool) -> Self {
        Self { code, message: message.into(), detail: detail.into(), retryable, retry_after_ms: None }
    }
}

impl std::fmt::Display for DownloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.detail.is_empty() {
            write!(f, "{}", self.message)
        } else {
            write!(f, "{} [{}]", self.message, self.detail)
        }
    }
}

impl std::error::Error for DownloadError {}

const USER_AGENT: &str = "Downloady";
const DEFAULT_RETRIES: u32 = 4;
const IDLE: Duration = Duration::from_secs(30);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// Fichier verrouillé (antivirus, exe en cours) ?
pub fn is_lock_error(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::PermissionDenied || matches!(e.raw_os_error(), Some(5 | 32 | 33))
}

/// Erreur disque traduite, ou `None` si ce n'en est pas une.
pub fn describe_fs_error(e: &std::io::Error, name: &str) -> Option<DownloadError> {
    if is_lock_error(e) {
        return Some(DownloadError::new(
            DlCode::Locked,
            format!(
                "Windows ou l'antivirus bloque le fichier « {name} ». Fermez les téléchargements en cours, \
                 autorisez le dossier de Downloady dans l'antivirus si besoin, puis réessayez."
            ),
            e.to_string(),
            false,
        ));
    }
    if e.kind() == std::io::ErrorKind::StorageFull || matches!(e.raw_os_error(), Some(39 | 112)) {
        return Some(DownloadError::new(
            DlCode::Disk,
            format!("Espace disque insuffisant pour installer « {name} ». Libérez de la place puis réessayez."),
            e.to_string(),
            false,
        ));
    }
    None
}

fn io_error(e: std::io::Error, name: &str) -> DownloadError {
    describe_fs_error(&e, name).unwrap_or_else(|| {
        DownloadError::new(DlCode::Network, format!("Écriture impossible pour « {name} »."), e.to_string(), false)
    })
}

fn net_error(e: reqwest::Error, name: &str) -> DownloadError {
    let detail = {
        let mut s = e.to_string();
        let mut src = std::error::Error::source(&e);
        while let Some(x) = src {
            s.push_str(" : ");
            s.push_str(&x.to_string());
            src = x.source();
        }
        s
    };
    let low = detail.to_lowercase();
    if e.is_timeout() {
        return DownloadError::new(DlCode::Timeout, format!("Le téléchargement de « {name} » ne répond plus. Réessayez."), detail, true);
    }
    if e.is_connect() && (low.contains("dns") || low.contains("lookup") || low.contains("unreachable") || low.contains("11001")) {
        return DownloadError::new(
            DlCode::Offline,
            "Pas de connexion Internet (ou GitHub est injoignable). Vérifiez votre connexion puis réessayez.",
            detail,
            true,
        );
    }
    DownloadError::new(DlCode::Network, format!("La connexion a été interrompue pendant le téléchargement de « {name} ». Réessayez."), detail, true)
}

fn http_error(res: &reqwest::Response, url: &str, name: &str) -> DownloadError {
    let status = res.status().as_u16();
    let detail = format!("HTTP {status} pour {url}");
    let h = |k: &str| res.headers().get(k).and_then(|v| v.to_str().ok()).map(str::to_string);
    let retry_after_ms = h("retry-after").and_then(|v| v.trim().parse::<u64>().ok()).filter(|v| *v > 0).map(|v| v * 1000);
    let quota = h("x-ratelimit-remaining").as_deref() == Some("0");
    if status == 429 || (status == 403 && (quota || retry_after_ms.is_some())) {
        let mut e = DownloadError::new(
            DlCode::RateLimit,
            "GitHub limite temporairement les téléchargements depuis cette connexion. Patientez quelques minutes puis réessayez.",
            detail,
            retry_after_ms.map_or(false, |ms| ms <= 20_000),
        );
        e.retry_after_ms = retry_after_ms;
        return e;
    }
    if status == 404 {
        return DownloadError::new(
            DlCode::Http,
            format!("« {name} » est introuvable sur le serveur (la publication a peut-être changé). Réessayez plus tard."),
            detail,
            false,
        );
    }
    DownloadError::new(
        DlCode::Http,
        format!("Le serveur a refusé le téléchargement de « {name} » (erreur {status}). Réessayez plus tard."),
        detail,
        status >= 500 || status == 408,
    )
}

/// Client HTTPS : redirections vers https seulement, 5 au plus.
pub fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::custom(|a| {
            if a.url().scheme() != "https" {
                a.error("redirection non sécurisée refusée")
            } else if a.previous().len() > 5 {
                a.error("trop de redirections")
            } else {
                a.follow()
            }
        }))
        .build()
        .expect("client HTTP")
}

fn name_of(url: &str) -> String {
    url.rsplit('/').next().filter(|s| !s.is_empty()).unwrap_or(url).to_string()
}

/// Lit un petit texte (fichier de sommes de contrôle).
pub async fn fetch_text(client: &reqwest::Client, url: &str, max_bytes: usize, retries: u32) -> Result<String, DownloadError> {
    let name = name_of(url);
    let mut failure = None;
    for attempt in 0..=retries {
        let r: Result<String, DownloadError> = async {
            let res = client.get(url).timeout(Duration::from_secs(30)).send().await.map_err(|e| net_error(e, &name))?;
            if !res.status().is_success() {
                return Err(http_error(&res, url, &name));
            }
            let mut stream = res.bytes_stream();
            let mut out = Vec::new();
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(|e| net_error(e, &name))?;
                out.extend_from_slice(&chunk);
                if out.len() > max_bytes {
                    return Err(DownloadError::new(DlCode::Http, format!("Réponse trop volumineuse pour « {name} »."), url, false));
                }
            }
            Ok(String::from_utf8_lossy(&out).into_owned())
        }
        .await;
        match r {
            Ok(t) => return Ok(t),
            Err(e) => {
                let stop = !e.retryable || e.code == DlCode::Offline || attempt >= retries;
                let wait = e.retry_after_ms.unwrap_or(1000 * 2u64.pow(attempt));
                failure = Some(e);
                if stop {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(wait)).await;
            }
        }
    }
    Err(failure.unwrap_or_else(|| DownloadError::new(DlCode::Network, format!("Lecture de « {name} » impossible."), "", false)))
}

/// SHA-256 d'un fichier, en hexadécimal minuscule.
pub async fn sha256_file(path: &Path) -> std::io::Result<String> {
    let p = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut f = std::fs::File::open(p)?;
        let mut h = Sha256::new();
        std::io::copy(&mut f, &mut h)?;
        Ok(hex::encode(h.finalize()))
    })
    .await
    .map_err(std::io::Error::other)?
}

/// Renomme en réessayant tant que l'antivirus retient le fichier.
pub async fn rename_with_retry(src: &Path, dest: &Path, attempts: u32) -> std::io::Result<()> {
    let mut i = 0;
    loop {
        match std::fs::rename(src, dest) {
            Ok(()) => return Ok(()),
            Err(e) if is_lock_error(&e) && i + 1 < attempts => {
                i += 1;
                tokio::time::sleep(Duration::from_millis(300 * i as u64)).await;
            }
            Err(e) => return Err(e),
        }
    }
}

pub struct DownloadOptions<'a> {
    pub sha256: Option<String>,
    pub min_size: Option<u64>,
    pub retries: u32,
    pub on_progress: Option<&'a (dyn Fn(u64, Option<u64>) + Send + Sync)>,
    pub on_retry: Option<&'a (dyn Fn(&DownloadError, u32, u64) + Send + Sync)>,
}

impl Default for DownloadOptions<'_> {
    fn default() -> Self {
        Self { sha256: None, min_size: None, retries: DEFAULT_RETRIES, on_progress: None, on_retry: None }
    }
}

/// Un passage : écrit dans `part`, en reprenant à `offset` si le serveur le permet.
async fn transfer(
    client: &reqwest::Client,
    url: &str,
    part: &Path,
    etag: &mut Option<String>,
    name: &str,
    report: &mut (dyn FnMut(u64, Option<u64>, bool) + Send),
) -> Result<u64, DownloadError> {
    let offset = if etag.is_some() { std::fs::metadata(part).map(|m| m.len()).unwrap_or(0) } else { 0 };
    let mut req = client.get(url);
    if offset > 0 {
        req = req.header("Range", format!("bytes={offset}-")).header("If-Range", etag.clone().unwrap_or_default());
    }
    let res = req.send().await.map_err(|e| net_error(e, name))?;
    let status = res.status().as_u16();
    if !(status == 200 || status == 206) {
        return Err(http_error(&res, url, name));
    }
    let resumed = status == 206 && offset > 0;
    *etag = res.headers().get("etag").and_then(|v| v.to_str().ok()).map(str::to_string);
    let len = res.content_length();
    let total = len.map(|l| if resumed { l + offset } else { l });
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(resumed)
        .truncate(!resumed)
        .open(part)
        .map_err(|e| io_error(e, name))?;
    let mut received = if resumed { offset } else { 0 };
    let mut stream = res.bytes_stream();
    loop {
        let next = tokio::time::timeout(IDLE, stream.next())
            .await
            .map_err(|_| DownloadError::new(DlCode::Timeout, format!("Le téléchargement de « {name} » ne répond plus. Réessayez."), url, true))?;
        let Some(chunk) = next else { break };
        let chunk = chunk.map_err(|e| net_error(e, name))?;
        file.write_all(&chunk).map_err(|e| io_error(e, name))?;
        received += chunk.len() as u64;
        report(received, total, false);
    }
    file.flush().map_err(|e| io_error(e, name))?;
    if let Some(t) = total {
        if received != t {
            return Err(DownloadError::new(
                DlCode::Incomplete,
                format!("Le téléchargement de « {name} » a été coupé avant la fin. Réessayez."),
                format!("{received} octets reçus sur {t} attendus ({url})"),
                true,
            ));
        }
    }
    report(received, Some(total.unwrap_or(received)), true);
    Ok(received)
}

/// Télécharge `url` vers `dest` via `dest.part`, contrôle taille et somme, puis renomme.
pub async fn download_file(client: &reqwest::Client, url: &str, dest: &Path, o: DownloadOptions<'_>) -> Result<(), DownloadError> {
    let name = dest.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let part = PathBuf::from(format!("{}.part", dest.display()));
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).map_err(|e| io_error(e, &name))?;
    }
    let _ = std::fs::remove_file(&part);
    let mut last = Instant::now() - PROGRESS_INTERVAL;
    let mut report = |r: u64, t: Option<u64>, force: bool| {
        if let Some(cb) = o.on_progress {
            if force || last.elapsed() >= PROGRESS_INTERVAL {
                last = Instant::now();
                cb(r, t);
            }
        }
    };
    let mut etag = None;
    let mut integrity_failures = 0;
    let mut failure = None;
    for attempt in 0..=o.retries {
        let r: Result<(), DownloadError> = async {
            let received = transfer(client, url, &part, &mut etag, &name, &mut report).await?;
            if let Some(min) = o.min_size {
                if received < min {
                    return Err(DownloadError::new(
                        DlCode::Integrity,
                        format!("Le fichier « {name} » reçu est anormalement petit : le téléchargement est invalide. Réessayez."),
                        format!("{received} octets reçus, {min} attendus au minimum ({url})"),
                        true,
                    ));
                }
            }
            if let Some(expected) = &o.sha256 {
                let actual = sha256_file(&part).await.map_err(|e| io_error(e, &name))?;
                if actual != expected.to_lowercase() {
                    return Err(DownloadError::new(
                        DlCode::Integrity,
                        format!("Le fichier « {name} » reçu est corrompu (somme de contrôle incorrecte). Réessayez."),
                        format!("SHA-256 {actual}, attendu {} ({url})", expected.to_lowercase()),
                        true,
                    ));
                }
            }
            rename_with_retry(&part, dest, 6).await.map_err(|e| io_error(e, &name))
        }
        .await;
        match r {
            Ok(()) => return Ok(()),
            Err(e) => {
                let mut stop = false;
                if e.code == DlCode::Integrity {
                    integrity_failures += 1;
                    etag = None;
                    let _ = std::fs::remove_file(&part);
                    stop = integrity_failures > 1;
                }
                if e.code == DlCode::Offline && attempt >= 1 {
                    stop = true;
                }
                if !e.retryable || attempt >= o.retries {
                    stop = true;
                }
                let delay = e.retry_after_ms.unwrap_or_else(|| (1000 * 2u64.pow(attempt)).min(15_000));
                if !stop {
                    if let Some(cb) = o.on_retry {
                        cb(&e, attempt + 1, delay);
                    }
                }
                failure = Some(e);
                if stop {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
        }
    }
    let _ = std::fs::remove_file(&part);
    Err(failure.unwrap_or_else(|| DownloadError::new(DlCode::Network, format!("Téléchargement de « {name} » impossible."), "", false)))
}

/// Somme SHA-256 de `file_name` dans un fichier de sommes publié.
pub fn parse_sha256(text: &str, file_name: &str) -> Option<String> {
    let hexa = |s: &str| s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit());
    for line in text.lines() {
        let line = line.trim();
        let mut it = line.splitn(2, char::is_whitespace);
        let (Some(h), Some(rest)) = (it.next(), it.next()) else { continue };
        if hexa(h) && rest.trim().trim_start_matches('*') == file_name {
            return Some(h.to_lowercase());
        }
    }
    let all: Vec<&str> = text.split(|c: char| !c.is_ascii_hexdigit()).filter(|w| hexa(w)).collect();
    if all.len() == 1 {
        Some(all[0].to_lowercase())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sommes() {
        let h = "a".repeat(64);
        let b = "B".repeat(64);
        let txt = format!("{h}  yt-dlp.exe\n{b} *yt-dlp_linux\n");
        assert_eq!(parse_sha256(&txt, "yt-dlp.exe"), Some(h.clone()));
        assert_eq!(parse_sha256(&txt, "yt-dlp_linux"), Some(b.to_lowercase()));
        assert_eq!(parse_sha256(&txt, "absent"), None);
        assert_eq!(parse_sha256(&format!("Algorithm : SHA256\nHash : {b}\n"), "deno.zip"), Some(b.to_lowercase()));
    }

    #[tokio::test]
    async fn sha_fichier() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x");
        std::fs::write(&p, b"abc").unwrap();
        assert_eq!(sha256_file(&p).await.unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
