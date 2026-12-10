//! Extrait d'un média, surtout pour les VOD Twitch (ex-`shared/section.ts`).

use once_cell::sync::Lazy;
use regex::Regex;

static HMS: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^(?:(\d+)h)?(?:(\d+)m(?:in)?)?(?:(\d+(?:\.\d+)?)s?)?$").unwrap());
static NOMBRE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\d+(?:\.\d+)?$").unwrap());

/// Lit « 90 », « 1:30 », « 1:02:03 » ou « 1h02m03s » ; `None` si illisible.
pub fn parse_timecode(input: &str) -> Option<f64> {
    let s = input.trim().to_lowercase().replacen(',', ".", 1);
    if s.is_empty() {
        return None;
    }
    if s.contains('h') || s.contains('m') {
        if let Some(c) = HMS.captures(&s) {
            let n = |i: usize| c.get(i).and_then(|m| m.as_str().parse::<f64>().ok()).unwrap_or(0.0);
            return Some(n(1) * 3600.0 + n(2) * 60.0 + n(3));
        }
    }
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() > 3 || parts.iter().any(|p| !NOMBRE.is_match(p)) {
        return None;
    }
    Some(parts.iter().fold(0.0, |t, p| t * 60.0 + p.parse::<f64>().unwrap_or(0.0)))
}

/// Résultat de [`build_section`].
#[derive(Debug, Clone, PartialEq)]
pub enum Section {
    /// Média entier.
    Whole,
    /// « début-fin » en secondes.
    Range(String),
    /// Saisie invalide.
    Invalid,
}

fn n(x: f64) -> String {
    let r = (x * 1000.0).round() / 1000.0;
    if r.fract() == 0.0 { format!("{}", r as i64) } else { format!("{r}") }
}

/// « début-fin » pour le moteur ; fin vide = jusqu'à la fin, début vide = depuis le début.
pub fn build_section(debut: &str, fin: &str, duration: Option<f64>) -> Section {
    if debut.trim().is_empty() && fin.trim().is_empty() {
        return Section::Whole;
    }
    let start = if debut.trim().is_empty() { Some(0.0) } else { parse_timecode(debut) };
    let end = if fin.trim().is_empty() { duration } else { parse_timecode(fin) };
    let (Some(start), Some(end)) = (start, end) else { return Section::Invalid };
    if end <= start {
        return Section::Invalid;
    }
    let dur = duration.filter(|d| *d > 0.0);
    if let Some(d) = dur {
        if start >= d {
            return Section::Invalid;
        }
    }
    let bornee = match dur {
        Some(d) => end.min(d.ceil()),
        None => end,
    };
    Section::Range(format!("{}-{}", n(start), n(bornee)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saisie_secondes_mmss_hmmss_et_hms() {
        assert_eq!(parse_timecode("90"), Some(90.0));
        assert_eq!(parse_timecode("1:30"), Some(90.0));
        assert_eq!(parse_timecode("1:02:03"), Some(3723.0));
        assert_eq!(parse_timecode("1h02m03s"), Some(3723.0));
        assert_eq!(parse_timecode("abc"), None);
        assert_eq!(parse_timecode("1:2:3:4"), None);
    }

    #[test]
    fn fin_ou_debut_vides() {
        assert_eq!(build_section("", "", Some(7726.0)), Section::Whole);
        assert_eq!(build_section("1:00:00", "", Some(7726.0)), Section::Range("3600-7726".into()));
        assert_eq!(build_section("", "10:00", Some(7726.0)), Section::Range("0-600".into()));
    }

    #[test]
    fn saisies_refusees() {
        assert_eq!(build_section("10:00", "5:00", Some(7726.0)), Section::Invalid);
        assert_eq!(build_section("3:00:00", "", Some(7726.0)), Section::Invalid);
        assert_eq!(build_section("x", "", Some(7726.0)), Section::Invalid);
    }
}
