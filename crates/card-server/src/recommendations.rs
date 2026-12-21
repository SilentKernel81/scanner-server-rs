//! Deck ideas from other sites (porting plan, Phase 7; legacy `core/recommendations.py`):
//!
//! - EDHREC: the cards played with a commander (inclusion %, synergy);
//! - Archidekt: popular public decks of a commander, a format, or with a card; a deck by URL;
//! - Moxfield: popular public decks of a format; a deck by URL.
//!
//! None of them is an API meant for programs (they are the sites' own JSON endpoints), so every
//! answer is cached, requests to a site are spaced out, and a site that fails or changes gives
//! [`Unavailable`]: the page says so for that panel and everything else works. Nothing here runs
//! while scanning.
//!
//! The cache is its own file, `data/web_cache.db` (legacy's schema and file: one left by the old
//! server is used as it is). It can be deleted at any time, it is in no backup, and writing to it
//! never waits on, or holds up, a collection. Bodies are compressed; entries older than
//! [`MAX_AGE`] go, and the oldest make room when it grows past [`MAX_BYTES`].

use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const DAY: f64 = 86_400.0;
pub const MAX_AGE: f64 = 90.0 * DAY;
pub const MAX_BYTES: i64 = 200 * 1024 * 1024;
pub const MAX_ENTRY_BYTES: usize = 8 * 1024 * 1024;
const PRUNE_EVERY: usize = 25;
const TIMEOUT: Duration = Duration::from_secs(10);
/// A search by card can take Archidekt half a minute the first time (it runs in the background)
const SLOW_TIMEOUT: Duration = Duration::from_secs(45);
const USER_AGENT: &str = "CardScanner/1.0 (personal collection tool)";

/// Archidekt's `deckFormat` numbers
pub const ARCHIDEKT_FORMATS: [(&str, i64); 7] = [
    ("standard", 1),
    ("modern", 2),
    ("commander", 3),
    ("legacy", 4),
    ("vintage", 5),
    ("pauper", 6),
    ("pioneer", 15),
];
const MOXFIELD_BOARDS: [(&str, &str); 5] = [
    ("commanders", "commander"),
    ("mainboard", "main"),
    ("sideboard", "side"),
    ("companions", "side"),
    ("maybeboard", "maybe"),
];

/// A site didn't answer, or answered with something this code doesn't understand.
#[derive(Debug, Clone, PartialEq)]
pub struct Unavailable(pub String);

impl std::fmt::Display for Unavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<Unavailable> for crate::auth::ApiError {
    fn from(e: Unavailable) -> Self {
        crate::auth::ApiError {
            status: axum::http::StatusCode::BAD_GATEWAY,
            message: e.0,
            code: Some("unavailable"),
        }
    }
}

/// Where each site is: the real ones, or a stand-in (tests).
#[derive(Debug, Clone)]
pub struct Sites {
    pub edhrec: String,
    pub archidekt: String,
    pub moxfield: String,
    /// MTGJSON's API (the printed precons)
    pub mtgjson: String,
}

impl Default for Sites {
    fn default() -> Self {
        Sites {
            edhrec: "https://json.edhrec.com/pages".into(),
            archidekt: "https://archidekt.com/api/decks".into(),
            moxfield: "https://api2.moxfield.com".into(),
            mtgjson: "https://mtgjson.com/api/v5".into(),
        }
    }
}

pub struct Recommendations {
    cache_file: PathBuf,
    pub sites: Sites,
    /// Between two requests to the same site
    pub min_interval: Duration,
    client: reqwest::Client,
    /// Per site: one request at a time, and when the last one went
    site_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<Option<Instant>>>>>,
    cache_lock: Mutex<()>,
    writes: AtomicUsize,
}

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

fn host_of(url: &str) -> String {
    url.split("://").nth(1).unwrap_or(url).split('/').next().unwrap_or("").to_string()
}

impl Recommendations {
    pub fn new(data_dir: &Path) -> Self {
        Self::with_sites(data_dir, Sites::default(), Duration::from_secs(1))
    }

    pub fn with_sites(data_dir: &Path, sites: Sites, min_interval: Duration) -> Self {
        let rec = Recommendations {
            cache_file: data_dir.join("web_cache.db"),
            sites,
            min_interval,
            client: reqwest::Client::builder()
                .user_agent(USER_AGENT)
                .build()
                .unwrap_or_default(),
            site_locks: Mutex::new(HashMap::new()),
            cache_lock: Mutex::new(()),
            writes: AtomicUsize::new(0),
        };
        if let Err(e) = rec.prune() {
            tracing::warn!("web cache: {e}");
        }
        rec
    }

