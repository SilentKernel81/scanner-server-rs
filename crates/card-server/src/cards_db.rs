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
    pub price_eur: Option<f64>,
    pub price_eur_foil: Option<f64>,
    pub image_uri: String,
    pub back_image_uri: String,
    pub oracle_text: String,
    pub released_at: String,
    pub oracle_id: String,
    pub flavor_name: String,
    pub frame: String,
    pub border_color: String,
    pub finishes: Vec<String>,
    pub games: Vec<String>,
    pub legalities: HashMap<String, String>,
    /// What sets this printing apart (Borderless, Showcase, Extended Art, Full Art, Retro
    /// frame, Etched, Surge Foil...): the card data's frame effects, promo types and so on
    pub treatments: Vec<String>,
}

/// The search's Treatment filter: key, label, the card data columns it needs, its SQL.
pub const TREATMENTS: &[(&str, &str, &[&str], &str)] = &[
    (
        "regular",
        "Regular frame",
        &["border_color", "full_art", "frame_effects"],
        "COALESCE(border_color,'') != 'borderless' AND COALESCE(full_art,0) = 0
         AND COALESCE(frame_effects,'') NOT LIKE '%\"showcase\"%'
         AND COALESCE(frame_effects,'') NOT LIKE '%\"extendedart\"%'",
    ),
    ("borderless", "Borderless", &["border_color"], "border_color = 'borderless'"),
    ("showcase", "Showcase", &["frame_effects"], "frame_effects LIKE '%\"showcase\"%'"),
    ("extendedart", "Extended Art", &["frame_effects"], "frame_effects LIKE '%\"extendedart\"%'"),
    ("fullart", "Full Art", &["full_art"], "full_art = 1"),
    ("retro", "Retro frame", &["frame"], "frame IN ('1993', '1997')"),
    ("etched", "Etched", &["finishes"], "finishes LIKE '%\"etched\"%'"),
    ("surgefoil", "Surge Foil", &["promo_types"], "promo_types LIKE '%\"surgefoil\"%'"),
];

/// The treatment labels of a printing, from its card data.
fn treatments_of(frame: &str, border: &str, finishes: &[String], effects: &str, full_art: bool, promos: &str) -> Vec<String> {
    let list = |raw: &str| -> Vec<String> { serde_json::from_str(raw).unwrap_or_default() };
    let effects = list(effects);
    let promos = list(promos);
    let mut out = Vec::new();
    let mut push = |cond: bool, label: &str| {
        if cond {
            out.push(label.to_string());
        }
    };
    push(border == "borderless", "Borderless");
    push(effects.iter().any(|e| e == "showcase"), "Showcase");
    push(effects.iter().any(|e| e == "extendedart"), "Extended Art");
    push(full_art, "Full Art");
    push(frame == "1993" || frame == "1997", "Retro frame");
    push(finishes.iter().any(|f| f == "etched"), "Etched");
    for (key, label) in [("surgefoil", "Surge Foil"), ("galaxyfoil", "Galaxy Foil"), ("textured", "Textured"), ("serialized", "Serialized")] {
        push(promos.iter().any(|p| p == key), label);
    }
    out
}

#[derive(Debug, Clone)]
pub struct IndexableCard {
    pub id: String,
    pub set_code: String,
    pub frame: String,
    pub image_uri: String,
    pub back_image_uri: String,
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

    fn select_cols(conn: &Connection) -> String {
        let cols: HashSet<String> = conn
            .prepare("PRAGMA table_info(cards)")
            .ok()
            .and_then(|mut st| {
                st.query_map([], |r| r.get::<_, String>(1))
                    .ok()
                    .map(|rows| rows.flatten().collect())
            })
            .unwrap_or_default();
        let opt = |name: &str| {
            if cols.contains(name) {
                format!("COALESCE({name},'')")
            } else {
                "''".to_string()
            }
        };
        let opt_num = |name: &str| {
            if cols.contains(name) {
                name.to_string()
            } else {
                "NULL".to_string()
            }
        };
        format!(
            "id, name, COALESCE(set_code,''), COALESCE(set_name,''), COALESCE(collector_number,''),
             COALESCE(rarity,''), COALESCE(type_line,''), COALESCE(mana_cost,''),
             COALESCE(colors,''), COALESCE(color_identity,''), cmc,
             COALESCE(price, price_usd), COALESCE(price_foil, price_usd_foil), COALESCE(price_etched, price_usd_etched),
             COALESCE(image_uri,''), {}, COALESCE(oracle_text,''), COALESCE(released_at,''),
             {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}",
            opt("back_image_uri"),
            opt("oracle_id"),
            opt("flavor_name"),
            opt("frame"),
            opt("border_color"),
            opt("finishes"),
            opt_num("price_eur"),
            opt_num("price_eur_foil"),
            opt("legalities"),
            opt("frame_effects"),
            opt_num("full_art"),
            opt("promo_types"),
            opt("games"),
        )
    }

    /// The card data's columns (the Treatment filter needs some a card data update adds).
    fn columns(conn: &Connection) -> HashSet<String> {
        conn.prepare("PRAGMA table_info(cards)")
            .ok()
            .and_then(|mut st| {
                st.query_map([], |r| r.get::<_, String>(1))
                    .ok()
                    .map(|rows| rows.flatten().collect())
            })
            .unwrap_or_default()
    }

