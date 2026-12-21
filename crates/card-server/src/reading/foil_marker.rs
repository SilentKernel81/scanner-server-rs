//! ONNX foil-marker classifier (`foil_net.onnx`) — reads the ★ (foil) vs • (regular)
//! symbol between the set code and language on modern MTG frames.
//! Faithful 1:1 Rust port of `src/card_scanner/core/foil_marker.py`.

use card_cv::img::{resize_area_rgb, resize_bilinear_rgb, ImgRgb};
use ort::session::Session;
use ort::value::Tensor;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Bottom-left strip fractions: (y0, y1, x0, x1) matching `foil_marker.STRIP`.
pub const STRIP: (f64, f64, f64, f64) = (0.86, 1.0, 0.0, 0.62);
pub const STRIP_CARD_HEIGHT: f64 = 1000.0;
pub const CROP_W: usize = 128;
pub const CROP_H: usize = 32;
pub const MARGIN: f64 = 0.25;
pub const SURE: f64 = 0.9;

/// Median set-line box on a flat card when OCR box is absent (`foil_marker.FIXED_BOX`).
pub const FIXED_BOX: (f64, f64, f64, f64) = (0.9460, 0.9698, 0.0627, 0.3970);

/// Top title-bar strip fractions: (y0, y1, x0, x1) for fast title-only OCR.
pub const TITLE_STRIP: (f64, f64, f64, f64) = (0.0, 0.22, 0.0, 0.85);

/// Extract top title-bar strip of a flat card, enlarging when card height < 1000 px.
pub fn title_strip_of(card_rgb: &ImgRgb) -> ImgRgb {
    let h = card_rgb.h;
    let w = card_rgb.w;
    let y0 = (h as f64 * TITLE_STRIP.0) as usize;
    let y1 = ((h as f64 * TITLE_STRIP.1) as usize).max(y0 + 1).min(h);
    let x0 = (w as f64 * TITLE_STRIP.2) as usize;
    let x1 = ((w as f64 * TITLE_STRIP.3) as usize).max(x0 + 1).min(w);
    let sw = x1 - x0;
    let sh = y1 - y0;
    let mut raw = vec![0u8; sw * sh * 3];
    for y in 0..sh {
        let src = ((y0 + y) * w + x0) * 3;
        let dst = y * sw * 3;
        raw[dst..dst + sw * 3].copy_from_slice(&card_rgb.data[src..src + sw * 3]);
    }
    let strip = ImgRgb::from_raw(sw, sh, raw);
    let scale = (STRIP_CARD_HEIGHT / h as f64).max(1.0);
    if scale <= 1.001 {
        strip
    } else {
        let dw = (sw as f64 * scale).round() as usize;
        let dh = (sh as f64 * scale).round() as usize;
        resize_bilinear_rgb(&strip, dw.max(1), dh.max(1))
    }
}

/// Extract bottom-left strip of a flat card, enlarging when card height < 1000 px.
pub fn strip_of(card_rgb: &ImgRgb) -> ImgRgb {
    let h = card_rgb.h;
    let w = card_rgb.w;
    let y0 = (h as f64 * STRIP.0) as usize;
    let y1 = ((h as f64 * STRIP.1) as usize).max(y0 + 1).min(h);
    let x0 = (w as f64 * STRIP.2) as usize;
    let x1 = ((w as f64 * STRIP.3) as usize).max(x0 + 1).min(w);
    let sw = x1 - x0;
    let sh = y1 - y0;
    let mut raw = vec![0u8; sw * sh * 3];
    for y in 0..sh {
        let src = ((y0 + y) * w + x0) * 3;
        let dst = y * sw * 3;
        raw[dst..dst + sw * 3].copy_from_slice(&card_rgb.data[src..src + sw * 3]);
    }
    let strip = ImgRgb::from_raw(sw, sh, raw);
    let scale = (STRIP_CARD_HEIGHT / h as f64).max(1.0);
    if scale <= 1.001 {
        strip
    } else {
        let dw = (sw as f64 * scale).round() as usize;
        let dh = (sh as f64 * scale).round() as usize;
        resize_bilinear_rgb(&strip, dw.max(1), dh.max(1))
    }
}

