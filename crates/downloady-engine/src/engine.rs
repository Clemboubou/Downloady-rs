//! Assemblage du moteur : un seul point d'entrée pour l'interface.

use crate::binaries::BinaryManager;
use crate::events::{Emit, EngineEvent};
use crate::ffmpeg::Ffmpeg;
use crate::media::MediaEditor;
use crate::process::{CancelToken, ProcessRunner};
use crate::queue::{self, Cmd, QueueDeps, QueueHandle};
use crate::ytdlp::YtDlp;
use downloady_core::errors::YtDlpError;
use downloady_core::validation::{as_download_request, as_url_list};
use downloady_core::{BinaryStatus, BulkAnalyzeResult, ConvertTarget, DownloadItem, DownloadRequest, MediaInfo, MediaProbe, PlaylistExpansion, SettingsData, TrimRequest};
use downloady_store::{AppPaths, DownloadsDb, Logger, SettingsStore};
use serde_json::Value;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::sync::broadcast;

pub struct Engine {
    pub paths: AppPaths,
    pub settings: Arc<SettingsStore>,
    pub db: Arc<DownloadsDb>,
    pub logger: Arc<Logger>,
    pub bin: Arc<BinaryManager>,
    pub ytdlp: Arc<YtDlp>,
    pub ffmpeg: Arc<Ffmpeg>,
    pub media: Arc<MediaEditor>,
    pub queue: QueueHandle,
    events: broadcast::Sender<EngineEvent>,
    bulk_seq: AtomicU64,
}

impl Engine {
    /// Ouvre la base, réconcilie, lance la file. À appeler dans un runtime tokio.
    pub fn start(paths: AppPaths, runner: Arc<dyn ProcessRunner>) -> Result<Arc<Engine>, String> {
        let logger = Arc::new(Logger::new(paths.logs()));
        logger.info("app", &format!("démarrage de Downloady {}", env!("CARGO_PKG_VERSION")));
        let settings = Arc::new(SettingsStore::open(paths.settings(), logger.clone()));
        let db = Arc::new(DownloadsDb::open(&paths.db(), logger.clone())?);
        db.reconcile();
        let (events, _) = broadcast::channel(4096);
        let tx = events.clone();
        let emit: Emit = Arc::new(move |e| {
            let _ = tx.send(e);
        });
        let bin = Arc::new(BinaryManager::new(paths.bin(), runner.clone(), logger.clone()));
        let e2 = emit.clone();
        bin.set_progress_sink(Arc::new(move |p| e2(EngineEvent::BinProgress(p))));
        let ytdlp = Arc::new(YtDlp::new(bin.clone(), settings.clone(), runner.clone(), logger.clone()));
        let ffmpeg = Arc::new(Ffmpeg::new(bin.clone(), runner.clone(), logger.clone()));
        let media = Arc::new(MediaEditor::new(db.clone(), ffmpeg.clone(), bin.clone(), runner, logger.clone(), emit.clone()));
        let queue = queue::spawn(QueueDeps {
            ytdlp: ytdlp.clone(),
            db: db.clone(),
            settings: settings.clone(),
            logger: logger.clone(),
            emit,
            default_dir: AppPaths::default_download_dir(),
            ffmpeg: ffmpeg.clone(),
        });
        Ok(Arc::new(Engine { paths, settings, db, logger, bin, ytdlp, ffmpeg, media, queue, events, bulk_seq: AtomicU64::new(0) }))
    }

    pub fn subscribe(&self) -> broadcast::Receiver<EngineEvent> {
        self.events.subscribe()
    }

    // ── Réglages ──

    pub fn settings(&self) -> SettingsData {
        self.settings.get_all()
    }

    pub fn set_settings(&self, patch: &Value) -> SettingsData {
        let s = self.settings.set(patch);
        // Concurrence relevée : de nouveaux téléchargements peuvent partir.
        self.queue.send(Cmd::Kick);
        s
    }

    pub fn download_dir(&self) -> String {
        self.settings().download_dir.unwrap_or_else(|| AppPaths::default_download_dir().to_string_lossy().to_string())
    }

    // ── Binaires ──

    pub async fn binaries_status(&self) -> Vec<BinaryStatus> {
        self.bin.status().await
    }

    pub async fn ensure_binaries(&self) -> Result<(), String> {
        let r = self.bin.ensure_all().await;
        if r.is_ok() {
            self.queue.send(Cmd::Kick);
        }
        r
    }

