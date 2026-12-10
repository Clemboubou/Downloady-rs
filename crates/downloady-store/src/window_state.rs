//! Géométrie mémorisée de la fenêtre (`window-state.json`).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y: Option<i32>,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

/// Zone utile d'un écran.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Zone {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

const VISIBLE_MIN: i32 = 120;
pub const DEFAULT_WIDTH: u32 = 1280;
pub const DEFAULT_HEIGHT: u32 = 800;
pub const MIN_WIDTH: u32 = 480;
pub const MIN_HEIGHT: u32 = 300;

pub struct WindowStateStore {
    file: PathBuf,
}

impl WindowStateStore {
    pub fn new(file: impl Into<PathBuf>) -> Self {
        Self { file: file.into() }
    }

    /// Lit l'état et le ramène sur un écran visible.
    pub fn load(&self, ecrans: &[Zone]) -> WindowState {
        let repli = WindowState { x: None, y: None, width: DEFAULT_WIDTH, height: DEFAULT_HEIGHT, maximized: false };
        let Ok(txt) = fs::read_to_string(&self.file) else { return repli };
        let Ok(v) = serde_json::from_str::<Value>(&txt) else { return repli };
        Self::from_value(&v, ecrans).unwrap_or(repli)
    }

    pub fn from_value(v: &Value, ecrans: &[Zone]) -> Option<WindowState> {
        let entier = |k: &str| v.get(k).and_then(Value::as_f64).filter(|n| n.is_finite()).map(|n| n.round() as i64);
        let width = entier("width")?;
        let height = entier("height")?;
        let mut etat = WindowState {
            x: None,
            y: None,
            width: width.max(MIN_WIDTH as i64) as u32,
            height: height.max(MIN_HEIGHT as i64) as u32,
            maximized: v.get("maximized").and_then(Value::as_bool) == Some(true),
        };
        let (Some(x), Some(y)) = (entier("x"), entier("y")) else { return Some(etat) };
        let (x, y) = (x as i32, y as i32);
        let (w, h) = (etat.width as i32, etat.height as i32);
        let ecran = ecrans.iter().find(|z| {
            let rw = (x + w).min(z.x + z.width) - x.max(z.x);
            let rh = (y + h).min(z.y + z.height) - y.max(z.y);
            rw >= VISIBLE_MIN && rh >= VISIBLE_MIN
        });
        let Some(z) = ecran else { return Some(etat) };
        let w = w.min(z.width);
        let h = h.min(z.height);
        etat.width = w as u32;
        etat.height = h as u32;
        etat.x = Some(x.max(z.x).min(z.x + z.width - w));
        etat.y = Some(y.max(z.y).min(z.y + z.height - h));
        Some(etat)
    }

    /// Écriture atomique.
    pub fn save(&self, s: &WindowState) {
        if let Some(dir) = self.file.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let tmp = PathBuf::from(format!("{}.tmp", self.file.display()));
        if let Ok(txt) = serde_json::to_string(s) {
            if fs::write(&tmp, txt).is_ok() && fs::rename(&tmp, &self.file).is_err() {
                let _ = fs::remove_file(&tmp);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ECRAN: Zone = Zone { x: 0, y: 0, width: 1920, height: 1040 };

    #[test]
    fn recadrage() {
        let s = WindowStateStore::from_value(&json!({ "x": 1800, "y": 900, "width": 1280, "height": 800 }), &[ECRAN]).unwrap();
        assert_eq!((s.x, s.y), (Some(640), Some(240)));
        let hors = WindowStateStore::from_value(&json!({ "x": 5000, "y": 0, "width": 1280, "height": 800 }), &[ECRAN]).unwrap();
        assert_eq!(hors.x, None);
        let petit = WindowStateStore::from_value(&json!({ "width": 10, "height": 10, "maximized": true }), &[ECRAN]).unwrap();
        assert_eq!((petit.width, petit.height, petit.maximized), (MIN_WIDTH, MIN_HEIGHT, true));
        assert!(WindowStateStore::from_value(&json!({ "width": "x" }), &[ECRAN]).is_none());
    }
}
