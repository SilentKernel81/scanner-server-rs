use card_cv::img::{resize_area_rgb, ImgRgb};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;

pub const DESCRIPTOR: &str = "phash_rgb_v1";
pub const MANIFEST_NAME: &str = "manifest.json";
pub const HASH_BYTES: usize = 96;
pub const HASH_BITS: usize = HASH_BYTES * 8; // 768
const CARD_W: usize = 224;
const CARD_H: usize = 312;
const DCT_N: usize = 64;
const DCT_LOW: usize = 16;

/// Edge crop fractions: (y0, y1, x0, x1) matching `image_index.EDGE`.
const EDGE: (f64, f64, f64, f64) = (0.025, 0.975, 0.035, 0.965);

fn dct_basis() -> &'static [[f32; DCT_N]; DCT_LOW] {
    static BASIS: OnceLock<[[f32; DCT_N]; DCT_LOW]> = OnceLock::new();
    BASIS.get_or_init(|| {
        let mut m = [[0.0f32; DCT_N]; DCT_LOW];
        let n_f = DCT_N as f64;
        for u in 0..DCT_LOW {
            let alpha = if u == 0 {
                (1.0 / n_f).sqrt()
            } else {
                (2.0 / n_f).sqrt()
            };
            for x in 0..DCT_N {
                let angle = std::f64::consts::PI * (2 * x + 1) as f64 * u as f64 / (2.0 * n_f);
                m[u][x] = (alpha * angle.cos()) as f32;
            }
        }
        m
    })
}

/// Exact linear-interpolated percentile matching `np.percentile(u8_plane, p)` in O(N) via histogram.
fn u8_percentile(hist: &[usize; 256], n: usize, p: f64) -> f64 {
    if n == 0 {
        return 0.0;
    }
    let pos = (p / 100.0) * (n - 1) as f64;
    let lo_idx = pos.floor() as usize;
    let hi_idx = pos.ceil() as usize;
    let frac = pos - lo_idx as f64;
    let val_at = |target: usize| -> f64 {
        let mut acc = 0usize;
        for (v, &c) in hist.iter().enumerate() {
            acc += c;
            if acc > target {
                return v as f64;
            }
        }
        255.0
    };
    let v_lo = val_at(lo_idx);
    if hi_idx == lo_idx {
        v_lo
    } else {
        v_lo + frac * (val_at(hi_idx) - v_lo)
    }
}

/// Stretch one RGB channel from its 2nd..98th percentile to 0..255 (matches `image_index.stretch_plane`).
pub fn stretch_plane(plane: &[u8]) -> Vec<u8> {
    let mut hist = [0usize; 256];
    for &v in plane {
        hist[v as usize] += 1;
    }
    let low = u8_percentile(&hist, plane.len(), 2.0);
    let high = u8_percentile(&hist, plane.len(), 98.0);
    let span = (high - low).max(1.0);
    let scale = 255.0 / span;
    plane
        .iter()
        .map(|&v| {
            let s = ((v as f64 - low) * scale).clamp(0.0, 255.0);
            s as u8
        })
        .collect()
}

/// Crop edges (2.5%/3.5%), area-resize to 224x312, and per-channel 2..98% stretch (`image_index.prepare`).
pub fn prepare(rgb: &ImgRgb) -> ImgRgb {
    let h = rgb.h;
    let w = rgb.w;
    let y0 = (h as f64 * EDGE.0) as usize;
    let y1 = ((h as f64 * EDGE.1) as usize).max(y0 + 1).min(h);
    let x0 = (w as f64 * EDGE.2) as usize;
    let x1 = ((w as f64 * EDGE.3) as usize).max(x0 + 1).min(w);
    let cw = x1 - x0;
    let ch = y1 - y0;
    let mut cropped = vec![0u8; cw * ch * 3];
    for y in 0..ch {
        let src_row = ((y0 + y) * w + x0) * 3;
        let dst_row = y * cw * 3;
        cropped[dst_row..dst_row + cw * 3].copy_from_slice(&rgb.data[src_row..src_row + cw * 3]);
    }
    let crop_img = ImgRgb::from_raw(cw, ch, cropped);
    let resized = resize_area_rgb(&crop_img, CARD_W, CARD_H);

    let n = CARD_W * CARD_H;
    let mut planes = [Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n)];
    for px in resized.data.chunks_exact(3) {
        planes[0].push(px[0]);
        planes[1].push(px[1]);
        planes[2].push(px[2]);
    }
    let s0 = stretch_plane(&planes[0]);
    let s1 = stretch_plane(&planes[1]);
    let s2 = stretch_plane(&planes[2]);
    let mut out = vec![0u8; n * 3];
    for i in 0..n {
        out[i * 3] = s0[i];
        out[i * 3 + 1] = s1[i];
        out[i * 3 + 2] = s2[i];
    }
    ImgRgb::from_raw(CARD_W, CARD_H, out)
}

