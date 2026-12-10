//! Emplacements sur disque.
//!
//! `userData` = `%APPDATA%\downloady-rs` : distinct de la version Electron
//! (`%APPDATA%\downloady`) pour que les deux puissent coexister sans se
//! disputer la même base. La variable `DOWNLOADY_USER_DATA` le remplace (tests).

use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub user_data: PathBuf,
}

impl AppPaths {
    pub fn detect() -> Self {
        if let Ok(p) = std::env::var("DOWNLOADY_USER_DATA") {
            if !p.trim().is_empty() {
                return Self { user_data: PathBuf::from(p) };
            }
        }
        let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
        Self { user_data: base.join("downloady-rs") }
    }

    pub fn at(user_data: impl Into<PathBuf>) -> Self {
        Self { user_data: user_data.into() }
    }

    pub fn db(&self) -> PathBuf {
        self.user_data.join("downloads.db")
    }
    pub fn settings(&self) -> PathBuf {
        self.user_data.join("settings.json")
    }
    pub fn window_state(&self) -> PathBuf {
        self.user_data.join("window-state.json")
    }
    pub fn recent(&self) -> PathBuf {
        self.user_data.join("recent.json")
    }
    pub fn logs(&self) -> PathBuf {
        self.user_data.join("logs")
    }
    pub fn bin(&self) -> PathBuf {
        self.user_data.join("bin")
    }
    pub fn tmp(&self) -> PathBuf {
        self.user_data.join("tmp")
    }

    /// Dossier de sortie par défaut : `<Téléchargements>\Downloady`.
    pub fn default_download_dir() -> PathBuf {
        dirs::download_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Downloady")
    }
}
