//! Liens `downloady://process?url=…` (bouton du navigateur, raccourcis).

const MAX_LINK_LENGTH: usize = 8192;
const MAX_TARGET_LENGTH: usize = 4096;
pub const SCHEME: &str = "downloady";

/// Rend l'URL http(s) à traiter, ou `None` si le lien est invalide.
pub fn parse_deep_link(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.len() > MAX_LINK_LENGTH {
        return None;
    }
    let u = url::Url::parse(raw.trim()).ok()?;
    if u.scheme() != SCHEME {
        return None;
    }
    let action = match u.host_str() {
        Some(h) if !h.is_empty() => h.to_string(),
        _ => u.path().trim_start_matches('/').split('/').next().unwrap_or("").to_string(),
    };
    if !action.eq_ignore_ascii_case("process") {
        return None;
    }
    let target = u.query_pairs().find(|(k, _)| k == "url").map(|(_, v)| v.trim().to_string())?;
    if target.is_empty() || target.len() > MAX_TARGET_LENGTH || target.chars().any(|c| c.is_control()) {
        return None;
    }
    let t = url::Url::parse(&target).ok()?;
    if !matches!(t.scheme(), "http" | "https") || t.host_str().map_or(true, str::is_empty) {
        return None;
    }
    Some(t.to_string())
}

/// Premier argument de la ligne de commande qui ressemble à un lien `downloady://`.
pub fn find_protocol_arg(args: &[String]) -> Option<String> {
    args.iter().find(|a| a.to_ascii_lowercase().starts_with("downloady://")).cloned()
}

/// Inscrit `downloady://` pour l'utilisateur courant (HKCU, sans droits admin).
#[cfg(windows)]
pub fn register_protocol(exe: &std::path::Path) -> Result<(), String> {
    use crate::wide::wide;
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ};

    fn set(path: &str, name: Option<&str>, value: &str) -> Result<(), String> {
        unsafe {
            let mut key = HKEY::default();
            let p = wide(path);
            RegCreateKeyExW(HKEY_CURRENT_USER, PCWSTR(p.as_ptr()), None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut key, None)
                .ok()
                .map_err(|e| e.to_string())?;
            let n = name.map(wide);
            let v = wide(value);
            let bytes = std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 2);
            let r = RegSetValueExW(key, n.as_ref().map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr())), None, REG_SZ, Some(bytes));
            let _ = RegCloseKey(key);
            r.ok().map_err(|e| e.to_string())
        }
    }
    let exe = exe.to_string_lossy();
    let base = format!("Software\\Classes\\{SCHEME}");
    set(&base, None, "URL:Downloady")?;
    set(&base, Some("URL Protocol"), "")?;
    set(&format!("{base}\\DefaultIcon"), None, &format!("\"{exe}\",0"))?;
    set(&format!("{base}\\shell\\open\\command"), None, &format!("\"{exe}\" \"%1\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn liens() {
        assert_eq!(parse_deep_link("downloady://process?url=https%3A%2F%2Fx.fr%2Fv").as_deref(), Some("https://x.fr/v"));
        assert_eq!(parse_deep_link("downloady:///process?url=https://x.fr/v").as_deref(), Some("https://x.fr/v"));
        assert_eq!(parse_deep_link("downloady://autre?url=https://x.fr"), None);
        assert_eq!(parse_deep_link("downloady://process?url=file:///C:/a"), None);
        assert_eq!(parse_deep_link("http://process?url=https://x.fr"), None);
        assert_eq!(parse_deep_link("downloady://process?url=https://x.fr/%0Aa"), None);
        assert_eq!(parse_deep_link("downloady://process"), None);
        let args = vec!["app.exe".to_string(), "DOWNLOADY://process?url=https://a.b".to_string()];
        assert_eq!(find_protocol_arg(&args).as_deref(), Some("DOWNLOADY://process?url=https://a.b"));
    }
}
