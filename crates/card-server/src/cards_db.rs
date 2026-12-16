use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize)]
pub struct CardInfo {
    pub id: String,
    pub name: String,
    pub set_code: String,
    pub set_name: String,
    pub collector_number: String,
    pub rarity: String,
    pub type_line: String,
    pub mana_cost: String,
    pub colors: String,
    pub color_identity: String,
    pub cmc: Option<f64>,
    pub price_usd: Option<f64>,
    pub price_usd_foil: Option<f64>,
    pub price_usd_etched: Option<f64>,
    pub image_uri: String,
    pub oracle_text: String,
    pub released_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CatalogStats {
    pub available: bool,
    pub card_count: i64,
    pub set_count: i64,
}

/// Shared read-only handle to `data/cards_database.db` (Scryfall catalog).
#[derive(Clone)]
pub struct CardsDb {
    path: PathBuf,
}

impl CardsDb {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn open_ro(&self) -> Option<Connection> {
        if !self.path.is_file() {
            return None;
        }
        let conn = Connection::open_with_flags(
            &self.path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .ok()?;
        let _ = conn.busy_timeout(std::time::Duration::from_secs(3));
        Some(conn)
    }

    pub fn stats(&self) -> CatalogStats {
        let Some(conn) = self.open_ro() else {
            return CatalogStats {
                available: false,
                card_count: 0,
                set_count: 0,
            };
        };
        let card_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM cards", [], |r| r.get(0))
            .unwrap_or(0);
        let set_count: i64 = conn
            .query_row("SELECT COUNT(DISTINCT set_code) FROM cards", [], |r| r.get(0))
            .unwrap_or(0);
        CatalogStats {
            available: card_count > 0,
            card_count,
            set_count,
        }
    }

