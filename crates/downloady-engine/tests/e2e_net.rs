//! Niveaux 2 et 3 (SPEC 8.3, 8.4) : vrais binaires, réseau, vrais téléchargements.
//!
//! Lancement : `cargo test -p downloady-engine --test e2e_net -- --ignored`.
//! Binaires lus dans `DOWNLOADY_BIN`, sinon `%APPDATA%\downloady-rs\bin`,
//! sinon `%APPDATA%\downloady\bin` (version Electron).

use downloady_core::formats::{build_audio_selector, build_video_selector, expected_ext, merge_format_for, Prefer};
use downloady_core::{ActionType, AudioFormat, ConvertTarget, MediaProfile, VideoContainer};
use downloady_engine::binaries::BinaryManager;
use downloady_engine::ffmpeg::{convert_args, FfResult, Ffmpeg};
use downloady_engine::process::{run_to_end, SpawnSpec};
use downloady_engine::ytdlp::{DlEvent, StartOptions, YtDlp};
use downloady_engine::{ProcessRunner, RealRunner};
use downloady_store::{Logger, SettingsStore};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const BBB: &str = "https://www.youtube.com/watch?v=aqz-KE-bpKQ";

fn bin_dir() -> Option<PathBuf> {
    let mut c = vec![];
    if let Ok(p) = std::env::var("DOWNLOADY_BIN") {
        c.push(PathBuf::from(p));
    }
    if let Some(a) = dirs_appdata() {
        c.push(a.join("downloady-rs").join("bin"));
        c.push(a.join("downloady").join("bin"));
    }
    c.into_iter().find(|d| d.join("yt-dlp.exe").exists() && d.join("ffmpeg.exe").exists() && d.join("ffprobe.exe").exists())
}

fn dirs_appdata() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(PathBuf::from)
}

struct Outils {
    ytdlp: YtDlp,
    ffmpeg: Ffmpeg,
    bin: PathBuf,
    runner: Arc<dyn ProcessRunner>,
}

fn outils(tmp: &Path) -> Option<Outils> {
    let Some(bin) = bin_dir() else {
        eprintln!("binaires absents : test ignoré");
        return None;
    };
    let runner: Arc<dyn ProcessRunner> = Arc::new(RealRunner);
    let logger = Arc::new(Logger::null());
    let bm = Arc::new(BinaryManager::new(bin.clone(), runner.clone(), logger.clone()));
    let settings = Arc::new(SettingsStore::open(tmp.join("settings.json"), logger.clone()));
    Some(Outils { ytdlp: YtDlp::new(bm.clone(), settings, runner.clone(), logger.clone()), ffmpeg: Ffmpeg::new(bm, runner.clone(), logger), bin, runner })
}

/// Conteneur et codecs lus par ffmpeg (sortie d'erreur de `ffmpeg -i`).
async fn sonde(o: &Outils, f: &Path) -> String {
    let spec = SpawnSpec { exe: o.bin.join("ffmpeg.exe"), args: vec!["-hide_banner".into(), "-i".into(), f.to_string_lossy().into()], ..Default::default() };
    run_to_end(&*o.runner, spec, Duration::from_secs(60), None).await.stderr
}

