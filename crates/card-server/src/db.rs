use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

pub const SHARED_STATION_IDLE_SECS: i64 = 4 * 3600;

#[derive(Debug, Error)]
pub enum DbError {
    #[error("database error: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("already initialized")]
    AlreadyBootstrapped,
    #[error("username already exists")]
    DuplicateUsername,
    #[error("not found")]
    NotFound,
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("bad request: {0}")]
    BadRequest(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Admin,
    Member,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Admin => "admin",
            Role::Member => "member",
        }
    }

    pub fn parse(s: &str) -> Result<Self, DbError> {
        match s.trim().to_ascii_lowercase().as_str() {
            "admin" => Ok(Role::Admin),
            "member" => Ok(Role::Member),
            other => Err(DbError::BadRequest(format!("invalid role '{other}'"))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShareScope {
    #[serde(rename = "collection")]
    Collection,
    #[serde(rename = "decks")]
    Decks,
    #[serde(rename = "collection+decks")]
    CollectionAndDecks,
}

impl ShareScope {
    pub fn as_str(self) -> &'static str {
        match self {
            ShareScope::Collection => "collection",
            ShareScope::Decks => "decks",
            ShareScope::CollectionAndDecks => "collection+decks",
        }
    }

    pub fn parse(s: &str) -> Result<Self, DbError> {
        match s.trim().to_ascii_lowercase().as_str() {
            "collection" => Ok(ShareScope::Collection),
            "decks" => Ok(ShareScope::Decks),
            // (the share form sent "collection_and_decks": every link made there was refused)
            "collection+decks" | "collection_and_decks" => Ok(ShareScope::CollectionAndDecks),
            other => Err(DbError::BadRequest(format!("invalid share scope '{other}'"))),
        }
    }

    pub fn allows_collection(self) -> bool {
        matches!(self, ShareScope::Collection | ShareScope::CollectionAndDecks)
    }

    pub fn allows_decks(self) -> bool {
        matches!(self, ShareScope::Decks | ShareScope::CollectionAndDecks)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct User {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub role: Role,
    pub disabled: bool,
    pub created_at: i64,
}

#[derive(Debug, Clone)]
pub struct UserWithHash {
    pub user: User,
    pub password_hash: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ShareLink {
    pub token: String,
    pub owner_user_id: String,
    pub label: String,
    pub scope: ShareScope,
    pub show_prices: bool,
    pub show_locations: bool,
    /// The photos of the owner's scanned cards (off unless the owner ticks it)
    pub show_scans: bool,
    pub created_at: i64,
    pub expires_at: Option<i64>,
    pub revoked_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StationTokenInfo {
    pub id: String,
    pub owner_user_id: Option<String>,
    pub label: String,
    pub created_at: i64,
    pub revoked_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ApiTokenInfo {
    pub id: String,
    pub user_id: String,
    pub label: String,
    pub allow_writes: bool,
    pub created_at: i64,
    pub revoked_at: Option<i64>,
}

/// A capture on record (`station_captures`).
#[derive(Debug, Clone, Serialize)]
pub struct StationCapture {
    pub station_id: String,
    pub number: i64,
    pub capture_id: String,
    pub sync_key: String,
    pub user_id: String,
    /// "pending" (being read), "settled" (outcome_json is its answer) or "error" (read again when sent again)
    pub state: String,
    pub outcome_json: Option<String>,
    pub created_at: i64,
    pub settled_at: Option<i64>,
}

/// What `register_capture` found.
#[derive(Debug, Clone)]
pub enum CaptureRegistration {
    /// A new capture, now on record as pending.
    New(StationCapture),
    /// This station sent this capture_id before: the same capture (pending or settled).
    Known(StationCapture),
    /// Sent before and its reading failed: back to pending, to be read again.
    Retried(StationCapture),
}

#[derive(Debug, Clone, Serialize)]
pub struct PendingCapture {
    pub id: i64,
    pub user_id: String,
    pub station_id: String,
    pub capture_id: String,
    pub file: String,
    pub foil_file: String,
    pub mode: String,
    pub created_at: i64,
    /// When the station took the picture (epoch ms): the station's clock when it said, else
    /// when the upload arrived.
    pub captured_at_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct StationRecord {
    pub id: String,
    pub name: String,
    pub owner_user_id: Option<String>,
    pub active_user_id: Option<String>,
    pub active_display_name: Option<String>,
    pub claimed_at: Option<i64>,
    pub settings: serde_json::Value,
    pub created_at: i64,
    pub last_seen: i64,
}

pub fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

pub struct ServerDb {
    conn: Mutex<Connection>,
}

impl ServerDb {
    pub fn open(path: &Path) -> Result<Self, DbError> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
        )?;
        let db = Self {
            conn: Mutex::new(conn),
        };
        db.migrate()?;
        Ok(db)
    }

    fn migrate(&self) -> Result<(), DbError> {
        let conn = self.conn.lock().unwrap();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS users (
                id            TEXT PRIMARY KEY,
                username      TEXT NOT NULL UNIQUE COLLATE NOCASE,
                display_name  TEXT NOT NULL,
                password_hash TEXT NOT NULL,
                role          TEXT NOT NULL CHECK (role IN ('admin', 'member')),
                disabled      INTEGER NOT NULL DEFAULT 0,
                created_at    INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS sessions (
                token_hash    TEXT PRIMARY KEY,
                user_id       TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                created_at    INTEGER NOT NULL,
                expires_at    INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_sessions_user ON sessions(user_id);

            CREATE TABLE IF NOT EXISTS share_links (
                token          TEXT PRIMARY KEY,
                owner_user_id  TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                label          TEXT NOT NULL DEFAULT '',
                scope          TEXT NOT NULL CHECK (scope IN ('collection', 'decks', 'collection+decks')),
                show_prices    INTEGER NOT NULL DEFAULT 1,
                show_locations INTEGER NOT NULL DEFAULT 0,
                created_at     INTEGER NOT NULL,
                expires_at     INTEGER NULL,
                revoked_at     INTEGER NULL
            );
            CREATE INDEX IF NOT EXISTS idx_share_links_owner ON share_links(owner_user_id);

            CREATE TABLE IF NOT EXISTS station_tokens (
                id             TEXT PRIMARY KEY,
                token_hash     TEXT NOT NULL UNIQUE,
                owner_user_id  TEXT NULL REFERENCES users(id) ON DELETE CASCADE,
                label          TEXT NOT NULL DEFAULT '',
                created_at     INTEGER NOT NULL,
                revoked_at     INTEGER NULL
            );
            CREATE INDEX IF NOT EXISTS idx_station_tokens_owner ON station_tokens(owner_user_id);

            CREATE TABLE IF NOT EXISTS stations (
                id             TEXT PRIMARY KEY,
                name           TEXT NOT NULL,
                owner_user_id  TEXT NULL REFERENCES users(id) ON DELETE SET NULL,
                active_user_id TEXT NULL REFERENCES users(id) ON DELETE SET NULL,
                claimed_at     INTEGER NULL,
                settings_json  TEXT NOT NULL DEFAULT '{}',
                created_at     INTEGER NOT NULL,
                last_seen      INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS server_settings (
                key            TEXT PRIMARY KEY,
                value_json     TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS pending_captures (
                id             INTEGER PRIMARY KEY AUTOINCREMENT,
                user_id        TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                station_id     TEXT NOT NULL,
                capture_id     TEXT NOT NULL,
                file           TEXT NOT NULL,
                foil_file      TEXT NOT NULL DEFAULT '',
                mode           TEXT NOT NULL DEFAULT 'review',
                created_at     INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_pending_captures_id ON pending_captures(id);

            -- One row per capture a station sent, from the moment it arrives: its number at
            -- that station (never reused), the station's own capture_id (a repeat of it is the
            -- same capture, not a new one), whose workspace it went to, and its answer once read.
            CREATE TABLE IF NOT EXISTS station_captures (
                station_id     TEXT NOT NULL,
                number         INTEGER NOT NULL,
                capture_id     TEXT NOT NULL,
                sync_key       TEXT NOT NULL,
                user_id        TEXT NOT NULL,
                state          TEXT NOT NULL CHECK (state IN ('pending', 'settled', 'error')),
                outcome_json   TEXT NULL,
                created_at     INTEGER NOT NULL,
                settled_at     INTEGER NULL,
                PRIMARY KEY (station_id, number),
                UNIQUE (station_id, capture_id)
            );
            -- The last number handed out per station: numbers only go up, even after old rows are pruned
            CREATE TABLE IF NOT EXISTS station_capture_counters (
                station_id     TEXT PRIMARY KEY,
                last_number    INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS api_tokens (
                id             TEXT PRIMARY KEY,
                token_hash     TEXT NOT NULL UNIQUE,
                user_id        TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                label          TEXT NOT NULL DEFAULT '',
                allow_writes   INTEGER NOT NULL DEFAULT 0,
                created_at     INTEGER NOT NULL,
                revoked_at     INTEGER NULL
            );
            CREATE INDEX IF NOT EXISTS idx_api_tokens_user ON api_tokens(user_id);",
        )?;
        // When the station took the picture (epoch ms; the double-scan guard measures between
        // these). NULL in rows queued before this column: created_at stands in.
        let has_captured_at: bool = conn
            .prepare("SELECT 1 FROM pragma_table_info('pending_captures') WHERE name = 'captured_at_ms'")?
            .exists([])?;
        if !has_captured_at {
            conn.execute_batch("ALTER TABLE pending_captures ADD COLUMN captured_at_ms INTEGER NULL")?;
        }
        // Whether a share link shows the photos of scanned cards: links made before it don't
        let has_show_scans: bool = conn
            .prepare("SELECT 1 FROM pragma_table_info('share_links') WHERE name = 'show_scans'")?
            .exists([])?;
        if !has_show_scans {
            conn.execute_batch("ALTER TABLE share_links ADD COLUMN show_scans INTEGER NOT NULL DEFAULT 0")?;
        }
        Ok(())
    }

    pub fn user_count(&self) -> Result<i64, DbError> {
        let conn = self.conn.lock().unwrap();
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))?;
        Ok(count)
    }

    /// Atomically create the very first admin account if and only if no users exist yet.
    pub fn bootstrap_first_admin(
        &self,
        username: &str,
        display_name: &str,
        password_hash: &str,
    ) -> Result<User, DbError> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let count: i64 = tx.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))?;
        if count > 0 {
            return Err(DbError::AlreadyBootstrapped);
        }
        let user = User {
            id: uuid::Uuid::new_v4().to_string(),
            username: username.to_string(),
            display_name: display_name.to_string(),
            role: Role::Admin,
            disabled: false,
            created_at: now_unix(),
        };
        tx.execute(
            "INSERT INTO users (id, username, display_name, password_hash, role, disabled, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6)",
            params![
                &user.id,
                &user.username,
                &user.display_name,
                password_hash,
                user.role.as_str(),
                user.created_at
            ],
        )?;
        tx.commit()?;
        Ok(user)
    }

    pub fn create_user(
        &self,
        username: &str,
        display_name: &str,
        password_hash: &str,
        role: Role,
    ) -> Result<User, DbError> {
        let conn = self.conn.lock().unwrap();
        let user = User {
            id: uuid::Uuid::new_v4().to_string(),
            username: username.to_string(),
            display_name: display_name.to_string(),
            role,
            disabled: false,
            created_at: now_unix(),
        };
        let res = conn.execute(
            "INSERT INTO users (id, username, display_name, password_hash, role, disabled, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6)",
            params![
                &user.id,
                &user.username,
                &user.display_name,
                password_hash,
                user.role.as_str(),
                user.created_at
            ],
        );
        match res {
            Ok(_) => Ok(user),
            Err(rusqlite::Error::SqliteFailure(err, _))
                if err.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                Err(DbError::DuplicateUsername)
            }
            Err(e) => Err(DbError::Sql(e)),
        }
    }

    pub fn find_user_by_username(&self, username: &str) -> Result<Option<UserWithHash>, DbError> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, username, display_name, password_hash, role, disabled, created_at
             FROM users WHERE username = ?1",
            params![username],
            |r| {
                let role_s: String = r.get(4)?;
                let disabled_i: i64 = r.get(5)?;
                Ok(UserWithHash {
                    user: User {
                        id: r.get(0)?,
                        username: r.get(1)?,
                        display_name: r.get(2)?,
                        role: Role::parse(&role_s).unwrap_or(Role::Member),
                        disabled: disabled_i != 0,
                        created_at: r.get(6)?,
                    },
                    password_hash: r.get(3)?,
                })
            },
        )
        .optional()
        .map_err(DbError::from)
    }

    pub fn find_user_by_id(&self, user_id: &str) -> Result<Option<User>, DbError> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, username, display_name, role, disabled, created_at
             FROM users WHERE id = ?1",
            params![user_id],
            |r| {
                let role_s: String = r.get(3)?;
                let disabled_i: i64 = r.get(4)?;
                Ok(User {
                    id: r.get(0)?,
                    username: r.get(1)?,
                    display_name: r.get(2)?,
                    role: Role::parse(&role_s).unwrap_or(Role::Member),
                    disabled: disabled_i != 0,
                    created_at: r.get(5)?,
                })
            },
        )
        .optional()
        .map_err(DbError::from)
    }

    pub fn list_users(&self) -> Result<Vec<User>, DbError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, username, display_name, role, disabled, created_at
             FROM users ORDER BY created_at ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                let role_s: String = r.get(3)?;
                let disabled_i: i64 = r.get(4)?;
                Ok(User {
                    id: r.get(0)?,
                    username: r.get(1)?,
                    display_name: r.get(2)?,
                    role: Role::parse(&role_s).unwrap_or(Role::Member),
                    disabled: disabled_i != 0,
                    created_at: r.get(5)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn update_user(
        &self,
        user_id: &str,
        display_name: Option<&str>,
        role: Option<Role>,
        disabled: Option<bool>,
    ) -> Result<User, DbError> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;

        let existing: Option<(String, String, i64)> = tx
            .query_row(
                "SELECT display_name, role, disabled FROM users WHERE id = ?1",
                params![user_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((cur_name, cur_role_s, cur_disabled_i)) = existing else {
            return Err(DbError::NotFound);
        };
        let cur_role = Role::parse(&cur_role_s).unwrap_or(Role::Member);
        let new_name = display_name.unwrap_or(&cur_name);
        let new_role = role.unwrap_or(cur_role);
        let new_disabled = disabled.unwrap_or(cur_disabled_i != 0);

        // Guard against demoting or disabling the last active admin
        if cur_role == Role::Admin && (new_role != Role::Admin || new_disabled) {
            let active_admins: i64 = tx.query_row(
                "SELECT COUNT(*) FROM users WHERE role = 'admin' AND disabled = 0 AND id != ?1",
                params![user_id],
                |r| r.get(0),
            )?;
            if active_admins == 0 {
                return Err(DbError::Conflict(
                    "cannot disable or demote the last active admin".into(),
                ));
            }
        }

        tx.execute(
            "UPDATE users SET display_name = ?1, role = ?2, disabled = ?3 WHERE id = ?4",
            params![new_name, new_role.as_str(), new_disabled as i64, user_id],
        )?;
        if new_disabled {
            tx.execute("DELETE FROM sessions WHERE user_id = ?1", params![user_id])?;
        }
        let updated = tx.query_row(
            "SELECT id, username, display_name, role, disabled, created_at FROM users WHERE id = ?1",
            params![user_id],
            |r| {
                let rs: String = r.get(3)?;
                let di: i64 = r.get(4)?;
                Ok(User {
                    id: r.get(0)?,
                    username: r.get(1)?,
                    display_name: r.get(2)?,
                    role: Role::parse(&rs).unwrap_or(Role::Member),
                    disabled: di != 0,
                    created_at: r.get(5)?,
                })
            },
        )?;
        tx.commit()?;
        Ok(updated)
    }

    pub fn set_user_password(
        &self,
        user_id: &str,
        password_hash: &str,
        revoke_sessions: bool,
    ) -> Result<(), DbError> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let changed = tx.execute(
            "UPDATE users SET password_hash = ?1 WHERE id = ?2",
            params![password_hash, user_id],
        )?;
        if changed == 0 {
            return Err(DbError::NotFound);
        }
        if revoke_sessions {
            tx.execute("DELETE FROM sessions WHERE user_id = ?1", params![user_id])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn delete_user(&self, user_id: &str) -> Result<(), DbError> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let role_s: Option<String> = tx
            .query_row("SELECT role FROM users WHERE id = ?1", params![user_id], |r| r.get(0))
            .optional()?;
        let Some(role_s) = role_s else {
            return Err(DbError::NotFound);
        };
        if Role::parse(&role_s).unwrap_or(Role::Member) == Role::Admin {
            let other_admins: i64 = tx.query_row(
                "SELECT COUNT(*) FROM users WHERE role = 'admin' AND disabled = 0 AND id != ?1",
                params![user_id],
                |r| r.get(0),
            )?;
            if other_admins == 0 {
                return Err(DbError::Conflict("cannot delete the last active admin".into()));
            }
        }
        tx.execute("DELETE FROM users WHERE id = ?1", params![user_id])?;
        tx.commit()?;
        Ok(())
    }

    // ---- Sessions ----

    pub fn create_session(&self, token_hash: &str, user_id: &str, ttl_secs: i64) -> Result<i64, DbError> {
        let conn = self.conn.lock().unwrap();
        let now = now_unix();
        let exp = now + ttl_secs;
        conn.execute("DELETE FROM sessions WHERE expires_at < ?1", params![now])?;
        conn.execute(
            "INSERT INTO sessions (token_hash, user_id, created_at, expires_at) VALUES (?1, ?2, ?3, ?4)",
            params![token_hash, user_id, now, exp],
        )?;
        Ok(exp)
    }

    pub fn validate_session(&self, token_hash: &str) -> Result<Option<User>, DbError> {
        let conn = self.conn.lock().unwrap();
        let now = now_unix();
        conn.query_row(
            "SELECT u.id, u.username, u.display_name, u.role, u.disabled, u.created_at
             FROM sessions s
             JOIN users u ON u.id = s.user_id
             WHERE s.token_hash = ?1 AND s.expires_at >= ?2 AND u.disabled = 0",
            params![token_hash, now],
            |r| {
                let role_s: String = r.get(3)?;
                let di: i64 = r.get(4)?;
                Ok(User {
                    id: r.get(0)?,
                    username: r.get(1)?,
                    display_name: r.get(2)?,
                    role: Role::parse(&role_s).unwrap_or(Role::Member),
                    disabled: di != 0,
                    created_at: r.get(5)?,
                })
            },
        )
        .optional()
        .map_err(DbError::from)
    }

    pub fn delete_session(&self, token_hash: &str) -> Result<(), DbError> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM sessions WHERE token_hash = ?1", params![token_hash])?;
        Ok(())
    }

    // ---- Share links ----

    pub fn create_share_link(
        &self,
        token: &str,
        owner_user_id: &str,
        label: &str,
        scope: ShareScope,
        show_prices: bool,
        show_locations: bool,
        show_scans: bool,
        expires_at: Option<i64>,
    ) -> Result<ShareLink, DbError> {
        let conn = self.conn.lock().unwrap();
        let now = now_unix();
        conn.execute(
            "INSERT INTO share_links (token, owner_user_id, label, scope, show_prices, show_locations, created_at, expires_at, revoked_at, show_scans)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL, ?9)",
            params![
                token,
                owner_user_id,
                label,
                scope.as_str(),
                show_prices as i64,
                show_locations as i64,
                now,
                expires_at,
                show_scans as i64
            ],
        )?;
        Ok(ShareLink {
            token: token.to_string(),
            owner_user_id: owner_user_id.to_string(),
            label: label.to_string(),
            scope,
            show_prices,
            show_locations,
            show_scans,
            created_at: now,
            expires_at,
            revoked_at: None,
        })
    }

    pub fn list_share_links(&self, owner_user_id: &str) -> Result<Vec<ShareLink>, DbError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT token, owner_user_id, label, scope, show_prices, show_locations, created_at, expires_at, revoked_at, show_scans
             FROM share_links
             WHERE owner_user_id = ?1 AND revoked_at IS NULL
             ORDER BY created_at DESC",
        )?;
        let rows = stmt
            .query_map(params![owner_user_id], |r| {
                let scope_s: String = r.get(3)?;
                Ok(ShareLink {
                    token: r.get(0)?,
                    owner_user_id: r.get(1)?,
                    label: r.get(2)?,
                    scope: ShareScope::parse(&scope_s).unwrap_or(ShareScope::Collection),
                    show_prices: r.get::<_, i64>(4)? != 0,
                    show_locations: r.get::<_, i64>(5)? != 0,
                    show_scans: r.get::<_, i64>(9)? != 0,
                    created_at: r.get(6)?,
                    expires_at: r.get(7)?,
                    revoked_at: r.get(8)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn revoke_share_link(&self, token: &str, owner_user_id: &str, is_admin: bool) -> Result<(), DbError> {
        let conn = self.conn.lock().unwrap();
        let now = now_unix();
        let changed = if is_admin {
            conn.execute(
                "UPDATE share_links SET revoked_at = ?1 WHERE token = ?2 AND revoked_at IS NULL",
                params![now, token],
            )?
        } else {
            conn.execute(
                "UPDATE share_links SET revoked_at = ?1 WHERE token = ?2 AND owner_user_id = ?3 AND revoked_at IS NULL",
                params![now, token, owner_user_id],
            )?
        };
        if changed == 0 {
            return Err(DbError::NotFound);
        }
        Ok(())
    }

    pub fn resolve_active_share(&self, token: &str) -> Result<Option<(ShareLink, User)>, DbError> {
        let conn = self.conn.lock().unwrap();
        let now = now_unix();
        conn.query_row(
            "SELECT s.token, s.owner_user_id, s.label, s.scope, s.show_prices, s.show_locations,
                    s.created_at, s.expires_at, s.revoked_at,
                    u.id, u.username, u.display_name, u.role, u.disabled, u.created_at, s.show_scans
             FROM share_links s
             JOIN users u ON u.id = s.owner_user_id
             WHERE s.token = ?1
               AND s.revoked_at IS NULL
               AND (s.expires_at IS NULL OR s.expires_at >= ?2)
               AND u.disabled = 0",
            params![token, now],
            |r| {
                let scope_s: String = r.get(3)?;
                let role_s: String = r.get(12)?;
                Ok((
                    ShareLink {
                        token: r.get(0)?,
                        owner_user_id: r.get(1)?,
                        label: r.get(2)?,
                        scope: ShareScope::parse(&scope_s).unwrap_or(ShareScope::Collection),
                        show_prices: r.get::<_, i64>(4)? != 0,
                        show_locations: r.get::<_, i64>(5)? != 0,
                        show_scans: r.get::<_, i64>(15)? != 0,
                        created_at: r.get(6)?,
                        expires_at: r.get(7)?,
                        revoked_at: r.get(8)?,
                    },
                    User {
                        id: r.get(9)?,
                        username: r.get(10)?,
                        display_name: r.get(11)?,
                        role: Role::parse(&role_s).unwrap_or(Role::Member),
                        disabled: r.get::<_, i64>(13)? != 0,
                        created_at: r.get(14)?,
                    },
                ))
            },
        )
        .optional()
        .map_err(DbError::from)
    }

    // ---- Station tokens ----

    pub fn create_station_token(
        &self,
        token_hash: &str,
        owner_user_id: Option<&str>,
        label: &str,
    ) -> Result<StationTokenInfo, DbError> {
        let conn = self.conn.lock().unwrap();
        let info = StationTokenInfo {
            id: uuid::Uuid::new_v4().to_string(),
            owner_user_id: owner_user_id.map(str::to_string),
            label: label.to_string(),
            created_at: now_unix(),
            revoked_at: None,
        };
        // If an identical custom token was previously revoked, replace that revoked row;
        // if it is currently active, return a clear conflict error.
        let existing: Option<(String, Option<i64>)> = conn
            .query_row(
                "SELECT id, revoked_at FROM station_tokens WHERE token_hash = ?1",
                params![token_hash],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((old_id, revoked_at)) = existing {
            if revoked_at.is_none() {
                return Err(DbError::Conflict(
                    "A station token with that exact value already exists".into(),
                ));
            }
            conn.execute("DELETE FROM station_tokens WHERE id = ?1", params![old_id])?;
        }
        conn.execute(
            "INSERT INTO station_tokens (id, token_hash, owner_user_id, label, created_at, revoked_at)
             VALUES (?1, ?2, ?3, ?4, ?5, NULL)",
            params![&info.id, token_hash, &info.owner_user_id, &info.label, info.created_at],
        )?;
        Ok(info)
    }

    /// A new shared station token under `label`, replacing every earlier one with that label
    /// (the desktop program's own station gets a fresh one at every start; no rows pile up).
    pub fn replace_station_token_labelled(&self, token_hash: &str, label: &str) -> Result<StationTokenInfo, DbError> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "DELETE FROM station_tokens WHERE owner_user_id IS NULL AND label = ?1",
                params![label],
            )?;
        }
        self.create_station_token(token_hash, None, label)
    }

    pub fn list_station_tokens(&self, requester_id: &str, is_admin: bool) -> Result<Vec<StationTokenInfo>, DbError> {
        let conn = self.conn.lock().unwrap();
        let sql = if is_admin {
            "SELECT id, owner_user_id, label, created_at, revoked_at
             FROM station_tokens WHERE revoked_at IS NULL ORDER BY created_at DESC"
        } else {
            "SELECT id, owner_user_id, label, created_at, revoked_at
             FROM station_tokens WHERE revoked_at IS NULL AND owner_user_id = ?1 ORDER BY created_at DESC"
        };
        let mut stmt = conn.prepare(sql)?;
        let mapper = |r: &rusqlite::Row<'_>| {
            Ok(StationTokenInfo {
                id: r.get(0)?,
                owner_user_id: r.get(1)?,
                label: r.get(2)?,
                created_at: r.get(3)?,
                revoked_at: r.get(4)?,
            })
        };
        let rows = if is_admin {
            stmt.query_map([], mapper)?.collect::<Result<Vec<_>, _>>()?
        } else {
            stmt.query_map(params![requester_id], mapper)?
                .collect::<Result<Vec<_>, _>>()?
        };
        Ok(rows)
    }

    pub fn revoke_station_token(&self, token_id: &str, requester_id: &str, is_admin: bool) -> Result<(), DbError> {
        let conn = self.conn.lock().unwrap();
        let now = now_unix();
        let changed = if is_admin {
            conn.execute(
                "UPDATE station_tokens SET revoked_at = ?1 WHERE id = ?2 AND revoked_at IS NULL",
                params![now, token_id],
            )?
        } else {
            conn.execute(
                "UPDATE station_tokens SET revoked_at = ?1 WHERE id = ?2 AND owner_user_id = ?3 AND revoked_at IS NULL",
                params![now, token_id, requester_id],
            )?
        };
        if changed == 0 {
            return Err(DbError::NotFound);
        }
        Ok(())
    }

    /// Returns `Some(owner_user_id)` (which is `None` for a shared station token) if active.
    pub fn resolve_station_token(&self, token_hash: &str) -> Result<Option<Option<String>>, DbError> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT st.owner_user_id
             FROM station_tokens st
             LEFT JOIN users u ON u.id = st.owner_user_id
             WHERE st.token_hash = ?1
               AND st.revoked_at IS NULL
               AND (st.owner_user_id IS NULL OR u.disabled = 0)",
            params![token_hash],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()
        .map_err(DbError::from)
    }

    // ---- Stations (personal + shared) ----

    pub fn upsert_station(
        &self,
        station_id: &str,
        name: &str,
        owner_user_id: Option<&str>,
    ) -> Result<StationRecord, DbError> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let now = now_unix();
        let exists: Option<Option<String>> = tx
            .query_row("SELECT owner_user_id FROM stations WHERE id = ?1", params![station_id], |r| {
                r.get(0)
            })
            .optional()?;
        match exists {
            Some(_) => {
                // A name given on the server stays: the station's own is only taken until then
                tx.execute(
                    "UPDATE stations
                     SET name = CASE WHEN json_extract(settings_json, '$.renamed') THEN name ELSE ?1 END,
                         last_seen = ?2
                     WHERE id = ?3",
                    params![name, now, station_id],
                )?;
            }
            None => {
                let active = owner_user_id;
                tx.execute(
                    "INSERT INTO stations (id, name, owner_user_id, active_user_id, claimed_at, settings_json, created_at, last_seen)
                     VALUES (?1, ?2, ?3, ?4, NULL, '{}', ?5, ?5)",
                    params![station_id, name, owner_user_id, active, now],
                )?;
            }
        }
        let rec = Self::fetch_station_in(&tx, station_id)?
            .ok_or(DbError::NotFound)?;
        tx.commit()?;
        Ok(rec)
    }

    fn fetch_station_in(conn: &Connection, station_id: &str) -> Result<Option<StationRecord>, DbError> {
        conn.query_row(
            "SELECT s.id, s.name, s.owner_user_id, s.active_user_id, u.display_name,
                    s.claimed_at, s.settings_json, s.created_at, s.last_seen
             FROM stations s
             LEFT JOIN users u ON u.id = s.active_user_id
             WHERE s.id = ?1",
            params![station_id],
            |r| {
                let settings_s: String = r.get(6)?;
                let settings = serde_json::from_str(&settings_s).unwrap_or_else(|_| serde_json::json!({}));
                Ok(StationRecord {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    owner_user_id: r.get(2)?,
                    active_user_id: r.get(3)?,
                    active_display_name: r.get(4)?,
                    claimed_at: r.get(5)?,
                    settings,
                    created_at: r.get(7)?,
                    last_seen: r.get(8)?,
                })
            },
        )
        .optional()
        .map_err(DbError::from)
    }

    pub fn list_visible_stations(
        &self,
        user_id: &str,
        is_admin: bool,
    ) -> Result<Vec<StationRecord>, DbError> {
        let conn = self.conn.lock().unwrap();
        let now = now_unix();
        let sql = if is_admin {
            "SELECT s.id, s.name, s.owner_user_id, s.active_user_id, u.display_name,
                    s.claimed_at, s.settings_json, s.created_at, s.last_seen
             FROM stations s
             LEFT JOIN users u ON u.id = s.active_user_id
             ORDER BY s.created_at ASC"
        } else {
            "SELECT s.id, s.name, s.owner_user_id, s.active_user_id, u.display_name,
                    s.claimed_at, s.settings_json, s.created_at, s.last_seen
             FROM stations s
             LEFT JOIN users u ON u.id = s.active_user_id
             WHERE s.owner_user_id IS NULL OR s.owner_user_id = ?1
             ORDER BY s.created_at ASC"
        };
        let mut stmt = conn.prepare(sql)?;
        let mapper = |r: &rusqlite::Row<'_>| {
            let owner: Option<String> = r.get(2)?;
            let mut active: Option<String> = r.get(3)?;
            let mut active_name: Option<String> = r.get(4)?;
            let mut claimed_at: Option<i64> = r.get(5)?;
            // Auto-expire idle claims on shared stations
            if owner.is_none() {
                if let Some(c_at) = claimed_at {
                    if now - c_at > SHARED_STATION_IDLE_SECS {
                        active = None;
                        active_name = None;
                        claimed_at = None;
                    }
                }
            }
            let settings_s: String = r.get(6)?;
            let settings = serde_json::from_str(&settings_s).unwrap_or_else(|_| serde_json::json!({}));
            Ok(StationRecord {
                id: r.get(0)?,
                name: r.get(1)?,
                owner_user_id: owner,
                active_user_id: active,
                active_display_name: active_name,
                claimed_at,
                settings,
                created_at: r.get(7)?,
                last_seen: r.get(8)?,
            })
        };
        let rows = if is_admin {
            stmt.query_map([], mapper)?.collect::<Result<Vec<_>, _>>()?
        } else {
            stmt.query_map(params![user_id], mapper)?
                .collect::<Result<Vec<_>, _>>()?
        };
        Ok(rows)
    }

    pub fn claim_shared_station(
        &self,
        station_id: &str,
        user_id: &str,
        is_admin: bool,
        force: bool,
    ) -> Result<StationRecord, DbError> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let Some(st) = Self::fetch_station_in(&tx, station_id)? else {
            return Err(DbError::NotFound);
        };
        if let Some(ref owner) = st.owner_user_id {
            if owner == user_id {
                return Ok(st);
            }
            return Err(DbError::Forbidden(
                "personal station belongs to another user".into(),
            ));
        }
        let now = now_unix();
        let expired = st
            .claimed_at
            .is_none_or(|t| now - t > SHARED_STATION_IDLE_SECS);
        if let Some(ref current) = st.active_user_id {
            if current != user_id && !expired && !(is_admin && force) {
                let who = st.active_display_name.as_deref().unwrap_or("another user");
                return Err(DbError::Conflict(format!("station is currently in use by {who}")));
            }
        }
        tx.execute(
            "UPDATE stations SET active_user_id = ?1, claimed_at = ?2 WHERE id = ?3",
            params![user_id, now, station_id],
        )?;
        let updated = Self::fetch_station_in(&tx, station_id)?.ok_or(DbError::NotFound)?;
        tx.commit()?;
        Ok(updated)
    }

    pub fn release_shared_station(
        &self,
        station_id: &str,
        user_id: &str,
        is_admin: bool,
    ) -> Result<StationRecord, DbError> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let Some(st) = Self::fetch_station_in(&tx, station_id)? else {
            return Err(DbError::NotFound);
        };
        if st.owner_user_id.is_some() {
            return Err(DbError::BadRequest(
                "personal stations do not need to be released".into(),
            ));
        }
        if let Some(ref current) = st.active_user_id {
            if current != user_id && !is_admin {
                return Err(DbError::Forbidden(
                    "only the active user or an admin can release this station".into(),
                ));
            }
        }
        tx.execute(
            "UPDATE stations SET active_user_id = NULL, claimed_at = NULL WHERE id = ?1",
            params![station_id],
        )?;
        let updated = Self::fetch_station_in(&tx, station_id)?.ok_or(DbError::NotFound)?;
        tx.commit()?;
        Ok(updated)
    }

    pub fn get_station(&self, station_id: &str) -> Result<Option<StationRecord>, DbError> {
        let conn = self.conn.lock().unwrap();
        let now = now_unix();
        let Some(mut st) = Self::fetch_station_in(&conn, station_id)? else {
            return Ok(None);
        };
        if st.owner_user_id.is_none() {
            if let Some(c_at) = st.claimed_at {
                if now - c_at > SHARED_STATION_IDLE_SECS {
                    st.active_user_id = None;
                    st.active_display_name = None;
                    st.claimed_at = None;
                }
            }
        }
        Ok(Some(st))
    }

    /// Give a station a name of the server's (kept over the name its hello says), or, with an
    /// empty name, give the naming back to the station (its next hello or capture names it).
    pub fn rename_station(&self, station_id: &str, name: &str) -> Result<(), DbError> {
        let conn = self.conn.lock().unwrap();
        let changed = if name.is_empty() {
            conn.execute(
                "UPDATE stations SET settings_json = json_remove(settings_json, '$.renamed') WHERE id = ?1",
                params![station_id],
            )?
        } else {
            conn.execute(
                "UPDATE stations SET name = ?1, settings_json = json_set(settings_json, '$.renamed', json('true'))
                 WHERE id = ?2",
                params![name, station_id],
            )?
        };
        if changed == 0 {
            return Err(DbError::NotFound);
        }
        Ok(())
    }

    /// Forget a station: its record and the records of its captures. The cards it scanned stay
    /// where they are (in each workspace's tray and review queue, whoever's they are). The
    /// capture records must go: they name the workspace each capture went to, and whoever
    /// registers this station id next (any valid token can) must not follow, nor delete, those
    /// cards through them. Its capture counter stays: numbers are never handed out twice.
    /// Refused while a capture of it is still waiting to be read (it would land after).
    pub fn forget_station(&self, station_id: &str) -> Result<(), DbError> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let queued: i64 = tx.query_row(
            "SELECT COUNT(*) FROM pending_captures WHERE station_id = ?1",
            params![station_id],
            |r| r.get(0),
        )?;
        if queued > 0 {
            return Err(DbError::Conflict(format!(
                "{queued} capture(s) of this station are still being read: try again in a moment"
            )));
        }
        let changed = tx.execute("DELETE FROM stations WHERE id = ?1", params![station_id])?;
        if changed == 0 {
            return Err(DbError::NotFound);
        }
        tx.execute("DELETE FROM station_captures WHERE station_id = ?1", params![station_id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn update_station_setting(
        &self,
        station_id: &str,
        key: &str,
        value: &serde_json::Value,
    ) -> Result<(), DbError> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let cur: Option<String> = tx
            .query_row(
                "SELECT settings_json FROM stations WHERE id = ?1",
                params![station_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(cur) = cur else {
            return Err(DbError::NotFound);
        };
        let mut map = serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&cur)
            .unwrap_or_default();
        if value.is_null() {
            map.remove(key);
        } else {
            map.insert(key.to_string(), value.clone());
        }
        let encoded = serde_json::to_string(&map).unwrap_or_else(|_| "{}".to_string());
        tx.execute(
            "UPDATE stations SET settings_json = ?1, last_seen = ?2 WHERE id = ?3",
            params![encoded, now_unix(), station_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn set_station_owner(
        &self,
        station_id: &str,
        owner_user_id: Option<&str>,
    ) -> Result<StationRecord, DbError> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let changed = tx.execute(
            "UPDATE stations SET owner_user_id = ?1, active_user_id = ?1, claimed_at = NULL WHERE id = ?2",
            params![owner_user_id, station_id],
        )?;
        if changed == 0 {
            return Err(DbError::NotFound);
        }
        let updated = Self::fetch_station_in(&tx, station_id)?.ok_or(DbError::NotFound)?;
        tx.commit()?;
        Ok(updated)
    }

    pub fn get_server_setting(&self, key: &str) -> Result<Option<serde_json::Value>, DbError> {
        let conn = self.conn.lock().unwrap();
        let raw: Option<String> = conn
            .query_row(
                "SELECT value_json FROM server_settings WHERE key = ?1",
                params![key],
                |r| r.get(0),
            )
            .optional()?;
        Ok(raw.and_then(|s| serde_json::from_str(&s).ok()))
    }

    pub fn set_server_setting(&self, key: &str, value: &serde_json::Value) -> Result<(), DbError> {
        let conn = self.conn.lock().unwrap();
        let encoded = serde_json::to_string(value).unwrap_or_else(|_| "null".to_string());
        conn.execute(
            "INSERT INTO server_settings (key, value_json) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json",
            params![key, encoded],
        )?;
        Ok(())
    }

    pub fn enqueue_pending_capture(
        &self,
        user_id: &str,
        station_id: &str,
        capture_id: &str,
        file: &str,
        foil_file: &str,
        mode: &str,
        captured_at_ms: i64,
    ) -> Result<i64, DbError> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO pending_captures (user_id, station_id, capture_id, file, foil_file, mode, created_at, captured_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![user_id, station_id, capture_id, file, foil_file, mode, now_unix(), captured_at_ms],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn next_pending_capture(&self) -> Result<Option<PendingCapture>, DbError> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, user_id, station_id, capture_id, file, foil_file, mode, created_at,
                    COALESCE(captured_at_ms, created_at * 1000)
             FROM pending_captures ORDER BY id ASC LIMIT 1",
            [],
            |r| {
                Ok(PendingCapture {
                    id: r.get(0)?,
                    user_id: r.get(1)?,
                    station_id: r.get(2)?,
                    capture_id: r.get(3)?,
                    file: r.get(4)?,
                    foil_file: r.get(5)?,
                    mode: r.get(6)?,
                    created_at: r.get(7)?,
                    captured_at_ms: r.get(8)?,
                })
            },
        )
        .optional()
        .map_err(DbError::from)
    }

    pub fn delete_pending_capture(&self, id: i64) -> Result<(), DbError> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM pending_captures WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// Whether the queue still holds a job for this station's capture.
    pub fn has_queued_capture(&self, station_id: &str, capture_id: &str) -> Result<bool, DbError> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT 1 FROM pending_captures WHERE station_id = ?1 AND capture_id = ?2 LIMIT 1",
                params![station_id, capture_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    pub fn pending_capture_count(&self) -> i64 {
        let conn = self.conn.lock().unwrap();
        conn.query_row("SELECT COUNT(*) FROM pending_captures", [], |r| r.get(0))
            .unwrap_or(0)
    }

    // ---- Station capture registry (`station_captures`) ----

    const STATION_CAPTURE_COLUMNS: &'static str =
        "station_id, number, capture_id, sync_key, user_id, state, outcome_json, created_at, settled_at";

    fn station_capture_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<StationCapture> {
        Ok(StationCapture {
            station_id: r.get(0)?,
            number: r.get(1)?,
            capture_id: r.get(2)?,
            sync_key: r.get(3)?,
            user_id: r.get(4)?,
            state: r.get(5)?,
            outcome_json: r.get(6)?,
            created_at: r.get(7)?,
            settled_at: r.get(8)?,
        })
    }

    /// Put a capture on record as it arrives, before anything is saved or read. Asked and
    /// claimed in one transaction, so a retry crossing its first upload is still one capture.
    /// `sync_key` is the key a new capture gets (the caller makes a random one).
    pub fn register_capture(
        &self,
        station_id: &str,
        capture_id: &str,
        user_id: &str,
        sync_key: &str,
    ) -> Result<CaptureRegistration, DbError> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let known: Option<StationCapture> = tx
            .query_row(
                &format!(
                    "SELECT {} FROM station_captures WHERE station_id = ?1 AND capture_id = ?2",
                    Self::STATION_CAPTURE_COLUMNS
                ),
                params![station_id, capture_id],
                Self::station_capture_row,
            )
            .optional()?;
        let result = match known {
            Some(mut row) if row.state == "error" => {
                tx.execute(
                    "UPDATE station_captures SET state = 'pending', outcome_json = NULL, settled_at = NULL
                     WHERE station_id = ?1 AND number = ?2",
                    params![station_id, row.number],
                )?;
                row.state = "pending".into();
                row.outcome_json = None;
                row.settled_at = None;
                CaptureRegistration::Retried(row)
            }
            Some(row) => CaptureRegistration::Known(row),
            None => {
                tx.execute(
                    "INSERT INTO station_capture_counters (station_id, last_number) VALUES (?1, 1)
                     ON CONFLICT(station_id) DO UPDATE SET last_number = last_number + 1",
                    params![station_id],
                )?;
                let number: i64 = tx.query_row(
                    "SELECT last_number FROM station_capture_counters WHERE station_id = ?1",
                    params![station_id],
                    |r| r.get(0),
                )?;
                let now = now_unix();
                tx.execute(
                    "INSERT INTO station_captures (station_id, number, capture_id, sync_key, user_id, state, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, 'pending', ?6)",
                    params![station_id, number, capture_id, sync_key, user_id, now],
                )?;
                CaptureRegistration::New(StationCapture {
                    station_id: station_id.to_string(),
                    number,
                    capture_id: capture_id.to_string(),
                    sync_key: sync_key.to_string(),
                    user_id: user_id.to_string(),
                    state: "pending".into(),
                    outcome_json: None,
                    created_at: now,
                    settled_at: None,
                })
            }
        };
        tx.commit()?;
        Ok(result)
    }

    /// Record a capture's answer: `state` "settled" (final) or "error" (read again when sent again).
    /// A capture with no record (queued before the registry existed) is quietly left alone.
    pub fn settle_capture(
        &self,
        station_id: &str,
        capture_id: &str,
        state: &str,
        outcome: &serde_json::Value,
    ) -> Result<(), DbError> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE station_captures SET state = ?1, outcome_json = ?2, settled_at = ?3
             WHERE station_id = ?4 AND capture_id = ?5",
            params![state, outcome.to_string(), now_unix(), station_id, capture_id],
        )?;
        Ok(())
    }

    pub fn get_station_capture(&self, station_id: &str, number: i64) -> Result<Option<StationCapture>, DbError> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            &format!(
                "SELECT {} FROM station_captures WHERE station_id = ?1 AND number = ?2",
                Self::STATION_CAPTURE_COLUMNS
            ),
            params![station_id, number],
            Self::station_capture_row,
        )
        .optional()
        .map_err(DbError::from)
    }

    pub fn find_station_capture(&self, station_id: &str, capture_id: &str) -> Result<Option<StationCapture>, DbError> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            &format!(
                "SELECT {} FROM station_captures WHERE station_id = ?1 AND capture_id = ?2",
                Self::STATION_CAPTURE_COLUMNS
            ),
            params![station_id, capture_id],
            Self::station_capture_row,
        )
        .optional()
        .map_err(DbError::from)
    }

    /// Forget settled captures older than `max_age_secs`. Pending ones stay, and numbers are not
    /// reused (`station_capture_counters`). A phone asking about a forgotten one gets 404 and keeps its row.
    pub fn prune_station_captures(&self, max_age_secs: i64) -> Result<usize, DbError> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "DELETE FROM station_captures WHERE state != 'pending' AND COALESCE(settled_at, created_at) < ?1",
            params![now_unix() - max_age_secs],
        )?;
        Ok(n)
    }

    // ---- Per-User API Tokens (for MCP / AI assistants / scripts) ----

    pub fn create_api_token(
        &self,
        token_hash: &str,
        user_id: &str,
        label: &str,
        allow_writes: bool,
    ) -> Result<ApiTokenInfo, DbError> {
        let id = uuid::Uuid::new_v4().to_string();
        let now = now_unix();
        let clean_label: String = label.trim().chars().take(80).collect();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO api_tokens (id, token_hash, user_id, label, allow_writes, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, token_hash, user_id, clean_label, allow_writes as i64, now],
        )?;
        Ok(ApiTokenInfo {
            id,
            user_id: user_id.to_string(),
            label: clean_label,
            allow_writes,
            created_at: now,
            revoked_at: None,
        })
    }

    pub fn list_api_tokens(&self, user_id: &str) -> Result<Vec<ApiTokenInfo>, DbError> {
        let conn = self.conn.lock().unwrap();
        let mut st = conn.prepare(
            "SELECT id, user_id, label, allow_writes, created_at, revoked_at
             FROM api_tokens WHERE user_id = ?1 ORDER BY created_at DESC",
        )?;
        let rows = st.query_map(params![user_id], |r| {
            Ok(ApiTokenInfo {
                id: r.get(0)?,
                user_id: r.get(1)?,
                label: r.get(2)?,
                allow_writes: r.get::<_, i64>(3)? != 0,
                created_at: r.get(4)?,
                revoked_at: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn revoke_api_token(&self, token_id: &str, user_id: &str) -> Result<(), DbError> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE api_tokens SET revoked_at = ?1 WHERE id = ?2 AND user_id = ?3 AND revoked_at IS NULL",
            params![now_unix(), token_id, user_id],
        )?;
        if n == 0 {
            return Err(DbError::NotFound);
        }
        Ok(())
    }

    pub fn resolve_api_token(&self, token_hash: &str) -> Result<Option<(User, bool)>, DbError> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT u.id, u.username, u.display_name, u.role, u.disabled, u.created_at, t.allow_writes
             FROM api_tokens t
             JOIN users u ON u.id = t.user_id
             WHERE t.token_hash = ?1 AND t.revoked_at IS NULL AND u.disabled = 0",
            params![token_hash],
            |r| {
                let role_str: String = r.get(3)?;
                let role = if role_str == "admin" {
                    Role::Admin
                } else {
                    Role::Member
                };
                Ok((
                    User {
                        id: r.get(0)?,
                        username: r.get(1)?,
                        display_name: r.get(2)?,
                        role,
                        disabled: r.get::<_, i64>(4)? != 0,
                        created_at: r.get(5)?,
                    },
                    r.get::<_, i64>(6)? != 0,
                ))
            },
        )
        .optional()
        .map_err(DbError::from)
    }
}
