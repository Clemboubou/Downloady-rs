//! Icône de la zone de notification, son menu et les notifications de fin.
//!
//! Un fil dédié possède une fenêtre cachée et sa boucle de messages.
//! POURQUOI Shell_NotifyIcon directement : les bulles (NIF_INFO) deviennent des
//! notifications Windows 10/11 sans identifiant d'application ni raccourci à
//! installer, ce qu'exigent les toasts WinRT d'une application non empaquetée.

use crate::wide::{fill, wide};
use std::cell::RefCell;
use std::sync::{Arc, Mutex};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW,
    GetCursorPos, GetMessageW, LoadIconW, PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, TrackPopupMenu,
    TranslateMessage, HICON, ICONINFO, IDI_APPLICATION, MF_SEPARATOR, MF_STRING, MSG, TPM_BOTTOMALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, WINDOW_EX_STYLE,
    WM_APP, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WNDCLASSW, WS_OVERLAPPED,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayEvent {
    Show,
    PauseAll,
    ResumeAll,
    OpenFolder,
    Quit,
    /// Clic sur une notification.
    NoticeClicked,
}

/// Libellés du menu, dans l'ordre : afficher, tout en pause, tout reprendre, dossier, quitter.
pub type Labels = [String; 5];

pub fn labels(english: bool) -> Labels {
    if english {
        ["Show", "Pause all", "Resume all", "Open folder", "Quit"].map(String::from)
    } else {
        ["Afficher", "Tout mettre en pause", "Tout reprendre", "Ouvrir le dossier", "Quitter"].map(String::from)
    }
}

const WM_TRAY: u32 = WM_APP + 1;
const WM_APPLY: u32 = WM_APP + 2;
const WM_STOP: u32 = WM_APP + 3;
const NIN_BALLOONUSERCLICK: u32 = 0x0400 + 5;

#[derive(Default)]
struct Pending {
    tooltip: Option<String>,
    labels: Option<Labels>,
    notices: Vec<(String, String)>,
}

struct ThreadState {
    pending: Arc<Mutex<Pending>>,
    on_event: Box<dyn Fn(TrayEvent) + Send>,
    labels: Labels,
    tooltip: String,
    icon: HICON,
    taskbar_created: u32,
}

thread_local! {
    static ETAT: RefCell<Option<ThreadState>> = const { RefCell::new(None) };
}

pub struct Tray {
    hwnd: isize,
    pending: Arc<Mutex<Pending>>,
}

/// Icône 32 bits à partir de pixels RGBA.
fn icon_from_rgba(rgba: &[u8], w: u32, h: u32) -> Option<HICON> {
    if rgba.len() != (w * h * 4) as usize {
        return None;
    }
    let bgra: Vec<u8> = rgba.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect();
    let mask = vec![0u8; ((w + 15) / 16 * 2 * h) as usize];
    unsafe {
        let color = CreateBitmap(w as i32, h as i32, 1, 32, Some(bgra.as_ptr() as *const _));
        let masque = CreateBitmap(w as i32, h as i32, 1, 1, Some(mask.as_ptr() as *const _));
        let info = ICONINFO { fIcon: true.into(), xHotspot: 0, yHotspot: 0, hbmMask: masque, hbmColor: color };
        let icon = CreateIconIndirect(&info).ok();
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(masque.into());
        icon
    }
}

fn data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, ..Default::default() }
}

fn add_icon(hwnd: HWND, s: &ThreadState) {
    let mut d = data(hwnd);
    d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    d.uCallbackMessage = WM_TRAY;
    d.hIcon = s.icon;
    fill(&mut d.szTip, &s.tooltip);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_ADD, &d);
    }
}

