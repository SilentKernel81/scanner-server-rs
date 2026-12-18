//! A user's backups: the paper collection (with decks, trades, the scanned cards and the review
//! queue - all in `collection.db`), the Arena collection, other people's collections and the buy
//! list (`others.db`), and the capture photos.
//!
//! One folder per backup in `users/<id>/backups/<backup id>/`:
//! - `info.json`: when, why, and what it holds
//! - `collection.db`, `arena_inventory.db`, `others.db` (the last two when the user has them):
//!   consistent SQLite copies
//! - `captures/`, `captures_full/`: the photos, as hard links (no extra space; they stay when
//!   the app prunes its own copies)
//!
//! Backups made before this format are a single `<backup id>.db` (the collection only), with
//! its `<backup id>.json`; they are still listed, restored and downloaded.
//!
//! The functions that change the live databases (restore) must run while the caller holds the
//! maintenance gate alone (`maintenance::exclusive`).

use crate::db::DbError;
use crate::files::{self, RemoveOnDrop, ZipIn, ZipOut};
use crate::user_store::UserStore;
use rusqlite::{Connection, DatabaseName};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};

pub const FORMAT: u32 = 2;
const INFO: &str = "info.json";
const COLLECTION: &str = "collection.db";
const ARENA: &str = "arena_inventory.db";
const OTHERS: &str = "others.db";
const PHOTO_DIRS: [&str; 2] = ["captures", "captures_full"];
/// Backups made before a restore that are kept; the user's own are kept until deleted.
pub const KEEP_AUTOMATIC: usize = 5;
/// Scheduled backups kept.
pub const KEEP_SCHEDULED: usize = 7;
/// An uploaded backup, unpacked (a 4,600-card collection with both photo sizes is ~800 MB).
pub const UPLOAD_MAX_BYTES: u64 = 8 * 1024 * 1024 * 1024;
const UPLOAD_MAX_FILES: usize = 400_000;
const MAX_INFO_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Made by the user (or an admin's "back up everyone"): kept until deleted.
    #[default]
    Manual,
    /// Made before a restore, so it can be taken back.
    Automatic,
    /// Made on the schedule.
    Scheduled,
}

#[derive(Debug, Clone, Serialize)]
pub struct BackupInfo {
    pub id: String,
    pub note: String,
    pub created_at: String,
    pub kind: Kind,
    /// Cards in the paper collection (copies).
    pub cards: i64,
    pub decks: i64,
    /// Cards in the Arena collection (copies); `null`: the backup has no Arena part.
    pub arena: Option<i64>,
    pub photos: u64,
    /// The databases' size (the photos are links to the ones in use).
    pub bytes: u64,
    /// 1: a single `.db` (the collection only); 2: a folder.
    pub format: u32,
    /// What the databases hold, as one hash (`fingerprint`): a scheduled backup is not made
    /// when the newest backup holds the same.
    #[serde(skip)]
    pub fingerprint: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct BackupMeta {
    #[serde(default)]
    format: u32,
    note: String,
    created_at: String,
    #[serde(default)]
    kind: Kind,
    cards: i64,
    decks: i64,
    #[serde(default)]
    arena: Option<i64>,
    #[serde(default)]
    photos: u64,
    #[serde(default)]
    fingerprint: Option<String>,
}

fn valid_backup_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn backups_dir(store: &UserStore) -> PathBuf {
    store.root.join("backups")
}

fn bad(msg: impl Into<String>) -> DbError {
    DbError::BadRequest(msg.into())
}

/// Where a backup is kept.
enum Stored {
    Folder(PathBuf),
    /// The format before folders: `<id>.db`.
    OldFile(PathBuf),
}

impl Stored {
    fn collection(&self) -> PathBuf {
        match self {
            Stored::Folder(dir) => dir.join(COLLECTION),
            Stored::OldFile(path) => path.clone(),
        }
    }

