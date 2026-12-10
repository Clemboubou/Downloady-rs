//! Classification des erreurs yt-dlp et messages français (ex-`errors.ts`).

use once_cell::sync::Lazy;
use regex::Regex;
use std::fmt;

/// L'URL cible-t-elle YouTube (stratégies de secours) ?
pub fn is_youtube(url: &str) -> bool {
    let Ok(u) = url::Url::parse(url) else { return false };
    let Some(host) = u.host_str() else { return false };
    let h = host.strip_prefix("www.").unwrap_or(host).to_ascii_lowercase();
    h == "youtube.com"
        || h.ends_with(".youtube.com")
        || h == "youtu.be"
        || h == "music.youtube.com"
        || h == "youtube-nocookie.com"
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    Bot,
    Nsig,
    NoFormats,
    Network,
    Unavailable,
    Private,
    Age,
    Geo,
    RateLimit,
    Login,
    Live,
    Drm,
    Unsupported,
    Disk,
    FileAccess,
    Ffmpeg,
    Binary,
    Crash,
    Cookies,
    Postprocess,
    Extractor,
    BadOutput,
    Timeout,
    Unknown,
}

/// Erreur déjà classée et traduite : `message` est affichable tel quel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YtDlpError {
    pub kind: ErrorKind,
    pub message: String,
}

impl YtDlpError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self { kind, message: message.into() }
    }
}

impl fmt::Display for YtDlpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for YtDlpError {}

/// Texte sur lequel classer : les lignes `ERROR:` si yt-dlp en a écrit, sinon tout.
fn relevant_text(message: &str) -> String {
    let lines: Vec<&str> = message.lines().map(str::trim).filter(|l| l.starts_with("ERROR:")).collect();
    if lines.is_empty() { message.to_lowercase() } else { lines.join("\n").to_lowercase() }
}

fn has(m: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| m.contains(n))
}

static DRM: Lazy<Regex> = Lazy::new(|| Regex::new(r"\bdrm\b").unwrap());
static GEO: Lazy<Regex> = Lazy::new(|| Regex::new(r"geo[- ]?(restrict|block)").unwrap());

/// Classe un message d'erreur yt-dlp. L'ordre des tests compte.
pub fn classify_error(message: &str) -> ErrorKind {
    use ErrorKind::*;
    let m = relevant_text(message);
    let m = m.as_str();

    if has(
        m,
        &[
            "aucun fichier produit",
            "fichier introuvable après téléchargement",
            "fichier vide (0 octet)",
            "téléchargement incomplet (résidu",
            "fichier illisible :",
            "fichier sans extension :",
        ],
    ) {
        return BadOutput;
    }
    if has(m, &["failed to execute script", "incorrect header check", "[pyi-", "pyimod0", "pyiboot0"]) {
        return Crash;
    }
    if m.contains("enoent") && m.contains("spawn") {
        return Binary;
    }
    if has(m, &["no space left", "errno 28", "not enough space on the disk", "winerror 112", "disk full"]) {
        return Disk;
    }
    if has(
        m,
        &[
            "permission denied",
            "access is denied",
            "errno 13",
            "winerror 5]",
            "winerror 32",
            "being used by another process",
            "unable to rename file",
            "unable to open for writing",
        ],
    ) {
        return FileAccess;
    }
    if has(m, &["ffmpeg not found", "ffmpeg is not installed", "ffmpeg could not be found"])
        || (m.contains("ffprobe") && m.contains("not found"))
    {
        return Ffmpeg;
    }
    if has(m, &["cookie database", "cookies database", "failed to decrypt with dpapi"])
        || (m.contains("cookie") && has(m, &["could not find", "could not copy", "failed to load"]))
    {
        return Cookies;
    }
    if DRM.is_match(m) {
        return Drm;
    }
    if has(m, &["confirm your age", "age-restricted", "age restricted", "inappropriate for some users"]) {
        return Age;
    }
    if has(m, &["sign in to confirm", "not a bot"]) {
        return Bot;
    }
    if has(m, &["http error 429", "too many requests", "rate-limit", "rate limit", "try again later"]) {
        return RateLimit;
    }
    if has(m, &["members-only", "members only", "join this channel"]) {
        return Login;
    }
    if has(m, &["private video", "video is private", "is private"]) {
        return Private;
    }
    if has(
        m,
        &[
            "login required",
            "log in",
            "sign in",
            "registered users",
            "use --cookies",
            "requires payment",
            "premium",
            "subscribers only",
            "http error 401",
        ],
    ) {
        return Login;
    }
    if has(m, &["in your country", "from your location", "in your region", "not available in your"]) || GEO.is_match(m) {
        return Geo;
    }
    if has(
        m,
        &["will begin in", "premieres in", "premiere will begin", "not currently live", "has not started", "is offline", "is upcoming"],
    ) {
        return Live;
    }
    if has(m, &["unsupported url", "is not a valid url", "no suitable extractor"]) {
        return Unsupported;
    }
    if m.contains("http error 403") {
        return Bot;
    }
    if has(m, &["nsig", "signature"]) {
        return Nsig;
    }
    if has(m, &["requested format", "no formats", "no video formats"]) {
        return NoFormats;
    }
    if has(m, &["http error 404", "http error 410"]) {
        return Unavailable;
    }
    if has(
        m,
        &[
            "unable to download",
            "timed out",
            "connection",
            "temporary failure",
            "getaddrinfo",
            "name resolution",
            "network is unreachable",
            "remote end closed",
            "incompleteread",
            "winerror 10054",
            "winerror 10060",
            "ssl:",
            "http error 5",
        ],
    ) {
        return Network;
    }
    if has(m, &["private", "unavailable", "removed", "deleted", "does not exist", "account has been terminated"]) {
        return Unavailable;
    }
    if has(m, &["postprocessing", "conversion failed", "sponsorblock"]) {
        return Postprocess;
    }
    if has(m, &["unable to extract", "please report this issue", "latest version"]) {
        return Extractor;
    }
    Unknown
}

