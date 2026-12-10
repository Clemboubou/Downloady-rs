//! Mises à jour de l'application depuis les publications GitHub du dépôt.
//!
//! Publication attendue : un exécutable `downloady.exe` et un fichier
//! `SHA256SUMS`. Le nouvel exe est vérifié, puis mis à la place de l'ancien
//! (Windows accepte de renommer un exe en cours d'exécution) et relancé.

use crate::http::{self, download_file, fetch_text, parse_sha256, DlCode, DownloadError, DownloadOptions};
use downloady_core::{UpdateState, UpdateStatus};
use downloady_store::Logger;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub const REPO: &str = "Clemboubou/Downloady-rs";
const ASSET: &str = "downloady.exe";
const SUMS: &str = "SHA256SUMS";
const MIN_EXE_BYTES: u64 = 1024 * 1024;

/// `candidate` est-elle strictement plus récente que `courante` ? (pré-versions ignorées)
pub fn est_plus_recente(candidate: &str, courante: &str) -> bool {
    let nums = |v: &str| -> Vec<u64> {
        v.trim_start_matches(['v', 'V']).split('-').next().unwrap_or("").split('.').map(|n| n.parse().unwrap_or(0)).collect()
    };
    let (a, b) = (nums(candidate), nums(courante));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    false
}

/// Message sans jargon pour une erreur de mise à jour.
pub fn lisible(e: &DownloadError) -> String {
    match e.code {
        DlCode::Offline => "Pas de connexion Internet : mise à jour impossible pour le moment.".into(),
        DlCode::Http if e.detail.contains("HTTP 404") => "Aucune mise à jour publiée pour le moment.".into(),
        DlCode::RateLimit => "Le serveur de mises à jour est momentanément indisponible. Réessayez plus tard.".into(),
        DlCode::Integrity => "La mise à jour téléchargée est invalide. Réessayez plus tard.".into(),
        DlCode::Locked => "Windows ou l'antivirus bloque le fichier de mise à jour. Réessayez plus tard.".into(),
        _ => "Mise à jour impossible pour le moment. Réessayez plus tard.".into(),
    }
}

#[derive(Default)]
struct Inner {
    disponible: Option<(String, String, Option<String>)>,
    prete: Option<(String, PathBuf)>,
}

pub struct Updater {
    current: String,
    dir: PathBuf,
    logger: Arc<Logger>,
    client: reqwest::Client,
    inner: Mutex<Inner>,
    lock: tokio::sync::Mutex<()>,
}

fn state(status: UpdateStatus, version: Option<String>, progress: f64, message: Option<String>) -> UpdateState {
    UpdateState { status, version, progress, message }
}

impl Updater {
    pub fn new(current: &str, tmp_dir: PathBuf, logger: Arc<Logger>) -> Self {
        Self { current: current.into(), dir: tmp_dir.join("update"), logger, client: http::client(), inner: Default::default(), lock: Default::default() }
    }

    /// Interroge la dernière publication.
    pub async fn check(&self) -> UpdateState {
        let _g = self.lock.lock().await;
        let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
        let txt = match fetch_text(&self.client, &url, 2 * 1024 * 1024, 1).await {
            Ok(t) => t,
            Err(e) => {
                self.logger.warn("maj", &format!("vérification : {e}"));
                return state(UpdateStatus::Error, None, 0.0, Some(lisible(&e)));
            }
        };
        let v: serde_json::Value = serde_json::from_str(&txt).unwrap_or_default();
        let tag = v["tag_name"].as_str().unwrap_or("").to_string();
        let asset = |name: &str| {
            v["assets"].as_array().and_then(|a| a.iter().find(|x| x["name"] == name)).and_then(|x| x["browser_download_url"].as_str()).map(String::from)
        };
        match asset(ASSET) {
            Some(exe) if est_plus_recente(&tag, &self.current) => {
                let version = tag.trim_start_matches('v').to_string();
                self.inner.lock().unwrap().disponible = Some((version.clone(), exe, asset(SUMS)));
                state(UpdateStatus::Available, Some(version), 0.0, None)
            }
            _ => state(UpdateStatus::None, None, 0.0, None),
        }
    }

