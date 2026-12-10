//! Machine à états de la file (SPEC 4.2) avec un faux yt-dlp.

use downloady_core::{ActionType, DownloadItem, DownloadRequest, DownloadStatus};
use downloady_engine::process::{Exit, FakeRunner, FakeScript, Line, SpawnSpec};
use downloady_engine::{Engine, EngineEvent};
use downloady_store::AppPaths;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast::Receiver;

fn request(url: &str) -> DownloadRequest {
    DownloadRequest {
        url: url.into(),
        title: "Essai".into(),
        thumbnail: None,
        format_selector: "bestaudio[ext=m4a]/bestaudio/best".into(),
        ext: "mp3".into(),
        action_type: ActionType::Audio,
        subtitle_lang: None,
        section: None,
        cookie_file: None,
        user_agent: None,
    }
}

fn engine(dir: &std::path::Path, script: impl Fn(&SpawnSpec) -> FakeScript + Send + Sync + 'static) -> (Arc<Engine>, Arc<FakeRunner>) {
    let paths = AppPaths::at(dir.join("ud"));
    std::fs::create_dir_all(paths.bin()).unwrap();
    std::fs::write(paths.bin().join("yt-dlp.exe"), "x").unwrap();
    let runner = Arc::new(FakeRunner::new(script));
    let e = Engine::start(paths, runner.clone()).unwrap();
    e.set_settings(&json!({ "downloadDir": dir.join("out").to_string_lossy() }));
    (e, runner)
}

/// Attend un événement de la ligne `id` qui vérifie `pred`.
async fn attendre(rx: &mut Receiver<EngineEvent>, pred: impl Fn(&DownloadItem) -> bool) -> DownloadItem {
    tokio::time::timeout(Duration::from_secs(600), async {
        loop {
            if let Ok(EngineEvent::Updated(i)) | Ok(EngineEvent::Finished(i)) = rx.recv().await {
                if pred(&i) {
                    return i;
                }
            }
        }
    })
    .await
    .expect("événement attendu")
}

#[tokio::test(flavor = "multi_thread")]
async fn telechargement_termine_et_valide() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    let fichier = out.join("Essai.mp3");
    std::fs::write(&fichier, b"ID3 contenu").unwrap();
    let f2 = fichier.to_string_lossy().to_string();
    let (e, runner) = engine(dir.path(), move |_| {
        FakeScript::ok(vec![
            Line::Out("DLPROG;downloading;1024;4096;NA;512.5;7".into()),
            Line::Out("DLPROG;finished;4096;4096;NA;NA;0".into()),
            Line::Out(format!("DLFILE;{f2}")),
        ])
    });
    let mut rx = e.subscribe();
    let item = e.add(&request("https://example.com/a")).await.unwrap();
    let fin = attendre(&mut rx, |i| i.id == item.id && i.status == DownloadStatus::Completed).await;
    assert_eq!(fin.file_path.as_deref(), Some(fichier.to_string_lossy().as_ref()));
    assert!(e.knows_file_path(&fichier.to_string_lossy()));
    let args = &runner.calls()[0].args;
    assert!(args.iter().any(|a| a == "-x" || a == "--extract-audio"));
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sortie_absente_refusee() {
    let dir = tempfile::tempdir().unwrap();
    let (e, _) = engine(dir.path(), |_| FakeScript::ok(vec![Line::Out("DLFILE;C:\\nulle\\part\\x.mp3".into())]));
    let mut rx = e.subscribe();
    let item = e.add(&request("https://example.com/b")).await.unwrap();
    let fin = attendre(&mut rx, |i| i.id == item.id && i.status == DownloadStatus::Error).await;
    assert!(fin.error_message.is_some());
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn erreur_definitive_sans_relance() {
    let dir = tempfile::tempdir().unwrap();
    let (e, runner) = engine(dir.path(), |_| FakeScript { lines: vec![Line::Err("ERROR: [generic] x: Video unavailable".into())], exit: Exit::Code(1), hold: Duration::ZERO });
    e.set_settings(&json!({ "autoRetryEnabled": true }));
    let mut rx = e.subscribe();
    let item = e.add(&request("https://example.com/c")).await.unwrap();
    let fin = attendre(&mut rx, |i| i.id == item.id && i.status == DownloadStatus::Error).await;
    assert!(!fin.error_message.unwrap_or_default().starts_with(downloady_store::RETRY_MESSAGE_PREFIX));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(runner.calls().len(), 1);
    e.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn relance_automatique_apres_le_delai() {
    let dir = tempfile::tempdir().unwrap();
    let (e, runner) = engine(dir.path(), |_| FakeScript {
        lines: vec![Line::Err("ERROR: [generic] Unable to download webpage: <urlopen error [Errno 11001] getaddrinfo failed>".into())],
        exit: Exit::Code(1),
        hold: Duration::ZERO,
    });
    e.set_settings(&json!({ "autoRetryEnabled": true, "autoRetryIntervalSec": 30, "autoRetryMaxAttempts": 1 }));
    let mut rx = e.subscribe();
    let item = e.add(&request("https://example.com/d")).await.unwrap();
    let attente = attendre(&mut rx, |i| i.id == item.id && i.error_message.as_deref().map_or(false, |m| m.starts_with(downloady_store::RETRY_MESSAGE_PREFIX))).await;
    assert_eq!(attente.status, DownloadStatus::Error);
    assert_eq!(runner.calls().len(), 1);
    // L'horloge simulée avance seule jusqu'au minuteur : seconde tentative, puis échec final.
    let fin = attendre(&mut rx, |i| i.id == item.id && i.status == DownloadStatus::Error && !i.error_message.as_deref().unwrap_or("").starts_with(downloady_store::RETRY_MESSAGE_PREFIX)).await;
    assert!(fin.error_message.is_some());
    assert_eq!(runner.calls().len(), 2);
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pause_reprise_et_annulation() {
    let dir = tempfile::tempdir().unwrap();
    let (e, runner) = engine(dir.path(), |_| FakeScript { lines: vec![Line::Out("DLPROG;downloading;10;100;NA;5;9".into())], exit: Exit::Code(0), hold: Duration::from_secs(300) });
    let mut rx = e.subscribe();
    let item = e.add(&request("https://example.com/e")).await.unwrap();
    attendre(&mut rx, |i| i.id == item.id && i.status == DownloadStatus::Downloading).await;
    e.pause(&item.id);
    attendre(&mut rx, |i| i.id == item.id && i.status == DownloadStatus::Paused).await;
    e.resume(&item.id);
    attendre(&mut rx, |i| i.id == item.id && i.status == DownloadStatus::Downloading).await;
    // Le lancement est enregistré par la tâche du faux processus, juste après l'événement.
    for _ in 0..200 {
        if runner.calls().len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(runner.calls().len(), 2);
    e.cancel(&item.id);
    let supprime = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(EngineEvent::Removed(id)) = rx.recv().await {
                if id == item.id {
                    return true;
                }
            }
        }
    })
    .await
    .unwrap_or(false);
    assert!(supprime);
    assert!(e.list().iter().all(|i| i.id != item.id));
    e.shutdown().await;
}
