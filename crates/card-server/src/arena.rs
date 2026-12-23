use crate::cards_db::{CardInfo, CardsDb};
use crate::collection_db::{CollectionDb, InventoryFilter, InventoryItem};
use crate::db::DbError;
use rusqlite::{params, Connection};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone, Default, Serialize)]
pub struct ArenaWildcards {
    pub common: i64,
    pub uncommon: i64,
    pub rare: i64,
    pub mythic: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ArenaSummary {
    pub imported: String,
    pub exported: String,
    pub cards: i64,
    pub entries: i64,
    pub wildcards: ArenaWildcards,
    pub gold: i64,
    pub gems: i64,
    pub revision: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ArenaImportResult {
    pub arena: ArenaSummary,
    pub collection_imported: bool,
    pub decks_imported: Option<usize>,
    pub by_printing: usize,
    pub by_name: usize,
    pub rebalanced_skipped: usize,
    pub unknown_count: usize,
    /// The names not found in the card data (the first 50)
    pub unknown: Vec<String>,
}

fn now_iso() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// Normalize bare UTC timestamps (`"YYYY-MM-DD HH:MM:SS"`) to explicit ISO-8601 UTC (`...Z`).
fn normalize_utc_ts(raw: &str) -> String {
    let s = raw.trim();
    if s.len() == 19
        && s.as_bytes().get(4) == Some(&b'-')
        && s.as_bytes().get(7) == Some(&b'-')
        && s.as_bytes().get(10) == Some(&b' ')
        && s.as_bytes().get(13) == Some(&b':')
        && s.as_bytes().get(16) == Some(&b':')
    {
        format!("{}T{}Z", &s[..10], &s[11..])
    } else {
        s.to_string()
    }
}

pub(crate) fn open_arena_db(path: &Path) -> Result<Connection, DbError> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let conn = Connection::open(path)?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA busy_timeout = 5000;
         CREATE TABLE IF NOT EXISTS inventory (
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
            quantity INTEGER NOT NULL DEFAULT 1,
            condition TEXT NOT NULL DEFAULT 'Near Mint',
            finish TEXT NOT NULL DEFAULT 'regular',
            timestamp TEXT NOT NULL,
            location TEXT NOT NULL DEFAULT '',
            tags TEXT NOT NULL DEFAULT '',
            added_at TEXT,
            added_quantity INTEGER
         );
         CREATE TABLE IF NOT EXISTS arena_account (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
         );",
    )?;
    Ok(conn)
}

pub fn read_arena_summary(arena_db_path: &Path) -> ArenaSummary {
    if !arena_db_path.is_file() {
        return ArenaSummary::default();
    }
    let Ok(conn) = open_arena_db(arena_db_path) else {
        return ArenaSummary::default();
    };
    let mut sum = ArenaSummary::default();
    if let Ok((cards, entries)) = conn.query_row(
        "SELECT COALESCE(SUM(quantity), 0), COUNT(*) FROM inventory",
        [],
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
    ) {
        sum.cards = cards;
        sum.entries = entries;
    }

    let mut kv: HashMap<String, Value> = HashMap::new();
    if let Ok(mut st) = conn.prepare("SELECT key, value FROM arena_account") {
        if let Ok(rows) = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))) {
            for (k, raw) in rows.flatten() {
                if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                    kv.insert(k, v);
                } else {
                    kv.insert(k, Value::String(raw));
                }
            }
        }
    }

    if let Some(s) = kv.get("imported").and_then(Value::as_str) {
        sum.imported = normalize_utc_ts(s);
    }
    if let Some(s) = kv.get("exported").and_then(Value::as_str) {
        sum.exported = normalize_utc_ts(s);
    }
    if let Some(s) = kv.get("revision").and_then(Value::as_str) {
        sum.revision = s.to_string();
    }
    sum.gold = kv.get("gold").and_then(Value::as_i64).unwrap_or(0);
    sum.gems = kv.get("gems").and_then(Value::as_i64).unwrap_or(0);
    if let Some(wc) = kv.get("wildcards").and_then(Value::as_object) {
        sum.wildcards.common = wc.get("common").and_then(Value::as_i64).unwrap_or(0);
        sum.wildcards.uncommon = wc.get("uncommon").and_then(Value::as_i64).unwrap_or(0);
        sum.wildcards.rare = wc.get("rare").and_then(Value::as_i64).unwrap_or(0);
        sum.wildcards.mythic = wc.get("mythic").and_then(Value::as_i64).unwrap_or(0);
    }
    sum
}