    /// Télécharge et vérifie la version disponible.
    pub async fn download(&self, on_progress: &(dyn Fn(UpdateState) + Send + Sync)) -> UpdateState {
        if self.inner.lock().unwrap().disponible.is_none() {
            let s = self.check().await;
            if s.status != UpdateStatus::Available {
                return s;
            }
        }
        let _g = self.lock.lock().await;
        let Some((version, url, sums)) = self.inner.lock().unwrap().disponible.clone() else {
            return state(UpdateStatus::None, None, 0.0, None);
        };
        let sha = match sums {
            Some(u) => fetch_text(&self.client, &u, 64 * 1024, 2).await.ok().and_then(|t| parse_sha256(&t, ASSET)),
            None => None,
        };
        if sha.is_none() {
            return state(UpdateStatus::Error, Some(version), 0.0, Some("La mise à jour téléchargée est invalide. Réessayez plus tard.".into()));
        }
        let dest = self.dir.join(ASSET);
        let v2 = version.clone();
        let progress = move |r: u64, t: Option<u64>| {
            let p = t.filter(|t| *t > 0).map(|t| (r as f64 / t as f64 * 100.0).round().clamp(0.0, 100.0)).unwrap_or(0.0);
            on_progress(state(UpdateStatus::Downloading, Some(v2.clone()), p, None));
        };
        let r = download_file(&self.client, &url, &dest, DownloadOptions { sha256: sha, min_size: Some(MIN_EXE_BYTES), on_progress: Some(&progress), ..Default::default() }).await;
        match r {
            Ok(()) => {
                self.inner.lock().unwrap().prete = Some((version.clone(), dest));
                state(UpdateStatus::Ready, Some(version), 100.0, None)
            }
            Err(e) => {
                self.logger.warn("maj", &format!("téléchargement : {e}"));
                state(UpdateStatus::Error, Some(version), 0.0, Some(lisible(&e)))
            }
        }
    }

    pub fn ready_version(&self) -> Option<String> {
        self.inner.lock().unwrap().prete.as_ref().map(|p| p.0.clone())
    }

    /// Met le nouvel exe en place et le lance ; l'appelant quitte ensuite.
    pub fn install(&self) -> Result<(), String> {
        let Some((version, nouveau)) = self.inner.lock().unwrap().prete.clone() else {
            return Err("Aucune mise à jour prête".into());
        };
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        swap_exe(&nouveau, &exe)?;
        self.logger.info("maj", &format!("version {version} installée, redémarrage"));
        std::process::Command::new(&exe).spawn().map_err(|e| e.to_string())?;
        Ok(())
    }
}

/// Remplace `exe` (en cours d'exécution) par `nouveau`.
pub fn swap_exe(nouveau: &Path, exe: &Path) -> Result<(), String> {
    let aside = PathBuf::from(format!("{}.old-{}", exe.display(), downloady_core::now_ms()));
    std::fs::rename(exe, &aside).map_err(|e| format!("Remplacement impossible : {e}"))?;
    if let Err(e) = std::fs::copy(nouveau, exe) {
        let _ = std::fs::rename(&aside, exe);
        return Err(format!("Remplacement impossible : {e}"));
    }
    let _ = std::fs::remove_file(nouveau);
    Ok(())
}

/// Au démarrage : efface les anciens exe écartés par une mise à jour.
pub fn purge_old_exes() {
    let Ok(exe) = std::env::current_exe() else { return };
    let (Some(dir), Some(name)) = (exe.parent(), exe.file_name().map(|n| n.to_string_lossy().to_string())) else { return };
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with(&format!("{name}.old-")) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(est_plus_recente("v0.3.1", "0.3.0"));
        assert!(est_plus_recente("1.0", "0.9.9"));
        assert!(!est_plus_recente("0.3.0", "0.3.0"));
        assert!(!est_plus_recente("0.3.0-beta.1", "0.3.0"));
        assert!(!est_plus_recente("0.2.9", "0.3.0"));
    }

    #[test]
    fn remplacement() {
        let d = tempfile::tempdir().unwrap();
        let (exe, neuf) = (d.path().join("a.exe"), d.path().join("n.exe"));
        std::fs::write(&exe, b"v1").unwrap();
        std::fs::write(&neuf, b"v2").unwrap();
        swap_exe(&neuf, &exe).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"v2");
    }
}