    fn arena(&self) -> Option<PathBuf> {
        match self {
            Stored::Folder(dir) => Some(dir.join(ARENA)).filter(|p| p.is_file()),
            Stored::OldFile(_) => None,
        }
    }

    fn others(&self) -> Option<PathBuf> {
        match self {
            Stored::Folder(dir) => Some(dir.join(OTHERS)).filter(|p| p.is_file()),
            Stored::OldFile(_) => None,
        }
    }
}

fn locate(store: &UserStore, backup_id: &str) -> Result<Stored, DbError> {
    if !valid_backup_id(backup_id) {
        return Err(bad("invalid backup id"));
    }
    let bdir = backups_dir(store);
    let folder = bdir.join(backup_id);
    if folder.join(COLLECTION).is_file() {
        return Ok(Stored::Folder(folder));
    }
    let old = bdir.join(format!("{backup_id}.db"));
    if old.is_file() {
        return Ok(Stored::OldFile(old));
    }
    Err(DbError::NotFound)
}

/// A new backup's id: its time to the millisecond, so ids sort as the backups were made (the
/// pruning of automatic and scheduled ones goes by that order).
fn new_backup_id(bdir: &Path) -> String {
    let base = chrono::Utc::now().format("%Y-%m-%d_%H-%M-%S-%3f").to_string();
    let mut id = base.clone();
    let mut n = 1u32;
    while bdir.join(&id).exists() || bdir.join(format!("{id}.db")).exists() {
        id = format!("{base}_{n}");
        n += 1;
    }
    id
}

fn count(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |r| r.get(0)).unwrap_or(0)
}

/// (cards, decks) in a collection database.
fn collection_counts(path: &Path) -> (i64, i64) {
    match Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) {
        Ok(conn) => (
            count(&conn, "SELECT COALESCE(SUM(quantity), 0) FROM inventory"),
            count(&conn, "SELECT COUNT(*) FROM decks"),
        ),
        Err(_) => (0, 0),
    }
}

fn arena_cards(path: &Path) -> i64 {
    match Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) {
        Ok(conn) => count(&conn, "SELECT COALESCE(SUM(quantity), 0) FROM inventory"),
        Err(_) => 0,
    }
}

/// Imported collections and buy-list rows in an `others.db`.
fn others_rows(path: &Path) -> i64 {
    match Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) {
        Ok(conn) => {
            count(&conn, "SELECT COUNT(*) FROM other_collections") + count(&conn, "SELECT COUNT(*) FROM buy_list")
        }
        Err(_) => 0,
    }
}

/// The databases a backup folder's fingerprint is made of: `others.db` only when there is one,
/// so a backup of a user without it keeps the print it had.
fn printed(dir: &Path) -> Vec<PathBuf> {
    let mut dbs = vec![dir.join(COLLECTION), dir.join(ARENA)];
    if dir.join(OTHERS).is_file() {
        dbs.push(dir.join(OTHERS));
    }
    dbs
}

fn fsize(p: &Path) -> u64 {
    fs::metadata(p).map(|m| m.len()).unwrap_or(0)
}

/// Back up what the user has now.
pub fn create_backup(store: &UserStore, note: &str) -> Result<BackupInfo, DbError> {
    create_backup_kind(store, note, Kind::Manual, None)
}

/// Back up what the user has now, as `kind`. `keep`: a backup that must not be cleared away
/// to make room for this one (the one about to be restored may be the oldest automatic one).
pub fn create_backup_kind(
    store: &UserStore,
    note: &str,
    kind: Kind,
    keep: Option<&str>,
) -> Result<BackupInfo, DbError> {
    make(store, note, kind, keep, false)?.ok_or(DbError::NotFound)
}

/// The backup made on the schedule - or none when there is nothing to keep (no cards, decks
/// or Arena cards) or nothing has changed since the newest backup of any kind. Without that,
/// the schedule would push out the last good backups with copies of the same state: seven
/// hourly ones made after a mistake would all hold it.
pub fn create_scheduled(store: &UserStore) -> Result<Option<BackupInfo>, DbError> {
    make(store, "Scheduled", Kind::Scheduled, None, true)
}

