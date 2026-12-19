use crate::cards_db::name_key;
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
    #[serde(default)]
    pub keywords: Option<Vec<String>>,
    /// Where the printing is played: ["paper", "arena", "mtgo"]
    #[serde(default)]
    pub games: Option<Vec<String>>,
    #[serde(default)]
    pub power: Option<String>,
    #[serde(default)]
    pub toughness: Option<String>,
    #[serde(default)]
    pub loyalty: Option<String>,
    #[serde(default)]
    pub defense: Option<String>,
    /// The mana it can make (a mana creature, a rock, a land)
    #[serde(default)]
    pub produced_mana: Option<Vec<String>>,
    /// Its rank by how many EDHREC decks play it (1 = the most played)
    #[serde(default)]
    pub edhrec_rank: Option<i64>,
    /// A Commander "Game Changer" (the brackets)
    #[serde(default)]
    pub game_changer: Option<bool>,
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
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub oracle_id: Option<String>,
    #[serde(default)]
    pub type_line: Option<String>,
    #[serde(default)]
    pub cmc: Option<f64>,
    #[serde(default)]
    pub colors: Option<Vec<String>>,
    #[serde(default)]
    pub power: Option<String>,
    #[serde(default)]
    pub toughness: Option<String>,
    #[serde(default)]
    pub loyalty: Option<String>,
    #[serde(default)]
    pub defense: Option<String>,
}

/// A name whose first part comes again, cut where it does: Scryfall's name of a reversible
/// printing ("Ajani Goldmane // Ajani Goldmane" -> "Ajani Goldmane"); None for any other name.
pub fn unrepeated_name(name: &str) -> Option<String> {
    let parts: Vec<&str> = name.split(" // ").collect();
    let first = parts.first().copied().unwrap_or("");
    if first.is_empty() {
        return None;
    }
    let again = parts.iter().skip(1).position(|p| *p == first)?;
    Some(parts[..again + 1].join(" // "))
}

/// A card as the card data keeps it, with what Scryfall keeps on its faces brought up
/// (the legacy importer's `_reversible_as_its_card` and `_face_fields`):
/// - a reversible printing (Secret Lair: the same card on both sides) is the card it is: its
///   name up to where the first part comes again, the front face's type, cost, text ...
/// - a card with faces (adventure, split, transform, modal): the rules text and mana cost of its
///   faces joined with " // " when the card has none of its own; the front face's colours,
///   power, toughness, loyalty and defense
struct Fields {
    name: String,
    type_line: Option<String>,
    cmc: Option<f64>,
    oracle_text: Option<String>,
    mana_cost: Option<String>,
    colors: Vec<String>,
    power: Option<String>,
    toughness: Option<String>,
    loyalty: Option<String>,
    defense: Option<String>,
    oracle_id: Option<String>,
}

fn card_fields(c: &ScryfallCard) -> Fields {
    let faces: &[ScryfallFace] = c.card_faces.as_deref().unwrap_or(&[]);
    let front = faces.first();
    let reversible = c.layout.as_deref() == Some("reversible_card") && front.is_some();
    let name = if reversible {
        unrepeated_name(&c.name)
            .or_else(|| front.and_then(|f| f.name.clone()))
            .unwrap_or_else(|| c.name.clone())
    } else {
        c.name.clone()
    };
    let joined = |own: &Option<String>, pick: fn(&ScryfallFace) -> Option<&String>| -> Option<String> {
        if own.is_some() {
            return own.clone();
        }
        let parts: Vec<&str> = faces.iter().filter_map(pick).map(String::as_str).filter(|t| !t.is_empty()).collect();
        (!parts.is_empty()).then(|| parts.join(" // "))
    };
    let from_front = |own: &Option<String>, pick: fn(&ScryfallFace) -> Option<&String>| -> Option<String> {
        own.clone().or_else(|| front.and_then(pick).cloned())
    };
    Fields {
        name,
        type_line: if reversible { from_front(&c.type_line, |f| f.type_line.as_ref()) } else { c.type_line.clone() },
        cmc: c.cmc.or_else(|| if reversible { front.and_then(|f| f.cmc) } else { None }),
        // A reversible printing is its front face's card (the back is the same card again)
        oracle_text: if reversible {
            from_front(&c.oracle_text, |f| f.oracle_text.as_ref())
        } else {
            joined(&c.oracle_text, |f| f.oracle_text.as_ref())
        },
        mana_cost: if reversible {
            from_front(&c.mana_cost, |f| f.mana_cost.as_ref())
        } else {
            joined(&c.mana_cost, |f| f.mana_cost.as_ref())
        },
        colors: c.colors.clone().or_else(|| front.and_then(|f| f.colors.clone())).unwrap_or_default(),
        power: from_front(&c.power, |f| f.power.as_ref()),
        toughness: from_front(&c.toughness, |f| f.toughness.as_ref()),
        loyalty: from_front(&c.loyalty, |f| f.loyalty.as_ref()),
        defense: from_front(&c.defense, |f| f.defense.as_ref()),
        oracle_id: c.oracle_id.clone().or_else(|| front.and_then(|f| f.oracle_id.clone())),
    }
}

