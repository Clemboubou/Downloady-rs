//! Conversion, découpe, compression et import de fichiers (ex-`MediaEditor.ts`).

use crate::binaries::BinaryManager;
use crate::events::{EngineEvent, Emit};
use crate::ffmpeg::{convert_args, trim_args, CompressOptions, FfProgress, FfResult, Ffmpeg, TrimOptions, TrimTarget};
use crate::process::{run_to_end, ProcessRunner, SpawnSpec};
use downloady_core::compress::{plan_compression, CompressSource};
use downloady_core::{now_ms, ConvertTarget, DownloadItem, DownloadStatus, MediaProbe, TrimRequest};
use downloady_store::db::ProgressRow;
use downloady_store::{DownloadsDb, Logger};
use serde_json::Value;
use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const COMPRESS_REESSAIS: u32 = 2;
const SAFE_VIDEO_EXT: [&str; 3] = ["mp4", "mov", "m4v"];
const SAFE_AUDIO_EXT: [&str; 4] = ["mp3", "m4a", "aac", "wav"];
const AUDIO_ONLY_EXT: [&str; 8] = ["mp3", "m4a", "aac", "opus", "oga", "ogg", "wav", "flac"];
const PIX_FMT_SURS: [&str; 2] = ["yuv420p", "yuvj420p"];

fn sonde_args(fichier: &str) -> Vec<String> {
    vec![
        "-v".into(),
        "error".into(),
        "-print_format".into(),
        "json".into(),
        "-show_entries".into(),
        "format=duration,size,bit_rate,format_name:stream=codec_type,codec_name,width,height,avg_frame_rate,r_frame_rate,pix_fmt,duration:stream_disposition=attached_pic".into(),
        fichier.into(),
    ]
}

#[derive(Debug, Clone, PartialEq)]
pub struct Analyse {
    pub infos: MediaProbe,
    pub pix_fmt: Option<String>,
}

fn nombre(v: &Value) -> Option<f64> {
    let n = match v {
        Value::String(s) if !s.trim().is_empty() => s.trim().parse::<f64>().ok(),
        Value::Number(n) => n.as_f64(),
        _ => None,
    }?;
    (n.is_finite() && n >= 0.0).then_some(n)
}

fn cadence(v: &Value) -> Option<f64> {
    let s = v.as_str()?;
    let (a, b) = s.split_once('/').unwrap_or((s, "1"));
    let fps = a.parse::<f64>().ok()? / b.parse::<f64>().ok()?;
    (fps.is_finite() && fps > 0.0).then(|| (fps * 100.0).round() / 100.0)
}

fn ext_of(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Lit la sortie JSON de ffprobe.
pub fn analyser(json: &str, fichier: &Path) -> Option<Analyse> {
    let brut: Value = serde_json::from_str(json).ok()?;
    let flux = brut["streams"].as_array().cloned().unwrap_or_default();
    let video = flux.iter().find(|s| s["codec_type"] == "video" && s["disposition"]["attached_pic"] != 1);
    let audio = flux.iter().find(|s| s["codec_type"] == "audio");
    if video.is_none() && audio.is_none() {
        return None;
    }
    let format = &brut["format"];
    let durees = flux.iter().filter_map(|s| nombre(&s["duration"])).fold(None, |m: Option<f64>, d| Some(m.map_or(d, |m| m.max(d))));
    let duration = nombre(&format["duration"]).or(durees);
    let nom = format["format_name"].as_str().map(String::from);
    let ext = ext_of(fichier);
    let container = match &nom {
        Some(n) if !n.contains(',') => Some(n.clone()),
        _ if !ext.is_empty() => Some(ext),
        _ => nom.clone(),
    };
    let codec = |s: Option<&Value>| s.and_then(|s| s["codec_name"].as_str()).map(String::from);
    Some(Analyse {
        infos: MediaProbe {
            duration_sec: duration.filter(|d| *d > 0.0),
            size_bytes: nombre(&format["size"]).map(|n| n as u64),
            width: video.and_then(|v| nombre(&v["width"])).map(|n| n as u32),
            height: video.and_then(|v| nombre(&v["height"])).map(|n| n as u32),
            fps: video.and_then(|v| cadence(&v["avg_frame_rate"]).or(cadence(&v["r_frame_rate"]))),
            vcodec: codec(video),
            acodec: codec(audio),
            bitrate_kbps: nombre(&format["bit_rate"]).map(|b| (b / 1000.0).round() as u64),
            container,
        },
        pix_fmt: video.and_then(|v| v["pix_fmt"].as_str()).map(String::from),
    })
}

/// `dir\base.ext`, ou `base (1).ext`, `base (2).ext`… s'il existe déjà.
pub fn chemin_libre(dir: &Path, base: &str, ext: &str) -> PathBuf {
    let mut c = dir.join(format!("{base}.{ext}"));
    let mut n = 1;
    while c.exists() {
        c = dir.join(format!("{base} ({n}).{ext}"));
        n += 1;
    }
    c
}

fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..12].to_string()
}

