//! Fine-tuned MobileNetV3-Large spatial embedding index (`ft_emb_i8_v1`) + ONNX embedder (`ft_net.onnx`).
//!
//! Used as a fast second-opinion / fallback lookup when `phash_rgb_v1` is unsure (glare, foils,
//! alt-arts, or tight leads). Zero latency overhead on the ~98% fast path where pHash already wins.
//!
//! Storage layout in `data/image_index/`:
//!   - `ft_manifest.json` (descriptor, count, dim, scale, generation, filenames, SHA-256 digests)
//!   - `ft_ids-<gen>.txt` (newline-separated printing UUIDs)
//!   - `ft_vecs-<gen>.bin` (`count * 128` signed `i8` bytes, quantized from L2-normalized fp32 via `* 250.0`)

use crate::reading::image_index::{prepare, rotate_180, ImageMatch};
use card_cv::img::ImgRgb;
use card_cv::ort_loader;
use ort::session::Session;
use ort::value::Tensor;
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

pub const DESCRIPTOR: &str = "ft_emb_i8_v1";
pub const MANIFEST_NAME: &str = "ft_manifest.json";
pub const FT_DIM: usize = 128;
pub const QUANT_SCALE: f32 = 250.0;
const CARD_W: usize = 224;
const CARD_H: usize = 312;

#[derive(Debug, Clone)]
pub struct FtSearch {
    pub matches: Vec<ImageMatch>,
    pub rotated: bool,
    pub orientation_sure: bool,
}

const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const STD: [f32; 3] = [0.229, 0.224, 0.225];
/// Upright cosine similarity below which we also try the 180-degree rotated card.
const ORIENTATION_TRY_180_BELOW: f64 = 0.72;
/// Lead margin between upright and 180-degree top-1 to treat orientation as sure.
const ORIENTATION_SURE_GAP: f64 = 0.08;

/// Quantize an L2-normalized 128-d embedding into `i8` (`scale = 250.0`, zero clipping for `|v| <= 0.508`).
pub fn quantize_embedding(vec: &[f32; FT_DIM]) -> [i8; FT_DIM] {
    let mut out = [0i8; FT_DIM];
    for (o, &v) in out.iter_mut().zip(vec.iter()) {
        *o = (v * QUANT_SCALE).round().clamp(-127.0, 127.0) as i8;
    }
    out
}

