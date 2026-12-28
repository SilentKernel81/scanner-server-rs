use crate::cards_db::CardsDb;
use crate::db::DbError;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone, Serialize)]
pub struct InventoryItem {
    pub id: i64,
    pub game: String,
    pub card_id: Option<String>,
    pub card_name: String,
    pub set_name: String,
    pub set_code: Option<String>,
    pub card_number: String,
    pub rarity: Option<String>,
    pub type_line: Option<String>,
    pub mana_cost: Option<String>,
    pub colors: Option<String>,
    pub color_identity: Option<String>,
    pub cmc: Option<f64>,
    pub oracle_text: Option<String>,
    pub price_usd: Option<f64>,
    pub quantity: i64,
    pub condition: String,
    pub finish: String,
    pub timestamp: String,
    pub added_at: Option<String>,
    pub location: String,
    pub tags: String,
    pub image_uri: Option<String>,
    pub back_image_uri: Option<String>,
    pub decks: Vec<String>,
    /// Copies on this row not consumed by any deck (for "Not in a deck" spare-copy filtering).
    pub free_quantity: i64,
    pub trades: Vec<String>,
    pub held_quantity: i64,
    pub buylist_usd: Option<f64>,
    pub batches: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct InventoryStats {
    pub total_cards: i64,
    pub unique_entries: i64,
    pub total_value: Option<f64>,
    pub sets: Vec<String>,
    pub locations: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct InventoryFilter {
    pub search: Option<String>,
    pub set_code: Option<String>,
    pub finish: Option<String>,
    pub location: Option<String>,
    pub game: Option<String>,
    pub batch: Option<String>,
    pub limit: usize,
    pub offset: usize,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AddInventoryInput {
    pub game: Option<String>,
    pub card_id: Option<String>,
    pub card_name: Option<String>,
    pub set_name: Option<String>,
    pub set_code: Option<String>,
    pub card_number: Option<String>,
    pub rarity: Option<String>,
    pub type_line: Option<String>,
    pub mana_cost: Option<String>,
    pub colors: Option<String>,
    pub color_identity: Option<String>,
    pub price_usd: Option<f64>,
    pub quantity: Option<i64>,
    pub condition: Option<String>,
    pub finish: Option<String>,
    pub location: Option<String>,
    pub tags: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateInventoryInput {
    pub card_id: Option<String>,
    pub quantity: Option<i64>,
    pub condition: Option<String>,
    pub finish: Option<String>,
    pub location: Option<String>,
    pub tags: Option<String>,
    pub price_usd: Option<f64>,
    /// How many of the entry's copies take the new condition / finish / location / printing
    /// (the rest stay as they are); none: all of them.
    pub split_quantity: Option<i64>,
    /// Copies to add (or take away, negative) to what the entry has now - the page's − / +: a scan
    /// or another tab changing the entry meanwhile is kept (an absolute `quantity` would undo it)
    #[serde(default)]
    pub quantity_delta: Option<i64>,
}

/// Where copies of an entry go: the key columns they take.
pub struct CopyTarget<'a> {
    pub card_id: Option<String>,
    pub set_name: String,
    pub set_code: Option<String>,
    pub card_number: String,
    pub rarity: Option<String>,
    pub condition: &'a str,
    pub finish: &'a str,
    pub location: &'a str,
    pub price_usd: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BulkInventoryInput {
    pub ids: Vec<i64>,
    /// One of: "location", "add_tag", "remove_tag", "condition", "finish", "add_to_deck", "delete"
    pub action: String,
    pub value: Option<String>,
    pub deck_id: Option<i64>,
    pub board: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeckSummary {
    pub id: i64,
    pub game: String,
    pub name: String,
    pub format: String,
    pub notes: String,
    pub cover: String,
    pub cover_image: Option<String>,
    pub kind: String,
    pub exact_set: bool,
    /// Optional collection location (e.g. a Pre-Con box) linked to this paper deck.
    /// When non-empty, only inventory copies in this location count as owned by this deck.
    pub location: String,
    /// Non-empty when this deck was created via "I own this precon" and linked to an inventory batch.
    pub batch: String,
    pub card_count: i64,
    pub owned_count: i64,
    pub missing_count: i64,
    /// When `exact_set = true`, how many missing exact-printing slots are covered by other printings owned.
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub owned_other_printings_count: i64,
    /// When `exact_set = true`, how many cards are still missing even counting any printing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing_any_printing: Option<i64>,
    pub color_identity: String,
    pub total_value: Option<f64>,
    pub commanders: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
}

fn is_zero_i64(v: &i64) -> bool {
    *v == 0
}

#[derive(Debug, Clone, Serialize)]
pub struct DeckCardItem {
    pub id: i64,
    pub deck_id: i64,
    pub card_name: String,
    pub card_id: Option<String>,
    pub quantity: i64,
    pub board: String,
    pub owned_quantity: i64,
    /// When the deck has `exact_set = true`, how many copies the user owns in OTHER printings.
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub owned_other_printings: i64,
    pub image_uri: Option<String>,
    pub back_image_uri: Option<String>,
    pub mana_cost: Option<String>,
    pub cmc: Option<f64>,
    pub colors: Option<String>,
    pub color_identity: Option<String>,
    pub rarity: Option<String>,
    pub set_code: Option<String>,
    pub card_number: Option<String>,
    pub type_line: Option<String>,
    pub oracle_text: Option<String>,
    pub price_usd: Option<f64>,
    /// The user's other decks (of the same kind) that want this card too
    pub elsewhere: Vec<DeckUse>,
}

/// A deck wanting a card: `CollectionDb::needed_by_name`.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DeckUse {
    pub deck_id: i64,
    pub deck: String,
    pub quantity: i64,
}

/// A card of a deck from another site, resolved against the card data (`import_deck_entries`).
#[derive(Debug, Clone)]
pub struct DeckEntry {
    pub name: String,
    pub card_id: Option<String>,
    pub quantity: i64,
    pub board: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeckDetail {
    pub deck: DeckSummary,
    pub cards: Vec<DeckCardItem>,
    pub total_value: Option<f64>,
    pub legality: crate::legality::DeckLegalityReport,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateDeckInput {
    pub game: Option<String>,
    pub name: String,
    pub format: Option<String>,
    pub notes: Option<String>,
    pub kind: Option<String>,
    pub exact_set: Option<bool>,
    #[serde(default)]
    pub location: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateDeckInput {
    pub name: Option<String>,
    pub format: Option<String>,
    pub notes: Option<String>,
    pub cover: Option<String>,
    pub exact_set: Option<bool>,
    #[serde(default)]
    pub location: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpsertDeckCardInput {
    pub card_name: String,
    pub card_id: Option<String>,
    pub quantity: Option<i64>,
    pub board: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserScanPrefs {
    /// When true (default, matching legacy Scanned Inventory workflow), matched scans stage in
    /// Scanned Inventory (`scan_tray`) so you can check them and assign a location when moving to Collection.
    /// When false, matched scans add directly to `inventory`.
    #[serde(default = "default_true")]
    pub staging_mode: bool,
    #[serde(default)]
    pub default_location: String,
    #[serde(default = "default_condition_str")]
    pub default_condition: String,
    #[serde(default = "default_true")]
    pub sound_enabled: bool,
    #[serde(default = "default_high_val")]
    pub high_value_threshold: f64,
    /// Double-scan guard: the same card and finish taken twice by a station less than this many
    /// milliseconds apart is one card photographed twice (a real drop takes about a second).
    /// 0 = off. An older setting in seconds (`duplicate_guard_secs`) is converted.
    #[serde(default = "default_dup_guard_ms")]
    pub duplicate_guard_ms: u64,
    /// What to do on rapid duplicate scan: "review" | "skip" | "pause".
    #[serde(default = "default_dup_guard_action")]
    pub duplicate_guard_action: String,
    /// Auto-delete committed capture JPEGs older than N days (0 = keep forever).
    #[serde(default = "default_retention_days")]
    pub capture_retention_days: u32,
}

fn default_condition_str() -> String {
    "Near Mint".to_string()
}
fn default_true() -> bool {
    true
}
fn default_high_val() -> f64 {
    5.0
}
fn default_dup_guard_ms() -> u64 {
    1000
}
/// The longest double-scan window accepted (ms).
pub const MAX_DUP_GUARD_MS: u64 = 60_000;
fn default_dup_guard_action() -> String {
    "review".to_string()
}
fn default_retention_days() -> u32 {
    30
}

impl UserScanPrefs {
    /// Scan settings from their stored (or sent) JSON: a missing field takes its default, and an
    /// older `duplicate_guard_secs` becomes `duplicate_guard_ms`.
    pub fn from_json(mut v: Value) -> Option<Self> {
        if let Some(obj) = v.as_object_mut() {
            if !obj.contains_key("duplicate_guard_ms") {
                if let Some(secs) = obj.get("duplicate_guard_secs").and_then(Value::as_f64) {
                    obj.insert("duplicate_guard_ms".into(), json!((secs.max(0.0) * 1000.0).round() as u64));
                }
            }
        }
        let mut prefs: Self = serde_json::from_value(v).ok()?;
        prefs.duplicate_guard_ms = prefs.duplicate_guard_ms.min(MAX_DUP_GUARD_MS);
        Some(prefs)
    }
}

impl Default for UserScanPrefs {
    fn default() -> Self {
        Self {
            staging_mode: true,
            default_location: String::new(),
            default_condition: default_condition_str(),
            sound_enabled: true,
            high_value_threshold: 5.0,
            duplicate_guard_ms: default_dup_guard_ms(),
            duplicate_guard_action: default_dup_guard_action(),
            capture_retention_days: default_retention_days(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ScanTrayItem {
    pub id: i64,
    pub capture_id: String,
    pub station_id: String,
    pub capture_file: String,
    pub card_id: Option<String>,
    pub card_name: String,
    pub set_name: String,
    pub set_code: String,
    pub card_number: String,
    pub rarity: String,
    pub type_line: String,
    pub mana_cost: String,
    pub price_usd: Option<f64>,
    pub quantity: i64,
    pub condition: String,
    pub finish: String,
    pub match_source: String,
    pub committed_inventory_id: Option<i64>,
    pub image_uri: Option<String>,
    pub scanned_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewQueueItem {
    pub id: i64,
    pub capture_id: String,
    pub station_id: String,
    pub capture_file: String,
    pub reason: String,
    pub ocr_name: String,
    pub ocr_set: String,
    pub ocr_number: String,
    pub ocr_foil: String,
    pub provider: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ApproveReviewInput {
    pub card_id: String,
    pub quantity: Option<i64>,
    pub condition: Option<String>,
    pub finish: Option<String>,
    pub location: Option<String>,
    pub tags: Option<String>,
    /// "collection" (default) or "tray"
    pub destination: Option<String>,
    /// Several finishes at once (a quantity each), in place of `finish` / `quantity`; the
    /// capture's photo goes with the first
    pub finishes: Option<Vec<FinishQuantity>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FinishQuantity {
    pub finish: String,
    pub quantity: i64,
}

/// What one approval added, so that its Undo can take exactly that back (`review_approvals`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ApprovedPart {
    /// Copies added to a collection entry (merged into it when it existed); `after`: the
    /// entry's quantity right after (an Undo needs it unchanged); `linked`: the capture's
    /// photo was linked to it
    Collection { inventory_id: i64, quantity: i64, after: i64, finish: String, linked: bool },
    /// A staged row in the scanned cards
    Tray { tray_id: i64, quantity: i64 },
}

/// The message the trade-hold triggers abort with (see `migrate`).
pub const TRADE_HELD_MARKER: &str = "trade_held:";

/// Whether a SQLite error is one of the trade-hold triggers refusing a change.
pub fn is_trade_held_violation(e: &rusqlite::Error) -> bool {
    matches!(e, rusqlite::Error::SqliteFailure(_, Some(msg)) if msg.contains(TRADE_HELD_MARKER))
}

/// What a person is told when a change would take copies an open trade holds.
pub const TRADE_HELD_MESSAGE: &str =
    "This card is set aside in an open trade — remove it from the trade (or cancel the trade) first";

fn now_iso() -> String {
    chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

pub struct CollectionDb {
    conn: Connection,
}

impl CollectionDb {
    pub(crate) fn conn(&self) -> &Connection {
        &self.conn
    }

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
        let db = Self { conn };
        db.migrate()?;
        Ok(db)
    }

    fn migrate(&self) -> Result<(), DbError> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS inventory (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                game TEXT NOT NULL DEFAULT 'mtg',
                card_id TEXT,
                card_name TEXT NOT NULL,
                set_name TEXT NOT NULL,
                set_code TEXT,
                card_number TEXT NOT NULL DEFAULT '',
                rarity TEXT,
                type_line TEXT,
                mana_cost TEXT,
                colors TEXT,
                color_identity TEXT,
                price_usd REAL,
                quantity INTEGER NOT NULL DEFAULT 1 CHECK (typeof(quantity) = 'integer' AND quantity > 0),
                condition TEXT NOT NULL DEFAULT 'Near Mint',
                finish TEXT NOT NULL DEFAULT 'regular',
                timestamp TEXT NOT NULL,
                location TEXT NOT NULL DEFAULT '',
                tags TEXT NOT NULL DEFAULT '',
                added_at TEXT,
                added_quantity INTEGER,
                UNIQUE(game, card_name, set_name, card_number, condition, finish, location)
            );
            CREATE INDEX IF NOT EXISTS idx_inventory_name ON inventory(card_name);
            CREATE INDEX IF NOT EXISTS idx_inventory_set ON inventory(set_code);

            CREATE TABLE IF NOT EXISTS inventory_captures (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                inventory_id INTEGER NOT NULL REFERENCES inventory(id) ON DELETE CASCADE,
                file TEXT NOT NULL,
                captured_at TEXT NOT NULL,
                station TEXT,
                capture_key TEXT
            );

            CREATE TABLE IF NOT EXISTS decks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                game TEXT NOT NULL DEFAULT 'mtg',
                name TEXT NOT NULL,
                format TEXT NOT NULL DEFAULT 'commander',
                notes TEXT NOT NULL DEFAULT '',
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                cover TEXT NOT NULL DEFAULT '',
                kind TEXT NOT NULL DEFAULT 'paper' CHECK (kind IN ('paper', 'arena')),
                arena_id TEXT NOT NULL DEFAULT '',
                exact_set INTEGER NOT NULL DEFAULT 0 CHECK (exact_set IN (0, 1)),
                location TEXT NOT NULL DEFAULT '',
                batch TEXT NOT NULL DEFAULT ''
            );

            CREATE TABLE IF NOT EXISTS deck_cards (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                deck_id INTEGER NOT NULL REFERENCES decks(id) ON DELETE CASCADE,
                card_name TEXT NOT NULL,
                card_id TEXT,
                quantity INTEGER NOT NULL DEFAULT 1 CHECK (typeof(quantity) = 'integer' AND quantity > 0),
                board TEXT NOT NULL DEFAULT 'main' CHECK (board IN ('commander', 'main', 'side')),
                UNIQUE(deck_id, card_name, board)
            );

            CREATE TABLE IF NOT EXISTS scan_tray (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                capture_id TEXT NOT NULL,
                station_id TEXT NOT NULL DEFAULT '',
                capture_file TEXT NOT NULL DEFAULT '',
                card_id TEXT,
                card_name TEXT NOT NULL,
                set_name TEXT NOT NULL DEFAULT '',
                set_code TEXT NOT NULL DEFAULT '',
                card_number TEXT NOT NULL DEFAULT '',
                rarity TEXT NOT NULL DEFAULT '',
                type_line TEXT NOT NULL DEFAULT '',
                mana_cost TEXT NOT NULL DEFAULT '',
                price_usd REAL,
                quantity INTEGER NOT NULL DEFAULT 1,
                condition TEXT NOT NULL DEFAULT 'Near Mint',
                finish TEXT NOT NULL DEFAULT 'regular',
                match_source TEXT NOT NULL DEFAULT 'ocr',
                committed_inventory_id INTEGER,
                scanned_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS review_queue (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                capture_id TEXT NOT NULL,
                station_id TEXT NOT NULL DEFAULT '',
                capture_file TEXT NOT NULL,
                reason TEXT NOT NULL DEFAULT 'Unidentified',
                ocr_name TEXT NOT NULL DEFAULT '',
                ocr_set TEXT NOT NULL DEFAULT '',
                ocr_number TEXT NOT NULL DEFAULT '',
                ocr_foil TEXT NOT NULL DEFAULT 'regular',
                provider TEXT NOT NULL DEFAULT '',
                created_at TEXT NOT NULL
            );

            -- The latest review approval, for its Undo (kept across restarts; one row)
            CREATE TABLE IF NOT EXISTS review_approvals (
                id INTEGER PRIMARY KEY,
                review_json TEXT NOT NULL,
                parts_json TEXT NOT NULL,
                card_name TEXT NOT NULL,
                approved_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS user_scan_prefs (
                key TEXT PRIMARY KEY,
                value_json TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS inventory_batches (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                batch TEXT NOT NULL,
                inventory_id INTEGER NOT NULL REFERENCES inventory(id) ON DELETE CASCADE,
                added_at TEXT NOT NULL,
                quantity INTEGER NOT NULL CHECK (typeof(quantity) = 'integer' AND quantity > 0),
                UNIQUE(batch, inventory_id)
            );
            CREATE INDEX IF NOT EXISTS idx_batches_entry ON inventory_batches(inventory_id);

            CREATE TABLE IF NOT EXISTS trades (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                game TEXT NOT NULL DEFAULT 'mtg',
                name TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'done')),
                created_at TEXT NOT NULL,
                closed_at TEXT
            );

            CREATE TABLE IF NOT EXISTS trade_cards (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                trade_id INTEGER NOT NULL REFERENCES trades(id) ON DELETE CASCADE,
                inventory_id INTEGER REFERENCES inventory(id),
                quantity INTEGER NOT NULL CHECK (typeof(quantity) = 'integer' AND quantity > 0),
                card TEXT,
                UNIQUE(trade_id, inventory_id)
            );

            -- What a trade receives from someone else's collection (others.db): a snapshot of the
            -- card, never an entry here - confirming the trade adds nothing to the collection.
            CREATE TABLE IF NOT EXISTS trade_receives (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                trade_id INTEGER NOT NULL REFERENCES trades(id) ON DELETE CASCADE,
                source TEXT NOT NULL,
                key TEXT NOT NULL,
                card TEXT NOT NULL,
                quantity INTEGER NOT NULL CHECK (typeof(quantity) = 'integer' AND quantity > 0),
                most INTEGER NOT NULL,
                UNIQUE (trade_id, source, key)
            );

            -- Copies an open trade holds stay in the collection until the trade is confirmed or
            -- cancelled, whatever code path tries to remove them (a trade lets go of its entry
            -- first: confirm sets trade_cards.inventory_id = NULL before taking the copies).
            CREATE TRIGGER IF NOT EXISTS inventory_keeps_trade_held_qty
            BEFORE UPDATE OF quantity ON inventory
            WHEN NEW.quantity < (
                SELECT COALESCE(SUM(tc.quantity), 0)
                FROM trade_cards tc JOIN trades t ON t.id = tc.trade_id
                WHERE t.status = 'open' AND tc.inventory_id = NEW.id)
            BEGIN
                SELECT RAISE(ABORT, 'trade_held: copies are set aside in an open trade');
            END;
            CREATE TRIGGER IF NOT EXISTS inventory_keeps_trade_held_entry
            BEFORE DELETE ON inventory
            WHEN EXISTS (
                SELECT 1 FROM trade_cards tc JOIN trades t ON t.id = tc.trade_id
                WHERE t.status = 'open' AND tc.inventory_id = OLD.id)
            BEGIN
                SELECT RAISE(ABORT, 'trade_held: copies are set aside in an open trade');
            END;",
        )?;
        let has_deck_location: bool = self
            .conn
            .prepare("PRAGMA table_info(decks)")?
            .query_map([], |r| r.get::<_, String>(1))?
            .flatten()
            .any(|c| c == "location");
        if !has_deck_location {
            self.conn.execute(
                "ALTER TABLE decks ADD COLUMN location TEXT NOT NULL DEFAULT ''",
                [],
            )?;
        }
        let has_deck_batch: bool = self
            .conn
            .prepare("PRAGMA table_info(decks)")?
            .query_map([], |r| r.get::<_, String>(1))?
            .flatten()
            .any(|c| c == "batch");
        if !has_deck_batch {
            self.conn.execute(
                "ALTER TABLE decks ADD COLUMN batch TEXT NOT NULL DEFAULT ''",
                [],
            )?;
            self.backfill_precon_deck_batches();
        }
        Ok(())
    }

    /// Link pre-existing precon decks (created before `decks.batch` existed) to their matching
    /// unclaimed `precon-%` batch written in the same transaction.
    fn backfill_precon_deck_batches(&self) {
        let decks: Vec<(i64, String)> = match self.conn.prepare(
            "SELECT id, created_at FROM decks WHERE kind = 'paper' AND exact_set = 1 AND batch = ''",
        ) {
            Ok(mut st) => st
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .ok()
                .map(|rows| rows.flatten().collect())
                .unwrap_or_default(),
            Err(_) => return,
        };
        for (deck_id, created_at) in decks {
            let candidates: Vec<String> = match self.conn.prepare(
                "SELECT ib.batch
                 FROM inventory_batches ib
                 JOIN inventory i ON i.id = ib.inventory_id
                 WHERE ib.batch LIKE 'precon-%'
                   AND ib.batch NOT IN (SELECT batch FROM decks WHERE batch != '')
                 GROUP BY ib.batch
                 HAVING ABS((julianday(MAX(ib.added_at)) - julianday(?1)) * 86400.0) <= 30.0
                    AND SUM(CASE WHEN EXISTS (
                            SELECT 1 FROM deck_cards dc
                            WHERE dc.deck_id = ?2 AND dc.card_id = i.card_id
                        ) THEN 1 ELSE 0 END) > 0
                    AND SUM(CASE WHEN COALESCE(i.card_id, '') != '' AND NOT EXISTS (
                            SELECT 1 FROM deck_cards dc
                            WHERE dc.deck_id = ?2 AND dc.card_id = i.card_id
                        ) THEN 1 ELSE 0 END) = 0",
            ) {
                Ok(mut st) => st
                    .query_map(params![created_at, deck_id], |r| r.get::<_, String>(0))
                    .ok()
                    .map(|rows| rows.flatten().collect())
                    .unwrap_or_default(),
                Err(_) => continue,
            };
            if candidates.len() == 1 {
                let _ = self.conn.execute(
                    "UPDATE decks SET batch = ?1 WHERE id = ?2",
                    params![candidates[0], deck_id],
                );
            }
        }
    }

    /// Run `f` as one unit: everything it writes is committed together, or nothing is when it
    /// fails. Outermost call: `BEGIN IMMEDIATE` (takes the write lock up front, so a read
    /// followed by a write can't fail half-way on another connection's commit). Nested calls
    /// become SAVEPOINTs, so a function using this can call another that also does.
    pub fn atomically<T>(&self, f: impl FnOnce() -> Result<T, DbError>) -> Result<T, DbError> {
        let outermost = self.conn.is_autocommit();
        let (begin, commit, rollback) = if outermost {
            ("BEGIN IMMEDIATE", "COMMIT", "ROLLBACK")
        } else {
            (
                "SAVEPOINT atomically",
                "RELEASE atomically",
                "ROLLBACK TO atomically; RELEASE atomically",
            )
        };
        self.conn.execute_batch(begin)?;
        match f() {
            Ok(value) => match self.conn.execute_batch(commit) {
                Ok(()) => Ok(value),
                Err(e) => {
                    let _ = self.conn.execute_batch(rollback);
                    Err(DbError::Sql(e))
                }
            },
            Err(e) => {
                let _ = self.conn.execute_batch(rollback);
                Err(e)
            }
        }
    }

    /// Copy legacy `inventory`, `inventory_captures`, `decks`, and `deck_cards` out of a
    /// legacy single-user `cards_database.db` without modifying `cards_database.db`.
    pub fn adopt_from_legacy_cards_db(&self, legacy_cards_db: &Path) -> Result<Vec<String>, DbError> {
        if !legacy_cards_db.is_file() {
            return Ok(Vec::new());
        }
        // Only adopt if our collection DB is currently empty
        let existing_inv: i64 =
            self.conn.query_row("SELECT COUNT(*) FROM inventory", [], |r| r.get(0))?;
        let existing_decks: i64 =
            self.conn.query_row("SELECT COUNT(*) FROM decks", [], |r| r.get(0))?;
        if existing_inv > 0 || existing_decks > 0 {
            return Ok(Vec::new());
        }

        let path_str = legacy_cards_db.to_string_lossy().replace('\'', "''");
        self.conn
            .execute_batch(&format!("ATTACH DATABASE '{path_str}' AS legacy;"))?;

        let mut adopted = Vec::new();
        let has_table = |name: &str| -> bool {
            self.conn
                .query_row(
                    "SELECT 1 FROM legacy.sqlite_master WHERE type='table' AND name=?1",
                    params![name],
                    |_| Ok(1i64),
                )
                .optional()
                .ok()
                .flatten()
                .is_some()
        };

        let copy_res: Result<(), DbError> = (|| {
            if has_table("inventory") {
                let n: i64 = self
                    .conn
                    .query_row("SELECT COUNT(*) FROM legacy.inventory", [], |r| r.get(0))
                    .unwrap_or(0);
                if n > 0 {
                    self.conn.execute(
                        "INSERT OR IGNORE INTO main.inventory
                            (id, game, card_id, card_name, set_name, set_code, card_number, rarity,
                             type_line, mana_cost, colors, color_identity, price_usd, quantity,
                             condition, finish, timestamp, location, tags, added_at, added_quantity)
                         SELECT id, COALESCE(game,'mtg'), card_id, card_name, set_name, set_code,
                                COALESCE(card_number,''), rarity, type_line, mana_cost, colors,
                                color_identity, price_usd, quantity, COALESCE(condition,'Near Mint'),
                                COALESCE(finish,'regular'), timestamp, COALESCE(location,''),
                                COALESCE(tags,''), added_at, added_quantity
                         FROM legacy.inventory",
                        [],
                    )?;
                    adopted.push(format!("inventory ({n} rows)"));
                }
            }
            if has_table("inventory_captures") {
                let n: i64 = self
                    .conn
                    .query_row("SELECT COUNT(*) FROM legacy.inventory_captures", [], |r| r.get(0))
                    .unwrap_or(0);
                if n > 0 {
                    let _ = self.conn.execute(
                        "INSERT OR IGNORE INTO main.inventory_captures (id, inventory_id, file, captured_at, station)
                         SELECT id, inventory_id, file, captured_at, station FROM legacy.inventory_captures",
                        [],
                    );
                }
            }
            if has_table("decks") {
                let n: i64 = self
                    .conn
                    .query_row("SELECT COUNT(*) FROM legacy.decks", [], |r| r.get(0))
                    .unwrap_or(0);
                if n > 0 {
                    // Check which optional columns exist in legacy.decks (older DBs may omit cover/kind/exact_set)
                    let cols: Vec<String> = {
                        let mut st = self.conn.prepare("PRAGMA legacy.table_info(decks)")?;
                        let rows = st.query_map([], |r| r.get::<_, String>(1))?;
                        rows.flatten().collect()
                    };
                    let sel_cover = if cols.iter().any(|c| c == "cover") { "COALESCE(cover,'')" } else { "''" };
                    let sel_kind = if cols.iter().any(|c| c == "kind") { "COALESCE(kind,'paper')" } else { "'paper'" };
                    let sel_arena = if cols.iter().any(|c| c == "arena_id") { "COALESCE(arena_id,'')" } else { "''" };
                    let sel_exact = if cols.iter().any(|c| c == "exact_set") { "COALESCE(exact_set,0)" } else { "0" };
                    let sel_location = if cols.iter().any(|c| c == "location") { "COALESCE(location,'')" } else { "''" };
                    self.conn.execute(
                        &format!(
                            "INSERT OR IGNORE INTO main.decks
                                (id, game, name, format, notes, created_at, updated_at, cover, kind, arena_id, exact_set, location)
                             SELECT id, game, name, format, COALESCE(notes,''), created_at, updated_at,
                                    {sel_cover}, {sel_kind}, {sel_arena}, {sel_exact}, {sel_location}
                             FROM legacy.decks"
                        ),
                        [],
                    )?;
                    adopted.push(format!("decks ({n} rows)"));
                }
            }
            if has_table("deck_cards") {
                let n: i64 = self
                    .conn
                    .query_row("SELECT COUNT(*) FROM legacy.deck_cards", [], |r| r.get(0))
                    .unwrap_or(0);
                if n > 0 {
                    self.conn.execute(
                        "INSERT OR IGNORE INTO main.deck_cards (id, deck_id, card_name, card_id, quantity, board)
                         SELECT id, deck_id, card_name, card_id, quantity, board FROM legacy.deck_cards",
                        [],
                    )?;
                }
            }
            Ok(())
        })();

        let _ = self.conn.execute_batch("DETACH DATABASE legacy;");
        copy_res?;
        Ok(adopted)
    }

    // ---- Inventory ----

    pub fn list_inventory(
        &self,
        filter: &InventoryFilter,
        cards_db: &CardsDb,
        include_prices: bool,
        include_locations: bool,
    ) -> Result<(Vec<InventoryItem>, i64), DbError> {
        let mut where_clauses = Vec::new();
        let mut vals: Vec<rusqlite::types::Value> = Vec::new();

        if let Some(ref g) = filter.game.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            where_clauses.push("game = ?".to_string());
            vals.push((*g).to_string().into());
        }
        if let Some(ref sc) = filter.set_code.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            where_clauses.push("LOWER(COALESCE(set_code,'')) = LOWER(?)".to_string());
            vals.push((*sc).to_string().into());
        }
        if let Some(ref f) = filter.finish.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            where_clauses.push("LOWER(finish) = LOWER(?)".to_string());
            vals.push((*f).to_string().into());
        }
        if include_locations {
            if let Some(ref loc) = filter.location.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                where_clauses.push("location = ?".to_string());
                vals.push((*loc).to_string().into());
            }
        }
        if let Some(ref b) = filter.batch.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            where_clauses.push(
                "id IN (SELECT inventory_id FROM inventory_batches WHERE batch = ?)".to_string(),
            );
            vals.push((*b).to_string().into());
        }
        if let Some(ref q) = filter.search.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let like = format!("%{}%", q.to_ascii_lowercase());
            where_clauses.push(
                "(LOWER(card_name) LIKE ? OR LOWER(set_name) LIKE ? OR LOWER(COALESCE(set_code,'')) LIKE ? OR card_number = ?)".to_string(),
            );
            vals.push(like.clone().into());
            vals.push(like.clone().into());
            vals.push(like.into());
            vals.push((*q).to_string().into());
        }

        let where_sql = if where_clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", where_clauses.join(" AND "))
        };

        let total: i64 = {
            let sql = format!("SELECT COUNT(*) FROM inventory {where_sql}");
            let mut stmt = self.conn.prepare(&sql)?;
            stmt.query_row(rusqlite::params_from_iter(vals.iter()), |r| r.get(0))?
        };

        let lim = if filter.limit == 0 {
            50_000i64
        } else {
            filter.limit.clamp(1, 50_000) as i64
        };
        let off = filter.offset as i64;
        let mut page_vals = vals;
        page_vals.push(lim.into());
        page_vals.push(off.into());

        let sql = format!(
            "SELECT id, game, card_id, card_name, set_name, set_code, card_number, rarity,
                    type_line, mana_cost, colors, color_identity, price_usd, quantity,
                    condition, finish, timestamp, added_at, location, tags
             FROM inventory {where_sql}
             ORDER BY COALESCE(added_at, timestamp) DESC, id DESC
             LIMIT ? OFFSET ?"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let mut items: Vec<InventoryItem> = stmt
            .query_map(rusqlite::params_from_iter(page_vals.iter()), |r| {
                Ok(InventoryItem {
                    id: r.get(0)?,
                    game: r.get(1)?,
                    card_id: r.get(2)?,
                    card_name: r.get(3)?,
                    set_name: r.get(4)?,
                    set_code: r.get(5)?,
                    card_number: r.get(6)?,
                    rarity: r.get(7)?,
                    type_line: r.get(8)?,
                    mana_cost: r.get(9)?,
                    colors: r.get(10)?,
                    color_identity: r.get(11)?,
                    cmc: None,
                    oracle_text: None,
                    price_usd: r.get(12)?,
                    quantity: r.get(13)?,
                    condition: r.get(14)?,
                    finish: r.get(15)?,
                    timestamp: r.get(16)?,
                    added_at: r.get(17)?,
                    location: r.get(18)?,
                    tags: r.get(19)?,
                    image_uri: None,
                    back_image_uri: None,
                    decks: Vec::new(),
                    free_quantity: r.get(13)?,
                    trades: Vec::new(),
                    held_quantity: 0,
                    buylist_usd: None,
                    batches: Vec::new(),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        // Compute per-row deck attribution (location-aware) and spare free_quantity across full paper inventory
        let (decks_by_inv, free_by_inv) = self.paper_deck_allocations();
        let trade_holds = self.open_trade_holds();
        let batch_map = self.batches_by_inventory();

        // Enrich with live image_uri, back_image_uri, cmc, oracle_text, colors, rarity & price from cards_database.db
        let ids: Vec<String> = items.iter().filter_map(|i| i.card_id.clone()).collect();
        let catalog = cards_db.lookup_many(&ids);
        let missing_names: Vec<String> = items
            .iter()
            .filter(|i| {
                i.card_id
                    .as_ref()
                    .and_then(|id| catalog.get(id))
                    .is_none()
            })
            .map(|i| i.card_name.clone())
            .collect();
        let by_name = cards_db.lookup_by_names(&missing_names);

        for item in &mut items {
            let info = item
                .card_id
                .as_ref()
                .and_then(|id| catalog.get(id))
                .or_else(|| by_name.get(&item.card_name.to_ascii_lowercase()));

            if let Some(card) = info {
                if !card.image_uri.is_empty() {
                    item.image_uri = Some(card.image_uri.clone());
                }
                if !card.back_image_uri.is_empty() {
                    item.back_image_uri = Some(card.back_image_uri.clone());
                }
                item.cmc = card.cmc;
                if !card.oracle_text.is_empty() {
                    item.oracle_text = Some(card.oracle_text.clone());
                }
                if !card.colors.is_empty() {
                    item.colors = Some(card.colors.clone());
                }
                if !card.color_identity.is_empty() {
                    item.color_identity = Some(card.color_identity.clone());
                }
                if item.mana_cost.as_deref().unwrap_or("").is_empty() && !card.mana_cost.is_empty()
                {
                    item.mana_cost = Some(card.mana_cost.clone());
                }
                if item.type_line.as_deref().unwrap_or("").is_empty() && !card.type_line.is_empty()
                {
                    item.type_line = Some(card.type_line.clone());
                }
                if item.rarity.as_deref().unwrap_or("").is_empty() && !card.rarity.is_empty() {
                    item.rarity = Some(card.rarity.clone());
                }
                if include_prices {
                    if let Some(p) = CardsDb::price_for_finish(card, &item.finish) {
                        item.price_usd = Some(p);
                    }
                }
            }
            if let Some(dlist) = decks_by_inv.get(&item.id) {
                item.decks = dlist.clone();
            }
            if let Some(&fq) = free_by_inv.get(&item.id) {
                item.free_quantity = fq;
            }
            if let Some((hq, tnames)) = trade_holds.get(&item.id) {
                item.held_quantity = *hq;
                item.trades = tnames.clone();
            }
            if let Some(bs) = batch_map.get(&item.id) {
                item.batches = bs.clone();
            }
            if !include_prices {
                item.price_usd = None;
            }
            if !include_locations {
                item.location.clear();
            }
        }

        Ok((items, total))
    }

    pub fn inventory_stats(
        &self,
        include_prices: bool,
        include_locations: bool,
    ) -> Result<InventoryStats, DbError> {
        let (total_cards, unique_entries, total_val): (i64, i64, f64) = self.conn.query_row(
            "SELECT COALESCE(SUM(quantity), 0), COUNT(*), COALESCE(SUM(COALESCE(price_usd, 0.0) * quantity), 0.0)
             FROM inventory",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;

        let sets: Vec<String> = {
            let mut st = self.conn.prepare(
                "SELECT DISTINCT UPPER(set_code) FROM inventory WHERE set_code IS NOT NULL AND set_code != '' ORDER BY 1",
            )?;
            let rows = st.query_map([], |r| r.get::<_, String>(0))?;
            rows.flatten().collect()
        };

        let locations = if include_locations {
            let mut st = self.conn.prepare(
                "SELECT DISTINCT location FROM inventory WHERE location != '' ORDER BY 1",
            )?;
            let rows = st.query_map([], |r| r.get::<_, String>(0))?;
            rows.flatten().collect()
        } else {
            Vec::new()
        };

        Ok(InventoryStats {
            total_cards,
            unique_entries,
            total_value: include_prices.then(|| (total_val * 100.0).round() / 100.0),
            sets,
            locations,
        })
    }

    pub fn add_inventory(
        &self,
        input: &AddInventoryInput,
        cards_db: &CardsDb,
    ) -> Result<InventoryItem, DbError> {
        let qty = input.quantity.unwrap_or(1);
        if qty <= 0 {
            return Err(DbError::BadRequest("quantity must be positive".into()));
        }
        let game = input.game.as_deref().unwrap_or("mtg").trim().to_string();
        let condition = input
            .condition
            .as_deref()
            .unwrap_or("Near Mint")
            .trim()
            .to_string();
        let finish = input
            .finish
            .as_deref()
            .unwrap_or("regular")
            .trim()
            .to_ascii_lowercase();
        let location = input.location.as_deref().unwrap_or("").trim().to_string();
        let tags = input.tags.as_deref().unwrap_or("").trim().to_string();

        // Auto-populate metadata from shared cards_database.db if card_id or set+number is supplied
        let looked_up = input
            .card_id
            .as_deref()
            .and_then(|id| cards_db.get_by_id(id))
            .or_else(|| match (input.set_code.as_deref(), input.card_number.as_deref()) {
                (Some(sc), Some(cn)) if !sc.is_empty() && !cn.is_empty() => {
                    cards_db.get_by_set_number(sc, cn)
                }
                _ => None,
            });

        let card_id = input
            .card_id
            .clone()
            .or_else(|| looked_up.as_ref().map(|c| c.id.clone()));
        let card_name = input
            .card_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| looked_up.as_ref().map(|c| c.name.clone()))
            .ok_or_else(|| DbError::BadRequest("card_name or valid card_id is required".into()))?;
        let set_name = input
            .set_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| looked_up.as_ref().map(|c| c.set_name.clone()))
            .unwrap_or_else(|| "Unknown Set".to_string());
        let set_code = input
            .set_code
            .clone()
            .or_else(|| looked_up.as_ref().map(|c| c.set_code.clone()));
        let card_number = input
            .card_number
            .clone()
            .or_else(|| looked_up.as_ref().map(|c| c.collector_number.clone()))
            .unwrap_or_default();
        let rarity = input
            .rarity
            .clone()
            .or_else(|| looked_up.as_ref().map(|c| c.rarity.clone()));
        let type_line = input
            .type_line
            .clone()
            .or_else(|| looked_up.as_ref().map(|c| c.type_line.clone()));
        let mana_cost = input
            .mana_cost
            .clone()
            .or_else(|| looked_up.as_ref().map(|c| c.mana_cost.clone()));
        let colors = input
            .colors
            .clone()
            .or_else(|| looked_up.as_ref().map(|c| c.colors.clone()));
        let color_identity = input
            .color_identity
            .clone()
            .or_else(|| looked_up.as_ref().map(|c| c.color_identity.clone()));
        let price_usd = input.price_usd.or_else(|| {
            looked_up
                .as_ref()
                .and_then(|c| CardsDb::price_for_finish(c, &finish))
        });
        let ts = now_iso();

        self.conn.execute(
            "INSERT INTO inventory
                (game, card_id, card_name, set_name, set_code, card_number, rarity,
                 type_line, mana_cost, colors, color_identity, price_usd, quantity,
                 condition, finish, timestamp, location, tags, added_at, added_quantity)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?16, ?13)
             ON CONFLICT(game, card_name, set_name, card_number, condition, finish, location)
             DO UPDATE SET
                quantity = quantity + excluded.quantity,
                timestamp = excluded.timestamp,
                card_id = COALESCE(excluded.card_id, inventory.card_id),
                price_usd = COALESCE(excluded.price_usd, inventory.price_usd)",
            params![
                game,
                card_id,
                card_name,
                set_name,
                set_code,
                card_number,
                rarity,
                type_line,
                mana_cost,
                colors,
                color_identity,
                price_usd,
                qty,
                condition,
                finish,
                ts,
                location,
                tags,
            ],
        )?;

        let id: i64 = self.conn.query_row(
            "SELECT id FROM inventory
             WHERE game=?1 AND card_name=?2 AND set_name=?3 AND card_number=?4 AND condition=?5 AND finish=?6 AND location=?7",
            params![game, card_name, set_name, card_number, condition, finish, location],
            |r| r.get(0),
        )?;
        self.get_inventory_item(id, cards_db)?
            .ok_or(DbError::NotFound)
    }

    pub fn get_inventory_item(&self, id: i64, cards_db: &CardsDb) -> Result<Option<InventoryItem>, DbError> {
        let item = self
            .conn
            .query_row(
                "SELECT id, game, card_id, card_name, set_name, set_code, card_number, rarity,
                        type_line, mana_cost, colors, color_identity, price_usd, quantity,
                        condition, finish, timestamp, added_at, location, tags
                 FROM inventory WHERE id = ?1",
                params![id],
                |r| {
                    Ok(InventoryItem {
                        id: r.get(0)?,
                        game: r.get(1)?,
                        card_id: r.get(2)?,
                        card_name: r.get(3)?,
                        set_name: r.get(4)?,
                        set_code: r.get(5)?,
                        card_number: r.get(6)?,
                        rarity: r.get(7)?,
                        type_line: r.get(8)?,
                        mana_cost: r.get(9)?,
                        colors: r.get(10)?,
                        color_identity: r.get(11)?,
                        cmc: None,
                        oracle_text: None,
                        price_usd: r.get(12)?,
                        quantity: r.get(13)?,
                        condition: r.get(14)?,
                        finish: r.get(15)?,
                        timestamp: r.get(16)?,
                        added_at: r.get(17)?,
                        location: r.get(18)?,
                        tags: r.get(19)?,
                        image_uri: None,
                        back_image_uri: None,
                        decks: Vec::new(),
                        free_quantity: r.get(13)?,
                        trades: Vec::new(),
                        held_quantity: 0,
                        buylist_usd: None,
                        batches: Vec::new(),
                    })
                },
            )
            .optional()?;
        Ok(item.map(|mut i| {
            let (hq, tnames) = self.open_trade_holds().remove(&i.id).unwrap_or_default();
            i.held_quantity = hq;
            i.trades = tnames;
            if let Some(bs) = self.batches_by_inventory().remove(&i.id) {
                i.batches = bs;
            }
            if let Some(card) = i.card_id.as_deref().and_then(|cid| cards_db.get_by_id(cid)) {
                if !card.image_uri.is_empty() {
                    i.image_uri = Some(card.image_uri);
                }
                if !card.back_image_uri.is_empty() {
                    i.back_image_uri = Some(card.back_image_uri);
                }
                i.cmc = card.cmc;
                if !card.oracle_text.is_empty() {
                    i.oracle_text = Some(card.oracle_text);
                }
            }
            let (mut decks_by_inv, free_by_inv) = self.paper_deck_allocations();
            if let Some(dlist) = decks_by_inv.remove(&i.id) {
                i.decks = dlist;
            }
            if let Some(&fq) = free_by_inv.get(&i.id) {
                i.free_quantity = fq;
            }
            i
        }))
    }

    /// Change an entry (legacy `update_card`). A new condition, finish, location or printing
    /// applies to `split_quantity` of its copies (all when none): they move to the entry with that
    /// key - an entry that already has it takes them (merged), otherwise this one changes or a new
    /// one is made - with their scans, batches and add history ([`Self::move_copies`]). Quantity,
    /// tags and price change this entry itself. All of it at once or nothing.
    pub fn update_inventory(
        &self,
        id: i64,
        input: &UpdateInventoryInput,
        cards_db: &CardsDb,
    ) -> Result<InventoryItem, DbError> {
        self.atomically(|| {
            let Some(cur) = self.get_inventory_item(id, cards_db)? else {
                return Err(DbError::NotFound);
            };
            let qty = match input.quantity_delta {
                Some(d) => cur
                    .quantity
                    .checked_add(d)
                    .ok_or_else(|| DbError::BadRequest("quantity out of range".into()))?,
                None => input.quantity.unwrap_or(cur.quantity),
            };
            if qty <= 0 {
                return Err(DbError::BadRequest("quantity must be positive".into()));
            }
            let held = self.open_trade_held_qty(id);
            if qty < held {
                return Err(DbError::Conflict(format!(
                    "Cannot reduce quantity below {held} (copies set aside for an open trade)"
                )));
            }
            let cond = input.condition.as_deref().map(str::trim).filter(|c| !c.is_empty()).unwrap_or(&cur.condition).to_string();
            let finish = input.finish.as_deref().unwrap_or(&cur.finish).trim().to_ascii_lowercase();
            let loc = input.location.as_deref().unwrap_or(&cur.location).trim().to_string();
            let tags = input.tags.as_deref().unwrap_or(&cur.tags).trim().to_string();
            // Optional printing switch via card_id (another printing of the same card)
            let switched = input
                .card_id
                .as_deref()
                .filter(|cid| Some(*cid) != cur.card_id.as_deref())
                .and_then(|cid| cards_db.get_by_id(cid));
            // A price sent back unchanged is no override: with another finish or printing the
            // copies take that one's price (the entry window sends the price it showed)
            let finish_or_printing = switched.is_some() || finish != cur.finish;
            let override_price = input.price_usd.filter(|p| !(finish_or_printing && Some(*p) == cur.price_usd));
            let price = override_price.or_else(|| {
                switched
                    .as_ref()
                    .and_then(|c| CardsDb::price_for_finish(c, &finish))
                    .or_else(|| {
                        if finish != cur.finish {
                            cur.card_id.as_deref().and_then(|cid| cards_db.get_by_id(cid)).and_then(|c| CardsDb::price_for_finish(&c, &finish))
                        } else {
                            None
                        }
                    })
                    .or(cur.price_usd)
            });
            let key_changes = switched.is_some() || cond != cur.condition || finish != cur.finish || loc != cur.location;

            // Quantity, tags and price: this entry itself
            if qty != cur.quantity || tags != cur.tags || (input.price_usd.is_some() && !key_changes) {
                if key_changes && input.split_quantity.is_some() && qty != cur.quantity {
                    return Err(DbError::BadRequest("Change the quantity and move copies in two steps".into()));
                }
                let res = self.conn.execute(
                    "UPDATE inventory SET quantity = ?1, tags = ?2, price_usd = CASE WHEN ?4 THEN ?3 ELSE price_usd END WHERE id = ?5",
                    params![qty, tags, input.price_usd, input.price_usd.is_some() && !key_changes, id],
                );
                match res {
                    Ok(_) => {}
                    Err(e) if is_trade_held_violation(&e) => return Err(DbError::Conflict(TRADE_HELD_MESSAGE.into())),
                    Err(e) => return Err(DbError::Sql(e)),
                }
            }
            if !key_changes {
                return self.get_inventory_item(id, cards_db)?.ok_or(DbError::NotFound);
            }
            let moving = input.split_quantity.unwrap_or(qty);
            if !(1..=qty).contains(&moving) {
                return Err(DbError::BadRequest(format!("The copies to change must be 1 to {qty}")));
            }
            let target = CopyTarget {
                card_id: switched.as_ref().map(|c| Some(c.id.clone())).unwrap_or(cur.card_id.clone()),
                set_name: switched.as_ref().map(|c| c.set_name.clone()).unwrap_or(cur.set_name.clone()),
                set_code: switched.as_ref().map(|c| Some(c.set_code.clone())).unwrap_or(cur.set_code.clone()),
                card_number: switched.as_ref().map(|c| c.collector_number.clone()).unwrap_or(cur.card_number.clone()),
                rarity: switched.as_ref().map(|c| Some(c.rarity.clone())).unwrap_or(cur.rarity.clone()),
                condition: &cond,
                finish: &finish,
                location: &loc,
                price_usd: price,
            };
            let dest = self.move_copies(id, moving, &target)?;
            // The page goes on showing the entry it edited: the one the copies went to
            self.get_inventory_item(dest, cards_db)?.ok_or(DbError::NotFound)
        })
    }

    /// Move `n` copies of entry `from` to the entry with `target`'s key, inside the caller's
    /// transaction. The entry that already has that key takes them (its tags gain this one's);
    /// otherwise, when all copies move, this entry takes the new key, and when some do, a new
    /// entry is made for them. What belongs to the copies goes with them: their scans (the
    /// newest `n`), their batches (an undo of that batch takes them from where they are now),
    /// and the "added" history of those scans is dropped (its Undo would take a copy from the
    /// wrong entry). Copies set aside in an open trade stay: moving them is refused.
    /// Returns the id of the entry the copies are in.
    pub fn move_copies(&self, from: i64, n: i64, target: &CopyTarget) -> Result<i64, DbError> {
        let (game, card_name, quantity, tags): (String, String, i64, String) = self
            .conn
            .query_row(
                "SELECT game, card_name, quantity, tags FROM inventory WHERE id = ?1",
                params![from],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?
            .ok_or(DbError::NotFound)?;
        if !(1..=quantity).contains(&n) {
            return Err(DbError::BadRequest(format!("The copies to change must be 1 to {quantity}")));
        }
        let held = self.open_trade_held_qty(from);
        let twin: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM inventory
                 WHERE id != ?1 AND game = ?2 AND card_name = ?3 AND set_name = ?4
                   AND card_number = ?5 AND condition = ?6 AND finish = ?7 AND location = ?8",
                params![from, game, card_name, target.set_name, target.card_number, target.condition, target.finish, target.location],
                |r| r.get(0),
            )
            .optional()?;
        let whole = n == quantity;
        if held > 0 && (twin.is_some() || !whole) && n > quantity - held {
            return Err(DbError::Conflict(format!(
                "{card_name}: {held} of its copies are set aside in an open trade - remove them from the trade first"
            )));
        }
        let dest = match twin {
            Some(twin) => {
                self.conn.execute("UPDATE inventory SET quantity = quantity + ?1 WHERE id = ?2", params![n, twin])?;
                let twin_tags: String = self.conn.query_row("SELECT tags FROM inventory WHERE id = ?1", params![twin], |r| r.get(0))?;
                let mut all: Vec<String> = twin_tags.split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect();
                for t in tags.split(',').map(str::trim).filter(|t| !t.is_empty()) {
                    if !all.iter().any(|a| a.eq_ignore_ascii_case(t)) {
                        all.push(t.to_string());
                    }
                }
                self.conn.execute("UPDATE inventory SET tags = ?1 WHERE id = ?2", params![all.join(", "), twin])?;
                twin
            }
            None if whole => {
                let res = self.conn.execute(
                    "UPDATE inventory SET card_id = ?1, set_name = ?2, set_code = ?3, card_number = ?4, rarity = ?5,
                         condition = ?6, finish = ?7, location = ?8, price_usd = ?9
                     WHERE id = ?10",
                    params![target.card_id, target.set_name, target.set_code, target.card_number, target.rarity,
                            target.condition, target.finish, target.location, target.price_usd, from],
                );
                match res {
                    Ok(_) => return Ok(from),
                    Err(e) if is_trade_held_violation(&e) => return Err(DbError::Conflict(TRADE_HELD_MESSAGE.into())),
                    Err(e) => return Err(DbError::Sql(e)),
                }
            }
            None => {
                self.conn.execute(
                    "INSERT INTO inventory (game, card_id, card_name, set_name, set_code, card_number, rarity, type_line,
                         mana_cost, colors, color_identity, price_usd, quantity, condition, finish, timestamp, location,
                         tags, added_at, added_quantity)
                     SELECT game, ?1, card_name, ?2, ?3, ?4, ?5, type_line, mana_cost, colors, color_identity, ?6, ?7,
                         ?8, ?9, timestamp, ?10, tags, added_at, NULL
                     FROM inventory WHERE id = ?11",
                    params![target.card_id, target.set_name, target.set_code, target.card_number, target.rarity,
                            target.price_usd, n, target.condition, target.finish, target.location, from],
                )?;
                self.conn.last_insert_rowid()
            }
        };
        // Their scans: the newest n (all, when the whole entry goes)
        let moved_files: Vec<String> = {
            let mut st = self.conn.prepare(
                "SELECT file FROM inventory_captures WHERE inventory_id = ?1 ORDER BY id DESC LIMIT ?2",
            )?;
            let rows = st.query_map(params![from, n], |r| r.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        self.conn.execute(
            "UPDATE inventory_captures SET inventory_id = ?1
             WHERE id IN (SELECT id FROM inventory_captures WHERE inventory_id = ?2 ORDER BY id DESC LIMIT ?3)",
            params![dest, from, n],
        )?;
        // Their batches, newest first
        let mut left = n;
        let batches: Vec<(i64, String, String, i64)> = {
            let mut st = self.conn.prepare(
                "SELECT rowid, batch, added_at, quantity FROM inventory_batches WHERE inventory_id = ?1
                 ORDER BY added_at DESC, rowid DESC",
            )?;
            let rows = st.query_map(params![from], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
            rows.collect::<Result<_, _>>()?
        };
        for (rowid, batch, added_at, q) in batches {
            if left == 0 {
                break;
            }
            let take = q.min(left);
            left -= take;
            if take == q {
                self.conn.execute("DELETE FROM inventory_batches WHERE rowid = ?1", params![rowid])?;
            } else {
                self.conn.execute("UPDATE inventory_batches SET quantity = quantity - ?1 WHERE rowid = ?2", params![take, rowid])?;
            }
            self.conn.execute(
                "INSERT INTO inventory_batches (batch, inventory_id, added_at, quantity) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(batch, inventory_id) DO UPDATE SET quantity = quantity + excluded.quantity",
                params![batch, dest, added_at, take],
            )?;
        }
        // Their "added" history: its Undo would take a copy from the entry they left
        for file in &moved_files {
            self.conn.execute(
                "DELETE FROM scan_tray WHERE committed_inventory_id = ?1 AND capture_file = ?2",
                params![from, file],
            )?;
        }
        if whole {
            self.conn.execute("DELETE FROM scan_tray WHERE committed_inventory_id = ?1", params![from])?;
            self.conn.execute("DELETE FROM inventory WHERE id = ?1", params![from])?;
        } else {
            self.conn.execute("UPDATE inventory SET quantity = quantity - ?1 WHERE id = ?2", params![n, from])?;
        }
        Ok(dest)
    }

    pub fn delete_inventory(&self, id: i64) -> Result<(), DbError> {
        let held = self.open_trade_held_qty(id);
        if held > 0 {
            return Err(DbError::Conflict(format!(
                "Cannot delete entry: {held} copy/copies are set aside in an open trade"
            )));
        }
        let changed = self
            .conn
            .execute("DELETE FROM inventory WHERE id = ?1", params![id])?;
        if changed == 0 {
            return Err(DbError::NotFound);
        }
        Ok(())
    }

    /// Apply a bulk action to every selected entry, or to none when one is refused.
    pub fn bulk_inventory(
        &self,
        input: &BulkInventoryInput,
        cards_db: &CardsDb,
    ) -> Result<usize, DbError> {
        self.atomically(|| self.bulk_inventory_inner(input, cards_db))
    }

    fn bulk_inventory_inner(
        &self,
        input: &BulkInventoryInput,
        cards_db: &CardsDb,
    ) -> Result<usize, DbError> {
        if input.ids.is_empty() {
            return Err(DbError::BadRequest("no items selected".into()));
        }
        let mut affected = 0usize;
        match input.action.as_str() {
            "delete" => {
                for &id in &input.ids {
                    if self.open_trade_held_qty(id) > 0 {
                        return Err(DbError::Conflict(
                            "One or more selected cards are set aside in an open trade — remove them from the trade first".into(),
                        ));
                    }
                }
                for &id in &input.ids {
                    affected += self
                        .conn
                        .execute("DELETE FROM inventory WHERE id = ?1", params![id])?;
                }
            }
            "location" | "condition" | "finish" => {
                let val = input.value.as_deref().unwrap_or("").trim();
                for &id in &input.ids {
                    let Some(cur) = self.get_inventory_item(id, cards_db)? else {
                        continue;
                    };
                    let new_loc = if input.action == "location" { val } else { &cur.location };
                    let new_cond = if input.action == "condition" {
                        if val.is_empty() { &cur.condition } else { val }
                    } else {
                        &cur.condition
                    };
                    let new_fin = if input.action == "finish" {
                        val.to_ascii_lowercase()
                    } else {
                        cur.finish.clone()
                    };
                    if new_loc == cur.location && new_cond == cur.condition && new_fin == cur.finish {
                        continue;
                    }
                    // All its copies move: into the entry that already has the new key (merged,
                    // with their scans and batches), or this entry takes it
                    let target = CopyTarget {
                        card_id: cur.card_id.clone(),
                        set_name: cur.set_name.clone(),
                        set_code: cur.set_code.clone(),
                        card_number: cur.card_number.clone(),
                        rarity: cur.rarity.clone(),
                        condition: new_cond,
                        finish: &new_fin,
                        location: new_loc,
                        price_usd: cur.price_usd,
                    };
                    self.move_copies(id, cur.quantity, &target)?;
                    affected += 1;
                }
            }
            "add_tag" | "remove_tag" => {
                let tag = input.value.as_deref().unwrap_or("").trim();
                if tag.is_empty() {
                    return Err(DbError::BadRequest("tag value is required".into()));
                }
                let tag_low = tag.to_ascii_lowercase();
                for &id in &input.ids {
                    let cur_tags: Option<String> = self
                        .conn
                        .query_row(
                            "SELECT COALESCE(tags, '') FROM inventory WHERE id = ?1",
                            params![id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let Some(cur_tags) = cur_tags else {
                        continue;
                    };
                    let mut list: Vec<String> = cur_tags
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    if input.action == "add_tag" {
                        if !list.iter().any(|t| t.eq_ignore_ascii_case(&tag_low)) {
                            list.push(tag.to_string());
                        }
                    } else {
                        list.retain(|t| !t.eq_ignore_ascii_case(&tag_low));
                    }
                    let joined = list.join(", ");
                    self.conn.execute(
                        "UPDATE inventory SET tags = ?1 WHERE id = ?2",
                        params![joined, id],
                    )?;
                    affected += 1;
                }
            }
            "add_to_deck" => {
                let deck_id = input
                    .deck_id
                    .ok_or_else(|| DbError::BadRequest("deck_id is required".into()))?;
                let board = input.board.as_deref().unwrap_or("main");
                for &id in &input.ids {
                    if let Some(cur) = self.get_inventory_item(id, cards_db)? {
                        let _ = self.upsert_deck_card(
                            deck_id,
                            &UpsertDeckCardInput {
                                card_name: cur.card_name,
                                card_id: cur.card_id,
                                quantity: Some(1),
                                board: Some(board.to_string()),
                            },
                            cards_db,
                        )?;
                        affected += 1;
                    }
                }
            }
            other => {
                return Err(DbError::BadRequest(format!("unsupported bulk action: {other}")));
            }
        }
        Ok(affected)
    }

    pub fn export_csv(
        &self,
        format: &str,
        ids_filter: Option<&[i64]>,
        cards_db: &CardsDb,
    ) -> Result<String, DbError> {
        let (mut items, _) = self.list_inventory(
            &InventoryFilter {
                limit: 0,
                ..Default::default()
            },
            cards_db,
            true,
            true,
        )?;
        if let Some(ids) = ids_filter {
            let set: std::collections::HashSet<i64> = ids.iter().copied().collect();
            items.retain(|i| set.contains(&i.id));
        }
        let rows: Vec<crate::card_csv::CsvRow> = items
            .into_iter()
            .map(|i| crate::card_csv::CsvRow {
                quantity: i.quantity,
                name: i.card_name,
                set_code: i.set_code.unwrap_or_default(),
                set_name: i.set_name,
                number: i.card_number,
                rarity: i.rarity.unwrap_or_default(),
                finish: i.finish,
                condition: i.condition,
                location: i.location,
                tags: i.tags,
                price: i.price_usd,
                card_id: i.card_id.unwrap_or_default(),
                timestamp: i.timestamp,
            })
            .collect();
        let out = crate::card_csv::write(format, &rows);
        Ok(out)
    }

    pub fn import_csv(&self, csv_text: &str, cards_db: &CardsDb) -> Result<usize, DbError> {
        let rows = parse_csv_rows(csv_text);
        if rows.len() < 2 {
            return Err(DbError::BadRequest(
                "CSV must include a header row and at least one card row".into(),
            ));
        }
        let headers: Vec<String> = rows[0]
            .iter()
            .map(|h| h.trim().trim_start_matches('\u{feff}').to_ascii_lowercase())
            .collect();
        let find_col = |names: &[&str]| -> Option<usize> {
            headers
                .iter()
                .position(|h| names.iter().any(|n| h == n))
        };

        let col_name = find_col(&["name", "card name", "card_name"])
            .ok_or_else(|| DbError::BadRequest("CSV is missing a Name column".into()))?;
        let col_qty = find_col(&["quantity", "count", "qty"]);
        let col_set = find_col(&["set code", "edition code", "edition", "set", "set_code"]);
        let col_set_name = find_col(&["set name", "edition name", "set_name"]);
        let col_num = find_col(&["collector number", "card number", "number", "card_number"]);
        let col_finish = find_col(&["finish", "foil"]);
        let col_cond = find_col(&["condition"]);
        let col_loc = find_col(&["location", "binder"]);
        let col_tags = find_col(&["tags"]);
        let col_id = find_col(&["scryfall id", "card id", "card_id", "scryfall_id"]);

        let csv_batch = format!("csv-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
        let mut imported = 0usize;
        for row in &rows[1..] {
            let get = |idx: Option<usize>| -> Option<String> {
                idx.and_then(|i| row.get(i))
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            };
            let Some(name) = get(Some(col_name)) else {
                continue;
            };
            let qty: i64 = get(col_qty)
                .and_then(|s| s.parse::<i64>().ok())
                .filter(|&q| q > 0)
                .unwrap_or(1);
            let raw_fin = get(col_finish).unwrap_or_default().to_ascii_lowercase();
            let finish = if raw_fin.contains("surge") {
                "surge"
            } else if raw_fin.contains("etch") {
                "etched"
            } else if raw_fin == "foil" || raw_fin == "true" || raw_fin == "yes" {
                "foil"
            } else {
                "regular"
            };
            let set_code = get(col_set);
            let card_number = get(col_num);
            let mut card_id = get(col_id);
            if card_id.is_none() {
                if let (Some(sc), Some(cn)) = (set_code.as_deref(), card_number.as_deref()) {
                    card_id = cards_db.get_by_set_number(sc, cn).map(|c| c.id);
                }
            }
            if card_id.is_none() {
                let hits = cards_db.search(&name, set_code.as_deref(), 1);
                card_id = hits.into_iter().next().map(|c| c.id);
            }
            let input = AddInventoryInput {
                game: Some("mtg".into()),
                card_id,
                card_name: Some(name),
                set_name: get(col_set_name),
                set_code,
                card_number,
                rarity: None,
                type_line: None,
                mana_cost: None,
                colors: None,
                color_identity: None,
                price_usd: None,
                quantity: Some(qty),
                condition: get(col_cond),
                finish: Some(finish.into()),
                location: get(col_loc),
                tags: get(col_tags),
            };
            if let Ok(added) = self.add_inventory(&input, cards_db) {
                self.record_batch(&csv_batch, added.id, qty);
                imported += 1;
            }
        }
        Ok(imported)
    }

    // ---- Decks ----

    /// Compute per-inventory-row `(decks, free_quantity)` across the entire paper collection.
    ///
    /// - A deck with a non-empty `location` (e.g. a Pre-Con box) ONLY tags and consumes copies
    ///   stored in that location (case-insensitive trimmed match).
    /// - An unlocated deck tags all matching rows (by exact `card_id` when `exact_set = true`,
    ///   else by `LOWER(card_name)`), and consumes copies from the remaining unallocated pool.
    /// - `free_quantity` is how many copies on this row remain unallocated after all deck needs,
    ///   so "Not in a deck" keeps cards with spare copies visible while hiding fully committed ones.
    pub fn paper_deck_allocations(&self) -> (HashMap<i64, Vec<String>>, HashMap<i64, i64>) {
        struct InvRow {
            id: i64,
            name_key: String,
            card_id: String,
            loc_key: String,
            quantity: i64,
            rem: i64,
            cap: i64,
        }
        let mut rows: Vec<InvRow> = Vec::new();
        if let Ok(mut st) = self.conn.prepare(
            "SELECT id, LOWER(card_name), COALESCE(card_id,''), LOWER(TRIM(COALESCE(location,''))), quantity
             FROM inventory
             ORDER BY id ASC",
        ) {
            if let Ok(it) = st.query_map([], |r| {
                let qty: i64 = r.get(4)?;
                Ok(InvRow {
                    id: r.get(0)?,
                    name_key: r.get(1)?,
                    card_id: r.get(2)?,
                    loc_key: r.get(3)?,
                    quantity: qty,
                    rem: qty,
                    cap: qty,
                })
            }) {
                rows.extend(it.flatten());
            }
        }
        if rows.is_empty() {
            return (HashMap::new(), HashMap::new());
        }

        // Track placed quantities by location and by specific printing (`card_id`) so:
        // 1. A deck without an explicit `location` still binds to copies in a deck-named location.
        // 2. A deck entry naming a specific printing/art (`card_id`) binds to that printing when
        //    enough copies of that art are owned, leaving different arts of the same card free.
        let mut placed_by_loc_name: HashMap<(String, String), i64> = HashMap::new();
        let mut placed_by_loc_id: HashMap<(String, String), i64> = HashMap::new();
        let mut avail_by_id: HashMap<String, i64> = HashMap::new();
        for row in &rows {
            if !row.card_id.is_empty() {
                *avail_by_id.entry(row.card_id.clone()).or_insert(0) += row.quantity;
            }
            if !row.loc_key.is_empty() {
                *placed_by_loc_name
                    .entry((row.loc_key.clone(), row.name_key.clone()))
                    .or_insert(0) += row.quantity;
                if !row.card_id.is_empty() {
                    *placed_by_loc_id
                        .entry((row.loc_key.clone(), row.card_id.clone()))
                        .or_insert(0) += row.quantity;
                }
            }
        }

        // Deck tag maps (keyed by (loc, id/name) for located decks, or id/name for unlocated decks)
        let mut tags_loc_id: HashMap<(String, String), Vec<String>> = HashMap::new();
        let mut tags_loc_name: HashMap<(String, String), Vec<String>> = HashMap::new();
        let mut tags_unloc_id: HashMap<String, Vec<String>> = HashMap::new();
        let mut tags_unloc_name: HashMap<String, Vec<String>> = HashMap::new();

        // Deck demand maps (excluding commander sideboard "considering" cards)
        let mut need_loc_id: HashMap<(String, String), i64> = HashMap::new();
        let mut need_loc_name: HashMap<(String, String), i64> = HashMap::new();
        let mut need_unloc_id: HashMap<String, i64> = HashMap::new();
        let mut need_unloc_name: HashMap<String, i64> = HashMap::new();

        if let Ok(mut st) = self.conn.prepare(
            "SELECT LOWER(dc.card_name), COALESCE(dc.card_id,''), dc.quantity, dc.board,
                    d.name, d.format, COALESCE(d.exact_set,0), LOWER(TRIM(COALESCE(d.location,'')))
             FROM deck_cards dc
             JOIN decks d ON d.id = dc.deck_id
             WHERE d.kind = 'paper'
             ORDER BY d.name ASC",
        ) {
            if let Ok(dc_rows) = st.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, i64>(6)? != 0,
                    r.get::<_, String>(7)?,
                ))
            }) {
                let push_unique = |v: &mut Vec<String>, name: &str| {
                    if !v.iter().any(|x| x == name) {
                        v.push(name.to_string());
                    }
                };
                for (cname, cid, qty, board, dname, fmt, exact, mut loc) in dc_rows.flatten() {
                    let considered = board == "side" && crate::legality::is_commander_format(&fmt);
                    let is_basic = crate::legality::is_basic_land("", &cname);
                    let exact_id = exact && !cid.is_empty();
                    // If the deck has no explicit location set, mirror legacy `decks_using`:
                    // when enough copies already live in a location named after the deck, bind
                    // to that location so copies of the same card elsewhere stay free.
                    if loc.is_empty() {
                        let dname_loc = dname.trim().to_ascii_lowercase();
                        if !dname_loc.is_empty() {
                            let placed = if exact_id && !is_basic {
                                placed_by_loc_id
                                    .get(&(dname_loc.clone(), cid.clone()))
                                    .copied()
                                    .unwrap_or(0)
                            } else {
                                placed_by_loc_name
                                    .get(&(dname_loc.clone(), cname.clone()))
                                    .copied()
                                    .unwrap_or(0)
                            };
                            if placed >= qty {
                                loc = dname_loc;
                            }
                        }
                    }
                    // When the deck entry names a specific art/printing (`card_id`) and enough
                    // copies of that exact printing are available, bind to that printing so
                    // different arts of the same card stay free (not tagged with this deck).
                    // For a located deck with multiple art variants collapsed into one row
                    // (e.g. precon basic lands), bind by (location, card_name) so every art
                    // copy in the deck's box is tagged.
                    let use_id = if exact_id {
                        let multi_art_in_loc = !loc.is_empty()
                            && (is_basic
                                || (qty > 1
                                    && placed_by_loc_id
                                        .get(&(loc.clone(), cid.clone()))
                                        .copied()
                                        .unwrap_or(0)
                                        < qty));
                        if multi_art_in_loc {
                            false
                        } else {
                            if !considered {
                                if let Some(a) = avail_by_id.get_mut(&cid) {
                                    *a = (*a - qty).max(0);
                                }
                                if !loc.is_empty() {
                                    if let Some(a) = placed_by_loc_id.get_mut(&(loc.clone(), cid.clone())) {
                                        *a = (*a - qty).max(0);
                                    }
                                }
                            }
                            true
                        }
                    } else if !cid.is_empty() {
                        if !loc.is_empty() {
                            let have = placed_by_loc_id
                                .get(&(loc.clone(), cid.clone()))
                                .copied()
                                .unwrap_or(0);
                            if have >= qty {
                                if !considered {
                                    if let Some(a) = placed_by_loc_id.get_mut(&(loc.clone(), cid.clone())) {
                                        *a = (*a - qty).max(0);
                                    }
                                    if let Some(a) = avail_by_id.get_mut(&cid) {
                                        *a = (*a - qty).max(0);
                                    }
                                }
                                true
                            } else {
                                false
                            }
                        } else {
                            let have = avail_by_id.get(&cid).copied().unwrap_or(0);
                            if have >= qty {
                                if !considered {
                                    if let Some(a) = avail_by_id.get_mut(&cid) {
                                        *a = (*a - qty).max(0);
                                    }
                                }
                                true
                            } else {
                                false
                            }
                        }
                    } else {
                        false
                    };
                    if !loc.is_empty() {
                        if use_id {
                            push_unique(tags_loc_id.entry((loc.clone(), cid.clone())).or_default(), &dname);
                            if !considered {
                                *need_loc_id.entry((loc, cid)).or_insert(0) += qty;
                            }
                        } else {
                            push_unique(tags_loc_name.entry((loc.clone(), cname.clone())).or_default(), &dname);
                            if !considered {
                                *need_loc_name.entry((loc, cname)).or_insert(0) += qty;
                            }
                        }
                    } else if use_id {
                        push_unique(tags_unloc_id.entry(cid.clone()).or_default(), &dname);
                        if !considered {
                            *need_unloc_id.entry(cid).or_insert(0) += qty;
                        }
                    } else {
                        push_unique(tags_unloc_name.entry(cname.clone()).or_default(), &dname);
                        if !considered {
                            *need_unloc_name.entry(cname).or_insert(0) += qty;
                        }
                    }
                }
            }
        }

        // Pass 1a: located exact_set decks consume from matching (loc, card_id) rows
        for ((loc, cid), mut need) in need_loc_id {
            if need <= 0 {
                continue;
            }
            for row in &mut rows {
                if need == 0 {
                    break;
                }
                if row.loc_key == loc && row.card_id == cid && row.rem > 0 {
                    let take = row.rem.min(need);
                    row.rem -= take;
                    row.cap = row.cap.min(row.rem);
                    need -= take;
                }
            }
        }

        // Pass 1b: located non-exact decks consume from matching (loc, card_name) rows
        for ((loc, cname), mut need) in need_loc_name {
            if need <= 0 {
                continue;
            }
            for row in &mut rows {
                if need == 0 {
                    break;
                }
                if row.loc_key == loc && row.name_key == cname && row.rem > 0 {
                    let take = row.rem.min(need);
                    row.rem -= take;
                    row.cap = row.cap.min(row.rem);
                    need -= take;
                }
            }
        }

        // Pass 2: unlocated exact_set decks consume from remaining copies matching card_id
        for (cid, need) in need_unloc_id {
            if need <= 0 {
                continue;
            }
            let pool: i64 = rows
                .iter()
                .filter(|r| r.card_id == cid)
                .map(|r| r.rem)
                .sum();
            let spare = (pool - need).max(0);
            let mut left = need;
            for row in &mut rows {
                if row.card_id == cid {
                    row.cap = row.cap.min(spare);
                    if left > 0 && row.rem > 0 {
                        let take = row.rem.min(left);
                        row.rem -= take;
                        left -= take;
                    }
                }
            }
        }

        // Pass 3: unlocated non-exact decks consume from remaining pool per lowercase card_name
        let mut pool_by_name: HashMap<String, i64> = HashMap::new();
        for row in &rows {
            *pool_by_name.entry(row.name_key.clone()).or_insert(0) += row.rem;
        }

        let mut decks_by_inv: HashMap<i64, Vec<String>> = HashMap::with_capacity(rows.len());
        let mut free_by_inv: HashMap<i64, i64> = HashMap::with_capacity(rows.len());
        for row in &rows {
            let mut dlist: Vec<String> = Vec::new();
            let add_all = |dst: &mut Vec<String>, src: Option<&Vec<String>>| {
                if let Some(xs) = src {
                    for x in xs {
                        if !dst.contains(x) {
                            dst.push(x.clone());
                        }
                    }
                }
            };
            if !row.loc_key.is_empty() {
                if !row.card_id.is_empty() {
                    add_all(&mut dlist, tags_loc_id.get(&(row.loc_key.clone(), row.card_id.clone())));
                }
                add_all(&mut dlist, tags_loc_name.get(&(row.loc_key.clone(), row.name_key.clone())));
            }
            if !row.card_id.is_empty() {
                add_all(&mut dlist, tags_unloc_id.get(&row.card_id));
            }
            add_all(&mut dlist, tags_unloc_name.get(&row.name_key));
            dlist.sort();
            if !dlist.is_empty() {
                decks_by_inv.insert(row.id, dlist);
            }

            let name_need = need_unloc_name.get(&row.name_key).copied().unwrap_or(0);
            let free = if name_need > 0 {
                let pool = pool_by_name.get(&row.name_key).copied().unwrap_or(0);
                let spare = (pool - name_need).max(0);
                row.cap.min(spare).clamp(0, row.quantity)
            } else {
                row.cap.clamp(0, row.quantity)
            };
            free_by_inv.insert(row.id, free);
        }

        (decks_by_inv, free_by_inv)
    }

    pub fn decks_by_card_name(&self, deck_kind: &str) -> HashMap<String, Vec<String>> {
        let mut map: HashMap<String, Vec<String>> = HashMap::new();
        if let Ok(mut st) = self.conn.prepare(
            "SELECT LOWER(dc.card_name), d.name
             FROM deck_cards dc
             JOIN decks d ON d.id = dc.deck_id
             WHERE d.kind = ?1
             ORDER BY d.name ASC",
        ) {
            if let Ok(rows) = st.query_map(params![deck_kind], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            }) {
                for (cname, dname) in rows.flatten() {
                    let entry = map.entry(cname).or_default();
                    if !entry.contains(&dname) {
                        entry.push(dname);
                    }
                }
            }
        }
        map
    }

    pub fn replace_arena_decks(
        &self,
        decks: &[(String, String, String, Vec<(String, Option<String>, i64, String)>)],
    ) -> Result<usize, DbError> {
        let now = now_iso();
        self.conn.execute("DELETE FROM decks WHERE kind = 'arena'", [])?;
        let mut count = 0usize;
        for (arena_id, name, format, cards) in decks {
            self.conn.execute(
                "INSERT INTO decks (game, name, format, notes, created_at, updated_at, cover, kind, arena_id, exact_set)
                 VALUES ('mtg', ?1, ?2, '', ?3, ?3, '', 'arena', ?4, 0)",
                params![name, format, now, arena_id],
            )?;
            let did = self.conn.last_insert_rowid();
            for (cname, cid, qty, board) in cards {
                self.conn.execute(
                    "INSERT OR REPLACE INTO deck_cards (deck_id, card_name, card_id, quantity, board)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![did, cname, cid, qty, board],
                )?;
            }
            count += 1;
        }
        Ok(count)
    }

    pub fn list_decks(&self, kind_filter: Option<&str>) -> Result<Vec<DeckSummary>, DbError> {
        let sql = if kind_filter.is_some() {
            "SELECT d.id, d.game, d.name, d.format, d.notes, d.cover, d.kind, d.exact_set,
                    COALESCE((SELECT SUM(quantity) FROM deck_cards dc WHERE dc.deck_id = d.id AND NOT (dc.board = 'side' AND LOWER(d.format) IN ('commander','edh','brawl','standardbrawl','historicbrawl','oathbreaker'))), 0),
                    d.created_at, d.updated_at, COALESCE(d.location, ''), COALESCE(d.batch, '')
             FROM decks d
             WHERE d.kind = ?1
             ORDER BY d.updated_at DESC, d.id DESC"
        } else {
            "SELECT d.id, d.game, d.name, d.format, d.notes, d.cover, d.kind, d.exact_set,
                    COALESCE((SELECT SUM(quantity) FROM deck_cards dc WHERE dc.deck_id = d.id AND NOT (dc.board = 'side' AND LOWER(d.format) IN ('commander','edh','brawl','standardbrawl','historicbrawl','oathbreaker'))), 0),
                    d.created_at, d.updated_at, COALESCE(d.location, ''), COALESCE(d.batch, '')
             FROM decks d
             ORDER BY d.updated_at DESC, d.id DESC"
        };
        let mut stmt = self.conn.prepare(sql)?;
        let mapper = |r: &rusqlite::Row<'_>| {
            Ok(DeckSummary {
                id: r.get(0)?,
                game: r.get(1)?,
                name: r.get(2)?,
                format: r.get(3)?,
                notes: r.get(4)?,
                cover: r.get(5)?,
                cover_image: None,
                kind: r.get(6)?,
                exact_set: r.get::<_, i64>(7)? != 0,
                location: r.get(11)?,
                batch: r.get(12)?,
                card_count: r.get(8)?,
                owned_count: 0,
                missing_count: 0,
                owned_other_printings_count: 0,
                missing_any_printing: None,
                color_identity: String::new(),
                total_value: None,
                commanders: Vec::new(),
                created_at: r.get(9)?,
                updated_at: r.get(10)?,
            })
        };
        let mut decks: Vec<DeckSummary> = if let Some(k) = kind_filter {
            stmt.query_map(params![k], mapper)?.collect::<Result<Vec<_>, _>>()?
        } else {
            stmt.query_map([], mapper)?.collect::<Result<Vec<_>, _>>()?
        };

        let mut cmd_stmt = self.conn.prepare(
            "SELECT card_name FROM deck_cards WHERE deck_id = ?1 AND board = 'commander' ORDER BY id ASC",
        )?;
        for d in &mut decks {
            d.commanders = cmd_stmt
                .query_map(params![d.id], |r| r.get::<_, String>(0))?
                .flatten()
                .collect();
        }
        Ok(decks)
    }

    pub fn list_decks_enriched(
        &self,
        kind_filter: Option<&str>,
        cards_db: &CardsDb,
        arena_db_path: Option<&Path>,
        include_prices: bool,
    ) -> Result<Vec<DeckSummary>, DbError> {
        let mut decks = self.list_decks(kind_filter)?;
        if decks.is_empty() {
            return Ok(decks);
        }

        // Owned counts per lowercase card name / exact card_id / set / location (paper vs arena)
        let mut owned_paper: HashMap<String, i64> = HashMap::new();
        let mut owned_paper_by_id: HashMap<String, i64> = HashMap::new();
        let mut owned_paper_by_set_name: HashMap<(String, String), i64> = HashMap::new();
        let mut owned_paper_by_loc_name: HashMap<(String, String), i64> = HashMap::new();
        let mut owned_paper_by_loc_id: HashMap<(String, String), i64> = HashMap::new();
        let mut owned_paper_by_loc_set_name: HashMap<(String, String, String), i64> = HashMap::new();
        {
            let mut st = self.conn.prepare(
                "SELECT LOWER(card_name), COALESCE(card_id,''), LOWER(TRIM(COALESCE(set_code,''))), LOWER(TRIM(COALESCE(location,''))), SUM(quantity)
                 FROM inventory
                 GROUP BY LOWER(card_name), COALESCE(card_id,''), LOWER(TRIM(COALESCE(set_code,''))), LOWER(TRIM(COALESCE(location,'')))",
            )?;
            let rows = st.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })?;
            for (cname, cid, set_code, loc, qty) in rows.flatten() {
                *owned_paper.entry(cname.clone()).or_insert(0) += qty;
                if !cid.is_empty() {
                    *owned_paper_by_id.entry(cid.clone()).or_insert(0) += qty;
                }
                if !set_code.is_empty() {
                    *owned_paper_by_set_name
                        .entry((set_code.clone(), cname.clone()))
                        .or_insert(0) += qty;
                }
                if !loc.is_empty() {
                    *owned_paper_by_loc_name.entry((loc.clone(), cname.clone())).or_insert(0) += qty;
                    if !cid.is_empty() {
                        *owned_paper_by_loc_id.entry((loc.clone(), cid)).or_insert(0) += qty;
                    }
                    if !set_code.is_empty() {
                        *owned_paper_by_loc_set_name
                            .entry((loc, set_code, cname))
                            .or_insert(0) += qty;
                    }
                }
            }
        }
        let owned_arena: HashMap<String, i64> = arena_db_path
            .map(crate::arena::owned_by_name_arena)
            .unwrap_or_default();

        // Load all deck_cards in one query
        struct RawDc {
            deck_id: i64,
            card_name: String,
            card_id: Option<String>,
            quantity: i64,
            board: String,
        }
        let all_dc: Vec<RawDc> = {
            let mut st = self.conn.prepare(
                "SELECT deck_id, card_name, card_id, quantity, board FROM deck_cards ORDER BY CASE board WHEN 'commander' THEN 0 WHEN 'main' THEN 1 ELSE 2 END, id ASC",
            )?;
            let rows = st.query_map([], |r| {
                Ok(RawDc {
                    deck_id: r.get(0)?,
                    card_name: r.get(1)?,
                    card_id: r.get(2)?,
                    quantity: r.get(3)?,
                    board: r.get(4)?,
                })
            })?;
            rows.flatten().collect()
        };

        let ids: Vec<String> = all_dc.iter().filter_map(|c| c.card_id.clone()).collect();
        let catalog = cards_db.lookup_many(&ids);
        let missing_names: Vec<String> = all_dc
            .iter()
            .filter(|c| c.card_id.as_ref().and_then(|id| catalog.get(id)).is_none())
            .map(|c| c.card_name.clone())
            .collect();
        let by_name = cards_db.lookup_by_names(&missing_names);

        let mut by_deck: HashMap<i64, Vec<&RawDc>> = HashMap::new();
        for c in &all_dc {
            by_deck.entry(c.deck_id).or_default().push(c);
        }

        for d in &mut decks {
            let mut owned_total = 0i64;
            let mut missing_total = 0i64;
            let mut other_total = 0i64;
            let mut missing_any_total = 0i64;
            let mut val_total = 0.0f64;
            let mut ci_flags = [false; 5]; // W U B R G
            let mut cover_art: Option<String> = None;
            let mut best_val_art: Option<(f64, String)> = None;
            let is_arena = d.kind == "arena";
            let exact_set = !is_arena && d.exact_set;
            let loc_key = if is_arena {
                String::new()
            } else {
                d.location.trim().to_ascii_lowercase()
            };
            let has_loc = !loc_key.is_empty();
            let constrained = exact_set || has_loc;
            let owned_map = if is_arena { &owned_arena } else { &owned_paper };

            if let Some(cards) = by_deck.get(&d.id) {
                for c in cards {
                    let info = c
                        .card_id
                        .as_ref()
                        .and_then(|id| catalog.get(id))
                        .or_else(|| by_name.get(&c.card_name.to_ascii_lowercase()));
                    // A commander deck's side board: cards being considered, not part of the deck
                    let considered = c.board == "side" && crate::legality::is_commander_format(&d.format);
                    let cname_key = c.card_name.to_ascii_lowercase();
                    let total_by_name = owned_map.get(&cname_key).copied().unwrap_or(0);
                    let is_basic = info.map_or_else(
                        || crate::legality::is_basic_land("", &c.card_name),
                        |i| crate::legality::is_basic_land(&i.type_line, &i.name),
                    );
                    let set_key = info
                        .map(|i| i.set_code.trim().to_ascii_lowercase())
                        .unwrap_or_default();
                    let (mut owned, owned_other) = if has_loc && exact_set {
                        let matched = if is_basic {
                            owned_paper_by_loc_name
                                .get(&(loc_key.clone(), cname_key.clone()))
                                .copied()
                                .unwrap_or(0)
                        } else {
                            let by_id = c
                                .card_id
                                .as_ref()
                                .filter(|id| !id.is_empty())
                                .map(|id| {
                                    owned_paper_by_loc_id
                                        .get(&(loc_key.clone(), id.clone()))
                                        .copied()
                                        .unwrap_or(0)
                                })
                                .unwrap_or_else(|| {
                                    owned_paper_by_loc_name
                                        .get(&(loc_key.clone(), cname_key.clone()))
                                        .copied()
                                        .unwrap_or(0)
                                });
                            if by_id < c.quantity && c.quantity > 1 && !set_key.is_empty() {
                                by_id.max(
                                    owned_paper_by_loc_set_name
                                        .get(&(loc_key.clone(), set_key.clone(), cname_key.clone()))
                                        .copied()
                                        .unwrap_or(0),
                                )
                            } else {
                                by_id
                            }
                        };
                        (matched, (total_by_name - matched).max(0))
                    } else if has_loc {
                        let matched = owned_paper_by_loc_name
                            .get(&(loc_key.clone(), cname_key.clone()))
                            .copied()
                            .unwrap_or(0);
                        (matched, (total_by_name - matched).max(0))
                    } else if exact_set {
                        let by_id = c
                            .card_id
                            .as_ref()
                            .and_then(|id| owned_paper_by_id.get(id))
                            .copied()
                            .unwrap_or(0);
                        let matched = if by_id < c.quantity && (is_basic || c.quantity > 1) && !set_key.is_empty() {
                            by_id.max(
                                owned_paper_by_set_name
                                    .get(&(set_key.clone(), cname_key.clone()))
                                    .copied()
                                    .unwrap_or(0),
                            )
                        } else {
                            by_id
                        };
                        (matched, (total_by_name - matched).max(0))
                    } else {
                        (total_by_name, 0)
                    };
                    // Arena hands out basic lands (as the deck's own page counts them)
                    if is_arena && is_basic {
                        owned = owned.max(c.quantity);
                    }
                    let have = owned.min(c.quantity);
                    if !considered {
                        let need = (c.quantity - have).max(0);
                        owned_total += have;
                        missing_total += need;
                        if constrained {
                            let covered = need.min(owned_other);
                            other_total += covered;
                            missing_any_total += (need - covered).max(0);
                        }
                    }
                    if let Some(info) = info {
                        for ch in info.color_identity.chars() {
                            match ch {
                                'W' => ci_flags[0] = true,
                                'U' => ci_flags[1] = true,
                                'B' => ci_flags[2] = true,
                                'R' => ci_flags[3] = true,
                                'G' => ci_flags[4] = true,
                                _ => {}
                            }
                        }
                        if include_prices && !is_arena && !considered {
                            if let Some(p) = info.price_usd {
                                val_total += p * c.quantity as f64;
                            }
                        }
                        if !info.image_uri.is_empty() {
                            let art = CardsDb::art_crop_from_image(&info.image_uri);
                            if c.board == "commander" && cover_art.is_none() {
                                cover_art = Some(art.clone());
                            }
                            let p = info.price_usd.unwrap_or(0.0);
                            if best_val_art.as_ref().map(|(bp, _)| p > *bp).unwrap_or(true) {
                                best_val_art = Some((p, art));
                            }
                        }
                    }
                }
            }

            d.owned_count = owned_total;
            d.missing_count = missing_total;
            d.owned_other_printings_count = other_total;
            d.missing_any_printing = constrained.then_some(missing_any_total);
            d.cover_image = cover_art.or_else(|| best_val_art.map(|(_, a)| a));
            let mut ci = String::new();
            for (flag, ch) in ci_flags.iter().zip(['W', 'U', 'B', 'R', 'G']) {
                if *flag {
                    ci.push(ch);
                }
            }
            d.color_identity = ci;
            d.total_value = (include_prices && !is_arena).then(|| (val_total * 100.0).round() / 100.0);
        }

        Ok(decks)
    }

    pub fn create_deck(&self, input: &CreateDeckInput) -> Result<DeckSummary, DbError> {
        let name = input.name.trim();
        if name.is_empty() || name.len() > 120 {
            return Err(DbError::BadRequest("deck name must be 1 to 120 characters".into()));
        }
        let game = input.game.as_deref().unwrap_or("mtg").trim();
        let format = input.format.as_deref().unwrap_or("commander").trim();
        let notes = input.notes.as_deref().unwrap_or("").trim();
        let kind = input.kind.as_deref().unwrap_or("paper").trim();
        if kind != "paper" && kind != "arena" {
            return Err(DbError::BadRequest("kind must be 'paper' or 'arena'".into()));
        }
        let exact_set = input.exact_set.unwrap_or(false) as i64;
        let location: String = if kind == "arena" {
            String::new()
        } else {
            input
                .location
                .as_deref()
                .unwrap_or("")
                .trim()
                .chars()
                .take(60)
                .collect()
        };
        let now = now_iso();
        self.conn.execute(
            "INSERT INTO decks (game, name, format, notes, created_at, updated_at, cover, kind, arena_id, exact_set, location)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5, '', ?6, '', ?7, ?8)",
            params![game, name, format, notes, now, kind, exact_set, location],
        )?;
        let id = self.conn.last_insert_rowid();
        self.get_deck_summary(id)?.ok_or(DbError::NotFound)
    }

    pub fn duplicate_deck(&self, deck_id: i64) -> Result<DeckSummary, DbError> {
        let Some(orig) = self.get_deck_summary(deck_id)? else {
            return Err(DbError::NotFound);
        };
        let new_name = format!("{} (Copy)", orig.name);
        let now = now_iso();
        self.conn.execute(
            "INSERT INTO decks (game, name, format, notes, created_at, updated_at, cover, kind, arena_id, exact_set, location)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, ?7, '', ?8, '')",
            params![
                orig.game,
                new_name,
                orig.format,
                orig.notes,
                now,
                orig.cover,
                orig.kind,
                orig.exact_set as i64
            ],
        )?;
        let new_id = self.conn.last_insert_rowid();
        self.conn.execute(
            "INSERT INTO deck_cards (deck_id, card_name, card_id, quantity, board)
             SELECT ?1, card_name, card_id, quantity, board FROM deck_cards WHERE deck_id = ?2",
            params![new_id, deck_id],
        )?;
        self.get_deck_summary(new_id)?.ok_or(DbError::NotFound)
    }

    pub fn get_deck_summary(&self, deck_id: i64) -> Result<Option<DeckSummary>, DbError> {
        let mut deck = self
            .conn
            .query_row(
                "SELECT d.id, d.game, d.name, d.format, d.notes, d.cover, d.kind, d.exact_set,
                        COALESCE((SELECT SUM(quantity) FROM deck_cards dc WHERE dc.deck_id = d.id AND NOT (dc.board = 'side' AND LOWER(d.format) IN ('commander','edh','brawl','standardbrawl','historicbrawl','oathbreaker'))), 0),
                        d.created_at, d.updated_at, COALESCE(d.location, ''), COALESCE(d.batch, '')
                 FROM decks d WHERE d.id = ?1",
                params![deck_id],
                |r| {
                    Ok(DeckSummary {
                        id: r.get(0)?,
                        game: r.get(1)?,
                        name: r.get(2)?,
                        format: r.get(3)?,
                        notes: r.get(4)?,
                        cover: r.get(5)?,
                        cover_image: None,
                        kind: r.get(6)?,
                        exact_set: r.get::<_, i64>(7)? != 0,
                        location: r.get(11)?,
                        batch: r.get(12)?,
                        card_count: r.get(8)?,
                        owned_count: 0,
                        missing_count: 0,
                        owned_other_printings_count: 0,
                        missing_any_printing: None,
                        color_identity: String::new(),
                        total_value: None,
                        commanders: Vec::new(),
                        created_at: r.get(9)?,
                        updated_at: r.get(10)?,
                    })
                },
            )
            .optional()?;
        if let Some(ref mut d) = deck {
            let mut st = self.conn.prepare(
                "SELECT card_name FROM deck_cards WHERE deck_id = ?1 AND board = 'commander' ORDER BY id ASC",
            )?;
            d.commanders = st
                .query_map(params![d.id], |r| r.get::<_, String>(0))?
                .flatten()
                .collect();
        }
        Ok(deck)
    }

    pub fn get_deck_detail(
        &self,
        deck_id: i64,
        cards_db: &CardsDb,
        include_prices: bool,
    ) -> Result<Option<DeckDetail>, DbError> {
        self.get_deck_detail_with_arena(deck_id, cards_db, None, include_prices)
    }

    pub fn get_deck_detail_with_arena(
        &self,
        deck_id: i64,
        cards_db: &CardsDb,
        arena_db_path: Option<&Path>,
        include_prices: bool,
    ) -> Result<Option<DeckDetail>, DbError> {
        let Some(mut deck) = self.get_deck_summary(deck_id)? else {
            return Ok(None);
        };
        let is_arena = deck.kind == "arena";
        let show_prices = include_prices && !is_arena;
        let exact_set = deck.exact_set && !is_arena;
        let loc_key = if is_arena {
            String::new()
        } else {
            deck.location.trim().to_ascii_lowercase()
        };
        let has_loc = !loc_key.is_empty();
        let constrained = exact_set || has_loc;

        // Owned counts per lowercase card name (and per exact card_id / set / location when constrained)
        let mut owned_by_name: HashMap<String, i64> = HashMap::new();
        let mut owned_by_id: HashMap<String, i64> = HashMap::new();
        let mut owned_by_set_name: HashMap<(String, String), i64> = HashMap::new();
        let mut owned_loc_by_name: HashMap<String, i64> = HashMap::new();
        let mut owned_loc_by_id: HashMap<String, i64> = HashMap::new();
        let mut owned_loc_by_set_name: HashMap<(String, String), i64> = HashMap::new();
        if is_arena {
            owned_by_name = arena_db_path
                .map(crate::arena::owned_by_name_arena)
                .unwrap_or_default();
        } else {
            let mut st = self.conn.prepare(
                "SELECT LOWER(card_name), COALESCE(card_id,''), LOWER(TRIM(COALESCE(set_code,''))), LOWER(TRIM(COALESCE(location,''))), SUM(quantity)
                 FROM inventory
                 WHERE game = ?1
                 GROUP BY LOWER(card_name), COALESCE(card_id,''), LOWER(TRIM(COALESCE(set_code,''))), LOWER(TRIM(COALESCE(location,'')))",
            )?;
            let rows = st.query_map(params![&deck.game], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })?;
            for (cname, cid, set_code, loc, qty) in rows.flatten() {
                *owned_by_name.entry(cname.clone()).or_insert(0) += qty;
                if !cid.is_empty() {
                    *owned_by_id.entry(cid.clone()).or_insert(0) += qty;
                }
                if !set_code.is_empty() {
                    *owned_by_set_name
                        .entry((set_code.clone(), cname.clone()))
                        .or_insert(0) += qty;
                }
                if has_loc && loc == loc_key {
                    *owned_loc_by_name.entry(cname.clone()).or_insert(0) += qty;
                    if !cid.is_empty() {
                        *owned_loc_by_id.entry(cid).or_insert(0) += qty;
                    }
                    if !set_code.is_empty() {
                        *owned_loc_by_set_name.entry((set_code, cname)).or_insert(0) += qty;
                    }
                }
            }
        }

        let mut stmt = self.conn.prepare(
            "SELECT id, deck_id, card_name, card_id, quantity, board
             FROM deck_cards
             WHERE deck_id = ?1
             ORDER BY CASE board WHEN 'commander' THEN 0 WHEN 'main' THEN 1 ELSE 2 END, card_name ASC",
        )?;
        let mut cards: Vec<DeckCardItem> = stmt
            .query_map(params![deck_id], |r| {
                Ok(DeckCardItem {
                    id: r.get(0)?,
                    deck_id: r.get(1)?,
                    card_name: r.get(2)?,
                    card_id: r.get(3)?,
                    quantity: r.get(4)?,
                    board: r.get(5)?,
                    owned_quantity: 0,
                    owned_other_printings: 0,
                    image_uri: None,
                    back_image_uri: None,
                    mana_cost: None,
                    cmc: None,
                    colors: None,
                    color_identity: None,
                    rarity: None,
                    set_code: None,
                    card_number: None,
                    type_line: None,
                    oracle_text: None,
                    price_usd: None,
                    elsewhere: Vec::new(),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let ids: Vec<String> = cards.iter().filter_map(|c| c.card_id.clone()).collect();
        let catalog = cards_db.lookup_many(&ids);
        let missing_names: Vec<String> = cards
            .iter()
            .filter(|c| c.card_id.as_ref().and_then(|id| catalog.get(id)).is_none())
            .map(|c| c.card_name.clone())
            .collect();
        let by_name = cards_db.lookup_by_names(&missing_names);

        let mut total_val = 0.0f64;
        let mut owned_total = 0i64;
        let mut missing_total = 0i64;
        let mut other_total = 0i64;
        let mut missing_any_total = 0i64;
        let mut ci_flags = [false; 5];
        let mut cover_art: Option<String> = None;
        let mut fallback_art: Option<String> = None;

        let needed = self.needed_by_name(&deck.kind)?;
        for c in &mut cards {
            let info = c
                .card_id
                .as_ref()
                .and_then(|id| catalog.get(id))
                .or_else(|| by_name.get(&c.card_name.to_ascii_lowercase()));
            let cname_key = c.card_name.to_ascii_lowercase();
            let total_by_name = owned_by_name.get(&cname_key).copied().unwrap_or(0);
            let is_basic = info.map_or_else(
                || crate::legality::is_basic_land("", &c.card_name),
                |i| crate::legality::is_basic_land(&i.type_line, &i.name),
            );
            let set_key = info
                .map(|i| i.set_code.trim().to_ascii_lowercase())
                .unwrap_or_default();
            let (mut owned, owned_other) = if has_loc && exact_set {
                let matched = if is_basic {
                    owned_loc_by_name.get(&cname_key).copied().unwrap_or(0)
                } else {
                    let by_id = c
                        .card_id
                        .as_ref()
                        .filter(|id| !id.is_empty())
                        .map(|id| owned_loc_by_id.get(id).copied().unwrap_or(0))
                        .unwrap_or_else(|| owned_loc_by_name.get(&cname_key).copied().unwrap_or(0));
                    if by_id < c.quantity && c.quantity > 1 && !set_key.is_empty() {
                        by_id.max(
                            owned_loc_by_set_name
                                .get(&(set_key.clone(), cname_key.clone()))
                                .copied()
                                .unwrap_or(0),
                        )
                    } else {
                        by_id
                    }
                };
                (matched, (total_by_name - matched).max(0))
            } else if has_loc {
                let matched = owned_loc_by_name.get(&cname_key).copied().unwrap_or(0);
                (matched, (total_by_name - matched).max(0))
            } else if exact_set {
                let by_id = c
                    .card_id
                    .as_ref()
                    .and_then(|id| owned_by_id.get(id))
                    .copied()
                    .unwrap_or(0);
                let matched = if by_id < c.quantity && (is_basic || c.quantity > 1) && !set_key.is_empty() {
                    by_id.max(
                        owned_by_set_name
                            .get(&(set_key.clone(), cname_key.clone()))
                            .copied()
                            .unwrap_or(0),
                    )
                } else {
                    by_id
                };
                (matched, (total_by_name - matched).max(0))
            } else {
                (total_by_name, 0)
            };
            // Arena hands out basic lands: an Arena deck has as many as it plays
            if is_arena && is_basic {
                owned = owned.max(c.quantity);
            }
            c.owned_quantity = owned;
            c.owned_other_printings = owned_other;
            c.elsewhere = needed
                .get(&c.card_name.to_ascii_lowercase())
                .map(|uses| uses.iter().filter(|u| u.deck_id != deck_id).cloned().collect())
                .unwrap_or_default();
            // A commander deck's side board: cards being considered, not part of the deck
            let considered = c.board == "side" && crate::legality::is_commander_format(&deck.format);
            let have = c.owned_quantity.min(c.quantity);
            if !considered {
                let need = (c.quantity - have).max(0);
                owned_total += have;
                missing_total += need;
                if constrained {
                    let covered = need.min(c.owned_other_printings);
                    other_total += covered;
                    missing_any_total += (need - covered).max(0);
                }
            }

            if let Some(info) = info {
                if !info.image_uri.is_empty() {
                    c.image_uri = Some(info.image_uri.clone());
                    let art = CardsDb::art_crop_from_image(&info.image_uri);
                    if c.board == "commander" && cover_art.is_none() {
                        cover_art = Some(art.clone());
                    } else if fallback_art.is_none() {
                        fallback_art = Some(art);
                    }
                }
                if !info.back_image_uri.is_empty() {
                    c.back_image_uri = Some(info.back_image_uri.clone());
                }
                if !info.mana_cost.is_empty() {
                    c.mana_cost = Some(info.mana_cost.clone());
                }
                c.cmc = info.cmc;
                if !info.colors.is_empty() {
                    c.colors = Some(info.colors.clone());
                }
                if !info.color_identity.is_empty() {
                    c.color_identity = Some(info.color_identity.clone());
                    for ch in info.color_identity.chars() {
                        match ch {
                            'W' => ci_flags[0] = true,
                            'U' => ci_flags[1] = true,
                            'B' => ci_flags[2] = true,
                            'R' => ci_flags[3] = true,
                            'G' => ci_flags[4] = true,
                            _ => {}
                        }
                    }
                }
                if !info.rarity.is_empty() {
                    c.rarity = Some(info.rarity.clone());
                }
                if !info.set_code.is_empty() {
                    c.set_code = Some(info.set_code.clone());
                }
                if !info.collector_number.is_empty() {
                    c.card_number = Some(info.collector_number.clone());
                }
                if !info.type_line.is_empty() {
                    c.type_line = Some(info.type_line.clone());
                }
                if !info.oracle_text.is_empty() {
                    c.oracle_text = Some(info.oracle_text.clone());
                }
                if show_prices {
                    c.price_usd = info.price_usd;
                    if let (Some(p), false) = (info.price_usd, considered) {
                        total_val += p * c.quantity as f64;
                    }
                }
            }
        }

        deck.owned_count = owned_total;
        deck.missing_count = missing_total;
        deck.owned_other_printings_count = other_total;
        deck.missing_any_printing = constrained.then_some(missing_any_total);
        deck.cover_image = cover_art.or(fallback_art);
        let mut ci = String::new();
        for (flag, ch) in ci_flags.iter().zip(['W', 'U', 'B', 'R', 'G']) {
            if *flag {
                ci.push(ch);
            }
        }
        deck.color_identity = ci;
        let rounded_val = show_prices.then(|| (total_val * 100.0).round() / 100.0);
        deck.total_value = rounded_val;
        let legality =
            crate::legality::check_deck_legality(&deck.format, &cards, &catalog, &by_name);

        Ok(Some(DeckDetail {
            deck,
            cards,
            total_value: rounded_val,
            legality,
        }))
    }

    pub fn update_deck(&self, deck_id: i64, input: &UpdateDeckInput) -> Result<DeckSummary, DbError> {
        let Some(cur) = self.get_deck_summary(deck_id)? else {
            return Err(DbError::NotFound);
        };
        let name = input
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&cur.name);
        let format = input.format.as_deref().map(str::trim).unwrap_or(&cur.format);
        let notes = input.notes.as_deref().unwrap_or(&cur.notes);
        let cover = input.cover.as_deref().unwrap_or(&cur.cover);
        let exact_set = input.exact_set.unwrap_or(cur.exact_set) as i64;
        let location: String = if cur.kind == "arena" {
            String::new()
        } else {
            match input.location.as_deref() {
                Some(loc) => loc.trim().chars().take(60).collect(),
                None => cur.location.clone(),
            }
        };
        let now = now_iso();
        self.conn.execute(
            "UPDATE decks SET name=?1, format=?2, notes=?3, cover=?4, exact_set=?5, location=?6, updated_at=?7 WHERE id=?8",
            params![name, format, notes, cover, exact_set, location, now, deck_id],
        )?;
        self.get_deck_summary(deck_id)?.ok_or(DbError::NotFound)
    }

    pub fn set_deck_batch(&self, deck_id: i64, batch: &str) -> Result<(), DbError> {
        self.conn.execute(
            "UPDATE decks SET batch = ?1 WHERE id = ?2",
            params![batch.trim(), deck_id],
        )?;
        Ok(())
    }

    pub fn delete_deck(&self, deck_id: i64) -> Result<(), DbError> {
        self.delete_deck_with_options(deck_id, None).map(|_| ())
    }

    /// Delete a deck. When the deck was added via "I own this precon" (has a non-empty `batch`),
    /// `remove_cards` defaults to `true` so its precon batch copies are atomically removed from
    /// `inventory` alongside the deck (leaving non-precon copies intact, and refusing the whole
    /// operation if any precon card is held in an open trade).
    pub fn delete_deck_with_options(
        &self,
        deck_id: i64,
        remove_cards: Option<bool>,
    ) -> Result<i64, DbError> {
        self.atomically(|| {
            let batch: Option<String> = self
                .conn
                .query_row(
                    "SELECT COALESCE(batch, '') FROM decks WHERE id = ?1",
                    params![deck_id],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(batch) = batch else {
                return Err(DbError::NotFound);
            };
            let mut cards_removed = 0i64;
            if !batch.is_empty() && remove_cards.unwrap_or(true) {
                match self.remove_batch_inner(&batch) {
                    Ok((_entries, copies)) => cards_removed = copies,
                    Err(DbError::NotFound) => {}
                    Err(e) => return Err(e),
                }
            }
            self.conn
                .execute("DELETE FROM decks WHERE id = ?1", params![deck_id])?;
            Ok(cards_removed)
        })
    }

    pub fn upsert_deck_card(
        &self,
        deck_id: i64,
        input: &UpsertDeckCardInput,
        cards_db: &CardsDb,
    ) -> Result<DeckDetail, DbError> {
        if self.get_deck_summary(deck_id)?.is_none() {
            return Err(DbError::NotFound);
        }
        let cname = input.card_name.trim();
        if cname.is_empty() {
            return Err(DbError::BadRequest("card_name is required".into()));
        }
        let qty = input.quantity.unwrap_or(1);
        if qty <= 0 {
            return Err(DbError::BadRequest("quantity must be positive".into()));
        }
        let board = input.board.as_deref().unwrap_or("main").trim();
        if !matches!(board, "commander" | "main" | "side") {
            return Err(DbError::BadRequest(
                "board must be 'commander', 'main', or 'side'".into(),
            ));
        }
        self.conn.execute(
            "INSERT INTO deck_cards (deck_id, card_name, card_id, quantity, board)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(deck_id, card_name, board)
             DO UPDATE SET quantity = excluded.quantity, card_id = COALESCE(excluded.card_id, deck_cards.card_id)",
            params![deck_id, cname, &input.card_id, qty, board],
        )?;
        self.conn.execute(
            "UPDATE decks SET updated_at = ?1 WHERE id = ?2",
            params![now_iso(), deck_id],
        )?;
        self.get_deck_detail(deck_id, cards_db, true)?
            .ok_or(DbError::NotFound)
    }

    /// Which decks of a kind want each card (lower-case name): to tell when two decks need the
    /// same copies. A paper deck and an Arena deck never use the same card; the side board of a
    /// commander deck is cards being considered, not counted (legacy `needed_by_name`).
    pub fn needed_by_name(&self, kind: &str) -> Result<HashMap<String, Vec<DeckUse>>, DbError> {
        let mut st = self.conn.prepare(
            "SELECT d.id, d.name, d.format, c.card_name, c.board, c.quantity
             FROM deck_cards c JOIN decks d ON d.id = c.deck_id WHERE d.kind = ?1 ORDER BY d.name, d.id",
        )?;
        let rows = st.query_map(params![kind], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?, r.get::<_, i64>(5)?))
        })?;
        let mut needed: HashMap<String, Vec<DeckUse>> = HashMap::new();
        for (id, name, format, card, board, quantity) in rows.flatten() {
            if board == "side" && crate::legality::is_commander_format(&format) {
                continue;
            }
            let uses = needed.entry(card.to_ascii_lowercase()).or_default();
            match uses.iter_mut().find(|u| u.deck_id == id) {
                Some(u) => u.quantity += quantity,
                None => uses.push(DeckUse { deck_id: id, deck: name, quantity }),
            }
        }
        Ok(needed)
    }

    /// Add cards from another site to a deck, all or nothing; `replace` empties it first.
    /// A card already there gets the copies added. Returns how many copies were added.
    pub fn import_deck_entries(&self, deck_id: i64, entries: &[DeckEntry], replace: bool) -> Result<i64, DbError> {
        if self.get_deck_summary(deck_id)?.is_none() {
            return Err(DbError::NotFound);
        }
        if entries.is_empty() {
            return Err(DbError::BadRequest("No cards found".into()));
        }
        if entries.iter().any(|e| e.name.trim().is_empty()) {
            return Err(DbError::BadRequest("A card without a name".into()));
        }
        // A savepoint: all or nothing, also inside a caller's transaction (a deck made with it)
        self.conn.execute_batch("SAVEPOINT import_deck_entries")?;
        let done = self.import_deck_entries_inner(deck_id, entries, replace);
        match done {
            Ok(_) => self.conn.execute_batch("RELEASE import_deck_entries")?,
            Err(_) => self.conn.execute_batch("ROLLBACK TO import_deck_entries; RELEASE import_deck_entries")?,
        }
        done
    }

    fn import_deck_entries_inner(&self, deck_id: i64, entries: &[DeckEntry], replace: bool) -> Result<i64, DbError> {
        let tx = &self.conn;
        if replace {
            tx.execute("DELETE FROM deck_cards WHERE deck_id = ?1", params![deck_id])?;
        }
        let mut added = 0i64;
        for e in entries {
            let name = e.name.trim();
            let board = if matches!(e.board.as_str(), "commander" | "main" | "side") { e.board.as_str() } else { "main" };
            let qty = e.quantity.max(1);
            tx.execute(
                "INSERT INTO deck_cards (deck_id, card_name, card_id, quantity, board) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(deck_id, card_name, board) DO UPDATE SET quantity = quantity + excluded.quantity,
                     card_id = COALESCE(deck_cards.card_id, excluded.card_id)",
                params![deck_id, name, e.card_id, qty, board],
            )?;
            added += qty;
        }
        tx.execute("UPDATE decks SET updated_at = ?1 WHERE id = ?2", params![now_iso(), deck_id])?;
        Ok(added)
    }

    pub fn remove_deck_card(&self, deck_id: i64, entry_id: i64) -> Result<(), DbError> {
        let changed = self.conn.execute(
            "DELETE FROM deck_cards WHERE id = ?1 AND deck_id = ?2",
            params![entry_id, deck_id],
        )?;
        if changed == 0 {
            return Err(DbError::NotFound);
        }
        let _ = self.conn.execute(
            "UPDATE decks SET updated_at = ?1 WHERE id = ?2",
            params![now_iso(), deck_id],
        );
        Ok(())
    }

    pub fn import_decklist_text(
        &self,
        deck_id: i64,
        text: &str,
        cards_db: &CardsDb,
    ) -> Result<(usize, DeckDetail), DbError> {
        if self.get_deck_summary(deck_id)?.is_none() {
            return Err(DbError::NotFound);
        }
        let mut board = "main";
        let mut added = 0usize;
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with("//") || line.starts_with('#') {
                continue;
            }
            let low = line.to_ascii_lowercase();
            if low == "commander" || low == "commander:" {
                board = "commander";
                continue;
            }
            if low == "sideboard" || low == "sideboard:" || low == "side" {
                board = "side";
                continue;
            }
            if low == "deck" || low == "mainboard" || low == "mainboard:" || low == "main" {
                board = "main";
                continue;
            }
            // Parse leading quantity like "4 Lightning Bolt" or "1x Sol Ring (CMM) 410"
            let mut parts = line.splitn(2, char::is_whitespace);
            let first = parts.next().unwrap_or("");
            let rest = parts.next().unwrap_or("").trim();
            let qty_str = first.trim_end_matches(['x', 'X']);
            let (qty, mut card_part) = if let Ok(n) = qty_str.parse::<i64>() {
                (n.max(1), rest)
            } else {
                (1i64, line)
            };
            // Strip trailing foil markers (*F*, *E*) and optional "(SET) 123"
            card_part = card_part.trim_end_matches("*F*").trim_end_matches("*E*").trim();
            let mut set_code: Option<String> = None;
            let mut col_num: Option<String> = None;
            if let Some(lp) = card_part.rfind('(') {
                if let Some(rp) = card_part[lp..].find(')') {
                    let sc = card_part[lp + 1..lp + rp].trim();
                    if sc.len() >= 2 && sc.len() <= 6 && sc.chars().all(|c| c.is_ascii_alphanumeric()) {
                        set_code = Some(sc.to_string());
                        let after = card_part[lp + rp + 1..].trim();
                        if !after.is_empty() {
                            col_num = after.split_whitespace().next().map(str::to_string);
                        }
                        card_part = card_part[..lp].trim();
                    }
                }
            }
            if card_part.is_empty() {
                continue;
            }
            let card_info = match (set_code.as_deref(), col_num.as_deref()) {
                (Some(sc), Some(cn)) => cards_db.get_by_set_number(sc, cn),
                _ => None,
            }
            .or_else(|| cards_db.search(card_part, set_code.as_deref(), 1).into_iter().next())
            .or_else(|| cards_db.search(card_part, None, 1).into_iter().next());

            let cname = card_info
                .as_ref()
                .map(|c| c.name.clone())
                .unwrap_or_else(|| card_part.to_string());
            let cid = card_info.map(|c| c.id);

            self.conn.execute(
                "INSERT INTO deck_cards (deck_id, card_name, card_id, quantity, board)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(deck_id, card_name, board)
                 DO UPDATE SET quantity = excluded.quantity, card_id = COALESCE(excluded.card_id, deck_cards.card_id)",
                params![deck_id, cname, cid, qty, board],
            )?;
            added += 1;
        }
        self.conn.execute(
            "UPDATE decks SET updated_at = ?1 WHERE id = ?2",
            params![now_iso(), deck_id],
        )?;
        let detail = self
            .get_deck_detail(deck_id, cards_db, true)?
            .ok_or(DbError::NotFound)?;
        Ok((added, detail))
    }

    pub fn export_deck_text(
        &self,
        deck_id: i64,
        kind: &str,
        cards_db: &CardsDb,
    ) -> Result<(String, String), DbError> {
        let Some(detail) = self.get_deck_detail(deck_id, cards_db, true)? else {
            return Err(DbError::NotFound);
        };
        let mut out = String::new();
        let kind_low = kind.to_ascii_lowercase();
        if kind_low == "buylist" {
            let commander = crate::legality::is_commander_format(&detail.deck.format);
            for c in detail.cards.iter().filter(|c| !(commander && c.board == "side")) {
                let missing = (c.quantity - c.owned_quantity).max(0);
                if missing > 0 {
                    out.push_str(&format!("{missing} {}\n", c.card_name));
                }
            }
            return Ok((format!("{}-buylist.txt", sanitize_filename(&detail.deck.name)), out));
        }
        let sections = [
            ("commander", "Commander"),
            ("main", "Deck"),
            ("side", "Sideboard"),
        ];
        for (board, header) in sections {
            let group: Vec<&DeckCardItem> =
                detail.cards.iter().filter(|c| c.board == board).collect();
            if group.is_empty() {
                continue;
            }
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(header);
            out.push('\n');
            for c in group {
                if kind_low == "arena" {
                    if let (Some(sc), Some(cn)) = (c.set_code.as_deref(), c.card_number.as_deref()) {
                        out.push_str(&format!("{} {} ({}) {}\n", c.quantity, c.card_name, sc.to_ascii_uppercase(), cn));
                    } else {
                        out.push_str(&format!("{} {}\n", c.quantity, c.card_name));
                    }
                } else {
                    out.push_str(&format!("{} {}\n", c.quantity, c.card_name));
                }
            }
        }
        Ok((format!("{}.txt", sanitize_filename(&detail.deck.name)), out))
    }

    // ---- Scanning: Preferences, Staging Tray, Undo & Review Queue ----

    pub fn get_scan_prefs(&self) -> UserScanPrefs {
        let raw: Option<String> = self
            .conn
            .query_row(
                "SELECT value_json FROM user_scan_prefs WHERE key = 'prefs'",
                [],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        raw.and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .and_then(UserScanPrefs::from_json)
            .unwrap_or_default()
    }

    pub fn save_scan_prefs(&self, prefs: &UserScanPrefs) -> Result<UserScanPrefs, DbError> {
        let encoded = serde_json::to_string(prefs).unwrap_or_else(|_| "{}".to_string());
        self.conn.execute(
            "INSERT INTO user_scan_prefs (key, value_json) VALUES ('prefs', ?1)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json",
            params![encoded],
        )?;
        Ok(prefs.clone())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_scan_tray(
        &self,
        capture_id: &str,
        station_id: &str,
        capture_file: &str,
        card: &crate::cards_db::CardInfo,
        condition: &str,
        finish: &str,
        match_source: &str,
        committed_inventory_id: Option<i64>,
    ) -> Result<ScanTrayItem, DbError> {
        let price = CardsDb::price_for_finish(card, finish);
        let ts = now_iso();
        self.conn.execute(
            "INSERT INTO scan_tray
                (capture_id, station_id, capture_file, card_id, card_name, set_name, set_code,
                 card_number, rarity, type_line, mana_cost, price_usd, quantity, condition,
                 finish, match_source, committed_inventory_id, scanned_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 1, ?13, ?14, ?15, ?16, ?17)",
            params![
                capture_id,
                station_id,
                capture_file,
                &card.id,
                &card.name,
                &card.set_name,
                &card.set_code,
                &card.collector_number,
                &card.rarity,
                &card.type_line,
                &card.mana_cost,
                price,
                condition,
                finish,
                match_source,
                committed_inventory_id,
                ts,
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        Ok(ScanTrayItem {
            id,
            capture_id: capture_id.to_string(),
            station_id: station_id.to_string(),
            capture_file: capture_file.to_string(),
            card_id: Some(card.id.clone()),
            card_name: card.name.clone(),
            set_name: card.set_name.clone(),
            set_code: card.set_code.clone(),
            card_number: card.collector_number.clone(),
            rarity: card.rarity.clone(),
            type_line: card.type_line.clone(),
            mana_cost: card.mana_cost.clone(),
            price_usd: price,
            quantity: 1,
            condition: condition.to_string(),
            finish: finish.to_string(),
            match_source: match_source.to_string(),
            committed_inventory_id,
            image_uri: (!card.image_uri.is_empty()).then(|| card.image_uri.clone()),
            scanned_at: ts,
        })
    }

    pub fn list_scan_tray(&self, cards_db: &CardsDb) -> Result<Vec<ScanTrayItem>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, capture_id, station_id, capture_file, card_id, card_name, set_name,
                    set_code, card_number, rarity, type_line, mana_cost, price_usd, quantity,
                    condition, finish, match_source, committed_inventory_id, scanned_at
             FROM scan_tray
             ORDER BY id DESC",
        )?;
        let mut items: Vec<ScanTrayItem> = stmt
            .query_map([], |r| {
                Ok(ScanTrayItem {
                    id: r.get(0)?,
                    capture_id: r.get(1)?,
                    station_id: r.get(2)?,
                    capture_file: r.get(3)?,
                    card_id: r.get(4)?,
                    card_name: r.get(5)?,
                    set_name: r.get(6)?,
                    set_code: r.get(7)?,
                    card_number: r.get(8)?,
                    rarity: r.get(9)?,
                    type_line: r.get(10)?,
                    mana_cost: r.get(11)?,
                    price_usd: r.get(12)?,
                    quantity: r.get(13)?,
                    condition: r.get(14)?,
                    finish: r.get(15)?,
                    match_source: r.get(16)?,
                    committed_inventory_id: r.get(17)?,
                    image_uri: None,
                    scanned_at: r.get(18)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let ids: Vec<String> = items.iter().filter_map(|i| i.card_id.clone()).collect();
        let catalog = cards_db.lookup_many(&ids);
        for it in &mut items {
            if let Some(c) = it.card_id.as_ref().and_then(|id| catalog.get(id)) {
                if !c.image_uri.is_empty() {
                    it.image_uri = Some(c.image_uri.clone());
                }
            }
        }
        Ok(items)
    }

    /// Remove a staged card (and, with `undo_inventory`, the copy it already added) as one unit.
    pub fn remove_tray_item(&self, id: i64, undo_inventory: bool) -> Result<ScanTrayItem, DbError> {
        self.atomically(|| self.remove_tray_item_inner(id, undo_inventory))
    }

    fn remove_tray_item_inner(&self, id: i64, undo_inventory: bool) -> Result<ScanTrayItem, DbError> {
        let item = self
            .conn
            .query_row(
                "SELECT id, capture_id, station_id, capture_file, card_id, card_name, set_name,
                        set_code, card_number, rarity, type_line, mana_cost, price_usd, quantity,
                        condition, finish, match_source, committed_inventory_id, scanned_at
                 FROM scan_tray WHERE id = ?1",
                params![id],
                |r| {
                    Ok(ScanTrayItem {
                        id: r.get(0)?,
                        capture_id: r.get(1)?,
                        station_id: r.get(2)?,
                        capture_file: r.get(3)?,
                        card_id: r.get(4)?,
                        card_name: r.get(5)?,
                        set_name: r.get(6)?,
                        set_code: r.get(7)?,
                        card_number: r.get(8)?,
                        rarity: r.get(9)?,
                        type_line: r.get(10)?,
                        mana_cost: r.get(11)?,
                        price_usd: r.get(12)?,
                        quantity: r.get(13)?,
                        condition: r.get(14)?,
                        finish: r.get(15)?,
                        match_source: r.get(16)?,
                        committed_inventory_id: r.get(17)?,
                        image_uri: None,
                        scanned_at: r.get(18)?,
                    })
                },
            )
            .optional()?
            .ok_or(DbError::NotFound)?;

        if undo_inventory {
            if let Some(inv_id) = item.committed_inventory_id {
                let cur_qty: Option<i64> = self
                    .conn
                    .query_row(
                        "SELECT quantity FROM inventory WHERE id = ?1",
                        params![inv_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(q) = cur_qty {
                    let held = self.open_trade_held_qty(inv_id);
                    if (q - item.quantity).max(0) < held {
                        return Err(DbError::Conflict(format!(
                            "{} is set aside in an open trade — remove it from the trade before undoing this scan",
                            item.card_name
                        )));
                    }
                    if q <= item.quantity {
                        self.conn
                            .execute("DELETE FROM inventory WHERE id = ?1", params![inv_id])?;
                    } else {
                        self.conn.execute(
                            "UPDATE inventory SET quantity = quantity - ?1 WHERE id = ?2",
                            params![item.quantity, inv_id],
                        )?;
                        // The copy taken back takes its scan with it
                        self.conn.execute(
                            "DELETE FROM inventory_captures WHERE inventory_id = ?1 AND file = ?2",
                            params![inv_id, item.capture_file],
                        )?;
                    }
                }
            }
        }
        self.conn
            .execute("DELETE FROM scan_tray WHERE id = ?1", params![id])?;
        Ok(item)
    }

    /// Where a capture's card is now, found by its capture_id: its staged row (`scan_tray`,
    /// newest first: a direct-add history row has `committed_inventory_id`) and its review item.
    pub fn capture_rows(
        &self,
        station_id: &str,
        capture_id: &str,
    ) -> Result<(Option<i64>, Option<i64>), DbError> {
        let tray: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM scan_tray WHERE station_id = ?1 AND capture_id = ?2 ORDER BY id DESC LIMIT 1",
                params![station_id, capture_id],
                |r| r.get(0),
            )
            .optional()?;
        let review: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM review_queue WHERE station_id = ?1 AND capture_id = ?2 ORDER BY id DESC LIMIT 1",
                params![station_id, capture_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok((tray, review))
    }

    /// One staged row, by id.
    pub fn get_tray_item(&self, id: i64, cards_db: &CardsDb) -> Result<Option<ScanTrayItem>, DbError> {
        Ok(self.list_scan_tray(cards_db)?.into_iter().find(|t| t.id == id))
    }

    /// Undo a station's last card: the newest staged row it made (and, for a card added
    /// directly to the collection, that copy), as the app's own Undo does for every station.
    pub fn undo_last_scan_for_station(&self, station_id: &str) -> Result<Option<ScanTrayItem>, DbError> {
        let last_id: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM scan_tray WHERE station_id = ?1 ORDER BY id DESC LIMIT 1",
                params![station_id],
                |r| r.get(0),
            )
            .optional()?;
        match last_id {
            Some(id) => Ok(Some(self.remove_tray_item(id, true)?)),
            None => Ok(None),
        }
    }

    pub fn undo_last_scan(&self) -> Result<Option<ScanTrayItem>, DbError> {
        let last_id: Option<i64> = self
            .conn
            .query_row("SELECT id FROM scan_tray ORDER BY id DESC LIMIT 1", [], |r| {
                r.get(0)
            })
            .optional()?;
        match last_id {
            Some(id) => Ok(Some(self.remove_tray_item(id, true)?)),
            None => Ok(None),
        }
    }

    /// Remember that an entry's copy was scanned in this photo (its scans: the sale picture).
    pub fn link_capture(&self, inventory_id: i64, file: &str, station: &str, capture_key: &str) -> Result<(), DbError> {
        if file.is_empty() {
            return Ok(());
        }
        self.conn.execute(
            "INSERT INTO inventory_captures (inventory_id, file, captured_at, station, capture_key)
             SELECT ?1, ?2, ?3, ?4, ?5
             WHERE NOT EXISTS (SELECT 1 FROM inventory_captures WHERE inventory_id = ?1 AND file = ?2)",
            params![
                inventory_id,
                file,
                chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string(),
                station,
                Some(capture_key).filter(|k| !k.is_empty())
            ],
        )?;
        Ok(())
    }

    /// Filenames still referenced by `review_queue`, `scan_tray` or a collection entry's scans
    /// (never pruned by capture retention).
    pub fn active_capture_files(&self) -> std::collections::HashSet<String> {
        let mut keep = std::collections::HashSet::new();
        for sql in [
            "SELECT capture_file FROM review_queue WHERE COALESCE(capture_file,'') != ''",
            "SELECT capture_file FROM scan_tray WHERE COALESCE(capture_file,'') != ''",
            // The scans of the collection's entries (a sale picture shows them)
            "SELECT file FROM inventory_captures WHERE COALESCE(file,'') != ''",
        ] {
            if let Ok(mut st) = self.conn.prepare(sql) {
                if let Ok(rows) = st.query_map([], |r| r.get::<_, String>(0)) {
                    for f in rows.flatten() {
                        keep.insert(f);
                    }
                }
            }
        }
        keep
    }

    pub fn move_tray_item_to_review(&self, id: i64) -> Result<ReviewQueueItem, DbError> {
        let item = self.remove_tray_item(id, true)?;
        self.add_review_item(
            &item.capture_id,
            &item.station_id,
            &item.capture_file,
            "Sent back from scanner",
            &item.card_name,
            &item.set_code,
            &item.card_number,
            &item.finish,
            &item.match_source,
        )
    }

    /// Send one copy of a collection entry back to the review queue (the wrong printing, or the
    /// wrong card): the picture of its newest scan - or of `capture`, the scan the page showed,
    /// so a repeated request finds that copy gone instead of taking another - waits there with
    /// the entry's printing as the suggestion, and the copy leaves the entry. One transaction:
    /// the card is in the queue or in the collection, never both nor neither.
    /// The item gets a capture id of its own: the station's id is used up (a station asking
    /// about its old capture must not find, and delete, a card that is now only here).
    /// `on_disk` says whether a scan's picture still exists (there is nothing to review without).
    pub fn send_entry_to_review(
        &self,
        id: i64,
        capture: Option<&str>,
        on_disk: &dyn Fn(&str) -> bool,
    ) -> Result<ReviewQueueItem, DbError> {
        self.atomically(|| {
            let (name, set_code, number, finish, quantity): (String, String, String, String, i64) = self
                .conn
                .query_row(
                    "SELECT card_name, COALESCE(set_code,''), COALESCE(card_number,''), COALESCE(finish,'regular'), quantity
                     FROM inventory WHERE id = ?1",
                    params![id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()?
                .ok_or(DbError::NotFound)?;
            let scan: Option<(i64, String, Option<String>)> = self
                .conn
                .query_row(
                    "SELECT id, file, station FROM inventory_captures
                     WHERE inventory_id = ?1 AND file != '' AND (?2 IS NULL OR file = ?2)
                     ORDER BY id DESC LIMIT 1",
                    params![id, capture],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let Some((scan_id, file, station)) = scan else {
                if capture.is_some() && !self.entry_captures(id).is_empty() {
                    return Err(DbError::Conflict(
                        "That copy is not here any more (already sent back, moved or removed): reload the list".into(),
                    ));
                }
                return Err(DbError::BadRequest(
                    "This card has no scan to review it by (only scanned cards have one)".into(),
                ));
            };
            if !on_disk(&file) {
                return Err(DbError::BadRequest(
                    "This card's scan is no longer on disk: there is nothing to review it by".into(),
                ));
            }
            if quantity - 1 < self.open_trade_held_qty(id) {
                return Err(DbError::Conflict(TRADE_HELD_MESSAGE.into()));
            }
            if quantity <= 1 {
                // Its scans and batch rows go with it (ON DELETE CASCADE)
                self.conn.execute("DELETE FROM inventory WHERE id = ?1", params![id])?;
            } else {
                self.conn.execute(
                    "UPDATE inventory SET quantity = quantity - 1 WHERE id = ?1",
                    params![id],
                )?;
                self.conn
                    .execute("DELETE FROM inventory_captures WHERE id = ?1", params![scan_id])?;
                // The copy leaves the newest batch it came in with: undoing that batch later
                // must not take one more copy than is left of it
                let newest: Option<(i64, i64)> = self
                    .conn
                    .query_row(
                        "SELECT rowid, quantity FROM inventory_batches WHERE inventory_id = ?1
                         ORDER BY added_at DESC, rowid DESC LIMIT 1",
                        params![id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                if let Some((rowid, q)) = newest {
                    if q <= 1 {
                        self.conn
                            .execute("DELETE FROM inventory_batches WHERE rowid = ?1", params![rowid])?;
                    } else {
                        self.conn.execute(
                            "UPDATE inventory_batches SET quantity = quantity - 1 WHERE rowid = ?1",
                            params![rowid],
                        )?;
                    }
                }
            }
            // A direct add's history row would let Undo take this copy a second time
            self.conn.execute(
                "DELETE FROM scan_tray WHERE committed_inventory_id = ?1 AND capture_file = ?2",
                params![id, file],
            )?;
            self.add_review_item(
                &format!("back-{}", uuid::Uuid::new_v4().simple()),
                station.as_deref().unwrap_or(""),
                &file,
                "Sent back from collection",
                &name,
                &set_code,
                &number,
                &finish,
                "sent back",
            )
        })
    }

    /// Update quantity, condition, or finish on a Scanned Inventory (`scan_tray`) entry before moving to Collection.
    pub fn update_tray_item(
        &self,
        id: i64,
        quantity: Option<i64>,
        condition: Option<&str>,
        finish: Option<&str>,
        cards_db: &CardsDb,
    ) -> Result<ScanTrayItem, DbError> {
        let mut items = self.list_scan_tray(cards_db)?;
        let Some(pos) = items.iter().position(|i| i.id == id) else {
            return Err(DbError::NotFound);
        };
        let mut item = items.swap_remove(pos);
        if let Some(q) = quantity {
            if q <= 0 {
                return Err(DbError::BadRequest("quantity must be at least 1".into()));
            }
            item.quantity = q;
        }
        if let Some(c) = condition.map(str::trim).filter(|s| !s.is_empty()) {
            item.condition = c.to_string();
        }
        if let Some(f) = finish.map(str::trim).filter(|s| !s.is_empty()) {
            let f_norm = match f.to_ascii_lowercase().as_str() {
                "foil" => "foil",
                "surge" | "surge foil" | "surgefoil" => "surge",
                "etched" => "etched",
                _ => "regular",
            };
            item.finish = f_norm.to_string();
            if let Some(ref cid) = item.card_id {
                if let Some(card) = cards_db.get_by_id(cid) {
                    item.price_usd = CardsDb::price_for_finish(&card, &item.finish);
                }
            }
        }
        self.conn.execute(
            "UPDATE scan_tray SET quantity = ?1, condition = ?2, finish = ?3, price_usd = ?4 WHERE id = ?5",
            params![item.quantity, item.condition, item.finish, item.price_usd, id],
        )?;
        Ok(item)
    }

    /// Distinct non-empty locations currently in use in Collection (sorted case-insensitively).
    pub fn list_locations(&self) -> Vec<String> {
        let Ok(mut stmt) = self.conn.prepare(
            "SELECT DISTINCT location FROM inventory WHERE TRIM(COALESCE(location,'')) != ''",
        ) else {
            return Vec::new();
        };
        let mut locs: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .ok()
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default();
        locs.sort_by_key(|s| s.to_ascii_lowercase());
        locs
    }

    /// Names of paper decks (offered under a separate heading in the "Add to Collection" location picker).
    pub fn list_paper_deck_names(&self) -> Vec<String> {
        let Ok(mut stmt) = self.conn.prepare(
            "SELECT name FROM decks WHERE COALESCE(kind, 'paper') != 'arena' ORDER BY LOWER(name) ASC",
        ) else {
            return Vec::new();
        };
        stmt.query_map([], |r| r.get::<_, String>(0))
            .ok()
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    /// Count of uncommitted (staged) entries and total copies waiting in Scanned Inventory.
    pub fn staged_counts(&self, station_id: Option<&str>) -> (i64, i64) {
        let st = station_id.map(str::trim).filter(|s| !s.is_empty());
        let res = if let Some(sid) = st {
            self.conn.query_row(
                "SELECT COUNT(*), COALESCE(SUM(quantity), 0) FROM scan_tray
                 WHERE committed_inventory_id IS NULL AND station_id = ?1",
                params![sid],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )
        } else {
            self.conn.query_row(
                "SELECT COUNT(*), COALESCE(SUM(quantity), 0) FROM scan_tray
                 WHERE committed_inventory_id IS NULL",
                [],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )
        };
        res.unwrap_or((0, 0))
    }

    /// Move staged (uncommitted) Scanned Inventory entries into `inventory` (merging matching rows),
    /// assigning `location` (when non-empty) and optional `condition` override, and remove moved rows from `scan_tray`.
    /// When `station_id` is provided, only that station's staged cards are moved.
    /// Move the staged cards into the collection, all of them or none (one transaction).
    pub fn commit_scan_tray(
        &self,
        location: Option<&str>,
        condition: Option<&str>,
        station_id: Option<&str>,
        cards_db: &CardsDb,
    ) -> Result<(usize, i64), DbError> {
        self.atomically(|| self.commit_scan_tray_inner(location, condition, station_id, cards_db))
    }

    fn commit_scan_tray_inner(
        &self,
        location: Option<&str>,
        condition: Option<&str>,
        station_id: Option<&str>,
        cards_db: &CardsDb,
    ) -> Result<(usize, i64), DbError> {
        let items = self.list_scan_tray(cards_db)?;
        let loc = location.unwrap_or("").trim();
        let st_filter = station_id.map(str::trim).filter(|s| !s.is_empty());
        let mut moved_entries = 0usize;
        let mut moved_copies = 0i64;
        let mut moved_ids: Vec<i64> = Vec::new();
        // The scans of the entries, linked in the order they were taken (the tray is newest first)
        let mut scans: Vec<(i64, &ScanTrayItem)> = Vec::new();
        let scan_batch = format!("scan-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
        for it in &items {
            if let Some(sf) = st_filter {
                if it.station_id != sf {
                    continue;
                }
            }
            if it.committed_inventory_id.is_none() {
                let cond = condition
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&it.condition);
                let input = AddInventoryInput {
                    game: Some("mtg".into()),
                    card_id: it.card_id.clone(),
                    card_name: Some(it.card_name.clone()),
                    set_name: Some(it.set_name.clone()),
                    set_code: Some(it.set_code.clone()),
                    card_number: Some(it.card_number.clone()),
                    rarity: Some(it.rarity.clone()),
                    type_line: Some(it.type_line.clone()),
                    mana_cost: Some(it.mana_cost.clone()),
                    colors: None,
                    color_identity: None,
                    price_usd: it.price_usd,
                    quantity: Some(it.quantity),
                    condition: Some(cond.to_string()),
                    finish: Some(it.finish.clone()),
                    location: if loc.is_empty() {
                        None
                    } else {
                        Some(loc.to_string())
                    },
                    tags: None,
                };
                let added = self.add_inventory(&input, cards_db)?;
                self.record_batch(&scan_batch, added.id, it.quantity);
                scans.push((added.id, it));
                moved_entries += 1;
                moved_copies += it.quantity;
                moved_ids.push(it.id);
            } else if st_filter.is_none() {
                // Already-committed direct-scan history entries also clear when moving all
                moved_ids.push(it.id);
            }
        }
        for (entry, it) in scans.into_iter().rev() {
            self.link_capture(entry, &it.capture_file, &it.station_id, &it.capture_id)?;
        }
        for id in moved_ids {
            self.conn
                .execute("DELETE FROM scan_tray WHERE id = ?1", params![id])?;
        }
        Ok((moved_entries, moved_copies))
    }

    pub fn clear_scan_tray(&self, station_id: Option<&str>) -> Result<usize, DbError> {
        let st_filter = station_id.map(str::trim).filter(|s| !s.is_empty());
        let n = if let Some(sf) = st_filter {
            self.conn
                .execute("DELETE FROM scan_tray WHERE station_id = ?1", params![sf])?
        } else {
            self.conn.execute("DELETE FROM scan_tray", [])?
        };
        Ok(n)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_review_item(
        &self,
        capture_id: &str,
        station_id: &str,
        capture_file: &str,
        reason: &str,
        ocr_name: &str,
        ocr_set: &str,
        ocr_number: &str,
        ocr_foil: &str,
        provider: &str,
    ) -> Result<ReviewQueueItem, DbError> {
        let ts = now_iso();
        self.conn.execute(
            "INSERT INTO review_queue
                (capture_id, station_id, capture_file, reason, ocr_name, ocr_set, ocr_number, ocr_foil, provider, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                capture_id,
                station_id,
                capture_file,
                reason,
                ocr_name,
                ocr_set,
                ocr_number,
                ocr_foil,
                provider,
                ts,
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        Ok(ReviewQueueItem {
            id,
            capture_id: capture_id.to_string(),
            station_id: station_id.to_string(),
            capture_file: capture_file.to_string(),
            reason: reason.to_string(),
            ocr_name: ocr_name.to_string(),
            ocr_set: ocr_set.to_string(),
            ocr_number: ocr_number.to_string(),
            ocr_foil: ocr_foil.to_string(),
            provider: provider.to_string(),
            created_at: ts,
        })
    }

    pub fn list_review_queue(&self) -> Result<Vec<ReviewQueueItem>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, capture_id, station_id, capture_file, reason, ocr_name, ocr_set, ocr_number, ocr_foil, provider, created_at
             FROM review_queue
             ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(ReviewQueueItem {
                id: r.get(0)?,
                capture_id: r.get(1)?,
                station_id: r.get(2)?,
                capture_file: r.get(3)?,
                reason: r.get(4)?,
                ocr_name: r.get(5)?,
                ocr_set: r.get(6)?,
                ocr_number: r.get(7)?,
                ocr_foil: r.get(8)?,
                provider: r.get(9)?,
                created_at: r.get(10)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn get_review_item(&self, id: i64) -> Result<Option<ReviewQueueItem>, DbError> {
        self.conn
            .query_row(
                "SELECT id, capture_id, station_id, capture_file, reason, ocr_name, ocr_set, ocr_number, ocr_foil, provider, created_at
                 FROM review_queue WHERE id = ?1",
                params![id],
                |r| {
                    Ok(ReviewQueueItem {
                        id: r.get(0)?,
                        capture_id: r.get(1)?,
                        station_id: r.get(2)?,
                        capture_file: r.get(3)?,
                        reason: r.get(4)?,
                        ocr_name: r.get(5)?,
                        ocr_set: r.get(6)?,
                        ocr_number: r.get(7)?,
                        ocr_foil: r.get(8)?,
                        provider: r.get(9)?,
                        created_at: r.get(10)?,
                    })
                },
            )
            .optional()
            .map_err(DbError::Sql)
    }

    pub fn approve_review_item(
        &self,
        id: i64,
        input: &ApproveReviewInput,
        cards_db: &CardsDb,
    ) -> Result<(ReviewQueueItem, Option<InventoryItem>, Option<ScanTrayItem>), DbError> {
        let card = cards_db
            .get_by_id(&input.card_id)
            .ok_or_else(|| DbError::BadRequest("Invalid card_id".into()))?;
        let cond = input
            .condition
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Near Mint");
        // What to add: a quantity per finish, or the one finish and quantity
        let wanted: Vec<(String, i64)> = match &input.finishes {
            Some(list) => list
                .iter()
                .filter(|f| f.quantity > 0)
                .map(|f| (f.finish.trim().to_ascii_lowercase(), f.quantity))
                .collect(),
            None => vec![(
                input
                    .finish
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("regular")
                    .to_ascii_lowercase(),
                input.quantity.unwrap_or(1).max(1),
            )],
        };
        if wanted.is_empty() {
            return Err(DbError::BadRequest("Nothing to add: every quantity is 0".into()));
        }
        // Only the finishes the printing exists in (Scryfall's "nonfoil" is "regular" here;
        // Scryfall marks Surge Foil printings via promo_types + "foil" in finishes)
        let is_surge = card.treatments.iter().any(|t| t == "Surge Foil");
        let mut offered: Vec<&str> = card
            .finishes
            .iter()
            .map(|f| if f == "nonfoil" { "regular" } else { f.as_str() })
            .collect();
        if is_surge && offered.contains(&"foil") {
            offered.push("surge");
        }
        for (n, (finish, _)) in wanted.iter().enumerate() {
            if wanted[..n].iter().any(|(f, _)| f == finish) {
                return Err(DbError::BadRequest(format!("{finish} is listed twice")));
            }
            if !["regular", "foil", "surge", "etched"].contains(&finish.as_str()) {
                return Err(DbError::BadRequest(format!("Unknown finish: {finish}")));
            }
            if !offered.is_empty() && !offered.contains(&finish.as_str()) {
                return Err(DbError::BadRequest(format!(
                    "{} ({} #{}) is not printed in {finish}",
                    card.name,
                    card.set_code.to_uppercase(),
                    card.collector_number
                )));
            }
        }
        let dest = input.destination.as_deref().unwrap_or("collection");

        self.atomically(|| {
            let rev = self.get_review_item(id)?.ok_or(DbError::NotFound)?;
            let mut parts = Vec::new();
            let mut first_inv = None;
            let mut first_tray = None;
            for (n, (finish, qty)) in wanted.iter().enumerate() {
                if dest == "tray" {
                    let mut t = self.record_scan_tray(
                        &rev.capture_id,
                        &rev.station_id,
                        &rev.capture_file,
                        &card,
                        cond,
                        finish,
                        "review",
                        None,
                    )?;
                    if *qty != 1 {
                        self.conn.execute("UPDATE scan_tray SET quantity = ?1 WHERE id = ?2", params![qty, t.id])?;
                        t.quantity = *qty;
                    }
                    parts.push(ApprovedPart::Tray { tray_id: t.id, quantity: *qty });
                    first_tray.get_or_insert(t);
                } else {
                    let add = AddInventoryInput {
                        game: Some("mtg".into()),
                        card_id: Some(card.id.clone()),
                        card_name: Some(card.name.clone()),
                        set_name: Some(card.set_name.clone()),
                        set_code: Some(card.set_code.clone()),
                        card_number: Some(card.collector_number.clone()),
                        rarity: Some(card.rarity.clone()),
                        type_line: Some(card.type_line.clone()),
                        mana_cost: Some(card.mana_cost.clone()),
                        colors: Some(card.colors.clone()),
                        color_identity: Some(card.color_identity.clone()),
                        price_usd: None,
                        quantity: Some(*qty),
                        condition: Some(cond.to_string()),
                        finish: Some(finish.clone()),
                        location: input.location.clone(),
                        tags: input.tags.clone(),
                    };
                    let inv = self.add_inventory(&add, cards_db)?;
                    // The reviewed scan is the first finish's copy's scan (the sale picture
                    // shows it)
                    let linked = n == 0 && !rev.capture_file.is_empty();
                    if linked {
                        self.link_capture(inv.id, &rev.capture_file, &rev.station_id, &rev.capture_id)?;
                    }
                    let after: i64 = self.conn.query_row(
                        "SELECT quantity FROM inventory WHERE id = ?1",
                        params![inv.id],
                        |r| r.get(0),
                    )?;
                    parts.push(ApprovedPart::Collection {
                        inventory_id: inv.id,
                        quantity: *qty,
                        after,
                        finish: finish.clone(),
                        linked,
                    });
                    first_inv.get_or_insert(inv);
                }
            }
            self.conn.execute("DELETE FROM review_queue WHERE id = ?1", params![id])?;
            // Its Undo: only the latest approval can be taken back
            self.conn.execute("DELETE FROM review_approvals", [])?;
            self.conn.execute(
                "INSERT INTO review_approvals (review_json, parts_json, card_name, approved_at) VALUES (?1, ?2, ?3, ?4)",
                params![
                    serde_json::to_string(&rev).unwrap_or_default(),
                    serde_json::to_string(&parts).unwrap_or_default(),
                    &card.name,
                    now_iso()
                ],
            )?;
            Ok((rev, first_inv, first_tray))
        })
    }

    /// Forget the latest approval's Undo (it can no longer be taken back).
    pub fn forget_review_approval(&self) {
        let _ = self.conn.execute("DELETE FROM review_approvals", []);
    }

    /// The latest approval's card name, when it can still be undone.
    pub fn last_review_approval(&self) -> Option<String> {
        self.conn
            .query_row("SELECT card_name FROM review_approvals ORDER BY id DESC LIMIT 1", [], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    }

    /// Undo the latest review approval: what it added is taken back (only that: copies merged
    /// into an entry leave the entry's own) and the review item is back in its place with its
    /// capture identity (station, capture id, picture, reason, what was read). One transaction;
    /// refused with nothing changed when what was added has been changed since (moved, merged,
    /// lowered, removed, its scanned-cards row added to the collection) or is held by a trade.
    pub fn undo_review_approval(&self) -> Result<ReviewQueueItem, DbError> {
        self.atomically(|| {
            let (rec_id, review_json, parts_json): (i64, String, String) = self
                .conn
                .query_row(
                    "SELECT id, review_json, parts_json FROM review_approvals ORDER BY id DESC LIMIT 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?
                .ok_or_else(|| DbError::BadRequest("Nothing to undo".into()))?;
            let rev: ReviewQueueItem = serde_json::from_str(&review_json)
                .map_err(|e| DbError::BadRequest(format!("Cannot undo: {e}")))?;
            let parts: Vec<ApprovedPart> = serde_json::from_str(&parts_json)
                .map_err(|e| DbError::BadRequest(format!("Cannot undo: {e}")))?;
            let changed = || DbError::Conflict("Cannot undo: that card was changed or moved since".into());
            for part in &parts {
                match part {
                    ApprovedPart::Collection { inventory_id, quantity, after, finish, linked } => {
                        let row: Option<(i64, String)> = self
                            .conn
                            .query_row(
                                "SELECT quantity, finish FROM inventory WHERE id = ?1",
                                params![inventory_id],
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )
                            .optional()?;
                        let Some((have, now_finish)) = row else { return Err(changed()) };
                        // Raised, lowered, merged into or out of since: which copies are the
                        // approval's is no longer certain
                        if have != *after || have < *quantity || &now_finish != finish {
                            return Err(changed());
                        }
                        if *linked
                            && !self
                                .entry_captures(*inventory_id)
                                .iter()
                                .any(|c| c == &rev.capture_file)
                        {
                            return Err(changed());
                        }
                        if have - quantity < self.open_trade_held_qty(*inventory_id) {
                            return Err(DbError::Conflict(TRADE_HELD_MESSAGE.into()));
                        }
                        if have == *quantity {
                            self.conn.execute("DELETE FROM inventory WHERE id = ?1", params![inventory_id])?;
                        } else {
                            self.conn.execute(
                                "UPDATE inventory SET quantity = quantity - ?1 WHERE id = ?2",
                                params![quantity, inventory_id],
                            )?;
                            if *linked {
                                self.conn.execute(
                                    "DELETE FROM inventory_captures WHERE inventory_id = ?1 AND file = ?2",
                                    params![inventory_id, &rev.capture_file],
                                )?;
                            }
                        }
                    }
                    ApprovedPart::Tray { tray_id, quantity } => {
                        let n = self.conn.execute(
                            "DELETE FROM scan_tray WHERE id = ?1 AND capture_id = ?2 AND quantity = ?3 AND committed_inventory_id IS NULL",
                            params![tray_id, &rev.capture_id, quantity],
                        )?;
                        if n == 0 {
                            return Err(DbError::Conflict(
                                "Cannot undo: that card was already added to the collection or changed (undo it there)".into(),
                            ));
                        }
                    }
                }
            }
            self.conn.execute(
                "INSERT INTO review_queue
                    (id, capture_id, station_id, capture_file, reason, ocr_name, ocr_set, ocr_number, ocr_foil, provider, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    rev.id,
                    &rev.capture_id,
                    &rev.station_id,
                    &rev.capture_file,
                    &rev.reason,
                    &rev.ocr_name,
                    &rev.ocr_set,
                    &rev.ocr_number,
                    &rev.ocr_foil,
                    &rev.provider,
                    &rev.created_at
                ],
            )?;
            self.conn.execute("DELETE FROM review_approvals WHERE id = ?1", params![rec_id])?;
            Ok(rev)
        })
    }

    pub fn discard_review_item(&self, id: i64) -> Result<ReviewQueueItem, DbError> {
        let rev = self.get_review_item(id)?.ok_or(DbError::NotFound)?;
        self.conn
            .execute("DELETE FROM review_queue WHERE id = ?1", params![id])?;
        Ok(rev)
    }

    pub fn tray_and_review_counts(&self) -> (i64, i64) {
        let tray: i64 = self
            .conn
            .query_row("SELECT COALESCE(SUM(quantity), 0) FROM scan_tray", [], |r| {
                r.get(0)
            })
            .unwrap_or(0);
        let rev: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM review_queue", [], |r| r.get(0))
            .unwrap_or(0);
        (tray, rev)
    }
}

fn sanitize_filename(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    if s.is_empty() { "deck".into() } else { s }
}

pub(crate) fn parse_csv_rows(input: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(c);
            }
        } else {
            match c {
                '"' => in_quotes = true,
                ',' => {
                    row.push(std::mem::take(&mut field));
                }
                '\r' => {}
                '\n' => {
                    row.push(std::mem::take(&mut field));
                    if row.iter().any(|s| !s.trim().is_empty()) {
                        rows.push(std::mem::take(&mut row));
                    } else {
                        row.clear();
                    }
                }
                _ => field.push(c),
            }
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        if row.iter().any(|s| !s.trim().is_empty()) {
            rows.push(row);
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(std::path::PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn test_dbs() -> (TempDir, CollectionDb, CardsDb) {
        let dir = std::env::temp_dir().join(format!("cs-deckloc-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let cdb = CollectionDb::open(&dir.join("collection.db")).unwrap();
        let cards_db = CardsDb::new(dir.join("cards_database.db"));
        (TempDir(dir), cdb, cards_db)
    }

    fn add_copy(
        cdb: &CollectionDb,
        cards_db: &CardsDb,
        card_id: &str,
        name: &str,
        set: &str,
        num: &str,
        qty: i64,
        location: &str,
    ) -> InventoryItem {
        cdb.add_inventory(
            &AddInventoryInput {
                game: Some("mtg".into()),
                card_id: Some(card_id.into()),
                card_name: Some(name.into()),
                set_name: Some(set.into()),
                set_code: Some(set.into()),
                card_number: Some(num.into()),
                rarity: Some("uncommon".into()),
                type_line: Some("Artifact".into()),
                mana_cost: Some("{1}".into()),
                colors: Some("".into()),
                color_identity: Some("".into()),
                price_usd: Some(1.5),
                quantity: Some(qty),
                condition: Some("Near Mint".into()),
                finish: Some("regular".into()),
                location: Some(location.into()),
                tags: None,
            },
            cards_db,
        )
        .unwrap()
    }

    #[test]
    fn deck_location_isolates_precon_copies_from_new_scans() {
        let (_dir, cdb, cards_db) = test_dbs();

        let precon_box_row = add_copy(&cdb, &cards_db, "dsc-1", "Sol Ring", "DSC", "1", 1, "Precon: Jump Scare");
        let newly_scanned = add_copy(&cdb, &cards_db, "dsc-1", "Sol Ring", "DSC", "1", 1, "");

        let precon = cdb
            .create_deck(&CreateDeckInput {
                game: Some("mtg".into()),
                name: "Jump Scare!".into(),
                format: Some("commander".into()),
                notes: None,
                kind: Some("paper".into()),
                exact_set: Some(true),
                location: Some("Precon: Jump Scare".into()),
            })
            .unwrap();
        cdb.upsert_deck_card(
            precon.id,
            &UpsertDeckCardInput {
                card_name: "Sol Ring".into(),
                card_id: Some("dsc-1".into()),
                quantity: Some(1),
                board: Some("main".into()),
            },
            &cards_db,
        )
        .unwrap();

        let (items, _) = cdb
            .list_inventory(&InventoryFilter::default(), &cards_db, false, true)
            .unwrap();
        let box_item = items.iter().find(|i| i.id == precon_box_row.id).unwrap();
        let scan_item = items.iter().find(|i| i.id == newly_scanned.id).unwrap();

        assert_eq!(box_item.decks, vec!["Jump Scare!".to_string()]);
        assert_eq!(box_item.free_quantity, 0);
        assert!(scan_item.decks.is_empty(), "newly scanned copy outside precon location should not be tagged with precon");
        assert_eq!(scan_item.free_quantity, 1);

        // Deck detail reports 1 owned in the box and 0 missing
        let detail = cdb.get_deck_detail(precon.id, &cards_db, false).unwrap().unwrap();
        assert_eq!(detail.deck.location, "Precon: Jump Scare");
        assert_eq!(detail.deck.owned_count, 1);
        assert_eq!(detail.deck.missing_count, 0);

        // Moving the box copy out leaves 0 in the box, 2 in other locations, 0 missing any printing
        cdb.update_inventory(
            precon_box_row.id,
            &UpdateInventoryInput {
                card_id: None,
                quantity: None,
                condition: None,
                finish: None,
                location: Some("Binder".into()),
                tags: None,
                price_usd: None,
                split_quantity: None,
                quantity_delta: None,
            },
            &cards_db,
        )
        .unwrap();
        let detail2 = cdb.get_deck_detail(precon.id, &cards_db, false).unwrap().unwrap();
        assert_eq!(detail2.deck.owned_count, 0);
        assert_eq!(detail2.deck.missing_count, 1);
        assert_eq!(detail2.deck.owned_other_printings_count, 1);
        assert_eq!(detail2.deck.missing_any_printing, Some(0));
    }

    #[test]
    fn spare_copies_keep_free_quantity_positive_for_unlocated_and_combined_decks() {
        let (_dir, cdb, cards_db) = test_dbs();

        let precon_row = add_copy(&cdb, &cards_db, "dsc-1", "Sol Ring", "DSC", "1", 1, "Precon Box");
        let binder_row = add_copy(&cdb, &cards_db, "cmm-1", "Sol Ring", "CMM", "1", 1, "Binder");

        // Located Precon wants 1 Sol Ring from "Precon Box"
        let precon = cdb
            .create_deck(&CreateDeckInput {
                game: Some("mtg".into()),
                name: "Precon".into(),
                format: Some("commander".into()),
                notes: None,
                kind: Some("paper".into()),
                exact_set: Some(true),
                location: Some("Precon Box".into()),
            })
            .unwrap();
        cdb.upsert_deck_card(
            precon.id,
            &UpsertDeckCardInput {
                card_name: "Sol Ring".into(),
                card_id: Some("dsc-1".into()),
                quantity: Some(1),
                board: Some("main".into()),
            },
            &cards_db,
        )
        .unwrap();

        // Unlocated Commander deck also wants 1 Sol Ring (any printing)
        let cmdr = cdb
            .create_deck(&CreateDeckInput {
                game: Some("mtg".into()),
                name: "My Deck".into(),
                format: Some("commander".into()),
                notes: None,
                kind: Some("paper".into()),
                exact_set: Some(false),
                location: None,
            })
            .unwrap();
        cdb.upsert_deck_card(
            cmdr.id,
            &UpsertDeckCardInput {
                card_name: "Sol Ring".into(),
                card_id: None,
                quantity: Some(1),
                board: Some("main".into()),
            },
            &cards_db,
        )
        .unwrap();

        // 2 total copies, 2 total needed (1 in Precon Box + 1 unlocated) -> 0 free on both rows
        let (items, _) = cdb
            .list_inventory(&InventoryFilter::default(), &cards_db, false, true)
            .unwrap();
        assert_eq!(items.iter().find(|i| i.id == precon_row.id).unwrap().free_quantity, 0);
        assert_eq!(items.iter().find(|i| i.id == binder_row.id).unwrap().free_quantity, 0);

        // Scan a 3rd copy -> Precon Box row stays 0 free; Binder + newly scanned rows both have 1 free
        let scan_row = add_copy(&cdb, &cards_db, "fdn-1", "Sol Ring", "FDN", "1", 1, "");
        let (items2, _) = cdb
            .list_inventory(&InventoryFilter::default(), &cards_db, false, true)
            .unwrap();
        assert_eq!(items2.iter().find(|i| i.id == precon_row.id).unwrap().free_quantity, 0);
        assert_eq!(items2.iter().find(|i| i.id == binder_row.id).unwrap().free_quantity, 1);
        assert_eq!(items2.iter().find(|i| i.id == scan_row.id).unwrap().free_quantity, 1);
    }

    #[test]
    fn deck_named_location_isolates_copies_without_explicit_deck_location() {
        let (_dir, cdb, cards_db) = test_dbs();

        let box_row = add_copy(&cdb, &cards_db, "dsc-1", "Sol Ring", "DSC", "1", 1, "Atraxa");
        let binder_row = add_copy(&cdb, &cards_db, "cmm-1", "Sol Ring", "CMM", "1", 1, "Binder");

        // Deck with NO explicit location set, named "Atraxa"
        let deck = cdb
            .create_deck(&CreateDeckInput {
                game: Some("mtg".into()),
                name: "Atraxa".into(),
                format: Some("commander".into()),
                notes: None,
                kind: Some("paper".into()),
                exact_set: Some(false),
                location: None,
            })
            .unwrap();
        cdb.upsert_deck_card(
            deck.id,
            &UpsertDeckCardInput {
                card_name: "Sol Ring".into(),
                card_id: None,
                quantity: Some(1),
                board: Some("main".into()),
            },
            &cards_db,
        )
        .unwrap();

        let (items, _) = cdb
            .list_inventory(&InventoryFilter::default(), &cards_db, false, true)
            .unwrap();
        let box_item = items.iter().find(|i| i.id == box_row.id).unwrap();
        let binder_item = items.iter().find(|i| i.id == binder_row.id).unwrap();

        assert_eq!(box_item.decks, vec!["Atraxa".to_string()]);
        assert_eq!(box_item.free_quantity, 0);
        assert!(
            binder_item.decks.is_empty(),
            "copy outside deck-named location should remain untagged/free"
        );
        assert_eq!(binder_item.free_quantity, 1);
    }

    #[test]
    fn specific_art_printing_in_deck_leaves_other_arts_free() {
        let (_dir, cdb, cards_db) = test_dbs();

        let art_a = add_copy(&cdb, &cards_db, "dsc-1", "Sol Ring", "DSC", "1", 1, "Binder");
        let art_b = add_copy(&cdb, &cards_db, "cmm-1", "Sol Ring", "CMM", "1", 1, "Binder");

        // Regular (non-exact_set, unlocated) deck pointing to the specific DSC art (`dsc-1`)
        let deck = cdb
            .create_deck(&CreateDeckInput {
                game: Some("mtg".into()),
                name: "Theme Deck".into(),
                format: Some("commander".into()),
                notes: None,
                kind: Some("paper".into()),
                exact_set: Some(false),
                location: None,
            })
            .unwrap();
        cdb.upsert_deck_card(
            deck.id,
            &UpsertDeckCardInput {
                card_name: "Sol Ring".into(),
                card_id: Some("dsc-1".into()),
                quantity: Some(1),
                board: Some("main".into()),
            },
            &cards_db,
        )
        .unwrap();

        let (items, _) = cdb
            .list_inventory(&InventoryFilter::default(), &cards_db, false, true)
            .unwrap();
        let a = items.iter().find(|i| i.id == art_a.id).unwrap();
        let b = items.iter().find(|i| i.id == art_b.id).unwrap();

        assert_eq!(a.decks, vec!["Theme Deck".to_string()]);
        assert_eq!(a.free_quantity, 0);
        assert!(
            b.decks.is_empty(),
            "other art of Sol Ring should not be tagged with the deck using DSC art"
        );
        assert_eq!(b.free_quantity, 1);
    }

    #[test]
    fn precon_multi_art_basic_lands_count_as_owned_and_tagged() {
        let (_dir, cdb, cards_db) = test_dbs();

        // Precon adds two art variants of Plains in its own location (3 + 5 = 8 total),
        // plus an unrelated Plains in the Binder.
        let art1 = add_copy(&cdb, &cards_db, "sos-272", "Plains", "SOS", "272", 3, "Lorehold Spirit");
        let art2 = add_copy(&cdb, &cards_db, "sos-273", "Plains", "SOS", "273", 5, "Lorehold Spirit");
        let binder = add_copy(&cdb, &cards_db, "fdn-1", "Plains", "FDN", "1", 2, "Binder");

        let deck = cdb
            .create_deck(&CreateDeckInput {
                game: Some("mtg".into()),
                name: "Lorehold Spirit".into(),
                format: Some("commander".into()),
                notes: None,
                kind: Some("paper".into()),
                exact_set: Some(true),
                location: Some("Lorehold Spirit".into()),
            })
            .unwrap();
        // import_deck_entries collapses both arts into one row keeping only the first card_id
        cdb.import_deck_entries(
            deck.id,
            &[
                DeckEntry {
                    name: "Plains".into(),
                    card_id: Some("sos-272".into()),
                    quantity: 3,
                    board: "main".into(),
                },
                DeckEntry {
                    name: "Plains".into(),
                    card_id: Some("sos-273".into()),
                    quantity: 5,
                    board: "main".into(),
                },
            ],
            false,
        )
        .unwrap();

        let detail = cdb.get_deck_detail(deck.id, &cards_db, false).unwrap().unwrap();
        assert_eq!(detail.deck.card_count, 8);
        assert_eq!(detail.deck.owned_count, 8);
        assert_eq!(detail.deck.missing_count, 0);

        let listed = cdb.list_decks_enriched(Some("paper"), &cards_db, None, false).unwrap();
        assert_eq!(listed[0].owned_count, 8);
        assert_eq!(listed[0].missing_count, 0);

        // Both arts inside "Lorehold Spirit" are tagged and have 0 free; Binder Plains stay free
        let (items, _) = cdb
            .list_inventory(&InventoryFilter::default(), &cards_db, false, true)
            .unwrap();
        let i1 = items.iter().find(|i| i.id == art1.id).unwrap();
        let i2 = items.iter().find(|i| i.id == art2.id).unwrap();
        let ib = items.iter().find(|i| i.id == binder.id).unwrap();
        assert_eq!(i1.decks, vec!["Lorehold Spirit".to_string()]);
        assert_eq!(i1.free_quantity, 0);
        assert_eq!(i2.decks, vec!["Lorehold Spirit".to_string()]);
        assert_eq!(i2.free_quantity, 0);
        assert!(ib.decks.is_empty());
        assert_eq!(ib.free_quantity, 2);
    }
}
