use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const SCRYFALL_BULK_URL: &str = "https://api.scryfall.com/bulk-data/default-cards";

#[derive(Debug, Clone, Serialize, Default)]
pub struct CatalogSyncStatus {
    pub running: bool,
    pub phase: String,
    pub imported_cards: usize,
    pub last_updated: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone, Default)]
pub struct CatalogUpdater {
    status: Arc<Mutex<CatalogSyncStatus>>,
    /// Where the bulk-data description is asked for: Scryfall's own address unless set (tests
    /// point it at a stand-in).
    bulk_url: Arc<Mutex<Option<String>>>,
}

impl CatalogUpdater {
    /// Ask `url` for the bulk-data description instead of Scryfall (a stand-in or a mirror).
    pub fn set_bulk_url(&self, url: &str) {
        *self.bulk_url.lock().unwrap() = Some(url.to_string());
    }

    pub fn status(&self) -> CatalogSyncStatus {
        self.status.lock().unwrap().clone()
    }

    pub fn trigger(&self, target_db: PathBuf) -> Result<bool, String> {
        self.trigger_with_index(target_db, None, None)
    }

    pub fn trigger_with_index(
        &self,
        target_db: PathBuf,
        after_sync: Option<(
            PathBuf,
            crate::cards_db::CardsDb,
            Arc<crate::reading::ReadingEngine>,
            crate::reading::IndexUpdater,
        )>,
        then: Option<std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>>,
    ) -> Result<bool, String> {
        {
            let mut st = self.status.lock().unwrap();
            if st.running {
                return Ok(false);
            }
            st.running = true;
            st.phase = "Fetching Scryfall bulk metadata...".into();
            st.imported_cards = 0;
            st.error = None;
        }
        let status_arc = self.status.clone();
        let bulk_url = self.bulk_url.lock().unwrap().clone().unwrap_or_else(|| SCRYFALL_BULK_URL.to_string());
        tokio::spawn(async move {
            let res = run_scryfall_sync(target_db, status_arc.clone(), &bulk_url).await;
            {
                let mut st = status_arc.lock().unwrap();
                st.running = false;
                match &res {
                    Ok(n) => {
                        st.phase = format!("Complete ({n} cards)");
                        st.imported_cards = *n;
                        st.last_updated = Some(
                            chrono::Utc::now()
                                .format("%Y-%m-%d %H:%M:%S UTC")
                                .to_string(),
                        );
                        st.error = None;
                    }
                    Err(e) => {
                        st.phase = "Failed".into();
                        st.error = Some(e.clone());
                    }
                }
            }
            if res.is_ok() {
                if let Some((data_dir, cards_db, reading, idx_updater)) = after_sync {
                    // Refresh coverage immediately, then incrementally sync any newly missing printings
                    let d = data_dir.clone();
                    let c = cards_db.clone();
                    let r = reading.clone();
                    let _ = tokio::task::spawn_blocking(move || r.reload(&d, &c)).await;
                    // Only an index that exists is extended: the first build (hours, every
                    // printing's picture) is the admin's button, never a side effect (legacy rule)
                    if reading.health().image_index_count > 0 {
                        let _ = idx_updater.trigger(data_dir, cards_db, reading);
                    } else {
                        tracing::info!("Card data updated; no picture index yet, so none is built (Admin > Card Data & Prices)");
                    }
                }
                if let Some(then) = then {
                    then.await;
                }
            }
        });
        Ok(true)
    }
}

#[derive(Debug, Deserialize)]
struct BulkMeta {
    /// Gzipped JSON Lines: what Scryfall publishes now
    #[serde(default)]
    jsonl_download_uri: Option<String>,
    /// One JSON array: what it used to publish (still taken, as legacy does)
    #[serde(default)]
    download_uri: Option<String>,
    updated_at: Option<String>,
}

