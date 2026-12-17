use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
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
    pub back_image_uri: String,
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

    fn select_cols(conn: &Connection) -> &'static str {
        let has_back = conn
            .prepare("PRAGMA table_info(cards)")
            .ok()
            .and_then(|mut st| {
                st.query_map([], |r| r.get::<_, String>(1))
                    .ok()
                    .map(|rows| rows.flatten().any(|c| c == "back_image_uri"))
            })
            .unwrap_or(false);
        if has_back {
            "id, name, COALESCE(set_code,''), COALESCE(set_name,''), COALESCE(collector_number,''),
             COALESCE(rarity,''), COALESCE(type_line,''), COALESCE(mana_cost,''),
             COALESCE(colors,''), COALESCE(color_identity,''), cmc,
             COALESCE(price, price_usd), COALESCE(price_foil, price_usd_foil), COALESCE(price_etched, price_usd_etched),
             COALESCE(image_uri,''), COALESCE(back_image_uri,''), COALESCE(oracle_text,''), COALESCE(released_at,'')"
        } else {
            "id, name, COALESCE(set_code,''), COALESCE(set_name,''), COALESCE(collector_number,''),
             COALESCE(rarity,''), COALESCE(type_line,''), COALESCE(mana_cost,''),
             COALESCE(colors,''), COALESCE(color_identity,''), cmc,
             COALESCE(price, price_usd), COALESCE(price_foil, price_usd_foil), COALESCE(price_etched, price_usd_etched),
             COALESCE(image_uri,''), '', COALESCE(oracle_text,''), COALESCE(released_at,'')"
        }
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
        let cols = Self::select_cols(&conn);
        conn.query_row(
            &format!("SELECT {cols} FROM cards WHERE id = ?1"),
            params![id],
            row_to_card,
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn get_by_set_number(&self, set_code: &str, collector_number: &str) -> Option<CardInfo> {
        let conn = self.open_ro()?;
        let cols = Self::select_cols(&conn);
        let sc = set_code.trim().to_ascii_lowercase();
        let cn = collector_number.trim();
        let cn_stripped = cn.trim_start_matches('0');
        conn.query_row(
            &format!(
                "SELECT {cols} FROM cards
                 WHERE LOWER(set_code) = ?1 AND (collector_number = ?2 OR collector_number = ?3)
                 LIMIT 1"
            ),
            params![sc, cn, cn_stripped],
            row_to_card,
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn get_printings_by_name(&self, name: &str, limit: usize) -> Vec<CardInfo> {
        let Some(conn) = self.open_ro() else {
            return Vec::new();
        };
        let cols = Self::select_cols(&conn);
        let lim = limit.clamp(1, 200) as i64;
        let low = name.trim().to_ascii_lowercase();
        let mut stmt = match conn.prepare(&format!(
            "SELECT {cols} FROM cards
             WHERE LOWER(name) = ?1
             ORDER BY released_at DESC, set_code ASC, collector_number ASC
             LIMIT ?2"
        )) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        stmt.query_map(params![low, lim], row_to_card)
            .ok()
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    pub fn search(&self, query: &str, set_code: Option<&str>, limit: usize) -> Vec<CardInfo> {
        let Some(conn) = self.open_ro() else {
            return Vec::new();
        };
        let cols = Self::select_cols(&conn);
        let q = query.trim();
        let lim = limit.clamp(1, 100) as i64;
        let like = format!("%{}%", q.to_ascii_lowercase());
        let prefix = format!("{}%", q.to_ascii_lowercase());

        if let Some(sc) = set_code.map(str::trim).filter(|s| !s.is_empty()) {
            let sc_low = sc.to_ascii_lowercase();
            let mut stmt = match conn.prepare(&format!(
                "SELECT {cols} FROM cards
                 WHERE LOWER(set_code) = ?1
                   AND (?2 = '' OR LOWER(name) LIKE ?3 OR LOWER(COALESCE(flavor_name,'')) LIKE ?3 OR collector_number = ?2)
                 ORDER BY CASE WHEN LOWER(name) LIKE ?4 THEN 0 ELSE 1 END, released_at DESC, name ASC
                 LIMIT ?5"
            )) {
                Ok(s) => s,
                Err(_) => return Vec::new(),
            };
            stmt.query_map(params![sc_low, q, like, prefix, lim], row_to_card)
                .ok()
                .map(|rows| rows.flatten().collect())
                .unwrap_or_default()
        } else if q.is_empty() {
            let mut stmt = match conn.prepare(&format!(
                "SELECT {cols} FROM cards ORDER BY released_at DESC, name ASC LIMIT ?1"
            )) {
                Ok(s) => s,
                Err(_) => return Vec::new(),
            };
            stmt.query_map(params![lim], row_to_card)
                .ok()
                .map(|rows| rows.flatten().collect())
                .unwrap_or_default()
        } else {
            let mut stmt = match conn.prepare(&format!(
                "SELECT {cols} FROM cards
                 WHERE LOWER(name) LIKE ?1 OR LOWER(COALESCE(flavor_name,'')) LIKE ?1
                 ORDER BY CASE WHEN LOWER(name) = ?2 THEN 0 WHEN LOWER(name) LIKE ?3 THEN 1 ELSE 2 END,
                          released_at DESC, name ASC
                 LIMIT ?4"
            )) {
                Ok(s) => s,
                Err(_) => return Vec::new(),
            };
            stmt.query_map(params![like, q.to_ascii_lowercase(), prefix, lim], row_to_card)
                .ok()
                .map(|rows| rows.flatten().collect())
                .unwrap_or_default()
        }
    }

    /// Fast batched lookup of `CardInfo` by Scryfall card IDs (chunks of 500).
    pub fn lookup_many(&self, ids: &[String]) -> HashMap<String, CardInfo> {
        let mut out = HashMap::new();
        if ids.is_empty() {
            return out;
        }
        let Some(conn) = self.open_ro() else {
            return out;
        };
        let cols = Self::select_cols(&conn);
        let unique: Vec<&str> = {
            let mut seen = HashSet::with_capacity(ids.len());
            ids.iter()
                .filter_map(|s| {
                    let t = s.trim();
                    if !t.is_empty() && seen.insert(t) {
                        Some(t)
                    } else {
                        None
                    }
                })
                .collect()
        };
        for chunk in unique.chunks(500) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let sql = format!("SELECT {cols} FROM cards WHERE id IN ({placeholders})");
            if let Ok(mut stmt) = conn.prepare(&sql) {
                let vals: Vec<rusqlite::types::Value> = chunk
                    .iter()
                    .map(|s| rusqlite::types::Value::Text((*s).to_string()))
                    .collect();
                if let Ok(rows) = stmt.query_map(rusqlite::params_from_iter(vals), row_to_card) {
                    for card in rows.flatten() {
                        out.insert(card.id.clone(), card);
                    }
                }
            }
        }
        out
    }

    /// Batch lookup of a representative printing by lowercase exact card name (prefers newest with image).
    pub fn lookup_by_names(&self, names: &[String]) -> HashMap<String, CardInfo> {
        let mut out: HashMap<String, CardInfo> = HashMap::new();
        if names.is_empty() {
            return out;
        }
        let Some(conn) = self.open_ro() else {
            return out;
        };
        let cols = Self::select_cols(&conn);
        let unique: Vec<String> = {
            let mut seen = HashSet::with_capacity(names.len());
            names
                .iter()
                .filter_map(|s| {
                    let low = s.trim().to_ascii_lowercase();
                    if !low.is_empty() && seen.insert(low.clone()) {
                        Some(low)
                    } else {
                        None
                    }
                })
                .collect()
        };
        for chunk in unique.chunks(400) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let sql = format!(
                "SELECT {cols} FROM cards WHERE LOWER(name) IN ({placeholders})
                 ORDER BY CASE WHEN COALESCE(image_uri,'') != '' THEN 0 ELSE 1 END, released_at DESC"
            );
            if let Ok(mut stmt) = conn.prepare(&sql) {
                let vals: Vec<rusqlite::types::Value> = chunk
                    .iter()
                    .map(|s| rusqlite::types::Value::Text(s.clone()))
                    .collect();
                if let Ok(rows) = stmt.query_map(rusqlite::params_from_iter(vals), row_to_card) {
                    for card in rows.flatten() {
                        let key = card.name.to_ascii_lowercase();
                        out.entry(key).or_insert(card);
                    }
                }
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

    pub fn art_crop_from_image(image_uri: &str) -> String {
        if image_uri.contains("/normal/") {
            image_uri.replacen("/normal/", "/art_crop/", 1)
        } else {
            image_uri.to_string()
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
        back_image_uri: r.get(15)?,
        oracle_text: r.get(16)?,
        released_at: r.get(17)?,
    })
}