fn make(
    store: &UserStore,
    note: &str,
    kind: Kind,
    keep: Option<&str>,
    only_if_changed: bool,
) -> Result<Option<BackupInfo>, DbError> {
    store
        .ensure_dirs()
        .map_err(|e| bad(format!("cannot create user dirs: {e}")))?;
    let bdir = backups_dir(store);
    fs::create_dir_all(&bdir).map_err(|e| bad(format!("cannot create backups dir: {e}")))?;
    // The collection exists and is migrated before it is copied
    let _ = crate::collection_db::CollectionDb::open(&store.collection_db())?;

    let id = new_backup_id(&bdir);
    // Made beside the others and moved into place when complete: a backup cut off half way
    // is never listed
    let work = bdir.join(format!(".{id}.{}.tmp", uuid::Uuid::new_v4().simple()));
    fs::create_dir(&work).map_err(|e| bad(format!("cannot create the backup: {e}")))?;
    let cleanup = RemoveOnDrop(work.clone());

    files::snapshot_sqlite(&store.collection_db(), &work.join(COLLECTION)).map_err(bad)?;
    let live_arena = store.arena_inventory_db();
    let arena = if live_arena.is_file() {
        files::snapshot_sqlite(&live_arena, &work.join(ARENA)).map_err(bad)?;
        Some(arena_cards(&work.join(ARENA)))
    } else {
        None
    };
    let live_others = store.others_db();
    if live_others.is_file() {
        files::snapshot_sqlite(&live_others, &work.join(OTHERS)).map_err(bad)?;
    }
    // The photos after the databases: a photo is saved before the row that names it, so every
    // photo the copies name is there already
    let mut photos = 0u64;
    for dir in PHOTO_DIRS {
        let found = files::photos_in(&store.root.join(dir));
        if found.is_empty() {
            continue;
        }
        fs::create_dir(work.join(dir)).map_err(|e| bad(format!("cannot create the backup: {e}")))?;
        for (name, path) in found {
            // A photo pruned between the listing and here is simply not in it
            if files::link_or_copy(&path, &work.join(dir).join(&name)).is_ok() {
                photos += 1;
            }
        }
    }

    let (cards, decks) = collection_counts(&work.join(COLLECTION));
    let print = fingerprint(&printed(&work));
    if only_if_changed {
        if cards == 0 && decks == 0 && arena.unwrap_or(0) == 0 && others_rows(&work.join(OTHERS)) == 0 {
            return Ok(None);
        }
        let newest = list_backups(store)?.into_iter().next();
        if newest.is_some_and(|b| b.fingerprint.as_deref() == Some(print.as_str())) {
            return Ok(None);
        }
    }
    let meta = BackupMeta {
        format: FORMAT,
        fingerprint: Some(print),
        note: note.trim().chars().take(120).collect(),
        created_at: chrono::Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string(),
        kind,
        cards,
        decks,
        arena,
        photos,
    };
    fs::write(
        work.join(INFO),
        serde_json::to_string_pretty(&meta).unwrap_or_default(),
    )
    .map_err(|e| bad(format!("cannot write the backup: {e}")))?;
    fs::rename(&work, bdir.join(&id)).map_err(|e| bad(format!("cannot keep the backup: {e}")))?;
    cleanup.disarm();

    if kind != Kind::Manual {
        let limit = if kind == Kind::Automatic {
            KEEP_AUTOMATIC
        } else {
            KEEP_SCHEDULED
        };
        let mut same: Vec<_> = list_backups(store)?
            .into_iter()
            .filter(|b| b.kind == kind)
            .collect();
        same.sort_by(|a, b| b.id.cmp(&a.id));
        for old in same.into_iter().skip(limit) {
            if Some(old.id.as_str()) != keep && old.id != id {
                let _ = delete_backup(store, &old.id);
            }
        }
    }
    info_of(store, &id).map(Some)
}

