//! Price sources (Scryfall USD / EUR, Card Kingdom retail + buylist, Mana Pool)
//! and background MTGJSON shop-price updater (`data/shop_prices.db`).
//! Faithful port of `core/prices.py` + `core/shop_prices.py`.

use crate::cards_db::{CardInfo, CardsDb};
use crate::db::ServerDb;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub const DEFAULT_PRICE_SOURCE: &str = "scryfall_usd";
const PRICE_SOURCE_SETTING_KEY: &str = "price_source";

#[derive(Debug, Clone, Serialize)]
pub struct PriceSourceInfo {
    pub id: &'static str,
    pub label: &'static str,
    pub currency: &'static str,
    pub symbol: &'static str,
    pub kind: &'static str,
    pub from: &'static str,
}

pub const PRICE_SOURCES: &[PriceSourceInfo] = &[
    PriceSourceInfo {
        id: "scryfall_usd",
        label: "TCGplayer (US dollars)",
        currency: "USD",
        symbol: "$",
        kind: "card_data",
        from: "Scryfall card data: TCGplayer market price",
    },
    PriceSourceInfo {
        id: "scryfall_eur",
        label: "Cardmarket (euros)",
        currency: "EUR",
        symbol: "€",
        kind: "card_data",
        from: "Scryfall card data: Cardmarket trend price",
    },
    PriceSourceInfo {
        id: "cardkingdom_usd",
        label: "Card Kingdom (US dollars)",
        currency: "USD",
        symbol: "$",
        kind: "shops",
        from: "MTGJSON daily prices: Card Kingdom retail (+ buylist shown beside value)",
    },
    PriceSourceInfo {
        id: "manapool_usd",
        label: "Mana Pool (US dollars)",
        currency: "USD",
        symbol: "$",
        kind: "shops",
        from: "MTGJSON daily prices: Mana Pool retail price",
    },
];

pub fn price_source_info(id: &str) -> &'static PriceSourceInfo {
    PRICE_SOURCES
        .iter()
        .find(|s| s.id == id)
        .unwrap_or(&PRICE_SOURCES[0])
}

pub fn known_price_source(id: &str) -> bool {
    PRICE_SOURCES.iter().any(|s| s.id == id)
}

pub fn active_price_source(db: &ServerDb) -> &'static PriceSourceInfo {
    let raw = db
        .get_server_setting(PRICE_SOURCE_SETTING_KEY)
        .ok()
        .flatten()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| DEFAULT_PRICE_SOURCE.to_string());
    price_source_info(&raw)
}

pub fn save_price_source(db: &ServerDb, source_id: &str) -> Result<&'static PriceSourceInfo, String> {
    if !known_price_source(source_id) {
        return Err(format!("Unknown price source '{source_id}'"));
    }
    db.set_server_setting(PRICE_SOURCE_SETTING_KEY, &json!(source_id))
        .map_err(|e| e.to_string())?;
    Ok(price_source_info(source_id))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ShopPriceRow {
    pub id: String,
    pub cardkingdom: Option<f64>,
    pub cardkingdom_foil: Option<f64>,
    pub cardkingdom_etched: Option<f64>,
    pub cardkingdom_buy: Option<f64>,
    pub cardkingdom_buy_foil: Option<f64>,
    pub cardkingdom_buy_etched: Option<f64>,
    pub manapool: Option<f64>,
    pub manapool_foil: Option<f64>,
    pub manapool_etched: Option<f64>,
}

impl ShopPriceRow {
    pub fn retail_for(&self, source_id: &str, finish: &str) -> Option<f64> {
        let fin = finish.to_ascii_lowercase();
        match source_id {
            "cardkingdom_usd" => match fin.as_str() {
                "foil" | "surge" => self.cardkingdom_foil,
                "etched" => self.cardkingdom_etched,
                _ => self.cardkingdom,
            },
            "manapool_usd" => match fin.as_str() {
                "foil" | "surge" => self.manapool_foil,
                "etched" => self.manapool_etched,
                _ => self.manapool,
            },
            _ => None,
        }
    }

