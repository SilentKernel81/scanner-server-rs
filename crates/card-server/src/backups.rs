use crate::db::DbError;
use crate::user_store::UserStore;
use rusqlite::Connection;
use serde::Serialize;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize)]
pub struct BackupInfo {
    pub id: String,
    pub note: String,
    pub created_at: String,
    pub cards: i64,
    pub decks: i64,
    pub bytes: u64,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct BackupMeta {
    note: String,
    created_at: String,
    cards: i64,
    decks: i64,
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

/// Create an online consistent SQLite snapshot (`VACUUM INTO`) of this user's `collection.db`.
pub fn create_backup(store: &UserStore, note: &str) -> Result<BackupInfo, DbError> {
    store
        .ensure_dirs()
        .map_err(|e| DbError::BadRequest(format!("cannot create user dirs: {e}")))?;
    let bdir = backups_dir(store);
    fs::create_dir_all(&bdir)
        .map_err(|e| DbError::BadRequest(format!("cannot create backups dir: {e}")))?;

    // Ensure collection.db exists and is migrated before snapshotting
    let _ = crate::collection_db::CollectionDb::open(&store.collection_db())?;

    let now = chrono::Utc::now();
    let base_id = now.format("%Y-%m-%d_%H-%M-%S").to_string();
    let mut id = base_id.clone();
    let mut suffix = 1u32;
    while bdir.join(format!("{id}.db")).exists() {
        id = format!("{base_id}_{suffix}");
        suffix += 1;
    }

    let db_path = bdir.join(format!("{id}.db"));
    let meta_path = bdir.join(format!("{id}.json"));
    let escaped = db_path.to_string_lossy().replace('\'', "''");

    let conn = Connection::open(&store.collection_db())?;
    let cards: i64 = conn
        .query_row("SELECT COALESCE(SUM(quantity), 0) FROM inventory", [], |r| r.get(0))
        .unwrap_or(0);
    let decks: i64 = conn
        .query_row("SELECT COUNT(*) FROM decks", [], |r| r.get(0))
        .unwrap_or(0);
    conn.execute_batch(&format!("VACUUM INTO '{escaped}';"))?;
    drop(conn);

    let created_at = now.format("%Y-%m-%d %H:%M:%S UTC").to_string();
    let meta = BackupMeta {
        note: note.trim().chars().take(120).collect(),
        created_at: created_at.clone(),
        cards,
        decks,
    };
    let _ = fs::write(
        &meta_path,
        serde_json::to_string_pretty(&meta).unwrap_or_default(),
    );
    let bytes = fs::metadata(&db_path).map(|m| m.len()).unwrap_or(0);

    Ok(BackupInfo {
        id,
        note: meta.note,
        created_at,
        cards,
        decks,
        bytes,
    })
}

pub fn list_backups(store: &UserStore) -> Result<Vec<BackupInfo>, DbError> {
    let bdir = backups_dir(store);
    if !bdir.is_dir() {
        return Ok(Vec::new());
    }
    let mut list = Vec::new();
    let entries = fs::read_dir(&bdir)
        .map_err(|e| DbError::BadRequest(format!("cannot read backups dir: {e}")))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("db") {
            continue;
        }
        let Some(id) = path.file_stem().and_then(|s| s.to_str()).map(str::to_string) else {
            continue;
        };
        if !valid_backup_id(&id) {
            continue;
        }
        let bytes = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let meta_path = bdir.join(format!("{id}.json"));
        let meta: Option<BackupMeta> = fs::read_to_string(&meta_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok());
        let (note, created_at, cards, decks) = match meta {
            Some(m) => (m.note, m.created_at, m.cards, m.decks),
            None => (String::new(), id.clone(), 0, 0),
        };
        list.push(BackupInfo {
            id,
            note,
            created_at,
            cards,
            decks,
            bytes,
        });
    }
    list.sort_by(|a, b| b.id.cmp(&a.id));
    Ok(list)
}

/// Safely restores a backup: creates a pre-restore safety snapshot first, then swaps `collection.db`.
pub fn restore_backup(store: &UserStore, backup_id: &str) -> Result<BackupInfo, DbError> {
    if !valid_backup_id(backup_id) {
        return Err(DbError::BadRequest("invalid backup id".into()));
    }
    let src = backups_dir(store).join(format!("{backup_id}.db"));
    if !src.is_file() {
        return Err(DbError::NotFound);
    }

    // Create safety backup of current state before overwriting
    let _ = create_backup(store, &format!("Before restoring {backup_id}"));

    let dst = store.collection_db();
    let tmp = dst.with_extension("db.restore_tmp");
    fs::copy(&src, &tmp).map_err(|e| DbError::BadRequest(format!("copy backup failed: {e}")))?;
    // Remove stale WAL/SHM sidecars before swapping
    let _ = fs::remove_file(dst.with_extension("db-wal"));
    let _ = fs::remove_file(dst.with_extension("db-shm"));
    fs::rename(&tmp, &dst)
        .map_err(|e| DbError::BadRequest(format!("replace collection.db failed: {e}")))?;

    // Verify restored DB opens cleanly
    let _ = crate::collection_db::CollectionDb::open(&dst)?;

    list_backups(store)?
        .into_iter()
        .find(|b| b.id == backup_id)
        .ok_or(DbError::NotFound)
}

pub fn delete_backup(store: &UserStore, backup_id: &str) -> Result<(), DbError> {
    if !valid_backup_id(backup_id) {
        return Err(DbError::BadRequest("invalid backup id".into()));
    }
    let bdir = backups_dir(store);
    let db_path = bdir.join(format!("{backup_id}.db"));
    if !db_path.is_file() {
        return Err(DbError::NotFound);
    }
    let _ = fs::remove_file(&db_path);
    let _ = fs::remove_file(bdir.join(format!("{backup_id}.json")));
    Ok(())
}

/// Return the raw `.db` file path for downloading a backup.
pub fn backup_file_path(store: &UserStore, backup_id: &str) -> Result<PathBuf, DbError> {
    if !valid_backup_id(backup_id) {
        return Err(DbError::BadRequest("invalid backup id".into()));
    }
    let db_path = backups_dir(store).join(format!("{backup_id}.db"));
    if !db_path.is_file() {
        return Err(DbError::NotFound);
    }
    Ok(db_path)
}

/// Validate an uploaded SQLite `.db` file (SQLite header + `inventory` table),
/// create a pre-restore safety backup, and atomically replace this user's `collection.db`.
pub fn restore_uploaded_backup(
    store: &UserStore,
    bytes: &[u8],
    filename: &str,
) -> Result<(i64, i64), DbError> {
    const SQLITE_MAGIC: &[u8] = b"SQLite format 3\0";
    if bytes.len() < 100 || !bytes.starts_with(SQLITE_MAGIC) {
        return Err(DbError::BadRequest(
            "Uploaded file is not a valid SQLite 3 database".into(),
        ));
    }
    store
        .ensure_dirs()
        .map_err(|e| DbError::BadRequest(format!("cannot create user dirs: {e}")))?;

    let dst = store.collection_db();
    let tmp = dst.with_extension("db.upload_tmp");
    fs::write(&tmp, bytes)
        .map_err(|e| DbError::BadRequest(format!("write uploaded db failed: {e}")))?;

    // Verify integrity and presence of `inventory` table
    let check_res: Result<(i64, i64), DbError> = (|| {
        let conn = Connection::open(&tmp)?;
        let has_inv: i64 = conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='inventory'",
            [],
            |r| r.get(0),
        )?;
        if has_inv == 0 {
            return Err(DbError::BadRequest(
                "Uploaded database does not contain an inventory table".into(),
            ));
        }
        let cards: i64 = conn
            .query_row("SELECT COALESCE(SUM(quantity), 0) FROM inventory", [], |r| r.get(0))
            .unwrap_or(0);
        let decks: i64 = conn
            .query_row("SELECT COUNT(*) FROM decks", [], |r| r.get(0))
            .unwrap_or(0);
        Ok((cards, decks))
    })();

    let (cards, decks) = match check_res {
        Ok(counts) => counts,
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
    };

    // Create safety backup of current DB before overwriting
    let safe_name: String = filename
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ' '))
        .take(60)
        .collect();
    let note = if safe_name.trim().is_empty() {
        "Before restoring uploaded backup".to_string()
    } else {
        format!("Before restoring upload ({})", safe_name.trim())
    };
    let _ = create_backup(store, &note);

    let _ = fs::remove_file(dst.with_extension("db-wal"));
    let _ = fs::remove_file(dst.with_extension("db-shm"));
    fs::rename(&tmp, &dst)
        .map_err(|e| DbError::BadRequest(format!("replace collection.db failed: {e}")))?;

    // Run migrations on the restored DB so older backups work cleanly
    let _ = crate::collection_db::CollectionDb::open(&dst)?;
    Ok((cards, decks))
}
