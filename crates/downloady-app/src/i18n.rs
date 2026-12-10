//! Textes de l'interface, en français et en anglais (`locales/*.json`).
//!
//! Clés `espace.clé` reprises telles quelles de la version Electron ; pluriels
//! `_one` / `_other` comme i18next ; interpolation `{{nom}}`.

use once_cell::sync::Lazy;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

static FR: Lazy<HashMap<String, String>> = Lazy::new(|| serde_json::from_str(include_str!("../locales/fr.json")).expect("fr.json"));
static EN: Lazy<HashMap<String, String>> = Lazy::new(|| serde_json::from_str(include_str!("../locales/en.json")).expect("en.json"));
static ENGLISH: AtomicBool = AtomicBool::new(false);

pub fn set_english(en: bool) {
    ENGLISH.store(en, Ordering::Relaxed);
}

pub fn english() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

fn table() -> &'static HashMap<String, String> {
    if english() {
        &EN
    } else {
        &FR
    }
}

/// Texte d'une clé (la clé elle-même si elle manque : visible, jamais muet).
pub fn t(key: &str) -> String {
    table().get(key).or_else(|| FR.get(key)).cloned().unwrap_or_else(|| key.to_string())
}

/// Texte avec variables `{{nom}}`.
pub fn tf(key: &str, args: &[(&str, &str)]) -> String {
    let mut s = t(key);
    for (k, v) in args {
        s = s.replace(&format!("{{{{{k}}}}}"), v);
    }
    s
}

/// Pluriel : en français 0 et 1 sont au singulier, en anglais seulement 1.
pub fn tn(key: &str, count: usize) -> tn_args::Builder {
    let one = if english() { count == 1 } else { count <= 1 };
    let k = format!("{key}_{}", if one { "one" } else { "other" });
    tn_args::Builder { s: t(&k).replace("{{count}}", &count.to_string()) }
}

pub mod tn_args {
    pub struct Builder {
        pub(super) s: String,
    }
    impl Builder {
        pub fn arg(mut self, k: &str, v: &str) -> Self {
            self.s = self.s.replace(&format!("{{{{{k}}}}}"), v);
            self
        }
    }
    impl std::fmt::Display for Builder {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(&self.s)
        }
    }
    impl From<Builder> for String {
        fn from(b: Builder) -> String {
            b.s
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memes_cles_en_fr_et_en() {
        let mut a: Vec<&String> = FR.keys().collect();
        let mut b: Vec<&String> = EN.keys().collect();
        a.sort();
        b.sort();
        assert_eq!(a, b);
        assert!(FR.len() > 390);
    }

    #[test]
    fn variables_et_pluriels() {
        set_english(false);
        assert_eq!(tn("files.count", 0).to_string(), "0 fichier");
        assert_eq!(tn("files.count", 2).to_string(), "2 fichiers");
        assert_eq!(tf("home.added_toast", &[("title", "X")]), "« X » ajouté à la file");
        set_english(true);
        assert_eq!(tn("files.count", 0).to_string(), "0 files");
        set_english(false);
    }
}
