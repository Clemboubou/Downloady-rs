//! `downloads.db` : SQLite en WAL, migrations v0→v4, réconciliation au démarrage.

use crate::logger::Logger;
use downloady_core::{now_ms, DownloadItem, DownloadStatus};
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Message d'attente posé par la file entre deux tentatives automatiques.
pub const RETRY_MESSAGE_PREFIX: &str = "Nouvelle tentative ";

const SCHEMA_V1: &str = "
CREATE TABLE IF NOT EXISTS downloads (
  id TEXT PRIMARY KEY,
  url TEXT NOT NULL,
  title TEXT NOT NULL,
  thumbnail TEXT,
  ext TEXT NOT NULL,
  formatSelector TEXT NOT NULL,
  actionType TEXT NOT NULL,
  subtitleLang TEXT,
  status TEXT NOT NULL,
  progress REAL DEFAULT 0,
  downloadedBytes INTEGER DEFAULT 0,
  totalBytes INTEGER,
  speed REAL,
  eta INTEGER,
  filePath TEXT,
  errorMessage TEXT,
  createdAt INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_downloads_status ON downloads(status);
CREATE INDEX IF NOT EXISTS idx_downloads_createdAt ON downloads(createdAt);
";

/// Extension en minuscules tirée d'un chemin (sans le point).
fn ext_of(p: &str) -> String {
    Path::new(p).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

fn columns(c: &Connection) -> rusqlite::Result<HashSet<String>> {
    let mut st = c.prepare("PRAGMA table_info(downloads)")?;
    let rows = st.query_map([], |r| r.get::<_, String>(1))?;
    rows.collect()
}

fn migrate_step(c: &Connection, v: u32) -> rusqlite::Result<()> {
    match v {
        0 => c.execute_batch(SCHEMA_V1),
        1 => {
            let rows: Vec<(String, String)> = {
                let mut st = c.prepare("SELECT id, filePath FROM downloads WHERE filePath IS NOT NULL AND filePath <> ''")?;
                let it = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
                it.collect::<rusqlite::Result<_>>()?
            };
            for (id, fp) in rows {
                let ext = ext_of(&fp);
                if !ext.is_empty() {
                    c.execute("UPDATE downloads SET ext=? WHERE id=?", params![ext, id])?;
                }
            }
            Ok(())
        }
        2 => {
            let cols = columns(c)?;
            if !cols.contains("completedAt") {
                c.execute_batch("ALTER TABLE downloads ADD COLUMN completedAt INTEGER")?;
            }
            if !cols.contains("tempPaths") {
                c.execute_batch("ALTER TABLE downloads ADD COLUMN tempPaths TEXT")?;
            }
            Ok(())
        }
        3 => {
            if !columns(c)?.contains("section") {
                c.execute_batch("ALTER TABLE downloads ADD COLUMN section TEXT")?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

pub const SCHEMA_VERSION: u32 = 4;

/// Forme canonique d'un chemin pour comparaison (Windows : casse et séparateurs ignorés).
pub fn chemin_canonique(p: &str) -> String {
    let abs = std::path::absolute(p).unwrap_or_else(|_| PathBuf::from(p));
    // Normalise « . » et « .. » sans toucher au disque.
    let mut out = PathBuf::new();
    for comp in abs.components() {
        match comp {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            c => out.push(c.as_os_str()),
        }
    }
    let s = out.to_string_lossy().replace('/', "\\");
    if cfg!(windows) { s.to_lowercase() } else { s }
}

fn row_to_item(r: &Row) -> rusqlite::Result<DownloadItem> {
    let status: String = r.get("status")?;
    Ok(DownloadItem {
        id: r.get("id")?,
        url: r.get("url")?,
        title: r.get("title")?,
        thumbnail: r.get("thumbnail")?,
        ext: r.get("ext")?,
        format_selector: r.get("formatSelector")?,
        action_type: r.get("actionType")?,
        subtitle_lang: r.get("subtitleLang")?,
        section: r.get("section")?,
        status: DownloadStatus::parse(&status).unwrap_or(DownloadStatus::Error),
        progress: r.get::<_, Option<f64>>("progress")?.unwrap_or(0.0),
        downloaded_bytes: r.get::<_, Option<i64>>("downloadedBytes")?.unwrap_or(0).max(0) as u64,
        total_bytes: r.get::<_, Option<i64>>("totalBytes")?.map(|v| v.max(0) as u64),
        speed: r.get("speed")?,
        eta: r.get::<_, Option<f64>>("eta")?,
        file_path: r.get("filePath")?,
        error_message: r.get("errorMessage")?,
        created_at: r.get("createdAt")?,
        completed_at: r.get("completedAt")?,
    })
}

/// Champs d'une progression enregistrée.
#[derive(Debug, Clone, Copy)]
pub struct ProgressRow {
    pub status: DownloadStatus,
    pub progress: f64,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub speed: Option<f64>,
    pub eta: Option<f64>,
}

pub struct DownloadsDb {
    conn: Mutex<Connection>,
    logger: Arc<Logger>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ReconcileReport {
    pub resumed: usize,
    pub edits_failed: usize,
    pub ghosts: usize,
}

impl DownloadsDb {
    /// Ouvre (ou crée) la base ; une base corrompue est mise de côté.
    pub fn open(path: &Path, logger: Arc<Logger>) -> Result<Self, String> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let conn = match Self::open_and_check(path) {
            Ok(c) => c,
            Err(msg) => {
                let low = msg.to_lowercase();
                if !(low.contains("corrompue") || low.contains("corrupt") || low.contains("malformed") || low.contains("not a database")) {
                    return Err(msg);
                }
                let suffixe = format!(".corrupt-{}", now_ms());
                for ext in ["", "-wal", "-shm"] {
                    let src = PathBuf::from(format!("{}{ext}", path.display()));
                    if src.exists() {
                        let dst = PathBuf::from(format!("{}{suffixe}{ext}", path.display()));
                        if let Err(e) = std::fs::rename(&src, &dst) {
                            logger.error("db", &format!("mise à l'écart impossible ({}) : {e}", src.display()));
                        }
                    }
                }
                logger.error("db", &format!("downloads.db illisible ({msg}) — conservée sous {}{suffixe}, nouvelle base créée", path.display()));
                Self::open_and_check(path)?
            }
        };
        let db = Self { conn: Mutex::new(conn), logger };
        db.migrate()?;
        Ok(db)
    }

    /// Base en mémoire (tests).
    pub fn in_memory() -> Self {
        let conn = Connection::open_in_memory().expect("sqlite en mémoire");
        let db = Self { conn: Mutex::new(conn), logger: Arc::new(Logger::null()) };
        db.migrate().expect("migrations");
        db
    }

    fn open_and_check(path: &Path) -> Result<Connection, String> {
        let c = Connection::open(path).map_err(|e| e.to_string())?;
        let check = (|| -> rusqlite::Result<String> {
            c.pragma_update(None, "journal_mode", "WAL")?;
            c.pragma_update(None, "synchronous", "NORMAL")?;
            c.busy_timeout(std::time::Duration::from_millis(5000))?;
            let mut st = c.prepare("PRAGMA quick_check")?;
            let v: Vec<String> = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            Ok(v.join(" ; "))
        })();
        match check {
            Ok(v) if v == "ok" => Ok(c),
            Ok(v) => Err(format!("base corrompue (quick_check : {})", v.chars().take(300).collect::<String>())),
            Err(e) => Err(e.to_string()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn migrate(&self) -> Result<(), String> {
        let c = self.lock();
        let from: u32 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(|e| e.to_string())?;
        for v in from..SCHEMA_VERSION {
            c.execute_batch("BEGIN IMMEDIATE").map_err(|e| e.to_string())?;
            let r = migrate_step(&c, v).and_then(|_| c.execute_batch(&format!("PRAGMA user_version = {}", v + 1)));
            match r {
                Ok(()) => {
                    c.execute_batch("COMMIT").map_err(|e| e.to_string())?;
                    self.logger.info("db", &format!("migration {v} -> {} appliquée", v + 1));
                }
                Err(e) => {
                    let _ = c.execute_batch("ROLLBACK");
                    return Err(e.to_string());
                }
            }
        }
        Ok(())
    }

    pub fn user_version(&self) -> u32 {
        self.lock().query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap_or(0)
    }

    /// Au démarrage : remet d'aplomb les lignes laissées en plan par la fermeture.
    pub fn reconcile(&self) -> ReconcileReport {
        let c = self.lock();
        let interrompu = "status IN ('downloading','processing')";
        let edition = "(actionType IN ('convert','trim','compress') OR formatSelector = '')";
        let edits = c
            .execute(
                &format!("UPDATE downloads SET status='error', errorMessage=?, speed=NULL, eta=NULL WHERE {interrompu} AND {edition}"),
                params!["Traitement interrompu par la fermeture de l’application — à relancer."],
            )
            .unwrap_or(0);
        let reprises = c
            .execute(&format!("UPDATE downloads SET status='pending', speed=NULL, eta=NULL WHERE {interrompu} AND NOT {edition}"), [])
            .unwrap_or(0);
        let relances = c
            .execute(
                &format!("UPDATE downloads SET status='pending', errorMessage=NULL, speed=NULL, eta=NULL WHERE status='error' AND errorMessage LIKE ? AND NOT {edition}"),
                params![format!("{RETRY_MESSAGE_PREFIX}%")],
            )
            .unwrap_or(0);
        let completes: Vec<(String, Option<String>)> = c
            .prepare("SELECT id, filePath FROM downloads WHERE status='completed'")
            .and_then(|mut st| st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
            .unwrap_or_default();
        let mut ghosts = 0;
        for (id, fp) in completes {
            if fp.as_deref().map_or(false, |p| Path::new(p).exists()) {
                continue;
            }
            let _ = c.execute(
                "UPDATE downloads SET status='error', errorMessage=?, completedAt=NULL WHERE id=?",
                params!["Fichier introuvable : il a été déplacé ou supprimé.", id],
            );
            ghosts += 1;
        }
        let rep = ReconcileReport { resumed: reprises + relances, edits_failed: edits, ghosts };
        self.logger.info(
            "db",
            &format!("réconciliation : {} téléchargement(s) repris, {} édition(s) en erreur, {} fichier(s) fantôme(s)", rep.resumed, rep.edits_failed, rep.ghosts),
        );
        rep
    }

    pub fn insert(&self, i: &DownloadItem) {
        let r = self.lock().execute(
            "INSERT INTO downloads (id,url,title,thumbnail,ext,formatSelector,actionType,subtitleLang,status,progress,
             downloadedBytes,totalBytes,speed,eta,filePath,errorMessage,createdAt,completedAt,section)
             VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            params![
                i.id,
                i.url,
                i.title,
                i.thumbnail,
                i.ext,
                i.format_selector,
                i.action_type,
                i.subtitle_lang,
                i.status.as_str(),
                i.progress,
                i.downloaded_bytes as i64,
                i.total_bytes.map(|v| v as i64),
                i.speed,
                i.eta,
                i.file_path,
                i.error_message,
                i.created_at,
                i.completed_at,
                i.section
            ],
        );
        if let Err(e) = r {
            self.logger.error("db", &format!("insertion impossible ({}) : {e}", i.id));
        }
    }

    pub fn update_progress(&self, id: &str, p: &ProgressRow) {
        let _ = self.lock().execute(
            "UPDATE downloads SET status=?, progress=?, downloadedBytes=?, totalBytes=?, speed=?, eta=? WHERE id=?",
            params![p.status.as_str(), p.progress, p.downloaded_bytes as i64, p.total_bytes.map(|v| v as i64), p.speed, p.eta, id],
        );
    }

    /// Change le statut ; débit, temps restant et date de fin sont remis à zéro.
    pub fn set_status(&self, id: &str, status: DownloadStatus, error_message: Option<&str>) {
        let _ = self.lock().execute(
            "UPDATE downloads SET status=?, errorMessage=?, speed=NULL, eta=NULL, completedAt=NULL WHERE id=?",
            params![status.as_str(), error_message, id],
        );
    }

    /// Terminé : l'extension est dérivée du chemin réel.
    pub fn set_completed(&self, id: &str, file_path: &str) {
        let _ = self.lock().execute(
            "UPDATE downloads SET status='completed', progress=100, filePath=?,
             ext=COALESCE(NULLIF(?,''), ext), speed=NULL, eta=NULL, errorMessage=NULL,
             completedAt=?, tempPaths=NULL WHERE id=?",
            params![file_path, ext_of(file_path), now_ms(), id],
        );
    }

    /// Taille finale d'une édition.
    pub fn set_sizes(&self, id: &str, bytes: u64) {
        let _ = self.lock().execute(
            "UPDATE downloads SET downloadedBytes=?, totalBytes=? WHERE id=?",
            params![bytes as i64, bytes as i64, id],
        );
    }

    pub fn get(&self, id: &str) -> Option<DownloadItem> {
        self.lock()
            .query_row("SELECT * FROM downloads WHERE id=?", params![id], row_to_item)
            .optional()
            .ok()
            .flatten()
    }

    /// Toutes les lignes, la plus récente d'abord.
    pub fn all(&self) -> Vec<DownloadItem> {
        let c = self.lock();
        c.prepare_cached("SELECT * FROM downloads ORDER BY createdAt DESC, rowid DESC")
            .and_then(|mut st| st.query_map([], row_to_item)?.collect())
            .unwrap_or_default()
    }

    /// Lignes dans ces états, de la plus ancienne à la plus récente.
    pub fn by_status(&self, statuses: &[DownloadStatus]) -> Vec<DownloadItem> {
        if statuses.is_empty() {
            return vec![];
        }
        let marks = vec!["?"; statuses.len()].join(",");
        let sql = format!("SELECT * FROM downloads WHERE status IN ({marks}) ORDER BY createdAt ASC, rowid ASC");
        let vals: Vec<&str> = statuses.iter().map(|s| s.as_str()).collect();
        let c = self.lock();
        c.prepare_cached(&sql)
            .and_then(|mut st| st.query_map(rusqlite::params_from_iter(vals), row_to_item)?.collect())
            .unwrap_or_default()
    }

    /// Noms de fichiers visés par yt-dlp pour ce téléchargement.
    pub fn temp_paths(&self, id: &str) -> Vec<String> {
        let raw: Option<String> = self
            .lock()
            .query_row("SELECT tempPaths FROM downloads WHERE id=?", params![id], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
            .flatten();
        raw.and_then(|s| serde_json::from_str::<Vec<serde_json::Value>>(&s).ok())
            .map(|v| v.into_iter().filter_map(|x| x.as_str().map(String::from)).collect())
            .unwrap_or_default()
    }

    pub fn add_temp_path(&self, id: &str, path: &str) {
        let mut connus = self.temp_paths(id);
        if connus.iter().any(|p| p == path) {
            return;
        }
        connus.push(path.to_string());
        let _ = self.lock().execute(
            "UPDATE downloads SET tempPaths=? WHERE id=?",
            params![serde_json::to_string(&connus).unwrap_or_default(), id],
        );
    }

    /// Le chemin vient-il d'un fichier produit par l'application ? (liste blanche)
    pub fn knows_file_path(&self, path: &str) -> bool {
        if path.is_empty() {
            return false;
        }
        let cible = chemin_canonique(path);
        let rows: Vec<String> = self
            .lock()
            .prepare_cached("SELECT filePath FROM downloads WHERE filePath IS NOT NULL AND filePath <> ''")
            .and_then(|mut st| st.query_map([], |r| r.get(0))?.collect())
            .unwrap_or_default();
        rows.iter().any(|p| chemin_canonique(p) == cible)
    }

    pub fn remove(&self, id: &str) {
        let _ = self.lock().execute("DELETE FROM downloads WHERE id=?", params![id]);
    }

    pub fn clear_completed(&self) {
        let _ = self.lock().execute("DELETE FROM downloads WHERE status='completed'", []);
    }

    pub fn close(&self) {
        if let Err(e) = self.lock().execute_batch("PRAGMA wal_checkpoint(FULL)") {
            self.logger.warn("db", &format!("fermeture incomplète : {e}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn item(id: &str, status: DownloadStatus, created: i64) -> DownloadItem {
        DownloadItem {
            id: id.into(),
            url: "https://x.fr/v".into(),
            title: "t".into(),
            thumbnail: None,
            ext: "mp4".into(),
            format_selector: "best".into(),
            action_type: "video".into(),
            subtitle_lang: None,
            section: None,
            status,
            progress: 0.0,
            downloaded_bytes: 0,
            total_bytes: None,
            speed: None,
            eta: None,
            file_path: None,
            error_message: None,
            created_at: created,
            completed_at: None,
        }
    }

    #[test]
    fn migrations_jusqu_a_v4() {
        let db = DownloadsDb::in_memory();
        assert_eq!(db.user_version(), 4);
    }

    #[test]
    fn migration_depuis_v1_repare_ext() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("downloads.db");
        {
            let c = Connection::open(&p).unwrap();
            c.execute_batch(SCHEMA_V1).unwrap();
            c.execute_batch("PRAGMA user_version = 1").unwrap();
            c.execute(
                "INSERT INTO downloads (id,url,title,ext,formatSelector,actionType,status,createdAt,filePath) VALUES ('a','u','t','m4a','f','audio','completed',1,'C:\\x\\son.WEBM')",
                [],
            )
            .unwrap();
        }
        let db = DownloadsDb::open(&p, Arc::new(Logger::null())).unwrap();
        assert_eq!(db.user_version(), 4);
        assert_eq!(db.get("a").unwrap().ext, "webm");
    }

    #[test]
    fn base_corrompue_mise_de_cote() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("downloads.db");
        std::fs::write(&p, b"ceci n'est pas une base sqlite, mais un texte assez long pour l'en-tete").unwrap();
        let db = DownloadsDb::open(&p, Arc::new(Logger::null())).unwrap();
        assert_eq!(db.user_version(), 4);
        let cotes = std::fs::read_dir(dir.path()).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().contains(".corrupt-")).count();
        assert_eq!(cotes, 1);
    }

    #[test]
    fn reconciliation() {
        let dir = tempfile::tempdir().unwrap();
        let fichier = dir.path().join("ok.mp4");
        std::fs::write(&fichier, b"x").unwrap();
        let db = DownloadsDb::in_memory();
        db.insert(&item("dl", DownloadStatus::Downloading, 1));
        let mut ed = item("ed", DownloadStatus::Processing, 2);
        ed.action_type = "convert".into();
        ed.format_selector = String::new();
        db.insert(&ed);
        let mut re = item("re", DownloadStatus::Error, 3);
        re.error_message = Some("Nouvelle tentative 1/3…".into());
        db.insert(&re);
        let mut ok = item("ok", DownloadStatus::Completed, 4);
        ok.file_path = Some(fichier.to_string_lossy().into());
        db.insert(&ok);
        let mut gh = item("gh", DownloadStatus::Completed, 5);
        gh.file_path = Some("C:\\nulle\\part.mp4".into());
        db.insert(&gh);

        let r = db.reconcile();
        assert_eq!(r, ReconcileReport { resumed: 2, edits_failed: 1, ghosts: 1 });
        assert_eq!(db.get("dl").unwrap().status, DownloadStatus::Pending);
        assert_eq!(db.get("ed").unwrap().status, DownloadStatus::Error);
        assert_eq!(db.get("re").unwrap().error_message, None);
        assert_eq!(db.get("ok").unwrap().status, DownloadStatus::Completed);
        assert_eq!(db.get("gh").unwrap().error_message.as_deref(), Some("Fichier introuvable : il a été déplacé ou supprimé."));
    }

    #[test]
    fn ordre_fifo_et_chemins() {
        let db = DownloadsDb::in_memory();
        db.insert(&item("b", DownloadStatus::Pending, 10));
        db.insert(&item("a", DownloadStatus::Pending, 5));
        db.insert(&item("c", DownloadStatus::Pending, 10));
        let ids: Vec<String> = db.by_status(&[DownloadStatus::Pending]).into_iter().map(|i| i.id).collect();
        assert_eq!(ids, vec!["a", "b", "c"]);
        assert_eq!(db.all()[0].id, "c");

        db.add_temp_path("a", "C:\\o\\x.mp4");
        db.add_temp_path("a", "C:\\o\\x.mp4");
        assert_eq!(db.temp_paths("a"), vec!["C:\\o\\x.mp4".to_string()]);

        db.set_completed("a", "C:\\Videos\\Clip.MKV");
        let a = db.get("a").unwrap();
        assert_eq!((a.ext.as_str(), a.progress), ("mkv", 100.0));
        assert!(db.temp_paths("a").is_empty());
        assert!(db.knows_file_path("c:/videos/../Videos/clip.mkv"));
        assert!(!db.knows_file_path("C:\\Windows\\calc.exe"));

        db.clear_completed();
        assert!(db.get("a").is_none());
    }
}