async fn telecharger(o: &Outils, tmp: &Path, selector: String, action: ActionType, template: &str) -> (PathBuf, f64) {
    let opts = StartOptions {
        url: BBB.into(),
        format_selector: selector,
        output_template: tmp.join(template).to_string_lossy().into(),
        merge_format: merge_format_for(action, MediaProfile::Compatible, VideoContainer::Mp4).map(String::from),
        audio_only: Some(action == ActionType::Audio),
        ..Default::default()
    };
    let chemin = Arc::new(Mutex::new(None::<String>));
    let max = Arc::new(Mutex::new(0f64));
    let fin = Arc::new(Mutex::new(None::<Result<(), String>>));
    let (c2, m2, f2) = (chemin.clone(), max.clone(), fin.clone());
    let h = o
        .ytdlp
        .start(opts, move |ev| match ev {
            DlEvent::FilePath(p) => *c2.lock().unwrap() = Some(p),
            DlEvent::Progress(p) => {
                if let Some(t) = p.total_bytes.filter(|t| *t > 0) {
                    let mut m = m2.lock().unwrap();
                    *m = m.max(p.downloaded_bytes as f64 / t as f64);
                }
            }
            DlEvent::Done => *f2.lock().unwrap() = Some(Ok(())),
            DlEvent::Error(e) => *f2.lock().unwrap() = Some(Err(e)),
            _ => {}
        })
        .unwrap();
    tokio::time::timeout(Duration::from_secs(900), h.closed()).await.expect("délai dépassé");
    let r = fin.lock().unwrap().clone().expect("aucune fin");
    r.unwrap();
    let p = PathBuf::from(chemin.lock().unwrap().clone().expect("aucun chemin"));
    let m = *max.lock().unwrap();
    (p, m)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn analyse_titre_et_formats() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(o) = outils(tmp.path()) else { return };
    let info = o.ytdlp.analyze(BBB, None).await.unwrap();
    assert!(!info.title.is_empty());
    assert!(!info.formats.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn audio_compatible_montage() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(o) = outils(tmp.path()) else { return };
    let (p, _) = telecharger(&o, tmp.path(), build_audio_selector(MediaProfile::Compatible, Prefer::Best), ActionType::Audio, "%(title).100B [%(id)s].%(ext)s").await;
    assert!(std::fs::metadata(&p).unwrap().len() > 0);
    let ext = p.extension().unwrap().to_string_lossy().to_lowercase();
    assert_eq!(ext, expected_ext(ActionType::Audio, MediaProfile::Compatible, AudioFormat::Mp3, VideoContainer::Mp4));
    let s = sonde(&o, &p).await;
    assert!(s.contains("Audio: mp3"), "{s}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn video_144p_h264_aac_avec_progression() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(o) = outils(tmp.path()) else { return };
    let (p, max) = telecharger(&o, tmp.path(), build_video_selector(MediaProfile::Compatible, Some(144)), ActionType::Video, "%(title).100B [%(id)s].%(ext)s").await;
    assert_eq!(p.extension().unwrap().to_string_lossy().to_lowercase(), "mp4");
    let s = sonde(&o, &p).await;
    assert!(s.contains("Video: h264"), "{s}");
    assert!(s.contains("Audio: aac"), "{s}");
    assert!(max > 0.0);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn chemin_avec_accents() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(o) = outils(tmp.path()) else { return };
    let (p, _) = telecharger(&o, tmp.path(), "worstaudio/worst".into(), ActionType::Audio, "accents_éàü_%(id)s.%(ext)s").await;
    assert!(p.exists(), "{}", p.display());
    assert!(p.to_string_lossy().contains("accents_éàü_"));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn conversion_mp3_reelle() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(o) = outils(tmp.path()) else { return };
    let src = tmp.path().join("source [ab-12].webm");
    let gen = SpawnSpec {
        exe: o.bin.join("ffmpeg.exe"),
        args: ["-y", "-f", "lavfi", "-i", "sine=frequency=440:duration=3", "-c:a", "libopus", &src.to_string_lossy()].iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    };
    assert!(run_to_end(&*o.runner, gen, Duration::from_secs(60), None).await.ok());
    let out = tmp.path().join("sortie.mp3");
    let r = o.ffmpeg.run("t", convert_args(&src.to_string_lossy(), &out.to_string_lossy(), ConvertTarget::Mp3, false, false), Some(3.0), false, None, &|_| {}).await;
    assert!(matches!(r, FfResult::Done), "{r:?}");
    assert!(sonde(&o, &out).await.contains("Audio: mp3"));
}