    /// The cache's connection (made on first use: a server that never asks has no file).
    fn connect(&self) -> rusqlite::Result<Connection> {
        let conn = Connection::open(&self.cache_file)?;
        conn.busy_timeout(Duration::from_secs(10))?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS web_cache (
                 url TEXT PRIMARY KEY, fetched_at REAL NOT NULL, size INTEGER NOT NULL, body BLOB NOT NULL);
             CREATE INDEX IF NOT EXISTS idx_web_cache_age ON web_cache(fetched_at);",
        )?;
        Ok(conn)
    }

    /// Drop what is too old to be used again, then the oldest answers until the rest fits.
    pub fn prune(&self) -> rusqlite::Result<()> {
        if !self.cache_file.is_file() {
            return Ok(());
        }
        let _g = self.cache_lock.lock().unwrap_or_else(|p| p.into_inner());
        let conn = self.connect()?;
        conn.execute("DELETE FROM web_cache WHERE fetched_at < ?1", params![now() - MAX_AGE])?;
        let mut total: i64 = conn.query_row("SELECT COALESCE(SUM(size), 0) FROM web_cache", [], |r| r.get(0))?;
        if total > MAX_BYTES {
            let rows: Vec<(String, i64)> = conn
                .prepare("SELECT url, size FROM web_cache ORDER BY fetched_at")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?;
            for (url, size) in rows {
                conn.execute("DELETE FROM web_cache WHERE url = ?1", params![url])?;
                total -= size;
                if total <= MAX_BYTES {
                    break;
                }
            }
        }
        Ok(())
    }

    /// The cached answer for a URL when it is younger than `max_age` seconds.
    pub fn cached(&self, url: &str, max_age: f64) -> Option<Value> {
        if !self.cache_file.is_file() {
            return None;
        }
        let _g = self.cache_lock.lock().unwrap_or_else(|p| p.into_inner());
        let conn = self.connect().ok()?;
        let (fetched, body): (f64, Vec<u8>) = conn
            .query_row("SELECT fetched_at, body FROM web_cache WHERE url = ?1", params![url], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()
            .ok()??;
        if now() - fetched >= max_age {
            return None;
        }
        let mut text = Vec::new();
        ZlibDecoder::new(&body[..]).read_to_end(&mut text).ok()?;
        serde_json::from_slice(&text).ok() // unreadable: fetched again
    }

    /// Only a cache: an answer that cannot be kept is still the answer (asked for again next time).
    fn store(&self, url: &str, data: &Value) {
        let packed = (|| {
            let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
            enc.write_all(&serde_json::to_vec(data).ok()?).ok()?;
            enc.finish().ok()
        })();
        let Some(packed) = packed.filter(|p| p.len() <= MAX_ENTRY_BYTES) else {
            return;
        };
        let written = {
            let _g = self.cache_lock.lock().unwrap_or_else(|p| p.into_inner());
            self.connect().and_then(|conn| {
                conn.execute(
                    "INSERT OR REPLACE INTO web_cache VALUES (?1, ?2, ?3, ?4)",
                    params![url, now(), packed.len() as i64, packed],
                )
            })
        };
        match written {
            Err(e) => tracing::warn!("The answer of {url} could not be cached: {e}"),
            Ok(_) => {
                if self.writes.fetch_add(1, Ordering::Relaxed) % PRUNE_EVERY == PRUNE_EVERY - 1 {
                    let _ = self.prune();
                }
            }
        }
    }

    /// JSON at a URL: from the cache, or asked for (one request at a time per site, spaced out).
    /// A 404 is remembered as `{"_missing": true}`: asking again won't help.
    pub async fn get(&self, url: &str, max_age: f64, timeout: Duration) -> Result<Value, Unavailable> {
        if let Some(v) = self.cached(url, max_age) {
            return Ok(v);
        }
        let site = host_of(url);
        let lock = {
            let mut locks = self.site_locks.lock().unwrap_or_else(|p| p.into_inner());
            locks.entry(site.clone()).or_default().clone()
        };
        let mut last = lock.lock().await;
        if let Some(v) = self.cached(url, max_age) {
            return Ok(v); // fetched meanwhile
        }
        if let Some(at) = *last {
            let wait = self.min_interval.saturating_sub(at.elapsed());
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
        }
        let unavailable = |e: String| {
            tracing::warn!("{site} not available: {e}");
            Unavailable(format!("{site} is not available right now"))
        };
        let response = self
            .client
            .get(url)
            .header("Accept", "application/json")
            .timeout(timeout)
            .send()
            .await;
        *last = Some(Instant::now());
        let response = response.map_err(|e| unavailable(e.to_string()))?;
        let data = if response.status() == reqwest::StatusCode::NOT_FOUND {
            json!({"_missing": true})
        } else if !response.status().is_success() {
            return Err(unavailable(format!("HTTP {}", response.status())));
        } else {
            response.json::<Value>().await.map_err(|e| unavailable(e.to_string()))?
        };
        self.store(url, &data);
        Ok(data)
    }

    // -- EDHREC --------------------------------------------------------------

    /// A commander's (or a pair's) page of a kind ("commanders"), or None when EDHREC has none.
    async fn edhrec_page(&self, kind: &str, commanders: &[String]) -> Result<Option<Value>, Unavailable> {
        let mut slug = commanders.iter().map(|n| edhrec_slug(n)).collect::<Vec<_>>().join("-");
        // A pair is filed under one order of the two names; the other redirects
        for _ in 0..2 {
            let page = self.get(&format!("{}/{kind}/{slug}.json", self.sites.edhrec), 7.0 * DAY, TIMEOUT).await?;
            if let Some(to) = page.get("redirect").and_then(Value::as_str) {
                slug = to.trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string();
                continue;
            }
            return Ok((!is_missing(&page)).then_some(page));
        }
        Ok(None)
    }

    /// Cards played with a commander, or None when EDHREC has no page for it.
    pub async fn commander_cards(&self, commanders: &[String]) -> Result<Option<CommanderCards>, Unavailable> {
        let Some(page) = self.edhrec_page("commanders", commanders).await? else {
            return Ok(None);
        };
        let slug = commanders.iter().map(|n| edhrec_slug(n)).collect::<Vec<_>>().join("-");
        parse_commander_cards(&page, &slug).map(Some)
    }

    /// EDHREC's average deck for a commander (or partner pair), or None when EDHREC has none.
    pub async fn average_deck(&self, commanders: &[String]) -> Result<Option<Vec<SiteEntry>>, Unavailable> {
        let Some(page) = self.edhrec_page("average-decks", commanders).await? else {
            return Ok(None);
        };
        parse_average_deck(&page).map(Some)
    }

    // -- Archidekt / Moxfield -----------------------------------------------

    /// Most viewed public decks with a commander, with a card in a format (Archidekt only:
    /// Moxfield's search can't be narrowed by card name), or of a format (both). Returns the
    /// decks and messages about the sites that didn't answer.
    pub async fn popular_decks(
        &self,
        commander: Option<&str>,
        deck_format: &str,
        limit: usize,
        card: Option<&str>,
    ) -> (Vec<PopularDeck>, Vec<String>) {
        let mut decks = Vec::new();
        let mut problems = Vec::new();
        let archidekt_format = |f: &str| ARCHIDEKT_FORMATS.iter().find(|(n, _)| *n == f).map(|(_, n)| *n);
        if commander.is_some() || archidekt_format(deck_format).is_some() {
            let query = match (commander, card) {
                (Some(c), _) => format!("commanderName={}&deckFormat=3", encode(c)),
                (None, Some(card)) => format!("cardName={}&deckFormat={}", encode(card), archidekt_format(deck_format).unwrap_or(0)),
                (None, None) => format!("deckFormat={}", archidekt_format(deck_format).unwrap_or(0)),
            };
            let url = format!("{}/v3/?{query}&orderBy=-viewCount&pageSize={limit}", self.sites.archidekt);
            let timeout = if card.is_some() { SLOW_TIMEOUT } else { TIMEOUT };
            match self.get(&url, DAY, timeout).await {
                Err(e) => problems.push(e.0),
                Ok(page) if is_missing(&page) => {}
                Ok(page) => match parse_archidekt_search(&page, limit) {
                    Some(found) => decks.extend(found),
                    None => problems.push("Archidekt's data has changed - its decks are not available".into()),
                },
            }
        }
        if commander.is_none() && card.is_none() {
            let url = format!(
                "{}/v2/decks/search?pageNumber=1&pageSize={limit}&fmt={}&sortType=views&sortDirection=Descending",
                self.sites.moxfield,
                encode(deck_format)
            );
            match self.get(&url, DAY, TIMEOUT).await {
                Err(e) => problems.push(e.0),
                Ok(page) if is_missing(&page) => {}
                Ok(page) => match parse_moxfield_search(&page, limit) {
                    Some(found) => decks.extend(found),
                    None => problems.push("Moxfield's data has changed - its decks are not available".into()),
                },
            }
        }
        decks.sort_by(|a, b| b.views.cmp(&a.views));
        (decks, problems)
    }

    /// A public Moxfield or Archidekt deck. Only the deck's id is taken from what was pasted:
    /// the request always goes to the site's own address.
    pub async fn deck_from_url(&self, url: &str) -> Result<SiteDeck, DeckUrlError> {
        match deck_url_id(url) {
            Some(DeckId::Moxfield(id)) => {
                let deck = self.get(&format!("{}/v3/decks/all/{id}", self.sites.moxfield), DAY, TIMEOUT).await?;
                if is_missing(&deck) {
                    return Err(Unavailable("Moxfield does not show this deck (private, deleted, or access is blocked)".into()).into());
                }
                parse_moxfield_deck(&deck)
                    .ok_or_else(|| Unavailable("Moxfield's data has changed - the deck could not be read".into()).into())
            }
            Some(DeckId::Archidekt(id)) => {
                let deck = self.get(&format!("{}/{id}/", self.sites.archidekt), DAY, TIMEOUT).await?;
                if is_missing(&deck) {
                    return Err(Unavailable("Archidekt does not show this deck (private or deleted)".into()).into());
                }
                parse_archidekt_deck(&deck)
                    .ok_or_else(|| Unavailable("Archidekt's data has changed - the deck could not be read".into()).into())
            }
            None => Err(DeckUrlError::NotADeck),
        }
    }
}