/// Rotate an `ImgRgb` by 180 degrees (`rgb[::-1, ::-1]`).
pub fn rotate_180(rgb: &ImgRgb) -> ImgRgb {
    let n = rgb.w * rgb.h;
    let mut out = vec![0u8; n * 3];
    for i in 0..n {
        let src = (n - 1 - i) * 3;
        let dst = i * 3;
        out[dst] = rgb.data[src];
        out[dst + 1] = rgb.data[src + 1];
        out[dst + 2] = rgb.data[src + 2];
    }
    ImgRgb::from_raw(rgb.w, rgb.h, out)
}

/// Compute the 96-byte `phash_rgb_v1` fingerprint of a flat card RGB image (`image_index.hash_card`).
pub fn hash_card(rgb: &ImgRgb) -> [u8; HASH_BYTES] {
    let prepped = prepare(rgb);
    let small = resize_area_rgb(&prepped, DCT_N, DCT_N);
    let basis = dct_basis();
    let mut digest = [0u8; HASH_BYTES];

    for ch in 0..3 {
        // Horizontal 1D DCT -> tmp[64][16]
        let mut tmp = [[0.0f32; DCT_LOW]; DCT_N];
        for y in 0..DCT_N {
            let row_off = y * DCT_N * 3 + ch;
            for v in 0..DCT_LOW {
                let mut sum = 0.0f32;
                let bv = &basis[v];
                for x in 0..DCT_N {
                    sum += small.data[row_off + x * 3] as f32 * bv[x];
                }
                tmp[y][v] = sum;
            }
        }
        // Vertical 1D DCT -> low[16*16]
        let mut low = [0.0f32; DCT_LOW * DCT_LOW];
        for u in 0..DCT_LOW {
            let bu = &basis[u];
            for v in 0..DCT_LOW {
                let mut sum = 0.0f32;
                for y in 0..DCT_N {
                    sum += bu[y] * tmp[y][v];
                }
                low[u * DCT_LOW + v] = sum;
            }
        }
        // Median of [1..256] (255 elements -> index 127)
        let mut ac = [0.0f32; DCT_LOW * DCT_LOW - 1];
        ac.copy_from_slice(&low[1..]);
        ac.sort_by(|a, b| a.total_cmp(b));
        let median = ac[ac.len() / 2];

        // Pack 256 bits MSB-first into 32 bytes
        let base = ch * 32;
        for byte_idx in 0..32 {
            let mut b = 0u8;
            for bit in 0..8 {
                if low[byte_idx * 8 + bit] > median {
                    b |= 1u8 << (7 - bit);
                }
            }
            digest[base + byte_idx] = b;
        }
    }
    digest
}

#[inline]
pub fn hamming_distance(a: &[u8; HASH_BYTES], b: &[u8; HASH_BYTES]) -> u32 {
    let mut d = 0u32;
    for chunk in 0..12 {
        let off = chunk * 8;
        let wa = u64::from_ne_bytes(a[off..off + 8].try_into().unwrap());
        let wb = u64::from_ne_bytes(b[off..off + 8].try_into().unwrap());
        d += (wa ^ wb).count_ones();
    }
    d
}

#[inline]
pub fn similarity(distance: u32) -> f64 {
    1.0 - 2.0 * (distance as f64) / (HASH_BITS as f64)
}

fn bytes_to_words(raw: &[u8]) -> Vec<[u64; 12]> {
    raw.chunks_exact(HASH_BYTES)
        .map(|chunk| {
            let mut w = [0u64; 12];
            for i in 0..12 {
                let off = i * 8;
                w[i] = u64::from_ne_bytes(chunk[off..off + 8].try_into().unwrap());
            }
            w
        })
        .collect()
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    hex::encode(h.finalize())
}

#[derive(Debug, Deserialize)]
struct Manifest {
    descriptor: String,
    count: usize,
    #[serde(default)]
    built: String,
    ids: String,
    hashes: String,
    ids_sha256: String,
    hashes_sha256: String,
    #[serde(default)]
    backs: Option<BackManifest>,
}

#[derive(Debug, Deserialize)]
struct BackManifest {
    count: usize,
    ids: String,
    hashes: String,
    ids_sha256: String,
    hashes_sha256: String,
}

#[derive(Debug, Clone)]
pub struct ImageMatch {
    pub id: String,
    pub distance: u32,
    pub similarity: f64,
}

#[derive(Debug, Clone)]
pub struct OrientationSearch {
    pub candidates: Vec<ImageMatch>,
    pub candidates_upright: Vec<ImageMatch>,
    pub candidates_turned: Vec<ImageMatch>,
    pub turned: bool,
    pub best_upright: f64,
    pub best_turned: f64,
    pub orientation_margin: f64,
    pub hash_upright: [u8; HASH_BYTES],
    pub hash_turned: [u8; HASH_BYTES],
}