    pub fn buylist_for(&self, finish: &str) -> Option<f64> {
        match finish.to_ascii_lowercase().as_str() {
            "foil" | "surge" => self.cardkingdom_buy_foil,
            "etched" => self.cardkingdom_buy_etched,
            _ => self.cardkingdom_buy,
        }
    }
}

/// Sidecar SQLite store (`data/shop_prices.db`) holding MTGJSON shop retail + Card Kingdom buylist prices,
/// isolated from `cards_database.db` so Scryfall catalog sync never wipes shop prices.
#[derive(Clone)]
pub struct ShopPricesDb {
    path: PathBuf,
}

impl ShopPricesDb {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn open_rw(&self) -> Result<Connection, String> {
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(&self.path).map_err(|e| e.to_string())?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;
             CREATE TABLE IF NOT EXISTS shop_prices (
                 id TEXT PRIMARY KEY,
                 cardkingdom REAL,
                 cardkingdom_foil REAL,
                 cardkingdom_etched REAL,
                 cardkingdom_buy REAL,
                 cardkingdom_buy_foil REAL,
                 cardkingdom_buy_etched REAL,
                 manapool REAL,
                 manapool_foil REAL,
                 manapool_etched REAL
             );
             CREATE TABLE IF NOT EXISTS shop_prices_info (
                 key TEXT PRIMARY KEY,
                 value TEXT NOT NULL
             );",
        )
        .map_err(|e| e.to_string())?;
        Ok(conn)
    }

    fn open_ro(&self) -> Option<Connection> {
        if !self.path.is_file() {
            return None;
        }
        let conn = Connection::open_with_flags(
            &self.path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .ok()?;
        let _ = conn.busy_timeout(std::time::Duration::from_secs(2));
        Some(conn)
    }

    pub fn replace_all(&self, rows: &[ShopPriceRow], buylist_date: &str) -> Result<usize, String> {
        let mut conn = self.open_rw()?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM shop_prices", [])
            .map_err(|e| e.to_string())?;
        {
            let mut stmt = tx
                .prepare(
                    "INSERT OR REPLACE INTO shop_prices
                     (id, cardkingdom, cardkingdom_foil, cardkingdom_etched,
                      cardkingdom_buy, cardkingdom_buy_foil, cardkingdom_buy_etched,
                      manapool, manapool_foil, manapool_etched)
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                )
                .map_err(|e| e.to_string())?;
            for r in rows {
                stmt.execute(params![
                    r.id,
                    r.cardkingdom,
                    r.cardkingdom_foil,
                    r.cardkingdom_etched,
                    r.cardkingdom_buy,
                    r.cardkingdom_buy_foil,
                    r.cardkingdom_buy_etched,
                    r.manapool,
                    r.manapool_foil,
                    r.manapool_etched,
                ])
                .map_err(|e| e.to_string())?;
            }
        }
        let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string();
        tx.execute(
            "INSERT OR REPLACE INTO shop_prices_info (key, value) VALUES ('updated_at', ?1)",
            params![now],
        )
        .map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT OR REPLACE INTO shop_prices_info (key, value) VALUES ('buylist_date', ?1)",
            params![buylist_date],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(rows.len())
    }

    pub fn lookup_many(&self, ids: &[String]) -> HashMap<String, ShopPriceRow> {
        let mut out = HashMap::new();
        if ids.is_empty() {
            return out;
        }
        let Some(conn) = self.open_ro() else {
            return out;
        };
        for chunk in ids.chunks(400) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let sql = format!(
                "SELECT id, cardkingdom, cardkingdom_foil, cardkingdom_etched,
                        cardkingdom_buy, cardkingdom_buy_foil, cardkingdom_buy_etched,
                        manapool, manapool_foil, manapool_etched
                 FROM shop_prices WHERE id IN ({placeholders})"
            );
            if let Ok(mut stmt) = conn.prepare(&sql) {
                let vals: Vec<rusqlite::types::Value> = chunk
                    .iter()
                    .map(|s| rusqlite::types::Value::Text(s.clone()))
                    .collect();
                if let Ok(rows) = stmt.query_map(rusqlite::params_from_iter(vals), |r| {
                    Ok(ShopPriceRow {
                        id: r.get(0)?,
                        cardkingdom: r.get(1)?,
                        cardkingdom_foil: r.get(2)?,
                        cardkingdom_etched: r.get(3)?,
                        cardkingdom_buy: r.get(4)?,
                        cardkingdom_buy_foil: r.get(5)?,
                        cardkingdom_buy_etched: r.get(6)?,
                        manapool: r.get(7)?,
                        manapool_foil: r.get(8)?,
                        manapool_etched: r.get(9)?,
                    })
                }) {
                    for row in rows.flatten() {
                        out.insert(row.id.clone(), row);
                    }
                }
            }
        }
        out
    }

    pub fn stats(&self) -> Value {
        let Some(conn) = self.open_ro() else {
            return json!({
                "available": false,
                "priced_count": 0,
                "buylist_count": 0,
                "updated_at": null,
                "buylist_date": null,
            });
        };
        let priced_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM shop_prices", [], |r| r.get(0))
            .unwrap_or(0);
        let buylist_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM shop_prices
                 WHERE COALESCE(cardkingdom_buy, cardkingdom_buy_foil, cardkingdom_buy_etched) IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let updated_at: Option<String> = conn
            .query_row(
                "SELECT value FROM shop_prices_info WHERE key = 'updated_at'",
                [],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        let buylist_date: Option<String> = conn
            .query_row(
                "SELECT value FROM shop_prices_info WHERE key = 'buylist_date'",
                [],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        json!({
            "available": priced_count > 0,
            "priced_count": priced_count,
            "buylist_count": buylist_count,
            "updated_at": updated_at,
            "buylist_date": buylist_date,
        })
    }
}

/// Resolve the unit price of `card` for `finish` under the chosen `source_id`.
/// Never substitutes another currency when a source lacks a price!
pub fn price_for_source(
    card: &CardInfo,
    shop_row: Option<&ShopPriceRow>,
    source_id: &str,
    finish: &str,
) -> Option<f64> {
    let fin = finish.to_ascii_lowercase();
    match source_id {
        "scryfall_usd" => CardsDb::price_for_finish(card, finish),
        "scryfall_eur" => match fin.as_str() {
            "foil" | "surge" => card.price_eur_foil.or(card.price_eur),
            "etched" => None, // Scryfall gives no EUR etched price
            _ => card.price_eur,
        },
        "cardkingdom_usd" | "manapool_usd" => shop_row.and_then(|s| s.retail_for(source_id, finish)),
        _ => CardsDb::price_for_finish(card, finish),
    }
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct ShopPriceSyncStatus {
    pub running: bool,
    pub phase: String,
    pub imported: usize,
    pub last_updated: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone, Default)]
pub struct ShopPriceUpdater {
    status: Arc<Mutex<ShopPriceSyncStatus>>,
}

impl ShopPriceUpdater {
    pub fn status(&self) -> ShopPriceSyncStatus {
        self.status.lock().unwrap().clone()
    }

    /// Download MTGJSON `AllIdentifiers.json` UUID->ScryfallId mapping + `AllPricesToday.json`
    /// in the background and populate `data/shop_prices.db`.
    /// Download MTGJSON's prices in the background; `then` runs after a download that succeeded.
    pub fn trigger(
        &self,
        shop_db: ShopPricesDb,
        cards_db: CardsDb,
        then: Option<std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>>,
    ) -> Result<bool, String> {
        {
            let mut st = self.status.lock().unwrap();
            if st.running {
                return Ok(false);
            }
            *st = ShopPriceSyncStatus {
                running: true,
                phase: "Downloading MTGJSON AllPricesToday...".into(),
                ..Default::default()
            };
        }
        let status_arc = self.status.clone();
        tokio::spawn(async move {
            let res = run_mtgjson_price_sync(shop_db, cards_db, status_arc.clone()).await;
            let ok = res.is_ok();
            {
                let mut st = status_arc.lock().unwrap();
                st.running = false;
                match res {
                    Ok(n) => {
                        st.phase = format!("Complete ({n} printings priced)");
                        st.imported = n;
                        st.last_updated = Some(
                            chrono::Utc::now()
                                .format("%Y-%m-%d %H:%M:%S UTC")
                                .to_string(),
                        );
                        st.error = None;
                    }
                    Err(e) => {
                        st.phase = "Failed".into();
                        st.error = Some(e);
                    }
                }
            }
            if let (true, Some(then)) = (ok, then) {
                then.await;
            }
        });
        Ok(true)
    }
}

fn latest_price(obj: Option<&Value>) -> Option<f64> {
    let map = obj?.as_object()?;
    map.iter()
        .max_by(|(a, _), (b, _)| a.cmp(b))
        .and_then(|(_, v)| v.as_f64())
}

async fn run_mtgjson_price_sync(
    shop_db: ShopPricesDb,
    cards_db: CardsDb,
    status: Arc<Mutex<ShopPriceSyncStatus>>,
) -> Result<usize, String> {
    let client = reqwest::Client::builder()
        .user_agent("CardScannerRS/1.0 (+https://github.com/SilentKernel81/scanner-server-rs)")
        .timeout(std::time::Duration::from_secs(180))
        .build()
        .map_err(|e| e.to_string())?;

    // 1. Download MTGJSON AllPricesToday.json.gz (much smaller over the wire)
    let prices_bytes = client
        .get("https://mtgjson.com/api/v5/AllPricesToday.json.gz")
        .send()
        .await
        .map_err(|e| format!("MTGJSON AllPricesToday download failed: {e}"))?
        .error_for_status()
        .map_err(|e| format!("MTGJSON HTTP error: {e}"))?
        .bytes()
        .await
        .map_err(|e| format!("MTGJSON read failed: {e}"))?;

    // 2. Download MTGJSON AllIdentifiers.json.gz to map MTGJSON UUID -> Scryfall ID
    status.lock().unwrap().phase = "Downloading MTGJSON card ID map...".into();
    let ids_bytes = client
        .get("https://mtgjson.com/api/v5/AllIdentifiers.json.gz")
        .send()
        .await
        .map_err(|e| format!("MTGJSON AllIdentifiers download failed: {e}"))?
        .error_for_status()
        .map_err(|e| format!("MTGJSON IDs HTTP error: {e}"))?
        .bytes()
        .await
        .map_err(|e| format!("MTGJSON IDs read failed: {e}"))?;

    status.lock().unwrap().phase = "Parsing MTGJSON prices & writing shop_prices.db...".into();
    tokio::task::spawn_blocking(move || -> Result<usize, String> {
        use flate2::read::GzDecoder;
        use std::io::Read;

        let mut id_json_raw = Vec::new();
        GzDecoder::new(&ids_bytes[..])
            .read_to_end(&mut id_json_raw)
            .map_err(|e| format!("gunzip AllIdentifiers: {e}"))?;
        let id_doc: Value = serde_json::from_slice(&id_json_raw)
            .map_err(|e| format!("parse AllIdentifiers: {e}"))?;
        drop(id_json_raw);

        let mut uuid_to_scryfall: HashMap<String, String> = HashMap::new();
        if let Some(data) = id_doc.get("data").and_then(Value::as_object) {
            for (uuid, card) in data {
                if let Some(sf_id) = card
                    .get("identifiers")
                    .and_then(|i| i.get("scryfallId"))
                    .and_then(Value::as_str)
                {
                    uuid_to_scryfall.insert(uuid.clone(), sf_id.to_string());
                }
            }
        }
        drop(id_doc);

        let mut pr_json_raw = Vec::new();
        GzDecoder::new(&prices_bytes[..])
            .read_to_end(&mut pr_json_raw)
            .map_err(|e| format!("gunzip AllPricesToday: {e}"))?;
        let pr_doc: Value = serde_json::from_slice(&pr_json_raw)
            .map_err(|e| format!("parse AllPricesToday: {e}"))?;
        drop(pr_json_raw);

        let buylist_date = pr_doc
            .get("meta")
            .and_then(|m| m.get("date"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        let known_catalog_ids: std::collections::HashSet<String> = cards_db
            .list_indexable_cards()
            .into_iter()
            .map(|c| c.id)
            .collect();

        let mut rows_by_sf: HashMap<String, ShopPriceRow> = HashMap::new();
        if let Some(data) = pr_doc.get("data").and_then(Value::as_object) {
            for (uuid, entry) in data {
                let Some(sf_id) = uuid_to_scryfall.get(uuid) else {
                    continue;
                };
                if !known_catalog_ids.is_empty() && !known_catalog_ids.contains(sf_id) {
                    continue;
                }
                let Some(paper) = entry.get("paper") else {
                    continue;
                };
                let ck = paper.get("cardkingdom");
                let mp = paper.get("manapool");
                let row = ShopPriceRow {
                    id: sf_id.clone(),
                    cardkingdom: latest_price(ck.and_then(|c| c.get("retail")).and_then(|r| r.get("normal"))),
                    cardkingdom_foil: latest_price(ck.and_then(|c| c.get("retail")).and_then(|r| r.get("foil"))),
                    cardkingdom_etched: latest_price(ck.and_then(|c| c.get("retail")).and_then(|r| r.get("etched"))),
                    cardkingdom_buy: latest_price(ck.and_then(|c| c.get("buylist")).and_then(|r| r.get("normal"))),
                    cardkingdom_buy_foil: latest_price(ck.and_then(|c| c.get("buylist")).and_then(|r| r.get("foil"))),
                    cardkingdom_buy_etched: latest_price(ck.and_then(|c| c.get("buylist")).and_then(|r| r.get("etched"))),
                    manapool: latest_price(mp.and_then(|c| c.get("retail")).and_then(|r| r.get("normal"))),
                    manapool_foil: latest_price(mp.and_then(|c| c.get("retail")).and_then(|r| r.get("foil"))),
                    manapool_etched: latest_price(mp.and_then(|c| c.get("retail")).and_then(|r| r.get("etched"))),
                };
                if row.cardkingdom.is_some()
                    || row.cardkingdom_foil.is_some()
                    || row.cardkingdom_buy.is_some()
                    || row.manapool.is_some()
                {
                    rows_by_sf.insert(sf_id.clone(), row);
                }
            }
        }
        let rows: Vec<ShopPriceRow> = rows_by_sf.into_values().collect();
        shop_db.replace_all(&rows, &buylist_date)
    })
    .await
    .map_err(|e| format!("price sync panicked: {e}"))?
}

/// Auto-schedule settings persisted in `server_settings`.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AutoScheduleConfig {
    /// Update Scryfall catalog (+ incremental image index) every N hours (0 = manual only).
    #[serde(default)]
    pub catalog_every_hours: u64,
    /// Update MTGJSON shop/buylist prices every N hours (0 = manual only).
    #[serde(default)]
    pub prices_every_hours: u64,
    /// Auto-backup every user's collection every N hours (0 = manual only).
    #[serde(default)]
    pub backup_every_hours: u64,
}

impl AutoScheduleConfig {
    pub fn load(db: &ServerDb) -> Self {
        db.get_server_setting("auto_schedules")
            .ok()
            .flatten()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, db: &ServerDb) -> Result<(), String> {
        let val = serde_json::to_value(self).map_err(|e| e.to_string())?;
        db.set_server_setting("auto_schedules", &val)
            .map_err(|e| e.to_string())
    }
}