/// Un autre client YouTube ou un nouvel essai peut-il aider ?
pub fn is_retriable(kind: ErrorKind) -> bool {
    use ErrorKind::*;
    matches!(kind, Bot | Nsig | NoFormats | Network | Age | Extractor | BadOutput)
}

/// Échec définitif tant que l'utilisateur n'a rien changé.
pub fn is_permanent(kind: ErrorKind) -> bool {
    use ErrorKind::*;
    matches!(kind, Private | Login | Age | Geo | Drm | Unsupported | Unavailable | Live | Disk | Ffmpeg | Binary | Cookies)
}

static PREFIXE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\[[^\]]+\]\s*(?:[\w-]+:\s+)?").unwrap());
static REPORT: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?is)[;.]?\s*please report this issue.*$").unwrap());
static ERROR_PREFIX: Lazy<Regex> = Lazy::new(|| Regex::new(r"^ERROR:\s*").unwrap());

/// Réduit une sortie yt-dlp à sa ligne utile (300 caractères au plus).
pub fn clean_detail(message: &str) -> String {
    let all: Vec<&str> = message.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let line = all
        .iter()
        .rev()
        .find(|l| l.starts_with("ERROR:"))
        .or_else(|| all.iter().rev().find(|l| !l.starts_with("WARNING:")))
        .or_else(|| all.last())
        .copied()
        .unwrap_or("");
    let net = ERROR_PREFIX.replace(line, "");
    let net = PREFIXE.replace(&net, "");
    let net = REPORT.replace(&net, "");
    let net = net.trim();
    if net.chars().count() > 300 {
        let mut s: String = net.chars().take(299).collect();
        s.push('…');
        s
    } else {
        net.to_string()
    }
}

