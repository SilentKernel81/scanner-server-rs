//! The picture index as one zip file: exported from a server, imported into another (the
//! standalone desktop program takes the house server's instead of building its own: hours and
//! about 12 GB of pictures), with one backup kept of the index an import replaced.
//!
//! An archive holds `manifest.json` and the two files it names (the front fingerprints, as legacy's
//! `image_index.export_archive` writes them - so an index exported by the legacy Python server
//! imports here), plus, when the server has them, the double-faced backs (`backs` in the
//! manifest) and the pre-modern set-symbol shields (`shields_manifest.json` and its two files).
//! Every file is checked against its manifest's size and SHA-256 before anything is changed, and
//! the sizes are read from the zip's directory before anything is unpacked (a small file that
//! unpacks to gigabytes is refused).

use crate::reading::image_index::{DESCRIPTOR as HASH_DESCRIPTOR, HASH_BYTES, MANIFEST_NAME};
use crate::reading::index_builder::{
    write_image_index_generation_built, write_shield_index_generation_built,
};
use crate::reading::set_symbol::{
    DESCRIPTOR as SHIELD_DESCRIPTOR, MANIFEST_NAME as SHIELD_MANIFEST, PATCH_BYTES, PATCH_H,
    PATCH_W,
};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};

/// The one backup an import leaves, beside the index folder (`data/image_index_backup.zip`), where
/// nothing that cleans up the folder touches it.
pub const BACKUP_NAME: &str = "image_index_backup.zip";

const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
/// Far above every printing Scryfall has (about 120,000)
const MAX_PRINTINGS: usize = 1_000_000;
/// A Scryfall id is 36 characters; a line of the ids file is at most this
const MAX_ID_BYTES: usize = 64;

/// What is wrong with an index file, in words for the person who uploaded it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveError(pub String);

impl std::fmt::Display for ArchiveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

fn bad(msg: impl Into<String>) -> ArchiveError {
    ArchiveError(msg.into())
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// One fingerprint set: its ids (one a line) and its fixed-size items, in the same order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rows {
    pub ids: Vec<String>,
    pub items: Vec<u8>,
}

/// A whole index, checked: front fingerprints, double-faced backs, set-symbol shields.
#[derive(Debug, Clone)]
pub struct IndexFiles {
    pub built: Option<String>,
    pub front: Rows,
    pub backs: Option<Rows>,
    pub shields: Option<(Rows, Option<String>)>,
}

impl IndexFiles {
    pub fn count(&self) -> usize {
        self.front.ids.len()
    }
}

/// What an import did.
#[derive(Debug, Clone, Serialize)]
pub struct Imported {
    pub count: usize,
    pub backs: usize,
    /// Shields in the file (`None`: it had none, the server's own were kept)
    pub shields: Option<usize>,
    pub built: Option<String>,
    /// The file is the index already in use: nothing was changed, no backup made
    pub unchanged: bool,
    /// The index it replaced was saved as the backup
    pub backup: bool,
}

fn is_plain_name(name: &str) -> bool {
    !name.is_empty() && Path::new(name).file_name().and_then(|n| n.to_str()) == Some(name)
}

fn str_field<'a>(m: &'a Value, key: &str) -> Option<&'a str> {
    m.get(key).and_then(Value::as_str)
}

fn count_field(m: &Value) -> Result<usize, ArchiveError> {
    let n = m
        .get("count")
        .and_then(Value::as_u64)
        .ok_or_else(|| bad("This picture index file is not complete"))? as usize;
    if n == 0 || n > MAX_PRINTINGS {
        return Err(bad("This picture index file is not complete"));
    }
    Ok(n)
}

