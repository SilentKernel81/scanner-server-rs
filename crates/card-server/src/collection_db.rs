use crate::cards_db::CardsDb;
use crate::db::DbError;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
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
    pub price_usd: Option<f64>,
    pub quantity: i64,
    pub condition: String,
    pub finish: String,
    pub timestamp: String,
    pub location: String,
    pub tags: String,
    pub image_uri: Option<String>,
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
    pub quantity: Option<i64>,
    pub condition: Option<String>,
    pub finish: Option<String>,
    pub location: Option<String>,
    pub tags: Option<String>,
    pub price_usd: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeckSummary {
    pub id: i64,
    pub game: String,
    pub name: String,
    pub format: String,
    pub notes: String,
    pub cover: String,
    pub kind: String,
    pub exact_set: bool,
    pub card_count: i64,
    pub commanders: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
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
    pub image_uri: Option<String>,
    pub mana_cost: Option<String>,
    pub type_line: Option<String>,
    pub price_usd: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeckDetail {
    pub deck: DeckSummary,
    pub cards: Vec<DeckCardItem>,
    pub total_value: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateDeckInput {
    pub game: Option<String>,
    pub name: String,
    pub format: Option<String>,
    pub notes: Option<String>,
    pub kind: Option<String>,
    pub exact_set: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateDeckInput {
    pub name: Option<String>,
    pub format: Option<String>,
    pub notes: Option<String>,
    pub cover: Option<String>,
    pub exact_set: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpsertDeckCardInput {
    pub card_name: String,
    pub card_id: Option<String>,
    pub quantity: Option<i64>,
    pub board: Option<String>,
}

fn now_iso() -> String {
    chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

pub struct CollectionDb {
    conn: Connection,
}

impl CollectionDb {
    pub fn open(path: &Path) -> Result<Self, DbError> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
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
                exact_set INTEGER NOT NULL DEFAULT 0 CHECK (exact_set IN (0, 1))
            );

            CREATE TABLE IF NOT EXISTS deck_cards (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                deck_id INTEGER NOT NULL REFERENCES decks(id) ON DELETE CASCADE,
                card_name TEXT NOT NULL,
                card_id TEXT,
                quantity INTEGER NOT NULL DEFAULT 1 CHECK (typeof(quantity) = 'integer' AND quantity > 0),
                board TEXT NOT NULL DEFAULT 'main' CHECK (board IN ('commander', 'main', 'side')),
                UNIQUE(deck_id, card_name, board)
            );",
        )?;
        Ok(())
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
                    self.conn.execute(
                        &format!(
                            "INSERT OR IGNORE INTO main.decks
                                (id, game, name, format, notes, created_at, updated_at, cover, kind, arena_id, exact_set)
                             SELECT id, game, name, format, COALESCE(notes,''), created_at, updated_at,
                                    {sel_cover}, {sel_kind}, {sel_arena}, {sel_exact}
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

        let lim = filter.limit.clamp(1, 500) as i64;
        let off = filter.offset as i64;
        let mut page_vals = vals;
        page_vals.push(lim.into());
        page_vals.push(off.into());

        let sql = format!(
            "SELECT id, game, card_id, card_name, set_name, set_code, card_number, rarity,
                    type_line, mana_cost, colors, color_identity, price_usd, quantity,
                    condition, finish, timestamp, location, tags
             FROM inventory {where_sql}
             ORDER BY timestamp DESC, id DESC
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
                    price_usd: r.get(12)?,
                    quantity: r.get(13)?,
                    condition: r.get(14)?,
                    finish: r.get(15)?,
                    timestamp: r.get(16)?,
                    location: r.get(17)?,
                    tags: r.get(18)?,
                    image_uri: None,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        // Enrich with live image_uri & catalog price from shared cards_database.db
        let ids: Vec<String> = items.iter().filter_map(|i| i.card_id.clone()).collect();
        let catalog = cards_db.lookup_many(&ids);
        for item in &mut items {
            if let Some(card) = item.card_id.as_ref().and_then(|id| catalog.get(id)) {
                if !card.image_uri.is_empty() {
                    item.image_uri = Some(card.image_uri.clone());
                }
                if include_prices {
                    if let Some(p) = CardsDb::price_for_finish(card, &item.finish) {
                        item.price_usd = Some(p);
                    }
                }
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
                        condition, finish, timestamp, location, tags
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
                        price_usd: r.get(12)?,
                        quantity: r.get(13)?,
                        condition: r.get(14)?,
                        finish: r.get(15)?,
                        timestamp: r.get(16)?,
                        location: r.get(17)?,
                        tags: r.get(18)?,
                        image_uri: None,
                    })
                },
            )
            .optional()?;
        Ok(item.map(|mut i| {
            if let Some(card) = i.card_id.as_deref().and_then(|cid| cards_db.get_by_id(cid)) {
                if !card.image_uri.is_empty() {
                    i.image_uri = Some(card.image_uri);
                }
            }
            i
        }))
    }

    pub fn update_inventory(
        &self,
        id: i64,
        input: &UpdateInventoryInput,
        cards_db: &CardsDb,
    ) -> Result<InventoryItem, DbError> {
        let Some(cur) = self.get_inventory_item(id, cards_db)? else {
            return Err(DbError::NotFound);
        };
        let qty = input.quantity.unwrap_or(cur.quantity);
        if qty <= 0 {
            return Err(DbError::BadRequest("quantity must be positive".into()));
        }
        let cond = input.condition.as_deref().unwrap_or(&cur.condition).trim();
        let finish = input
            .finish
            .as_deref()
            .unwrap_or(&cur.finish)
            .trim()
            .to_ascii_lowercase();
        let loc = input.location.as_deref().unwrap_or(&cur.location).trim();
        let tags = input.tags.as_deref().unwrap_or(&cur.tags).trim();
        let price = input.price_usd.or(cur.price_usd);

        let res = self.conn.execute(
            "UPDATE inventory
             SET quantity = ?1, condition = ?2, finish = ?3, location = ?4, tags = ?5, price_usd = ?6
             WHERE id = ?7",
            params![qty, cond, finish, loc, tags, price, id],
        );
        match res {
            Ok(_) => self.get_inventory_item(id, cards_db)?.ok_or(DbError::NotFound),
            Err(rusqlite::Error::SqliteFailure(err, _))
                if err.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                Err(DbError::Conflict(
                    "another entry with the same card, condition, finish, and location already exists".into(),
                ))
            }
            Err(e) => Err(DbError::Sql(e)),
        }
    }

    pub fn delete_inventory(&self, id: i64) -> Result<(), DbError> {
        let changed = self
            .conn
            .execute("DELETE FROM inventory WHERE id = ?1", params![id])?;
        if changed == 0 {
            return Err(DbError::NotFound);
        }
        Ok(())
    }

    // ---- Decks ----

    pub fn list_decks(&self, kind_filter: Option<&str>) -> Result<Vec<DeckSummary>, DbError> {
        let sql = if kind_filter.is_some() {
            "SELECT d.id, d.game, d.name, d.format, d.notes, d.cover, d.kind, d.exact_set,
                    COALESCE((SELECT SUM(quantity) FROM deck_cards dc WHERE dc.deck_id = d.id), 0),
                    d.created_at, d.updated_at
             FROM decks d
             WHERE d.kind = ?1
             ORDER BY d.updated_at DESC, d.id DESC"
        } else {
            "SELECT d.id, d.game, d.name, d.format, d.notes, d.cover, d.kind, d.exact_set,
                    COALESCE((SELECT SUM(quantity) FROM deck_cards dc WHERE dc.deck_id = d.id), 0),
                    d.created_at, d.updated_at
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
                kind: r.get(6)?,
                exact_set: r.get::<_, i64>(7)? != 0,
                card_count: r.get(8)?,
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
        let now = now_iso();
        self.conn.execute(
            "INSERT INTO decks (game, name, format, notes, created_at, updated_at, cover, kind, arena_id, exact_set)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5, '', ?6, '', ?7)",
            params![game, name, format, notes, now, kind, exact_set],
        )?;
        let id = self.conn.last_insert_rowid();
        self.get_deck_summary(id)?.ok_or(DbError::NotFound)
    }

    fn get_deck_summary(&self, deck_id: i64) -> Result<Option<DeckSummary>, DbError> {
        let mut deck = self
            .conn
            .query_row(
                "SELECT d.id, d.game, d.name, d.format, d.notes, d.cover, d.kind, d.exact_set,
                        COALESCE((SELECT SUM(quantity) FROM deck_cards dc WHERE dc.deck_id = d.id), 0),
                        d.created_at, d.updated_at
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
                        kind: r.get(6)?,
                        exact_set: r.get::<_, i64>(7)? != 0,
                        card_count: r.get(8)?,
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
        let Some(deck) = self.get_deck_summary(deck_id)? else {
            return Ok(None);
        };

        // Owned counts per lowercase card name from this user's own inventory
        let owned_by_name: HashMap<String, i64> = {
            let mut st = self.conn.prepare(
                "SELECT LOWER(card_name), SUM(quantity) FROM inventory WHERE game = ?1 GROUP BY LOWER(card_name)",
            )?;
            let rows = st.query_map(params![&deck.game], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })?;
            rows.flatten().collect()
        };

        let mut stmt = self.conn.prepare(
            "SELECT id, deck_id, card_name, card_id, quantity, board
             FROM deck_cards
             WHERE deck_id = ?1
             ORDER BY CASE board WHEN 'commander' THEN 0 WHEN 'main' THEN 1 ELSE 2 END, card_name ASC",
        )?;
        let mut cards: Vec<DeckCardItem> = stmt
            .query_map(params![deck_id], |r| {
                let cname: String = r.get(2)?;
                let owned = owned_by_name
                    .get(&cname.to_ascii_lowercase())
                    .copied()
                    .unwrap_or(0);
                Ok(DeckCardItem {
                    id: r.get(0)?,
                    deck_id: r.get(1)?,
                    card_name: cname,
                    card_id: r.get(3)?,
                    quantity: r.get(4)?,
                    board: r.get(5)?,
                    owned_quantity: owned,
                    image_uri: None,
                    mana_cost: None,
                    type_line: None,
                    price_usd: None,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let ids: Vec<String> = cards.iter().filter_map(|c| c.card_id.clone()).collect();
        let catalog = cards_db.lookup_many(&ids);
        let mut total_val = 0.0f64;
        for c in &mut cards {
            if let Some(info) = c.card_id.as_ref().and_then(|id| catalog.get(id)) {
                if !info.image_uri.is_empty() {
                    c.image_uri = Some(info.image_uri.clone());
                }
                if !info.mana_cost.is_empty() {
                    c.mana_cost = Some(info.mana_cost.clone());
                }
                if !info.type_line.is_empty() {
                    c.type_line = Some(info.type_line.clone());
                }
                if include_prices {
                    c.price_usd = info.price_usd;
                    if let Some(p) = info.price_usd {
                        total_val += p * c.quantity as f64;
                    }
                }
            }
        }

        Ok(Some(DeckDetail {
            deck,
            cards,
            total_value: include_prices.then(|| (total_val * 100.0).round() / 100.0),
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
        let now = now_iso();
        self.conn.execute(
            "UPDATE decks SET name=?1, format=?2, notes=?3, cover=?4, exact_set=?5, updated_at=?6 WHERE id=?7",
            params![name, format, notes, cover, exact_set, now, deck_id],
        )?;
        self.get_deck_summary(deck_id)?.ok_or(DbError::NotFound)
    }

    pub fn delete_deck(&self, deck_id: i64) -> Result<(), DbError> {
        let changed = self
            .conn
            .execute("DELETE FROM decks WHERE id = ?1", params![deck_id])?;
        if changed == 0 {
            return Err(DbError::NotFound);
        }
        Ok(())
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
}
