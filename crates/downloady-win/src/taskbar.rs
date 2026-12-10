//! Progression globale dans le bouton de la barre des tâches.

use downloady_core::{DownloadItem, DownloadProgress, DownloadStatus};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TaskbarMode {
    None,
    Normal,
    Indeterminate,
}

/// Agrège les téléchargements actifs en une seule barre (logique pure).
#[derive(Default)]
pub struct TaskbarAggregator {
    jobs: HashMap<String, (f64, bool)>,
    dernier: Option<(TaskbarMode, i64)>,
}

impl TaskbarAggregator {
    pub fn on_progress(&mut self, p: &DownloadProgress) {
        if !matches!(p.status, DownloadStatus::Downloading | DownloadStatus::Processing) {
            return;
        }
        let v = if p.progress.is_finite() { p.progress.clamp(0.0, 100.0) } else { 0.0 };
        self.jobs.insert(p.id.clone(), (v, p.status == DownloadStatus::Processing));
    }

    pub fn on_updated(&mut self, i: &DownloadItem) {
        if matches!(i.status, DownloadStatus::Downloading | DownloadStatus::Processing) {
            let connu = self.jobs.get(&i.id).map(|j| j.0).unwrap_or(i.progress);
            self.jobs.insert(i.id.clone(), (connu, i.status == DownloadStatus::Processing));
        } else {
            self.jobs.remove(&i.id);
        }
    }

    pub fn remove(&mut self, id: &str) {
        self.jobs.remove(id);
    }

    /// État à appliquer s'il a changé : (fraction 0..1, mode).
    pub fn flush(&mut self) -> Option<(f64, TaskbarMode)> {
        let (fraction, mode) = if self.jobs.is_empty() {
            (-1.0, TaskbarMode::None)
        } else {
            let somme: f64 = self.jobs.values().map(|j| j.0).sum();
            let dl = self.jobs.values().any(|j| !j.1);
            (somme / self.jobs.len() as f64 / 100.0, if dl { TaskbarMode::Normal } else { TaskbarMode::Indeterminate })
        };
        let cle = (mode, (fraction * 100.0).round() as i64);
        if self.dernier == Some(cle) {
            return None;
        }
        self.dernier = Some(cle);
        Some((fraction, mode))
    }
}

/// Applique l'état au bouton de la fenêtre `hwnd` (ITaskbarList3).
#[cfg(windows)]
pub fn apply(hwnd: isize, fraction: f64, mode: TaskbarMode) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{ITaskbarList3, TaskbarList, TBPF_INDETERMINATE, TBPF_NOPROGRESS, TBPF_NORMAL};
    thread_local! {
        static LISTE: std::cell::RefCell<Option<ITaskbarList3>> = const { std::cell::RefCell::new(None) };
    }
    LISTE.with(|l| unsafe {
        let mut l = l.borrow_mut();
        if l.is_none() {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            if let Ok(t) = CoCreateInstance::<_, ITaskbarList3>(&TaskbarList, None, CLSCTX_INPROC_SERVER) {
                if t.HrInit().is_ok() {
                    *l = Some(t);
                }
            }
        }
        let Some(t) = l.as_ref() else { return };
        let h = HWND(hwnd as *mut _);
        match mode {
            TaskbarMode::None => {
                let _ = t.SetProgressState(h, TBPF_NOPROGRESS);
            }
            TaskbarMode::Indeterminate => {
                let _ = t.SetProgressState(h, TBPF_INDETERMINATE);
            }
            TaskbarMode::Normal => {
                let _ = t.SetProgressState(h, TBPF_NORMAL);
                let _ = t.SetProgressValue(h, (fraction.clamp(0.0, 1.0) * 1000.0) as u64, 1000);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agregation() {
        let mut t = TaskbarAggregator::default();
        assert_eq!(t.flush(), Some((-1.0, TaskbarMode::None)));
        assert_eq!(t.flush(), None);
        let p = |id: &str, v: f64, s| DownloadProgress { id: id.into(), status: s, progress: v, downloaded_bytes: 0, total_bytes: None, speed: None, eta: None };
        t.on_progress(&p("a", 50.0, DownloadStatus::Downloading));
        t.on_progress(&p("b", 100.0, DownloadStatus::Processing));
        assert_eq!(t.flush(), Some((0.75, TaskbarMode::Normal)));
        t.remove("a");
        assert_eq!(t.flush(), Some((1.0, TaskbarMode::Indeterminate)));
    }
}
