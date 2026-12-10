//! Choix de l'encodeur H.264 (carte graphique d'abord, logiciel en repli).

use crate::process::{run_to_end, ProcessRunner, SpawnSpec};
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

fn v(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

fn candidats() -> Vec<(&'static str, Vec<String>)> {
    vec![
        (
            "h264_nvenc",
            v(&["-c:v", "h264_nvenc", "-preset", "p4", "-rc", "vbr", "-cq", "24", "-b:v", "0", "-maxrate", "50M", "-bufsize", "100M", "-pix_fmt", "yuv420p"]),
        ),
        ("h264_qsv", v(&["-c:v", "h264_qsv", "-global_quality", "23", "-maxrate", "50M", "-bufsize", "100M", "-pix_fmt", "nv12"])),
        ("h264_amf", v(&["-c:v", "h264_amf", "-rc", "cqp", "-qp_i", "20", "-qp_p", "22", "-pix_fmt", "yuv420p"])),
    ]
}

pub fn logiciel() -> Vec<String> {
    v(&["-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-maxrate", "50M", "-bufsize", "100M", "-pix_fmt", "yuv420p"])
}

static CHOISI: OnceLock<(String, Vec<String>)> = OnceLock::new();
static EN_COURS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Essaie chaque encodeur matériel sur 4 images 4K ; garde le premier qui marche.
pub async fn detect(runner: &dyn ProcessRunner, ffmpeg: &Path) -> Option<String> {
    if CHOISI.get().is_some() {
        return None;
    }
    let _g = EN_COURS.lock().await;
    if CHOISI.get().is_some() {
        return None;
    }
    let mut retenu = ("libx264".to_string(), logiciel());
    for (nom, args) in candidats() {
        let mut a = v(&["-hide_banner", "-nostdin", "-f", "lavfi", "-i", "testsrc2=size=3840x2160:rate=60", "-frames:v", "4"]);
        a.extend(args.iter().cloned());
        a.extend(v(&["-f", "null", "-"]));
        let out = run_to_end(runner, SpawnSpec::new(ffmpeg, a), Duration::from_secs(20), None).await;
        if out.ok() {
            retenu = (nom.to_string(), args);
            break;
        }
    }
    let nom = retenu.0.clone();
    let _ = CHOISI.set(retenu);
    Some(nom)
}

/// Arguments de l'encodeur retenu (logiciel tant que la détection n'a pas abouti).
pub fn encoder_args() -> Vec<String> {
    CHOISI.get().map(|c| c.1.clone()).unwrap_or_else(logiciel)
}
