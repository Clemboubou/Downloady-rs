//! Mise en forme des tailles, débits et durées (ex-`lib/utils.ts`).

fn positif(n: Option<f64>) -> Option<f64> {
    n.filter(|v| v.is_finite() && *v > 0.0)
}

/// « 12.3 Mo », « — » si inconnu.
pub fn format_bytes(n: Option<f64>) -> String {
    let Some(mut v) = positif(n) else { return "—".into() };
    const UNITS: [&str; 5] = ["o", "Ko", "Mo", "Go", "To"];
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    // 1023,7 Ko s'arrondirait en « 1024 Ko » : on passe à l'unité suivante.
    if v.round() >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    let dec = if v < 10.0 && i > 0 { 1 } else { 0 };
    format!("{:.*} {}", dec, v, UNITS[i])
}

pub fn format_speed(n: Option<f64>) -> String {
    match positif(n) {
        Some(_) => format!("{}/s", format_bytes(n)),
        None => String::new(),
    }
}

pub fn format_eta(s: Option<f64>) -> String {
    let Some(s) = positif(s) else { return String::new() };
    let m = (s / 60.0).floor() as u64;
    let sec = (s % 60.0).floor() as u64;
    if m >= 60 {
        return format!("{} h {} min", m / 60, m % 60);
    }
    if m > 0 { format!("{m} min {sec}s") } else { format!("{}s", sec.max(1)) }
}

pub fn format_duration(s: Option<f64>) -> String {
    let Some(s) = positif(s) else { return String::new() };
    let h = (s / 3600.0).floor() as u64;
    let m = ((s % 3600.0) / 60.0).floor() as u64;
    let sec = (s % 60.0).floor() as u64;
    if h > 0 { format!("{h}:{m:02}:{sec:02}") } else { format!("{m}:{sec:02}") }
}

/// « 1:05 », « 1:02:03 », avec un dixième seulement s'il est significatif.
pub fn format_time(s: f64) -> String {
    let total = ((s * 10.0).round() / 10.0).max(0.0);
    let h = (total / 3600.0).floor() as u64;
    let m = ((total % 3600.0) / 60.0).floor() as u64;
    let sec = ((total % 60.0) * 10.0).round() / 10.0;
    let sec_txt = if sec.fract() == 0.0 { format!("{:02}", sec as u64) } else { format!("{:04.1}", sec) };
    if h > 0 { format!("{h}:{m:02}:{sec_txt}") } else { format!("{m}:{sec_txt}") }
}

/// Accepte « 90 », « 1:30 », « 1:02:03 », « 1:30,5 ». `None` si invalide.
pub fn parse_time(txt: &str) -> Option<f64> {
    let v = txt.trim().replacen(',', ".", 1);
    let re = regex::Regex::new(r"^\d+(:\d{1,2}){0,2}(\.\d+)?$").unwrap();
    if !re.is_match(&v) {
        return None;
    }
    let parts: Vec<f64> = v.split(':').map(|p| p.parse::<f64>().unwrap_or(0.0)).collect();
    if parts.iter().skip(1).any(|n| *n >= 60.0) {
        return None;
    }
    Some(parts.iter().fold(0.0, |acc, n| acc * 60.0 + n))
}

/// Extension réellement livrée : le chemin fait foi.
pub fn real_ext(file_path: Option<&str>, fallback: &str) -> String {
    let from_path = file_path.and_then(|p| {
        let name = p.rsplit(['/', '\\']).next().unwrap_or(p);
        name.rsplit_once('.').map(|(_, e)| e.to_string()).filter(|e| !e.is_empty())
    });
    from_path.unwrap_or_else(|| fallback.to_string()).to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn octets() {
        assert_eq!(format_bytes(None), "—");
        assert_eq!(format_bytes(Some(500.0)), "500 o");
        assert_eq!(format_bytes(Some(1023.7 * 1024.0)), "1.0 Mo");
        assert_eq!(format_bytes(Some(15.0 * 1024.0 * 1024.0)), "15 Mo");
        assert_eq!(format_speed(Some(f64::NAN)), "");
    }

    #[test]
    fn eta() {
        assert_eq!(format_eta(Some(3600.0)), "1 h 0 min");
        assert_eq!(format_eta(Some(65.0)), "1 min 5s");
        assert_eq!(format_eta(Some(0.4)), "1s");
    }

    #[test]
    fn durees() {
        assert_eq!(format_duration(Some(3723.0)), "1:02:03");
        assert_eq!(format_time(65.0), "1:05");
        assert_eq!(format_time(90.5), "1:30.5");
        assert_eq!(parse_time("1:30,5"), Some(90.5));
        assert_eq!(parse_time("1:75"), None);
        assert_eq!(real_ext(Some("C:\\a\\b.WEBM"), "m4a"), "webm");
    }
}