/// The cards of a bulk file as Scryfall publishes it: gzipped or not, JSON Lines (one card per
/// line, what it publishes now) or one JSON array (what it used to).
fn parse_bulk(bytes: &[u8]) -> Result<Vec<ScryfallCard>, String> {
    use std::io::Read;
    let mut plain = Vec::new();
    let data: &[u8] = if bytes.starts_with(&[0x1f, 0x8b]) {
        flate2::read::GzDecoder::new(bytes)
            .read_to_end(&mut plain)
            .map_err(|e| format!("unpacking the card data: {e}"))?;
        &plain
    } else {
        bytes
    };
    let start = data.iter().position(|b| !b.is_ascii_whitespace());
    if start.is_some_and(|i| data[i] == b'[') {
        return serde_json::from_slice(data).map_err(|e| format!("JSON parse error: {e}"));
    }
    let mut cards = Vec::new();
    for (n, line) in data.split(|b| *b == b'\n').enumerate() {
        if line.iter().all(|b| b.is_ascii_whitespace()) {
            continue;
        }
        let card = serde_json::from_slice(line).map_err(|e| format!("card data line {}: {e}", n + 1))?;
        cards.push(card);
    }
    Ok(cards)
}

#[derive(Debug, Deserialize)]
pub struct ScryfallCard {
    pub id: String,
    pub oracle_id: Option<String>,
    pub name: String,
    pub flavor_name: Option<String>,
    pub set: Option<String>,
    pub set_name: Option<String>,
    pub collector_number: Option<String>,
    pub rarity: Option<String>,
    pub type_line: Option<String>,
    pub mana_cost: Option<String>,
    pub oracle_text: Option<String>,
    pub colors: Option<Vec<String>>,
    pub color_identity: Option<Vec<String>>,
    pub cmc: Option<f64>,
    pub released_at: Option<String>,
    pub frame: Option<String>,
    pub border_color: Option<String>,
    pub frame_effects: Option<Vec<String>>,
    pub full_art: Option<bool>,
    pub promo_types: Option<Vec<String>>,
    pub finishes: Option<Vec<String>>,
    pub layout: Option<String>,
    pub arena_id: Option<i64>,
    pub legalities: Option<serde_json::Value>,
    pub prices: Option<ScryfallPrices>,
    pub image_uris: Option<ScryfallImages>,
    pub card_faces: Option<Vec<ScryfallFace>>,
}

