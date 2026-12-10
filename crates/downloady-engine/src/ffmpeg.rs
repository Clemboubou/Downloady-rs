//! Conversion, découpe et compression par ffmpeg (ex-`FFmpeg.ts`).

use crate::binaries::BinaryManager;
use crate::process::{Exit, Killer, Line, ProcessRunner, SpawnSpec};
use downloady_core::ConvertTarget;
use downloady_store::Logger;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const AUDIO_BITRATE: &str = "192k";
const PARALLELE_MIN_SEC: f64 = 60.0;
const PARALLELE_MIN_THREADS: usize = 16;

fn v(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}
fn x264() -> Vec<String> {
    v(&["-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-pix_fmt", "yuv420p"])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrimTarget {
    Mp4,
    Mp3,
    Copy,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrimOptions {
    pub start: f64,
    pub end: f64,
    pub fade_in: f64,
    pub fade_out: f64,
    pub has_video: bool,
    pub target: TrimTarget,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CompressOptions {
    pub video_kbps: u32,
    pub audio_kbps: u32,
    pub scale_height: Option<u32>,
    pub fps: Option<f64>,
    pub duration_sec: f64,
    pub dix_bits: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FfProgress {
    pub ratio: Option<f64>,
    pub eta_sec: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum FfResult {
    Done,
    Cancelled,
    Error(String),
}

/// Point de coupe en deux moitiés encodées en parallèle (une par CCD).
pub fn frontiere_compression(duration_sec: f64, fps: Option<f64>, threads: usize) -> Option<f64> {
    if duration_sec < PARALLELE_MIN_SEC || threads < PARALLELE_MIN_THREADS {
        return None;
    }
    let cadence = fps.filter(|f| *f > 0.0).unwrap_or(30.0);
    Some(((duration_sec / 2.0) * cadence).round() / cadence)
}

/// Masques d'affinité : première moitié des cœurs logiques, puis seconde.
pub fn masques_par_ccd(threads: usize) -> Option<(u64, u64)> {
    if threads % 2 != 0 || threads > 64 || threads < PARALLELE_MIN_THREADS {
        return None;
    }
    let half = threads / 2;
    let bas: u64 = (1u64 << half) - 1;
    Some((bas, bas << half))
}

pub fn message_erreur(code: Option<i32>, tail: &str) -> String {
    let low = tail.to_lowercase();
    let connus: [(&[&str], &str); 6] = [
        (&["no such file or directory"], "Fichier source introuvable"),
        (&["permission denied"], "Accès refusé : le fichier est peut-être ouvert dans un autre programme"),
        (&["no space left on device"], "Espace disque insuffisant"),
        (&["invalid data found when processing input"], "Fichier source illisible ou corrompu"),
        (&["does not contain any stream", "matches no streams"], "Aucune piste exploitable dans ce fichier"),
        (&["unknown encoder", "not found"], "Encodeur indisponible dans cette version de ffmpeg"),
    ];
    for (motifs, m) in connus {
        if motifs.iter().any(|x| low.contains(x)) {
            // « not found » seul est trop large : exiger « encoder » à côté.
            if motifs.contains(&"not found") && !low.contains("encoder") {
                continue;
            }
            return m.to_string();
        }
    }
    let derniere = tail.trim().lines().last().unwrap_or("").trim();
    let base = format!("Le traitement a échoué (ffmpeg, code {})", code.map(|c| c.to_string()).unwrap_or_else(|| "inconnu".into()));
    if derniere.is_empty() {
        base
    } else {
        format!("{base} : {derniere}")
    }
}

pub fn convert_args(input: &str, output: &str, target: ConvertTarget, copy_video: bool, copy_audio: bool) -> Vec<String> {
    let mut a = v(&["-y", "-i", input]);
    let audio = |a: &mut Vec<String>| {
        if copy_audio {
            a.extend(v(&["-c:a", "copy"]));
        } else {
            a.extend(v(&["-c:a", "aac", "-b:a", AUDIO_BITRATE]));
        }
    };
    match target {
        ConvertTarget::Mp4 => {
            a.extend(v(&["-map", "0:v:0", "-map", "0:a:0?"]));
            if copy_video {
                a.extend(v(&["-c:v", "copy"]));
            } else {
                a.extend(x264());
                a.extend(v(&["-vf", "scale=trunc(iw/2)*2:trunc(ih/2)*2"]));
            }
            audio(&mut a);
            a.extend(v(&["-movflags", "+faststart"]));
        }
        ConvertTarget::M4a => {
            a.push("-vn".into());
            audio(&mut a);
            a.extend(v(&["-movflags", "+faststart"]));
        }
        ConvertTarget::Wav => a.extend(v(&["-vn", "-c:a", "pcm_s16le"])),
        ConvertTarget::Mp3 => a.extend(v(&["-vn", "-c:a", "libmp3lame", "-b:a", AUDIO_BITRATE])),
    }
    a.push(output.into());
    a
}

fn n(x: f64) -> String {
    // Comme `String(x)` en JS : pas de « .0 » inutile.
    if x.fract() == 0.0 {
        format!("{}", x as i64)
    } else {
        format!("{x}")
    }
}

pub fn trim_args(input: &str, output: &str, o: &TrimOptions) -> Vec<String> {
    let dur = (o.end - o.start).max(0.0);
    let mut a = v(&["-y", "-ss", &n(o.start), "-i", input]);
    if dur > 0.0 {
        a.extend(["-t".into(), n(dur)]);
    }
    let wants_fade = o.fade_in > 0.0 || o.fade_out > 0.0;
    let mut vf: Vec<String> = Vec::new();
    if wants_fade && dur > 0.0 {
        let mut af = Vec::new();
        if o.fade_in > 0.0 {
            af.push(format!("afade=t=in:st=0:d={}", n(o.fade_in)));
            vf.push(format!("fade=t=in:st=0:d={}", n(o.fade_in)));
        }
        if o.fade_out > 0.0 {
            let st = (dur - o.fade_out).max(0.0);
            af.push(format!("afade=t=out:st={}:d={}", n(st), n(o.fade_out)));
            vf.push(format!("fade=t=out:st={}:d={}", n(st), n(o.fade_out)));
        }
        a.extend(["-af".into(), af.join(",")]);
    }
    if o.target == TrimTarget::Mp4 {
        vf.push("scale=trunc(iw/2)*2:trunc(ih/2)*2".into());
    }
    if o.has_video && !vf.is_empty() {
        a.extend(["-vf".into(), vf.join(",")]);
    }
    match o.target {
        TrimTarget::Mp4 => {
            a.extend(x264());
            a.extend(v(&["-c:a", "aac", "-b:a", AUDIO_BITRATE]));
        }
        TrimTarget::Mp3 => a.extend(v(&["-vn", "-c:a", "libmp3lame", "-b:a", AUDIO_BITRATE])),
        TrimTarget::Copy if wants_fade && dur > 0.0 => a.extend(v(&["-b:a", AUDIO_BITRATE])),
        TrimTarget::Copy => a.extend(v(&["-c", "copy"])),
    }
    a.extend(v(&["-avoid_negative_ts", "make_zero", output]));
    a
}

/// Une moitié (ou le tout) encodée en AV1 par SVT-AV1, sans audio.
pub fn compress_part_args(input: &str, output: &str, o: &CompressOptions, debut: f64, duree: Option<f64>) -> Vec<String> {
    let gop = ((o.fps.filter(|f| *f > 0.0).unwrap_or(30.0)) * 5.0).round().max(1.0) as u64;
    let filtre = match o.scale_height {
        Some(h) => format!("scale=-2:{h}:flags=lanczos"),
        None => "scale=trunc(iw/2)*2:trunc(ih/2)*2".into(),
    };
    let mut a = v(&["-y", "-hwaccel", "nvdec"]);
    if debut > 0.0 {
        a.extend(["-ss".into(), n(debut)]);
    }
    if let Some(d) = duree {
        a.extend(["-t".into(), n(d)]);
    }
    a.extend(v(&["-i", input, "-map", "0:v:0", "-an", "-vf", &filtre, "-c:v", "libsvtav1", "-preset", "5"]));
    a.extend(["-b:v".into(), format!("{}k", o.video_kbps), "-g".into(), gop.to_string()]);
    a.extend(v(&["-pix_fmt", if o.dix_bits { "yuv420p10le" } else { "yuv420p" }]));
    a.extend(v(&["-svtav1-params", "tune=0:lookahead=120:enable-qm=1:qm-min=0", output]));
    a
}

/// Collage des morceaux + audio réencodé depuis la source.
pub fn concat_args(parts: &[String], liste: &str, input: &str, output: &str, audio_kbps: u32) -> Vec<String> {
    let mut a = vec!["-y".to_string()];
    if parts.len() > 1 {
        a.extend(v(&["-f", "concat", "-safe", "0", "-i", liste]));
    } else {
        a.extend(["-i".into(), parts[0].clone()]);
    }
    a.extend(v(&["-i", input, "-map", "0:v:0", "-map", "1:a:0?", "-c:v", "copy"]));
    if audio_kbps > 0 {
        a.extend(["-c:a".into(), "aac".into(), "-b:a".into(), format!("{audio_kbps}k")]);
    }
    a.extend(v(&["-movflags", "+faststart", output]));
    a
}

pub struct Ffmpeg {
    pub(crate) bin: Arc<BinaryManager>,
    runner: Arc<dyn ProcessRunner>,
    logger: Arc<Logger>,
    children: Mutex<HashMap<String, Killer>>,
}

impl Ffmpeg {
    pub fn new(bin: Arc<BinaryManager>, runner: Arc<dyn ProcessRunner>, logger: Arc<Logger>) -> Self {
        Self { bin, runner, logger, children: Default::default() }
    }

    /// Lance ffmpeg et attend sa fin ; `on_progress` reçoit l'avancement.
    pub async fn run(
        &self,
        id: &str,
        args: Vec<String>,
        duration: Option<f64>,
        high_priority: bool,
        affinity: Option<u64>,
        on_progress: &(dyn Fn(FfProgress) + Send + Sync),
    ) -> FfResult {
        let mut complet = v(&["-hide_banner", "-nostdin", "-nostats", "-progress", "pipe:1"]);
        complet.extend(args.iter().cloned());
        let exe = self.bin.ffmpeg_path();
        self.logger.command("ffmpeg", &exe.to_string_lossy(), &complet);
        let mut p = self.runner.spawn(SpawnSpec { exe, args: complet, path_prepend: None, high_priority, affinity });
        self.children.lock().unwrap().insert(id.to_string(), p.killer.clone());
        let mut tail = String::new();
        let (mut position, mut vitesse) = (None::<f64>, None::<f64>);
        while let Some(l) = p.lines.recv().await {
            match l {
                Line::Err(s) => {
                    tail.push_str(&s);
                    tail.push('\n');
                    let c = tail.chars().count();
                    if c > 4000 {
                        tail = tail.chars().skip(c - 4000).collect();
                    }
                }
                Line::Out(s) => {
                    let Some((k, val)) = s.split_once('=') else { continue };
                    let (k, val) = (k.trim(), val.trim());
                    match k {
                        "out_time_us" | "out_time_ms" => {
                            if let Ok(x) = val.parse::<f64>() {
                                if x >= 0.0 {
                                    position = Some(x / 1e6);
                                }
                            }
                        }
                        "speed" => vitesse = val.trim_end_matches('x').parse::<f64>().ok().filter(|x| *x > 0.0),
                        "progress" if !p.killer.was_killed() => {
                            let connu = matches!((duration, position), (Some(d), Some(_)) if d > 0.0);
                            let ratio = if connu { Some((position.unwrap() / duration.unwrap()).min(1.0)) } else { None };
                            let eta = match (connu, vitesse) {
                                (true, Some(sp)) => Some(((duration.unwrap() - position.unwrap()) / sp).max(0.0)),
                                _ => None,
                            };
                            on_progress(FfProgress { ratio, eta_sec: eta });
                        }
                        _ => {}
                    }
                }
            }
        }
        let exit = p.exit.await.unwrap_or(Exit::Killed);
        self.children.lock().unwrap().remove(id);
        let cible = args.last().cloned().unwrap_or_default();
        match exit {
            Exit::Killed => {
                self.logger.info("ffmpeg", &format!("annulé — {cible}"));
                FfResult::Cancelled
            }
            Exit::Code(0) => {
                self.logger.info("ffmpeg", &format!("terminé (code 0) — {cible}"));
                FfResult::Done
            }
            Exit::Code(c) => {
                self.logger.error("ffmpeg", &format!("code {c}\n{}", tail.trim()));
                FfResult::Error(message_erreur(Some(c), &tail))
            }
            Exit::SpawnFailed(m) => {
                self.logger.error("ffmpeg", &m);
                FfResult::Error(if m.contains("ENOENT") {
                    "ffmpeg est introuvable : relancez l’installation des composants".into()
                } else {
                    format!("Impossible de lancer ffmpeg : {m}")
                })
            }
        }
    }

    /// Compression AV1, en deux moitiés parallèles (une par CCD) quand ça vaut la peine.
    pub async fn compress(&self, id: &str, input: &Path, output: &Path, o: &CompressOptions, on_progress: &(dyn Fn(FfProgress) + Send + Sync)) -> FfResult {
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
        let frontiere = frontiere_compression(o.duration_sec, o.fps, threads);
        let masques = frontiere.and_then(|_| masques_par_ccd(threads));
        let dir = output.parent().map(Path::to_path_buf).unwrap_or_default();
        let stem = output.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let morceaux: Vec<(f64, f64, bool)> = match frontiere {
            None => vec![(0.0, o.duration_sec, false)],
            Some(f) => vec![(0.0, f, true), (f, o.duration_sec - f, false)],
        };
        let fichiers: Vec<PathBuf> = (0..morceaux.len()).map(|i| dir.join(format!("{stem}-p{i}.mp4"))).collect();
        let liste = dir.join(format!("{stem}.txt"));
        let nettoyer = || {
            for f in fichiers.iter().chain(std::iter::once(&liste)) {
                let _ = std::fs::remove_file(f);
            }
        };
        const PART_IMAGE: f64 = 0.98;
        let avancement: Mutex<Vec<(f64, Option<f64>)>> = Mutex::new(vec![(0.0, None); morceaux.len()]);
        let input_s = input.to_string_lossy().to_string();
        let jobs = morceaux.iter().enumerate().map(|(i, &(debut, duree, coupe))| {
            let args = compress_part_args(&input_s, &fichiers[i].to_string_lossy(), o, debut, if coupe { Some(duree) } else { None });
            let mask = masques.map(|(a, b)| if i == 0 { a } else { b });
            let key = format!("{id}:p{i}");
            let av = &avancement;
            let morceaux = &morceaux;
            async move {
                let cb = move |p: FfProgress| {
                    let mut g = av.lock().unwrap();
                    g[i] = (p.ratio.unwrap_or(g[i].0), p.eta_sec);
                    let fait: f64 = morceaux.iter().zip(g.iter()).map(|(m, a)| m.1 * a.0).sum();
                    let eta = g.iter().filter_map(|a| a.1).fold(None, |m: Option<f64>, e| Some(m.map_or(e, |m| m.max(e))));
                    drop(g);
                    on_progress(FfProgress { ratio: Some(fait / o.duration_sec * PART_IMAGE), eta_sec: eta });
                };
                let r = self.run(&key, args, Some(duree), true, mask, &cb).await;
                if matches!(r, FfResult::Error(_)) {
                    self.kill(id);
                }
                r
            }
        });
        let resultats = futures_util::future::join_all(jobs).await;
        if let Some(FfResult::Error(m)) = resultats.iter().find(|r| matches!(r, FfResult::Error(_))) {
            nettoyer();
            return FfResult::Error(m.clone());
        }
        if resultats.iter().any(|r| *r == FfResult::Cancelled) {
            nettoyer();
            return FfResult::Cancelled;
        }
        let parts: Vec<String> = fichiers.iter().map(|f| f.to_string_lossy().to_string()).collect();
        if parts.len() > 1 {
            let contenu: String = fichiers.iter().map(|f| format!("file '{}'\n", f.file_name().unwrap().to_string_lossy())).collect();
            if let Err(e) = std::fs::write(&liste, contenu) {
                nettoyer();
                return FfResult::Error(format!("Écriture impossible : {e}"));
            }
        }
        let args = concat_args(&parts, &liste.to_string_lossy(), &input_s, &output.to_string_lossy(), o.audio_kbps);
        let cb = |p: FfProgress| on_progress(FfProgress { ratio: Some(PART_IMAGE + p.ratio.unwrap_or(0.0) * (1.0 - PART_IMAGE)), eta_sec: None });
        let r = self.run(&format!("{id}:collage"), args, Some(o.duration_sec), false, None, &cb).await;
        nettoyer();
        r
    }

    /// Arrête tous les processus de cette opération.
    /// Profil compatible : réencode en H.264 une vidéo livrée dans un autre codec
    /// (clips Twitch en HEVC, par exemple). `Ok(true)` = fichier remplacé.
    pub async fn ensure_h264(&self, id: &str, path: &Path) -> Result<bool, String> {
        let sonde = SpawnSpec::new(
            &self.bin.ffprobe_path(),
            v(&["-v", "error", "-show_entries", "stream=codec_type,codec_name:format=duration", "-of", "json", &path.to_string_lossy()]),
        );
        let out = crate::process::run_to_end(&*self.runner, sonde, std::time::Duration::from_secs(60), None).await;
        if !out.ok() {
            return Err(format!("lecture du fichier impossible : {}", out.stderr.trim()));
        }
        let j: serde_json::Value = serde_json::from_str(&out.stdout).map_err(|e| e.to_string())?;
        let flux = j["streams"].as_array().cloned().unwrap_or_default();
        let codec = |t: &str| flux.iter().find(|s| s["codec_type"] == t).and_then(|s| s["codec_name"].as_str()).map(str::to_string);
        let Some(video) = codec("video") else { return Ok(false) };
        if matches!(video.as_str(), "h264" | "mjpeg" | "png") {
            return Ok(false);
        }
        let duree = j["format"]["duration"].as_str().and_then(|d| d.parse::<f64>().ok());
        let ext = path.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_else(|| "mp4".into());
        let tmp = path.with_extension(format!("h264-tmp.{ext}"));
        let mut args = v(&["-y", "-i", &path.to_string_lossy(), "-map", "0:v:0", "-map", "0:a?"]);
        args.extend(crate::h264::encoder_args());
        if codec("audio").as_deref() == Some("aac") {
            args.extend(v(&["-c:a", "copy"]));
        } else {
            args.extend(v(&["-c:a", "aac", "-b:a", AUDIO_BITRATE]));
        }
        if ext.eq_ignore_ascii_case("mp4") {
            args.extend(v(&["-movflags", "+faststart"]));
        }
        args.push(tmp.to_string_lossy().to_string());
        self.logger.info("ffmpeg", &format!("{} en {video} : conversion en H.264", path.display()));
        match self.run(id, args, duree, false, None, &|_| {}).await {
            FfResult::Done => {
                crate::http::rename_with_retry(&tmp, path, 10).await.map_err(|e| {
                    let _ = std::fs::remove_file(&tmp);
                    e.to_string()
                })?;
                Ok(true)
            }
            FfResult::Cancelled => {
                let _ = std::fs::remove_file(&tmp);
                Err("conversion annulée".into())
            }
            FfResult::Error(m) => {
                let _ = std::fs::remove_file(&tmp);
                Err(m)
            }
        }
    }

    pub fn kill(&self, id: &str) -> bool {
        let g = self.children.lock().unwrap();
        let prefix = format!("{id}:");
        let cibles: Vec<&Killer> = g.iter().filter(|(k, _)| *k == id || k.starts_with(&prefix)).map(|(_, v)| v).collect();
        for k in &cibles {
            k.kill();
        }
        !cibles.is_empty()
    }

    pub fn kill_all(&self) {
        for k in self.children.lock().unwrap().values() {
            k.kill();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoupe_parallele() {
        assert_eq!(frontiere_compression(30.0, None, 32), None);
        assert_eq!(frontiere_compression(100.0, Some(60.0), 8), None);
        assert_eq!(frontiere_compression(101.0, Some(30.0), 32), Some(50.5));
        assert_eq!(masques_par_ccd(32), Some((0xFFFF, 0xFFFF_0000)));
        assert_eq!(masques_par_ccd(15), None);
        assert_eq!(masques_par_ccd(64), Some((0xFFFF_FFFF, 0xFFFF_FFFF_0000_0000)));
    }

    #[test]
    fn arguments() {
        let a = trim_args("in.mkv", "out.mp4", &TrimOptions { start: 5.0, end: 15.5, fade_in: 1.0, fade_out: 2.0, has_video: true, target: TrimTarget::Mp4 });
        let j = a.join(" ");
        assert!(j.starts_with("-y -ss 5 -i in.mkv -t 10.5 -af afade=t=in:st=0:d=1,afade=t=out:st=8.5:d=2"));
        assert!(j.contains("-vf fade=t=in:st=0:d=1,fade=t=out:st=8.5:d=2,scale=trunc(iw/2)*2:trunc(ih/2)*2"));
        let c = trim_args("a.mp4", "b.mp4", &TrimOptions { start: 0.0, end: 3.0, fade_in: 0.0, fade_out: 0.0, has_video: true, target: TrimTarget::Copy });
        assert!(c.join(" ").contains("-c copy -avoid_negative_ts make_zero b.mp4"));
        let m = convert_args("a.webm", "a.mp4", ConvertTarget::Mp4, true, false).join(" ");
        assert!(m.contains("-c:v copy -c:a aac -b:a 192k -movflags +faststart a.mp4"));
        assert_eq!(message_erreur(Some(1), "x\nPermission denied"), "Accès refusé : le fichier est peut-être ouvert dans un autre programme");
        assert_eq!(message_erreur(Some(1), "File not found here"), "Le traitement a échoué (ffmpeg, code 1) : File not found here");
    }
}
