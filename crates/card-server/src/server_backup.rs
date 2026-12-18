//! The whole server in one zip: what it takes to stand the server up again elsewhere.
//!
//! In it:
//! - `server-backup.json`: when, and what is in it
//! - `server.db`: accounts, sessions, stations and their tokens, shares, server settings
//! - `users/<id>/collection.db`, `users/<id>/arena_inventory.db`, `users/<id>/others.db`: each user's data
//! - `users/<id>/captures/`, `users/<id>/captures_full/`: their capture photos
//! - `image_index.zip`: the picture index, as the admin page exports it
//!
//! Not in it, because it can be downloaded again: the card catalog (`cards_database.db`,
//! ~270 MB), the shop prices, the web cache (`web_cache.db`). Also not the users' own backups (they would
//! nest), nor the previous picture index, nor logs.
//!
//! It is taken in two steps. [`snapshot`] runs while the maintenance gate is held alone (no
//! write in flight): consistent copies of the databases and hard links to the photos, into a
//! folder - seconds. [`pack`] then zips that folder with the gate let go. [`restore`] is
//! offline: it fills an empty data folder, holding the instance lock, before a server starts
//! on it.

use crate::files::{self, RemoveOnDrop, ZipIn, ZipOut};
use crate::instance;
use crate::reading::index_archive;
use crate::user_store::UserStore;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::BufReader;
use std::path::{Path, PathBuf};

pub const FORMAT: u32 = 1;
pub const INFO: &str = "server-backup.json";
const SERVER_DB: &str = "server.db";
const INDEX_ZIP: &str = "image_index.zip";
/// Each user's databases and the table that tells one is whole.
const USER_DBS: [(&str, &str); 3] = [
    ("collection.db", "inventory"),
    ("arena_inventory.db", "inventory"),
    ("others.db", "other_collections"),
];
const PHOTO_DIRS: [&str; 2] = ["captures", "captures_full"];
/// A backup unpacks to at most this much, in at most this many files.
pub const MAX_BYTES: u64 = 256 * 1024 * 1024 * 1024;
const MAX_FILES: usize = 4_000_000;
const MAX_INFO_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserPart {
    pub id: String,
    pub username: String,
    pub cards: i64,
    pub arena: Option<i64>,
    pub photos: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerBackupInfo {
    pub format: u32,
    pub server: String,
    pub created_at: String,
    pub users: Vec<UserPart>,
    /// Printings in the picture index (`None`: the server had none).
    pub index_printings: Option<usize>,
}

fn sum_quantity(db: &Path) -> i64 {
    rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .and_then(|c| c.query_row("SELECT COALESCE(SUM(quantity), 0) FROM inventory", [], |r| r.get(0)))
        .unwrap_or(0)
}

/// Step one, with the maintenance gate held alone: the databases and the photos of `data_dir`
/// into the empty folder `staging`.
pub fn snapshot(data_dir: &Path, staging: &Path) -> Result<ServerBackupInfo, String> {
    fs::create_dir_all(staging).map_err(|e| format!("cannot create {}: {e}", staging.display()))?;
    files::snapshot_sqlite(&data_dir.join(SERVER_DB), &staging.join(SERVER_DB))?;

    // The users the copy of server.db knows: an account's folder goes with the account
    let users: Vec<(String, String)> = {
        let conn = rusqlite::Connection::open(staging.join(SERVER_DB)).map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare("SELECT id, username FROM users ORDER BY created_at")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| e.to_string())?;
        rows.filter_map(Result::ok).collect()
    };

    let mut parts = Vec::new();
    for (id, username) in users {
        let Ok(store) = UserStore::for_user(data_dir, &id) else {
            continue;
        };
        let out = staging.join("users").join(&id);
        fs::create_dir_all(&out).map_err(|e| e.to_string())?;
        let mut part = UserPart {
            id: id.clone(),
            username,
            cards: 0,
            arena: None,
            photos: 0,
        };
        for (name, _) in USER_DBS {
            let live = store.root.join(name);
            if live.is_file() {
                files::snapshot_sqlite(&live, &out.join(name))?;
            }
        }
        if out.join("collection.db").is_file() {
            part.cards = sum_quantity(&out.join("collection.db"));
        }
        if out.join("arena_inventory.db").is_file() {
            part.arena = Some(sum_quantity(&out.join("arena_inventory.db")));
        }
        // After the databases: every photo their rows name was saved before the row
        for dir in PHOTO_DIRS {
            let found = files::photos_in(&store.root.join(dir));
            if found.is_empty() {
                continue;
            }
            fs::create_dir_all(out.join(dir)).map_err(|e| e.to_string())?;
            for (name, path) in found {
                if files::link_or_copy(&path, &out.join(dir).join(&name)).is_ok() {
                    part.photos += 1;
                }
            }
        }
        parts.push(part);
    }
    Ok(ServerBackupInfo {
        format: FORMAT,
        server: "card-server-rs".into(),
        created_at: chrono::Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string(),
        users: parts,
        index_printings: None,
    })
}