/// In-memory `phash_rgb_v1` perceptual hash index (~11 MB for 117k printings + optional DFC backs).
pub struct ImageIndex {
    pub ids: Vec<String>,
    pub built: String,
    words: Vec<[u64; 12]>,
    row_by_id: HashMap<String, usize>,
    back_words: Vec<[u64; 12]>,
    back_to_front: Vec<usize>,
}

impl ImageIndex {
    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub fn contains(&self, id: &str) -> bool {
        self.row_by_id.contains_key(id)
    }

    pub fn has_back(&self, id: &str) -> bool {
        let Some(&row) = self.row_by_id.get(id) else {
            return false;
        };
        self.back_to_front.contains(&row)
    }

    pub fn back_count(&self) -> usize {
        self.back_words.len()
    }

    /// Export raw 96-byte front-face hashes paired with printing IDs (for incremental rebuilds).
    pub fn export_front_entries(&self) -> Vec<(String, [u8; HASH_BYTES])> {
        self.ids
            .iter()
            .zip(&self.words)
            .map(|(id, w)| {
                let mut buf = [0u8; HASH_BYTES];
                for i in 0..12 {
                    buf[i * 8..i * 8 + 8].copy_from_slice(&w[i].to_ne_bytes());
                }
                (id.clone(), buf)
            })
            .collect()
    }

    /// Export raw 96-byte DFC back-face hashes paired with printing IDs (for incremental rebuilds).
    pub fn export_back_entries(&self) -> Vec<(String, [u8; HASH_BYTES])> {
        self.back_to_front
            .iter()
            .zip(&self.back_words)
            .map(|(&front_row, w)| {
                let mut buf = [0u8; HASH_BYTES];
                for i in 0..12 {
                    buf[i * 8..i * 8 + 8].copy_from_slice(&w[i].to_ne_bytes());
                }
                (self.ids[front_row].clone(), buf)
            })
            .collect()
    }