type ProgressFn = Arc<dyn Fn(FfProgress) + Send + Sync>;

pub struct MediaEditor {
    db: Arc<DownloadsDb>,
    ffmpeg: Arc<Ffmpeg>,
    bin: Arc<BinaryManager>,
    runner: Arc<dyn ProcessRunner>,
    logger: Arc<Logger>,
    emit: Emit,
    sondes: Mutex<HashMap<String, MediaProbe>>,
}

impl MediaEditor {
    pub fn new(db: Arc<DownloadsDb>, ffmpeg: Arc<Ffmpeg>, bin: Arc<BinaryManager>, runner: Arc<dyn ProcessRunner>, logger: Arc<Logger>, emit: Emit) -> Self {
        Self { db, ffmpeg, bin, runner, logger, emit, sondes: Default::default() }
    }

    fn emit_row(&self, id: &str) {
        if let Some(i) = self.db.get(id) {
            (self.emit)(EngineEvent::Updated(i));
        }
    }

    fn new_row(&self, source: &DownloadItem, ext: &str, suffix: &str, action: &str) -> DownloadItem {
        let item = DownloadItem {
            id: new_id(),
            url: source.url.clone(),
            title: format!("{} {suffix}", source.title),
            thumbnail: source.thumbnail.clone(),
            ext: ext.into(),
            format_selector: String::new(),
            action_type: action.into(),
            subtitle_lang: None,
            section: None,
            status: DownloadStatus::Processing,
            progress: 0.0,
            downloaded_bytes: 0,
            total_bytes: None,
            speed: None,
            eta: None,
            file_path: None,
            error_message: None,
            created_at: now_ms(),
            completed_at: None,
        };
        self.db.insert(&item);
        (self.emit)(EngineEvent::Updated(item.clone()));
        item
    }

    fn source_valide(&self, id: &str) -> Result<(DownloadItem, PathBuf), String> {
        let src = self.db.get(id).ok_or("Fichier source introuvable")?;
        let p = src.file_path.clone().map(PathBuf::from).filter(|p| p.exists()).ok_or("Fichier source introuvable")?;
        if src.status != DownloadStatus::Completed {
            return Err("Ce fichier n’est pas encore terminé".into());
        }
        Ok((src, p))
    }

    pub async fn sonder(&self, fichier: &Path) -> Option<Analyse> {
        if !self.bin.has_ffprobe() {
            return None;
        }
        let out = run_to_end(&*self.runner, SpawnSpec::new(self.bin.ffprobe_path(), sonde_args(&fichier.to_string_lossy())), Duration::from_secs(30), None).await;
        if !out.ok() {
            self.logger.warn("ffprobe", &format!("sondage impossible ({}) : {:?} {}", fichier.display(), out.exit, out.stderr.trim()));
            return None;
        }
        analyser(&out.stdout, fichier)
    }

