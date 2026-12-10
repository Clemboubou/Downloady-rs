//! Calcul d'une compression vers une taille visée (ex-`shared/compress.ts`).

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CompressSource {
    pub duration_sec: f64,
    pub width: u32,
    pub height: u32,
    pub fps: Option<f64>,
    pub has_audio: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompressPlan {
    pub video_kbps: u32,
    /// 0 = pas de piste audio.
    pub audio_kbps: u32,
    /// Hauteur de sortie.
    pub height: u32,
    /// Réduction à appliquer ; `None` = résolution d'origine.
    pub scale_height: Option<u32>,
}

pub const COMPRESS_MIN_BYTES: f64 = 1_000_000.0;
pub const COMPRESS_MAX_BYTES: f64 = 1e14;

/// Marge pour le conteneur et l'écart du débit réel.
const MARGE: f64 = 0.97;
const AUDIO_KBPS: u32 = 160;
const AUDIO_KBPS_BAS: u32 = 96;
const SEUIL_AUDIO_BAS_KBPS: f64 = 1000.0;
const VIDEO_MIN_KBPS: f64 = 100.0;
/// Bits par pixel sous lesquels l'image est réduite (mesuré en VMAF).
const BPP_MIN: f64 = 0.004;
const PALIERS: [u32; 6] = [2160, 1440, 1080, 720, 480, 360];

/// `None` = taille visée trop petite pour cette durée.
pub fn plan_compression(src: &CompressSource, target_bytes: f64) -> Option<CompressPlan> {
    if !(src.duration_sec > 0.0) || !(target_bytes > 0.0) || src.height == 0 {
        return None;
    }
    let total_kbps = ((target_bytes * 8.0) / src.duration_sec / 1000.0) * MARGE;
    let audio_kbps = if !src.has_audio {
        0
    } else if total_kbps < SEUIL_AUDIO_BAS_KBPS {
        AUDIO_KBPS_BAS
    } else {
        AUDIO_KBPS
    };
    let video = (total_kbps - audio_kbps as f64).floor();
    if video < VIDEO_MIN_KBPS {
        return None;
    }
    let video_kbps = video as u32;
    let fps = match src.fps {
        Some(f) if f > 0.0 => f,
        _ => 30.0,
    };
    let bpp = |h: u32| -> f64 {
        let h = h as f64;
        (video_kbps as f64 * 1000.0) / ((src.width as f64 * h / src.height as f64) * h * fps)
    };
    let mut candidats = vec![src.height];
    candidats.extend(PALIERS.iter().copied().filter(|&h| h < src.height));
    let height = candidats.iter().copied().find(|&h| bpp(h) >= BPP_MIN).unwrap_or(*candidats.last().unwrap());
    Some(CompressPlan {
        video_kbps,
        audio_kbps,
        height,
        scale_height: if height == src.height { None } else { Some(height) },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: CompressSource = CompressSource { duration_sec: 2412.0, width: 2560, height: 1440, fps: Some(60.0), has_audio: true };

    #[test]
    fn un_go_sur_40_min_garde_la_resolution() {
        let plan = plan_compression(&SOURCE, 1e9).unwrap();
        assert_eq!(plan.scale_height, None);
        assert_eq!(plan.audio_kbps, 160);
        let octets = ((plan.video_kbps + plan.audio_kbps) as f64 * 1000.0 * SOURCE.duration_sec) / 8.0;
        assert!(octets < 1e9, "{octets} octets prévus");
    }

    #[test]
    fn debit_trop_bas_reduit_l_image() {
        let plan = plan_compression(&CompressSource { duration_sec: 300.0, ..SOURCE }, 25e6).unwrap();
        assert!(plan.scale_height.is_some() && plan.scale_height.unwrap() < 1440);
        assert_eq!(Some(plan.height), plan.scale_height);
    }

    #[test]
    fn taille_impossible_refusee() {
        assert_eq!(plan_compression(&SOURCE, 10e6), None);
        assert_eq!(plan_compression(&CompressSource { duration_sec: 0.0, ..SOURCE }, 1e9), None);
    }

    #[test]
    fn sans_audio_tout_va_a_l_image() {
        assert_eq!(plan_compression(&CompressSource { has_audio: false, ..SOURCE }, 1e9).unwrap().audio_kbps, 0);
    }
}
