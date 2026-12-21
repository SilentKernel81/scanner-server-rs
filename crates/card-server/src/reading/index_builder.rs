//! Pure-Rust incremental builder for `data/image_index/` (`phash_rgb_v1` + DFC backs + `shield_gray_v1`).
//! Downloads only newly missing Scryfall printings (with polite API pacing), writes SHA-256 verified
//! atomic generation manifests compatible with the legacy Python format, cleans up superseded generations,
//! and hot-reloads `ReadingEngine` in memory with zero downtime.

use crate::cards_db::{CardsDb, IndexableCard};
use crate::reading::engine::ReadingEngine;
use crate::reading::ft_index::{quantize_embedding, write_ft_index_generation, FtIndex, FT_DIM};
use crate::reading::image_index::{
    hash_card, ImageIndex, DESCRIPTOR as HASH_DESCRIPTOR, HASH_BYTES, MANIFEST_NAME as HASH_MANIFEST,
};
use crate::reading::set_symbol::{
    extract_shield_patch, ShieldIndex, DESCRIPTOR as SHIELD_DESCRIPTOR,
    MANIFEST_NAME as SHIELD_MANIFEST, NO_SYMBOL_SETS, PATCH_BYTES, PATCH_H, PATCH_W,
};
use card_cv::img::ImgRgb;
use serde::Serialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const PREMODERN_FRAMES: &[&str] = &["1993", "1997", "2003"];

#[derive(Debug, Clone, Serialize, Default)]
pub struct IndexSyncStatus {
    pub running: bool,
    pub phase: String,
    pub missing_front: usize,
    pub missing_back: usize,
    pub missing_shields: usize,
    pub added_front: usize,
    pub added_back: usize,
    pub added_shields: usize,
    pub done: usize,
    pub total: usize,
    pub failed: usize,
    pub last_updated: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone, Default)]
pub struct IndexUpdater {
    status: Arc<Mutex<IndexSyncStatus>>,
}

impl IndexUpdater {
    pub fn status(&self) -> IndexSyncStatus {
        self.status.lock().unwrap().clone()
    }

    /// Hold the index for something that replaces it (an import): `None` while a build runs; while
    /// the guard lives no build can start (it would publish what it held in memory over it).
    pub fn exclusive(&self, phase: &str) -> Option<IndexExclusive> {
        let mut st = self.status.lock().unwrap();
        if st.running {
            return None;
        }
        let before = st.clone();
        st.running = true;
        st.phase = phase.to_string();
        Some(IndexExclusive {
            status: self.status.clone(),
            before,
        })
    }

    /// Launch an incremental background sync of missing front hashes, DFC back hashes, and pre-modern shields.
    /// Returns `Ok(false)` if a sync is already running.
    pub fn trigger(
        &self,
        data_dir: PathBuf,
        cards_db: CardsDb,
        reading: Arc<ReadingEngine>,
    ) -> Result<bool, String> {
        {
            let mut st = self.status.lock().unwrap();
            if st.running {
                return Ok(false);
            }
            *st = IndexSyncStatus {
                running: true,
                phase: "Scanning catalog for missing printings...".into(),
                ..Default::default()
            };
        }
        let status_arc = self.status.clone();
        tokio::spawn(async move {
            let res = run_incremental_sync(data_dir, cards_db, reading, status_arc.clone()).await;
            let mut st = status_arc.lock().unwrap();
            st.running = false;
            match res {
                Ok(msg) => {
                    st.phase = msg;
                    st.last_updated = Some(
                        chrono::Utc::now()
                            .format("%Y-%m-%d %H:%M:%S UTC")
                            .to_string(),
                    );
                    st.error = None;
                }
                Err(e) => {
                    st.phase = "Failed".into();
                    st.error = Some(e);
                }
            }
        });
        Ok(true)
    }
}

/// See [`IndexUpdater::exclusive`]: dropping it lets builds start again.
pub struct IndexExclusive {
    status: Arc<Mutex<IndexSyncStatus>>,
    before: IndexSyncStatus,
}

