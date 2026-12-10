//! Journal fichier avec rotation par taille (ex-`Logger.ts`).
//!
//! `logs\downloady.log`, archives `.1` à `.3`, 1 000 000 octets par fichier.
//! Aucune erreur d'écriture ne remonte : le journal ne doit jamais faire
//! échouer l'application.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_BYTES: i64 = 1_000_000;
const KEEP: u32 = 3;
const MAX_MESSAGE_CHARS: usize = 20_000;

pub struct Logger {
    dir: PathBuf,
    file: PathBuf,
    /// Taille suivie en mémoire ; -1 = à relire sur le disque.
    size: Mutex<i64>,
}

/// Horodatage ISO 8601 UTC à la milliseconde (`2026-12-10T14:41:45.875Z`).
pub fn iso_now() -> String {
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = d.as_secs() as i64;
    let ms = d.subsec_millis();
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, dd) = civil_from_days(days);
    format!("{y:04}-{m:02}-{dd:02}T{:02}:{:02}:{:02}.{ms:03}Z", rem / 3600, (rem % 3600) / 60, rem % 60)
}

/// Algorithme de Howard Hinnant : jours depuis 1970-01-01 → date civile.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

impl Logger {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        let _ = fs::create_dir_all(&dir);
        let file = dir.join("downloady.log");
        let l = Self { dir, file, size: Mutex::new(-1) };
        l.purge_stray_archives();
        l
    }

    /// Journal muet (tests).
    pub fn null() -> Self {
        Self { dir: PathBuf::new(), file: PathBuf::new(), size: Mutex::new(0) }
    }

    pub fn directory(&self) -> &Path {
        &self.dir
    }
    pub fn file_path(&self) -> &Path {
        &self.file
    }

    pub fn info(&self, scope: &str, message: &str) {
        self.write("INFO", scope, message);
    }
    pub fn warn(&self, scope: &str, message: &str) {
        self.write("WARN", scope, message);
    }
    pub fn error(&self, scope: &str, message: &str) {
        self.write("ERROR", scope, message);
    }

    /// Trace une ligne de commande complète.
    pub fn command(&self, scope: &str, exe: &str, args: &[String]) {
        self.write("INFO", scope, &format!("commande : \"{exe}\" {}", args.join(" ")));
    }

    fn write(&self, level: &str, scope: &str, message: &str) {
        if self.file.as_os_str().is_empty() {
            return;
        }
        let count = message.chars().count();
        let texte = if count > MAX_MESSAGE_CHARS {
            let moitie = MAX_MESSAGE_CHARS / 2;
            let debut: String = message.chars().take(moitie).collect();
            let fin: String = message.chars().skip(count - moitie).collect();
            format!("{debut}\n… [{} caractères omis] …\n{fin}", count - MAX_MESSAGE_CHARS)
        } else {
            message.to_string()
        };
        let ligne = format!("[{}] {level} {scope} — {texte}\n", iso_now());
        let mut size = self.size.lock().unwrap_or_else(|e| e.into_inner());
        self.rotate_if_needed(&mut size);
        let ok = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.file)
            .and_then(|mut f| f.write_all(ligne.as_bytes()));
        if ok.is_ok() {
            *size += ligne.len() as i64;
        } else {
            *size = -1;
        }
    }

    fn rotate_if_needed(&self, size: &mut i64) {
        if *size < 0 {
            *size = fs::metadata(&self.file).map(|m| m.len() as i64).unwrap_or(0);
        }
        if *size < MAX_BYTES {
            return;
        }
        let _ = fs::remove_file(self.dir.join(format!("downloady.{KEEP}.log")));
        for i in (1..KEEP).rev() {
            let _ = fs::rename(self.dir.join(format!("downloady.{i}.log")), self.dir.join(format!("downloady.{}.log", i + 1)));
        }
        *size = if fs::rename(&self.file, self.dir.join("downloady.1.log")).is_ok() { 0 } else { -1 };
    }

    fn purge_stray_archives(&self) {
        let Ok(rd) = fs::read_dir(&self.dir) else { return };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if let Some(n) = name.strip_prefix("downloady.").and_then(|r| r.strip_suffix(".log")).and_then(|n| n.parse::<u32>().ok()) {
                if n > KEEP {
                    let _ = fs::remove_file(e.path());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_iso() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_797), (2026, 12, 10));
        assert!(iso_now().ends_with('Z'));
    }

    #[test]
    fn rotation_et_purge() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("downloady.7.log"), "x").unwrap();
        let log = Logger::new(dir.path());
        assert!(!dir.path().join("downloady.7.log").exists());
        let gros = "a".repeat(15_000);
        for _ in 0..80 {
            log.info("test", &gros);
        }
        assert!(dir.path().join("downloady.1.log").exists());
        assert!(fs::metadata(log.file_path()).unwrap().len() < MAX_BYTES as u64);
        let long = "b".repeat(30_000);
        log.warn("test", &long);
        let txt = fs::read_to_string(log.file_path()).unwrap();
        assert!(txt.contains("[10000 caractères omis]"));
    }
}
