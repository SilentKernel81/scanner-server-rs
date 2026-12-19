//! The deck builder's card search (legacy `database.search_cards` and `GET /api/cards/search`):
//! every card of the card data, one per name, filtered as a deck is built - by name, type line,
//! rules text, colour identity, colours, mana value, the card's rarity, a format it is legal in,
//! the cards owned, the cards other decks use, a commander, where it is played (paper / Arena),
//! the mana it makes - by name or by popularity (EDHREC's rank), a page at a time.
//!
//! The card data must be the legacy importer's shape (`name_search`, `games`, `produced_mana` ...),
//! which the catalog update writes (`scryfall::write_cards_db_atomic`).

use crate::cards_db::name_key;
use rusqlite::types::Value as SqlValue;
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use std::path::Path;

/// MTG Arena's formats: a card legal, restricted or banned in one of them exists on Arena.
pub const ARENA_FORMATS: &[&str] = &["timeless", "historic", "brawl", "standardbrawl", "alchemy", "explorer"];

/// The search's filters. `None` / empty: not filtered.
#[derive(Debug, Default, Clone)]
pub struct CardQuery {
    /// Part of the name (or flavor name); the card of exactly this name first, then names starting with it
    pub name: String,
    /// Words of the type line, each one in it ("Legendary Creature")
    pub type_text: String,
    /// Part of the rules text ("lifelink")
    pub oracle_text: String,
    /// Colour letters the colour identity must fit within ("GW"); `Some("")`: colourless only
    pub identity: Option<String>,
    /// Colour letters the identity must include; "C": colourless only
    pub colors: String,
    /// Mana value; 7 means seven or more
    pub cmc: Option<f64>,
    /// The card's rarity (its Arena printing's when it has one: the wildcard that crafts it)
    pub rarity: String,
    /// A Scryfall format key the card is legal or restricted in
    pub legal_in: String,
    /// Only these cards (name keys): the cards owned
    pub only: Option<Vec<String>>,
    /// Not these cards (name keys): the cards other decks use
    pub exclude: Vec<String>,
    /// Only cards that can be a commander
    pub commander: bool,
    /// 'paper' or 'arena': only cards played there
    pub playable_in: Option<String>,
    /// Mana letters it must be able to make ("G", "WU"; "C" colourless)
    pub produces: String,
    /// 'popularity': EDHREC's rank first (else by name)
    pub sort: String,
    pub limit: usize,
    pub offset: usize,
    /// The price source shown (`prices::PRICE_SOURCES`' id: 'scryfall_usd', 'scryfall_eur', a
    /// shop's); a shop's prices are read from `shop_prices` (its file), when there is one
    pub price_source: String,
    pub shop_prices: Option<std::path::PathBuf>,
}

/// A printing's (regular, foil, etched) prices in the source shown, as SQL on the card row
/// `alias`: the source's own columns, never another currency's (legacy copied them into
/// `price` when the source changed; the card data written here keeps `price` in dollars).
fn price_columns(source: &str, alias: &str, shops: bool) -> [String; 3] {
    let shop = |col: &str| {
        if shops {
            format!("(SELECT s.{col} FROM shops.shop_prices s WHERE s.id = {alias}.id)")
        } else {
            "NULL".to_string()
        }
    };
    match source {
        "scryfall_eur" => [format!("{alias}.price_eur"), format!("{alias}.price_eur_foil"), "NULL".into()],
        "cardkingdom_usd" => [shop("cardkingdom"), shop("cardkingdom_foil"), shop("cardkingdom_etched")],
        "manapool_usd" => [shop("manapool"), shop("manapool_foil"), shop("manapool_etched")],
        _ => [format!("{alias}.price_usd"), format!("{alias}.price_usd_foil"), format!("{alias}.price_usd_etched")],
    }
}

/// A card found: the deck builder's card (legacy `deck_card_payload`).
#[derive(Debug, Clone, Serialize)]
pub struct FoundCard {
    pub id: String,
    pub name: String,
    pub type_line: String,
    pub mana_cost: String,
    pub cmc: Option<f64>,
    pub colors: Vec<String>,
    pub identity: Vec<String>,
    pub rarity: String,
    pub oracle_text: String,
    pub power: Option<String>,
    pub toughness: Option<String>,
    pub loyalty: Option<String>,
    pub defense: Option<String>,
    pub produced_mana: Vec<String>,
    pub edhrec_rank: Option<i64>,
    pub game_changer: bool,
    pub image_uri: String,
    pub back_image_uri: String,
    /// The cheapest printing's price: what completing a deck costs at least
    pub price: Option<f64>,
    #[serde(skip)]
    pub key: String,
}