impl Drop for IndexExclusive {
    fn drop(&mut self) {
        *self.status.lock().unwrap() = self.before.clone();
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    hex::encode(h.finalize())
}

fn make_generation_tag(salt: &[u8]) -> String {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let short_hash = &sha256_hex(salt)[..8];
    format!("{ts}-{short_hash}")
}

/// Atomically write a new SHA-256 verified `phash_rgb_v1` generation (`manifest.json` + binaries)
/// and prune superseded generation files in `index_dir`.
pub fn write_image_index_generation(
    index_dir: &Path,
    front_entries: &[(String, [u8; HASH_BYTES])],
    back_entries: &[(String, [u8; HASH_BYTES])],
) -> Result<String, String> {
    write_image_index_generation_built(index_dir, front_entries, back_entries, None)
}

/// [`write_image_index_generation`], with the time it was built (`None`: now) - an imported
/// index keeps its own.
pub fn write_image_index_generation_built(
    index_dir: &Path,
    front_entries: &[(String, [u8; HASH_BYTES])],
    back_entries: &[(String, [u8; HASH_BYTES])],
    built: Option<&str>,
) -> Result<String, String> {
    std::fs::create_dir_all(index_dir).map_err(|e| format!("create index dir: {e}"))?;

    let mut ids_buf = String::with_capacity(front_entries.len() * 37);
    let mut hashes_buf = Vec::with_capacity(front_entries.len() * HASH_BYTES);
    for (id, fp) in front_entries {
        ids_buf.push_str(id);
        ids_buf.push('\n');
        hashes_buf.extend_from_slice(fp);
    }
    let ids_bytes = ids_buf.into_bytes();
    let ids_sha = sha256_hex(&ids_bytes);
    let hashes_sha = sha256_hex(&hashes_buf);
    let gen_tag = make_generation_tag(&hashes_buf);

    let ids_name = format!("ids-{gen_tag}.txt");
    let hashes_name = format!("hashes-{gen_tag}.bin");
    std::fs::write(index_dir.join(&ids_name), &ids_bytes)
        .map_err(|e| format!("write {ids_name}: {e}"))?;
    std::fs::write(index_dir.join(&hashes_name), &hashes_buf)
        .map_err(|e| format!("write {hashes_name}: {e}"))?;

    let mut manifest = json!({
        "descriptor": HASH_DESCRIPTOR,
        "count": front_entries.len(),
        "hash_bytes": HASH_BYTES,
        "built": built.map(str::to_string).unwrap_or_else(|| chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string()),
        "generation": gen_tag,
        "hashes": hashes_name,
        "ids": ids_name,
        "hashes_sha256": hashes_sha,
        "ids_sha256": ids_sha,
    });

    let mut keep_files = HashSet::from([
        ids_name.clone(),
        hashes_name.clone(),
        HASH_MANIFEST.to_string(),
    ]);

    if !back_entries.is_empty() {
        let mut b_ids = String::with_capacity(back_entries.len() * 37);
        let mut b_hashes = Vec::with_capacity(back_entries.len() * HASH_BYTES);
        for (id, fp) in back_entries {
            b_ids.push_str(id);
            b_ids.push('\n');
            b_hashes.extend_from_slice(fp);
        }
        let b_ids_bytes = b_ids.into_bytes();
        let b_ids_sha = sha256_hex(&b_ids_bytes);
        let b_hashes_sha = sha256_hex(&b_hashes);
        let b_ids_name = format!("back_ids-{gen_tag}.txt");
        let b_hashes_name = format!("back_hashes-{gen_tag}.bin");
        std::fs::write(index_dir.join(&b_ids_name), &b_ids_bytes)
            .map_err(|e| format!("write {b_ids_name}: {e}"))?;
        std::fs::write(index_dir.join(&b_hashes_name), &b_hashes)
            .map_err(|e| format!("write {b_hashes_name}: {e}"))?;
        manifest["backs"] = json!({
            "count": back_entries.len(),
            "ids": b_ids_name,
            "hashes": b_hashes_name,
            "ids_sha256": b_ids_sha,
            "hashes_sha256": b_hashes_sha,
        });
        keep_files.insert(b_ids_name);
        keep_files.insert(b_hashes_name);
    }

    let manifest_bytes =
        serde_json::to_vec_pretty(&manifest).map_err(|e| format!("serialize manifest: {e}"))?;
    let tmp_path = index_dir.join(format!("{HASH_MANIFEST}.tmp"));
    std::fs::write(&tmp_path, &manifest_bytes)
        .map_err(|e| format!("write tmp manifest: {e}"))?;
    std::fs::rename(&tmp_path, index_dir.join(HASH_MANIFEST))
        .map_err(|e| format!("replace manifest: {e}"))?;

    // Clean up older front/back generation files
    if let Ok(entries) = std::fs::read_dir(index_dir) {
        for ent in entries.flatten() {
            if let Some(name) = ent.file_name().to_str() {
                let is_hash_artifact = name.starts_with("ids-")
                    || name.starts_with("hashes-")
                    || name.starts_with("back_ids-")
                    || name.starts_with("back_hashes-");
                if is_hash_artifact && !keep_files.contains(name) {
                    let _ = std::fs::remove_file(ent.path());
                }
            }
        }
    }

    Ok(gen_tag)
}

/// Atomically write a new SHA-256 verified `shield_gray_v1` generation (`shields_manifest.json` + binaries)
/// and prune superseded shield generation files in `index_dir`.
pub fn write_shield_index_generation(
    index_dir: &Path,
    entries: &[(String, Vec<u8>)],
) -> Result<String, String> {
    write_shield_index_generation_built(index_dir, entries, None)
}

/// [`write_shield_index_generation`], with the time it was built (`None`: now).
pub fn write_shield_index_generation_built(
    index_dir: &Path,
    entries: &[(String, Vec<u8>)],
    built: Option<&str>,
) -> Result<String, String> {
    std::fs::create_dir_all(index_dir).map_err(|e| format!("create index dir: {e}"))?;

    let mut ids_buf = String::with_capacity(entries.len() * 37);
    let mut patches_buf = Vec::with_capacity(entries.len() * PATCH_BYTES);
    for (id, patch) in entries {
        if patch.len() != PATCH_BYTES {
            return Err(format!("invalid shield patch size for {id}: {}", patch.len()));
        }
        ids_buf.push_str(id);
        ids_buf.push('\n');
        patches_buf.extend_from_slice(patch);
    }
    let ids_bytes = ids_buf.into_bytes();
    let ids_sha = sha256_hex(&ids_bytes);
    let patches_sha = sha256_hex(&patches_buf);
    let gen_tag = make_generation_tag(&patches_buf);

    let ids_name = format!("shields_ids-{gen_tag}.txt");
    let patches_name = format!("shields-{gen_tag}.bin");
    std::fs::write(index_dir.join(&ids_name), &ids_bytes)
        .map_err(|e| format!("write {ids_name}: {e}"))?;
    std::fs::write(index_dir.join(&patches_name), &patches_buf)
        .map_err(|e| format!("write {patches_name}: {e}"))?;

    let manifest = json!({
        "descriptor": SHIELD_DESCRIPTOR,
        "width": PATCH_W,
        "height": PATCH_H,
        "count": entries.len(),
        "built": built.map(str::to_string).unwrap_or_else(|| chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string()),
        "generation": gen_tag,
        "ids": ids_name,
        "patches": patches_name,
        "ids_sha256": ids_sha,
        "patches_sha256": patches_sha,
    });
    let manifest_bytes =
        serde_json::to_vec_pretty(&manifest).map_err(|e| format!("serialize shield manifest: {e}"))?;
    let tmp_path = index_dir.join(format!("{SHIELD_MANIFEST}.tmp"));
    std::fs::write(&tmp_path, &manifest_bytes)
        .map_err(|e| format!("write tmp shield manifest: {e}"))?;
    std::fs::rename(&tmp_path, index_dir.join(SHIELD_MANIFEST))
        .map_err(|e| format!("replace shield manifest: {e}"))?;

    let keep = HashSet::from([
        ids_name.clone(),
        patches_name.clone(),
        SHIELD_MANIFEST.to_string(),
    ]);
    if let Ok(dir_entries) = std::fs::read_dir(index_dir) {
        for ent in dir_entries.flatten() {
            if let Some(name) = ent.file_name().to_str() {
                let is_shield_artifact =
                    name.starts_with("shields_ids-") || name.starts_with("shields-");
                if is_shield_artifact && !keep.contains(name) {
                    let _ = std::fs::remove_file(ent.path());
                }
            }
        }
    }

    Ok(gen_tag)
}

fn decode_rgb_bytes(bytes: &[u8]) -> Option<ImgRgb> {
    let dyn_img = image::load_from_memory(bytes).ok()?;
    let rgb = dyn_img.to_rgb8();
    Some(ImgRgb::from_raw(
        rgb.width() as usize,
        rgb.height() as usize,
        rgb.into_raw(),
    ))
}

fn needs_shield(c: &IndexableCard) -> bool {
    PREMODERN_FRAMES.contains(&c.frame.as_str())
        && !NO_SYMBOL_SETS.contains(&c.set_code.to_ascii_lowercase().as_str())
}

async fn run_incremental_sync(
    data_dir: PathBuf,
    cards_db: CardsDb,
    reading: Arc<ReadingEngine>,
    status: Arc<Mutex<IndexSyncStatus>>,
) -> Result<String, String> {
    let index_dir = data_dir.join("image_index");

    // Snapshot existing indices + catalog gaps off the async executor
    let has_ft_net = reading.ft_embedder().is_some();
    let (
        mut front_entries,
        mut back_entries,
        mut shield_entries,
        mut ft_entries,
        ft_active,
        todo_front,
        todo_back,
    ) = tokio::task::spawn_blocking({
        let index_dir = index_dir.clone();
        let cards_db = cards_db.clone();
        move || {
            let existing_img = ImageIndex::load(&index_dir);
            let existing_sh = ShieldIndex::load(&index_dir);
            let existing_ft = if has_ft_net {
                FtIndex::load(&index_dir)
            } else {
                None
            };
            let ft_active = existing_ft.is_some();

            let front_entries = existing_img
                .as_ref()
                .map(|i| i.export_front_entries())
                .unwrap_or_default();
            let back_entries = existing_img
                .as_ref()
                .map(|i| i.export_back_entries())
                .unwrap_or_default();
            let shield_entries = existing_sh
                .as_ref()
                .map(|s| s.export_entries())
                .unwrap_or_default();
            let ft_entries = existing_ft
                .as_ref()
                .map(|f| f.export_entries())
                .unwrap_or_default();

            let have_front: HashSet<&str> =
                front_entries.iter().map(|(id, _)| id.as_str()).collect();
            let have_back: HashSet<&str> =
                back_entries.iter().map(|(id, _)| id.as_str()).collect();
            let have_shield: HashSet<&str> =
                shield_entries.iter().map(|(id, _)| id.as_str()).collect();
            let have_ft: HashSet<&str> =
                ft_entries.iter().map(|(id, _)| id.as_str()).collect();

            let catalog = cards_db.list_indexable_cards();
            // Each front download can satisfy missing front hash, shield patch, and/or ft embedding
            let mut todo_front: Vec<(IndexableCard, bool, bool, bool)> = Vec::new();
            let mut todo_back: Vec<(String, String)> = Vec::new();

            for c in catalog {
                let miss_f = !have_front.contains(c.id.as_str());
                let miss_s = needs_shield(&c) && !have_shield.contains(c.id.as_str());
                let miss_ft = ft_active && !have_ft.contains(c.id.as_str());
                if miss_f || miss_s || miss_ft {
                    todo_front.push((c.clone(), miss_f, miss_s, miss_ft));
                }
                if !c.back_image_uri.is_empty() && !have_back.contains(c.id.as_str()) {
                    todo_back.push((c.id, c.back_image_uri));
                }
            }

            (
                front_entries,
                back_entries,
                shield_entries,
                ft_entries,
                ft_active,
                todo_front,
                todo_back,
            )
        }
    })
    .await
    .map_err(|e| format!("index scan panicked: {e}"))?;

    let missing_front = todo_front.iter().filter(|(_, mf, _, _)| *mf).count();
    let missing_shields = todo_front.iter().filter(|(_, _, ms, _)| *ms).count();
    let missing_back = todo_back.len();
    let total_downloads = todo_front.len() + todo_back.len();

    {
        let mut st = status.lock().unwrap();
        st.missing_front = missing_front;
        st.missing_back = missing_back;
        st.missing_shields = missing_shields;
        st.total = total_downloads;
        st.done = 0;
        st.phase = if total_downloads == 0 {
            "Index already up to date".into()
        } else {
            format!("Downloading {total_downloads} missing card images...")
        };
    }

    if total_downloads == 0 {
        // Still reload in case catalog changed externally
        let d = data_dir.clone();
        let cdb = cards_db.clone();
        let r = reading.clone();
        let _ = tokio::task::spawn_blocking(move || r.reload(&d, &cdb)).await;
        return Ok("Already up to date (0 missing)".into());
    }

    let client = reqwest::Client::builder()
        .user_agent("CardScannerRS/1.0 (+https://github.com/SilentKernel81/scanner-server-rs)")
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| format!("http client: {e}"))?;

