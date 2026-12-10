//! Regroupement des notifications de fin (ex-`CompletionNotifier.ts`).
//!
//! Logique pure : l'application appelle `track` à chaque mise à jour, puis
//! `flush` 2,5 s après le premier événement retenu.

use downloady_core::{DownloadItem, DownloadStatus};
use downloady_store::RETRY_MESSAGE_PREFIX;
use std::collections::HashMap;

pub const GROUPING_MS: u64 = 2500;
const MAX_TITRES: usize = 3;

#[derive(Default)]
pub struct CompletionNotifier {
    dernier: HashMap<String, DownloadStatus>,
    reussis: Vec<String>,
    echoues: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    pub title: String,
    pub body: String,
}

fn en_cours(s: DownloadStatus) -> bool {
    matches!(s, DownloadStatus::Pending | DownloadStatus::Downloading | DownloadStatus::Processing)
}

impl CompletionNotifier {
    pub fn seed(&mut self, items: &[DownloadItem]) {
        for i in items {
            self.dernier.insert(i.id.clone(), i.status);
        }
    }

    pub fn forget(&mut self, id: &str) {
        self.dernier.remove(id);
    }

    /// Rend `true` si un regroupement doit démarrer (premier événement retenu).
    pub fn track(&mut self, item: &DownloadItem) -> bool {
        let avant = self.dernier.insert(item.id.clone(), item.status);
        let Some(avant) = avant else { return false };
        if avant == item.status || !en_cours(avant) {
            return false;
        }
        let vide = self.reussis.is_empty() && self.echoues.is_empty();
        match item.status {
            DownloadStatus::Completed => self.reussis.push(item.title.clone()),
            DownloadStatus::Error => {
                if item.error_message.as_deref().map_or(false, |m| m.starts_with(RETRY_MESSAGE_PREFIX)) {
                    return false;
                }
                self.echoues.push(item.title.clone());
            }
            _ => return false,
        }
        vide
    }

    /// Notification à afficher (ou rien) ; vide le regroupement.
    pub fn flush(&mut self, english: bool) -> Option<Notice> {
        let ok = std::mem::take(&mut self.reussis);
        let ko = std::mem::take(&mut self.echoues);
        if ok.is_empty() && ko.is_empty() {
            return None;
        }
        let (a, b) = (ok.len(), ko.len());
        let title = match (a, b, english) {
            (1, 0, true) => "Download complete".to_string(),
            (1, 0, false) => "Téléchargement terminé".to_string(),
            (n, 0, true) => format!("{n} downloads complete"),
            (n, 0, false) => format!("{n} téléchargements terminés"),
            (0, 1, true) => "Download failed".to_string(),
            (0, 1, false) => "Échec du téléchargement".to_string(),
            (0, n, true) => format!("{n} downloads failed"),
            (0, n, false) => format!("{n} téléchargements en échec"),
            (o, k, true) => format!("{o} complete, {k} failed"),
            (o, k, false) => format!("{o} terminé(s), {k} en échec"),
        };
        let titres: Vec<String> = ko.into_iter().chain(ok).collect();
        let mut lignes: Vec<String> = titres
            .iter()
            .take(MAX_TITRES)
            .map(|t| if t.chars().count() > 80 { format!("{}…", t.chars().take(79).collect::<String>()) } else { t.clone() })
            .collect();
        if titres.len() > MAX_TITRES {
            lignes.push("…".into());
        }
        Some(Notice { title, body: lignes.join("\n") })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, s: DownloadStatus, msg: Option<&str>) -> DownloadItem {
        DownloadItem {
            id: id.into(),
            url: String::new(),
            title: format!("titre {id}"),
            thumbnail: None,
            ext: "mp4".into(),
            format_selector: "best".into(),
            action_type: "video".into(),
            subtitle_lang: None,
            section: None,
            status: s,
            progress: 0.0,
            downloaded_bytes: 0,
            total_bytes: None,
            speed: None,
            eta: None,
            file_path: None,
            error_message: msg.map(String::from),
            created_at: 0,
            completed_at: None,
        }
    }

    #[test]
    fn regroupe() {
        let mut n = CompletionNotifier::default();
        n.seed(&[item("a", DownloadStatus::Downloading, None), item("b", DownloadStatus::Downloading, None), item("c", DownloadStatus::Completed, None)]);
        assert!(n.track(&item("a", DownloadStatus::Completed, None)));
        assert!(!n.track(&item("b", DownloadStatus::Error, Some("Nouvelle tentative 1/3…"))));
        assert!(!n.track(&item("c", DownloadStatus::Completed, None)));
        assert!(!n.track(&item("b", DownloadStatus::Pending, None)));
        n.track(&item("b", DownloadStatus::Error, Some("Vidéo privée")));
        let x = n.flush(false).unwrap();
        assert_eq!(x.title, "1 terminé(s), 1 en échec");
        assert_eq!(x.body, "titre b\ntitre a");
        assert_eq!(n.flush(true), None);
    }
}