    pub async fn update_ytdlp(&self) -> Result<Option<String>, String> {
        self.bin.update_ytdlp(self.settings().ytdlp_channel).await
    }

    // ── Analyse ──

    pub async fn analyze(&self, url: &str, cancel: Option<&CancelToken>) -> Result<MediaInfo, YtDlpError> {
        self.ytdlp.analyze(url, cancel).await
    }

    /// Analyse un lot ; chaque résultat part aussi en événement `BulkResult`.
    pub async fn analyze_many(&self, urls: &[String], cancel: Option<&CancelToken>) -> (u64, Vec<BulkAnalyzeResult>) {
        let lot = self.bulk_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let urls = as_url_list(urls);
        let tx = self.events.clone();
        let cb = move |i: usize, r: BulkAnalyzeResult| {
            let _ = tx.send(EngineEvent::BulkResult(lot, i, r));
        };
        (lot, self.ytdlp.analyze_many(&urls, &cb, cancel).await)
    }

    pub async fn expand_playlist(&self, url: &str, cancel: Option<&CancelToken>) -> Result<PlaylistExpansion, YtDlpError> {
        self.ytdlp.expand_playlist(url, cancel).await
    }

    // ── File ──

    pub fn list(&self) -> Vec<DownloadItem> {
        self.db.all()
    }

    /// Valide la requête (cookies et user-agent toujours retirés), puis l'ajoute.
    pub async fn add(&self, req: &DownloadRequest) -> Result<DownloadItem, String> {
        let r = as_download_request(req).ok_or("Requête de téléchargement invalide")?;
        self.queue.add(r).await.ok_or_else(|| "File d'attente arrêtée".to_string())
    }

    pub fn pause(&self, id: &str) {
        self.queue.send(Cmd::Pause(id.into()));
    }
    pub fn pause_all(&self) {
        self.queue.send(Cmd::PauseAll);
    }
    pub fn resume(&self, id: &str) {
        self.queue.send(Cmd::Resume(id.into()));
    }
    pub fn resume_all(&self) {
        self.queue.send(Cmd::ResumeAll);
    }
    pub fn retry(&self, id: &str) {
        self.queue.send(Cmd::Retry(id.into()));
    }
    pub fn retry_failed(&self) {
        self.queue.send(Cmd::RetryFailed);
    }
    /// Annule : un traitement ffmpeg s'il y en a un, sinon le téléchargement.
    /// Une ligne de téléchargement passe aussi par la file (conversion H.264 en cours).
    pub fn cancel(&self, id: &str) {
        let tue = self.media.cancel(id);
        if !tue || self.db.get(id).map_or(false, |i| !i.is_edit_row()) {
            self.queue.send(Cmd::Cancel(id.into()));
        }
    }
    pub fn clear_completed(&self) {
        self.queue.send(Cmd::ClearCompleted);
    }

    // ── Fichiers ──

    pub async fn convert(&self, id: &str, target: ConvertTarget) -> Result<DownloadItem, String> {
        self.media.convert(id, target).await
    }
    pub async fn trim(&self, id: &str, req: &TrimRequest) -> Result<DownloadItem, String> {
        let r = downloady_core::validation::as_trim_request(req).ok_or("Paramètres de découpe invalides")?;
        self.media.trim(id, &r).await
    }
    pub async fn compress(&self, id: &str, target_bytes: f64) -> Result<DownloadItem, String> {
        let t = downloady_core::validation::as_compress_target(target_bytes).ok_or("Taille visée invalide")?;
        self.media.compress(id, t).await
    }
    pub async fn probe(&self, id: &str) -> Option<MediaProbe> {
        self.media.probe(id).await
    }
    pub fn add_file(&self, path: &Path) -> Result<DownloadItem, String> {
        self.media.add_file(path)
    }

    /// Liste blanche : seuls les fichiers produits par l'application s'ouvrent ou partent à la corbeille.
    pub fn knows_file_path(&self, path: &str) -> bool {
        self.db.knows_file_path(path)
    }

    /// Retire une ligne terminée de l'historique (le fichier reste sur le disque).
    pub fn forget(&self, id: &str) {
        self.db.remove(id);
        let _ = self.events.send(EngineEvent::Removed(id.into()));
    }

    /// Arrêt propre : processus tués, base vidée sur le disque.
    pub async fn shutdown(&self) {
        self.queue.shutdown().await;
        self.ffmpeg.kill_all();
        self.db.close();
        self.logger.info("app", "arrêt");
    }
}
