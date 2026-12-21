//! Other people's collections, imported from a file to trade with them or to buy from them, and
//! the list of cards to buy. Port of legacy `core/others.py` and `server/others_api.py`.
//!
//! Kept apart from everything the user owns: a file of its own (`users/<id>/others.db`, the
//! legacy schema, so an adopted legacy file opens as it is), tables of its own, ids of its own.
//! An id here means nothing in the collection, and no route that changes the collection takes
//! one. What leaves this file is a snapshot of a card (`OtherCard`, legacy `card_dict`): a trade
//! that receives a card (`trade_receives` in `collection.db`) and the buy list keep that snapshot,
//! so deleting an imported collection never changes either.

use crate::card_csv::{self, CsvRow};
use crate::cards_db::{search_key, CardsDb};
use crate::collection_db::parse_csv_rows;
use crate::db::DbError;
use crate::prices::{price_for_source, ShopPricesDb};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

/// The only game this server has; kept in the rows as legacy did.
pub const GAME: &str = "mtg";

fn now() -> String {
    chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

fn refused(msg: impl Into<String>) -> DbError {
    DbError::BadRequest(msg.into())
}

/// One card of someone else's collection, as the pages and the exporters know a card (legacy
/// `card_dict`), with `row` (its id in `others.db`, which is not an id of the collection) and
/// `seller` (whose). The same shape is stored as JSON in the buy list and in a trade's receives.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct OtherCard {
    pub id: Option<i64>,
    pub row: i64,
    pub game: Option<String>,
    pub card_id: Option<String>,
    pub name: String,
    pub set_name: String,
    pub set_code: String,
    pub number: String,
    pub rarity: String,
    pub type_line: String,
    pub mana_cost: String,
    pub colors: String,
    pub color_identity: String,
    pub price: f64,
    pub quantity: i64,
    pub condition: String,
    pub finish: String,
    pub timestamp: String,
    pub location: String,
    pub tags: Vec<String>,
    pub added_at: String,
    pub added_quantity: i64,
    pub batches: Vec<serde_json::Value>,
    pub seller: Option<String>,
    /// On the buy list and in a trade's receives: how many the seller has.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub most: Option<i64>,
    /// Filled when shown (from the card data), never stored.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_uri: Option<String>,
}

impl OtherCard {
    /// What makes two rows the same card: the printing, the condition and the finish.
    pub fn key(&self) -> String {
        card_key(self.card_id.as_deref(), &self.name, &self.set_name, &self.number, &self.condition, &self.finish)
    }

    pub fn csv_row(&self) -> CsvRow {
        CsvRow {
            quantity: self.quantity,
            name: self.name.clone(),
            set_code: self.set_code.clone(),
            set_name: self.set_name.clone(),
            number: self.number.clone(),
            rarity: self.rarity.clone(),
            finish: self.finish.clone(),
            condition: self.condition.clone(),
            location: String::new(),
            tags: String::new(),
            price: Some(self.price),
            card_id: self.card_id.clone().unwrap_or_default(),
            timestamp: String::new(),
        }
    }
}

/// Legacy `card_key`: `<card id or name|set|number>|<condition>|<finish>`, lower case.
pub fn card_key(card_id: Option<&str>, name: &str, set_name: &str, number: &str, condition: &str, finish: &str) -> String {
    let printing = match card_id.filter(|s| !s.is_empty()) {
        Some(id) => id.to_string(),
        None => format!("{name}|{set_name}|{number}"),
    };
    format!("{printing}|{condition}|{finish}").to_lowercase()
}

/// A card read from a file, to be kept (legacy `CARD_COLUMNS`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NewCard {
    pub card_id: Option<String>,
    pub card_name: String,
    pub set_name: String,
    pub set_code: Option<String>,
    pub card_number: String,
    pub rarity: String,
    pub type_line: String,
    pub mana_cost: String,
    pub colors: String,
    pub color_identity: String,
    pub price_usd: f64,
    pub quantity: i64,
    pub condition: String,
    pub finish: String,
}