fn show_menu(hwnd: HWND, s: &ThreadState) -> Option<TrayEvent> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        let items = [(1usize, &s.labels[0]), (2, &s.labels[1]), (3, &s.labels[2]), (4, &s.labels[3])];
        for (id, l) in items {
            let w = wide(l);
            let _ = AppendMenuW(menu, MF_STRING, id, PCWSTR(w.as_ptr()));
            if id == 1 || id == 3 {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            }
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let q = wide(&s.labels[4]);
        let _ = AppendMenuW(menu, MF_STRING, 5, PCWSTR(q.as_ptr()));
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        // Sans premier plan, le menu ne se ferme pas quand on clique ailleurs.
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, pt.x, pt.y, Some(0), hwnd, None);
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        match cmd.0 {
            1 => Some(TrayEvent::Show),
            2 => Some(TrayEvent::PauseAll),
            3 => Some(TrayEvent::ResumeAll),
            4 => Some(TrayEvent::OpenFolder),
            5 => Some(TrayEvent::Quit),
            _ => None,
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let handled = ETAT.with(|e| {
        let mut e = e.borrow_mut();
        let s = e.as_mut()?;
        if msg == s.taskbar_created && s.taskbar_created != 0 {
            add_icon(hwnd, s);
            return Some(LRESULT(0));
        }
        match msg {
            WM_TRAY => {
                let ev = match lp.0 as u32 & 0xFFFF {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => Some(TrayEvent::Show),
                    WM_RBUTTONUP => show_menu(hwnd, s),
                    NIN_BALLOONUSERCLICK => Some(TrayEvent::NoticeClicked),
                    _ => None,
                };
                if let Some(ev) = ev {
                    (s.on_event)(ev);
                }
                Some(LRESULT(0))
            }
            WM_APPLY => {
                let p = std::mem::take(&mut *s.pending.lock().unwrap_or_else(|x| x.into_inner()));
                if let Some(l) = p.labels {
                    s.labels = l;
                }
                if let Some(t) = p.tooltip {
                    s.tooltip = t;
                    let mut d = data(hwnd);
                    d.uFlags = NIF_TIP;
                    fill(&mut d.szTip, &s.tooltip);
                    let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
                }
                for (title, body) in p.notices {
                    let mut d = data(hwnd);
                    d.uFlags = NIF_INFO;
                    d.dwInfoFlags = NIIF_INFO;
                    fill(&mut d.szInfoTitle, &title);
                    fill(&mut d.szInfo, &body);
                    let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
                }
                Some(LRESULT(0))
            }
            WM_STOP => {
                let _ = Shell_NotifyIconW(NIM_DELETE, &data(hwnd));
                let _ = DestroyIcon(s.icon);
                let _ = DestroyWindow(hwnd);
                PostQuitMessage(0);
                Some(LRESULT(0))
            }
            _ => None,
        }
    });
    handled.unwrap_or_else(|| DefWindowProcW(hwnd, msg, wp, lp))
}

impl Tray {
    /// Crée l'icône dans un fil dédié. `icon` : pixels RGBA et taille.
    pub fn start(tooltip: &str, labels: Labels, icon: Option<(Vec<u8>, u32, u32)>, on_event: impl Fn(TrayEvent) + Send + 'static) -> Result<Tray, String> {
        let pending = Arc::new(Mutex::new(Pending::default()));
        let (tx, rx) = std::sync::mpsc::channel::<Result<isize, String>>();
        let p2 = pending.clone();
        let tooltip = tooltip.to_string();
        std::thread::Builder::new()
            .name("tray".into())
            .spawn(move || unsafe {
                let inst = match GetModuleHandleW(None) {
                    Ok(h) => h,
                    Err(e) => {
                        let _ = tx.send(Err(e.to_string()));
                        return;
                    }
                };
                let class = wide("DownloadyRsTray");
                let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: inst.into(), lpszClassName: PCWSTR(class.as_ptr()), ..Default::default() };
                RegisterClassW(&wc);
                let hwnd = match CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    PCWSTR(class.as_ptr()),
                    PCWSTR(class.as_ptr()),
                    WS_OVERLAPPED,
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    Some(inst.into()),
                    None,
                ) {
                    Ok(h) => h,
                    Err(e) => {
                        let _ = tx.send(Err(e.to_string()));
                        return;
                    }
                };
                let hicon = icon
                    .and_then(|(px, w, h)| icon_from_rgba(&px, w, h))
                    .or_else(|| LoadIconW(None, IDI_APPLICATION).ok())
                    .unwrap_or_default();
                let tc = wide("TaskbarCreated");
                let state = ThreadState {
                    pending: p2,
                    on_event: Box::new(on_event),
                    labels,
                    tooltip,
                    icon: hicon,
                    taskbar_created: RegisterWindowMessageW(PCWSTR(tc.as_ptr())),
                };
                add_icon(hwnd, &state);
                ETAT.with(|e| *e.borrow_mut() = Some(state));
                let _ = tx.send(Ok(hwnd.0 as isize));
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                ETAT.with(|e| *e.borrow_mut() = None);
            })
            .map_err(|e| e.to_string())?;
        let hwnd = rx.recv().map_err(|e| e.to_string())??;
        Ok(Tray { hwnd, pending })
    }

    fn poke(&self, msg: u32) {
        unsafe {
            let _ = PostMessageW(Some(HWND(self.hwnd as *mut _)), msg, WPARAM(0), LPARAM(0));
        }
    }

    pub fn set_tooltip(&self, t: &str) {
        self.pending.lock().unwrap().tooltip = Some(t.to_string());
        self.poke(WM_APPLY);
    }

    pub fn set_labels(&self, l: Labels) {
        self.pending.lock().unwrap().labels = Some(l);
        self.poke(WM_APPLY);
    }

    /// Notification Windows (bulle convertie en toast par Windows 10/11).
    pub fn notify(&self, title: &str, body: &str) {
        self.pending.lock().unwrap().notices.push((title.to_string(), body.to_string()));
        self.poke(WM_APPLY);
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.poke(WM_STOP);
    }
}
