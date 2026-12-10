//! Essai réel sur plusieurs sites, par le moteur complet (comme l'interface) :
//! analyse, ajout à la file, téléchargement, puis contrôle du fichier par ffprobe.
//!
//! `cargo run --release -p downloady-engine --example sites -- <dossier de travail> [lien ...]`
//! Binaires copiés depuis `%APPDATA%\downloady\bin` si le dossier n'en a pas.

use downloady_core::formats::{build_audio_selector, build_video_selector, expected_ext, Prefer};
use downloady_core::{ActionType, DownloadRequest, DownloadStatus};
use downloady_engine::process::{run_to_end, SpawnSpec};
use downloady_engine::{Engine, EngineEvent, RealRunner};
use downloady_store::AppPaths;
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Cas {
    url: String,
    action: ActionType,
    height: Option<u32>,
    section: Option<String>,
}

fn cas(spec: &str) -> Cas {
    // Forme : lien[|audio][|720][|60-90]
    let mut parts = spec.split('|');
    let url = parts.next().unwrap_or_default().to_string();
    let mut c = Cas { url, action: ActionType::Video, height: Some(720), section: None };
    for p in parts {
        if p == "audio" {
            c.action = ActionType::Audio;
        } else if p.contains('-') {
            c.section = Some(p.into());
        } else if let Ok(h) = p.parse() {
            c.height = Some(h);
        }
    }
    c
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let work = PathBuf::from(args.first().expect("dossier de travail"));
    let paths = AppPaths::at(work.join("ud"));
    std::fs::create_dir_all(paths.bin()).unwrap();
    let source = PathBuf::from(std::env::var("APPDATA").unwrap()).join("downloady").join("bin");
    for b in ["yt-dlp.exe", "ffmpeg.exe", "ffprobe.exe", "deno.exe"] {
        if !paths.bin().join(b).exists() && source.join(b).exists() {
            std::fs::copy(source.join(b), paths.bin().join(b)).unwrap();
        }
    }
    let out = work.join("out");
    let e = Engine::start(paths.clone(), Arc::new(RealRunner)).unwrap();
    e.set_settings(&json!({ "downloadDir": out.to_string_lossy(), "concurrency": 3 }));
    let s = e.settings();
    let mut rx = e.subscribe();
    let mut attendus = vec![];
    for spec in &args[1..] {
        let c = cas(spec);
        let t0 = Instant::now();
        let info = match e.analyze(&c.url, None).await {
            Ok(i) => i,
            Err(err) => {
                println!("ANALYSE KO  {} — {}", c.url, err.message);
                continue;
            }
        };
        let req = DownloadRequest {
            url: info.webpage_url.clone(),
            title: info.title.clone(),
            thumbnail: info.thumbnail.clone(),
            format_selector: match c.action {
                ActionType::Audio => build_audio_selector(s.media_profile, Prefer::Best),
                _ => build_video_selector(s.media_profile, c.height),
            },
            ext: expected_ext(c.action, s.media_profile, s.audio_format, s.video_container),
            action_type: c.action,
            subtitle_lang: None,
            section: c.section.clone(),
            cookie_file: None,
            user_agent: None,
        };
        match e.add(&req).await {
            Ok(item) => {
                println!("ANALYSE OK  {:>4.1} s  {} — {} ({} formats)", t0.elapsed().as_secs_f64(), c.url, info.title, info.formats.len());
                attendus.push((item.id, c.url.clone(), Instant::now()));
            }
            Err(m) => println!("AJOUT KO    {} — {m}", c.url),
        }
    }
    let mut restants: Vec<String> = attendus.iter().map(|a| a.0.clone()).collect();
    let limite = Instant::now() + Duration::from_secs(1500);
    while !restants.is_empty() && Instant::now() < limite {
        let Ok(Ok(ev)) = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await else { continue };
        let i = match ev {
            EngineEvent::Updated(i) | EngineEvent::Finished(i) => i,
            _ => continue,
        };
        if !restants.contains(&i.id) || !matches!(i.status, DownloadStatus::Completed | DownloadStatus::Error) {
            continue;
        }
        if i.status == DownloadStatus::Error && i.error_message.as_deref().map_or(false, |m| m.starts_with(downloady_store::RETRY_MESSAGE_PREFIX)) {
            continue;
        }
        restants.retain(|r| r != &i.id);
        let (_, url, t) = attendus.iter().find(|a| a.0 == i.id).unwrap();
        if i.status == DownloadStatus::Error {
            println!("ÉCHEC       {url} — {}", i.error_message.unwrap_or_default());
            continue;
        }
        let f = i.file_path.clone().unwrap_or_default();
        let spec = SpawnSpec {
            exe: paths.bin().join("ffprobe.exe"),
            args: ["-v", "error", "-show_entries", "format=duration,size:stream=codec_type,codec_name,height", "-of", "json", &f].iter().map(|x| x.to_string()).collect(),
            ..Default::default()
        };
        let p = run_to_end(&RealRunner, spec, Duration::from_secs(60), None).await;
        let v: serde_json::Value = serde_json::from_str(&p.stdout).unwrap_or_default();
        let flux: Vec<String> = v["streams"]
            .as_array()
            .map(|a| a.iter().map(|s| format!("{}:{}{}", s["codec_type"].as_str().unwrap_or("?"), s["codec_name"].as_str().unwrap_or("?"), s["height"].as_u64().map(|h| format!(" {h}p")).unwrap_or_default())).collect())
            .unwrap_or_default();
        let taille = v["format"]["size"].as_str().and_then(|x| x.parse::<f64>().ok()).unwrap_or(0.0) / 1e6;
        let duree = v["format"]["duration"].as_str().and_then(|x| x.parse::<f64>().ok()).unwrap_or(0.0);
        let nom = std::path::Path::new(&f).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        println!("TERMINÉ     {:>5.1} s  {url}\n            {nom} — {taille:.1} Mo, {duree:.0} s, {}", t.elapsed().as_secs_f64(), flux.join(", "));
    }
    for r in &restants {
        let url = &attendus.iter().find(|a| &a.0 == r).unwrap().1;
        println!("DÉLAI       {url}");
    }
    e.shutdown().await;
}
