use crate::geom::Point;
use crate::img::{warp_window_replicate, ImgRgb};
use crate::ort_loader;
use ort::session::Session;
use ort::value::Tensor;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const WINDOW_W: usize = 192;
const WINDOW_H: usize = 320;
const STRIDE: usize = 4;
const ZOOM_OUT: f64 = 1.45;
const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const STD: [f32; 3] = [0.229, 0.224, 0.225];

/// Below this the network is sure there is no card in the picture
pub const STAGE1_SKIP_REFINE: f32 = 0.02;
const RETRY_SCORE: f32 = 0.5;

pub struct CornerNet {
    session: Mutex<Session>,
    refine: usize,
    xs: [f32; WINDOW_W / STRIDE],
    ys: [f32; WINDOW_H / STRIDE],
}

impl CornerNet {
    pub fn load(setting: &str, top_dir: &Path) -> Option<Self> {
        let s = setting.trim().to_lowercase();
        if matches!(s.as_str(), "off" | "false" | "0" | "no") {
            return None;
        }
        let path = Self::find_model(top_dir)?;
        match ort_loader::load_session(&path, 1) {
            Ok(session) => {
                let mut xs = [0.0f32; WINDOW_W / STRIDE];
                let mut ys = [0.0f32; WINDOW_H / STRIDE];
                for (i, v) in xs.iter_mut().enumerate() {
                    *v = (i as f32 + 0.5) * STRIDE as f32;
                }
                for (i, v) in ys.iter_mut().enumerate() {
                    *v = (i as f32 + 0.5) * STRIDE as f32;
                }
                tracing::info!("Loaded CornerNet from {}", path.display());
                Some(Self {
                    session: Mutex::new(session),
                    refine: 1,
                    xs,
                    ys,
                })
            }
            Err(e) => {
                tracing::warn!("CornerNet could not be loaded ({e}) - using outline detector alone");
                None
            }
        }
    }