    pub fn get_by_id(&self, id: &str) -> Option<CardInfo> {
        let conn = self.open_ro()?;
        conn.query_row(
            "SELECT id, name, COALESCE(set_code,''), COALESCE(set_name,''), COALESCE(collector_number,''),
                    COALESCE(rarity,''), COALESCE(type_line,''), COALESCE(mana_cost,''),
                    COALESCE(colors,''), COALESCE(color_identity,''), cmc,
                    COALESCE(price, price_usd), COALESCE(price_foil, price_usd_foil), COALESCE(price_etched, price_usd_etched),
                    COALESCE(image_uri,''), COALESCE(oracle_text,''), COALESCE(released_at,'')
             FROM cards WHERE id = ?1",
            params![id],
            row_to_card,
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn get_by_set_number(&self, set_code: &str, collector_number: &str) -> Option<CardInfo> {
        let conn = self.open_ro()?;
        let sc = set_code.trim().to_ascii_lowercase();
        let cn = collector_number.trim();
        let cn_stripped = cn.trim_start_matches('0');
        conn.query_row(
            "SELECT id, name, COALESCE(set_code,''), COALESCE(set_name,''), COALESCE(collector_number,''),
                    COALESCE(rarity,''), COALESCE(type_line,''), COALESCE(mana_cost,''),
                    COALESCE(colors,''), COALESCE(color_identity,''), cmc,
                    COALESCE(price, price_usd), COALESCE(price_foil, price_usd_foil), COALESCE(price_etched, price_usd_etched),
                    COALESCE(image_uri,''), COALESCE(oracle_text,''), COALESCE(released_at,'')
             FROM cards
             WHERE LOWER(set_code) = ?1 AND (collector_number = ?2 OR collector_number = ?3)
             LIMIT 1",
            params![sc, cn, cn_stripped],
            row_to_card,
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn search(&self, query: &str, set_code: Option<&str>, limit: usize) -> Vec<CardInfo> {
        let Some(conn) = self.open_ro() else {
            return Vec::new();
        };
        let q = query.trim();
        let lim = limit.clamp(1, 100) as i64;
        let like = format!("%{}%", q.to_ascii_lowercase());
        let prefix = format!("{}%", q.to_ascii_lowercase());

        if let Some(sc) = set_code.map(str::trim).filter(|s| !s.is_empty()) {
            let sc_low = sc.to_ascii_lowercase();
            let mut stmt = match conn.prepare(
                "SELECT id, name, COALESCE(set_code,''), COALESCE(set_name,''), COALESCE(collector_number,''),
                        COALESCE(rarity,''), COALESCE(type_line,''), COALESCE(mana_cost,''),
                        COALESCE(colors,''), COALESCE(color_identity,''), cmc,
                        COALESCE(price, price_usd), COALESCE(price_foil, price_usd_foil), COALESCE(price_etched, price_usd_etched),
                        COALESCE(image_uri,''), COALESCE(oracle_text,''), COALESCE(released_at,'')
                 FROM cards
                 WHERE LOWER(set_code) = ?1
                   AND (?2 = '' OR LOWER(name) LIKE ?3 OR LOWER(COALESCE(flavor_name,'')) LIKE ?3 OR collector_number = ?2)
                 ORDER BY CASE WHEN LOWER(name) LIKE ?4 THEN 0 ELSE 1 END, released_at DESC, name ASC
                 LIMIT ?5",
            ) {
                Ok(s) => s,
                Err(_) => return Vec::new(),
            };
            stmt.query_map(params![sc_low, q, like, prefix, lim], row_to_card)
                .ok()
                .map(|rows| rows.flatten().collect())
                .unwrap_or_default()
        } else if q.is_empty() {
            let mut stmt = match conn.prepare(
                "SELECT id, name, COALESCE(set_code,''), COALESCE(set_name,''), COALESCE(collector_number,''),
                        COALESCE(rarity,''), COALESCE(type_line,''), COALESCE(mana_cost,''),
                        COALESCE(colors,''), COALESCE(color_identity,''), cmc,
                        COALESCE(price, price_usd), COALESCE(price_foil, price_usd_foil), COALESCE(price_etched, price_usd_etched),
                        COALESCE(image_uri,''), COALESCE(oracle_text,''), COALESCE(released_at,'')
                 FROM cards
                 ORDER BY released_at DESC, name ASC
                 LIMIT ?1",
            ) {
                Ok(s) => s,
                Err(_) => return Vec::new(),
            };
            stmt.query_map(params![lim], row_to_card)
                .ok()
                .map(|rows| rows.flatten().collect())
                .unwrap_or_default()
        } else {
            let mut stmt = match conn.prepare(
                "SELECT id, name, COALESCE(set_code,''), COALESCE(set_name,''), COALESCE(collector_number,''),
                        COALESCE(rarity,''), COALESCE(type_line,''), COALESCE(mana_cost,''),
                        COALESCE(colors,''), COALESCE(color_identity,''), cmc,
                        COALESCE(price, price_usd), COALESCE(price_foil, price_usd_foil), COALESCE(price_etched, price_usd_etched),
                        COALESCE(image_uri,''), COALESCE(oracle_text,''), COALESCE(released_at,'')
                 FROM cards
                 WHERE LOWER(name) LIKE ?1 OR LOWER(COALESCE(flavor_name,'')) LIKE ?1
                 ORDER BY CASE WHEN LOWER(name) = ?2 THEN 0 WHEN LOWER(name) LIKE ?3 THEN 1 ELSE 2 END,
                          released_at DESC, name ASC
                 LIMIT ?4",
            ) {
                Ok(s) => s,
                Err(_) => return Vec::new(),
            };
            stmt.query_map(params![like, q.to_ascii_lowercase(), prefix, lim], row_to_card)
                .ok()
                .map(|rows| rows.flatten().collect())
                .unwrap_or_default()
        }
    }

    /// Batch lookup of `CardInfo` by Scryfall card IDs (for enriching inventory & deck rows).
    pub fn lookup_many(&self, ids: &[String]) -> HashMap<String, CardInfo> {
        let mut out = HashMap::new();
        if ids.is_empty() {
            return out;
        }
        let Some(conn) = self.open_ro() else {
            return out;
        };
        let mut stmt = match conn.prepare(
            "SELECT id, name, COALESCE(set_code,''), COALESCE(set_name,''), COALESCE(collector_number,''),
                    COALESCE(rarity,''), COALESCE(type_line,''), COALESCE(mana_cost,''),
                    COALESCE(colors,''), COALESCE(color_identity,''), cmc,
                    COALESCE(price, price_usd), COALESCE(price_foil, price_usd_foil), COALESCE(price_etched, price_usd_etched),
                    COALESCE(image_uri,''), COALESCE(oracle_text,''), COALESCE(released_at,'')
             FROM cards WHERE id = ?1",
        ) {
            Ok(s) => s,
            Err(_) => return out,
        };
        for id in ids {
            if out.contains_key(id) {
                continue;
            }
            if let Ok(Some(card)) = stmt.query_row(params![id], row_to_card).optional() {
                out.insert(id.clone(), card);
            }
        }
        out
    }

    pub fn price_for_finish(card: &CardInfo, finish: &str) -> Option<f64> {
        match finish.to_ascii_lowercase().as_str() {
            "foil" => card.price_usd_foil.or(card.price_usd),
            "etched" => card
                .price_usd_etched
                .or(card.price_usd_foil)
                .or(card.price_usd),
            _ => card.price_usd,
        }
    }
}

fn row_to_card(r: &rusqlite::Row<'_>) -> rusqlite::Result<CardInfo> {
    Ok(CardInfo {
        id: r.get(0)?,
        name: r.get(1)?,
        set_code: r.get(2)?,
        set_name: r.get(3)?,
        collector_number: r.get(4)?,
        rarity: r.get(5)?,
        type_line: r.get(6)?,
        mana_cost: r.get(7)?,
        colors: r.get(8)?,
        color_identity: r.get(9)?,
        cmc: r.get(10)?,
        price_usd: r.get(11)?,
        price_usd_foil: r.get(12)?,
        price_usd_etched: r.get(13)?,
        image_uri: r.get(14)?,
        oracle_text: r.get(15)?,
        released_at: r.get(16)?,
    })
}