impl Recommendations {
    /// MTGJSON's printed precons, newest first (the list is fetched at most once a week).
    pub async fn precon_list(&self) -> Result<Vec<PreconListing>, Unavailable> {
        let page = self.get(&format!("{}/DeckList.json", self.sites.mtgjson), 7.0 * DAY, SLOW_TIMEOUT).await?;
        if is_missing(&page) {
            return Err(Unavailable("MTGJSON's deck list is not available".into()));
        }
        parse_precon_list(&page)
            .ok_or_else(|| Unavailable("MTGJSON's deck list has changed - precons are not available".into()))
    }

    /// A printed precon's cards (the printings in the box), or None when MTGJSON has no such
    /// deck. `file` is MTGJSON's file name, checked before it goes into a URL.
    pub async fn precon(&self, file: &str) -> Result<Option<Vec<PreconEntry>>, Unavailable> {
        if !valid_precon_file(file) {
            return Ok(None);
        }
        // Printed decks don't change
        let page = self.get(&format!("{}/decks/{file}.json", self.sites.mtgjson), MAX_AGE, SLOW_TIMEOUT).await?;
        if is_missing(&page) {
            return Ok(None);
        }
        parse_precon(&page)
            .map(Some)
            .ok_or_else(|| Unavailable("MTGJSON's deck has changed - it could not be read".into()))
    }
}

