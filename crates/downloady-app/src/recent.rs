//! « Récents » de l'accueil : 5 dernières analyses, dans `userData\recent.json`.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const MAX: usize = 5;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Recent {
    pub url: String,
    pub title: String,
}

pub struct Recents {
    file: PathBuf,
    pub list: Vec<Recent>,
}

impl Recents {
    pub fn load(file: &Path) -> Self {
        let list = std::fs::read_to_string(file).ok().and_then(|t| serde_json::from_str::<Vec<Recent>>(&t).ok()).unwrap_or_default();
        Self { file: file.to_path_buf(), list: list.into_iter().take(MAX).collect() }
    }

    fn save(&self) {
        if let Ok(t) = serde_json::to_string(&self.list) {
            let tmp = self.file.with_extension("json.tmp");
            if std::fs::write(&tmp, t).is_ok() {
                let _ = std::fs::rename(&tmp, &self.file);
            }
        }
    }

    pub fn push(&mut self, url: &str, title: &str) {
        self.list.retain(|r| r.url != url);
        self.list.insert(0, Recent { url: url.into(), title: title.chars().take(200).collect() });
        self.list.truncate(MAX);
        self.save();
    }

    pub fn clear(&mut self) {
        self.list.clear();
        self.save();
    }
}