#[derive(Debug, Deserialize)]
pub struct ScryfallPrices {
    pub usd: Option<String>,
    pub usd_foil: Option<String>,
    pub usd_etched: Option<String>,
    pub eur: Option<String>,
    pub eur_foil: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ScryfallImages {
    pub normal: Option<String>,
    pub large: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ScryfallFace {
    pub image_uris: Option<ScryfallImages>,
    pub oracle_text: Option<String>,
    pub mana_cost: Option<String>,
}

fn parse_price(s: Option<&String>) -> Option<f64> {
    s.and_then(|v| v.parse::<f64>().ok())
}

/// Build a schema-compatible `cards_database.db` atomically from a list of `ScryfallCard`s.
pub fn write_cards_db_atomic(
    target_db: &Path,
    cards: &[ScryfallCard],
    source_updated: Option<&str>,
) -> Result<usize, String> {
    if let Some(parent) = target_db.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = target_db.with_extension("db.sync_tmp");
    let _ = std::fs::remove_file(&tmp);

    let mut conn = Connection::open(&tmp).map_err(|e| format!("open tmp db: {e}"))?;
    conn.execute_batch(
        "PRAGMA synchronous = OFF;
         PRAGMA journal_mode = MEMORY;
         CREATE TABLE card_data_info (
             game TEXT PRIMARY KEY,
             source_updated TEXT,
             downloaded_at TEXT NOT NULL,
             card_count INTEGER
         );
         CREATE TABLE cards (
             id TEXT PRIMARY KEY,
             oracle_id TEXT,
             name TEXT NOT NULL,
             flavor_name TEXT,
             set_code TEXT,
             set_name TEXT,
             collector_number TEXT,
             rarity TEXT,
             price_usd REAL,
             price_usd_foil REAL,
             price_usd_etched REAL,
             price_eur REAL,
             price_eur_foil REAL,
             price REAL,
             price_foil REAL,
             price_etched REAL,
             image_uri TEXT,
             back_image_uri TEXT,
             oracle_text TEXT,
             type_line TEXT,
             colors TEXT,
             mana_cost TEXT,
             color_identity TEXT,
             cmc REAL,
             released_at TEXT,
             frame TEXT,
             border_color TEXT,
             finishes TEXT,
             layout TEXT,
             arena_id INTEGER,
             legalities TEXT,
             frame_effects TEXT,
             full_art INTEGER DEFAULT 0,
             promo_types TEXT
         );",
    )
    .map_err(|e| format!("create schema: {e}"))?;

    let tx = conn.transaction().map_err(|e| format!("begin tx: {e}"))?;
    {
        let mut stmt = tx
            .prepare(
                "INSERT OR REPLACE INTO cards
                    (id, oracle_id, name, flavor_name, set_code, set_name, collector_number, rarity,
                     price_usd, price_usd_foil, price_usd_etched, price_eur, price_eur_foil,
                     price, price_foil, price_etched, image_uri, back_image_uri, oracle_text, type_line,
                     colors, mana_cost, color_identity, cmc, released_at,
                     frame, border_color, finishes, layout, arena_id, legalities,
                     frame_effects, full_art, promo_types)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?9,?10,?11,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27,?28,?29,?30,?31)",
            )
            .map_err(|e| format!("prepare insert: {e}"))?;

        for c in cards {
            let p_usd = parse_price(c.prices.as_ref().and_then(|p| p.usd.as_ref()));
            let p_foil = parse_price(c.prices.as_ref().and_then(|p| p.usd_foil.as_ref()));
            let p_etch = parse_price(c.prices.as_ref().and_then(|p| p.usd_etched.as_ref()));
            let p_eur = parse_price(c.prices.as_ref().and_then(|p| p.eur.as_ref()));
            let p_efoil = parse_price(c.prices.as_ref().and_then(|p| p.eur_foil.as_ref()));

            let image_uri = c
                .image_uris
                .as_ref()
                .and_then(|u| u.normal.as_deref().or(u.large.as_deref()))
                .or_else(|| {
                    c.card_faces
                        .as_ref()
                        .and_then(|f| f.first())
                        .and_then(|f| f.image_uris.as_ref())
                        .and_then(|u| u.normal.as_deref().or(u.large.as_deref()))
                })
                .unwrap_or("");
            let back_image_uri = c
                .card_faces
                .as_ref()
                .and_then(|f| f.get(1))
                .and_then(|f| f.image_uris.as_ref())
                .and_then(|u| u.normal.as_deref().or(u.large.as_deref()))
                .unwrap_or("");
            let oracle_text = c
                .oracle_text
                .as_deref()
                .or_else(|| {
                    c.card_faces
                        .as_ref()
                        .and_then(|f| f.first())
                        .and_then(|f| f.oracle_text.as_deref())
                })
                .unwrap_or("");
            let mana_cost = c
                .mana_cost
                .as_deref()
                .or_else(|| {
                    c.card_faces
                        .as_ref()
                        .and_then(|f| f.first())
                        .and_then(|f| f.mana_cost.as_deref())
                })
                .unwrap_or("");
            let colors = c
                .colors
                .as_ref()
                .map(|v| v.join(","))
                .unwrap_or_default();
            let color_id = c
                .color_identity
                .as_ref()
                .map(|v| v.join(","))
                .unwrap_or_default();
            let finishes_json = c
                .finishes
                .as_ref()
                .and_then(|f| serde_json::to_string(f).ok())
                .unwrap_or_default();
            let legalities_json = c
                .legalities
                .as_ref()
                .and_then(|l| serde_json::to_string(l).ok())
                .unwrap_or_default();

            stmt.execute(params![
                c.id,
                c.oracle_id,
                c.name,
                c.flavor_name,
                c.set,
                c.set_name,
                c.collector_number,
                c.rarity,
                p_usd,
                p_foil,
                p_etch,
                p_eur,
                p_efoil,
                image_uri,
                back_image_uri,
                oracle_text,
                c.type_line,
                colors,
                mana_cost,
                color_id,
                c.cmc,
                c.released_at,
                c.frame,
                c.border_color,
                finishes_json,
                c.layout,
                c.arena_id,
                legalities_json,
                c.frame_effects.as_ref().and_then(|f| serde_json::to_string(f).ok()).unwrap_or_default(),
                c.full_art.unwrap_or(false) as i64,
                c.promo_types.as_ref().and_then(|f| serde_json::to_string(f).ok()).unwrap_or_default(),
            ])
            .map_err(|e| format!("insert card {}: {e}", c.id))?;
        }
    }
    tx.execute(
        "CREATE INDEX idx_cards_name ON cards(LOWER(name));
         CREATE INDEX idx_cards_set_num ON cards(LOWER(set_code), collector_number);",
        [],
    )
    .ok();
    tx.execute(
        "INSERT OR REPLACE INTO card_data_info (game, source_updated, downloaded_at, card_count)
         VALUES ('mtg', ?1, ?2, ?3)",
        params![
            source_updated.unwrap_or(""),
            chrono::Utc::now().to_rfc3339(),
            cards.len() as i64
        ],
    )
    .map_err(|e| format!("write info: {e}"))?;
    tx.commit().map_err(|e| format!("commit: {e}"))?;
    drop(conn);

    // Atomic swap (clean any stale WAL/SHM sidecars)
    let _ = std::fs::remove_file(target_db.with_extension("db-wal"));
    let _ = std::fs::remove_file(target_db.with_extension("db-shm"));
    std::fs::rename(&tmp, target_db).map_err(|e| format!("rename tmp db: {e}"))?;
    Ok(cards.len())
}

async fn run_scryfall_sync(
    target_db: PathBuf,
    status: Arc<Mutex<CatalogSyncStatus>>,
    bulk_url: &str,
) -> Result<usize, String> {
    let client = reqwest::Client::builder()
        .user_agent("card-scanner-rs/0.1")
        .build()
        .map_err(|e| e.to_string())?;

    let meta: BulkMeta = client
        .get(bulk_url)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| format!("Scryfall bulk metadata failed: {e}"))?
        .error_for_status()
        .map_err(|e| format!("Scryfall HTTP error: {e}"))?
        .json()
        .await
        .map_err(|e| format!("invalid bulk metadata JSON: {e}"))?;