/// A list as the legacy card data writes it (Python's `json.dumps`): `["W", "U"]`, `[]`
fn py_list(items: &[String]) -> String {
    let parts: Vec<String> = items.iter().map(|i| serde_json::Value::String(i.clone()).to_string()).collect();
    format!("[{}]", parts.join(", "))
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
             name TEXT NOT NULL,
             flavor_name TEXT,
             set_code TEXT,
             set_name TEXT,
             collector_number TEXT,
             rarity TEXT,
             price_usd REAL,
             price_usd_foil REAL,
             image_uri TEXT,
             oracle_text TEXT,
             type_line TEXT,
             colors TEXT,
             mana_cost TEXT,
             border_color TEXT,
             frame TEXT,
             frame_effects TEXT,
             full_art INTEGER DEFAULT 0,
             promo_types TEXT,
             finishes TEXT,
             released_at TEXT,
             name_search TEXT,
             flavor_search TEXT,
             oracle_id TEXT,
             cmc REAL,
             color_identity TEXT,
             legalities TEXT,
             keywords TEXT,
             price_usd_etched REAL,
             price_eur REAL,
             price_eur_foil REAL,
             price REAL,
             price_foil REAL,
             price_etched REAL,
             games TEXT,
             power TEXT,
             toughness TEXT,
             loyalty TEXT,
             defense TEXT,
             produced_mana TEXT,
             edhrec_rank INTEGER,
             layout TEXT,
             game_changer INTEGER DEFAULT 0,
             arena_id INTEGER,
             face_name_search TEXT,
             back_image_uri TEXT
         );",
    )
    .map_err(|e| format!("create schema: {e}"))?;

    let tx = conn.transaction().map_err(|e| format!("begin tx: {e}"))?;
    let inserted = {
        let mut stmt = tx
            .prepare(
                "INSERT OR REPLACE INTO cards
                    (id, name, flavor_name, set_code, set_name, collector_number, rarity,
                     price_usd, price_usd_foil, image_uri, oracle_text, type_line, colors, mana_cost,
                     border_color, frame, frame_effects, full_art, promo_types, finishes, released_at,
                     name_search, flavor_search, oracle_id, cmc, color_identity, legalities, keywords,
                     price_usd_etched, price_eur, price_eur_foil, price, price_foil, price_etched,
                     games, power, toughness, loyalty, defense, produced_mana, edhrec_rank, layout,
                     game_changer, arena_id, face_name_search, back_image_uri)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,
                         ?22,?23,?24,?25,?26,?27,?28,?29,?30,?31,?8,?9,?29,?32,?33,?34,?35,?36,?37,?38,
                         ?39,?40,?41,?42,?43)",
            )
            .map_err(|e| format!("prepare insert: {e}"))?;

        // JSON arrays as the legacy card data keeps them ('["W","U"]', '[]')
        let mut inserted = 0usize;
        let list = |v: &Option<Vec<String>>| py_list(v.as_deref().unwrap_or(&[]));
        for c in cards {
            // Art cards stay out: their own "cards", with no collector line to read
            if c.layout.as_deref() == Some("art_series") {
                continue;
            }
            let f = card_fields(c);
            let p_usd = parse_price(c.prices.as_ref().and_then(|p| p.usd.as_ref()));
            let p_foil = parse_price(c.prices.as_ref().and_then(|p| p.usd_foil.as_ref()));
            let p_etch = parse_price(c.prices.as_ref().and_then(|p| p.usd_etched.as_ref()));
            let p_eur = parse_price(c.prices.as_ref().and_then(|p| p.eur.as_ref()));
            let p_efoil = parse_price(c.prices.as_ref().and_then(|p| p.eur_foil.as_ref()));

            let faces = c.card_faces.as_deref().unwrap_or(&[]);
            let face_image = |i: usize| {
                faces
                    .get(i)
                    .and_then(|f| f.image_uris.as_ref())
                    .and_then(|u| u.normal.as_deref().or(u.large.as_deref()))
            };
            let image_uri = c
                .image_uris
                .as_ref()
                .and_then(|u| u.normal.as_deref().or(u.large.as_deref()))
                .or_else(|| face_image(0))
                .unwrap_or("");
            // The back face's picture: only a two-sided card's (one with no picture of its own)
            let back_image_uri = if c.image_uris.is_none() {
                face_image(1).filter(|b| *b != image_uri)
            } else {
                None
            };
            // Only the formats a card is not "not_legal" in ('{}': a card legal nowhere, a token)
            let legalities_json = match c.legalities.as_ref().and_then(|l| l.as_object()) {
                Some(map) => {
                    let kept: Vec<String> = map
                        .iter()
                        .filter(|(_, v)| v.as_str() != Some("not_legal"))
                        .map(|(k, v)| format!("{}: {}", serde_json::Value::String(k.clone()), v))
                        .collect();
                    format!("{{{}}}", kept.join(", "))
                }
                None => "{}".to_string(),
            };
            let flavor = c.flavor_name.as_deref().unwrap_or("");
            let front_name = f.name.split(" // ").next().unwrap_or(&f.name).to_string();

            stmt.execute(params![
                c.id,
                f.name,
                c.flavor_name,
                c.set,
                c.set_name,
                c.collector_number,
                c.rarity,
                p_usd,
                p_foil,
                image_uri,
                f.oracle_text,
                f.type_line,
                py_list(&f.colors),
                f.mana_cost,
                c.border_color,
                c.frame,
                list(&c.frame_effects),
                c.full_art.unwrap_or(false) as i64,
                list(&c.promo_types),
                list(&c.finishes),
                c.released_at,
                name_key(&f.name),
                (!flavor.is_empty()).then(|| name_key(flavor)),
                f.oracle_id,
                f.cmc,
                list(&c.color_identity),
                legalities_json,
                list(&c.keywords),
                p_etch,
                p_eur,
                p_efoil,
                list(&c.games),
                f.power,
                f.toughness,
                f.loyalty,
                f.defense,
                c.produced_mana.as_ref().filter(|m| !m.is_empty()).map(|m| py_list(m)),
                c.edhrec_rank,
                c.layout,
                c.game_changer.unwrap_or(false) as i64,
                c.arena_id,
                name_key(&front_name),
                back_image_uri,
            ])
            .map_err(|e| format!("insert card {}: {e}", c.id))?;
            inserted += 1;
        }
        inserted
    };
    // The legacy card data's indexes, and the ones this server's look-ups (LOWER(...)) use
    tx.execute_batch(
        "CREATE INDEX idx_card_name ON cards(name COLLATE NOCASE);
         CREATE INDEX idx_card_flavor_name ON cards(flavor_name COLLATE NOCASE);
         CREATE INDEX idx_card_name_search ON cards(name_search);
         CREATE INDEX idx_card_flavor_search ON cards(flavor_search);
         CREATE INDEX idx_card_set_number ON cards(set_code, collector_number);
         CREATE INDEX idx_card_oracle ON cards(oracle_id);
         CREATE INDEX idx_card_face_name_search ON cards(face_name_search);
         CREATE INDEX idx_cards_name ON cards(LOWER(name));
         CREATE INDEX idx_cards_set_num ON cards(LOWER(set_code), collector_number);",
    )
    .map_err(|e| format!("create indexes: {e}"))?;
    tx.execute(
        "INSERT OR REPLACE INTO card_data_info (game, source_updated, downloaded_at, card_count)
         VALUES ('mtg', ?1, ?2, ?3)",
        params![
            source_updated.unwrap_or(""),
            chrono::Utc::now().to_rfc3339(),
            inserted as i64
        ],
    )
    .map_err(|e| format!("write info: {e}"))?;
    tx.commit().map_err(|e| format!("commit: {e}"))?;
    drop(conn);

    // Atomic swap (clean any stale WAL/SHM sidecars)
    let _ = std::fs::remove_file(target_db.with_extension("db-wal"));
    let _ = std::fs::remove_file(target_db.with_extension("db-shm"));
    std::fs::rename(&tmp, target_db).map_err(|e| format!("rename tmp db: {e}"))?;
    Ok(inserted)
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