pub fn owned_by_name_arena(arena_db_path: &Path) -> HashMap<String, i64> {
    if !arena_db_path.is_file() {
        return HashMap::new();
    }
    let Ok(conn) = open_arena_db(arena_db_path) else {
        return HashMap::new();
    };
    let mut out = HashMap::new();
    if let Ok(mut st) =
        conn.prepare("SELECT LOWER(card_name), SUM(quantity) FROM inventory GROUP BY LOWER(card_name)")
    {
        if let Ok(rows) = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))) {
            for (k, v) in rows.flatten() {
                out.insert(k, v);
            }
        }
    }
    out
}

pub fn list_arena_inventory(
    arena_db_path: &Path,
    collection_db: &CollectionDb,
    cards_db: &CardsDb,
    filter: &InventoryFilter,
) -> Result<(Vec<InventoryItem>, i64), DbError> {
    if !arena_db_path.is_file() {
        return Ok((Vec::new(), 0));
    }
    let conn = open_arena_db(arena_db_path)?;
    let lim = if filter.limit == 0 {
        50_000i64
    } else {
        filter.limit.clamp(1, 50_000) as i64
    };
    let off = filter.offset as i64;

    let mut wheres: Vec<String> = Vec::new();
    let mut vals: Vec<rusqlite::types::Value> = Vec::new();

    if let Some(ref s) = filter.search {
        let q = s.trim();
        if !q.is_empty() {
            let pat = format!("%{}%", q.to_ascii_lowercase());
            let idx = vals.len() + 1;
            wheres.push(format!(
                "(LOWER(card_name) LIKE ?{idx} OR LOWER(COALESCE(set_name,'')) LIKE ?{idx} OR LOWER(COALESCE(set_code,'')) LIKE ?{idx} OR LOWER(COALESCE(type_line,'')) LIKE ?{idx})"
            ));
            vals.push(rusqlite::types::Value::Text(pat));
        }
    }
    if let Some(ref sc) = filter.set_code {
        let q = sc.trim();
        if !q.is_empty() {
            let idx = vals.len() + 1;
            wheres.push(format!("LOWER(COALESCE(set_code,'')) = ?{idx}"));
            vals.push(rusqlite::types::Value::Text(q.to_ascii_lowercase()));
        }
    }
    if let Some(ref fin) = filter.finish {
        let q = fin.trim();
        if !q.is_empty() {
            let idx = vals.len() + 1;
            wheres.push(format!("LOWER(COALESCE(finish,'regular')) = ?{idx}"));
            vals.push(rusqlite::types::Value::Text(q.to_ascii_lowercase()));
        }
    }
    if let Some(ref loc) = filter.location {
        let q = loc.trim();
        if !q.is_empty() {
            let idx = vals.len() + 1;
            wheres.push(format!("LOWER(COALESCE(location,'')) = ?{idx}"));
            vals.push(rusqlite::types::Value::Text(q.to_ascii_lowercase()));
        }
    }
    let where_sql = if wheres.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", wheres.join(" AND "))
    };

    let count_sql = format!("SELECT COUNT(*) FROM inventory {where_sql}");
    let total: i64 = conn.query_row(
        &count_sql,
        rusqlite::params_from_iter(vals.iter().cloned()),
        |r| r.get(0),
    )?;

    let lim_idx = vals.len() + 1;
    let off_idx = vals.len() + 2;
    let select_sql = format!(
        "SELECT id, COALESCE(game,'mtg'), card_id, card_name, set_name, set_code,
                COALESCE(card_number,''), rarity, type_line, mana_cost, colors, color_identity,
                quantity, COALESCE(condition,'Near Mint'), COALESCE(finish,'regular'),
                timestamp, added_at, COALESCE(location,''), COALESCE(tags,'')
         FROM inventory
         {where_sql}
         ORDER BY card_name ASC, id ASC
         LIMIT ?{lim_idx} OFFSET ?{off_idx}"
    );
    let mut query_vals = vals;
    query_vals.push(rusqlite::types::Value::Integer(lim));
    query_vals.push(rusqlite::types::Value::Integer(off));
    let mut stmt = conn.prepare(&select_sql)?;
    let mut items: Vec<InventoryItem> = stmt
        .query_map(rusqlite::params_from_iter(query_vals), |r| {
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
                price_usd: None, // Arena digital cards have no cash price
                quantity: r.get(12)?,
                condition: r.get(13)?,
                finish: r.get(14)?,
                timestamp: r.get(15)?,
                added_at: r.get(16)?,
                location: r.get(17)?,
                tags: r.get(18)?,
                image_uri: None,
                back_image_uri: None,
                decks: Vec::new(),
                free_quantity: r.get(12)?,
                trades: Vec::new(),
                held_quantity: 0,
                buylist_usd: None,
                batches: Vec::new(),
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let arena_decks_by_card = collection_db.decks_by_card_name("arena");
    let arena_owned_by_name = owned_by_name_arena(arena_db_path);
    let arena_needed_by_name: HashMap<String, i64> = collection_db
        .needed_by_name("arena")
        .unwrap_or_default()
        .into_iter()
        .map(|(k, uses)| (k, uses.iter().map(|u| u.quantity).sum()))
        .collect();

    let ids: Vec<String> = items.iter().filter_map(|i| i.card_id.clone()).collect();
    let catalog = cards_db.lookup_many(&ids);
    let missing_names: Vec<String> = items
        .iter()
        .filter(|i| i.card_id.as_ref().and_then(|id| catalog.get(id)).is_none())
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
            if item.mana_cost.as_deref().unwrap_or("").is_empty() && !card.mana_cost.is_empty() {
                item.mana_cost = Some(card.mana_cost.clone());
            }
            if item.type_line.as_deref().unwrap_or("").is_empty() && !card.type_line.is_empty() {
                item.type_line = Some(card.type_line.clone());
            }
            if item.rarity.as_deref().unwrap_or("").is_empty() && !card.rarity.is_empty() {
                item.rarity = Some(card.rarity.clone());
            }
        }
        let name_key = item.card_name.to_ascii_lowercase();
        if let Some(ds) = arena_decks_by_card.get(&name_key) {
            item.decks = ds.clone();
        }
        let total_owned = arena_owned_by_name.get(&name_key).copied().unwrap_or(item.quantity);
        let total_needed = arena_needed_by_name.get(&name_key).copied().unwrap_or(0);
        let spare = (total_owned - total_needed).max(0);
        item.free_quantity = item.quantity.min(spare);
    }

    Ok((items, total))
}

