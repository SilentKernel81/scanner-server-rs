use std::fs;
use std::path::{Path, PathBuf};

/// Legacy single-user filenames in `data/` that belong to a user rather than the shared server.
/// Shared items (`cards_database.db*`, `image_index/`, `server.db*`, `logs/`) remain in `data/`.
const LEGACY_USER_DB_STEMS: &[&str] = &[
    "inventory.db",
    "scan_inventory.db",
    "arena_inventory.db",
    "decks.db",
    "others.db",
    "pending_captures.db",
];

const LEGACY_USER_DIRS: &[&str] = &["captures", "captures_full", "review", "backups"];

/// Scoped filesystem paths for one user under `data/users/<user_id>/`.
#[derive(Debug, Clone)]
pub struct UserStore {
    pub user_id: String,
    pub root: PathBuf,
}

impl UserStore {
    pub fn for_user(data_dir: &Path, user_id: &str) -> Result<Self, String> {
        if user_id.is_empty()
            || !user_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(format!("invalid user id: {user_id}"));
        }
        let root = data_dir.join("users").join(user_id);
        Ok(Self {
            user_id: user_id.to_string(),
            root,
        })
    }

    pub fn ensure_dirs(&self) -> std::io::Result<()> {
        for sub in ["captures", "captures_full", "review", "backups"] {
            fs::create_dir_all(self.root.join(sub))?;
        }
        Ok(())
    }

    pub fn collection_db(&self) -> PathBuf {
        self.root.join("collection.db")
    }

    #[allow(dead_code)]
    pub fn scan_inventory_db(&self) -> PathBuf {
        self.root.join("scan_inventory.db")
    }

    #[allow(dead_code)]
    pub fn arena_inventory_db(&self) -> PathBuf {
        self.root.join("arena_inventory.db")
    }

    #[allow(dead_code)]
    pub fn decks_db(&self) -> PathBuf {
        self.root.join("decks.db")
    }

    /// Other people's collections and the buy list (legacy `others.db`).
    pub fn others_db(&self) -> PathBuf {
        self.root.join("others.db")
    }

    #[allow(dead_code)]
    pub fn captures_dir(&self) -> PathBuf {
        self.root.join("captures")
    }

    /// Resolve a capture filename safely inside this user's `captures/` directory (blocks traversal).
    #[allow(dead_code)]
    pub fn safe_capture_path(&self, filename: &str) -> Option<PathBuf> {
        if filename.is_empty()
            || filename.contains('/')
            || filename.contains('\\')
            || filename.contains("..")
        {
            return None;
        }
        let p = self.root.join("captures").join(filename);
        p.is_file().then_some(p)
    }

    /// Move any legacy single-user files/folders from top-level `data/` into this user's folder.
    /// Returns the list of item names that were adopted.
    pub fn adopt_legacy_data(&self, data_dir: &Path) -> std::io::Result<Vec<String>> {
        self.ensure_dirs()?;
        let mut adopted = Vec::new();

        for stem in LEGACY_USER_DB_STEMS {
            for suffix in ["", "-wal", "-shm"] {
                let name = format!("{stem}{suffix}");
                let src = data_dir.join(&name);
                let dst = self.root.join(&name);
                if src.is_file() && !dst.exists() {
                    fs::rename(&src, &dst)?;
                    adopted.push(name);
                }
            }
        }

        for dir_name in LEGACY_USER_DIRS {
            let src = data_dir.join(dir_name);
            let dst = self.root.join(dir_name);
            if src.is_dir() && is_dir_non_empty(&src) {
                move_dir_contents(&src, &dst)?;
                let _ = fs::remove_dir(&src);
                adopted.push(format!("{dir_name}/"));
            }
        }

        // Adopt user tables (`inventory`, `decks`, `deck_cards`, `inventory_captures`) stored
        // inside a legacy single-user `data/cards_database.db` into `users/<id>/collection.db`.
        let legacy_cards = data_dir.join("cards_database.db");
        if legacy_cards.is_file() {
            if let Ok(cdb) = crate::collection_db::CollectionDb::open(&self.collection_db()) {
                if let Ok(mut copied) = cdb.adopt_from_legacy_cards_db(&legacy_cards) {
                    adopted.append(&mut copied);
                }
            }
        }

        Ok(adopted)
    }
}

fn is_dir_non_empty(dir: &Path) -> bool {
    fs::read_dir(dir)
        .ok()
        .and_then(|mut it| it.next())
        .is_some()
}

fn move_dir_contents(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let target = dst.join(entry.file_name());
        if !target.exists() {
            fs::rename(entry.path(), target)?;
        }
    }
    Ok(())
}
