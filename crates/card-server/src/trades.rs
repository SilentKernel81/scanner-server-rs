//! Trades, Spare-Card Finder, Import/Scan Batches, and Collection Repricing.
//! Faithful port of `core/trades.py`, `inventory_batches`, and `trades_api.py`.

use crate::cards_db::CardsDb;
use crate::collection_db::CollectionDb;
use crate::db::DbError;
use crate::others::OtherCard;
use crate::prices::{price_for_source, ShopPricesDb};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TradeCardEntry {
    pub id: i64,
    pub inventory_id: Option<i64>,
    pub card_id: Option<String>,
    pub card_name: String,
    pub set_code: String,
    pub set_name: String,
    pub card_number: String,
    pub condition: String,
    pub finish: String,
    pub location: String,
    pub quantity: i64,
    pub available_quantity: i64,
    pub price_usd: Option<f64>,
    pub image_uri: Option<String>,
    /// An open trade's card: the scans of its entry (files in the user's captures), newest first.
    #[serde(default)]
    pub captures: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TradeDetail {
    pub id: i64,
    pub game: String,
    pub name: String,
    pub status: String,
    pub created_at: String,
    pub closed_at: Option<String>,
    pub cards: Vec<TradeCardEntry>,
    pub total_copies: i64,
    pub total_value: f64,
    /// What it receives: cards of someone else's collection, as they were put in (a record only:
    /// confirming adds nothing to the collection).
    pub receives: Vec<OtherCard>,
    pub receive_copies: i64,
    pub receive_value: f64,
    pub fingerprint: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct BatchInfo {
    pub batch: String,
    pub added_at: String,
    pub entry_count: i64,
    pub total_copies: i64,
    pub sample_card: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SpareCardItem {
    pub inventory_id: i64,
    pub card_id: Option<String>,
    pub card_name: String,
    pub set_code: String,
    pub set_name: String,
    pub card_number: String,
    pub rarity: String,
    pub condition: String,
    pub finish: String,
    pub location: String,
    pub tags: String,
    pub total_quantity: i64,
    pub deck_used: i64,
    pub trade_held: i64,
    pub free_quantity: i64,
    pub spare_quantity: i64,
    pub price_usd: Option<f64>,
    pub total_value: f64,
    pub buylist_usd: Option<f64>,
    pub image_uri: Option<String>,
}

/// What a trade holds, as one string: a confirm sends the one its dialog was shown with. Both
/// sides count: a card received swapped for another changes it as a card given does.
fn trade_fingerprint(trade_id: i64, cards: &[TradeCardEntry], receives: &[(i64, String, String, i64)]) -> String {
    let mut h = Sha256::new();
    h.update(trade_id.to_string().as_bytes());
    let mut sorted: Vec<(Option<i64>, &str, i64)> = cards
        .iter()
        .map(|c| (c.inventory_id, c.card_name.as_str(), c.quantity))
        .collect();
    sorted.sort();
    for (iid, name, qty) in sorted {
        h.update(format!("|{:?}:{}:{}", iid, name, qty).as_bytes());
    }
    for (row, source, key, qty) in receives {
        h.update(format!("|r{row}:{source}:{key}:{qty}").as_bytes());
    }
    hex::encode(h.finalize())[..16].to_string()
}

/// A trade's name as kept: 1 to 80 characters.
fn trade_name(name: &str) -> Result<String, DbError> {
    let clean = name.trim();
    if clean.is_empty() || clean.chars().count() > 80 {
        return Err(DbError::BadRequest("Trade name must be 1 to 80 characters".into()));
    }
    Ok(clean.to_string())
}

fn now_iso() -> String {
    chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

impl CollectionDb {
    /// Total copies of `inventory_id` currently held by all open trades.
    pub fn open_trade_held_qty(&self, inventory_id: i64) -> i64 {
        self.conn()
            .query_row(
                "SELECT COALESCE(SUM(tc.quantity), 0)
                 FROM trade_cards tc
                 JOIN trades t ON t.id = tc.trade_id
                 WHERE t.status = 'open' AND tc.inventory_id = ?1",
                params![inventory_id],
                |r| r.get(0),
            )
            .unwrap_or(0)
    }

    /// Map `inventory_id -> (held_qty, Vec<open_trade_name>)` for annotating Collection rows.
    pub fn open_trade_holds(&self) -> HashMap<i64, (i64, Vec<String>)> {
        let mut map: HashMap<i64, (i64, Vec<String>)> = HashMap::new();
        if let Ok(mut st) = self.conn().prepare(
            "SELECT tc.inventory_id, tc.quantity, t.name
             FROM trade_cards tc
             JOIN trades t ON t.id = tc.trade_id
             WHERE t.status = 'open' AND tc.inventory_id IS NOT NULL
             ORDER BY t.name ASC",
        ) {
            if let Ok(rows) = st.query_map([], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?))
            }) {
                for (iid, qty, name) in rows.flatten() {
                    let e = map.entry(iid).or_insert_with(|| (0, Vec::new()));
                    e.0 += qty;
                    if !e.1.contains(&name) {
                        e.1.push(name);
                    }
                }
            }
        }
        map
    }

    /// Map `inventory_id -> Vec<batch_id>` for batch filtering in Collection.
    pub fn batches_by_inventory(&self) -> HashMap<i64, Vec<String>> {
        let mut map: HashMap<i64, Vec<String>> = HashMap::new();
        if let Ok(mut st) = self.conn().prepare(
            "SELECT inventory_id, batch FROM inventory_batches ORDER BY added_at DESC",
        ) {
            if let Ok(rows) =
                st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            {
                for (iid, b) in rows.flatten() {
                    let e = map.entry(iid).or_default();
                    if !e.contains(&b) {
                        e.push(b);
                    }
                }
            }
        }
        map
    }

    /// Record a batch contribution for `inventory_id`.
    pub fn record_batch(&self, batch: &str, inventory_id: i64, qty: i64) {
        if batch.is_empty() || qty <= 0 {
            return;
        }
        let now = now_iso();
        let _ = self.conn().execute(
            "INSERT INTO inventory_batches (batch, inventory_id, added_at, quantity)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(batch, inventory_id) DO UPDATE SET quantity = quantity + excluded.quantity, added_at = excluded.added_at",
            params![batch, inventory_id, now, qty],
        );
    }

    pub fn list_batches(&self) -> Vec<BatchInfo> {
        let Ok(mut st) = self.conn().prepare(
            "SELECT ib.batch, MAX(ib.added_at), COUNT(*), SUM(ib.quantity),
                    COALESCE(MIN(i.card_name), '')
             FROM inventory_batches ib
             JOIN inventory i ON i.id = ib.inventory_id
             GROUP BY ib.batch
             ORDER BY MAX(ib.added_at) DESC
             LIMIT 100",
        ) else {
            return Vec::new();
        };
        st.query_map([], |r| {
            Ok(BatchInfo {
                batch: r.get(0)?,
                added_at: r.get(1)?,
                entry_count: r.get(2)?,
                total_copies: r.get(3)?,
                sample_card: r.get(4)?,
            })
        })
        .ok()
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
    }

    /// Undo an entire scan/import batch by subtracting its added copies from `inventory`
    /// (refusing if any affected entry is held by an open trade beyond its remaining copies).
    /// Remove a batch of added cards, all of them or none.
    pub fn remove_batch(&self, batch: &str) -> Result<(usize, i64), DbError> {
        self.atomically(|| self.remove_batch_inner(batch))
    }

    pub(crate) fn remove_batch_inner(&self, batch: &str) -> Result<(usize, i64), DbError> {
        let rows: Vec<(i64, i64)> = {
            let mut st = self.conn().prepare(
                "SELECT inventory_id, quantity FROM inventory_batches WHERE batch = ?1",
            )?;
            let mapped = st.query_map(params![batch], |r| Ok((r.get(0)?, r.get(1)?)))?;
            mapped.flatten().collect()
        };
        if rows.is_empty() {
            return Err(DbError::NotFound);
        }
        // Pre-check trade holds so removal is all-or-nothing
        for &(iid, bqty) in &rows {
            let cur_qty: i64 = self
                .conn()
                .query_row("SELECT quantity FROM inventory WHERE id = ?1", params![iid], |r| r.get(0))
                .optional()?
                .unwrap_or(0);
            let held = self.open_trade_held_qty(iid);
            let after = (cur_qty - bqty).max(0);
            if after < held {
                return Err(DbError::Conflict(
                    "Cannot remove batch: one or more cards are set aside in an open trade".into(),
                ));
            }
        }
        let mut entries_affected = 0usize;
        let mut copies_removed = 0i64;
        for (iid, bqty) in rows {
            let cur_qty: Option<i64> = self
                .conn()
                .query_row("SELECT quantity FROM inventory WHERE id = ?1", params![iid], |r| r.get(0))
                .optional()?;
            if let Some(q) = cur_qty {
                if q <= bqty {
                    self.conn()
                        .execute("DELETE FROM inventory WHERE id = ?1", params![iid])?;
                    copies_removed += q;
                } else {
                    self.conn().execute(
                        "UPDATE inventory SET quantity = quantity - ?1 WHERE id = ?2",
                        params![bqty, iid],
                    )?;
                    copies_removed += bqty;
                }
                entries_affected += 1;
            }
        }
        self.conn()
            .execute("DELETE FROM inventory_batches WHERE batch = ?1", params![batch])?;
        Ok((entries_affected, copies_removed))
    }

    /// List all trades (open trades first, then confirmed history), enriched with live images/prices.
    pub fn list_trades(&self, cards_db: &CardsDb) -> Result<Vec<TradeDetail>, DbError> {
        let mut st = self.conn().prepare(
            "SELECT id, game, name, status, created_at, closed_at
             FROM trades
             ORDER BY CASE status WHEN 'open' THEN 0 ELSE 1 END, COALESCE(closed_at, created_at) DESC, id DESC",
        )?;
        let raw_trades: Vec<(i64, String, String, String, String, Option<String>)> = st
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut out = Vec::with_capacity(raw_trades.len());
        for (tid, game, name, status, created_at, closed_at) in raw_trades {
            let cards = self.load_trade_cards(tid, &status, cards_db)?;
            let total_copies: i64 = cards.iter().map(|c| c.quantity).sum();
            let total_value: f64 = cards
                .iter()
                .map(|c| c.price_usd.unwrap_or(0.0) * c.quantity as f64)
                .sum();
            let (receives, receive_rows) = self.load_receives(tid)?;
            let receive_copies: i64 = receives.iter().map(|c| c.quantity).sum();
            let receive_value: f64 = receives.iter().map(|c| c.price * c.quantity as f64).sum();
            let fp = trade_fingerprint(tid, &cards, &receive_rows);
            out.push(TradeDetail {
                id: tid,
                game,
                name,
                status,
                created_at,
                closed_at,
                cards,
                total_copies,
                total_value: (total_value * 100.0).round() / 100.0,
                receives,
                receive_copies,
                receive_value: (receive_value * 100.0).round() / 100.0,
                fingerprint: fp,
            });
        }
        Ok(out)
    }

    fn load_trade_cards(
        &self,
        trade_id: i64,
        status: &str,
        cards_db: &CardsDb,
    ) -> Result<Vec<TradeCardEntry>, DbError> {
        if status == "open" {
            let mut st = self.conn().prepare(
                "SELECT tc.id, tc.inventory_id, i.card_id, i.card_name, COALESCE(i.set_code,''),
                        i.set_name, i.card_number, i.condition, i.finish, i.location,
                        tc.quantity, i.quantity, i.price_usd
                 FROM trade_cards tc
                 JOIN inventory i ON i.id = tc.inventory_id
                 WHERE tc.trade_id = ?1
                 ORDER BY i.card_name ASC",
            )?;
            let mut rows: Vec<TradeCardEntry> = st
                .query_map(params![trade_id], |r| {
                    Ok(TradeCardEntry {
                        id: r.get(0)?,
                        inventory_id: r.get(1)?,
                        card_id: r.get(2)?,
                        card_name: r.get(3)?,
                        set_code: r.get(4)?,
                        set_name: r.get(5)?,
                        card_number: r.get(6)?,
                        condition: r.get(7)?,
                        finish: r.get(8)?,
                        location: r.get(9)?,
                        quantity: r.get(10)?,
                        available_quantity: r.get(11)?,
                        price_usd: r.get(12)?,
                        image_uri: None,
                        captures: Vec::new(),
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let ids: Vec<String> = rows.iter().filter_map(|r| r.card_id.clone()).collect();
            let catalog = cards_db.lookup_many(&ids);
            for c in &mut rows {
                if let Some(iid) = c.inventory_id {
                    c.captures = self.entry_captures(iid);
                }
                if let Some(info) = c.card_id.as_ref().and_then(|id| catalog.get(id)) {
                    if !info.image_uri.is_empty() {
                        c.image_uri = Some(info.image_uri.clone());
                    }
                    if let Some(p) = CardsDb::price_for_finish(info, &c.finish) {
                        c.price_usd = Some(p);
                    }
                }
            }
            Ok(rows)
        } else {
            let mut st = self.conn().prepare(
                "SELECT id, quantity, COALESCE(card, '{}') FROM trade_cards WHERE trade_id = ?1 ORDER BY id ASC",
            )?;
            let rows = st
                .query_map(params![trade_id], |r| {
                    let id: i64 = r.get(0)?;
                    let qty: i64 = r.get(1)?;
                    let raw: String = r.get(2)?;
                    let mut entry: TradeCardEntry = serde_json::from_str(&raw).unwrap_or(TradeCardEntry {
                        id,
                        inventory_id: None,
                        card_id: None,
                        card_name: "Unknown Card".into(),
                        set_code: String::new(),
                        set_name: String::new(),
                        card_number: String::new(),
                        condition: "Near Mint".into(),
                        finish: "regular".into(),
                        location: String::new(),
                        quantity: qty,
                        available_quantity: qty,
                        price_usd: None,
                        image_uri: None,
                        captures: Vec::new(),
                    });
                    entry.id = id;
                    entry.quantity = qty;
                    Ok(entry)
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        }
    }

    /// Add inventory entries (with optional per-entry quantities) to an open trade by name
    /// (creating a new open trade if none with that name exists).
    pub fn add_to_trade(
        &self,
        name: &str,
        entries: &[(i64, Option<i64>)],
        cards_db: &CardsDb,
    ) -> Result<(TradeDetail, usize), DbError> {
        let clean = trade_name(name)?;
        if entries.is_empty() {
            return Err(DbError::BadRequest("Select at least one card to add to the trade".into()));
        }
        let (trade_id, _) = self.open_trade_named(&clean)?;

        let mut added = 0usize;
        for &(inv_id, want_qty) in entries {
            let Some(inv_qty) = self
                .conn()
                .query_row("SELECT quantity FROM inventory WHERE id = ?1", params![inv_id], |r| {
                    r.get::<_, i64>(0)
                })
                .optional()?
            else {
                continue;
            };
            let already_held = self.open_trade_held_qty(inv_id);
            let free = (inv_qty - already_held).max(0);
            if free <= 0 {
                continue;
            }
            let take = match want_qty {
                Some(q) if q > 0 => q.min(free),
                _ => free,
            };
            if take <= 0 {
                continue;
            }
            self.conn().execute(
                "INSERT INTO trade_cards (trade_id, inventory_id, quantity)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(trade_id, inventory_id) DO UPDATE SET quantity = quantity + excluded.quantity",
                params![trade_id, inv_id, take],
            )?;
            added += 1;
        }
        let trades = self.list_trades(cards_db)?;
        let detail = trades
            .into_iter()
            .find(|t| t.id == trade_id)
            .ok_or(DbError::NotFound)?;
        Ok((detail, added))
    }

    pub fn set_trade_card_qty(
        &self,
        trade_id: i64,
        inventory_id: i64,
        quantity: i64,
    ) -> Result<(), DbError> {
        let status: Option<String> = self
            .conn()
            .query_row("SELECT status FROM trades WHERE id = ?1", params![trade_id], |r| r.get(0))
            .optional()?;
        if status.as_deref() != Some("open") {
            return Err(DbError::Conflict("Trade is not open".into()));
        }
        if quantity <= 0 {
            self.conn().execute(
                "DELETE FROM trade_cards WHERE trade_id = ?1 AND inventory_id = ?2",
                params![trade_id, inventory_id],
            )?;
            return Ok(());
        }
        let inv_qty: i64 = self
            .conn()
            .query_row("SELECT quantity FROM inventory WHERE id = ?1", params![inventory_id], |r| r.get(0))
            .optional()?
            .ok_or(DbError::NotFound)?;
        let held_other: i64 = self
            .conn()
            .query_row(
                "SELECT COALESCE(SUM(tc.quantity), 0)
                 FROM trade_cards tc JOIN trades t ON t.id = tc.trade_id
                 WHERE t.status = 'open' AND tc.inventory_id = ?1 AND tc.trade_id != ?2",
                params![inventory_id, trade_id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let max_allowed = (inv_qty - held_other).max(0);
        if quantity > max_allowed {
            return Err(DbError::BadRequest(format!(
                "Only {max_allowed} free copy/copies available"
            )));
        }
        self.conn().execute(
            "UPDATE trade_cards SET quantity = ?1 WHERE trade_id = ?2 AND inventory_id = ?3",
            params![quantity, trade_id, inventory_id],
        )?;
        Ok(())
    }

    pub fn rename_trade(&self, trade_id: i64, name: &str) -> Result<(), DbError> {
        let clean = trade_name(name)?;
        let n = self.conn().execute(
            "UPDATE trades SET name = ?1 WHERE id = ?2",
            params![clean, trade_id],
        )?;
        if n == 0 {
            return Err(DbError::NotFound);
        }
        Ok(())
    }

    pub fn cancel_or_forget_trade(&self, trade_id: i64, action: &str) -> Result<(), DbError> {
        let status: Option<String> = self
            .conn()
            .query_row("SELECT status FROM trades WHERE id = ?1", params![trade_id], |r| r.get(0))
            .optional()?;
        let Some(st) = status else {
            return Err(DbError::NotFound);
        };
        if action == "forget" {
            if st != "done" {
                return Err(DbError::Conflict("Can only forget a confirmed trade".into()));
            }
        } else if st != "open" {
            return Err(DbError::Conflict("Trade is already confirmed".into()));
        }
        self.conn()
            .execute("DELETE FROM trades WHERE id = ?1", params![trade_id])?;
        Ok(())
    }

    /// Confirm an open trade: verifies fingerprint, snapshots every card to JSON, deducts quantities
    /// from `inventory`, and moves the trade into confirmed history.
    /// Confirm an open trade as one unit: a failure part-way leaves the trade open and the collection unchanged.
    pub fn confirm_trade(
        &self,
        trade_id: i64,
        fingerprint: &str,
        cards_db: &CardsDb,
    ) -> Result<TradeDetail, DbError> {
        self.atomically(|| self.confirm_trade_inner(trade_id, fingerprint, cards_db))
    }

    fn confirm_trade_inner(
        &self,
        trade_id: i64,
        fingerprint: &str,
        cards_db: &CardsDb,
    ) -> Result<TradeDetail, DbError> {
        let trades = self.list_trades(cards_db)?;
        let Some(trade) = trades.into_iter().find(|t| t.id == trade_id) else {
            return Err(DbError::NotFound);
        };
        if trade.status != "open" {
            return Err(DbError::Conflict("Trade is already confirmed".into()));
        }
        if trade.fingerprint != fingerprint {
            return Err(DbError::Conflict(
                "Trade contents changed — reload and review before confirming".into(),
            ));
        }
        // A trade can only receive: confirming it keeps the record and changes nothing here
        if trade.cards.is_empty() && trade.receives.is_empty() {
            return Err(DbError::BadRequest("Cannot confirm an empty trade".into()));
        }
        for c in &trade.cards {
            let snap = serde_json::to_string(c).unwrap_or_else(|_| "{}".into());
            self.conn().execute(
                "UPDATE trade_cards SET card = ?1, inventory_id = NULL WHERE id = ?2",
                params![snap, c.id],
            )?;
            if let Some(iid) = c.inventory_id {
                let cur_qty: i64 = self
                    .conn()
                    .query_row("SELECT quantity FROM inventory WHERE id = ?1", params![iid], |r| r.get(0))
                    .optional()?
                    .unwrap_or(0);
                if cur_qty <= c.quantity {
                    self.conn()
                        .execute("DELETE FROM inventory WHERE id = ?1", params![iid])?;
                } else {
                    self.conn().execute(
                        "UPDATE inventory SET quantity = quantity - ?1 WHERE id = ?2",
                        params![c.quantity, iid],
                    )?;
                }
            }
        }
        self.conn().execute(
            "UPDATE trades SET status = 'done', closed_at = ?1 WHERE id = ?2",
            params![now_iso(), trade_id],
        )?;
        let updated = self
            .list_trades(cards_db)?
            .into_iter()
            .find(|t| t.id == trade_id)
            .ok_or(DbError::NotFound)?;
        Ok(updated)
    }

    /// The open trade with this name (any case), made when there is none: (id, its name).
    fn open_trade_named(&self, clean: &str) -> Result<(i64, String), DbError> {
        let existing: Option<(i64, String)> = self
            .conn()
            .query_row(
                "SELECT id, name FROM trades WHERE status = 'open' AND LOWER(name) = LOWER(?1) LIMIT 1",
                params![clean],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some(found) = existing {
            return Ok(found);
        }
        self.conn().execute(
            "INSERT INTO trades (game, name, status, created_at) VALUES ('mtg', ?1, 'open', ?2)",
            params![clean, now_iso()],
        )?;
        Ok((self.conn().last_insert_rowid(), clean.to_string()))
    }

    /// The scans of an entry that are still on disk are checked by the caller; these are the
    /// files linked to it, newest first.
    pub fn entry_captures(&self, inventory_id: i64) -> Vec<String> {
        let Ok(mut st) = self.conn().prepare(
            "SELECT file FROM inventory_captures WHERE inventory_id = ?1 AND file != '' ORDER BY id DESC",
        ) else {
            return Vec::new();
        };
        st.query_map(params![inventory_id], |r| r.get::<_, String>(0))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    /// The newest scan of every scanned entry: entry id -> file.
    pub fn newest_scans(&self) -> std::collections::HashMap<i64, String> {
        let Ok(mut st) = self.conn().prepare(
            "SELECT inventory_id, file FROM inventory_captures WHERE file != ''
             AND id IN (SELECT MAX(id) FROM inventory_captures WHERE file != '' GROUP BY inventory_id)",
        ) else {
            return Default::default();
        };
        st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    /// Whether a file is the scan of a collection entry.
    pub fn is_collection_scan(&self, file: &str) -> bool {
        self.conn()
            .query_row("SELECT 1 FROM inventory_captures WHERE file = ?1 AND file != ''", params![file], |_| Ok(()))
            .is_ok()
    }

    /// A trade's receives, as put in, and the rows the fingerprint is made of.
    #[allow(clippy::type_complexity)]
    fn load_receives(&self, trade_id: i64) -> Result<(Vec<OtherCard>, Vec<(i64, String, String, i64)>), DbError> {
        let mut st = self.conn().prepare(
            "SELECT id, source, key, card, quantity, most FROM trade_receives WHERE trade_id = ?1
             ORDER BY source COLLATE NOCASE, id",
        )?;
        let rows = st
            .query_map(params![trade_id], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut cards = Vec::with_capacity(rows.len());
        let mut print = Vec::with_capacity(rows.len());
        for (id, source, key, json, quantity, most) in rows {
            let mut card: OtherCard = serde_json::from_str(&json).unwrap_or_default();
            card.row = id;
            card.quantity = quantity;
            card.most = Some(most);
            card.seller = Some(source.clone());
            cards.push(card);
            print.push((id, source, key, quantity));
        }
        print.sort();
        Ok((cards, print))
    }

    /// Cards of someone else's collection (`source`: its name) that the open trade with this name
    /// receives, made when there is none: it can receive without giving anything. The copies add
    /// to what the trade receives of that card from that source, never above what the other
    /// person has. Nothing of the collection is touched. Returns (trade id, its name, copies added).
    pub fn receive(&self, name: &str, source: &str, cards: &[(OtherCard, i64)]) -> Result<(i64, String, i64), DbError> {
        let clean = trade_name(name)?;
        if cards.is_empty() {
            return Err(DbError::BadRequest("No card chosen".into()));
        }
        self.atomically(|| {
            // Cards of another game are not put in this game's trade
            if cards.iter().any(|(c, _)| c.game.as_deref().unwrap_or(crate::others::GAME) != crate::others::GAME) {
                return Err(DbError::BadRequest("These cards are of another game than the trade".into()));
            }
            let (trade_id, trade_name) = self.open_trade_named(&clean)?;
            let held = |key: &str| -> Result<i64, DbError> {
                Ok(self
                    .conn()
                    .query_row(
                        "SELECT quantity FROM trade_receives WHERE trade_id = ?1 AND source = ?2 AND key = ?3",
                        params![trade_id, source, key],
                        |r| r.get(0),
                    )
                    .optional()?
                    .unwrap_or(0))
            };
            let mut copies = 0i64;
            for (card, wanted) in cards {
                let key = card.key();
                let most = card.quantity.max(1);
                let before = held(&key)?;
                let mut snapshot = card.clone();
                snapshot.most = None;
                snapshot.image_uri = None;
                self.conn().execute(
                    "INSERT INTO trade_receives (trade_id, source, key, card, quantity, most) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(trade_id, source, key) DO UPDATE SET
                         quantity = MIN(quantity + excluded.quantity, excluded.most), most = excluded.most",
                    params![
                        trade_id,
                        source,
                        key,
                        serde_json::to_string(&snapshot).unwrap_or_default(),
                        (*wanted).max(1).min(most),
                        most
                    ],
                )?;
                // What the row gained: cut at what the other person has, it can be less than asked
                copies += held(&key)? - before;
            }
            Ok((trade_id, trade_name, copies))
        })
    }

    /// How many copies of one received card an open trade holds; 0 takes the card out.
    pub fn set_receive_qty(&self, trade_id: i64, row: i64, quantity: i64) -> Result<(), DbError> {
        self.atomically(|| {
            let status: Option<String> = self
                .conn()
                .query_row("SELECT status FROM trades WHERE id = ?1", params![trade_id], |r| r.get(0))
                .optional()?;
            if status.as_deref() != Some("open") {
                return Err(DbError::Conflict("This trade is not open any more".into()));
            }
            let found: Option<(String, i64)> = self
                .conn()
                .query_row(
                    "SELECT source, most FROM trade_receives WHERE id = ?1 AND trade_id = ?2",
                    params![row, trade_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((source, most)) = found else {
                return Err(DbError::BadRequest("This card is not in the trade any more".into()));
            };
            if quantity <= 0 {
                self.conn().execute("DELETE FROM trade_receives WHERE id = ?1", params![row])?;
            } else if quantity > most {
                return Err(DbError::BadRequest(format!("{source} has only {most} of it")));
            } else {
                self.conn()
                    .execute("UPDATE trade_receives SET quantity = ?1 WHERE id = ?2", params![quantity, row])?;
            }
            Ok(())
        })
    }

    /// Spare-Card Finder (`free`, `extra1`, `extra4`, `buylist`, `all`).
    #[allow(clippy::too_many_arguments)]
    pub fn find_spare_cards(
        &self,
        cards_db: &CardsDb,
        shop_db: &ShopPricesDb,
        price_source: &str,
        preset: &str,
        query: &str,
        min_price: Option<f64>,
        location: Option<&str>,
        sort: &str,
    ) -> Result<Vec<SpareCardItem>, DbError> {
        let mut st = self.conn().prepare(
            "SELECT id, card_id, card_name, COALESCE(set_code,''), set_name, card_number,
                    COALESCE(rarity,''), condition, finish, location, tags, quantity, price_usd
             FROM inventory
             ORDER BY id DESC",
        )?;
        struct RawInv {
            id: i64,
            card_id: Option<String>,
            card_name: String,
            set_code: String,
            set_name: String,
            card_number: String,
            rarity: String,
            condition: String,
            finish: String,
            location: String,
            tags: String,
            quantity: i64,
            price_usd: Option<f64>,
        }
        let rows: Vec<RawInv> = st
            .query_map([], |r| {
                Ok(RawInv {
                    id: r.get(0)?,
                    card_id: r.get(1)?,
                    card_name: r.get(2)?,
                    set_code: r.get(3)?,
                    set_name: r.get(4)?,
                    card_number: r.get(5)?,
                    rarity: r.get(6)?,
                    condition: r.get(7)?,
                    finish: r.get(8)?,
                    location: r.get(9)?,
                    tags: r.get(10)?,
                    quantity: r.get(11)?,
                    price_usd: r.get(12)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        // Total copies used across paper decks per lowercase card_name
        let mut deck_used_map: HashMap<String, i64> = HashMap::new();
        if let Ok(mut dst) = self.conn().prepare(
            "SELECT LOWER(dc.card_name), SUM(dc.quantity)
             FROM deck_cards dc JOIN decks d ON d.id = dc.deck_id
             WHERE COALESCE(d.kind,'paper') != 'arena'
             GROUP BY LOWER(dc.card_name)",
        ) {
            if let Ok(drows) =
                dst.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            {
                for (name, qty) in drows.flatten() {
                    deck_used_map.insert(name, qty);
                }
            }
        }
        let trade_holds = self.open_trade_holds();
        let ids: Vec<String> = rows.iter().filter_map(|r| r.card_id.clone()).collect();
        let catalog = cards_db.lookup_many(&ids);
        let shops = shop_db.lookup_many(&ids);

        // Track remaining deck demand per card name so multiple rows of same card share deck demand cleanly
        let mut remaining_deck = deck_used_map.clone();
        let q_low = query.trim().to_ascii_lowercase();
        let loc_filter = location.map(str::trim).filter(|s| !s.is_empty());

        let mut out = Vec::new();
        for r in rows {
            if let Some(lf) = loc_filter {
                if !r.location.eq_ignore_ascii_case(lf) {
                    continue;
                }
            }
            let key = r.card_name.to_ascii_lowercase();
            let total_deck_for_name = deck_used_map.get(&key).copied().unwrap_or(0);
            let held = trade_holds.get(&r.id).map(|(q, _)| *q).unwrap_or(0);
            let after_trade = (r.quantity - held).max(0);
            let deck_claim = remaining_deck.entry(key).or_insert(0);
            let used_here = after_trade.min(*deck_claim);
            *deck_claim -= used_here;
            let free_qty = (after_trade - used_here).max(0);
            if free_qty <= 0 {
                continue;
            }

            let card_info = r.card_id.as_ref().and_then(|id| catalog.get(id));
            let shop_row = r.card_id.as_ref().and_then(|id| shops.get(id));
            let unit_price = card_info
                .and_then(|ci| price_for_source(ci, shop_row, price_source, &r.finish))
                .or(r.price_usd);
            let buylist = shop_row.and_then(|s| s.buylist_for(&r.finish));

            let spare_qty = match preset {
                "free" => {
                    if total_deck_for_name > 0 {
                        0
                    } else {
                        free_qty
                    }
                }
                "extra1" => (free_qty - 1).max(0),
                "extra4" => (free_qty - 4).max(0),
                "buylist" => {
                    if buylist.is_some() {
                        free_qty
                    } else {
                        0
                    }
                }
                _ => free_qty,
            };
            if spare_qty <= 0 {
                continue;
            }
            if let Some(mp) = min_price {
                if unit_price.unwrap_or(0.0) < mp {
                    continue;
                }
            }
            if !q_low.is_empty() {
                let hay = format!(
                    "{} {} {} {} {} {} {}",
                    r.card_name, r.set_code, r.set_name, r.rarity, r.location, r.tags, r.finish
                )
                .to_ascii_lowercase();
                if !hay.contains(&q_low) {
                    continue;
                }
            }
            let total_value = (unit_price.unwrap_or(0.0) * spare_qty as f64 * 100.0).round() / 100.0;
            out.push(SpareCardItem {
                inventory_id: r.id,
                card_id: r.card_id,
                card_name: r.card_name,
                set_code: r.set_code,
                set_name: r.set_name,
                card_number: r.card_number,
                rarity: r.rarity,
                condition: r.condition,
                finish: r.finish,
                location: r.location,
                tags: r.tags,
                total_quantity: r.quantity,
                deck_used: total_deck_for_name,
                trade_held: held,
                free_quantity: free_qty,
                spare_quantity: spare_qty,
                price_usd: unit_price,
                total_value,
                buylist_usd: buylist,
                image_uri: card_info
                    .filter(|c| !c.image_uri.is_empty())
                    .map(|c| c.image_uri.clone()),
            });
        }

        match sort {
            "price_desc" => out.sort_by(|a, b| b.price_usd.unwrap_or(0.0).total_cmp(&a.price_usd.unwrap_or(0.0))),
            "buylist_desc" => out.sort_by(|a, b| b.buylist_usd.unwrap_or(0.0).total_cmp(&a.buylist_usd.unwrap_or(0.0))),
            "qty_desc" => out.sort_by(|a, b| b.spare_quantity.cmp(&a.spare_quantity)),
            "name" => out.sort_by(|a, b| a.card_name.cmp(&b.card_name)),
            _ => out.sort_by(|a, b| b.total_value.total_cmp(&a.total_value)),
        }
        Ok(out)
    }

    /// Every entry takes its printing's price in its finish from the card data as it is now and
    /// the chosen source (legacy `reprice_collections`). An entry with no price there keeps the
    /// one it has after a card data or price update (`clear_unpriced` false); after a change of
    /// source it loses it (`clear_unpriced` true: it may be the old source's number, maybe in
    /// another currency). One transaction. Returns how many entries got a different price.
    pub fn reprice_all(
        &self,
        cards_db: &CardsDb,
        shop_db: &ShopPricesDb,
        source_id: &str,
        clear_unpriced: bool,
    ) -> Result<usize, DbError> {
        self.atomically(|| {
            let rows: Vec<(i64, Option<String>, String)> = {
                let mut st = self.conn().prepare("SELECT id, card_id, finish FROM inventory")?;
                let mapped = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
                mapped.flatten().collect()
            };
            let ids: Vec<String> = rows.iter().filter_map(|(_, cid, _)| cid.clone()).collect();
            let catalog = cards_db.lookup_many(&ids);
            let shops = shop_db.lookup_many(&ids);
            let mut updated = 0usize;
            for (id, cid_opt, finish) in rows {
                let new_price = cid_opt.as_ref().and_then(|cid| {
                    let card = catalog.get(cid)?;
                    price_for_source(card, shops.get(cid), source_id, &finish)
                });
                if new_price.is_none() && !clear_unpriced {
                    continue;
                }
                updated += self.conn().execute(
                    "UPDATE inventory SET price_usd = ?1 WHERE id = ?2 AND price_usd IS NOT ?1",
                    params![new_price, id],
                )?;
            }
            Ok(updated)
        })
    }
}