pub fn find_ft_model() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(env_p) = std::env::var("FT_NET_PATH") {
        if !env_p.is_empty() {
            candidates.push(PathBuf::from(env_p));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("ft_net.onnx"));
            for anc in dir.ancestors().take(5) {
                candidates.push(anc.join("models/ft_net.onnx"));
                candidates.push(anc.join("ft_net.onnx"));
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        for anc in cwd.ancestors().take(4) {
            candidates.push(anc.join("models/ft_net.onnx"));
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

pub struct FtEmbedder {
    session: Mutex<Session>,
}

impl FtEmbedder {
    pub fn load(model_path: &Path) -> Result<Self, String> {
        let session = ort_loader::load_session(model_path, 2)
            .map_err(|e| format!("load ft_net.onnx failed: {e}"))?;
        Ok(Self {
            session: Mutex::new(session),
        })
    }

    /// Compute the L2-normalized 128-d embedding for a flat card RGB image.
    /// Preprocessing matches `embed.py` 1:1 (`image_index::prepare` -> ImageNet normalize).
    pub fn embed(&self, card_rgb: &ImgRgb) -> Result<[f32; FT_DIM], String> {
        let prepped = prepare(card_rgb);
        let plane = CARD_W * CARD_H;
        let mut blob = vec![0.0f32; 3 * plane];
        for idx in 0..plane {
            let off = idx * 3;
            blob[idx] = (prepped.data[off] as f32 / 255.0 - MEAN[0]) / STD[0];
            blob[plane + idx] = (prepped.data[off + 1] as f32 / 255.0 - MEAN[1]) / STD[1];
            blob[2 * plane + idx] = (prepped.data[off + 2] as f32 / 255.0 - MEAN[2]) / STD[2];
        }
        let tensor = Tensor::from_array(([1usize, 3, CARD_H, CARD_W], blob))
            .map_err(|e| format!("ft tensor: {e}"))?;
        let mut sess = self.session.lock().map_err(|_| "ft mutex poisoned")?;
        let outputs = sess
            .run(ort::inputs![tensor])
            .map_err(|e| format!("ft run: {e}"))?;
        let (_, data) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("ft extract: {e}"))?;
        if data.len() < FT_DIM {
            return Err(format!("unexpected ft_net output len: {}", data.len()));
        }
        let mut out = [0.0f32; FT_DIM];
        let mut norm_sq = 0.0f64;
        for i in 0..FT_DIM {
            let v = data[i];
            out[i] = v;
            norm_sq += (v as f64) * (v as f64);
        }
        let inv = (norm_sq.sqrt().max(1e-12)) as f32;
        for v in &mut out {
            *v /= inv;
        }
        Ok(out)
    }
}

#[derive(Debug, Deserialize)]
struct FtManifest {
    descriptor: String,
    count: usize,
    #[serde(default = "default_dim")]
    dim: usize,
    #[serde(default = "default_scale")]
    scale: f32,
    #[serde(default)]
    built: String,
    ids: String,
    vectors: String,
    #[serde(default)]
    ids_sha256: String,
    #[serde(default)]
    vectors_sha256: String,
}

fn default_dim() -> usize {
    FT_DIM
}
fn default_scale() -> f32 {
    QUANT_SCALE
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    format!("{:x}", h.finalize())
}

fn verify_and_read(dir: &Path, filename: &str, expected_sha: &str) -> Option<Vec<u8>> {
    if filename.contains('/') || filename.contains('\\') || filename.contains("..") {
        return None;
    }
    let raw = std::fs::read(dir.join(filename)).ok()?;
    if !expected_sha.is_empty() && sha256_hex(&raw) != expected_sha {
        tracing::warn!("SHA-256 mismatch on ft index file {}", filename);
        return None;
    }
    Some(raw)
}

pub struct FtIndex {
    pub built: String,
    pub ids: Vec<String>,
    id_to_row: HashMap<String, usize>,
    /// Flat row-major `count * FT_DIM` quantized `i8` vectors.
    vecs: Vec<i8>,
    inv_scale: f32,
}

impl FtIndex {
    pub fn load(index_dir: &Path) -> Option<Self> {
        let raw_manifest = std::fs::read_to_string(index_dir.join(MANIFEST_NAME)).ok()?;
        let manifest: FtManifest = serde_json::from_str(&raw_manifest).ok()?;
        if manifest.descriptor != DESCRIPTOR || manifest.dim != FT_DIM || manifest.scale <= 0.0 {
            tracing::warn!(
                "Ignoring incompatible ft index manifest (descriptor={}, dim={})",
                manifest.descriptor,
                manifest.dim
            );
            return None;
        }
        let ids_bytes = verify_and_read(index_dir, &manifest.ids, &manifest.ids_sha256)?;
        let vec_bytes = verify_and_read(index_dir, &manifest.vectors, &manifest.vectors_sha256)?;
        let ids: Vec<String> = String::from_utf8(ids_bytes)
            .ok()?
            .lines()
            .filter(|l| !l.is_empty())
            .map(|l| l.to_string())
            .collect();
        if ids.len() != manifest.count || vec_bytes.len() != manifest.count * FT_DIM {
            tracing::warn!(
                "ft index size mismatch: count={}, ids={}, vec_bytes={}",
                manifest.count,
                ids.len(),
                vec_bytes.len()
            );
            return None;
        }
        let vecs: Vec<i8> = vec_bytes.into_iter().map(|b| b as i8).collect();
        let mut id_to_row = HashMap::with_capacity(ids.len());
        for (i, id) in ids.iter().enumerate() {
            id_to_row.insert(id.clone(), i);
        }
        Some(Self {
            built: manifest.built,
            ids,
            id_to_row,
            vecs,
            inv_scale: 1.0 / manifest.scale,
        })
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub fn export_entries(&self) -> Vec<(String, [i8; FT_DIM])> {
        let mut out = Vec::with_capacity(self.ids.len());
        for (i, id) in self.ids.iter().enumerate() {
            let mut row = [0i8; FT_DIM];
            row.copy_from_slice(&self.vecs[i * FT_DIM..(i + 1) * FT_DIM]);
            out.push((id.clone(), row));
        }
        out
    }

    /// Cosine similarity between an L2-normalized query embedding and a specific printing ID.
    pub fn similarity_for(&self, card_id: &str, query: &[f32; FT_DIM]) -> Option<f64> {
        let &row_idx = self.id_to_row.get(card_id)?;
        let row = &self.vecs[row_idx * FT_DIM..(row_idx + 1) * FT_DIM];
        let mut dot = 0.0f32;
        for j in 0..FT_DIM {
            dot += query[j] * (row[j] as f32);
        }
        Some((dot * self.inv_scale).clamp(-1.0, 1.0) as f64)
    }

    /// Exact brute-force cosine search returning the top `k` nearest printings.
    pub fn search(&self, query: &[f32; FT_DIM], k: usize) -> Vec<ImageMatch> {
        if self.ids.is_empty() || k == 0 {
            return Vec::new();
        }
        let mut q_scaled = [0.0f32; FT_DIM];
        for j in 0..FT_DIM {
            q_scaled[j] = query[j] * self.inv_scale;
        }
        let keep = k.min(self.ids.len());
        let mut top: Vec<(f32, usize)> = Vec::with_capacity(keep + 1);
        let mut cutoff = f32::NEG_INFINITY;

        for (i, chunk) in self.vecs.chunks_exact(FT_DIM).enumerate() {
            let mut dot = 0.0f32;
            for j in 0..FT_DIM {
                dot += q_scaled[j] * (chunk[j] as f32);
            }
            if top.len() < keep || dot > cutoff {
                let pos = top.partition_point(|&(s, _)| s > dot);
                top.insert(pos, (dot, i));
                if top.len() > keep {
                    top.pop();
                }
                if top.len() == keep {
                    cutoff = top[keep - 1].0;
                }
            }
        }

        top.into_iter()
            .map(|(sim, i)| ImageMatch {
                id: self.ids[i].clone(),
                similarity: (sim.clamp(-1.0, 1.0)) as f64,
                distance: 0,
            })
            .collect()
    }

    /// Search upright (and 180-deg rotated if upright is uncertain and `!upright_only`).
    /// Returns `(FtSearch, winning_query_embedding)`.
    pub fn search_oriented(
        &self,
        embedder: &FtEmbedder,
        card_rgb: &ImgRgb,
        top_k: usize,
        upright_only: bool,
    ) -> Result<(FtSearch, [f32; FT_DIM]), String> {
        let q_up = embedder.embed(card_rgb)?;
        let m_up = self.search(&q_up, top_k);
        let up_sim = m_up.first().map(|m| m.similarity).unwrap_or(0.0);

        if upright_only || up_sim >= ORIENTATION_TRY_180_BELOW {
            return Ok((
                FtSearch {
                    matches: m_up,
                    rotated: false,
                    orientation_sure: up_sim >= ORIENTATION_TRY_180_BELOW || upright_only,
                },
                q_up,
            ));
        }

        let rot_img = rotate_180(card_rgb);
        let q_rot = embedder.embed(&rot_img)?;
        let m_rot = self.search(&q_rot, top_k);
        let rot_sim = m_rot.first().map(|m| m.similarity).unwrap_or(0.0);

        if rot_sim > up_sim {
            Ok((
                FtSearch {
                    matches: m_rot,
                    rotated: true,
                    orientation_sure: (rot_sim - up_sim) >= ORIENTATION_SURE_GAP,
                },
                q_rot,
            ))
        } else {
            Ok((
                FtSearch {
                    matches: m_up,
                    rotated: false,
                    orientation_sure: (up_sim - rot_sim) >= ORIENTATION_SURE_GAP,
                },
                q_up,
            ))
        }
    }
}

fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension(format!("tmp-{}", uuid::Uuid::new_v4().simple()));
    std::fs::write(&tmp, bytes).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("rename {} -> {}: {e}", tmp.display(), path.display())
    })
}