fn front_key(name: &str) -> String {
    let front = name.split(" // ").next().unwrap_or(name);
    front
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn map_arena_format(raw: &str) -> String {
    let key: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    match key.as_str() {
        "standard" => "standard",
        "historic" => "historic",
        "timeless" => "timeless",
        "alchemy" => "alchemy",
        "explorer" | "pioneer" => "pioneer",
        "brawl" | "historicbrawl" => "brawl",
        "standardbrawl" => "standardbrawl",
        _ => "historic",
    }
    .to_string()
}

fn resolve_arena_entry<'a>(
    name: &str,
    set_code: &str,
    collector_number: &str,
    cards_db: &CardsDb,
    by_name: &'a HashMap<String, CardInfo>,
) -> Option<(CardInfo, bool)> {
    let clean = name.strip_prefix("A-").unwrap_or(name);
    if !set_code.is_empty() && !collector_number.is_empty() {
        if let Some(c) = cards_db.get_by_set_number(set_code, collector_number) {
            if front_key(&c.name) == front_key(clean) {
                return Some((c, true));
            }
        }
    }
    if let Some(c) = by_name.get(&clean.to_ascii_lowercase()) {
        return Some((c.clone(), false));
    }
    cards_db
        .search(clean, None, 1)
        .into_iter()
        .next()
        .map(|c| (c, false))
}