    /// Count how many indexed-eligible cards in `cards_database.db` are missing from `index`.
    pub fn missing_from_index(&self, index: &crate::reading::image_index::ImageIndex) -> usize {
        let Some(conn) = self.open_ro() else {
            return usize::MAX;
        };
        let Ok(mut st) = conn.prepare("SELECT id FROM cards WHERE COALESCE(image_uri,'') != ''") else {
            return usize::MAX;
        };
        let Ok(rows) = st.query_map([], |r| r.get::<_, String>(0)) else {
            return usize::MAX;
        };
        let mut missing = 0usize;
        for id in rows.flatten() {
            if !index.contains(&id) {
                missing += 1;
            }
        }
        missing
    }

    /// List all cards with an image URI so the incremental image/shield index builder can find gaps.
    pub fn list_indexable_cards(&self) -> Vec<IndexableCard> {
        let Some(conn) = self.open_ro() else {
            return Vec::new();
        };
        let cols: HashSet<String> = conn
            .prepare("PRAGMA table_info(cards)")
            .ok()
            .and_then(|mut st| {
                st.query_map([], |r| r.get::<_, String>(1))
                    .ok()
                    .map(|rows| rows.flatten().collect())
            })
            .unwrap_or_default();
        let opt = |name: &str| {
            if cols.contains(name) {
                format!("COALESCE({name},'')")
            } else {
                "''".to_string()
            }
        };
        let sql = format!(
            "SELECT id, COALESCE(set_code,''), {}, COALESCE(image_uri,''), {}
             FROM cards WHERE COALESCE(image_uri,'') != ''",
            opt("frame"),
            opt("back_image_uri")
        );
        let Ok(mut st) = conn.prepare(&sql) else {
            return Vec::new();
        };
        st.query_map([], |r| {
            Ok(IndexableCard {
                id: r.get(0)?,
                set_code: r.get(1)?,
                frame: r.get(2)?,
                image_uri: r.get(3)?,
                back_image_uri: r.get(4)?,
            })
        })
        .ok()
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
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
        let cn_stripped = if cn_stripped.is_empty() { "0" } else { cn_stripped };
        conn.query_row(
            &format!(
                "SELECT {cols} FROM cards
                 WHERE set_code IN (?1, ?4) AND (LOWER(collector_number) = LOWER(?2) OR LOWER(collector_number) = LOWER(?3))
                 LIMIT 1"
            ),
            // set_code as written (Scryfall's are lower case), never LOWER(set_code): that kept
            // the (set_code, collector_number) index from being used, a whole-table read for
            // each card (an Arena import of 2,577 cards took over a minute)
            params![sc, cn, cn_stripped, sc.to_ascii_uppercase()],
            row_to_card,
        )
        .optional()
        .ok()
        .flatten()
    }

    /// Faithful port of `printing_check.printing_named_by_line`:
    /// suffixed numbers (e.g. "0233a", "245p") are matched strictly as written (leading-zero stripped, then raw)
    /// and never fall back to digits alone.
    pub fn printing_named_by_line(&self, set_code: &str, number: &str) -> Option<CardInfo> {
        let num = number.trim();
        if num.is_empty() || set_code.trim().is_empty() {
            return None;
        }
        let has_digit = num.chars().any(|c| c.is_ascii_digit());
        let has_nondigit = num.chars().any(|c| !c.is_ascii_digit());
        if has_digit && has_nondigit {
            let conn = self.open_ro()?;
            let cols = Self::select_cols(&conn);
            let sc = set_code.trim().to_ascii_lowercase();
            let plain = num.trim_start_matches('0');
            let candidates: Vec<&str> = if !plain.is_empty() && plain != num {
                vec![plain, num]
            } else {
                vec![num]
            };
            for written in candidates {
                if let Ok(Some(card)) = conn
                    .query_row(
                        &format!(
                            "SELECT {cols} FROM cards
                             WHERE LOWER(set_code) = ?1 AND LOWER(collector_number) = LOWER(?2)
                             LIMIT 1"
                        ),
                        params![sc, written],
                        row_to_card,
                    )
                    .optional()
                {
                    return Some(card);
                }
            }
            return None;
        }
        self.get_by_set_number(set_code, num)
    }