/// Crop a quadrilateral box from `strip` with `MARGIN` padding, convert to grayscale, resize to 128x32.
pub fn set_line_crop(strip: &ImgRgb, quad: &[[f32; 2]; 4]) -> Option<Vec<u8>> {
    if strip.w < 2 || strip.h < 2 {
        return None;
    }
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for p in quad {
        min_x = min_x.min(p[0] as f64);
        max_x = max_x.max(p[0] as f64);
        min_y = min_y.min(p[1] as f64);
        max_y = max_y.max(p[1] as f64);
    }
    let margin = MARGIN * (max_y - min_y);
    let y0 = (min_y - margin).max(0.0) as usize;
    let y1 = ((max_y + margin) as usize).min(strip.h);
    let x0 = (min_x - margin).max(0.0) as usize;
    // Cap width to the `SET ★ EN` framing `foil_net` was trained on (~56% of the bottom-left
    // strip width): PP-OCR often merges the artist name into the same line box, which squishes
    // the ★/• symbol horizontally when resized to 128x32 and drops foil probabilities.
    let max_w = (strip.w as f64 * ((FIXED_BOX.3 - FIXED_BOX.2) / STRIP.3) * 1.05).round() as usize;
    let x1 = ((max_x + margin) as usize)
        .min(x0.saturating_add(max_w.max(16)))
        .min(strip.w);
    if y1 <= y0 || x1 <= x0 {
        return None;
    }
    let cw = x1 - x0;
    let ch = y1 - y0;
    let mut part = vec![0u8; cw * ch * 3];
    for y in 0..ch {
        let src = ((y0 + y) * strip.w + x0) * 3;
        let dst = y * cw * 3;
        part[dst..dst + cw * 3].copy_from_slice(&strip.data[src..src + cw * 3]);
    }
    let resized = resize_area_rgb(&ImgRgb::from_raw(cw, ch, part), CROP_W, CROP_H);
    Some(
        resized
            .data
            .chunks_exact(3)
            .map(|p| {
                (0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32)
                    .round()
                    .clamp(0.0, 255.0) as u8
            })
            .collect(),
    )
}

/// Crop at `FIXED_BOX` when OCR did not provide a set-line box.
pub fn fixed_crop(card_rgb: &ImgRgb) -> Option<Vec<u8>> {
    if card_rgb.w < 2 || card_rgb.h < 2 {
        return None;
    }
    let strip = strip_of(card_rgb);
    let sh = strip.h as f32;
    let sw = strip.w as f32;
    let top = ((FIXED_BOX.0 - STRIP.0) / (STRIP.1 - STRIP.0)) as f32 * sh;
    let bottom = ((FIXED_BOX.1 - STRIP.0) / (STRIP.1 - STRIP.0)) as f32 * sh;
    let left = (FIXED_BOX.2 / STRIP.3) as f32 * sw;
    let right = (FIXED_BOX.3 / STRIP.3) as f32 * sw;
    set_line_crop(&strip, &[[left, top], [right, top], [right, bottom], [left, bottom]])
}

pub fn find_foil_model() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(env_p) = std::env::var("FOIL_NET_PATH") {
        if !env_p.is_empty() {
            candidates.push(PathBuf::from(env_p));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("foil_net.onnx"));
            for anc in dir.ancestors().take(5) {
                candidates.push(anc.join("models/foil_net.onnx"));
                candidates.push(anc.join("foil_net.onnx"));
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        for anc in cwd.ancestors().take(4) {
            candidates.push(anc.join("models/foil_net.onnx"));
            candidates.push(anc.join("src/card_scanner/core/foil_net.onnx"));
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

pub struct FoilMarker {
    session: Mutex<Session>,
}

impl FoilMarker {
    pub fn load(path: &Path) -> Result<Self, String> {
        let session = card_cv::ort_loader::load_session(path, 1)
            .map_err(|e| format!("load foil_net.onnx failed: {e}"))?;
        tracing::info!("Loaded foil marker network from {}", path.display());
        Ok(Self {
            session: Mutex::new(session),
        })
    }

    /// Probability (0..1) that a 32x128 grayscale set-line crop shows a foil star (`★`).
    pub fn probability(&self, crop: &[u8]) -> Result<f64, String> {
        if crop.len() != CROP_W * CROP_H {
            return Err("invalid foil crop dimensions".into());
        }
        let n = crop.len() as f32;
        let vals: Vec<f32> = crop.iter().map(|&v| v as f32 / 255.0).collect();
        let mean = vals.iter().sum::<f32>() / n;
        // ddof=1 matching PyTorch std used in training (`foil_marker.py:178`)
        let var = vals.iter().map(|&v| (v - mean) * (v - mean)).sum::<f32>() / (n - 1.0);
        let denom = var.sqrt() + 1e-3;
        let norm: Vec<f32> = vals.into_iter().map(|v| (v - mean) / denom).collect();

        let tensor = Tensor::from_array(([1usize, 1, CROP_H, CROP_W], norm))
            .map_err(|e| e.to_string())?;
        let mut sess = self.session.lock().unwrap();
        let outputs = sess
            .run(ort::inputs![tensor])
            .map_err(|e| e.to_string())?;
        let (_, logits) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| e.to_string())?;
        if logits.len() < 2 {
            return Err("unexpected foil_net output shape".into());
        }
        let max_l = logits[0].max(logits[1]);
        let e0 = (logits[0] - max_l).exp();
        let e1 = (logits[1] - max_l).exp();
        Ok((e1 / (e0 + e1)) as f64)
    }
}
