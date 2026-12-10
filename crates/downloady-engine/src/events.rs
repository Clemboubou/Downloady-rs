//! Événements du moteur vers l'interface.

use downloady_core::{BinProgress, BulkAnalyzeResult, DownloadItem, DownloadProgress};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq)]
pub enum EngineEvent {
    /// Ligne créée ou modifiée.
    Updated(DownloadItem),
    /// Progression d'un téléchargement (fréquente, non persistée à chaque fois).
    Progress(DownloadProgress),
    /// Ligne supprimée (annulation).
    Removed(String),
    /// Fichier livré : notification et barre des tâches.
    Finished(DownloadItem),
    BinProgress(BinProgress),
    /// Résultat d'une URL d'un lot : (numéro du lot, position, résultat).
    BulkResult(u64, usize, BulkAnalyzeResult),
}

pub type Emit = Arc<dyn Fn(EngineEvent) + Send + Sync>;