    /// Every printing with this collector number, leading zeros and letter case ignored ("0029" is 29):
    /// what a name read with a number is looked up in when the set code read names no printing.
    pub fn printings_numbered(&self, number: &str) -> Vec<CardInfo> {
        let plain = number.trim().trim_start_matches('0').to_ascii_lowercase();
        if plain.is_empty() {
            return Vec::new();
        }
        let Some(conn) = self.open_ro() else {
            return Vec::new();
        };
        let cols = Self::select_cols(&conn);
        let mut stmt = match conn.prepare(&format!(
            "SELECT {cols} FROM cards WHERE LOWER(LTRIM(COALESCE(collector_number,''), '0')) = ?1"
        )) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        stmt.query_map(params![plain], row_to_card)
            .ok()
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    /// All distinct lowercase set codes present in `cards_database.db` (for OCR set-code repair).
    pub fn known_set_codes(&self) -> std::collections::HashSet<String> {
        let Some(conn) = self.open_ro() else {
            return std::collections::HashSet::new();
        };
        let mut stmt = match conn.prepare(
            "SELECT DISTINCT LOWER(set_code) FROM cards WHERE set_code IS NOT NULL AND set_code != ''",
        ) {
            Ok(s) => s,
            Err(_) => return std::collections::HashSet::new(),
        };
        stmt.query_map([], |r| r.get::<_, String>(0))
            .ok()
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    /// Look up The List (`plst`) reprint of `(set_code, collector_number)` (stored as `SET-NUM`), if any.
    pub fn plst_counterpart(&self, set_code: &str, number: &str) -> Option<CardInfo> {
        let sc = set_code.trim();
        let num = number.trim().trim_start_matches('0');
        let num = if num.is_empty() { "0" } else { num };
        if sc.is_empty() || sc.eq_ignore_ascii_case("plst") {
            return None;
        }
        let plst_num = format!("{}-{num}", sc.to_ascii_uppercase());
        self.printing_named_by_line("plst", &plst_num)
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

    /// The review's search: a name (or flavor name), a set, a collector number (leading zeros
    /// ignored) and a treatment, each optional. An unknown treatment, or one this card data
    /// has no columns for (an older download), is an error, never every card.
    pub fn search_filtered(
        &self,
        query: &str,
        set_code: Option<&str>,
        number: Option<&str>,
        treatment: Option<&str>,
        limit: usize,
    ) -> Result<Vec<CardInfo>, String> {
        let treatment = treatment.map(str::trim).filter(|t| !t.is_empty());
        let number = number.map(str::trim).filter(|n| !n.is_empty());
        if treatment.is_none() && number.is_none() {
            return Ok(self.search(query, set_code, limit));
        }
        let Some(conn) = self.open_ro() else {
            return Ok(Vec::new());
        };
        let mut wheres: Vec<String> = Vec::new();
        let mut vals: Vec<rusqlite::types::Value> = Vec::new();
        use rusqlite::types::Value::Text;
        if let Some(key) = treatment {
            let (_, label, needs, sql) = TREATMENTS
                .iter()
                .find(|t| t.0 == key)
                .ok_or_else(|| format!("Unknown treatment: {key}"))?;
            let have = Self::columns(&conn);
            if needs.iter().any(|c| !have.contains(*c)) {
                return Err(format!(
                    "This card data has no {label} details: update the card data (Admin > Card data) to search by treatment"
                ));
            }
            wheres.push(format!("({sql})"));
        }
        let q = query.trim().to_ascii_lowercase();
        if !q.is_empty() {
            vals.push(Text(format!("%{q}%")));
            wheres.push(format!(
                "(LOWER(name) LIKE ?{0} OR LOWER(COALESCE(flavor_name,'')) LIKE ?{0})",
                vals.len()
            ));
        }
        if let Some(sc) = set_code.map(str::trim).filter(|s| !s.is_empty()) {
            vals.push(Text(sc.to_ascii_lowercase()));
            wheres.push(format!("LOWER(set_code) = ?{}", vals.len()));
        }
        if let Some(n) = number {
            vals.push(Text(n.trim_start_matches('0').to_ascii_lowercase()));
            wheres.push(format!("LOWER(LTRIM(collector_number,'0')) = ?{}", vals.len()));
        }
        if wheres.is_empty() {
            wheres.push("1".into());
        }
        vals.push(Text(format!("{q}%")));
        let prefix = vals.len();
        vals.push(rusqlite::types::Value::Integer(limit.clamp(1, 100) as i64));
        let sql = format!(
            "SELECT {} FROM cards WHERE {}
             ORDER BY CASE WHEN LOWER(name) LIKE ?{prefix} THEN 0 ELSE 1 END, released_at DESC, name ASC
             LIMIT ?{}",
            Self::select_cols(&conn),
            wheres.join(" AND "),
            vals.len()
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(vals), row_to_card)
            .map_err(|e| e.to_string())?;
        Ok(rows.flatten().collect())
    }

    pub fn search(&self, query: &str, set_code: Option<&str>, limit: usize) -> Vec<CardInfo> {
        let Some(conn) = self.open_ro() else {
            return Vec::new();
        };
        let cols = Self::select_cols(&conn);
        let has_flavor = Self::columns(&conn).contains("flavor_name");
        let flavor_where = if has_flavor {
            " OR LOWER(COALESCE(flavor_name,'')) LIKE ?3"
        } else {
            ""
        };
        let flavor_where_q = if has_flavor {
            " OR LOWER(COALESCE(flavor_name,'')) LIKE ?1"
        } else {
            ""
        };
        let q = query.trim();
        let lim = limit.clamp(1, 100) as i64;
        let like = format!("%{}%", q.to_ascii_lowercase());
        let prefix = format!("{}%", q.to_ascii_lowercase());

        if let Some(sc) = set_code.map(str::trim).filter(|s| !s.is_empty()) {
            let sc_low = sc.to_ascii_lowercase();
            let mut stmt = match conn.prepare(&format!(
                "SELECT {cols} FROM cards
                 WHERE LOWER(set_code) = ?1
                   AND (?2 = '' OR LOWER(name) LIKE ?3{flavor_where} OR collector_number = ?2)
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
                 WHERE LOWER(name) LIKE ?1{flavor_where_q}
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
                // NOCASE as LOWER (both ASCII only), but the name index is used
                "SELECT {cols} FROM cards WHERE name COLLATE NOCASE IN ({placeholders})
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

    /// Cards of two-part names ("A // B") by their front face alone (lower case): adventure,
    /// modal and transforming cards, which other sites (EDHREC) name by the front. One query.
    pub fn lookup_by_front_names(&self, fronts: &[String]) -> HashMap<String, CardInfo> {
        let mut out: HashMap<String, CardInfo> = HashMap::new();
        let unique: Vec<String> = {
            let mut seen = HashSet::new();
            fronts
                .iter()
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty() && seen.insert(s.clone()))
                .collect()
        };
        if unique.is_empty() {
            return out;
        }
        let Some(conn) = self.open_ro() else {
            return out;
        };
        let cols = Self::select_cols(&conn);
        for chunk in unique.chunks(400) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let sql = format!(
                "SELECT {cols} FROM cards WHERE instr(name, ' // ') > 0
                   AND LOWER(substr(name, 1, instr(name, ' // ') - 1)) IN ({placeholders})
                 ORDER BY CASE WHEN COALESCE(image_uri,'') != '' THEN 0 ELSE 1 END, released_at DESC"
            );
            if let Ok(mut stmt) = conn.prepare(&sql) {
                let vals: Vec<rusqlite::types::Value> = chunk.iter().map(|s| rusqlite::types::Value::Text(s.clone())).collect();
                if let Ok(rows) = stmt.query_map(rusqlite::params_from_iter(vals), row_to_card) {
                    for card in rows.flatten() {
                        let key = card.name.split(" // ").next().unwrap_or(&card.name).to_ascii_lowercase();
                        out.entry(key).or_insert(card);
                    }
                }
            }
        }
        out
    }

    pub fn price_for_finish(card: &CardInfo, finish: &str) -> Option<f64> {
        match finish.to_ascii_lowercase().as_str() {
            // "surge": the old server's finish for a Surge Foil printing, priced as a foil
            "foil" | "surge" => card.price_usd_foil.or(card.price_usd),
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

fn parse_finishes(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.starts_with('[') {
        if let Ok(v) = serde_json::from_str::<Vec<String>>(trimmed) {
            return v;
        }
    }
    trimmed
        .split(',')
        .map(|s| s.trim().trim_matches('"').to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

/// The card data's search key of a name (`name_search`, `flavor_search`, `face_name_search`), as
/// the legacy importer wrote it and the deck search matches it: lower case, accents taken off
/// (Unicode NFD without its combining marks: "Éowyn" -> "eowyn"), "æ" as "ae", trimmed; spaces
/// and punctuation kept ("eowyn, lady of rohan"). Not `search_key`, which also drops those.
pub fn name_key(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        // Combining marks (a name written already decomposed; the kana voicing marks)
        if ('\u{300}'..='\u{36f}').contains(&c) || c == '\u{3099}' || c == '\u{309a}' {
            continue;
        }
        out.extend(fold_accent(c).to_lowercase());
    }
    out.replace('æ', "ae").trim().to_string()
}

/// A letter without its accent, as Unicode's canonical decomposition gives it (generated from
/// Python's `unicodedata` over Latin-1, Latin Extended A/B, Latin Extended Additional and every
/// character of the card data's names; checked over the whole card data by a test)
fn fold_accent(c: char) -> char {
    match c {
        'À' => 'A',
        'Á' => 'A',
        'Â' => 'A',
        'Ã' => 'A',
        'Ä' => 'A',
        'Å' => 'A',
        'Ç' => 'C',
        'È' => 'E',
        'É' => 'E',
        'Ê' => 'E',
        'Ë' => 'E',
        'Ì' => 'I',
        'Í' => 'I',
        'Î' => 'I',
        'Ï' => 'I',
        'Ñ' => 'N',
        'Ò' => 'O',
        'Ó' => 'O',
        'Ô' => 'O',
        'Õ' => 'O',
        'Ö' => 'O',
        'Ù' => 'U',
        'Ú' => 'U',
        'Û' => 'U',
        'Ü' => 'U',
        'Ý' => 'Y',
        'à' => 'a',
        'á' => 'a',
        'â' => 'a',
        'ã' => 'a',
        'ä' => 'a',
        'å' => 'a',
        'ç' => 'c',
        'è' => 'e',
        'é' => 'e',
        'ê' => 'e',
        'ë' => 'e',
        'ì' => 'i',
        'í' => 'i',
        'î' => 'i',
        'ï' => 'i',
        'ñ' => 'n',
        'ò' => 'o',
        'ó' => 'o',
        'ô' => 'o',
        'õ' => 'o',
        'ö' => 'o',
        'ù' => 'u',
        'ú' => 'u',
        'û' => 'u',
        'ü' => 'u',
        'ý' => 'y',
        'ÿ' => 'y',
        'Ā' => 'A',
        'ā' => 'a',
        'Ă' => 'A',
        'ă' => 'a',
        'Ą' => 'A',
        'ą' => 'a',
        'Ć' => 'C',
        'ć' => 'c',
        'Ĉ' => 'C',
        'ĉ' => 'c',
        'Ċ' => 'C',
        'ċ' => 'c',
        'Č' => 'C',
        'č' => 'c',
        'Ď' => 'D',
        'ď' => 'd',
        'Ē' => 'E',
        'ē' => 'e',
        'Ĕ' => 'E',
        'ĕ' => 'e',
        'Ė' => 'E',
        'ė' => 'e',
        'Ę' => 'E',
        'ę' => 'e',
        'Ě' => 'E',
        'ě' => 'e',
        'Ĝ' => 'G',
        'ĝ' => 'g',
        'Ğ' => 'G',
        'ğ' => 'g',
        'Ġ' => 'G',
        'ġ' => 'g',
        'Ģ' => 'G',
        'ģ' => 'g',
        'Ĥ' => 'H',
        'ĥ' => 'h',
        'Ĩ' => 'I',
        'ĩ' => 'i',
        'Ī' => 'I',
        'ī' => 'i',
        'Ĭ' => 'I',
        'ĭ' => 'i',
        'Į' => 'I',
        'į' => 'i',
        'İ' => 'I',
        'Ĵ' => 'J',
        'ĵ' => 'j',
        'Ķ' => 'K',
        'ķ' => 'k',
        'Ĺ' => 'L',
        'ĺ' => 'l',
        'Ļ' => 'L',
        'ļ' => 'l',
        'Ľ' => 'L',
        'ľ' => 'l',
        'Ń' => 'N',
        'ń' => 'n',
        'Ņ' => 'N',
        'ņ' => 'n',
        'Ň' => 'N',
        'ň' => 'n',
        'Ō' => 'O',
        'ō' => 'o',
        'Ŏ' => 'O',
        'ŏ' => 'o',
        'Ő' => 'O',
        'ő' => 'o',
        'Ŕ' => 'R',
        'ŕ' => 'r',
        'Ŗ' => 'R',
        'ŗ' => 'r',
        'Ř' => 'R',
        'ř' => 'r',
        'Ś' => 'S',
        'ś' => 's',
        'Ŝ' => 'S',
        'ŝ' => 's',
        'Ş' => 'S',
        'ş' => 's',
        'Š' => 'S',
        'š' => 's',
        'Ţ' => 'T',
        'ţ' => 't',
        'Ť' => 'T',
        'ť' => 't',
        'Ũ' => 'U',
        'ũ' => 'u',
        'Ū' => 'U',
        'ū' => 'u',
        'Ŭ' => 'U',
        'ŭ' => 'u',
        'Ů' => 'U',
        'ů' => 'u',
        'Ű' => 'U',
        'ű' => 'u',
        'Ų' => 'U',
        'ų' => 'u',
        'Ŵ' => 'W',
        'ŵ' => 'w',
        'Ŷ' => 'Y',
        'ŷ' => 'y',
        'Ÿ' => 'Y',
        'Ź' => 'Z',
        'ź' => 'z',
        'Ż' => 'Z',
        'ż' => 'z',
        'Ž' => 'Z',
        'ž' => 'z',
        'Ơ' => 'O',
        'ơ' => 'o',
        'Ư' => 'U',
        'ư' => 'u',
        'Ǎ' => 'A',
        'ǎ' => 'a',
        'Ǐ' => 'I',
        'ǐ' => 'i',
        'Ǒ' => 'O',
        'ǒ' => 'o',
        'Ǔ' => 'U',
        'ǔ' => 'u',
        'Ǖ' => 'U',
        'ǖ' => 'u',
        'Ǘ' => 'U',
        'ǘ' => 'u',
        'Ǚ' => 'U',
        'ǚ' => 'u',
        'Ǜ' => 'U',
        'ǜ' => 'u',
        'Ǟ' => 'A',
        'ǟ' => 'a',
        'Ǡ' => 'A',
        'ǡ' => 'a',
        'Ǣ' => 'Æ',
        'ǣ' => 'æ',
        'Ǧ' => 'G',
        'ǧ' => 'g',
        'Ǩ' => 'K',
        'ǩ' => 'k',
        'Ǫ' => 'O',
        'ǫ' => 'o',
        'Ǭ' => 'O',
        'ǭ' => 'o',
        'Ǯ' => 'Ʒ',
        'ǯ' => 'ʒ',
        'ǰ' => 'j',
        'Ǵ' => 'G',
        'ǵ' => 'g',
        'Ǹ' => 'N',
        'ǹ' => 'n',
        'Ǻ' => 'A',
        'ǻ' => 'a',
        'Ǽ' => 'Æ',
        'ǽ' => 'æ',
        'Ǿ' => 'Ø',
        'ǿ' => 'ø',
        'Ȁ' => 'A',
        'ȁ' => 'a',
        'Ȃ' => 'A',
        'ȃ' => 'a',
        'Ȅ' => 'E',
        'ȅ' => 'e',
        'Ȇ' => 'E',
        'ȇ' => 'e',
        'Ȉ' => 'I',
        'ȉ' => 'i',
        'Ȋ' => 'I',
        'ȋ' => 'i',
        'Ȍ' => 'O',
        'ȍ' => 'o',
        'Ȏ' => 'O',
        'ȏ' => 'o',
        'Ȑ' => 'R',
        'ȑ' => 'r',
        'Ȓ' => 'R',
        'ȓ' => 'r',
        'Ȕ' => 'U',
        'ȕ' => 'u',
        'Ȗ' => 'U',
        'ȗ' => 'u',
        'Ș' => 'S',
        'ș' => 's',
        'Ț' => 'T',
        'ț' => 't',
        'Ȟ' => 'H',
        'ȟ' => 'h',
        'Ȧ' => 'A',
        'ȧ' => 'a',
        'Ȩ' => 'E',
        'ȩ' => 'e',
        'Ȫ' => 'O',
        'ȫ' => 'o',
        'Ȭ' => 'O',
        'ȭ' => 'o',
        'Ȯ' => 'O',
        'ȯ' => 'o',
        'Ȱ' => 'O',
        'ȱ' => 'o',
        'Ȳ' => 'Y',
        'ȳ' => 'y',
        'Ḁ' => 'A',
        'ḁ' => 'a',
        'Ḃ' => 'B',
        'ḃ' => 'b',
        'Ḅ' => 'B',
        'ḅ' => 'b',
        'Ḇ' => 'B',
        'ḇ' => 'b',
        'Ḉ' => 'C',
        'ḉ' => 'c',
        'Ḋ' => 'D',
        'ḋ' => 'd',
        'Ḍ' => 'D',
        'ḍ' => 'd',
        'Ḏ' => 'D',
        'ḏ' => 'd',
        'Ḑ' => 'D',
        'ḑ' => 'd',
        'Ḓ' => 'D',
        'ḓ' => 'd',
        'Ḕ' => 'E',
        'ḕ' => 'e',
        'Ḗ' => 'E',
        'ḗ' => 'e',
        'Ḙ' => 'E',
        'ḙ' => 'e',
        'Ḛ' => 'E',
        'ḛ' => 'e',
        'Ḝ' => 'E',
        'ḝ' => 'e',
        'Ḟ' => 'F',
        'ḟ' => 'f',
        'Ḡ' => 'G',
        'ḡ' => 'g',
        'Ḣ' => 'H',
        'ḣ' => 'h',
        'Ḥ' => 'H',
        'ḥ' => 'h',
        'Ḧ' => 'H',
        'ḧ' => 'h',
        'Ḩ' => 'H',
        'ḩ' => 'h',
        'Ḫ' => 'H',
        'ḫ' => 'h',
        'Ḭ' => 'I',
        'ḭ' => 'i',
        'Ḯ' => 'I',
        'ḯ' => 'i',
        'Ḱ' => 'K',
        'ḱ' => 'k',
        'Ḳ' => 'K',
        'ḳ' => 'k',
        'Ḵ' => 'K',
        'ḵ' => 'k',
        'Ḷ' => 'L',
        'ḷ' => 'l',
        'Ḹ' => 'L',
        'ḹ' => 'l',
        'Ḻ' => 'L',
        'ḻ' => 'l',
        'Ḽ' => 'L',
        'ḽ' => 'l',
        'Ḿ' => 'M',
        'ḿ' => 'm',
        'Ṁ' => 'M',
        'ṁ' => 'm',
        'Ṃ' => 'M',
        'ṃ' => 'm',
        'Ṅ' => 'N',
        'ṅ' => 'n',
        'Ṇ' => 'N',
        'ṇ' => 'n',
        'Ṉ' => 'N',
        'ṉ' => 'n',
        'Ṋ' => 'N',
        'ṋ' => 'n',
        'Ṍ' => 'O',
        'ṍ' => 'o',
        'Ṏ' => 'O',
        'ṏ' => 'o',
        'Ṑ' => 'O',
        'ṑ' => 'o',
        'Ṓ' => 'O',
        'ṓ' => 'o',
        'Ṕ' => 'P',
        'ṕ' => 'p',
        'Ṗ' => 'P',
        'ṗ' => 'p',
        'Ṙ' => 'R',
        'ṙ' => 'r',
        'Ṛ' => 'R',
        'ṛ' => 'r',
        'Ṝ' => 'R',
        'ṝ' => 'r',
        'Ṟ' => 'R',
        'ṟ' => 'r',
        'Ṡ' => 'S',
        'ṡ' => 's',
        'Ṣ' => 'S',
        'ṣ' => 's',
        'Ṥ' => 'S',
        'ṥ' => 's',
        'Ṧ' => 'S',
        'ṧ' => 's',
        'Ṩ' => 'S',
        'ṩ' => 's',
        'Ṫ' => 'T',
        'ṫ' => 't',
        'Ṭ' => 'T',
        'ṭ' => 't',
        'Ṯ' => 'T',
        'ṯ' => 't',
        'Ṱ' => 'T',
        'ṱ' => 't',
        'Ṳ' => 'U',
        'ṳ' => 'u',
        'Ṵ' => 'U',
        'ṵ' => 'u',
        'Ṷ' => 'U',
        'ṷ' => 'u',
        'Ṹ' => 'U',
        'ṹ' => 'u',
        'Ṻ' => 'U',
        'ṻ' => 'u',
        'Ṽ' => 'V',
        'ṽ' => 'v',
        'Ṿ' => 'V',
        'ṿ' => 'v',
        'Ẁ' => 'W',
        'ẁ' => 'w',
        'Ẃ' => 'W',
        'ẃ' => 'w',
        'Ẅ' => 'W',
        'ẅ' => 'w',
        'Ẇ' => 'W',
        'ẇ' => 'w',
        'Ẉ' => 'W',
        'ẉ' => 'w',
        'Ẋ' => 'X',
        'ẋ' => 'x',
        'Ẍ' => 'X',
        'ẍ' => 'x',
        'Ẏ' => 'Y',
        'ẏ' => 'y',
        'Ẑ' => 'Z',
        'ẑ' => 'z',
        'Ẓ' => 'Z',
        'ẓ' => 'z',
        'Ẕ' => 'Z',
        'ẕ' => 'z',
        'ẖ' => 'h',
        'ẗ' => 't',
        'ẘ' => 'w',
        'ẙ' => 'y',
        'ẛ' => 'ſ',
        'Ạ' => 'A',
        'ạ' => 'a',
        'Ả' => 'A',
        'ả' => 'a',
        'Ấ' => 'A',
        'ấ' => 'a',
        'Ầ' => 'A',
        'ầ' => 'a',
        'Ẩ' => 'A',
        'ẩ' => 'a',
        'Ẫ' => 'A',
        'ẫ' => 'a',
        'Ậ' => 'A',
        'ậ' => 'a',
        'Ắ' => 'A',
        'ắ' => 'a',
        'Ằ' => 'A',
        'ằ' => 'a',
        'Ẳ' => 'A',
        'ẳ' => 'a',
        'Ẵ' => 'A',
        'ẵ' => 'a',
        'Ặ' => 'A',
        'ặ' => 'a',
        'Ẹ' => 'E',
        'ẹ' => 'e',
        'Ẻ' => 'E',
        'ẻ' => 'e',
        'Ẽ' => 'E',
        'ẽ' => 'e',
        'Ế' => 'E',
        'ế' => 'e',
        'Ề' => 'E',
        'ề' => 'e',
        'Ể' => 'E',
        'ể' => 'e',
        'Ễ' => 'E',
        'ễ' => 'e',
        'Ệ' => 'E',
        'ệ' => 'e',
        'Ỉ' => 'I',
        'ỉ' => 'i',
        'Ị' => 'I',
        'ị' => 'i',
        'Ọ' => 'O',
        'ọ' => 'o',
        'Ỏ' => 'O',
        'ỏ' => 'o',
        'Ố' => 'O',
        'ố' => 'o',
        'Ồ' => 'O',
        'ồ' => 'o',
        'Ổ' => 'O',
        'ổ' => 'o',
        'Ỗ' => 'O',
        'ỗ' => 'o',
        'Ộ' => 'O',
        'ộ' => 'o',
        'Ớ' => 'O',
        'ớ' => 'o',
        'Ờ' => 'O',
        'ờ' => 'o',
        'Ở' => 'O',
        'ở' => 'o',
        'Ỡ' => 'O',
        'ỡ' => 'o',
        'Ợ' => 'O',
        'ợ' => 'o',
        'Ụ' => 'U',
        'ụ' => 'u',
        'Ủ' => 'U',
        'ủ' => 'u',
        'Ứ' => 'U',
        'ứ' => 'u',
        'Ừ' => 'U',
        'ừ' => 'u',
        'Ử' => 'U',
        'ử' => 'u',
        'Ữ' => 'U',
        'ữ' => 'u',
        'Ự' => 'U',
        'ự' => 'u',
        'Ỳ' => 'Y',
        'ỳ' => 'y',
        'Ỵ' => 'Y',
        'ỵ' => 'y',
        'Ỷ' => 'Y',
        'ỷ' => 'y',
        'Ỹ' => 'Y',
        'ỹ' => 'y',
        'ガ' => 'カ',
        'ズ' => 'ス',
        _ => c,
    }
}

pub fn search_key(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// Fuzzy name match matching `database.names_match` (whole name, DFC face, flavor name, or comma-prefix).
pub fn names_match(read_name: &str, card: &CardInfo) -> bool {
    let rk = search_key(read_name);
    if rk.len() < 2 {
        return false;
    }
    for full in [&card.name, &card.flavor_name] {
        if full.is_empty() {
            continue;
        }
        if search_key(full) == rk {
            return true;
        }
        for face in full.split("//") {
            let fk = search_key(face);
            if fk.is_empty() {
                continue;
            }
            if fk == rk {
                return true;
            }
            if let Some((before_comma, _)) = face.split_once(',') {
                if search_key(before_comma) == rk {
                    return true;
                }
            }
            // Forgive small OCR glitches on longer names (1-2 character edit distance)
            if rk.len() >= 5 && fk.len() >= 5 && levenshtein(&rk, &fk) <= (fk.len() / 6).clamp(1, 2) {
                return true;
            }
        }
    }
    false
}

/// True when `read_name` is only a prefix/suffix fragment of `card`'s name (e.g. "Lightning" for
/// "Lightning Strike") and NOT a full face, flavor name, or legendary comma-prefix.
/// Faithful port of `printing_check.name_only_partly_read`.
pub fn name_only_partly_read(read_name: &str, card: &CardInfo) -> bool {
    let read = search_key(read_name);
    if read.is_empty() {
        return false;
    }
    let mut explained = false;
    let mut fragment = false;
    for full in [&card.name, &card.flavor_name] {
        for face in full.split("//") {
            let whole = search_key(face);
            if whole.is_empty() {
                continue;
            }
            let comma_prefix = face.split(',').next().map(search_key).unwrap_or_default();
            if read == whole || (!comma_prefix.is_empty() && read == comma_prefix) {
                explained = true;
            } else if whole.starts_with(&read) || whole.ends_with(&read) {
                fragment = true;
            }
        }
    }
    fragment && !explained
}

/// True when `read_name` matches a back face of a double-faced card (`Front // Back`) and NOT the front face.
pub fn is_back_face_read(read_name: &str, card: &CardInfo) -> bool {
    if read_name.trim().is_empty() || !card.name.contains(" // ") {
        return false;
    }
    let faces: Vec<&str> = card.name.split(" // ").map(str::trim).filter(|s| !s.is_empty()).collect();
    if faces.len() < 2 {
        return false;
    }
    let rk = search_key(read_name);
    if rk.is_empty() {
        return false;
    }
    if search_key(faces[0]) == rk {
        return false;
    }
    faces[1..].iter().any(|f| {
        let fk = search_key(f);
        fk == rk || (rk.len() >= 5 && fk.len() >= 5 && levenshtein(&rk, &fk) <= 2)
    })
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr = vec![0usize; b.len() + 1];
    for (i, &ca) in a.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b.len()]
}

/// Compact per-printing metadata shipped alongside the picture index to standalone clients
/// (`GET /api/image_index/download/printings` -> `printings.tsv.gz`).
#[derive(Debug, Clone)]
pub struct PrintingFact {
    pub name: String,
    pub set_code: String,
    pub collector_number: String,
    pub oracle_id: String,
    pub finishes: String,
    pub released_at: String,
    pub frame: String,
    pub border_color: String,
}

impl CardsDb {
    /// Load minimal printing metadata for every card in `cards_database.db`.
    pub fn printing_facts(&self) -> HashMap<String, PrintingFact> {
        let mut out = HashMap::new();
        let Some(conn) = self.open_ro() else {
            return out;
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT id, COALESCE(name,''), COALESCE(set_code,''), COALESCE(collector_number,''),
                    COALESCE(oracle_id,''), COALESCE(finishes,''), COALESCE(released_at,''), COALESCE(frame,''),
                    COALESCE(border_color,'')
             FROM cards",
        ) else {
            return out;
        };
        if let Ok(rows) = stmt.query_map([], |r| {
            let id: String = r.get(0)?;
            let name: String = r.get(1)?;
            let set_code: String = r.get(2)?;
            let collector_number: String = r.get(3)?;
            let oracle_id: String = r.get(4)?;
            let raw_finishes: String = r.get(5)?;
            let released_at: String = r.get(6)?;
            let frame: String = r.get(7)?;
            let border_color: String = r.get(8)?;
            let finishes = parse_finishes(&raw_finishes).join(",");
            Ok((
                id,
                PrintingFact {
                    name,
                    set_code,
                    collector_number,
                    oracle_id,
                    finishes,
                    released_at,
                    frame,
                    border_color,
                },
            ))
        }) {
            for (id, fact) in rows.flatten() {
                out.insert(id, fact);
            }
        }
        out
    }
}

fn row_to_card(r: &rusqlite::Row<'_>) -> rusqlite::Result<CardInfo> {
    let raw_finishes: String = r.get(22)?;
    let raw_leg: String = r.get(25)?;
    let legalities: HashMap<String, String> = if raw_leg.trim().starts_with('{') {
        serde_json::from_str(&raw_leg).unwrap_or_default()
    } else {
        HashMap::new()
    };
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
        price_eur: r.get(23)?,
        price_eur_foil: r.get(24)?,
        image_uri: r.get(14)?,
        back_image_uri: r.get(15)?,
        oracle_text: r.get(16)?,
        released_at: r.get(17)?,
        oracle_id: r.get(18)?,
        flavor_name: r.get(19)?,
        frame: r.get(20)?,
        border_color: r.get(21)?,
        treatments: treatments_of(
            &r.get::<_, String>(20)?,
            &r.get::<_, String>(21)?,
            &parse_finishes(&raw_finishes),
            &r.get::<_, String>(26)?,
            r.get::<_, Option<i64>>(27)?.unwrap_or(0) != 0,
            &r.get::<_, String>(28)?,
        ),
        finishes: parse_finishes(&raw_finishes),
        games: parse_finishes(&r.get::<_, String>(29)?),
        legalities,
    })
}

#[cfg(test)]
mod finish_price_tests {
    use super::*;

    #[test]
    fn a_surge_foil_is_priced_as_a_foil() {
        let card = CardInfo {
            id: "x".into(), name: "Castle Ardenvale".into(), set_code: "ltc".into(), set_name: String::new(),
            collector_number: "391".into(), rarity: String::new(), type_line: String::new(), mana_cost: String::new(),
            colors: String::new(), color_identity: String::new(), cmc: None, price_usd: Some(1.0),
            price_usd_foil: Some(27.21), price_usd_etched: None, price_eur: None, price_eur_foil: None,
            image_uri: String::new(), back_image_uri: String::new(), oracle_text: String::new(),
            released_at: String::new(), oracle_id: String::new(), flavor_name: String::new(), frame: String::new(),
            border_color: String::new(), finishes: vec!["foil".into()], games: vec![], legalities: HashMap::new(), treatments: vec![],
        };
        assert_eq!(CardsDb::price_for_finish(&card, "surge"), Some(27.21));
        assert_eq!(CardsDb::price_for_finish(&card, "foil"), Some(27.21));
        assert_eq!(CardsDb::price_for_finish(&card, "regular"), Some(1.0));
    }
}