/// Step two, without the gate: the picture index added (read as one consistent generation),
/// and the whole written to the zip `out`.
pub fn pack(data_dir: &Path, staging: &Path, mut info: ServerBackupInfo, out: &Path) -> Result<ServerBackupInfo, String> {
    let index = index_archive::read_current(&data_dir.join("image_index")).map_err(|e| e.0)?;
    if let Some(ref files) = index {
        let f = fs::File::create(staging.join(INDEX_ZIP)).map_err(|e| e.to_string())?;
        index_archive::write_archive(files, std::io::BufWriter::new(f))?;
        info.index_printings = Some(files.count());
    }
    let pack = || -> std::io::Result<()> {
        let mut zip = ZipOut::create(out)?;
        zip.bytes(INFO, serde_json::to_string_pretty(&info).unwrap_or_default().as_bytes())?;
        zip.file(SERVER_DB, &staging.join(SERVER_DB), true)?;
        if staging.join(INDEX_ZIP).is_file() {
            zip.file(INDEX_ZIP, &staging.join(INDEX_ZIP), false)?;
        }
        for user in &info.users {
            let dir = staging.join("users").join(&user.id);
            for (name, _) in USER_DBS {
                if dir.join(name).is_file() {
                    zip.file(&format!("users/{}/{name}", user.id), &dir.join(name), true)?;
                }
            }
            for sub in PHOTO_DIRS {
                for (name, path) in files::photos_in(&dir.join(sub)) {
                    zip.file(&format!("users/{}/{sub}/{name}", user.id), &path, false)?;
                }
            }
        }
        zip.finish()
    };
    pack().map_err(|e| format!("cannot write the backup: {e}"))?;
    Ok(info)
}

/// Both steps for a caller that already holds what it needs (tests, a server that is stopped):
/// the backup of `data_dir` written to `out`.
pub fn create(data_dir: &Path, out: &Path) -> Result<ServerBackupInfo, String> {
    let staging = data_dir.join(format!(".server-backup-{}.tmp", uuid::Uuid::new_v4().simple()));
    let _cleanup = RemoveOnDrop(staging.clone());
    let info = snapshot(data_dir, &staging)?;
    pack(data_dir, &staging, info, out)
}

/// What a restore put in place.
#[derive(Debug, Clone, Serialize)]
pub struct Restored {
    pub info: ServerBackupInfo,
    pub users: usize,
    pub photos: u64,
    pub index: Option<index_archive::Imported>,
}

/// Where a file of the backup goes, relative to the data folder; `None` for a name this
/// format doesn't have (the backup is then refused whole).
fn place_of(name: &str) -> Option<PathBuf> {
    if name == SERVER_DB || name == INDEX_ZIP || name == INFO {
        return Some(PathBuf::from(name));
    }
    let parts: Vec<&str> = name.split('/').collect();
    match parts.as_slice() {
        ["users", id, db] if USER_DBS.iter().any(|(n, _)| n == db) => {
            UserStore::for_user(Path::new(""), id).ok()?;
            Some(Path::new("users").join(id).join(db))
        }
        ["users", id, dir, file] if PHOTO_DIRS.contains(dir) && files::is_photo_name(file) => {
            UserStore::for_user(Path::new(""), id).ok()?;
            Some(Path::new("users").join(id).join(dir).join(file))
        }
        _ => None,
    }
}