fn cleanup_old_ft_files(index_dir: &Path, keep_ids: &str, keep_vecs: &str) {
    let Ok(rd) = std::fs::read_dir(index_dir) else {
        return;
    };
    for ent in rd.flatten() {
        let name = ent.file_name().to_string_lossy().to_string();
        if (name.starts_with("ft_ids-") && name.ends_with(".txt") && name != keep_ids)
            || (name.starts_with("ft_vecs-") && name.ends_with(".bin") && name != keep_vecs)
        {
            let _ = std::fs::remove_file(ent.path());
        }
    }
}

/// Write a new atomic generation of `ft_manifest.json` + `ft_ids-<gen>.txt` + `ft_vecs-<gen>.bin`.
pub fn write_ft_index_generation(
    index_dir: &Path,
    entries: &[(String, [i8; FT_DIM])],
) -> Result<(), String> {
    std::fs::create_dir_all(index_dir)
        .map_err(|e| format!("create {}: {e}", index_dir.display()))?;
    let now_s = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let gen = format!("{now_s}-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let built = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();

    let ids_name = format!("ft_ids-{gen}.txt");
    let vecs_name = format!("ft_vecs-{gen}.bin");

    let mut ids_buf = String::with_capacity(entries.len() * 37);
    let mut vecs_buf = Vec::with_capacity(entries.len() * FT_DIM);
    for (id, row) in entries {
        ids_buf.push_str(id);
        ids_buf.push('\n');
        for &b in row {
            vecs_buf.push(b as u8);
        }
    }

    let ids_sha = sha256_hex(ids_buf.as_bytes());
    let vecs_sha = sha256_hex(&vecs_buf);

    atomic_write_bytes(&index_dir.join(&ids_name), ids_buf.as_bytes())?;
    atomic_write_bytes(&index_dir.join(&vecs_name), &vecs_buf)?;

    let manifest = json!({
        "descriptor": DESCRIPTOR,
        "count": entries.len(),
        "dim": FT_DIM,
        "scale": QUANT_SCALE,
        "built": built,
        "generation": gen,
        "ids": ids_name,
        "vectors": vecs_name,
        "ids_sha256": ids_sha,
        "vectors_sha256": vecs_sha,
    });
    let mbytes = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
    atomic_write_bytes(&index_dir.join(MANIFEST_NAME), &mbytes)?;
    cleanup_old_ft_files(index_dir, &ids_name, &vecs_name);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_write_load_and_cosine_search() {
        let tmp = std::env::temp_dir().join(format!("ft_idx_test_{}", uuid::Uuid::new_v4().simple()));
        let mut v1 = [0.0f32; FT_DIM];
        let mut v2 = [0.0f32; FT_DIM];
        let mut v3 = [0.0f32; FT_DIM];
        for i in 0..FT_DIM {
            v1[i] = if i < 64 { 0.125 } else { 0.0 };
            v2[i] = if i >= 64 { 0.125 } else { 0.0 };
            v3[i] = if i % 2 == 0 { 0.125 } else { 0.0 };
        }
        let entries = vec![
            ("card-a".to_string(), quantize_embedding(&v1)),
            ("card-b".to_string(), quantize_embedding(&v2)),
            ("card-c".to_string(), quantize_embedding(&v3)),
        ];
        write_ft_index_generation(&tmp, &entries).expect("write ft index");
        let idx = FtIndex::load(&tmp).expect("load ft index");
        assert_eq!(idx.len(), 3);

        let hits = idx.search(&v1, 3);
        assert_eq!(hits[0].id, "card-a");
        assert!(hits[0].similarity > 0.99, "got {}", hits[0].similarity);
        assert_eq!(hits[1].id, "card-c");
        assert!((hits[1].similarity - 0.5).abs() < 0.05, "got {}", hits[1].similarity);
        assert_eq!(hits[2].id, "card-b");
        assert!(hits[2].similarity.abs() < 0.01);

        let sim = idx.similarity_for("card-a", &v1).unwrap();
        assert!(sim > 0.99);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