fn escape_like(s: &str) -> String {
    s.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

fn letters(s: &str) -> String {
    s.to_ascii_uppercase()
}

fn json_list(raw: Option<String>) -> Vec<String> {
    raw.and_then(|r| serde_json::from_str::<Vec<String>>(&r).ok()).unwrap_or_default()
}

/// Search the card data. Returns the page of cards and whether there are more.
pub fn search(cards_db: &Path, q: &CardQuery) -> Result<(Vec<FoundCard>, bool), String> {
    let conn = Connection::open_with_flags(cards_db, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .map_err(|e| format!("The card data could not be opened: {e}"))?;
    let _ = conn.busy_timeout(std::time::Duration::from_secs(3));
    let shops = matches!(q.price_source.as_str(), "cardkingdom_usd" | "manapool_usd")
        && q.shop_prices.as_ref().is_some_and(|f| f.is_file())
        && conn
            .execute("ATTACH DATABASE ?1 AS shops", [q.shop_prices.as_ref().unwrap().to_string_lossy().to_string()])
            .is_ok();
    let [own, own_foil, own_etched] = price_columns(&q.price_source, "c", shops);
    let [any, any_foil, any_etched] = price_columns(&q.price_source, "p", shops);
    let has_column = |name: &str| -> bool {
        conn.prepare("SELECT 1 FROM pragma_table_info('cards') WHERE name = ?1")
            .and_then(|mut st| st.exists([name]))
            .unwrap_or(false)
    };
    if !has_column("name_search") || !has_column("produced_mana") {
        return Err("The card data is too old for the deck search: update it (Admin > Card Data)".into());
    }
    let limit = q.limit.clamp(1, 200);

    // Legal nowhere ('{}': tokens, emblems, Un-cards) is never offered; NULL: a card data from
    // before legalities were stored
    let mut wh: Vec<String> = vec!["COALESCE(name, '') != ''".into(), "COALESCE(legalities, '') != '{}'".into()];
    let mut params: Vec<SqlValue> = Vec::new();
    let text = |s: String| SqlValue::Text(s);

    if let Some(place) = q.playable_in.as_deref().filter(|p| !p.is_empty()) {
        if place != "paper" && place != "arena" {
            return Err(format!("Unknown place to play: {place}"));
        }
        // games '[]' or NULL: not known - not left out
        wh.push("(COALESCE(games, '[]') = '[]' OR games LIKE ?)".into());
        params.push(text(format!("%\"{place}\"%")));
        if place == "arena" {
            // And it has a say in one of Arena's formats: Scryfall also lists Arena printings
            // no deck can play (Alchemy: Dominaria's Black Lotus)
            let any: Vec<String> = ARENA_FORMATS
                .iter()
                .map(|f| format!("json_extract(legalities, '$.{f}') IN ('legal', 'restricted', 'banned')"))
                .collect();
            wh.push(format!("(legalities IS NULL OR {})", any.join(" OR ")));
        }
    }
    let mut order = "name".to_string();
    let mut order_params: Vec<SqlValue> = Vec::new();
    let key = name_key(&q.name);
    if !key.is_empty() {
        let esc = escape_like(&key);
        order = "(name_search = ?) DESC, (name_search LIKE ? ESCAPE '\\') DESC, name".into();
        order_params = vec![text(key.clone()), text(format!("{esc}%"))];
        wh.push("(name_search LIKE ? ESCAPE '\\' OR flavor_search LIKE ? ESCAPE '\\')".into());
        params.push(text(format!("%{esc}%")));
        params.push(text(format!("%{esc}%")));
    }
    for word in q.type_text.split_whitespace() {
        wh.push("type_line LIKE ? ESCAPE '\\'".into());
        params.push(text(format!("%{}%", escape_like(word))));
    }
    if !q.oracle_text.trim().is_empty() {
        wh.push("oracle_text LIKE ? ESCAPE '\\'".into());
        params.push(text(format!("%{}%", escape_like(q.oracle_text.trim()))));
    }
    if let Some(identity) = &q.identity {
        let within = letters(identity);
        for c in "WUBRG".chars() {
            if !within.contains(c) {
                wh.push("COALESCE(color_identity, '') NOT LIKE ?".into());
                params.push(text(format!("%\"{c}\"%")));
            }
        }
    }
    let colors = letters(&q.colors);
    if colors.contains('C') {
        wh.push("color_identity = '[]'".into());
    }
    for c in colors.chars().filter(|c| "WUBRG".contains(*c)) {
        wh.push("color_identity LIKE ?".into());
        params.push(text(format!("%\"{c}\"%")));
    }
    if let Some(cmc) = q.cmc {
        wh.push(if cmc >= 7.0 { "cmc >= ?".into() } else { "cmc = ?".into() });
        params.push(SqlValue::Real(cmc));
    }
    for c in letters(&q.produces).chars().filter(|c| "WUBRGC".contains(*c)) {
        wh.push("produced_mana LIKE ?".into());
        params.push(text(format!("%\"{c}\"%")));
    }
    match q.sort.as_str() {
        "" | "name" => {}
        "popularity" => {
            // After the exactly named card and the names starting with the text
            order = format!("{}edhrec_rank IS NULL, edhrec_rank, name", &order[..order.len() - "name".len()]);
        }
        other => return Err(format!("Unknown sort: {other}")),
    }
    // The rarity is the CARD's (card_rarity, after the grouping): a filter on the printings kept
    // any card with one printing of that rarity (a Forest was "rare" for its promos)
    let mut having = String::new();
    let mut having_params: Vec<SqlValue> = Vec::new();
    if !q.rarity.trim().is_empty() {
        having = " HAVING card_rarity = ?".into();
        having_params.push(text(q.rarity.trim().to_ascii_lowercase()));
    }
    if q.commander {
        let front = "CASE WHEN instr(type_line, ' // ') > 0 THEN substr(type_line, 1, instr(type_line, ' // ') - 1) ELSE type_line END";
        wh.push(format!(
            "(({front} LIKE '%Legendary%' AND {front} LIKE '%Creature%') OR COALESCE(oracle_text, '') LIKE '%can be your commander%')"
        ));
    }
    let format = q.legal_in.trim().to_ascii_lowercase();
    if !format.is_empty() {
        if !format.chars().all(|c| c.is_ascii_lowercase()) {
            return Err(format!("Unknown format: {format}"));
        }
        wh.push(format!("json_extract(legalities, '$.{format}') IN ('legal', 'restricted')"));
    }
    if let Some(only) = &q.only {
        if only.is_empty() {
            return Ok((Vec::new(), false));
        }
        wh.push("name_search IN (SELECT value FROM json_each(?))".into());
        params.push(text(serde_json::to_string(only).unwrap_or_default()));
    }
    if !q.exclude.is_empty() {
        wh.push("name_search NOT IN (SELECT value FROM json_each(?))".into());
        params.push(text(serde_json::to_string(&q.exclude).unwrap_or_default()));
    }

    // One printing per name: the one with a picture, in non-foil, the newest
    let sql = format!(
        "SELECT c.id, c.name, c.type_line, c.mana_cost, c.cmc, c.colors, c.color_identity, c.oracle_text,
                c.power, c.toughness, c.loyalty, c.defense, c.produced_mana, c.edhrec_rank, c.game_changer,
                c.image_uri, c.back_image_uri, {own}, {own_foil}, {own_etched}, c.rarity, c.name_search,
                MAX((CASE WHEN image_uri != '' THEN '1' ELSE '0' END)
                    || (CASE WHEN finishes LIKE '%\"nonfoil\"%' THEN '1' ELSE '0' END)
                    || COALESCE(released_at, '')) AS _pick,
                (SELECT MIN(COALESCE({any}, {any_foil}, {any_etched})) FROM cards p
                 WHERE p.name_search = c.name_search) AS cheapest,
                (SELECT p.rarity FROM cards p WHERE p.name_search = c.name_search
                 ORDER BY COALESCE(p.games, '') LIKE '%\"arena\"%' DESC,
                          CASE p.rarity WHEN 'common' THEN 0 WHEN 'uncommon' THEN 1 WHEN 'rare' THEN 2
                                        WHEN 'mythic' THEN 3 ELSE 4 END LIMIT 1) AS card_rarity
         FROM cards c WHERE {where_} GROUP BY c.name{having} ORDER BY {order} LIMIT ? OFFSET ?",
        where_ = wh.join(" AND ")
    );
    let mut all: Vec<SqlValue> = params;
    all.extend(having_params);
    all.extend(order_params);
    all.push(SqlValue::Integer(limit as i64 + 1));
    all.push(SqlValue::Integer(q.offset as i64));
    let mut st = conn.prepare(&sql).map_err(|e| format!("card search: {e}"))?;
    let rows = st
        .query_map(rusqlite::params_from_iter(all), |r| {
            let price: Option<f64> = r.get(17)?;
            let foil: Option<f64> = r.get(18)?;
            let etched: Option<f64> = r.get(19)?;
            let cheapest: Option<f64> = r.get(23)?;
            let printing_rarity: Option<String> = r.get(20)?;
            let card_rarity: Option<String> = r.get(24)?;
            Ok(FoundCard {
                id: r.get(0)?,
                name: r.get(1)?,
                type_line: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                mana_cost: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                cmc: r.get(4)?,
                colors: json_list(r.get(5)?),
                identity: json_list(r.get(6)?),
                oracle_text: r.get::<_, Option<String>>(7)?.unwrap_or_default(),
                power: r.get(8)?,
                toughness: r.get(9)?,
                loyalty: r.get(10)?,
                defense: r.get(11)?,
                produced_mana: json_list(r.get(12)?),
                edhrec_rank: r.get(13)?,
                game_changer: r.get::<_, Option<i64>>(14)?.unwrap_or(0) != 0,
                image_uri: r.get::<_, Option<String>>(15)?.unwrap_or_default(),
                back_image_uri: r.get::<_, Option<String>>(16)?.unwrap_or_default(),
                price: cheapest.filter(|p| *p > 0.0).or(price).or(foil).or(etched),
                rarity: card_rarity.or(printing_rarity).unwrap_or_default(),
                key: r.get::<_, Option<String>>(21)?.unwrap_or_default(),
            })
        })
        .map_err(|e| format!("card search: {e}"))?;
    let mut cards: Vec<FoundCard> = rows.flatten().collect();
    let more = cards.len() > limit;
    cards.truncate(limit);
    Ok((cards, more))
}