#[cfg(test)]
mod import_shape_tests {
    use super::*;

    /// Made-up cards of each kind the legacy importer treats on its own
    const CARDS: &str = r#"[
      {"id":"dfc","name":"Delver of Secrets // Insectile Aberration","layout":"transform","set":"isd","collector_number":"51",
       "rarity":"common","type_line":"Creature — Human Wizard // Creature — Human Insect","cmc":1.0,"color_identity":["U"],
       "games":["paper","mtgo"],"keywords":["Flying","Transform"],"finishes":["nonfoil","foil"],"edhrec_rank":900,
       "legalities":{"modern":"legal","standard":"not_legal","pauper":"legal"},
       "card_faces":[{"name":"Delver of Secrets","oracle_text":"Look at the top card.","mana_cost":"{U}","colors":["U"],"power":"1","toughness":"1",
                      "image_uris":{"normal":"https://img/front.jpg"}},
                     {"name":"Insectile Aberration","oracle_text":"Flying","mana_cost":"","colors":["U"],"power":"3","toughness":"2",
                      "image_uris":{"normal":"https://img/back.jpg"}}]},
      {"id":"rev","name":"Ajani Goldmane // Ajani Goldmane","layout":"reversible_card","set":"sld","collector_number":"1",
       "rarity":"rare","color_identity":["W"],"legalities":{"commander":"legal"},
       "card_faces":[{"name":"Ajani Goldmane","type_line":"Legendary Planeswalker — Ajani","cmc":4.0,"mana_cost":"{2}{W}{W}",
                      "oracle_text":"+1: You gain 2 life.","colors":["W"],"loyalty":"4","oracle_id":"o-ajani",
                      "image_uris":{"normal":"https://img/a1.jpg"}},
                     {"name":"Ajani Goldmane","type_line":"Legendary Planeswalker — Ajani","cmc":4.0,"mana_cost":"{2}{W}{W}",
                      "oracle_text":"+1: You gain 2 life.","colors":["W"],"loyalty":"4","image_uris":{"normal":"https://img/a2.jpg"}}]},
      {"id":"split","name":"Fire // Ice","layout":"split","set":"mh2","collector_number":"290","rarity":"uncommon",
       "type_line":"Instant // Instant","cmc":4.0,"colors":["R","U"],"color_identity":["R","U"],"mana_cost":"{1}{R} // {1}{U}",
       "image_uris":{"normal":"https://img/fireice.jpg"},"legalities":{"modern":"legal"},
       "card_faces":[{"name":"Fire","oracle_text":"Fire deals 2 damage.","mana_cost":"{1}{R}"},
                     {"name":"Ice","oracle_text":"Tap target permanent.","mana_cost":"{1}{U}"}]},
      {"id":"tok","name":"Soldier","layout":"token","set":"tm21","collector_number":"2","rarity":"common",
       "type_line":"Token Creature — Soldier","colors":["W"],"legalities":{"standard":"not_legal","modern":"not_legal"}},
      {"id":"acc","name":"Éowyn, Lady of Rohan","flavor_name":"Æther Ødin","set":"ltr","collector_number":"10","rarity":"uncommon",
       "type_line":"Legendary Creature — Human Noble","colors":["W"],"color_identity":["W"],"produced_mana":[],"game_changer":true,
       "legalities":{"commander":"legal"},"image_uris":{"normal":"https://img/eowyn.jpg"}},
      {"id":"art","name":"Delver of Secrets // Delver of Secrets","layout":"art_series","set":"aisd","collector_number":"1"},
      {"id":"elf","name":"Llanowar Elves","set":"dom","collector_number":"168","rarity":"common","type_line":"Creature — Elf Druid",
       "colors":["G"],"color_identity":["G"],"produced_mana":["G"],"power":"1","toughness":"1","games":["paper","arena"],
       "legalities":{"historic":"legal","timeless":"legal"},"image_uris":{"normal":"https://img/elf.jpg"}}
    ]"#;

    #[test]
    fn the_card_data_is_written_as_the_legacy_importer_wrote_it() {
        let dir = std::env::temp_dir().join(format!("card-import-shape-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let db = dir.join("cards_database.db");
        let cards: Vec<ScryfallCard> = serde_json::from_str(CARDS).unwrap();
        assert_eq!(write_cards_db_atomic(&db, &cards, None).unwrap(), 6, "the art card stays out");
        let conn = Connection::open(&db).unwrap();
        let row = |id: &str, cols: &str| -> Vec<Option<String>> {
            let n = cols.split(',').count();
            conn.query_row(&format!("SELECT {cols} FROM cards WHERE id = ?1"), [id], |r| {
                (0..n).map(|i| r.get::<_, Option<rusqlite::types::Value>>(i).map(|v| match v {
                    Some(rusqlite::types::Value::Text(t)) => Some(t),
                    Some(rusqlite::types::Value::Integer(i)) => Some(i.to_string()),
                    Some(rusqlite::types::Value::Real(f)) => Some(f.to_string()),
                    _ => None,
                })).collect()
            })
            .unwrap()
        };
        let s = |v: &str| Some(v.to_string());
        // A transforming card: the faces' texts joined, the front's colours / power, the back picture
        assert_eq!(
            row("dfc", "oracle_text,mana_cost,colors,power,toughness,back_image_uri,image_uri,face_name_search,name_search,games,keywords,legalities,edhrec_rank"),
            vec![s("Look at the top card. // Flying"), s("{U}"), s(r#"["U"]"#), s("1"), s("1"), s("https://img/back.jpg"),
                 s("https://img/front.jpg"), s("delver of secrets"), s("delver of secrets // insectile aberration"),
                 s(r#"["paper", "mtgo"]"#), s(r#"["Flying", "Transform"]"#), s(r#"{"modern": "legal", "pauper": "legal"}"#), s("900")]
        );
        // A reversible printing: the card it is, its front face's fields; its other side's art as the back
        assert_eq!(
            row("rev", "name,type_line,cmc,mana_cost,oracle_text,colors,loyalty,oracle_id,back_image_uri,face_name_search"),
            vec![s("Ajani Goldmane"), s("Legendary Planeswalker — Ajani"), s("4"), s("{2}{W}{W}"), s("+1: You gain 2 life."),
                 s(r#"["W"]"#), s("4"), s("o-ajani"), s("https://img/a2.jpg"), s("ajani goldmane")]
        );
        // A split card keeps its own cost; its text is the halves'
        assert_eq!(row("split", "oracle_text,mana_cost,colors,back_image_uri"),
                   vec![s("Fire deals 2 damage. // Tap target permanent."), s("{1}{R} // {1}{U}"), s(r#"["R", "U"]"#), None]);
        // A token: legal nowhere ('{}': the deck search leaves it out), no games known ('[]')
        assert_eq!(row("tok", "legalities,games,color_identity,produced_mana,game_changer"),
                   vec![s("{}"), s("[]"), s("[]"), None, s("0")]);
        // Accents and Æ in the search keys; a Game Changer
        assert_eq!(row("acc", "name_search,flavor_search,face_name_search,game_changer,produced_mana"),
                   vec![s("eowyn, lady of rohan"), s("aether ødin"), s("eowyn, lady of rohan"), s("1"), None]);
        assert_eq!(row("elf", "produced_mana,power,games,price,price_foil"), vec![s(r#"["G"]"#), s("1"), s(r#"["paper", "arena"]"#), None, None]);
        let indexes: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'index' AND tbl_name = 'cards' AND name LIKE 'idx_%'")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .flatten()
            .collect();
        for wanted in ["idx_card_name_search", "idx_card_flavor_search", "idx_card_face_name_search", "idx_card_set_number", "idx_card_oracle", "idx_cards_name", "idx_cards_set_num"] {
            assert!(indexes.iter().any(|i| i == wanted), "{wanted} missing: {indexes:?}");
        }
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_reversible_name_is_cut_where_it_comes_again() {
        assert_eq!(unrepeated_name("Ajani Goldmane // Ajani Goldmane").as_deref(), Some("Ajani Goldmane"));
        assert_eq!(unrepeated_name("Bloomvine Regent // Claim Territory // Bloomvine Regent").as_deref(), Some("Bloomvine Regent // Claim Territory"));
        assert_eq!(unrepeated_name("Fire // Ice"), None);
        assert_eq!(unrepeated_name("Llanowar Elves"), None);
    }
}

#[cfg(test)]
mod name_key_tests {
    use crate::cards_db::name_key;

    #[test]
    fn the_name_key_is_the_legacy_card_data_s() {
        assert_eq!(name_key("Éowyn, Lady of Rohan"), "eowyn, lady of rohan");
        assert_eq!(name_key("Æther Vial"), "aether vial");
        assert_eq!(name_key("Lim-Dûl's Vault"), "lim-dul's vault");
        assert_eq!(name_key("Fíli, Cunning Dwarf"), "fili, cunning dwarf");
        assert_eq!(name_key("  Delver of Secrets // Insectile Aberration "), "delver of secrets // insectile aberration");
        assert_eq!(name_key("Ødin"), "ødin", "no decomposition: kept, as Python's NFD keeps it");
        assert_eq!(name_key("e\u{301}"), "e", "an accent written apart");
    }
}