    /// Lance le traitement dans un fichier temporaire, puis le renomme à la fin.
    fn lancer<F, Fut>(self: &Arc<Self>, row_id: String, sortie: PathBuf, work: F)
    where
        F: FnOnce(Arc<Self>, PathBuf, ProgressFn) -> Fut + Send + 'static,
        Fut: Future<Output = FfResult> + Send + 'static,
    {
        let me = self.clone();
        tokio::spawn(async move {
            let dir = sortie.parent().map(Path::to_path_buf).unwrap_or_default();
            let ext = sortie.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
            let temporaire = dir.join(format!(".downloady-{}{ext}", &new_id()[..8]));
            let (m2, rid) = (me.clone(), row_id.clone());
            let progress: ProgressFn = Arc::new(move |p: FfProgress| {
                if m2.db.get(&rid).is_none() {
                    m2.ffmpeg.kill(&rid);
                    return;
                }
                let Some(r) = p.ratio else { return };
                m2.db.update_progress(
                    &rid,
                    &ProgressRow {
                        status: DownloadStatus::Processing,
                        progress: (r * 1000.0).round().min(990.0) / 10.0,
                        downloaded_bytes: 0,
                        total_bytes: None,
                        speed: None,
                        eta: p.eta_sec.map(f64::round),
                    },
                );
                m2.emit_row(&rid);
            });
            let r = work(me.clone(), temporaire.clone(), progress).await;
            match r {
                FfResult::Cancelled => {
                    let _ = std::fs::remove_file(&temporaire);
                    me.db.remove(&row_id);
                    (me.emit)(EngineEvent::Removed(row_id));
                }
                FfResult::Error(m) => {
                    let _ = std::fs::remove_file(&temporaire);
                    let m: String = m.chars().take(300).collect();
                    me.db.set_status(&row_id, DownloadStatus::Error, Some(&m));
                    me.emit_row(&row_id);
                }
                FfResult::Done => {
                    if me.db.get(&row_id).is_none() {
                        let _ = std::fs::remove_file(&temporaire);
                        return;
                    }
                    let final_path = if sortie.exists() {
                        let stem = sortie.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                        chemin_libre(&dir, &stem, ext.trim_start_matches('.'))
                    } else {
                        sortie.clone()
                    };
                    if let Err(e) = std::fs::rename(&temporaire, &final_path) {
                        let _ = std::fs::remove_file(&temporaire);
                        let m = format!("Impossible de renommer le fichier produit : {e}");
                        me.logger.error("media", &m);
                        me.db.set_status(&row_id, DownloadStatus::Error, Some(&m));
                        me.emit_row(&row_id);
                        return;
                    }
                    me.logger.info("media", &format!("fichier produit : {}", final_path.display()));
                    if let Ok(m) = std::fs::metadata(&final_path) {
                        me.db.set_sizes(&row_id, m.len());
                    }
                    me.db.set_completed(&row_id, &final_path.to_string_lossy());
                    if let Some(i) = me.db.get(&row_id) {
                        (me.emit)(EngineEvent::Updated(i.clone()));
                        (me.emit)(EngineEvent::Finished(i));
                    }
                }
            }
        });
    }

    pub async fn convert(self: &Arc<Self>, source_id: &str, target: ConvertTarget) -> Result<DownloadItem, String> {
        let (source, entree) = self.source_valide(source_id)?;
        let ext = ext_of(&entree);
        let analyse = self.sonder(&entree).await;
        let has_video = match &analyse {
            Some(a) => a.infos.vcodec.is_some(),
            None => source.action_type != "audio" && !AUDIO_ONLY_EXT.contains(&ext.as_str()),
        };
        if target == ConvertTarget::Mp4 && !has_video {
            return Err("Ce fichier ne contient que de l’audio : impossible d’en faire une vidéo".into());
        }
        if analyse.as_ref().map_or(false, |a| a.infos.acodec.is_none()) && target != ConvertTarget::Mp4 {
            return Err("Ce fichier ne contient aucune piste audio".into());
        }
        let dir = entree.parent().map(Path::to_path_buf).unwrap_or_default();
        let stem = entree.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let sortie = chemin_libre(&dir, &stem, target.as_str());
        let row = self.new_row(&source, target.as_str(), &format!("({})", target.as_str().to_uppercase()), "convert");
        let copy_video = analyse.as_ref().map_or(false, |a| a.infos.vcodec.as_deref() == Some("h264") && PIX_FMT_SURS.contains(&a.pix_fmt.as_deref().unwrap_or("")));
        let copy_audio = analyse.as_ref().map_or(false, |a| a.infos.acodec.as_deref() == Some("aac"));
        let duree = analyse.as_ref().and_then(|a| a.infos.duration_sec);
        let rid = row.id.clone();
        self.lancer(row.id.clone(), sortie, move |me, tmp, prog| async move {
            let args = convert_args(&entree.to_string_lossy(), &tmp.to_string_lossy(), target, copy_video, copy_audio);
            me.ffmpeg.run(&rid, args, duree, false, None, &*prog).await
        });
        Ok(row)
    }