/// The rows of one set, checked against its manifest entry.
fn check_rows(
    ids_bytes: &[u8],
    items: Vec<u8>,
    item_bytes: usize,
    count: usize,
    ids_sha: &str,
    items_sha: &str,
) -> Result<Rows, ArchiveError> {
    if sha256_hex(ids_bytes) != ids_sha || sha256_hex(&items) != items_sha {
        return Err(bad("This picture index file is damaged (its checksums do not match)"));
    }
    let text = std::str::from_utf8(ids_bytes).map_err(|_| bad("This picture index file is damaged"))?;
    let ids: Vec<String> = text.split_whitespace().map(str::to_string).collect();
    if ids.len() != count || items.len() != count * item_bytes {
        return Err(bad("This picture index file is not complete"));
    }
    if ids.iter().any(|id| id.len() > MAX_ID_BYTES || !id.is_ascii()) {
        return Err(bad("This picture index file is damaged"));
    }
    Ok(Rows { ids, items })
}

/// The names a front manifest says its files have, and the backs' if it has them.
struct FrontNames {
    ids: String,
    hashes: String,
    backs: Option<(String, String)>,
}

fn front_names(m: &Value) -> Result<FrontNames, ArchiveError> {
    if str_field(m, "descriptor") != Some(HASH_DESCRIPTOR)
        || m.get("hash_bytes").and_then(Value::as_u64).is_some_and(|b| b as usize != HASH_BYTES)
    {
        return Err(bad(
            "This picture index was made with another kind of fingerprint and cannot be used here",
        ));
    }
    let name = |m: &Value, k: &str| -> Result<String, ArchiveError> {
        str_field(m, k)
            .filter(|n| is_plain_name(n))
            .map(str::to_string)
            .ok_or_else(|| bad("This is not a picture index file"))
    };
    let backs = match m.get("backs") {
        None | Some(Value::Null) => None,
        Some(b) => Some((name(b, "ids")?, name(b, "hashes")?)),
    };
    Ok(FrontNames {
        ids: name(m, "ids")?,
        hashes: name(m, "hashes")?,
        backs,
    })
}

fn shield_names(m: &Value) -> Result<(String, String), ArchiveError> {
    if str_field(m, "descriptor") != Some(SHIELD_DESCRIPTOR)
        || m.get("width").and_then(Value::as_u64) != Some(PATCH_W as u64)
        || m.get("height").and_then(Value::as_u64) != Some(PATCH_H as u64)
    {
        return Err(bad("The set-symbol part of this index file is of another kind"));
    }
    match (str_field(m, "ids"), str_field(m, "patches")) {
        (Some(i), Some(p)) if is_plain_name(i) && is_plain_name(p) => Ok((i.to_string(), p.to_string())),
        _ => Err(bad("This is not a picture index file")),
    }
}

/// Builds `IndexFiles` from the manifests and a way to read a named file.
fn assemble(
    front_m: &Value,
    shield_m: Option<&Value>,
    mut read: impl FnMut(&str) -> Result<Vec<u8>, ArchiveError>,
) -> Result<IndexFiles, ArchiveError> {
    let names = front_names(front_m)?;
    let sha = |m: &Value, k: &str| str_field(m, k).unwrap_or("").to_string();
    let front = check_rows(
        &read(&names.ids)?,
        read(&names.hashes)?,
        HASH_BYTES,
        count_field(front_m)?,
        &sha(front_m, "ids_sha256"),
        &sha(front_m, "hashes_sha256"),
    )?;
    let backs = match (&names.backs, front_m.get("backs")) {
        (Some((ids, hashes)), Some(bm)) => Some(check_rows(
            &read(ids)?,
            read(hashes)?,
            HASH_BYTES,
            count_field(bm)?,
            &sha(bm, "ids_sha256"),
            &sha(bm, "hashes_sha256"),
        )?),
        _ => None,
    };
    let shields = match shield_m {
        Some(sm) => {
            let (ids, patches) = shield_names(sm)?;
            let rows = check_rows(
                &read(&ids)?,
                read(&patches)?,
                PATCH_BYTES,
                count_field(sm)?,
                &sha(sm, "ids_sha256"),
                &sha(sm, "patches_sha256"),
            )?;
            Some((rows, str_field(sm, "built").map(str::to_string)))
        }
        None => None,
    };
    Ok(IndexFiles {
        built: str_field(front_m, "built").map(str::to_string),
        front,
        backs,
        shields,
    })
}

