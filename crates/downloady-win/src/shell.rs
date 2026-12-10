//! Explorateur, navigateur et corbeille, sans PowerShell ni processus fils.
//!
//! L'appelant vérifie AVANT tout appel que le chemin est connu de la base
//! (`Engine::knows_file_path`) : ces fonctions ne filtrent rien elles-mêmes.

use crate::wide::wide;
use std::path::Path;
use windows::core::PCWSTR;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
use windows::Win32::UI::Shell::{
    ILCreateFromPathW, ILFree, SHFileOperationW, SHOpenFolderAndSelectItems, ShellExecuteW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI,
    FOF_SILENT, FO_DELETE, SHFILEOPSTRUCTW,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SW_SHOWNORMAL};

/// Initialise COM (STA) le temps de `f`, comme l'exige le Shell.
/// À appeler hors du fil de l'interface : l'Explorateur peut répondre lentement.
fn with_com<T>(f: impl FnOnce() -> T) -> T {
    let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    let r = f();
    if hr.is_ok() {
        unsafe { CoUninitialize() };
    }
    r
}

fn shell_execute(target: &str) -> Result<(), String> {
    let (verb, t) = (wide("open"), wide(target));
    let r = with_com(|| unsafe { ShellExecuteW(Some(HWND::default()), PCWSTR(verb.as_ptr()), PCWSTR(t.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) });
    if r.0 as isize > 32 {
        Ok(())
    } else {
        Err(format!("ShellExecute a échoué (code {})", r.0 as isize))
    }
}

/// Ouvre un fichier avec son application par défaut.
pub fn open_path(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err("Fichier introuvable : il a été déplacé ou supprimé.".into());
    }
    shell_execute(&path.to_string_lossy())
}

/// Ouvre un dossier dans l'Explorateur.
pub fn open_folder(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    shell_execute(&dir.to_string_lossy())
}

/// Ouvre une page http(s) dans le navigateur par défaut.
pub fn open_url(url: &str) -> Result<(), String> {
    let u = url::Url::parse(url).map_err(|_| "URL invalide".to_string())?;
    if !matches!(u.scheme(), "http" | "https") {
        return Err("Seules les URL http(s) sont acceptées".into());
    }
    shell_execute(u.as_str())
}

/// Ouvre l'Explorateur sur le dossier du fichier, fichier sélectionné.
pub fn show_in_folder(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return match path.parent() {
            Some(d) if d.exists() => open_folder(d),
            _ => Err("Fichier introuvable : il a été déplacé ou supprimé.".into()),
        };
    }
    with_com(|| unsafe {
        let p = wide(&path.to_string_lossy());
        let pidl = ILCreateFromPathW(PCWSTR(p.as_ptr()));
        if pidl.is_null() {
            return Err("Chemin illisible".into());
        }
        let r = SHOpenFolderAndSelectItems(pidl, None, 0);
        ILFree(Some(pidl));
        r.map_err(|e| e.to_string())
    })
}

/// Envoie un fichier à la corbeille (annulable depuis l'Explorateur).
pub fn move_to_trash(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }
    let abs = std::path::absolute(path).map_err(|e| e.to_string())?;
    // Double zéro final exigé par SHFileOperation.
    let mut from: Vec<u16> = abs.to_string_lossy().encode_utf16().collect();
    from.extend([0, 0]);
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).0 as u16,
        ..Default::default()
    };
    let r = unsafe { SHFileOperationW(&mut op) };
    if r != 0 || op.fAnyOperationsAborted.as_bool() {
        return Err(format!("Mise à la corbeille impossible (code {r}) : le fichier est peut-être ouvert ailleurs."));
    }
    Ok(())
}

/// La fenêtre `hwnd` est-elle au premier plan ?
pub fn is_foreground(hwnd: isize) -> bool {
    unsafe { GetForegroundWindow().0 as isize == hwnd }
}

/// Zones utiles (sans barre des tâches) de tous les écrans : (x, y, largeur, hauteur).
pub fn monitor_work_areas() -> Vec<(i32, i32, i32, i32)> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};

    unsafe extern "system" fn cb(m: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        let v = &mut *(data.0 as *mut Vec<(i32, i32, i32, i32)>);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(m, &mut mi).as_bool() {
            let r = mi.rcWork;
            v.push((r.left, r.top, r.right - r.left, r.bottom - r.top));
        }
        BOOL(1)
    }
    let mut v: Vec<(i32, i32, i32, i32)> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut v as *mut _ as isize));
    }
    v
}