    pub async fn trim(self: &Arc<Self>, source_id: &str, req: &TrimRequest) -> Result<DownloadItem, String> {
        let (source, entree) = self.source_valide(source_id)?;
        let ok = [req.start, req.end, req.fade_in, req.fade_out].iter().all(|v| v.is_finite() && *v >= 0.0);
        if !ok {
            return Err("Paramètres de découpe invalides".into());
        }
        let ext = ext_of(&entree);
        let analyse = self.sonder(&entree).await;
        let start = req.start;
        let mut end = req.end;
        if let Some(d) = analyse.as_ref().and_then(|a| a.infos.duration_sec) {
            if start >= d {
                return Err("Le début dépasse la durée du fichier".into());
            }
            end = end.min(d);
        }
        if end <= start {
            return Err("La fin doit être après le début".into());
        }
        let longueur = end - start;
        let fade_in = req.fade_in.min(longueur);
        let fade_out = req.fade_out.min(longueur - fade_in);
        let has_video = match &analyse {
            Some(a) => a.infos.vcodec.is_some(),
            None => source.action_type != "audio" && !AUDIO_ONLY_EXT.contains(&ext.as_str()),
        };
        let codecs_surs = match &analyse {
            None => true,
            Some(_) if !has_video => true,
            Some(a) => a.infos.vcodec.as_deref() == Some("h264") && matches!(a.infos.acodec.as_deref(), None | Some("aac") | Some("mp3")),
        };
        let exploitable = (if has_video { SAFE_VIDEO_EXT.contains(&ext.as_str()) } else { SAFE_AUDIO_EXT.contains(&ext.as_str()) }) && codecs_surs;
        let target = if exploitable {
            TrimTarget::Copy
        } else if has_video {
            TrimTarget::Mp4
        } else {
            TrimTarget::Mp3
        };
        let out_ext = match target {
            TrimTarget::Copy => ext.clone(),
            TrimTarget::Mp4 => "mp4".into(),
            TrimTarget::Mp3 => "mp3".into(),
        };
        let dir = entree.parent().map(Path::to_path_buf).unwrap_or_default();
        let stem = entree.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let sortie = chemin_libre(&dir, &format!("{stem}_decoupe"), &out_ext);
        let row = self.new_row(&source, &out_ext, "(découpé)", "trim");
        let opts = TrimOptions { start, end, fade_in, fade_out, has_video, target };
        let rid = row.id.clone();
        self.lancer(row.id.clone(), sortie, move |me, tmp, prog| async move {
            let args = trim_args(&entree.to_string_lossy(), &tmp.to_string_lossy(), &opts);
            me.ffmpeg.run(&rid, args, Some(longueur), false, None, &*prog).await
        });
        Ok(row)
    }

    pub async fn compress(self: &Arc<Self>, source_id: &str, target_bytes: u64) -> Result<DownloadItem, String> {
        let (source, entree) = self.source_valide(source_id)?;
        let analyse = self.sonder(&entree).await;
        let infos = analyse.as_ref().map(|a| a.infos.clone()).unwrap_or_default();
        let (Some(_), Some(w), Some(h)) = (&infos.vcodec, infos.width, infos.height) else {
            return Err("Aucune piste vidéo lisible dans ce fichier".into());
        };
        let duree = infos.duration_sec.ok_or("Durée du fichier illisible")?;
        if std::fs::metadata(&entree).map(|m| m.len()).unwrap_or(0) <= target_bytes {
            return Err("Le fichier est déjà sous cette taille".into());
        }
        let plan = plan_compression(&CompressSource { duration_sec: duree, width: w, height: h, fps: infos.fps, has_audio: infos.acodec.is_some() }, target_bytes as f64)
            .ok_or("Taille visée trop petite pour cette durée")?;
        let dir = entree.parent().map(Path::to_path_buf).unwrap_or_default();
        let stem = entree.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let sortie = chemin_libre(&dir, &format!("{stem}_compresse"), "mp4");
        let row = self.new_row(&source, "mp4", "(compressé)", "compress");
        let pix = analyse.and_then(|a| a.pix_fmt).unwrap_or_default();
        let dix_bits = pix.starts_with("p010") || pix.starts_with("p012") || pix.ends_with("10le") || pix.ends_with("10be") || pix.ends_with("12le") || pix.ends_with("12be");
        let rid = row.id.clone();
        self.lancer(row.id.clone(), sortie, move |me, tmp, prog| async move {
            let mut kbps = plan.video_kbps;
            let mut reste = COMPRESS_REESSAIS;
            loop {
                let o = CompressOptions { video_kbps: kbps, audio_kbps: plan.audio_kbps, scale_height: plan.scale_height, fps: infos.fps, duration_sec: duree, dix_bits };
                let r = me.ffmpeg.compress(&rid, &entree, &tmp, &o, &*prog).await;
                if r != FfResult::Done {
                    return r;
                }
                let Ok(taille) = std::fs::metadata(&tmp).map(|m| m.len()) else { return r };
                if taille <= target_bytes || me.db.get(&rid).is_none() {
                    return r;
                }
                if reste == 0 {
                    me.logger.warn("media", &format!("taille visée dépassée : {taille} > {target_bytes}"));
                    return r;
                }
                let suivant = ((kbps as f64) * (target_bytes as f64 / taille as f64) * 0.97).floor() as u32;
                me.logger.info("media", &format!("{taille} > {target_bytes} : nouvel essai à {suivant} kb/s"));
                kbps = suivant.max(1);
                reste -= 1;
            }
        });
        Ok(row)
    }