impl NewCard {
    fn key(&self) -> String {
        card_key(self.card_id.as_deref(), &self.card_name, &self.set_name, &self.card_number, &self.condition, &self.finish)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct CollectionSummary {
    pub id: i64,
    pub name: String,
    pub format: Option<String>,
    pub file: Option<String>,
    pub imported_at: String,
    pub entries: i64,
    pub cards: i64,
    pub value: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Imported {
    pub id: i64,
    pub name: String,
    pub entries: usize,
    pub cards: i64,
    pub value: f64,
    pub replaced: bool,
}

const SORTS: [(&str, &str); 5] = [
    ("name", "card_name COLLATE NOCASE, set_name, card_number"),
    ("price", "price_usd * quantity DESC, card_name COLLATE NOCASE"),
    ("price_each", "price_usd DESC, card_name COLLATE NOCASE"),
    ("set", "set_name COLLATE NOCASE, CAST(card_number AS INTEGER), card_number"),
    ("quantity", "quantity DESC, card_name COLLATE NOCASE"),
];

/// A collection's name as kept: spaces collapsed, at most 60 characters.
pub fn clean_name(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect()
}

pub struct OthersDb {
    conn: Connection,
}

impl OthersDb {
    pub fn open(path: &Path) -> Result<Self, DbError> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;
             CREATE TABLE IF NOT EXISTS other_collections (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 game TEXT NOT NULL,
                 name TEXT NOT NULL,
                 format TEXT,
                 file TEXT,
                 imported_at TEXT NOT NULL
             );
             CREATE UNIQUE INDEX IF NOT EXISTS idx_other_collections_name ON other_collections(game, name COLLATE NOCASE);
             CREATE TABLE IF NOT EXISTS other_cards (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 collection_id INTEGER NOT NULL REFERENCES other_collections(id) ON DELETE CASCADE,
                 key TEXT NOT NULL,
                 card_id TEXT,
                 card_name TEXT NOT NULL,
                 set_name TEXT NOT NULL DEFAULT '',
                 set_code TEXT,
                 card_number TEXT NOT NULL DEFAULT '',
                 rarity TEXT, type_line TEXT, mana_cost TEXT, colors TEXT, color_identity TEXT,
                 price_usd REAL NOT NULL DEFAULT 0,
                 quantity INTEGER NOT NULL CHECK (typeof(quantity) = 'integer' AND quantity > 0),
                 condition TEXT NOT NULL DEFAULT 'Near Mint',
                 finish TEXT NOT NULL,
                 UNIQUE (collection_id, key)
             );
             CREATE INDEX IF NOT EXISTS idx_other_cards_name ON other_cards(collection_id, card_name COLLATE NOCASE);
             CREATE TABLE IF NOT EXISTS buy_list (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 game TEXT NOT NULL,
                 seller TEXT NOT NULL,
                 key TEXT NOT NULL,
                 card TEXT NOT NULL,
                 quantity INTEGER NOT NULL CHECK (typeof(quantity) = 'integer' AND quantity > 0),
                 most INTEGER NOT NULL,
                 added_at TEXT NOT NULL,
                 UNIQUE (game, seller, key)
             );",
        )?;
        Ok(Self { conn })
    }

    fn atomically<T>(&self, f: impl FnOnce() -> Result<T, DbError>) -> Result<T, DbError> {
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        match f() {
            Ok(v) => match self.conn.execute_batch("COMMIT") {
                Ok(()) => Ok(v),
                Err(e) => {
                    let _ = self.conn.execute_batch("ROLLBACK");
                    Err(DbError::Sql(e))
                }
            },
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    }

    // ---- Imported collections ----

    /// Keep a collection read from a file under a name. A name that is there already is refused,
    /// unless `replace`: then its cards are swapped for these in the same transaction. Rows of the
    /// same card are added up.
    pub fn import_collection(
        &self,
        name: &str,
        cards: Vec<NewCard>,
        format: &str,
        file: &str,
        replace: bool,
    ) -> Result<Imported, DbError> {
        let name = clean_name(name);
        if name.is_empty() {
            return Err(refused("The collection needs a name (whose it is)"));
        }
        let mut order: Vec<String> = Vec::new();
        let mut rows: HashMap<String, NewCard> = HashMap::new();
        for mut card in cards {
            if card.condition.trim().is_empty() {
                card.condition = "Near Mint".into();
            }
            let key = card.key();
            match rows.get_mut(&key) {
                Some(kept) => kept.quantity += card.quantity,
                None => {
                    order.push(key.clone());
                    rows.insert(key, card);
                }
            }
        }
        if rows.is_empty() {
            return Err(refused("No card of the file could be used"));
        }
        self.atomically(|| {
            let existing: Option<i64> = self
                .conn
                .query_row(
                    "SELECT id FROM other_collections WHERE game = ?1 AND name = ?2 COLLATE NOCASE",
                    params![GAME, name],
                    |r| r.get(0),
                )
                .optional()?;
            if existing.is_some() && !replace {
                return Err(refused(format!("There is a collection called \"{name}\" already")));
            }
            let id = match existing {
                Some(id) => {
                    self.conn.execute("DELETE FROM other_cards WHERE collection_id = ?1", params![id])?;
                    self.conn.execute(
                        "UPDATE other_collections SET format = ?1, file = ?2, imported_at = ?3 WHERE id = ?4",
                        params![format, file, now(), id],
                    )?;
                    id
                }
                None => {
                    self.conn.execute(
                        "INSERT INTO other_collections (game, name, format, file, imported_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![GAME, name, format, file, now()],
                    )?;
                    self.conn.last_insert_rowid()
                }
            };
            let mut st = self.conn.prepare(
                "INSERT INTO other_cards (collection_id, key, card_id, card_name, set_name, set_code, card_number,
                     rarity, type_line, mana_cost, colors, color_identity, price_usd, quantity, condition, finish)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            )?;
            for key in &order {
                let c = &rows[key];
                st.execute(params![
                    id, key, c.card_id, c.card_name, c.set_name, c.set_code, c.card_number, c.rarity, c.type_line,
                    c.mana_cost, c.colors, c.color_identity, c.price_usd, c.quantity, c.condition, c.finish
                ])?;
            }
            Ok((id, existing.is_some()))
        })
        .map(|(id, replaced)| Imported {
            id,
            name,
            entries: rows.len(),
            cards: rows.values().map(|c| c.quantity).sum(),
            value: (rows.values().map(|c| c.price_usd * c.quantity as f64).sum::<f64>() * 100.0).round() / 100.0,
            replaced,
        })
    }

    /// The imported collections, by name.
    pub fn collections(&self) -> Result<Vec<CollectionSummary>, DbError> {
        let mut st = self.conn.prepare(
            "SELECT c.id, c.name, c.format, c.file, c.imported_at, COUNT(k.id),
                    COALESCE(SUM(k.quantity), 0), ROUND(COALESCE(SUM(k.price_usd * k.quantity), 0), 2)
             FROM other_collections c LEFT JOIN other_cards k ON k.collection_id = c.id
             WHERE c.game = ?1 GROUP BY c.id ORDER BY c.name COLLATE NOCASE",
        )?;
        let rows = st.query_map(params![GAME], |r| {
            Ok(CollectionSummary {
                id: r.get(0)?,
                name: r.get(1)?,
                format: r.get(2)?,
                file: r.get(3)?,
                imported_at: r.get(4)?,
                entries: r.get(5)?,
                cards: r.get(6)?,
                value: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// One imported collection (its totals left at 0).
    pub fn collection(&self, id: i64) -> Result<CollectionSummary, DbError> {
        self.conn
            .query_row(
                "SELECT id, name, format, file, imported_at FROM other_collections WHERE id = ?1",
                params![id],
                |r| {
                    Ok(CollectionSummary {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        format: r.get(2)?,
                        file: r.get(3)?,
                        imported_at: r.get(4)?,
                        entries: 0,
                        cards: 0,
                        value: 0.0,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| refused("This collection is not here any more"))
    }

    /// The game an imported collection is of.
    pub fn collection_game(&self, id: i64) -> Result<String, DbError> {
        self.conn
            .query_row("SELECT game FROM other_collections WHERE id = ?1", params![id], |r| r.get(0))
            .optional()?
            .ok_or_else(|| refused("This collection is not here any more"))
    }

    /// Forget an imported collection. Trades and the buy list keep the cards they took from it.
    pub fn delete(&self, id: i64) -> Result<(), DbError> {
        self.collection(id)?;
        self.conn.execute("DELETE FROM other_collections WHERE id = ?1", params![id])?;
        Ok(())
    }

    // ---- Browsing ----

    fn card_of_row(r: &rusqlite::Row<'_>, seller: &str, game: &str) -> rusqlite::Result<OtherCard> {
        Ok(OtherCard {
            row: r.get("id")?,
            game: Some(game.to_string()),
            card_id: r.get("card_id")?,
            name: r.get("card_name")?,
            set_name: r.get("set_name")?,
            set_code: r.get::<_, Option<String>>("set_code")?.unwrap_or_default(),
            number: r.get("card_number")?,
            rarity: r.get::<_, Option<String>>("rarity")?.unwrap_or_default(),
            type_line: r.get::<_, Option<String>>("type_line")?.unwrap_or_default(),
            mana_cost: r.get::<_, Option<String>>("mana_cost")?.unwrap_or_default(),
            colors: r.get::<_, Option<String>>("colors")?.unwrap_or_default(),
            color_identity: r.get::<_, Option<String>>("color_identity")?.unwrap_or_default(),
            price: r.get::<_, Option<f64>>("price_usd")?.unwrap_or(0.0),
            quantity: r.get("quantity")?,
            condition: r.get("condition")?,
            finish: r.get("finish")?,
            seller: Some(seller.to_string()),
            ..Default::default()
        })
    }

    /// A page of a collection's cards and how many match. `query`: words that must each be in
    /// the name, set or type line, or be the set code or the rarity.
    pub fn cards(&self, id: i64, query: &str, sort: &str, offset: i64, limit: i64) -> Result<(Vec<OtherCard>, i64), DbError> {
        let collection = self.collection(id)?;
        let game = self.collection_game(id)?;
        let mut clauses = vec!["collection_id = ?".to_string()];
        let mut values: Vec<rusqlite::types::Value> = vec![id.into()];
        for word in query.to_lowercase().split_whitespace() {
            let like = format!("%{}%", escape_like(word));
            clauses.push(
                "(LOWER(card_name) LIKE ? ESCAPE '\\' OR LOWER(set_name) LIKE ? ESCAPE '\\' \
                 OR LOWER(COALESCE(set_code, '')) = ? \
                 OR LOWER(COALESCE(type_line, '')) LIKE ? ESCAPE '\\' OR LOWER(COALESCE(rarity, '')) = ?)"
                    .into(),
            );
            values.extend([like.clone().into(), like.clone().into(), word.to_string().into(), like.into(), word.to_string().into()]);
        }
        let order = SORTS.iter().find(|(k, _)| *k == sort).unwrap_or(&SORTS[0]).1;
        let filter = clauses.join(" AND ");
        let total: i64 = self.conn.query_row(
            &format!("SELECT COUNT(*) FROM other_cards WHERE {filter}"),
            rusqlite::params_from_iter(values.iter()),
            |r| r.get(0),
        )?;
        let mut page_values = values.clone();
        page_values.push(limit.clamp(1, 200).into());
        page_values.push(offset.max(0).into());
        let mut st = self
            .conn
            .prepare(&format!("SELECT * FROM other_cards WHERE {filter} ORDER BY {order} LIMIT ? OFFSET ?"))?;
        let cards = st
            .query_map(rusqlite::params_from_iter(page_values.iter()), |r| Self::card_of_row(r, &collection.name, &game))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok((cards, total))
    }

    /// One card of a collection; the row must be that collection's.
    pub fn card(&self, id: i64, row: i64) -> Result<OtherCard, DbError> {
        let collection = self.collection(id)?;
        let game = self.collection_game(id)?;
        self.conn
            .query_row(
                "SELECT * FROM other_cards WHERE id = ?1 AND collection_id = ?2",
                params![row, id],
                |r| Self::card_of_row(r, &collection.name, &game),
            )
            .optional()?
            .ok_or_else(|| refused("This card is not in the collection any more"))
    }

    /// The cards the page chose: `(row, copies)` pairs, rows of that collection only.
    pub fn chosen(&self, id: i64, items: &[(i64, i64)]) -> Result<Vec<(OtherCard, i64)>, DbError> {
        if items.is_empty() {
            return Err(refused("No card chosen"));
        }
        items
            .iter()
            .map(|&(row, copies)| Ok((self.card(id, row)?, copies.max(1))))
            .collect()
    }

    // ---- The buy list ----

    /// Put cards of an imported collection on the buy list: the copies add to what the list holds
    /// of that card from that seller, never above what the seller has. Returns (seller, cards).
    pub fn buy(&self, id: i64, items: &[(i64, i64)]) -> Result<(String, usize), DbError> {
        self.atomically(|| {
            let collection = self.collection(id)?;
            let game = self.collection_game(id)?;
            let chosen = self.chosen(id, items)?;
            for (card, copies) in &chosen {
                self.conn.execute(
                    "INSERT INTO buy_list (game, seller, key, card, quantity, most, added_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                     ON CONFLICT(game, seller, key) DO UPDATE SET
                         quantity = MIN(quantity + excluded.quantity, excluded.most), most = excluded.most",
                    params![
                        game,
                        collection.name,
                        card.key(),
                        serde_json::to_string(card).unwrap_or_default(),
                        (*copies).min(card.quantity),
                        card.quantity,
                        now()
                    ],
                )?;
            }
            Ok((collection.name, chosen.len()))
        })
    }

    /// The buy list's cards (with `row`, `seller`, `quantity`, `most`), by seller then name.
    pub fn buy_list(&self) -> Result<Vec<OtherCard>, DbError> {
        let mut st = self
            .conn
            .prepare("SELECT id, seller, card, quantity, most FROM buy_list WHERE game = ?1 ORDER BY seller COLLATE NOCASE, id")?;
        let rows = st.query_map(params![GAME], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?, r.get::<_, i64>(4)?))
        })?;
        let mut cards: Vec<OtherCard> = Vec::new();
        for row in rows {
            let (id, seller, json, quantity, most) = row?;
            let mut card: OtherCard = serde_json::from_str(&json).unwrap_or_default();
            card.row = id;
            card.seller = Some(seller);
            card.quantity = quantity;
            card.most = Some(most);
            cards.push(card);
        }
        cards.sort_by(|a, b| {
            let key = |c: &OtherCard| {
                (c.seller.clone().unwrap_or_default().to_lowercase(), c.name.to_lowercase(), c.set_name.clone(), c.number.clone())
            };
            key(a).cmp(&key(b))
        });
        Ok(cards)
    }

    /// How many of one buy-list card; 0 takes it off.
    pub fn set_buy_quantity(&self, row: i64, quantity: i64) -> Result<(), DbError> {
        self.atomically(|| {
            let found: Option<(String, i64)> = self
                .conn
                .query_row("SELECT seller, most FROM buy_list WHERE id = ?1", params![row], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            let Some((seller, most)) = found else {
                return Err(refused("This card is not on the buy list any more"));
            };
            if quantity <= 0 {
                self.conn.execute("DELETE FROM buy_list WHERE id = ?1", params![row])?;
            } else if quantity > most {
                return Err(refused(format!("{seller} has only {most} of it")));
            } else {
                self.conn.execute("UPDATE buy_list SET quantity = ?1 WHERE id = ?2", params![quantity, row])?;
            }
            Ok(())
        })
    }

    /// Empty the buy list, or only one seller's part of it. Returns the entries removed.
    pub fn clear_buy_list(&self, seller: Option<&str>) -> Result<usize, DbError> {
        Ok(match seller.filter(|s| !s.is_empty()) {
            Some(s) => self
                .conn
                .execute("DELETE FROM buy_list WHERE game = ?1 AND seller = ?2 COLLATE NOCASE", params![GAME, s])?,
            None => self.conn.execute("DELETE FROM buy_list WHERE game = ?1", params![GAME])?,
        })
    }
}

fn escape_like(s: &str) -> String {
    s.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

/// Card images for cards shown (not stored).
pub fn fill_images(cards: &mut [OtherCard], cards_db: &CardsDb) {
    let ids: Vec<String> = cards.iter().filter_map(|c| c.card_id.clone()).collect();
    let found = cards_db.lookup_many(&ids);
    for c in cards {
        if let Some(info) = c.card_id.as_ref().and_then(|id| found.get(id)) {
            if !info.image_uri.is_empty() {
                c.image_uri = Some(info.image_uri.clone());
            }
        }
    }
}

// ---- Reading a collection file ----

/// What a file held: its format, the cards, what could not be used, and how many rows were left
/// out (cards not found, rows without a name, rows that cannot be read).
#[derive(Debug, Clone)]
pub struct ReadFile {
    pub format: &'static str,
    pub cards: Vec<NewCard>,
    pub left_out: Vec<String>,
    pub rejected: usize,
}

/// Moxfield's condition names (and the short forms its import takes; ManaBox's with `_`) ->
/// the conditions this server uses.
fn condition_of(written: &str) -> &'static str {
    match written.trim().to_lowercase().replace('_', " ").as_str() {
        "lightly played" | "lp" | "good (lightly played)" | "excellent" => "Lightly Played",
        "moderately played" | "mp" | "good" => "Moderately Played",
        "heavily played" | "hp" | "played" => "Heavily Played",
        "damaged" | "dmg" | "poor" => "Damaged",
        _ => "Near Mint",
    }
}

struct Columns {
    format: &'static str,
    count: &'static str,
    name: &'static str,
    set: &'static str,
    number: &'static str,
    /// `foil`: a Foil column (empty / normal / foil / etched); `finish`: a Finish column.
    foil: &'static str,
    finish: &'static str,
    /// This app's own files: the condition as written, and a row whose card is not in the card
    /// data is kept as the file says.
    own: bool,
}

fn detect(columns: &[String]) -> Option<Columns> {
    let has = |names: &[&str]| names.iter().all(|n| columns.iter().any(|c| c == n));
    // This app's files first: the newer export has the columns ManaBox is told by
    if has(&["card name", "set"]) {
        return Some(Columns { format: "Card Scanner", count: "quantity", name: "card name", set: "set code", number: "card number", foil: "foil", finish: "finish", own: true });
    }
    if has(&["quantity", "name", "set code", "set name", "collector number", "finish"]) {
        return Some(Columns { format: "Card Scanner", count: "quantity", name: "name", set: "set code", number: "collector number", foil: "", finish: "finish", own: true });
    }
    if has(&["count", "name", "edition"]) {
        return Some(Columns { format: "Moxfield", count: "count", name: "name", set: "edition", number: "collector number", foil: "foil", finish: "", own: false });
    }
    if has(&["name", "set code", "collector number", "quantity"]) && (has(&["scryfall id"]) || has(&["foil"])) {
        return Some(Columns { format: "ManaBox", count: "quantity", name: "name", set: "set code", number: "collector number", foil: "foil", finish: "", own: false });
    }
    if has(&["quantity", "name", "edition code", "collector number"]) {
        return Some(Columns { format: "Archidekt", count: "quantity", name: "name", set: "edition code", number: "collector number", foil: "", finish: "finish", own: false });
    }
    None
}

/// The finish a row says, or `None` for one this server doesn't have.
fn finish_of(row: &HashMap<&str, &str>, cols: &Columns) -> Option<&'static str> {
    if !cols.finish.is_empty() {
        if let Some(f) = row.get(cols.finish).map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()) {
            return match f.as_str() {
                "regular" | "normal" | "nonfoil" => Some("regular"),
                "foil" | "surge" => Some("foil"),
                "etched" => Some("etched"),
                _ => None,
            };
        }
    }
    let foil = if cols.foil.is_empty() { String::new() } else { row.get(cols.foil).map(|s| s.trim().to_lowercase()).unwrap_or_default() };
    Some(match foil.as_str() {
        "" | "normal" | "nonfoil" | "false" | "no" | "0" => "regular",
        "etched" => "etched",
        _ => "foil",
    })
}

/// What finding a file's cards needs from the card data, read once per file: the card data has
/// no index on set, number or name, so a lookup per row scanned the whole table (6,400 rows took
/// five minutes). One pass over the light columns, then the cards found fetched by id.
struct Catalog {
    /// id -> the front face's search key (the name guard)
    front_of: HashMap<String, String>,
    /// (set, number), both lower case -> id
    by_set_number: HashMap<(String, String), String>,
    /// the full name's or the front face's search key -> (released, id), the newest printing
    by_name: HashMap<String, (String, String)>,
}

fn front_key(name: &str) -> String {
    search_key(name.split(" // ").next().unwrap_or(name))
}

impl Catalog {
    fn read(cards_db: &CardsDb) -> Catalog {
        let mut cat = Catalog { front_of: HashMap::new(), by_set_number: HashMap::new(), by_name: HashMap::new() };
        let Ok(conn) = Connection::open_with_flags(
            cards_db.path(),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        ) else {
            return cat;
        };
        let Ok(mut st) = conn.prepare(
            "SELECT id, name, LOWER(COALESCE(set_code,'')), LOWER(COALESCE(collector_number,'')), COALESCE(released_at,'') FROM cards",
        ) else {
            return cat;
        };
        let Ok(rows) = st.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?))
        }) else {
            return cat;
        };
        for (id, name, set, number, released) in rows.flatten() {
            let front = front_key(&name);
            for key in [search_key(&name), front.clone()] {
                let newer = cat.by_name.get(&key).is_none_or(|(r, _)| released > *r);
                if newer {
                    cat.by_name.insert(key, (released.clone(), id.clone()));
                }
            }
            cat.by_set_number.entry((set, number)).or_insert_with(|| id.clone());
            cat.front_of.insert(id, front);
        }
        cat
    }

    /// The card a row names: by the file's Scryfall id, then by set code + collector number as
    /// written, then written another way ("007" for 7), then by the name - each taken only when
    /// it is the card the row names (legacy `_collection_rows`).
    fn find(&self, name: &str, id: &str, set: &str, number: &str) -> Option<String> {
        let wanted = front_key(name);
        let same = |id: &str| self.front_of.get(id).is_some_and(|f| *f == wanted);
        if !id.is_empty() && same(id) {
            return Some(id.to_string());
        }
        if !set.is_empty() && !number.is_empty() {
            let set = set.to_lowercase();
            let number = number.to_lowercase();
            let stripped = number.trim_start_matches('0');
            let stripped = if stripped.is_empty() { "0" } else { stripped };
            for n in [number.as_str(), stripped] {
                if let Some(found) = self.by_set_number.get(&(set.clone(), n.to_string())).filter(|f| same(f)) {
                    return Some(found.clone());
                }
            }
        }
        [search_key(name), wanted.clone()]
            .iter()
            .find_map(|k| self.by_name.get(k))
            .map(|(_, id)| id.clone())
            .filter(|id| same(id))
    }
}

/// A row of the file, read; its card still to be found.
struct Row {
    name: String,
    id: String,
    set: String,
    number: String,
    quantity: i64,
    condition: String,
    finish: &'static str,
    /// This app's own row: kept as written when its card isn't in the card data.
    written: Option<NewCard>,
}

/// Read a collection file of any program this server knows: its own export (both the legacy
/// "Card Scanner" columns and this server's), Moxfield, ManaBox or Archidekt. Nothing is written.
pub fn read_collection_file(
    content: &str,
    cards_db: &CardsDb,
    shops: &ShopPricesDb,
    price_source: &str,
) -> Result<ReadFile, DbError> {
    let rows = parse_csv_rows(content.trim_start_matches('\u{feff}'));
    let header: Vec<String> = rows
        .first()
        .map(|h| h.iter().map(|c| c.trim().to_lowercase()).collect())
        .unwrap_or_default();
    let Some(cols) = detect(&header) else {
        return Err(refused(
            "The columns of this file are not those of a Moxfield, ManaBox, Archidekt or Card Scanner CSV",
        ));
    };
    let mut unnamed = 0usize;
    let mut unreadable = 0usize;
    let mut read: Vec<Row> = Vec::new();
    for raw in rows.iter().skip(1) {
        let row: HashMap<&str, &str> = header.iter().map(String::as_str).zip(raw.iter().map(String::as_str)).collect();
        let get = |c: &str| row.get(c).map(|s| s.trim()).unwrap_or("");
        let name = get(cols.name);
        if name.is_empty() {
            if raw.iter().any(|v| !v.trim().is_empty()) {
                unnamed += 1;
            }
            continue;
        }
        let Some(finish) = finish_of(&row, &cols) else {
            unreadable += 1;
            continue;
        };
        let quantity = get(cols.count).parse::<f64>().ok().map(|q| q as i64).filter(|q| *q > 0).unwrap_or(1);
        let id = if row.contains_key("scryfall id") { get("scryfall id") } else { get("card id") };
        let condition = if cols.own {
            let c = get("condition");
            if c.is_empty() { "Near Mint".to_string() } else { c.to_string() }
        } else {
            condition_of(get("condition")).to_string()
        };
        let set_name = if get("set").is_empty() { get("set name") } else { get("set") };
        let written = (cols.own && !set_name.is_empty()).then(|| {
            let price_text = [get("price (usd)"), get("price (eur)"), get("price usd")]
                .into_iter()
                .find(|s| !s.is_empty())
                .unwrap_or("0");
            NewCard {
                card_id: Some(id.to_string()).filter(|s| !s.is_empty()),
                card_name: name.to_string(),
                set_name: set_name.to_string(),
                set_code: Some(get(cols.set).to_string()).filter(|s| !s.is_empty()),
                card_number: get(cols.number).to_string(),
                rarity: get("rarity").to_string(),
                type_line: get("type").to_string(),
                mana_cost: get("mana cost").to_string(),
                colors: get("colors").to_string(),
                color_identity: get("color identity").to_string(),
                price_usd: price_text.replace(['$', '€', ','], "").trim().parse::<f64>().unwrap_or(0.0),
                quantity,
                condition: condition.clone(),
                finish: finish.to_string(),
            }
        });
        read.push(Row {
            name: name.to_string(),
            id: id.to_string(),
            set: get(cols.set).to_string(),
            number: get(cols.number).to_string(),
            quantity,
            condition,
            finish,
            written,
        });
    }

    let catalog = Catalog::read(cards_db);
    let found: Vec<Option<String>> = read.iter().map(|r| catalog.find(&r.name, &r.id, &r.set, &r.number)).collect();
    drop(catalog);
    let ids: Vec<String> = found.iter().flatten().cloned().collect();
    let cards = cards_db.lookup_many(&ids);
    let shop_rows = shops.lookup_many(&ids);

    let mut out = ReadFile { format: cols.format, cards: Vec::new(), left_out: Vec::new(), rejected: 0 };
    for (row, id) in read.into_iter().zip(found) {
        match id.and_then(|id| cards.get(&id)) {
            Some(card) => out.cards.push(NewCard {
                card_id: Some(card.id.clone()),
                card_name: card.name.clone(),
                set_name: card.set_name.clone(),
                set_code: Some(card.set_code.clone()),
                card_number: card.collector_number.clone(),
                rarity: card.rarity.clone(),
                type_line: card.type_line.clone(),
                mana_cost: card.mana_cost.clone(),
                colors: card.colors.clone(),
                color_identity: card.color_identity.clone(),
                // The price as the collection shows it (the price source chosen)
                price_usd: price_for_source(card, shop_rows.get(&card.id), price_source, row.finish).unwrap_or(0.0),
                quantity: row.quantity,
                condition: row.condition,
                finish: row.finish.to_string(),
            }),
            None => match row.written {
                Some(written) => out.cards.push(written),
                None => out.left_out.push(row.name),
            },
        }
    }
    let not_found = out.left_out.len();
    if unnamed > 0 {
        out.left_out.push(format!("{unnamed} row(s) without a card name"));
    }
    if unreadable > 0 {
        out.left_out.push(format!("{unreadable} row(s) with a finish this server doesn't have"));
    }
    out.rejected = not_found + unnamed + unreadable;
    Ok(out)
}

/// The buy list (or one seller's part) as a file.
pub fn buy_list_file(cards: &[OtherCard], format: &str) -> String {
    card_csv::write(format, &cards.iter().map(OtherCard::csv_row).collect::<Vec<_>>())
}