/// One hash of every row of every table in these databases (those that exist): equal for two
/// copies of the same content, whatever SQLite's file layout.
fn fingerprint(dbs: &[PathBuf]) -> String {
    use rusqlite::types::ValueRef;
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    for path in dbs {
        h.update(path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
        let Ok(conn) = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) else {
            h.update(b"\0absent");
            continue;
        };
        let tables: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name")
            .and_then(|mut st| st.query_map([], |r| r.get(0))?.collect())
            .unwrap_or_default();
        for table in tables {
            h.update(b"\0table\0");
            h.update(table.as_bytes());
            let quoted = table.replace('"', "\"\"");
            let mut stmt = match conn.prepare(&format!("SELECT * FROM \"{quoted}\" ORDER BY rowid")) {
                Ok(st) => st,
                Err(_) => match conn.prepare(&format!("SELECT * FROM \"{quoted}\"")) {
                    Ok(st) => st,
                    Err(_) => continue,
                },
            };
            let cols = stmt.column_count();
            let Ok(mut rows) = stmt.query([]) else { continue };
            while let Ok(Some(row)) = rows.next() {
                h.update(b"\0row");
                for i in 0..cols {
                    match row.get_ref(i) {
                        Ok(ValueRef::Null) | Err(_) => h.update(b"n"),
                        Ok(ValueRef::Integer(v)) => {
                            h.update(b"i");
                            h.update(v.to_le_bytes());
                        }
                        Ok(ValueRef::Real(v)) => {
                            h.update(b"r");
                            h.update(v.to_le_bytes());
                        }
                        Ok(ValueRef::Text(t)) => {
                            h.update(b"t");
                            h.update((t.len() as u64).to_le_bytes());
                            h.update(t);
                        }
                        Ok(ValueRef::Blob(b)) => {
                            h.update(b"b");
                            h.update((b.len() as u64).to_le_bytes());
                            h.update(b);
                        }
                    }
                }
            }
        }
    }
    hex::encode(h.finalize())
}

fn info_of(store: &UserStore, backup_id: &str) -> Result<BackupInfo, DbError> {
    list_backups(store)?
        .into_iter()
        .find(|b| b.id == backup_id)
        .ok_or(DbError::NotFound)
}

pub fn list_backups(store: &UserStore) -> Result<Vec<BackupInfo>, DbError> {
    let bdir = backups_dir(store);
    if !bdir.is_dir() {
        return Ok(Vec::new());
    }
    let mut list = Vec::new();
    let entries = fs::read_dir(&bdir).map_err(|e| bad(format!("cannot read backups dir: {e}")))?;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if path.is_dir() {
            // A folder backup (half-made ones start with a dot and are never valid ids)
            if !valid_backup_id(&name) || !path.join(COLLECTION).is_file() {
                continue;
            }
            let meta: Option<BackupMeta> = fs::read_to_string(path.join(INFO))
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok());
            let Some(m) = meta else {
                tracing::warn!("Backup {} has no readable info.json; skipped", path.display());
                continue;
            };
            list.push(BackupInfo {
                id: name,
                note: m.note,
                created_at: m.created_at,
                kind: m.kind,
                cards: m.cards,
                decks: m.decks,
                arena: m.arena,
                photos: m.photos,
                bytes: fsize(&path.join(COLLECTION)) + fsize(&path.join(ARENA)) + fsize(&path.join(OTHERS)),
                format: FORMAT,
                fingerprint: m.fingerprint,
            });
        } else if let Some(id) = name.strip_suffix(".db") {
            if !valid_backup_id(id) {
                continue;
            }
            let meta: Option<BackupMeta> = fs::read_to_string(bdir.join(format!("{id}.json")))
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok());
            let (note, created_at, cards, decks) = match meta {
                Some(m) => (m.note, m.created_at, m.cards, m.decks),
                None => (String::new(), id.to_string(), 0, 0),
            };
            list.push(BackupInfo {
                id: id.to_string(),
                note,
                created_at,
                kind: Kind::Manual,
                cards,
                decks,
                arena: None,
                photos: 0,
                bytes: fsize(&path),
                format: 1,
                fingerprint: None,
            });
        }
    }
    list.sort_by(|a, b| b.id.cmp(&a.id));
    Ok(list)
}