/// Message utilisateur en français selon la catégorie.
pub fn user_message(kind: ErrorKind, fallback: &str) -> String {
    use ErrorKind::*;
    let s = match kind {
        Bot => "YouTube demande une vérification (anti-bot). Choisir un navigateur source des cookies dans Paramètres > Réseau.",
        Nsig => "Déchiffrement du flux impossible (nsig). Mets yt-dlp à jour et installe le runtime Deno.",
        NoFormats => "Aucun format téléchargeable trouvé pour cette page.",
        Network => "Problème réseau pendant le téléchargement. Vérifie ta connexion puis réessaie.",
        Unavailable => "Média indisponible (supprimé ou introuvable).",
        Private => "Vidéo privée. Connecte-toi au compte autorisé (cookies du navigateur, dans les Réglages).",
        Age => "Vidéo soumise à une limite d’âge. Active les cookies d’un navigateur connecté (Réglages).",
        Geo => "Média bloqué dans ton pays. Renseigne un proxy ou un VPN du bon pays (Réglages).",
        RateLimit => "Trop de requêtes : le site te limite. Patiente quelques minutes avant de réessayer.",
        Login => "Connexion requise (compte, abonnement ou contenu réservé aux membres). Active les cookies du navigateur (Réglages).",
        Live => "Ce direct ou cette première n’a pas encore commencé. Réessaie une fois la diffusion lancée.",
        Drm => "Média protégé par DRM : téléchargement impossible.",
        Unsupported => "Site ou adresse non pris en charge.",
        Disk => "Espace disque insuffisant. Libère de la place ou change de dossier de sortie.",
        FileAccess => "Écriture du fichier refusée (fichier ouvert ailleurs ou dossier protégé). Ferme le fichier ou change de dossier.",
        Ffmpeg => "ffmpeg est introuvable. Réinstalle les composants depuis les Réglages.",
        Binary => "yt-dlp est introuvable. Réinstalle les composants depuis les Réglages.",
        Crash => "yt-dlp n’a pas pu démarrer. Réessaie ; si ça recommence, mets-le à jour (Réglages) ou autorise son dossier dans l’antivirus.",
        Cookies => "Lecture des cookies du navigateur impossible. Ferme ce navigateur, ou choisis Firefox dans les Réglages.",
        Postprocess => "Le traitement final (ffmpeg) a échoué. Réessaie, ou change de format de sortie.",
        Extractor => "Extraction impossible : le site a sans doute changé. Mets yt-dlp à jour (Réglages).",
        Timeout => "L’analyse a pris trop de temps. Vérifie ta connexion puis réessaie.",
        BadOutput | Unknown => {
            let d = clean_detail(fallback);
            return if d.is_empty() { "Échec du téléchargement.".into() } else { d };
        }
    };
    s.to_string()
}

/// Texte brut de yt-dlp → erreur classée et traduite.
pub fn to_ytdlp_error(raw: &str) -> YtDlpError {
    let kind = classify_error(raw);
    YtDlpError::new(kind, user_message(kind, raw))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classification() {
        assert_eq!(classify_error("ERROR: [youtube] x: Sign in to confirm your age"), ErrorKind::Age);
        assert_eq!(classify_error("ERROR: Sign in to confirm you’re not a bot"), ErrorKind::Bot);
        assert_eq!(classify_error("ERROR: Private video. Sign in if you've been granted access"), ErrorKind::Private);
        assert_eq!(classify_error("WARNING: nsig extraction failed\nERROR: Video unavailable"), ErrorKind::Unavailable);
        assert_eq!(classify_error("zlib.error: Error -3 incorrect header check"), ErrorKind::Crash);
        assert_eq!(classify_error("ERROR: This video is DRM protected"), ErrorKind::Drm);
        assert_eq!(classify_error("Fichier vide (0 octet) : C:\\x private.mp4"), ErrorKind::BadOutput);
        assert_eq!(classify_error("ERROR: unable to download video data: HTTP Error 403: Forbidden"), ErrorKind::Bot);
        assert_eq!(classify_error("ERROR: HTTP Error 404: Not Found"), ErrorKind::Unavailable);
        assert_eq!(classify_error("rien"), ErrorKind::Unknown);
    }

    #[test]
    fn detail_nettoye() {
        assert_eq!(clean_detail("WARNING: x\nERROR: [youtube] abc-12: Video unavailable"), "Video unavailable");
        assert_eq!(clean_detail("ERROR: boom; please report this issue on github"), "boom");
    }

    #[test]
    fn youtube() {
        assert!(is_youtube("https://www.youtube.com/watch?v=x"));
        assert!(is_youtube("https://youtu.be/x"));
        assert!(is_youtube("https://www.youtube-nocookie.com/embed/x"));
        assert!(!is_youtube("https://vimeo.com/1"));
    }
}