    /// Load and SHA-256 verify the current generation from `data/image_index/manifest.json`.
    pub fn load(dir: &Path) -> Option<Self> {
        let manifest_path = dir.join(MANIFEST_NAME);
        let text = std::fs::read_to_string(&manifest_path).ok()?;
        let m: Manifest = serde_json::from_str(&text).ok()?;
        if m.descriptor != DESCRIPTOR {
            tracing::warn!("Image index descriptor mismatch: {}", m.descriptor);
            return None;
        }
        // Guard against path traversal in manifest filenames
        if Path::new(&m.ids).file_name()?.to_str()? != m.ids
            || Path::new(&m.hashes).file_name()?.to_str()? != m.hashes
        {
            return None;
        }
        let ids_bytes = std::fs::read(dir.join(&m.ids)).ok()?;
        let hashes_bytes = std::fs::read(dir.join(&m.hashes)).ok()?;
        if sha256_hex(&ids_bytes) != m.ids_sha256 || sha256_hex(&hashes_bytes) != m.hashes_sha256 {
            tracing::warn!("Image index checksum verification failed in {}", dir.display());
            return None;
        }
        let ids: Vec<String> = String::from_utf8_lossy(&ids_bytes)
            .split_whitespace()
            .map(str::to_string)
            .collect();
        if ids.len() != m.count || hashes_bytes.len() != ids.len() * HASH_BYTES {
            tracing::warn!("Image index count/size mismatch in {}", dir.display());
            return None;
        }
        let words = bytes_to_words(&hashes_bytes);
        let mut row_by_id = HashMap::with_capacity(ids.len());
        for (i, id) in ids.iter().enumerate() {
            row_by_id.insert(id.clone(), i);
        }

        // Optional DFC back-face hashes
        let mut back_words = Vec::new();
        let mut back_to_front = Vec::new();
        if let Some(bm) = m.backs {
            if let (Some(bi_name), Some(bh_name)) = (
                Path::new(&bm.ids).file_name().and_then(|s| s.to_str()),
                Path::new(&bm.hashes).file_name().and_then(|s| s.to_str()),
            ) {
                if bi_name == bm.ids && bh_name == bm.hashes {
                    if let (Ok(bi_bytes), Ok(bh_bytes)) =
                        (std::fs::read(dir.join(&bm.ids)), std::fs::read(dir.join(&bm.hashes)))
                    {
                        if sha256_hex(&bi_bytes) == bm.ids_sha256
                            && sha256_hex(&bh_bytes) == bm.hashes_sha256
                        {
                            let bids: Vec<String> = String::from_utf8_lossy(&bi_bytes)
                                .split_whitespace()
                                .map(str::to_string)
                                .collect();
                            if bids.len() == bm.count && bh_bytes.len() == bids.len() * HASH_BYTES {
                                let bwords = bytes_to_words(&bh_bytes);
                                let mut seen = HashSet::new();
                                for (i, bid) in bids.into_iter().enumerate() {
                                    if let Some(&front_row) = row_by_id.get(&bid) {
                                        if seen.insert(bid) {
                                            back_to_front.push(front_row);
                                            back_words.push(bwords[i]);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        tracing::info!(
            "Loaded image index ({} printings, {} DFC backs, built={})",
            ids.len(),
            back_words.len(),
            m.built
        );
        Some(Self {
            ids,
            built: m.built,
            words,
            row_by_id,
            back_words,
            back_to_front,
        })
    }

    /// Compute Hamming distance from `fp` to every row (taking min of front & DFC back face).
    pub fn distances(&self, fp: &[u8; HASH_BYTES]) -> Vec<u32> {
        let mut q = [0u64; 12];
        for i in 0..12 {
            let off = i * 8;
            q[i] = u64::from_ne_bytes(fp[off..off + 8].try_into().unwrap());
        }
        let mut dists: Vec<u32> = self
            .words
            .iter()
            .map(|w| {
                let mut d = 0u32;
                for i in 0..12 {
                    d += (w[i] ^ q[i]).count_ones();
                }
                d
            })
            .collect();

        for (bw, &front_idx) in self.back_words.iter().zip(&self.back_to_front) {
            let mut d = 0u32;
            for i in 0..12 {
                d += (bw[i] ^ q[i]).count_ones();
            }
            if d < dists[front_idx] {
                dists[front_idx] = d;
            }
        }
        dists
    }

    /// Top-K nearest printings for one fingerprint.
    pub fn top_k(&self, fp: &[u8; HASH_BYTES], k: usize) -> Vec<ImageMatch> {
        if self.ids.is_empty() || k == 0 {
            return Vec::new();
        }
        let dists = self.distances(fp);
        let mut idx: Vec<(u32, usize)> = dists.into_iter().enumerate().map(|(i, d)| (d, i)).collect();
        let take = k.min(idx.len());
        idx.select_nth_unstable_by_key(take - 1, |&(d, _)| d);
        idx.truncate(take);
        idx.sort_by_key(|&(d, i)| (d, i));
        idx.into_iter()
            .map(|(d, i)| ImageMatch {
                id: self.ids[i].clone(),
                distance: d,
                similarity: similarity(d),
            })
            .collect()
    }

    /// Similarity of a specific printing ID in the index (best of 0° and 180° hashes).
    pub fn similarity_for(&self, id: &str, h_up: &[u8; HASH_BYTES], h_180: &[u8; HASH_BYTES]) -> Option<f64> {
        let &row = self.row_by_id.get(id)?;
        let eval = |fp: &[u8; HASH_BYTES]| -> u32 {
            let mut q = [0u64; 12];
            for i in 0..12 {
                let off = i * 8;
                q[i] = u64::from_ne_bytes(fp[off..off + 8].try_into().unwrap());
            }
            let w = &self.words[row];
            let mut best = 0u32;
            for i in 0..12 {
                best += (w[i] ^ q[i]).count_ones();
            }
            for (bw, &fi) in self.back_words.iter().zip(&self.back_to_front) {
                if fi == row {
                    let mut bd = 0u32;
                    for i in 0..12 {
                        bd += (bw[i] ^ q[i]).count_ones();
                    }
                    if bd < best {
                        best = bd;
                    }
                }
            }
            best
        };
        let d = eval(h_up).min(eval(h_180));
        Some(similarity(d))
    }

    /// Search both 0° upright and 180° rotated orientations, picking the stronger orientation.
    pub fn search_both_orientations(&self, rgb: &ImgRgb, top_k: usize) -> OrientationSearch {
        let h_up = hash_card(rgb);
        let rgb_180 = rotate_180(rgb);
        let h_180 = hash_card(&rgb_180);

        let c_up = self.top_k(&h_up, top_k);
        let c_180 = self.top_k(&h_180, top_k);

        let best_up = c_up.first().map(|m| m.similarity).unwrap_or(-1.0);
        let best_180 = c_180.first().map(|m| m.similarity).unwrap_or(-1.0);
        let turned = best_180 > best_up;
        let (candidates, margin) = if turned {
            (c_180.clone(), best_180 - best_up)
        } else {
            (c_up.clone(), best_up - best_180)
        };
        OrientationSearch {
            candidates,
            candidates_upright: c_up,
            candidates_turned: c_180,
            turned,
            best_upright: best_up,
            best_turned: best_180,
            orientation_margin: margin,
            hash_upright: h_up,
            hash_turned: h_180,
        }
    }
}