    let mut added_front = 0usize;
    let mut added_back = 0usize;
    let mut added_shields = 0usize;
    let mut added_ft = 0usize;
    let mut failed = 0usize;

    let mut front_idx_map: HashMap<String, usize> = front_entries
        .iter()
        .enumerate()
        .map(|(i, (id, _))| (id.clone(), i))
        .collect();

    for (card, miss_f, miss_s, miss_ft) in todo_front {
        // Polite Scryfall pacing (~9 req/s)
        tokio::time::sleep(Duration::from_millis(110)).await;
        match client.get(&card.image_uri).send().await {
            Ok(resp) if resp.status().is_success() => match resp.bytes().await {
                Ok(bytes) => {
                    let frame = card.frame.clone();
                    let r_emb = reading.clone();
                    let processed = tokio::task::spawn_blocking(move || {
                        let rgb = decode_rgb_bytes(&bytes)?;
                        let fp = if miss_f { Some(hash_card(&rgb)) } else { None };
                        let sh = if miss_s {
                            extract_shield_patch(&rgb, &frame)
                        } else {
                            None
                        };
                        let ft_vec: Option<[i8; FT_DIM]> = if miss_ft {
                            r_emb
                                .ft_embedder()
                                .and_then(|e| e.embed(&rgb).ok())
                                .map(|v| quantize_embedding(&v))
                        } else {
                            None
                        };
                        Some((fp, sh, ft_vec))
                    })
                    .await
                    .ok()
                    .flatten();

                    if let Some((fp_opt, sh_opt, ft_opt)) = processed {
                        if let Some(fp) = fp_opt {
                            front_idx_map.insert(card.id.clone(), front_entries.len());
                            front_entries.push((card.id.clone(), fp));
                            added_front += 1;
                        }
                        if let Some(sh) = sh_opt {
                            shield_entries.push((card.id.clone(), sh));
                            added_shields += 1;
                        }
                        if let Some(fv) = ft_opt {
                            ft_entries.push((card.id.clone(), fv));
                            added_ft += 1;
                        }
                    } else {
                        failed += 1;
                    }
                }
                Err(_) => failed += 1,
            },
            _ => failed += 1,
        }
        let mut st = status.lock().unwrap();
        st.done += 1;
        st.added_front = added_front;
        st.added_shields = added_shields;
        st.failed = failed;
    }