/// The index in `index_dir` as it is now, checked; `Ok(None)` when there is none. A build that
/// publishes a new generation while this reads can remove a file between the manifest and the
/// file: read again then (a few times).
pub fn read_current(index_dir: &Path) -> Result<Option<IndexFiles>, ArchiveError> {
    let mut last = bad("The picture index is changing - try again");
    for _ in 0..4 {
        let Ok(text) = std::fs::read_to_string(index_dir.join(MANIFEST_NAME)) else {
            return Ok(None);
        };
        let front_m: Value =
            serde_json::from_str(&text).map_err(|_| bad("The picture index's manifest is damaged"))?;
        let shield_m: Option<Value> = std::fs::read_to_string(index_dir.join(SHIELD_MANIFEST))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok());
        let read = |name: &str| {
            std::fs::read(index_dir.join(name))
                .map_err(|_| bad("The picture index is changing - try again"))
        };
        match assemble(&front_m, shield_m.as_ref(), read) {
            Ok(files) => return Ok(Some(files)),
            Err(e) => last = e,
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    Err(last)
}

fn rows_manifest(rows: &Rows, ids_name: &str, items_key: &str, items_name: &str) -> Value {
    serde_json::json!({
        "count": rows.ids.len(),
        "ids": ids_name,
        items_key: items_name,
        "ids_sha256": sha256_hex(ids_text(rows).as_bytes()),
        format!("{items_key}_sha256"): sha256_hex(&rows.items),
    })
}

fn ids_text(rows: &Rows) -> String {
    let mut s = String::with_capacity(rows.ids.len() * 37);
    for id in &rows.ids {
        s.push_str(id);
        s.push('\n');
    }
    s
}

/// Write `files` as a zip to `out`.
pub fn write_archive<W: Write + Seek>(files: &IndexFiles, out: W) -> Result<(), String> {
    use zip::write::SimpleFileOptions;
    use zip::CompressionMethod;
    let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    // Fingerprints look like noise to a compressor: stored as they are
    let stored = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .large_file(false);
    let mut zip = zip::ZipWriter::new(out);
    let put = |zip: &mut zip::ZipWriter<W>, name: &str, data: &[u8], opts: SimpleFileOptions| {
        zip.start_file(name, opts).map_err(|e| format!("pack {name}: {e}"))?;
        zip.write_all(data).map_err(|e| format!("pack {name}: {e}"))
    };

    let mut front_m = rows_manifest(&files.front, "ids.txt", "hashes", "hashes.bin");
    front_m["descriptor"] = Value::from(HASH_DESCRIPTOR);
    front_m["hash_bytes"] = Value::from(HASH_BYTES);
    if let Some(ref built) = files.built {
        front_m["built"] = Value::from(built.as_str());
    }
    if let Some(ref backs) = files.backs {
        front_m["backs"] = rows_manifest(backs, "back_ids.txt", "hashes", "back_hashes.bin");
    }
    let pretty = |v: &Value| serde_json::to_vec_pretty(v).unwrap_or_default();
    put(&mut zip, MANIFEST_NAME, &pretty(&front_m), deflated)?;
    put(&mut zip, "ids.txt", ids_text(&files.front).as_bytes(), deflated)?;
    put(&mut zip, "hashes.bin", &files.front.items, stored)?;
    if let Some(ref backs) = files.backs {
        put(&mut zip, "back_ids.txt", ids_text(backs).as_bytes(), deflated)?;
        put(&mut zip, "back_hashes.bin", &backs.items, stored)?;
    }
    if let Some((ref shields, ref built)) = files.shields {
        let mut sm = rows_manifest(shields, "shields_ids.txt", "patches", "shields.bin");
        sm["descriptor"] = Value::from(SHIELD_DESCRIPTOR);
        sm["width"] = Value::from(PATCH_W);
        sm["height"] = Value::from(PATCH_H);
        if let Some(b) = built {
            sm["built"] = Value::from(b.as_str());
        }
        put(&mut zip, SHIELD_MANIFEST, &pretty(&sm), deflated)?;
        put(&mut zip, "shields_ids.txt", ids_text(shields).as_bytes(), deflated)?;
        put(&mut zip, "shields.bin", &shields.items, deflated)?;
    }
    zip.finish().map_err(|e| format!("pack the index: {e}"))?;
    Ok(())
}

/// The index in an uploaded zip, every check done before anything is changed.
pub fn read_archive<R: Read + Seek>(input: R) -> Result<IndexFiles, ArchiveError> {
    let not_index = || bad("This is not a picture index file, or it is damaged");
    let mut zip = zip::ZipArchive::new(input).map_err(|_| not_index())?;
    // Sizes from the zip's own directory, before unpacking anything
    let mut sizes = std::collections::HashMap::new();
    for i in 0..zip.len() {
        let f = zip.by_index_raw(i).map_err(|_| not_index())?;
        if f.is_dir() {
            continue;
        }
        let name = f.name().map_err(|_| not_index())?.to_string();
        if sizes.insert(name, f.size()).is_some() {
            return Err(not_index());
        }
    }
    let read_json = |zip: &mut zip::ZipArchive<R>, name: &str| -> Result<Option<Value>, ArchiveError> {
        match sizes.get(name) {
            None => Ok(None),
            Some(&n) if n > MAX_MANIFEST_BYTES => Err(not_index()),
            Some(_) => {
                let mut buf = Vec::new();
                zip.by_name(name)
                    .map_err(|_| not_index())?
                    .take(MAX_MANIFEST_BYTES)
                    .read_to_end(&mut buf)
                    .map_err(|_| not_index())?;
                serde_json::from_slice(&buf).map(Some).map_err(|_| not_index())
            }
        }
    };
    let front_m = read_json(&mut zip, MANIFEST_NAME)?.ok_or_else(not_index)?;
    let shield_m = read_json(&mut zip, SHIELD_MANIFEST)?;

    // Exactly the files the manifests name, and each of a size they allow
    let names = front_names(&front_m)?;
    let count = count_field(&front_m)?;
    let mut expected: Vec<(String, u64)> = vec![
        (MANIFEST_NAME.into(), MAX_MANIFEST_BYTES),
        (names.ids.clone(), (count * (MAX_ID_BYTES + 2)) as u64),
        (names.hashes.clone(), (count * HASH_BYTES) as u64),
    ];
    if let (Some((ids, hashes)), Some(bm)) = (&names.backs, front_m.get("backs")) {
        let n = count_field(bm)?;
        expected.push((ids.clone(), (n * (MAX_ID_BYTES + 2)) as u64));
        expected.push((hashes.clone(), (n * HASH_BYTES) as u64));
    }
    if let Some(ref sm) = shield_m {
        let (ids, patches) = shield_names(sm)?;
        let n = count_field(sm)?;
        expected.push((SHIELD_MANIFEST.into(), MAX_MANIFEST_BYTES));
        expected.push((ids, (n * (MAX_ID_BYTES + 2)) as u64));
        expected.push((patches, (n * PATCH_BYTES) as u64));
    }
    let expected_names: HashSet<&str> = expected.iter().map(|(n, _)| n.as_str()).collect();
    if expected_names.len() != expected.len()
        || sizes.len() != expected.len()
        || sizes.keys().any(|k| !expected_names.contains(k.as_str()))
    {
        return Err(bad("This picture index file is not complete"));
    }
    if expected.iter().any(|(n, max)| sizes[n] > *max) {
        return Err(bad("This picture index file is not complete"));
    }
    let read = |name: &str| -> Result<Vec<u8>, ArchiveError> {
        let limit = sizes[name];
        let mut buf = Vec::with_capacity(limit as usize);
        zip.by_name(name)
            .map_err(|_| not_index())?
            .take(limit)
            .read_to_end(&mut buf)
            .map_err(|_| not_index())?; // the zip's own CRC is checked here
        Ok(buf)
    };
    assemble(&front_m, shield_m.as_ref(), read)
}

fn same_rows(a: &Rows, b: &Rows) -> bool {
    a.ids == b.ids && a.items == b.items
}

/// Replace the index in `index_dir` with `new`: the one in use saved first as the backup
/// (`data_dir/BACKUP_NAME`), then published as a new generation. The caller holds the index
/// (`IndexUpdater::exclusive`) and reloads the reading engine after. When the backup cannot be
/// written, nothing is changed. Shields: kept as they are when the file has none.
pub fn import(data_dir: &Path, index_dir: &Path, new: &IndexFiles) -> Result<Imported, String> {
    let current = read_current(index_dir).ok().flatten();
    let result = |unchanged: bool, backup: bool| Imported {
        count: new.count(),
        backs: new.backs.as_ref().map_or(0, |b| b.ids.len()),
        shields: new.shields.as_ref().map(|(s, _)| s.ids.len()),
        built: new.built.clone(),
        unchanged,
        backup,
    };
    if let Some(ref cur) = current {
        let same_backs = match (&cur.backs, &new.backs) {
            (Some(a), Some(b)) => same_rows(a, b),
            (None, None) => true,
            _ => false,
        };
        let same_shields = match (&cur.shields, &new.shields) {
            (_, None) => true,
            (Some((a, _)), Some((b, _))) => same_rows(a, b),
            (None, Some(_)) => false,
        };
        if same_rows(&cur.front, &new.front) && same_backs && same_shields {
            // The index already in use: no backup, which would replace the good older copy with this
            return Ok(result(true, false));
        }
    }
    let backup = match current {
        Some(ref cur) => {
            save_backup(data_dir, cur)?;
            true
        }
        None => false,
    };
    let to_entries = |rows: &Rows| -> Vec<(String, [u8; HASH_BYTES])> {
        rows.ids
            .iter()
            .zip(rows.items.chunks_exact(HASH_BYTES))
            .map(|(id, h)| {
                let mut fp = [0u8; HASH_BYTES];
                fp.copy_from_slice(h);
                (id.clone(), fp)
            })
            .collect()
    };
    if let Some((ref shields, ref built)) = new.shields {
        let entries: Vec<(String, Vec<u8>)> = shields
            .ids
            .iter()
            .zip(shields.items.chunks_exact(PATCH_BYTES))
            .map(|(id, p)| (id.clone(), p.to_vec()))
            .collect();
        write_shield_index_generation_built(index_dir, &entries, built.as_deref())?;
    }
    let backs = new.backs.as_ref().map(to_entries).unwrap_or_default();
    write_image_index_generation_built(index_dir, &to_entries(&new.front), &backs, new.built.as_deref())?;
    Ok(result(false, backup))
}

pub fn backup_path(data_dir: &Path) -> PathBuf {
    data_dir.join(BACKUP_NAME)
}

/// Write the backup whole or not at all (a temporary name, on disk, then renamed over it).
fn save_backup(data_dir: &Path, files: &IndexFiles) -> Result<(), String> {
    let path = backup_path(data_dir);
    let tmp = path.with_extension("zip.tmp");
    let write = || -> Result<(), String> {
        let file = std::fs::File::create(&tmp).map_err(|e| format!("save the backup: {e}"))?;
        write_archive(files, std::io::BufWriter::new(&file))?;
        file.sync_all().map_err(|e| format!("save the backup: {e}"))?;
        std::fs::rename(&tmp, &path).map_err(|e| format!("save the backup: {e}"))
    };
    write().inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// `(count, built)` of the backup, or `None` when there is none or it is not a readable index.
pub fn backup_info(data_dir: &Path) -> Option<(usize, Option<String>)> {
    let file = std::fs::File::open(backup_path(data_dir)).ok()?;
    let files = read_archive(std::io::BufReader::new(file)).ok()?;
    Some((files.count(), files.built))
}