    fn find_model(top_dir: &Path) -> Option<PathBuf> {
        let mut candidates = Vec::new();
        if let Ok(env_p) = std::env::var("CORNER_NET_PATH") {
            if !env_p.is_empty() {
                candidates.push(PathBuf::from(env_p));
            }
        }
        candidates.push(top_dir.join("models/corner_net.onnx"));
        candidates.push(top_dir.join("corner_net.onnx"));
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                candidates.push(dir.join("corner_net.onnx"));
                for anc in dir.ancestors().take(5) {
                    candidates.push(anc.join("models/corner_net.onnx"));
                }
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            for anc in cwd.ancestors().take(4) {
                candidates.push(anc.join("models/corner_net.onnx"));
            }
        }
        candidates.into_iter().find(|p| p.is_file())
    }

    fn run_window(&self, win: &ImgRgb) -> Option<([Point; 4], f32)> {
        let plane = WINDOW_W * WINDOW_H;
        let mut blob = vec![0.0f32; 3 * plane];
        for idx in 0..plane {
            let off = idx * 3;
            blob[idx] = (win.data[off] as f32 / 255.0 - MEAN[0]) / STD[0];
            blob[plane + idx] = (win.data[off + 1] as f32 / 255.0 - MEAN[1]) / STD[1];
            blob[2 * plane + idx] = (win.data[off + 2] as f32 / 255.0 - MEAN[2]) / STD[2];
        }
        let tensor = Tensor::from_array(([1usize, 3, WINDOW_H, WINDOW_W], blob)).ok()?;
        let mut session = self.session.lock().ok()?;
        let outputs = session.run(ort::inputs![tensor]).ok()?;

        let mut maps_data: Option<Vec<f32>> = None;
        let mut presence: Option<f32> = None;
        for (_, val) in outputs.iter() {
            if let Ok((shape, data)) = val.try_extract_tensor::<f32>() {
                if shape.len() == 4 {
                    maps_data = Some(data.to_vec());
                } else if shape.len() == 2 && !data.is_empty() {
                    presence = Some(data[0]);
                }
            }
        }
        let maps = maps_data?;
        let pres = presence?;

        let mh = WINDOW_H / STRIDE;
        let mw = WINDOW_W / STRIDE;
        let cell_count = mh * mw;
        let mut corners = [Point::new(0.0, 0.0); 4];
        let mut min_peak_mass = 1.0f64;

        for c in 0..4 {
            let slice = &maps[c * cell_count..(c + 1) * cell_count];
            let mut max_v = f32::NEG_INFINITY;
            let mut peak_x = 0usize;
            let mut peak_y = 0usize;
            for y in 0..mh {
                let row = y * mw;
                for x in 0..mw {
                    let v = slice[row + x];
                    if v > max_v {
                        max_v = v;
                        peak_x = x;
                        peak_y = y;
                    }
                }
            }
            // Global spatial soft-argmax (matches how corner_net.onnx's DSNT head was trained)
            // plus a local 9x9 peak-mass check to catch occluded/diffuse hallucinated corners.
            let y0 = peak_y.saturating_sub(4);
            let y1 = (peak_y + 4).min(mh - 1);
            let x0 = peak_x.saturating_sub(4);
            let x1 = (peak_x + 4).min(mw - 1);
            let mut total_sum = 0.0f64;
            let mut local_sum = 0.0f64;
            let mut ex = 0.0f64;
            let mut ey = 0.0f64;
            for y in 0..mh {
                let row = y * mw;
                let yc = self.ys[y] as f64;
                let in_y = y >= y0 && y <= y1;
                for x in 0..mw {
                    let p = ((slice[row + x] - max_v) as f64).exp();
                    total_sum += p;
                    ex += p * self.xs[x] as f64;
                    ey += p * yc;
                    if in_y && x >= x0 && x <= x1 {
                        local_sum += p;
                    }
                }
            }
            if total_sum > 0.0 {
                corners[c] = Point::new((ex / total_sum) as f32, (ey / total_sum) as f32);
                min_peak_mass = min_peak_mass.min(local_sum / total_sum);
            }
        }
        let mut score = (1.0 / (1.0 + (-pres.clamp(-60.0, 60.0)).exp())) as f32;
        // If any individual corner heatmap is diffuse (occluded/hallucinated), damp global score
        if min_peak_mass < 0.10 {
            score *= (min_peak_mass / 0.10) as f32;
        }
        Some((corners, score))
    }

    fn read_window_checked(&self, rgb: &ImgRgb, cx: f64, cy: f64, height: f64) -> Option<([Point; 4], f32, bool)> {
        let (win, scale, tx, ty) = warp_window_replicate(rgb, cx, cy, height, WINDOW_W, WINDOW_H);
        let (win_corners, score) = self.run_window(&win)?;
        let near_border = win_corners.iter().any(|p| {
            p.x <= 2.0 || p.x >= (WINDOW_W as f32 - 2.0) || p.y <= 2.0 || p.y >= (WINDOW_H as f32 - 2.0)
        });
        let inv = 1.0 / scale;
        let mut out = [Point::new(0.0, 0.0); 4];
        for (i, p) in win_corners.iter().enumerate() {
            out[i] = Point::new(((p.x as f64 - tx) * inv) as f32, ((p.y as f64 - ty) * inv) as f32);
        }
        Some((out, score, near_border))
    }

    fn read_window(&self, rgb: &ImgRgb, cx: f64, cy: f64, height: f64) -> Option<([Point; 4], f32)> {
        let (out, score, _) = self.read_window_checked(rgb, cx, cy, height)?;
        Some((out, score))
    }

    fn refine_window_checked(&self, rgb: &ImgRgb, quad: &[Point; 4]) -> Option<([Point; 4], f32, bool)> {
        let min_x = quad.iter().map(|p| p.x as f64).fold(f64::INFINITY, f64::min);
        let max_x = quad.iter().map(|p| p.x as f64).fold(f64::NEG_INFINITY, f64::max);
        let min_y = quad.iter().map(|p| p.y as f64).fold(f64::INFINITY, f64::min);
        let max_y = quad.iter().map(|p| p.y as f64).fold(f64::NEG_INFINITY, f64::max);
        let card_h = (max_y - min_y).max((max_x - min_x) * WINDOW_H as f64 / WINDOW_W as f64 * 0.6);
        if !card_h.is_finite() || card_h < 8.0 {
            return None;
        }
        let cx = (min_x + max_x) / 2.0;
        let cy = (min_y + max_y) / 2.0;
        if !cx.is_finite() || !cy.is_finite() {
            return None;
        }
        self.read_window_checked(rgb, cx, cy, card_h * ZOOM_OUT)
    }

    fn refine_window(&self, rgb: &ImgRgb, quad: &[Point; 4]) -> Option<([Point; 4], f32)> {
        let (out, score, _) = self.refine_window_checked(rgb, quad)?;
        Some((out, score))
    }

    pub fn refine_corners(&self, rgb: &ImgRgb, corners: [Point; 4]) -> ([Point; 4], f32) {
        self.refine_window(rgb, &corners).unwrap_or((corners, 0.0))
    }

    pub fn find(&self, rgb: &ImgRgb, previous: Option<[Point; 4]>) -> Option<([Point; 4], f32)> {
        if let Some(prev) = previous {
            let mut quad = prev;
            let mut score = 0.0f32;
            let mut valid = true;
            let mut near_border = false;
            for _ in 0..self.refine.max(1) {
                if let Some((refined, again, nb)) = self.refine_window_checked(rgb, &quad) {
                    quad = refined;
                    score = again;
                    near_border = nb;
                } else {
                    valid = false;
                    break;
                }
            }
            // Fall through to full-frame search if the tracked card hit the refine window border
            if valid && !near_border && score >= RETRY_SCORE {
                return Some((quad, score));
            }
        }

        let h = rgb.h as f64;
        let w = rgb.w as f64;
        let win_h = h.max(w * WINDOW_H as f64 / WINDOW_W as f64);
        let (mut quad, mut score) = self.read_window(rgb, w / 2.0, h / 2.0, win_h)?;
        if score < STAGE1_SKIP_REFINE {
            return Some((quad, score));
        }
        for _ in 0..self.refine {
            if let Some((refined, again)) = self.refine_window(rgb, &quad) {
                quad = refined;
                score = score.max(again);
            } else {
                break;
            }
        }
        Some((quad, score))
    }
}
