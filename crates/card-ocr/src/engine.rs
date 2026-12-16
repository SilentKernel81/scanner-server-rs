use card_cv::geom::{
    box_score_fast, clipper_offset_round, find_component_boundaries, mini_box, order_clockwise,
    polygon_area, polygon_perimeter, reading_order, Point,
};
use card_cv::img::{resize_bilinear_rgb, warp_perspective_cubic_replicate, ImgRgb};
use card_cv::ort_loader;
use ort::session::Session;
use ort::value::Tensor;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use thiserror::Error;

const EXPECTED_BUNDLE_ID: &str = "ppocrv6-small-native-20260719.1";

#[derive(Debug, Error)]
pub enum OcrError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON parse error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("config mismatch: {0}")]
    Config(String),
    #[error("ONNX Runtime error: {0}")]
    Ort(String),
    #[error("image decode error: {0}")]
    Image(String),
}

#[derive(Debug, Clone, Serialize)]
pub struct OcrLine {
    pub text: String,
    pub confidence: f32,
    #[serde(rename = "box")]
    pub bbox: [[f32; 2]; 4],
}

#[derive(Debug, Deserialize)]
struct NormalizedConfig {
    #[serde(rename = "bundleId")]
    bundle_id: String,
    detection: DetConfig,
    geometry: GeomConfig,
    recognition: RecConfig,
    #[serde(rename = "runtimeDefaults")]
    runtime_defaults: RuntimeDefaults,
}

#[derive(Debug, Deserialize)]
struct DetConfig {
    normalize: NormConfig,
    postprocess: PostConfig,
}

#[derive(Debug, Deserialize)]
struct NormConfig {
    mean: [f32; 3],
    std: [f32; 3],
    scale: f32,
    #[serde(rename = "paddingValue", default)]
    padding_value: f32,
}

#[derive(Debug, Deserialize)]
struct PostConfig {
    threshold: f32,
    #[serde(rename = "boxThreshold")]
    box_threshold: f32,
    #[serde(rename = "unclipRatio")]
    unclip_ratio: f64,
    #[serde(rename = "minimumBoxSide")]
    minimum_box_side: f32,
    #[serde(rename = "maxCandidates")]
    max_candidates: usize,
}

#[derive(Debug, Deserialize)]
struct GeomConfig {
    #[serde(rename = "rowBandPixels")]
    row_band_pixels: f32,
    #[serde(rename = "tallLineRatio")]
    tall_line_ratio: f32,
}

#[derive(Debug, Deserialize)]
struct RecConfig {
    input: RecInputConfig,
    normalize: NormConfig,
    decode: DecodeConfig,
    #[serde(rename = "defaultScoreThreshold")]
    default_score_threshold: f32,
}

#[derive(Debug, Deserialize)]
struct RecInputConfig {
    shape: [usize; 3],
    #[serde(rename = "minimumTensorWidth")]
    minimum_tensor_width: usize,
    #[serde(rename = "maximumTensorWidth")]
    maximum_tensor_width: usize,
}

#[derive(Debug, Deserialize)]
struct DecodeConfig {
    #[serde(rename = "dictionaryPath")]
    dictionary_path: String,
    #[serde(rename = "dictionaryEntries")]
    dictionary_entries: usize,
}

#[derive(Debug, Deserialize)]
struct RuntimeDefaults {
    detection: RuntimeDetDefaults,
}