    for (card_id, back_uri) in todo_back {
        // Only index back faces whose front printing exists in front_entries
        if !front_idx_map.contains_key(&card_id) {
            let mut st = status.lock().unwrap();
            st.done += 1;
            continue;
        }
        tokio::time::sleep(Duration::from_millis(110)).await;
        match client.get(&back_uri).send().await {
            Ok(resp) if resp.status().is_success() => match resp.bytes().await {
                Ok(bytes) => {
                    let fp_opt = tokio::task::spawn_blocking(move || {
                        let rgb = decode_rgb_bytes(&bytes)?;
                        Some(hash_card(&rgb))
                    })
                    .await
                    .ok()
                    .flatten();
                    if let Some(fp) = fp_opt {
                        back_entries.push((card_id, fp));
                        added_back += 1;
                    } else {
                        failed += 1;
                    }
                }
                Err(_) => failed += 1,
            },
            _ => failed += 1,
        }
        let mut st = status.lock().unwrap();
        st.done += 1;
        st.added_back = added_back;
        st.failed = failed;
    }

    if added_front > 0 || added_back > 0 || added_shields > 0 || added_ft > 0 {
        status.lock().unwrap().phase = "Writing SHA-256 verified manifests & hot-reloading...".into();
        let dir_write = index_dir.clone();
        let write_img = added_front > 0 || added_back > 0;
        let write_sh = added_shields > 0;
        let write_ft = ft_active && added_ft > 0;
        tokio::task::spawn_blocking(move || -> Result<(), String> {
            if write_img {
                write_image_index_generation(&dir_write, &front_entries, &back_entries)?;
            }
            if write_sh {
                write_shield_index_generation(&dir_write, &shield_entries)?;
            }
            if write_ft {
                write_ft_index_generation(&dir_write, &ft_entries)?;
            }
            Ok(())
        })
        .await
        .map_err(|e| format!("write manifest panicked: {e}"))??;

        let d = data_dir.clone();
        let cdb = cards_db.clone();
        let r = reading.clone();
        tokio::task::spawn_blocking(move || r.reload(&d, &cdb))
            .await
            .map_err(|e| format!("hot reload panicked: {e}"))?;
    }

    Ok(format!(
        "Synced +{added_front} fronts, +{added_back} backs, +{added_shields} shields, +{added_ft} embeddings ({failed} failed)"
    ))
}