    /// Ajoute un fichier du disque à « Mes fichiers ».
    pub fn add_file(&self, chemin: &Path) -> Result<DownloadItem, String> {
        if !std::fs::metadata(chemin).map(|m| m.is_file()).unwrap_or(false) {
            return Err("Ce chemin n’est pas un fichier".into());
        }
        let cs = chemin.to_string_lossy().to_lowercase();
        if let Some(i) = self.db.all().into_iter().find(|i| i.status == DownloadStatus::Completed && i.file_path.as_deref().map(str::to_lowercase).as_deref() == Some(cs.as_str())) {
            return Ok(i);
        }
        let id = new_id();
        let url = url::Url::from_file_path(chemin).map(|u| u.to_string()).unwrap_or_else(|_| format!("file:///{}", chemin.display()));
        self.db.insert(&DownloadItem {
            id: id.clone(),
            url,
            title: chemin.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
            thumbnail: None,
            ext: ext_of(chemin),
            format_selector: String::new(),
            action_type: "import".into(),
            subtitle_lang: None,
            section: None,
            status: DownloadStatus::Processing,
            progress: 100.0,
            downloaded_bytes: 0,
            total_bytes: None,
            speed: None,
            eta: None,
            file_path: None,
            error_message: None,
            created_at: now_ms(),
            completed_at: None,
        });
        if let Ok(m) = std::fs::metadata(chemin) {
            self.db.set_sizes(&id, m.len());
        }
        self.db.set_completed(&id, &chemin.to_string_lossy());
        let ligne = self.db.get(&id).ok_or("Ajout du fichier impossible")?;
        (self.emit)(EngineEvent::Updated(ligne.clone()));
        Ok(ligne)
    }

    /// Caractéristiques d'un fichier terminé (mémorisées tant qu'il ne change pas).
    pub async fn probe(&self, id: &str) -> Option<MediaProbe> {
        let item = self.db.get(id)?;
        let fichier = PathBuf::from(item.file_path?);
        let meta = std::fs::metadata(&fichier).ok().filter(|m| m.is_file())?;
        let cle = format!("{}|{}|{:?}", fichier.display(), meta.len(), meta.modified().ok());
        if let Some(c) = self.sondes.lock().unwrap().get(&cle) {
            return Some(c.clone());
        }
        let Some(a) = self.sonder(&fichier).await else {
            return Some(MediaProbe { size_bytes: Some(meta.len()), container: Some(ext_of(&fichier)).filter(|e| !e.is_empty()), ..Default::default() });
        };
        let infos = MediaProbe { size_bytes: Some(meta.len()), ..a.infos };
        self.sondes.lock().unwrap().insert(cle, infos.clone());
        Some(infos)
    }

    pub fn cancel(&self, id: &str) -> bool {
        self.ffmpeg.kill(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lecture_ffprobe() {
        let j = r#"{"streams":[{"codec_type":"video","codec_name":"mjpeg","disposition":{"attached_pic":1}},
            {"codec_type":"video","codec_name":"h264","width":1920,"height":1080,"avg_frame_rate":"30000/1001","pix_fmt":"yuv420p"},
            {"codec_type":"audio","codec_name":"aac","duration":"12.5"}],
            "format":{"format_name":"mov,mp4,m4a,3gp,3g2,mj2","size":"1000","bit_rate":"640000"}}"#;
        let a = analyser(j, Path::new("C:\\x\\v.MP4")).unwrap();
        assert_eq!(a.infos.vcodec.as_deref(), Some("h264"));
        assert_eq!(a.infos.fps, Some(29.97));
        assert_eq!(a.infos.duration_sec, Some(12.5));
        assert_eq!(a.infos.container.as_deref(), Some("mp4"));
        assert_eq!(a.infos.bitrate_kbps, Some(640));
        assert!(analyser(r#"{"streams":[]}"#, Path::new("x")).is_none());
    }

    #[test]
    fn nom_libre() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(chemin_libre(d.path(), "a", "mp4"), d.path().join("a.mp4"));
        std::fs::write(d.path().join("a.mp4"), b"").unwrap();
        std::fs::write(d.path().join("a (1).mp4"), b"").unwrap();
        assert_eq!(chemin_libre(d.path(), "a", "mp4"), d.path().join("a (2).mp4"));
    }
}