/// Import `mtga_collection.json` and/or `mtga_decks.json` exports (replacing the user's Arena collection/decks).
pub fn import_arena_files(
    arena_db_path: &Path,
    collection_db: &CollectionDb,
    cards_db: &CardsDb,
    file_texts: &[String],
) -> Result<ArenaImportResult, DbError> {
    let mut col_json: Option<Value> = None;
    let mut decks_json: Option<Value> = None;

    for raw in file_texts {
        let trimmed = raw.trim_start_matches('\u{feff}');
        let parsed: Value = serde_json::from_str(trimmed)
            .map_err(|e| DbError::BadRequest(format!("Invalid Arena JSON export: {e}")))?;
        let obj = parsed
            .as_object()
            .ok_or_else(|| DbError::BadRequest("Arena export must be a JSON object".into()))?;
        if obj.get("decks").and_then(Value::as_array).is_some() && obj.get("cards").is_none() {
            decks_json = Some(parsed);
        } else if obj.get("cards").and_then(Value::as_array).is_some() {
            col_json = Some(parsed);
        } else {
            return Err(DbError::BadRequest(
                "Unrecognized Arena export file (expected mtga_collection.json or mtga_decks.json)"
                    .into(),
            ));
        }
    }

    if col_json.is_none() && decks_json.is_none() {
        return Err(DbError::BadRequest(
            "Choose mtga_collection.json, mtga_decks.json, or both".into(),
        ));
    }

    let mut by_printing = 0usize;
    let mut by_name_hits = 0usize;
    let mut rebalanced_skipped = 0usize;
    let mut unknown: Vec<String> = Vec::new();
    let mut collection_imported = false;

    if let Some(cj) = col_json {
        let cards_arr = cj["cards"]
            .as_array()
            .ok_or_else(|| DbError::BadRequest("missing cards array".into()))?;
        let all_names: Vec<String> = cards_arr
            .iter()
            .filter_map(|v| v.get("name").and_then(Value::as_str))
            .map(|n| n.strip_prefix("A-").unwrap_or(n).to_string())
            .collect();
        let by_name_map = cards_db.lookup_by_names(&all_names);

        struct ResolvedRow {
            card: CardInfo,
            qty: i64,
        }
        let mut resolved: Vec<ResolvedRow> = Vec::new();
        for entry in cards_arr {
            let Some(name) = entry.get("name").and_then(Value::as_str) else {
                continue;
            };
            let qty = entry.get("count").and_then(Value::as_i64).unwrap_or(0);
            if qty <= 0 {
                continue;
            }
            let rebal = entry
                .get("rebalanced")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || name.starts_with("A-");
            if rebal {
                rebalanced_skipped += 1;
                continue;
            }
            let sc = entry.get("set").and_then(Value::as_str).unwrap_or("");
            let cn = entry
                .get("collector_number")
                .and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_i64().map(|n| n.to_string())))
                .unwrap_or_default();
            if let Some((card, exact)) = resolve_arena_entry(name, sc, &cn, cards_db, &by_name_map) {
                if exact {
                    by_printing += 1;
                } else {
                    by_name_hits += 1;
                }
                resolved.push(ResolvedRow { card, qty });
            } else {
                unknown.push(name.to_string());
            }
        }

        // An export with no cards, or none the card data knows, would empty the Arena
        // collection: refused, nothing changed (an exporter that could not read the game, or
        // card data not downloaded yet)
        if resolved.is_empty() {
            return Err(DbError::BadRequest(if unknown.is_empty() {
                "The Arena collection file lists no cards: nothing imported".into()
            } else {
                format!(
                    "None of the {} cards in the Arena collection file is in the card data (download the card data first?): nothing imported",
                    unknown.len()
                )
            }));
        }

        let inv_obj = cj.get("inventory").and_then(Value::as_object);
        let get_i = |k: &str| -> i64 {
            inv_obj
                .and_then(|o| o.get(k))
                .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
                .unwrap_or(0)
        };
        let exported = cj
            .get("export_date")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let imported = now_iso();
        let revision = uuid::Uuid::new_v4().simple().to_string();
        let wc_json = serde_json::json!({
            "common": get_i("WildCardCommons"),
            "uncommon": get_i("WildCardUnCommons"),
            "rare": get_i("WildCardRares"),
            "mythic": get_i("WildCardMythics"),
        });

        let mut conn = open_arena_db(arena_db_path)?;
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM inventory", [])?;
        {
            let mut ins = tx.prepare(
                "INSERT INTO inventory
                    (game, card_id, card_name, set_name, set_code, card_number, rarity,
                     type_line, mana_cost, colors, color_identity, price_usd, quantity,
                     condition, finish, timestamp, location, tags, added_at, added_quantity)
                 VALUES ('mtg', ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0.0, ?11,
                         'Near Mint', 'regular', ?12, '', '', ?12, ?11)",
            )?;
            for r in &resolved {
                let c = &r.card;
                ins.execute(params![
                    c.id,
                    c.name,
                    c.set_name,
                    c.set_code,
                    c.collector_number,
                    c.rarity,
                    c.type_line,
                    c.mana_cost,
                    c.colors,
                    c.color_identity,
                    r.qty,
                    imported,
                ])?;
            }
        }
        let kv_pairs = [
            ("exported", serde_json::to_string(&exported).unwrap_or_default()),
            ("imported", serde_json::to_string(&imported).unwrap_or_default()),
            ("revision", serde_json::to_string(&revision).unwrap_or_default()),
            ("wildcards", wc_json.to_string()),
            ("gold", get_i("Gold").to_string()),
            ("gems", get_i("Gems").to_string()),
        ];
        for (k, v) in kv_pairs {
            tx.execute(
                "INSERT INTO arena_account (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![k, v],
            )?;
        }
        tx.commit()?;
        collection_imported = true;
    }

    let mut decks_imported: Option<usize> = None;
    if let Some(dj) = decks_json {
        let decks_arr = dj["decks"]
            .as_array()
            .ok_or_else(|| DbError::BadRequest("missing decks array".into()))?;
        let mut parsed_decks = Vec::new();
        for d in decks_arr {
            let Some(aid) = d.get("id").and_then(Value::as_str) else {
                continue;
            };
            let name = d
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("Arena Deck")
                .chars()
                .take(80)
                .collect::<String>();
            let fmt = map_arena_format(d.get("format").and_then(Value::as_str).unwrap_or(""));

            let mut all_names = Vec::new();
            for key in ["commander", "deck", "sideboard"] {
                if let Some(arr) = d.get(key).and_then(Value::as_array) {
                    for c in arr {
                        if let Some(n) = c.get("name").and_then(Value::as_str) {
                            all_names.push(n.strip_prefix("A-").unwrap_or(n).to_string());
                        }
                    }
                }
            }
            let by_name_map = cards_db.lookup_by_names(&all_names);

            let mut merged: HashMap<(String, String), (Option<String>, i64)> = HashMap::new();
            for (key, board) in [("commander", "commander"), ("deck", "main"), ("sideboard", "side")] {
                if let Some(arr) = d.get(key).and_then(Value::as_array) {
                    for c in arr {
                        let Some(raw_name) = c.get("name").and_then(Value::as_str) else {
                            continue;
                        };
                        let qty = c.get("count").and_then(Value::as_i64).unwrap_or(0);
                        if qty <= 0 {
                            continue;
                        }
                        let sc = c.get("set").and_then(Value::as_str).unwrap_or("");
                        let cn = c
                            .get("collector_number")
                            .and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_i64().map(|n| n.to_string())))
                            .unwrap_or_default();
                        let (cname, cid) =
                            if let Some((info, _)) = resolve_arena_entry(raw_name, sc, &cn, cards_db, &by_name_map) {
                                (info.name, Some(info.id))
                            } else {
                                (raw_name.strip_prefix("A-").unwrap_or(raw_name).to_string(), None)
                            };
                        let entry = merged
                            .entry((cname, board.to_string()))
                            .or_insert((cid.clone(), 0));
                        entry.1 += qty;
                        if entry.0.is_none() {
                            entry.0 = cid;
                        }
                    }
                }
            }
            let cards_vec: Vec<(String, Option<String>, i64, String)> = merged
                .into_iter()
                .map(|((cname, board), (cid, qty))| (cname, cid, qty, board))
                .collect();
            parsed_decks.push((aid.to_string(), name, fmt, cards_vec));
        }

        let n = collection_db.replace_arena_decks(&parsed_decks)?;
        decks_imported = Some(n);
    }

    Ok(ArenaImportResult {
        arena: read_arena_summary(arena_db_path),
        collection_imported,
        decks_imported,
        by_printing,
        by_name: by_name_hits,
        rebalanced_skipped,
        unknown_count: unknown.len(),
        unknown: unknown.into_iter().take(50).collect(),
    })
}

pub fn arena_owned_by_name(arena_db_path: &Path) -> HashMap<String, i64> {
    let mut map = HashMap::new();
    if !arena_db_path.is_file() {
        return map;
    }
    let Ok(conn) = open_arena_db(arena_db_path) else {
        return map;
    };
    if let Ok(mut st) = conn.prepare(
        "SELECT LOWER(card_name), SUM(quantity) FROM inventory GROUP BY LOWER(card_name)",
    ) {
        if let Ok(rows) =
            st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
        {
            for (name, qty) in rows.flatten() {
                map.insert(name, qty);
            }
        }
    }
    map
}