#[derive(Debug, Deserialize)]
struct RuntimeDetDefaults {
    #[serde(rename = "maxSide")]
    max_side: usize,
    #[serde(rename = "minimumShortSide")]
    minimum_short_side: usize,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum DictFile {
    Obj { characters: Vec<String> },
    List(Vec<String>),
}

pub fn find_bundle(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = explicit {
        if p.join("normalized-config.json").is_file() {
            return Some(p.to_path_buf());
        }
        return None;
    }
    let mut candidates = Vec::new();
    if let Ok(env_dir) = std::env::var("CARD_OCR_BUNDLE") {
        if !env_dir.is_empty() {
            candidates.push(PathBuf::from(env_dir));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("ocr_models"));
            candidates.push(dir.join("bundle"));
            for ancestor in dir.ancestors().take(5) {
                candidates.push(ancestor.join("models/runtime/ocr_models"));
                candidates.push(ancestor.join("ocr_models"));
                candidates.push(ancestor.join("data/ocr_models"));
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        for ancestor in cwd.ancestors().take(4) {
            candidates.push(ancestor.join("models/runtime/ocr_models"));
            candidates.push(ancestor.join("ocr_models"));
            candidates.push(ancestor.join("data/ocr_models"));
        }
    }
    candidates
        .into_iter()
        .find(|p| p.join("normalized-config.json").is_file())
}

pub struct PpOcrEngine {
    cfg: NormalizedConfig,
    dictionary: Vec<String>,
    det: Session,
    rec: Session,
    pub provider: String,
}

impl PpOcrEngine {
    pub fn load(bundle: &Path, intra_threads: usize, requested_provider: &str) -> Result<Self, OcrError> {
        let cfg_text = std::fs::read_to_string(bundle.join("normalized-config.json"))?;
        let cfg: NormalizedConfig = serde_json::from_str(&cfg_text)?;
        if cfg.bundle_id != EXPECTED_BUNDLE_ID {
            return Err(OcrError::Config(format!(
                "unexpected bundleId {} (expected {EXPECTED_BUNDLE_ID})",
                cfg.bundle_id
            )));
        }
        let dict_text = std::fs::read_to_string(bundle.join(&cfg.recognition.decode.dictionary_path))?;
        let dictionary = match serde_json::from_str::<DictFile>(&dict_text)? {
            DictFile::Obj { characters } => characters,
            DictFile::List(list) => list,
        };
        if dictionary.len() != cfg.recognition.decode.dictionary_entries {
            return Err(OcrError::Config(format!(
                "dictionary length {} != expected {}",
                dictionary.len(),
                cfg.recognition.decode.dictionary_entries
            )));
        }

        let (det, det_prov) = ort_loader::load_session_with_provider(
            &bundle.join("det/inference.onnx"),
            intra_threads,
            requested_provider,
        )
        .map_err(|e| OcrError::Ort(e.to_string()))?;
        let (rec, rec_prov) = ort_loader::load_session_with_provider(
            &bundle.join("rec/inference.onnx"),
            intra_threads,
            det_prov,
        )
        .map_err(|e| OcrError::Ort(e.to_string()))?;

        let provider = if det_prov == "webgpu" && rec_prov == "webgpu" {
            "webgpu".to_string()
        } else {
            "cpu".to_string()
        };

        Ok(Self {
            cfg,
            dictionary,
            det,
            rec,
            provider,
        })
    }

    fn detection_size(&self, h: usize, w: usize) -> (usize, usize) {
        let max_side = self.cfg.runtime_defaults.detection.max_side as f64;
        let min_short = self.cfg.runtime_defaults.detection.minimum_short_side;
        let ratio = (max_side / (h.max(w) as f64)).min(1.0);
        let side = |n: usize| -> usize {
            let scaled = (n as f64 * ratio / 32.0).ceil() as usize * 32;
            scaled.max(min_short)
        };
        (side(h), side(w))
    }

    fn detect(&mut self, rgb: &ImgRgb) -> Result<Vec<[Point; 4]>, OcrError> {
        let (rows, cols) = self.detection_size(rgb.h, rgb.w);
        let resized = resize_bilinear_rgb(rgb, cols, rows);

        // NCHW float32 in BGR order
        let plane = rows * cols;
        let mut input = vec![0.0f32; 3 * plane];
        let mean = self.cfg.detection.normalize.mean;
        let std = self.cfg.detection.normalize.std;
        let scale = self.cfg.detection.normalize.scale;

        for idx in 0..plane {
            let off = idx * 3;
            let r = resized.data[off] as f32;
            let g = resized.data[off + 1] as f32;
            let b = resized.data[off + 2] as f32;
            input[idx] = (b * scale - mean[0]) / std[0];
            input[plane + idx] = (g * scale - mean[1]) / std[1];
            input[2 * plane + idx] = (r * scale - mean[2]) / std[2];
        }

        let tensor = Tensor::from_array(([1usize, 3, rows, cols], input))
            .map_err(|e| OcrError::Ort(e.to_string()))?;
        let outputs = self
            .det
            .run(ort::inputs![tensor])
            .map_err(|e| OcrError::Ort(e.to_string()))?;
        let (_, prob) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| OcrError::Ort(e.to_string()))?;

        let post = &self.cfg.detection.postprocess;
        let bitmap: Vec<u8> = prob
            .iter()
            .map(|&v| if v > post.threshold { 1 } else { 0 })
            .collect();
        let contours = find_component_boundaries(&bitmap, cols, rows);

        let ratio_x = rgb.w as f32 / cols as f32;
        let ratio_y = rgb.h as f32 / rows as f32;
        let mut quads = Vec::new();

        for contour in contours.into_iter().take(post.max_candidates) {
            let pts_f: Vec<(f32, f32)> = contour.iter().map(|&(x, y)| (x as f32, y as f32)).collect();
            let (box4, short) = mini_box(&pts_f);
            if short < post.minimum_box_side {
                continue;
            }
            if box_score_fast(prob, cols, rows, &box4) < post.box_threshold {
                continue;
            }
            let area = polygon_area(&box4);
            let perimeter = polygon_perimeter(&box4);
            let distance = if perimeter > 0.0 {
                area * post.unclip_ratio / perimeter
            } else {
                0.0
            };
            let grown_i = clipper_offset_round(&box4, distance);
            let grown_f: Vec<(f32, f32)> = grown_i.iter().map(|&(x, y)| (x as f32, y as f32)).collect();
            let (grown_box, grown_short) = mini_box(&grown_f);
            if grown_short < post.minimum_box_side + 2.0 {
                continue;
            }

            let mut scaled = [Point::new(0.0, 0.0); 4];
            for (i, p) in grown_box.iter().enumerate() {
                scaled[i] = Point::new(
                    (p.x * ratio_x).round().clamp(0.0, rgb.w as f32),
                    (p.y * ratio_y).round().clamp(0.0, rgb.h as f32),
                );
            }
            quads.push(order_clockwise(scaled));
        }

        Ok(reading_order(quads, self.cfg.geometry.row_band_pixels))
    }

    fn tensor_width(&self, crop_h: usize, crop_w: usize) -> (usize, usize) {
        let rec_h = self.cfg.recognition.input.shape[1] as f64;
        let min_w = self.cfg.recognition.input.minimum_tensor_width as f64;
        let max_w = self.cfg.recognition.input.maximum_tensor_width;
        let ratio = crop_w as f64 / crop_h.max(1) as f64;
        let tensor = ((rec_h * (min_w / rec_h).max(ratio)) as usize).min(max_w);
        let content = ((rec_h * ratio).ceil() as usize).min(tensor).max(1);
        (tensor, content)
    }

    fn decode_ctc_slice(dictionary: &[String], probs: &[f32], steps: usize, classes: usize) -> (String, f32) {
        let mut text = String::new();
        let mut conf_sum = 0.0f64;
        let mut kept = 0usize;
        let mut previous: isize = -1;

        for s in 0..steps {
            let row = &probs[s * classes..(s + 1) * classes];
            let mut best_i = 0usize;
            let mut best_v = f32::NEG_INFINITY;
            for (ci, &v) in row.iter().enumerate() {
                if v > best_v {
                    best_v = v;
                    best_i = ci;
                }
            }
            if best_i != 0 && best_i as isize != previous {
                if let Some(ch) = dictionary.get(best_i - 1) {
                    text.push_str(ch);
                    conf_sum += best_v as f64;
                    kept += 1;
                }
            }
            previous = best_i as isize;
        }
        let confidence = if kept > 0 {
            (conf_sum / kept as f64) as f32
        } else {
            0.0
        };
        (text, confidence)
    }

    fn recognize_quads_batched(
        &mut self,
        rgb: &ImgRgb,
        quads: &[[Point; 4]],
    ) -> Result<Vec<(String, f32)>, OcrError> {
        if quads.is_empty() {
            return Ok(Vec::new());
        }
        let rec_h = self.cfg.recognition.input.shape[1];
        let mean = self.cfg.recognition.normalize.mean;
        let std = self.cfg.recognition.normalize.std;
        let scale = self.cfg.recognition.normalize.scale;
        let pad = self.cfg.recognition.normalize.padding_value;

        let mut prepared: Vec<(usize, ImgRgb, usize)> = Vec::with_capacity(quads.len());
        for (idx, &quad) in quads.iter().enumerate() {
            let width = (quad[0].dist(quad[1]).max(quad[2].dist(quad[3])) as usize).max(1);
            let height = (quad[0].dist(quad[3]).max(quad[1].dist(quad[2])) as usize).max(1);
            let mut crop = warp_perspective_cubic_replicate(rgb, quad, width, height);
            if crop.h as f32 >= crop.w as f32 * self.cfg.geometry.tall_line_ratio {
                crop = crop.rot90_ccw();
            }
            let (tensor_w, content_w) = self.tensor_width(crop.h, crop.w);
            let resized = resize_bilinear_rgb(&crop, content_w, rec_h);
            prepared.push((idx, resized, tensor_w));
        }

        // Group similar widths together to minimize right-padding inside each GPU/CPU batch
        prepared.sort_by_key(|(_, _, tw)| *tw);

        let mut results = vec![(String::new(), 0.0f32); quads.len()];
        let batch_size = if self.provider == "webgpu" { 8 } else { 1 };
        for chunk in prepared.chunks(batch_size) {
            let batch_n = chunk.len();
            let batch_w = chunk.iter().map(|(_, _, tw)| *tw).max().unwrap_or(1);
            let plane = rec_h * batch_w;
            let sample_stride = 3 * plane;
            let mut input = vec![pad; batch_n * sample_stride];

            for (bi, (_, resized, _)) in chunk.iter().enumerate() {
                let base = bi * sample_stride;
                let cw = resized.w.min(batch_w);
                for y in 0..rec_h {
                    let dst_row = base + y * batch_w;
                    for x in 0..cw {
                        let p = resized.pixel(x, y);
                        let idx = dst_row + x;
                        input[idx] = (p[2] as f32 * scale - mean[0]) / std[0];
                        input[plane + idx] = (p[1] as f32 * scale - mean[1]) / std[1];
                        input[2 * plane + idx] = (p[0] as f32 * scale - mean[2]) / std[2];
                    }
                }
            }

            let tensor = Tensor::from_array(([batch_n, 3, rec_h, batch_w], input))
                .map_err(|e| OcrError::Ort(e.to_string()))?;
            let outputs = self
                .rec
                .run(ort::inputs![tensor])
                .map_err(|e| OcrError::Ort(e.to_string()))?;
            let (shape, probs) = outputs[0]
                .try_extract_tensor::<f32>()
                .map_err(|e| OcrError::Ort(e.to_string()))?;
            if shape.len() != 3 || shape[0] as usize != batch_n {
                return Err(OcrError::Ort(format!("unexpected rec output shape: {shape:?}")));
            }
            let steps = shape[1] as usize;
            let classes = shape[2] as usize;
            let out_stride = steps * classes;
            for (bi, (orig_idx, _, _)) in chunk.iter().enumerate() {
                let slice = &probs[bi * out_stride..(bi + 1) * out_stride];
                results[*orig_idx] = Self::decode_ctc_slice(&self.dictionary, slice, steps, classes);
            }
        }
        Ok(results)
    }

    pub fn recognize_encoded(&mut self, bytes: &[u8]) -> Result<Vec<OcrLine>, OcrError> {
        let dyn_img = image::load_from_memory(bytes).map_err(|e| OcrError::Image(e.to_string()))?;
        let rgb_img = dyn_img.to_rgb8();
        let rgb = ImgRgb::from_raw(
            rgb_img.width() as usize,
            rgb_img.height() as usize,
            rgb_img.into_raw(),
        );
        self.read_lines(&rgb)
    }

    pub fn read_lines(&mut self, rgb: &ImgRgb) -> Result<Vec<OcrLine>, OcrError> {
        let quads = self.detect(rgb)?;
        let decoded = self.recognize_quads_batched(rgb, &quads)?;
        let mut lines = Vec::with_capacity(quads.len());
        let min_score = self.cfg.recognition.default_score_threshold;
        for (quad, (text, confidence)) in quads.into_iter().zip(decoded.into_iter()) {
            if !text.is_empty() && confidence >= min_score {
                lines.push(OcrLine {
                    text,
                    confidence,
                    bbox: [
                        [quad[0].x, quad[0].y],
                        [quad[1].x, quad[1].y],
                        [quad[2].x, quad[2].y],
                        [quad[3].x, quad[3].y],
                    ],
                });
            }
        }
        Ok(lines)
    }
}