/// What a restore did.
#[derive(Debug, Clone, Serialize)]
pub struct Restored {
    pub restored: BackupInfo,
    /// The backup made of what was there before, to take the restore back.
    pub previous: BackupInfo,
}

/// Put a database's content in place of a live one's, through SQLite (the backup API): a
/// connection that has the live file open sees the new content, where swapping the file
/// under it would leave it writing into the old one.
fn restore_db(source: &Path, live: &Path) -> Result<(), String> {
    if !live.is_file() {
        let tmp = live.with_extension("db.restore_tmp");
        fs::copy(source, &tmp).map_err(|e| e.to_string())?;
        return fs::rename(&tmp, live).map_err(|e| e.to_string());
    }
    let mut conn = Connection::open(live).map_err(|e| e.to_string())?;
    let _ = conn.busy_timeout(std::time::Duration::from_secs(10));
    conn.restore(DatabaseName::Main, source, None::<fn(rusqlite::backup::Progress)>)
        .map_err(|e| e.to_string())
}

/// Put the user's data back as it was in a backup. What is there now is backed up first, so a
/// restore can be taken back; a backup without an Arena part leaves the Arena collection as it
/// is (it was made before there was one). Photos deleted since come back; none are removed.
/// The caller holds the maintenance gate alone.
pub fn restore_backup(store: &UserStore, backup_id: &str) -> Result<Restored, DbError> {
    let stored = locate(store, backup_id)?;
    // Checked before anything changes
    files::check_sqlite(&stored.collection(), "inventory")
        .map_err(|e| bad(format!("This backup cannot be restored: the collection in it is {e}")))?;
    if let Some(arena) = stored.arena() {
        files::check_sqlite(&arena, "inventory").map_err(|e| {
            bad(format!("This backup cannot be restored: the Arena collection in it is {e}"))
        })?;
    }
    if let Some(others) = stored.others() {
        files::check_sqlite(&others, "other_collections").map_err(|e| {
            bad(format!("This backup cannot be restored: the other people's collections in it are {e}"))
        })?;
    }
    let restored = info_of(store, backup_id)?;
    let previous = create_backup_kind(
        store,
        &format!("Before restoring {}", backup_id.replace('_', " ")),
        Kind::Automatic,
        Some(backup_id),
    )?;

    let stopped = |what: &str, e: String| {
        bad(format!(
            "The restore stopped part way ({what}: {e}); what was there before is in the backup \"{}\"",
            previous.note
        ))
    };
    restore_db(&stored.collection(), &store.collection_db())
        .map_err(|e| stopped("collection", e))?;
    // Migrated now, so a backup from an older version is used as this one expects
    crate::collection_db::CollectionDb::open(&store.collection_db())?;
    if let Some(arena) = stored.arena() {
        restore_db(&arena, &store.arena_inventory_db()).map_err(|e| stopped("Arena collection", e))?;
    }
    // A backup made before others.db was backed up leaves the live one as it is (as Arena)
    if let Some(others) = stored.others() {
        restore_db(&others, &store.others_db()).map_err(|e| stopped("other people's collections", e))?;
    }
    if let Stored::Folder(ref dir) = stored {
        for sub in PHOTO_DIRS {
            let found = files::photos_in(&dir.join(sub));
            if found.is_empty() {
                continue;
            }
            let live = store.root.join(sub);
            let _ = fs::create_dir_all(&live);
            for (name, path) in found {
                let _ = files::link_or_copy(&path, &live.join(name));
            }
        }
    }
    tracing::info!(
        "User {}: restored backup {backup_id} (the state before it: backup {})",
        store.user_id,
        previous.id
    );
    Ok(Restored { restored, previous })
}

