//! `settings.json` : lecture tolérante, validation, écriture atomique.

use crate::logger::Logger;
use downloady_core::settings::{apply, from_file_json, sanitize};
use downloady_core::SettingsData;
use serde_json::Value;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

pub struct SettingsStore {
    path: PathBuf,
    data: RwLock<SettingsData>,
    logger: Arc<Logger>,
}

impl SettingsStore {
    pub fn open(path: impl Into<PathBuf>, logger: Arc<Logger>) -> Self {
        let path = path.into();
        let data = Self::load(&path, &logger);
        Self { path, data: RwLock::new(data), logger }
    }

    fn load(path: &PathBuf, logger: &Logger) -> SettingsData {
        let Ok(brut) = fs::read_to_string(path) else { return SettingsData::default() };
        // Sans la marque d'ordre d'octets : le Bloc-notes en ajoute une.
        let brut = brut.trim_start_matches('\u{feff}');
        match serde_json::from_str::<Value>(brut) {
            Ok(v) if v.is_object() => from_file_json(&v),
            Ok(_) | Err(_) => {
                let sauvegarde = PathBuf::from(format!("{}.corrupt", path.display()));
                match fs::rename(path, &sauvegarde) {
                    Ok(()) => logger.error(
                        "réglages",
                        &format!("settings.json illisible — conservé sous {}, retour aux valeurs par défaut", sauvegarde.display()),
                    ),
                    Err(e) => logger.error("réglages", &format!("settings.json illisible et non renommable : {e}")),
                }
                SettingsData::default()
            }
        }
    }

    fn persist(&self, data: &SettingsData) {
        let tmp = PathBuf::from(format!("{}.tmp", self.path.display()));
        if let Some(dir) = self.path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let res = serde_json::to_string_pretty(data)
            .map_err(|e| e.to_string())
            .and_then(|txt| fs::write(&tmp, txt).map_err(|e| e.to_string()))
            .and_then(|_| fs::rename(&tmp, &self.path).map_err(|e| e.to_string()));
        if let Err(e) = res {
            self.logger.error("réglages", &format!("enregistrement impossible ({}) : {e}", self.path.display()));
        }
    }

    pub fn get_all(&self) -> SettingsData {
        self.data.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Applique un patch JSON (clés camelCase) ; renvoie les réglages retenus.
    pub fn set(&self, patch: &Value) -> SettingsData {
        let r = sanitize(patch);
        for k in &r.refused {
            self.logger.warn("réglages", &format!("valeur refusée pour « {k} » : {}", patch.get(k).cloned().unwrap_or(Value::Null)));
        }
        let mut guard = self.data.write().unwrap_or_else(|e| e.into_inner());
        *guard = apply(&guard, &r.accepted);
        let snapshot = guard.clone();
        drop(guard);
        self.persist(&snapshot);
        snapshot
    }

    /// Remplace tout par les valeurs d'usine.
    pub fn reset(&self) -> SettingsData {
        let d = SettingsData::default();
        *self.data.write().unwrap_or_else(|e| e.into_inner()) = d.clone();
        self.persist(&d);
        d
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bom_corrompu_et_atomique() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.json");
        fs::write(&p, "\u{feff}{\"language\":\"en\",\"concurrency\":5}").unwrap();
        let s = SettingsStore::open(&p, Arc::new(Logger::null()));
        assert_eq!(s.get_all().language, "en");
        assert_eq!(s.get_all().concurrency, 5);

        let out = s.set(&json!({ "concurrency": 12, "theme": "rose" }));
        assert_eq!(out.concurrency, 10);
        assert!(!dir.path().join("settings.json.tmp").exists());
        let relu: Value = serde_json::from_str(&fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(relu["concurrency"], 10);

        fs::write(&p, "{tronqué").unwrap();
        let s2 = SettingsStore::open(&p, Arc::new(Logger::null()));
        assert_eq!(s2.get_all(), SettingsData::default());
        assert!(dir.path().join("settings.json.corrupt").exists());
    }
}