/// Fill `data_dir` from a server backup. Offline: no server may be running on it (its lock is
/// taken here), and it must hold no server yet - no `server.db`, no users. A card catalog or
/// a picture index already there may stay (the index in the backup replaces the one there,
/// which is kept as the index backup). Everything is checked before anything is put in place.
pub fn restore(zip_path: &Path, data_dir: &Path) -> Result<Restored, String> {
    let _lock = instance::lock_data_dir(data_dir)?;
    let users_dir = data_dir.join("users");
    let has_users = fs::read_dir(&users_dir).map(|mut d| d.next().is_some()).unwrap_or(false);
    if data_dir.join(SERVER_DB).exists() || has_users {
        return Err(format!(
            "{} already holds a server (server.db or users/): restore into a new, empty data folder",
            data_dir.display()
        ));
    }
    let not_backup = || "This is not a server backup file, or it is damaged".to_string();
    let f = fs::File::open(zip_path).map_err(|e| format!("cannot open {}: {e}", zip_path.display()))?;
    let mut zip = ZipIn::open(BufReader::new(f)).ok_or_else(not_backup)?;
    if !zip.sizes.contains_key(INFO) || !zip.sizes.contains_key(SERVER_DB) {
        return Err(not_backup());
    }
    if zip.sizes.len() > MAX_FILES || zip.total() > MAX_BYTES {
        return Err("This backup file is too big".into());
    }
    let mut plan = Vec::new();
    for name in zip.sizes.keys() {
        let place = place_of(name).ok_or_else(|| {
            format!(
                "This backup file holds something unexpected: \"{}\"",
                name.chars().take(80).collect::<String>()
            )
        })?;
        plan.push((name.clone(), place));
    }
    let info: ServerBackupInfo = zip
        .read_small(INFO, MAX_INFO_BYTES)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or_else(not_backup)?;
    if info.format > FORMAT {
        return Err("This backup was made by a newer version of the server: update this one first".into());
    }

    // Unpacked beside where it goes (same disk: moved into place by renaming)
    let staging = data_dir.join(format!(".restore-{}.tmp", uuid::Uuid::new_v4().simple()));
    let _cleanup = RemoveOnDrop(staging.clone());
    for (name, place) in &plan {
        let dest = staging.join(place);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        zip.extract(name, &dest).map_err(|e| format!("This backup file is damaged ({e})"))?;
    }

    // Checked whole before anything is put in place
    files::check_sqlite(&staging.join(SERVER_DB), "users")
        .map_err(|e| format!("The server database in this backup is {e}"))?;
    let mut users = 0usize;
    let mut photos = 0u64;
    if let Ok(entries) = fs::read_dir(staging.join("users")) {
        for entry in entries.flatten() {
            let dir = entry.path();
            for (name, table) in USER_DBS {
                if dir.join(name).is_file() {
                    files::check_sqlite(&dir.join(name), table).map_err(|e| {
                        format!("{name} of user {} in this backup is {e}", entry.file_name().to_string_lossy())
                    })?;
                }
            }
            for sub in PHOTO_DIRS {
                photos += files::photos_in(&dir.join(sub)).len() as u64;
            }
            users += 1;
        }
    }
    let index = if staging.join(INDEX_ZIP).is_file() {
        let f = fs::File::open(staging.join(INDEX_ZIP)).map_err(|e| e.to_string())?;
        Some(index_archive::read_archive(BufReader::new(f)).map_err(|e| format!("The picture index in this backup: {}", e.0))?)
    } else {
        None
    };

    // In place
    fs::create_dir_all(&users_dir).map_err(|e| e.to_string())?;
    if let Ok(entries) = fs::read_dir(staging.join("users")) {
        for entry in entries.flatten() {
            fs::rename(entry.path(), users_dir.join(entry.file_name())).map_err(|e| e.to_string())?;
            if let Some(id) = entry.file_name().to_str() {
                if let Ok(store) = UserStore::for_user(data_dir, id) {
                    let _ = store.ensure_dirs();
                }
            }
        }
    }
    fs::rename(staging.join(SERVER_DB), data_dir.join(SERVER_DB)).map_err(|e| e.to_string())?;
    let imported = match index {
        Some(ref files) => Some(index_archive::import(data_dir, &data_dir.join("image_index"), files)?),
        None => None,
    };
    Ok(Restored {
        info,
        users,
        photos,
        index: imported,
    })
}