pub fn delete_backup(store: &UserStore, backup_id: &str) -> Result<(), DbError> {
    match locate(store, backup_id)? {
        Stored::Folder(dir) => {
            fs::remove_dir_all(&dir).map_err(|e| bad(format!("cannot delete the backup: {e}")))?;
        }
        Stored::OldFile(path) => {
            let _ = fs::remove_file(&path);
            let _ = fs::remove_file(path.with_extension("json"));
        }
    }
    Ok(())
}

/// A file to download for a backup: (path, file name, whether it is a temporary the caller
/// removes once sent). A folder backup is packed into a zip; an old one is its `.db`.
pub fn backup_download(store: &UserStore, backup_id: &str) -> Result<(PathBuf, String, bool), DbError> {
    match locate(store, backup_id)? {
        Stored::OldFile(path) => Ok((path, format!("collection-{backup_id}.db"), false)),
        Stored::Folder(dir) => {
            let tmp = backups_dir(store).join(format!(".{backup_id}.{}.zip.tmp", uuid::Uuid::new_v4().simple()));
            let cleanup = RemoveOnDrop(tmp.clone());
            let pack = || -> std::io::Result<()> {
                let mut zip = ZipOut::create(&tmp)?;
                zip.file(INFO, &dir.join(INFO), true)?;
                zip.file(COLLECTION, &dir.join(COLLECTION), true)?;
                for db in [ARENA, OTHERS] {
                    if dir.join(db).is_file() {
                        zip.file(db, &dir.join(db), true)?;
                    }
                }
                for sub in PHOTO_DIRS {
                    for (name, path) in files::photos_in(&dir.join(sub)) {
                        zip.file(&format!("{sub}/{name}"), &path, false)?;
                    }
                }
                zip.finish()
            };
            pack().map_err(|e| bad(format!("cannot pack the backup: {e}")))?;
            cleanup.disarm();
            Ok((tmp, format!("scanner-backup-{backup_id}.zip"), true))
        }
    }
}

fn safe_upload_name(filename: &str) -> String {
    filename
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ' '))
        .take(60)
        .collect::<String>()
        .trim()
        .to_string()
}

