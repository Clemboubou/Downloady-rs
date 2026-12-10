//! Notifications Windows (toasts) pour une application non empaquetée.
//!
//! L'identifiant d'application (AUMID) est déclaré dans HKCU
//! (`Software\Classes\AppUserModelId\<id>`) : Windows 10/11 affiche alors les
//! toasts sans raccourci du menu Démarrer. Le clic est reçu tant que
//! l'application tourne (événement `Activated`).

use crate::wide::wide;
use windows::core::{HSTRING, PCWSTR};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
use windows::Win32::System::Registry::{RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ};
use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;

pub const AUMID: &str = "com.downloady.rs";

fn reg_set(path: &str, name: &str, value: &str) -> Result<(), String> {
    unsafe {
        let mut key = HKEY::default();
        let p = wide(path);
        RegCreateKeyExW(HKEY_CURRENT_USER, PCWSTR(p.as_ptr()), None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut key, None)
            .ok()
            .map_err(|e| e.to_string())?;
        let (n, v) = (wide(name), wide(value));
        let bytes = std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 2);
        let r = RegSetValueExW(key, PCWSTR(n.as_ptr()), None, REG_SZ, Some(bytes));
        let _ = RegCloseKey(key);
        r.ok().map_err(|e| e.to_string())
    }
}

/// Déclare l'identifiant (nom affiché, icône) et l'associe au processus courant.
pub fn register(display_name: &str, icon_png: Option<&std::path::Path>) -> Result<(), String> {
    let base = format!("Software\\Classes\\AppUserModelId\\{AUMID}");
    reg_set(&base, "DisplayName", display_name)?;
    if let Some(i) = icon_png {
        reg_set(&base, "IconUri", &i.to_string_lossy())?;
    }
    let id = wide(AUMID);
    unsafe { SetCurrentProcessExplicitAppUserModelID(PCWSTR(id.as_ptr())) }.map_err(|e| e.to_string())
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// Affiche un toast ; `on_click` est appelé si l'utilisateur clique dessus.
pub fn show(title: &str, body: &str, on_click: impl Fn() + Send + Sync + 'static) -> Result<(), String> {
    let lignes: String = body.lines().map(|l| format!("<text>{}</text>", xml_escape(l))).collect::<Vec<_>>().join("");
    let xml = format!(
        "<toast><visual><binding template=\"ToastGeneric\"><text>{}</text>{}</binding></visual></toast>",
        xml_escape(title),
        lignes
    );
    let r = (|| -> windows::core::Result<()> {
        let doc = XmlDocument::new()?;
        doc.LoadXml(&HSTRING::from(xml))?;
        let toast = ToastNotification::CreateToastNotification(&doc)?;
        toast.Activated(&TypedEventHandler::new(move |_, _| {
            on_click();
            Ok(())
        }))?;
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(AUMID))?.Show(&toast)
    })();
    r.map_err(|e| e.to_string())
}

/// Thème sombre demandé par Windows pour les applications ?
pub fn prefers_dark() -> bool {
    use windows::Win32::System::Registry::{RegGetValueW, RRF_RT_REG_DWORD};
    let (k, v) = (wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"), wide("AppsUseLightTheme"));
    let mut data: u32 = 1;
    let mut size = 4u32;
    let r = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), PCWSTR(v.as_ptr()), RRF_RT_REG_DWORD, None, Some(&mut data as *mut u32 as *mut _), Some(&mut size))
    };
    r.is_ok() && data == 0
}

#[cfg(test)]
mod tests {
    #[test]
    fn echappement() {
        assert_eq!(super::xml_escape("a<b>&\"c'"), "a&lt;b&gt;&amp;&quot;c&apos;");
    }
}