    let download = meta
        .jsonl_download_uri
        .clone()
        .or_else(|| meta.download_uri.clone())
        .ok_or("Scryfall's bulk data description names no file to download")?;
    status.lock().unwrap().phase = "Downloading Scryfall's card data...".into();
    let bytes = client
        .get(&download)
        .send()
        .await
        .map_err(|e| format!("download failed: {e}"))?
        .error_for_status()
        .map_err(|e| format!("download HTTP error: {e}"))?
        .bytes()
        .await
        .map_err(|e| format!("read body failed: {e}"))?;

    status.lock().unwrap().phase = "Parsing & building SQLite index...".into();
    let updated_at = meta.updated_at;
    tokio::task::spawn_blocking(move || {
        let cards = parse_bulk(&bytes)?;
        write_cards_db_atomic(&target_db, &cards, updated_at.as_deref())
    })
    .await
    .map_err(|e| format!("sync worker panicked: {e}"))?
}

#[cfg(test)]
mod bulk_tests {
    use super::parse_bulk;
    use std::io::Write;

    const BOLT: &str = r#"{"id":"c-bolt","name":"Lightning Bolt","set":"sta","set_name":"Mystical Archive","collector_number":"42","rarity":"rare","finishes":["nonfoil"],"prices":{"usd":"2.50"}}"#;
    const SOL: &str = r#"{"id":"c-sol","name":"Sol Ring","set":"cmd","set_name":"Commander","collector_number":"1","rarity":"uncommon","finishes":["nonfoil"],"prices":{}}"#;

    fn gz(text: &str) -> Vec<u8> {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(text.as_bytes()).unwrap();
        e.finish().unwrap()
    }

    #[test]
    fn the_card_data_reads_as_scryfall_publishes_it() {
        let lines = format!("{BOLT}\n{SOL}\n");
        let array = format!("[{BOLT},\n{SOL}]");
        for (what, bytes) in [
            ("gzipped JSON Lines (now)", gz(&lines)),
            ("JSON Lines", lines.clone().into_bytes()),
            ("a JSON array (before)", array.clone().into_bytes()),
            ("a gzipped JSON array", gz(&array)),
        ] {
            let cards = parse_bulk(&bytes).unwrap_or_else(|e| panic!("{what}: {e}"));
            assert_eq!(cards.len(), 2, "{what}");
        }
        assert!(parse_bulk(format!("{BOLT}\nnot a card\n").as_bytes()).unwrap_err().contains("line 2"));
    }
}