/// Take in a backup file from outside - a zip downloaded from this server or another one, or a
/// single `.db` (the older format) - and add it to the list. Nothing in it is trusted: only
/// the expected names, photos with plain names, a size limit on what it unpacks to, and
/// databases that read as the right kind. It counts as made by hand. Returns its id.
pub fn add_uploaded_backup(store: &UserStore, upload: &Path, filename: &str) -> Result<String, DbError> {
    store
        .ensure_dirs()
        .map_err(|e| bad(format!("cannot create user dirs: {e}")))?;
    let bdir = backups_dir(store);
    fs::create_dir_all(&bdir).map_err(|e| bad(format!("cannot create backups dir: {e}")))?;
    let work = bdir.join(format!(".upload.{}.tmp", uuid::Uuid::new_v4().simple()));
    fs::create_dir(&work).map_err(|e| bad(format!("cannot keep the upload: {e}")))?;
    let cleanup = RemoveOnDrop(work.clone());

    let mut head = [0u8; 16];
    let n = fs::File::open(upload)
        .and_then(|mut f| f.read(&mut head))
        .map_err(|e| bad(format!("cannot read the upload: {e}")))?;
    let mut original_note = None;
    if n == 16 && &head == b"SQLite format 3\0" {
        fs::copy(upload, work.join(COLLECTION)).map_err(|e| bad(format!("cannot keep the upload: {e}")))?;
    } else {
        let f = fs::File::open(upload).map_err(|e| bad(format!("cannot read the upload: {e}")))?;
        original_note = unpack_backup_zip(std::io::BufReader::new(f), &work)?;
    }
    files::check_sqlite(&work.join(COLLECTION), "inventory")
        .map_err(|e| bad(format!("This backup file's collection is {e}")))?;
    if work.join(ARENA).is_file() {
        files::check_sqlite(&work.join(ARENA), "inventory")
            .map_err(|e| bad(format!("This backup file's Arena collection is {e}")))?;
    }
    if work.join(OTHERS).is_file() {
        files::check_sqlite(&work.join(OTHERS), "other_collections")
            .map_err(|e| bad(format!("This backup file's other people's collections are {e}")))?;
    }

    let (cards, decks) = collection_counts(&work.join(COLLECTION));
    let arena = work.join(ARENA).is_file().then(|| arena_cards(&work.join(ARENA)));
    let photos = PHOTO_DIRS
        .iter()
        .map(|d| files::photos_in(&work.join(d)).len() as u64)
        .sum();
    let name = safe_upload_name(filename);
    let mut note = if name.is_empty() {
        "Uploaded".to_string()
    } else {
        format!("Uploaded ({name})")
    };
    if let Some(orig) = original_note.filter(|s| !s.is_empty()) {
        note = format!("{note}: {orig}");
    }
    let meta = BackupMeta {
        format: FORMAT,
        fingerprint: Some(fingerprint(&printed(&work))),
        note: note.chars().take(120).collect(),
        created_at: chrono::Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string(),
        kind: Kind::Manual,
        cards,
        decks,
        arena,
        photos,
    };
    fs::write(work.join(INFO), serde_json::to_string_pretty(&meta).unwrap_or_default())
        .map_err(|e| bad(format!("cannot keep the upload: {e}")))?;
    let id = new_backup_id(&bdir);
    fs::rename(&work, bdir.join(&id)).map_err(|e| bad(format!("cannot keep the upload: {e}")))?;
    cleanup.disarm();
    Ok(id)
}

/// Unpack a backup zip into `work`; returns the note it was made with.
fn unpack_backup_zip<R: Read + Seek>(input: R, work: &Path) -> Result<Option<String>, DbError> {
    let not_backup = || bad("This is not a backup file (a zip or .db downloaded from Backups is expected)");
    let mut zip = ZipIn::open(input).ok_or_else(not_backup)?;
    if zip.sizes.keys().any(|n| n.ends_with("/backup.db") || n == "backup.db") {
        return Err(bad(
            "This is a backup from the old Python server; it cannot be restored here. \
             Move its collection over by starting this server on the old data folder instead",
        ));
    }
    if !zip.sizes.contains_key(COLLECTION) {
        return Err(not_backup());
    }
    if zip.sizes.len() > UPLOAD_MAX_FILES || zip.total() > UPLOAD_MAX_BYTES {
        return Err(bad("This backup file is too big"));
    }
    // Every name is one this format has: nothing can be written outside the backup's folder
    let mut plan = Vec::new();
    for name in zip.sizes.keys() {
        match name.as_str() {
            INFO => {}
            COLLECTION | ARENA | OTHERS => plan.push((name.clone(), work.join(name))),
            other => {
                let photo = other.split_once('/').filter(|(dir, file)| {
                    PHOTO_DIRS.contains(dir) && files::is_photo_name(file)
                });
                match photo {
                    Some((dir, file)) => plan.push((name.clone(), work.join(dir).join(file))),
                    None => return Err(bad(format!("This backup file holds something unexpected: \"{}\"", other.chars().take(80).collect::<String>()))),
                }
            }
        }
    }
    let note = zip
        .read_small(INFO, MAX_INFO_BYTES)
        .ok()
        .and_then(|b| serde_json::from_slice::<BackupMeta>(&b).ok())
        .map(|m| m.note);
    for (name, dest) in plan {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| bad(format!("cannot keep the upload: {e}")))?;
        }
        zip.extract(&name, &dest)
            .map_err(|e| bad(format!("This backup file is damaged ({e})")))?;
    }
    Ok(note)
}