/// The kinds of MTGJSON deck that are a box someone buys, and the format each is played in.
pub const PRECON_TYPES: &[(&str, &str)] = &[
    ("Commander Deck", "commander"),
    ("Challenger Deck", "standard"),
    ("Pioneer Challenger Deck", "pioneer"),
    // Sold beside a set, made of its cards (the yearly two-deck Starter Kits among them)
    ("Theme Deck", "standard"),
    ("Intro Pack", "standard"),
    ("Planeswalker Deck", "standard"),
    ("Starter Kit", "standard"),
    ("Arena Starter Kit", "standard"),
    ("Spellslinger Starter Kit", "standard"),
    ("Starter Deck", "standard"),
    ("Welcome Deck", "standard"),
    ("Event Deck", "standard"),
    ("Clash Pack", "standard"),
    // Reprints from many sets
    ("Jumpstart", "legacy"),
    ("Duel Deck", "legacy"),
    ("Game Night Deck", "legacy"),
    ("Guild Kit", "legacy"),
    ("Premium Deck", "legacy"),
    ("World Championship Deck", "legacy"),
    ("Modern Event Deck", "modern"),
];

#[derive(Debug, Clone, Serialize)]
pub struct PreconListing {
    /// MTGJSON's file name: the precon's id here
    pub file: String,
    pub name: String,
    /// MTGJSON's kind ("Commander Deck", ...)
    pub kind: String,
    pub format: String,
    pub released: String,
    pub set: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PreconEntry {
    pub name: String,
    pub quantity: i64,
    /// commander / main / side
    pub board: String,
    pub scryfall_id: Option<String>,
    /// The printing in the box
    pub set: String,
    pub number: String,
    /// regular / foil / etched
    pub finish: String,
}

/// MTGJSON's file names are letters, digits, `_` and `-`.
pub fn valid_precon_file(file: &str) -> bool {
    !file.is_empty() && file.len() <= 120 && file.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn parse_precon_list(page: &Value) -> Option<Vec<PreconListing>> {
    let decks = page.get("data")?.as_array()?;
    let mut out: Vec<PreconListing> = decks
        .iter()
        .filter_map(|d| {
            let kind = d.get("type")?.as_str()?;
            let format = PRECON_TYPES.iter().find(|(k, _)| *k == kind)?.1;
            let file = d.get("fileName")?.as_str()?;
            if !valid_precon_file(file) {
                return None;
            }
            Some(PreconListing {
                file: file.to_string(),
                name: d.get("name")?.as_str()?.to_string(),
                kind: kind.to_string(),
                format: format.to_string(),
                released: d.get("releaseDate").and_then(Value::as_str).unwrap_or("").to_string(),
                set: d.get("code").and_then(Value::as_str).unwrap_or("").to_string(),
            })
        })
        .collect();
    out.sort_by(|a, b| b.released.cmp(&a.released).then_with(|| a.name.cmp(&b.name)));
    Some(out)
}

pub fn parse_precon(page: &Value) -> Option<Vec<PreconEntry>> {
    let deck = page.get("data")?.as_object()?;
    let mut out = Vec::new();
    for (key, board) in [("commander", "commander"), ("mainBoard", "main"), ("sideBoard", "side")] {
        let Some(cards) = deck.get(key) else { continue };
        for card in cards.as_array()? {
            let name = card.get("name")?.as_str()?.to_string();
            let flag = |k: &str| card.get(k).and_then(Value::as_bool).unwrap_or(false);
            out.push(PreconEntry {
                name,
                quantity: card.get("count").and_then(Value::as_i64).unwrap_or(1).max(1),
                board: board.to_string(),
                scryfall_id: card
                    .get("identifiers")
                    .and_then(|i| i.get("scryfallId"))
                    .and_then(Value::as_str)
                    .map(str::to_string),
                set: card.get("setCode").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase(),
                number: card.get("number").and_then(Value::as_str).unwrap_or("").to_string(),
                finish: if flag("isEtched") { "etched" } else if flag("isFoil") { "foil" } else { "regular" }.into(),
            });
        }
    }
    Some(out)
}

#[derive(Debug)]
pub enum DeckUrlError {
    NotADeck,
    Unavailable(Unavailable),
}

impl From<Unavailable> for DeckUrlError {
    fn from(e: Unavailable) -> Self {
        DeckUrlError::Unavailable(e)
    }
}

impl From<DeckUrlError> for crate::auth::ApiError {
    fn from(e: DeckUrlError) -> Self {
        match e {
            DeckUrlError::NotADeck => crate::auth::ApiError::bad_request(
                "Paste the address of a Moxfield or Archidekt deck (moxfield.com/decks/..., archidekt.com/decks/...)",
            ),
            DeckUrlError::Unavailable(u) => u.into(),
        }
    }
}

fn is_missing(v: &Value) -> bool {
    v.get("_missing").and_then(Value::as_bool).unwrap_or(false)
}

fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A letter without its accent (the Latin letters card names use; others are dropped by the slug)
fn plain_letter(c: char) -> char {
    match c {
        'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' | 'Á' | 'À' | 'Â' | 'Ä' | 'Ã' | 'Å' => 'a',
        'é' | 'è' | 'ê' | 'ë' | 'É' | 'È' | 'Ê' | 'Ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' | 'Í' | 'Ì' | 'Î' | 'Ï' => 'i',
        'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'Ó' | 'Ò' | 'Ô' | 'Ö' | 'Õ' => 'o',
        'ú' | 'ù' | 'û' | 'ü' | 'Ú' | 'Ù' | 'Û' | 'Ü' => 'u',
        'ñ' | 'Ñ' => 'n',
        'ç' | 'Ç' => 'c',
        'ý' | 'ÿ' | 'Ý' => 'y',
        other => other,
    }
}

/// "Atraxa, Praetors' Voice" -> "atraxa-praetors-voice" (the front face of a double-faced card)
pub fn edhrec_slug(name: &str) -> String {
    let front = name.split(" // ").next().unwrap_or(name);
    let text: String = front
        .chars()
        .map(plain_letter)
        .flat_map(char::to_lowercase)
        .map(|c| if c == '-' { ' ' } else { c })
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c.is_whitespace())
        .collect();
    text.split_whitespace().collect::<Vec<_>>().join("-")
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Suggestion {
    pub name: String,
    pub decks: i64,
    /// % of the commander's decks that play it
    pub inclusion: i64,
    pub synergy: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SuggestionGroup {
    pub title: String,
    pub cards: Vec<Suggestion>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CommanderCards {
    /// Decks EDHREC counted
    pub decks: i64,
    pub url: String,
    pub categories: Vec<SuggestionGroup>,
}

pub fn parse_commander_cards(page: &Value, slug: &str) -> Result<CommanderCards, Unavailable> {
    let changed = || Unavailable("EDHREC's data has changed - suggestions are not available".into());
    let lists = page
        .pointer("/container/json_dict/cardlists")
        .and_then(Value::as_array)
        .ok_or_else(changed)?;
    let mut total = 0i64;
    let mut categories = Vec::new();
    for list in lists {
        let views = list.get("cardviews").and_then(Value::as_array).ok_or_else(changed)?;
        let mut cards = Vec::new();
        for v in views {
            let name = v.get("name").and_then(Value::as_str).ok_or_else(changed)?;
            let potential = v.get("potential_decks").and_then(Value::as_i64).unwrap_or(0);
            let decks = v.get("num_decks").and_then(Value::as_i64).unwrap_or(0);
            total = total.max(potential);
            cards.push(Suggestion {
                name: name.to_string(),
                decks,
                inclusion: if potential > 0 { (100.0 * decks as f64 / potential as f64).round() as i64 } else { 0 },
                synergy: (100.0 * v.get("synergy").and_then(Value::as_f64).unwrap_or(0.0)).round() as i64,
            });
        }
        if !cards.is_empty() {
            let title = list.get("header").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or("Cards");
            categories.push(SuggestionGroup { title: title.to_string(), cards });
        }
    }
    Ok(CommanderCards { decks: total, url: format!("https://edhrec.com/commanders/{slug}"), categories })
}

#[derive(Debug, Clone, Serialize)]
pub struct PopularDeck {
    pub source: String,
    pub name: String,
    pub author: String,
    pub views: i64,
    pub cards: i64,
    pub url: String,
}

pub fn parse_archidekt_search(page: &Value, limit: usize) -> Option<Vec<PopularDeck>> {
    let results = page.get("results")?.as_array()?;
    results
        .iter()
        .take(limit)
        .map(|d| {
            Some(PopularDeck {
                source: "Archidekt".into(),
                name: d.get("name")?.as_str()?.to_string(),
                author: d.pointer("/owner/username").and_then(Value::as_str).unwrap_or("").to_string(),
                views: d.get("viewCount").and_then(Value::as_i64).unwrap_or(0),
                cards: d.get("size").and_then(Value::as_i64).unwrap_or(0),
                url: format!("https://archidekt.com/decks/{}", d.get("id")?.as_i64()?),
            })
        })
        .collect()
}

pub fn parse_moxfield_search(page: &Value, limit: usize) -> Option<Vec<PopularDeck>> {
    let results = page.get("data")?.as_array()?;
    results
        .iter()
        .take(limit)
        .map(|d| {
            Some(PopularDeck {
                source: "Moxfield".into(),
                name: d.get("name")?.as_str()?.to_string(),
                author: d.pointer("/createdByUser/userName").and_then(Value::as_str).unwrap_or("").to_string(),
                views: d.get("viewCount").and_then(Value::as_i64).unwrap_or(0),
                cards: d.get("mainboardCount").and_then(Value::as_i64).unwrap_or(0),
                url: d.get("publicUrl")?.as_str()?.to_string(),
            })
        })
        .collect()
}

pub fn parse_average_deck(page: &Value) -> Result<Vec<SiteEntry>, Unavailable> {
    let err = || Unavailable("EDHREC's data has changed - the average deck is not available".into());
    let deck = page.get("deck").ok_or_else(err)?;
    let mut entries = Vec::new();
    // Shape A (legacy recommendations.py): {"deck": {"commander": [...], "cards": {"cat": [["Name", 1], ...]}}}
    if let Some(obj) = deck.as_object() {
        let commanders = obj.get("commander").and_then(Value::as_array).ok_or_else(err)?;
        for c in commanders {
            let name = c.as_str().ok_or_else(err)?.trim();
            if !name.is_empty() {
                entries.push(SiteEntry {
                    name: name.to_string(),
                    quantity: 1,
                    board: "commander".into(),
                    scryfall_id: None,
                });
            }
        }
        let cards_map = obj.get("cards").and_then(Value::as_object).ok_or_else(err)?;
        for list in cards_map.values() {
            let arr = list.as_array().ok_or_else(err)?;
            for item in arr {
                let pair = item.as_array().ok_or_else(err)?;
                if pair.len() < 2 {
                    return Err(err());
                }
                let name = pair[0].as_str().ok_or_else(err)?.trim();
                let qty = pair[1]
                    .as_i64()
                    .or_else(|| pair[1].as_str().and_then(|s| s.parse::<i64>().ok()))
                    .ok_or_else(err)?;
                if !name.is_empty() && qty > 0 {
                    entries.push(SiteEntry {
                        name: name.to_string(),
                        quantity: qty,
                        board: "main".into(),
                        scryfall_id: None,
                    });
                }
            }
        }
        return Ok(entries);
    }
    // Shape B (newer EDHREC JSON): {"deck": ["1 Sol Ring", ...], "container": {"json_dict": {"card": {"name": "..."}}}}
    if let Some(lines) = deck.as_array() {
        let mut cmd_names: Vec<String> = Vec::new();
        if let Some(c) = page.pointer("/container/json_dict/card/name").and_then(Value::as_str) {
            if !c.trim().is_empty() {
                cmd_names.push(c.trim().to_string());
            }
        }
        for c in &cmd_names {
            entries.push(SiteEntry {
                name: c.clone(),
                quantity: 1,
                board: "commander".into(),
                scryfall_id: None,
            });
        }
        for line in lines {
            let Some(s) = line.as_str().map(str::trim) else {
                continue;
            };
            if let Some((q_s, name)) = s.split_once(' ') {
                if let Ok(qty) = q_s.parse::<i64>() {
                    let nm = name.trim();
                    if !nm.is_empty()
                        && qty > 0
                        && !cmd_names.iter().any(|c| c.eq_ignore_ascii_case(nm))
                    {
                        entries.push(SiteEntry {
                            name: nm.to_string(),
                            quantity: qty,
                            board: "main".into(),
                            scryfall_id: None,
                        });
                    }
                }
            }
        }
        if !entries.is_empty() {
            return Ok(entries);
        }
    }
    Err(err())
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SiteEntry {
    pub name: String,
    pub quantity: i64,
    /// commander / main / side / maybe (outside the deck)
    pub board: String,
    pub scryfall_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SiteDeck {
    pub name: String,
    /// The site's name for the format (may be one this server doesn't have)
    pub format: Option<String>,
    pub entries: Vec<SiteEntry>,
}

enum DeckId {
    Moxfield(String),
    Archidekt(String),
}

fn deck_url_id(url: &str) -> Option<DeckId> {
    let after = |marker: &str| url.find(marker).map(|i| &url[i + marker.len()..]);
    if let Some(rest) = after("moxfield.com/decks/") {
        let id: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
        return (!id.is_empty()).then_some(DeckId::Moxfield(id));
    }
    if let Some(rest) = after("archidekt.com/decks/").or_else(|| after("archidekt.com/api/decks/")) {
        let id: String = rest.chars().take_while(char::is_ascii_digit).collect();
        return (!id.is_empty()).then_some(DeckId::Archidekt(id));
    }
    None
}

fn quantity_of(v: &Value) -> i64 {
    v.get("quantity").and_then(Value::as_i64).filter(|q| *q > 0).unwrap_or(1)
}

pub fn parse_moxfield_deck(deck: &Value) -> Option<SiteDeck> {
    let boards = deck.get("boards")?;
    let mut entries = Vec::new();
    for (key, board) in MOXFIELD_BOARDS {
        let Some(cards) = boards.get(key).and_then(|b| b.get("cards")).and_then(Value::as_object) else {
            continue;
        };
        for c in cards.values() {
            entries.push(SiteEntry {
                name: c.pointer("/card/name")?.as_str()?.to_string(),
                quantity: quantity_of(c),
                board: board.to_string(),
                scryfall_id: c.pointer("/card/scryfall_id").and_then(Value::as_str).map(str::to_string),
            });
        }
    }
    Some(SiteDeck {
        name: deck.get("name")?.as_str()?.to_string(),
        format: deck.get("format").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_lowercase),
        entries,
    })
}

pub fn parse_archidekt_deck(deck: &Value) -> Option<SiteDeck> {
    let outside: Vec<&str> = deck
        .get("categories")
        .and_then(Value::as_array)
        .map(|cats| {
            cats.iter()
                .filter(|c| !c.get("includedInDeck").and_then(Value::as_bool).unwrap_or(true))
                .filter_map(|c| c.get("name").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default();
    let mut entries = Vec::new();
    for c in deck.get("cards")?.as_array()? {
        let category = c.get("categories").and_then(Value::as_array).and_then(|a| a.first()).and_then(Value::as_str).unwrap_or("");
        let board = if category == "Commander" {
            "commander"
        } else if category == "Sideboard" {
            "side"
        } else if outside.contains(&category) {
            "maybe"
        } else {
            "main"
        };
        entries.push(SiteEntry {
            name: c.pointer("/card/oracleCard/name")?.as_str()?.to_string(),
            quantity: quantity_of(c),
            board: board.to_string(),
            scryfall_id: c.pointer("/card/uid").and_then(Value::as_str).map(str::to_string),
        });
    }
    let format = deck.get("deckFormat").and_then(Value::as_i64).and_then(|n| {
        ARCHIDEKT_FORMATS.iter().find(|(_, num)| *num == n).map(|(name, _)| name.to_string())
    });
    Some(SiteDeck { name: deck.get("name")?.as_str()?.to_string(), format, entries })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs() {
        assert_eq!(edhrec_slug("Atraxa, Praetors' Voice"), "atraxa-praetors-voice");
        assert_eq!(edhrec_slug("Éowyn, Shieldmaiden"), "eowyn-shieldmaiden");
        assert_eq!(edhrec_slug("Ant-Man, Elusive Avenger"), "ant-man-elusive-avenger");
        assert_eq!(edhrec_slug("Esika, God of the Tree // The Prismatic Bridge"), "esika-god-of-the-tree");
    }

    #[test]
    fn deck_ids_come_from_the_url_only() {
        assert!(matches!(deck_url_id("https://www.moxfield.com/decks/AbC_12-x?tab=1"), Some(DeckId::Moxfield(id)) if id == "AbC_12-x"));
        assert!(matches!(deck_url_id("https://archidekt.com/decks/26180042/bears"), Some(DeckId::Archidekt(id)) if id == "26180042"));
        assert!(deck_url_id("https://evil.example/decks/1").is_none());
        assert!(deck_url_id("https://archidekt.com/decks/../../x").is_none());
    }

    #[test]
    fn parses_edhrec_average_deck_shapes() {
        // Legacy dict shape
        let legacy = json!({
            "deck": {
                "commander": ["Atraxa, Praetors' Voice"],
                "cards": {
                    "creatures": [["Birds of Paradise", 1], ["Deepglow Skate", 1]],
                    "lands": [["Forest", 4], ["Command Tower", 1]]
                }
            }
        });
        let entries = parse_average_deck(&legacy).expect("legacy average deck");
        assert!(entries.iter().any(|e| e.board == "commander" && e.name == "Atraxa, Praetors' Voice"));
        assert!(entries.iter().any(|e| e.board == "main" && e.name == "Forest" && e.quantity == 4));
        assert_eq!(entries.len(), 5);

        // Newer line-list shape
        let lines = json!({
            "container": { "json_dict": { "card": { "name": "Krenko, Mob Boss" } } },
            "deck": ["1 Krenko, Mob Boss", "1 Sol Ring", "32 Mountain"]
        });
        let entries2 = parse_average_deck(&lines).expect("line-list average deck");
        assert!(entries2.iter().any(|e| e.board == "commander" && e.name == "Krenko, Mob Boss"));
        assert!(entries2.iter().any(|e| e.board == "main" && e.name == "Mountain" && e.quantity == 32));
        assert_eq!(entries2.len(), 3);
    }
}
