//! What the deck pages build on the sites of [`crate::recommendations`] (porting plan, Phase 7;
//! legacy `server/decks_api.py`, `server/deck_ideas_api.py`): a deck from another site resolved
//! against the card data, EDHREC's suggestions for a deck, an Arena deck's text and what it
//! costs in wildcards, and the "What can I build?" runs (per user, in the background).

use crate::cards_db::{search_key, CardInfo, CardsDb};
use crate::collection_db::{DeckDetail, DeckEntry, DeckUse};
use crate::legality::{is_basic_land, is_commander_format};
use crate::recommendations::{PreconEntry, Recommendations, SiteEntry, Unavailable};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

/// A card name as every site writes it the same: its front face, letters and digits only.
pub fn front_key(name: &str) -> String {
    search_key(name.split(" // ").next().unwrap_or(name))
}

/// Copies owned by front-face key (a collection keyed by lower-case name)
pub fn by_front(owned: &HashMap<String, i64>) -> HashMap<String, i64> {
    let mut out = HashMap::new();
    for (name, qty) in owned {
        *out.entry(front_key(name)).or_insert(0) += qty;
    }
    out
}

/// The card data's card for each name, keyed by [`front_key`]: by the full name, then (for
/// the names not found) as the front face of a two-part card. EDHREC names adventure, modal and
/// transforming cards by their front alone (226 of 9,177 names in the old server's cached pages).
pub fn cards_by_names(cards_db: &CardsDb, names: &[String]) -> HashMap<String, CardInfo> {
    let mut out = HashMap::new();
    for card in cards_db.lookup_by_names(names).into_values() {
        out.entry(front_key(&card.name)).or_insert(card);
    }
    let fronts: Vec<String> = names
        .iter()
        .filter(|n| !out.contains_key(&front_key(n)))
        .map(|n| n.split(" // ").next().unwrap_or(n).to_string())
        .collect();
    for card in cards_db.lookup_by_front_names(&fronts).into_values() {
        out.entry(front_key(&card.name)).or_insert(card);
    }
    out
}

/// A deck format here for a deck from another site, whose format name may be unknown here.
pub fn deck_format_for(site_format: Option<&str>, entries: &[SiteEntry]) -> String {
    const KNOWN: [&str; 13] = [
        "commander", "brawl", "standardbrawl", "oathbreaker", "standard", "pioneer", "modern", "legacy", "vintage",
        "pauper", "historic", "timeless", "alchemy",
    ];
    if let Some(f) = site_format.map(str::to_ascii_lowercase).filter(|f| KNOWN.contains(&f.as_str())) {
        return f;
    }
    if entries.iter().any(|e| e.board == "commander") {
        "commander".into()
    } else {
        "legacy".into()
    }
}

/// A site's entries as stored in a deck: the card data's spelling of each name and the
/// printing the site names. Cards outside the deck ("maybe") go to the side board of a commander
/// deck (its cards being considered), else they are left out. Returns the entries and the
/// names the card data doesn't know (kept as written).
pub fn resolve_entries(cards_db: &CardsDb, entries: &[SiteEntry], deck_format: &str) -> (Vec<DeckEntry>, Vec<String>) {
    let commander = is_commander_format(deck_format);
    let names: Vec<String> = entries.iter().map(|e| e.name.clone()).collect();
    let by_name = cards_by_names(cards_db, &names);
    let ids: Vec<String> = entries.iter().filter_map(|e| e.scryfall_id.clone()).collect();
    let printings = cards_db.lookup_many(&ids);
    let mut out = Vec::new();
    let mut unknown = Vec::new();
    for e in entries {
        let board = match e.board.as_str() {
            "maybe" if !commander => continue,
            "maybe" => "side",
            "commander" if !commander => "main",
            "commander" | "side" => e.board.as_str(),
            _ => "main",
        };
        let card = by_name.get(&front_key(&e.name));
        if card.is_none() {
            unknown.push(e.name.clone());
        }
        // The printing the site names, when it is this card
        let printing = e
            .scryfall_id
            .as_ref()
            .filter(|id| printings.get(*id).is_some_and(|p| front_key(&p.name) == front_key(&e.name)))
            .cloned();
        out.push(DeckEntry {
            name: card.map(|c| c.name.clone()).unwrap_or_else(|| e.name.clone()),
            card_id: printing.or_else(|| card.map(|c| c.id.clone())),
            quantity: e.quantity,
            board: board.to_string(),
        });
    }
    (out, unknown)
}

/// The printings of a printed precon: the one MTGJSON names by its Scryfall id (when it is
/// this card), else by set and number, else any printing of the name. Returns the cards found,
/// each with its entry, and the names not found.
pub fn resolve_precon(cards_db: &CardsDb, entries: &[PreconEntry]) -> (Vec<(PreconEntry, CardInfo)>, Vec<String>) {
    let names: Vec<String> = entries.iter().map(|e| e.name.clone()).collect();
    let by_name = cards_by_names(cards_db, &names);
    let ids: Vec<String> = entries.iter().filter_map(|e| e.scryfall_id.clone()).collect();
    let by_id = cards_db.lookup_many(&ids);
    let mut found = Vec::new();
    let mut unknown = Vec::new();
    for e in entries {
        let same = |c: &CardInfo| front_key(&c.name) == front_key(&e.name);
        let card = e
            .scryfall_id
            .as_ref()
            .and_then(|id| by_id.get(id))
            .filter(|c| same(c))
            .cloned()
            .or_else(|| {
                (!e.set.is_empty() && !e.number.is_empty())
                    .then(|| cards_db.get_by_set_number(&e.set, &e.number))
                    .flatten()
                    .filter(|c| same(c))
            })
            .or_else(|| by_name.get(&front_key(&e.name)).cloned());
        match card {
            Some(c) => found.push((e.clone(), c)),
            None => unknown.push(e.name.clone()),
        }
    }
    (found, unknown)
}

#[derive(Debug, Clone, Serialize)]
pub struct SuggestedCard {
    pub name: String,
    pub card_id: String,
    pub image_uri: String,
    pub type_line: String,
    pub mana_cost: String,
    pub rarity: String,
    pub price_usd: Option<f64>,
    pub inclusion: i64,
    pub synergy: i64,
    pub owned: i64,
    /// The user's other decks (of this kind) that play it
    pub elsewhere: Vec<String>,
}

/// EDHREC's cards for a deck's commander, with the copies owned (in the deck's collection) and
/// the other decks playing them; the deck's own cards left out.
pub async fn suggestions(
    rec: &Recommendations,
    cards_db: &CardsDb,
    detail: &DeckDetail,
    owned: &HashMap<String, i64>,
    needed: &HashMap<String, Vec<DeckUse>>,
) -> Result<Value, Unavailable> {
    let commanders: Vec<String> = detail.cards.iter().filter(|c| c.board == "commander").map(|c| c.card_name.clone()).collect();
    if commanders.is_empty() {
        return Ok(json!({"success": true, "categories": [], "message": "Choose a commander to get suggestions"}));
    }
    let Some(found) = rec.commander_cards(&commanders).await? else {
        return Ok(json!({"success": true, "categories": [], "message": "EDHREC has no data for this commander"}));
    };
    let in_deck: HashSet<String> = detail.cards.iter().map(|c| front_key(&c.card_name)).collect();
    let owned = by_front(owned);
    let mut elsewhere: HashMap<String, Vec<String>> = HashMap::new();
    for (name, uses) in needed {
        let others: Vec<String> = uses.iter().filter(|u| u.deck_id != detail.deck.id).map(|u| u.deck.clone()).collect();
        if !others.is_empty() {
            elsewhere.entry(front_key(name)).or_default().extend(others);
        }
    }
    let names: Vec<String> = found.categories.iter().flat_map(|c| c.cards.iter().map(|s| s.name.clone())).collect();
    let by_name = cards_by_names(cards_db, &names);
    let paper = detail.deck.kind != "arena";
    let mut categories = Vec::new();
    for group in &found.categories {
        let mut cards = Vec::new();
        for s in &group.cards {
            let key = front_key(&s.name);
            let Some(card) = by_name.get(&key) else { continue };
            if in_deck.contains(&key) {
                continue;
            }
            cards.push(SuggestedCard {
                name: card.name.clone(),
                card_id: card.id.clone(),
                image_uri: card.image_uri.clone(),
                type_line: card.type_line.clone(),
                mana_cost: card.mana_cost.clone(),
                rarity: card.rarity.clone(),
                price_usd: if paper { card.price_usd } else { None },
                inclusion: s.inclusion,
                synergy: s.synergy,
                owned: owned.get(&key).copied().unwrap_or(0),
                elsewhere: elsewhere.get(&key).cloned().unwrap_or_default(),
            });
        }
        if !cards.is_empty() {
            categories.push(json!({"title": group.title, "cards": cards}));
        }
    }
    Ok(json!({"success": true, "decks": found.decks, "url": found.url, "categories": categories}))
}

/// Whether a card can be had on Arena (legal, restricted or banned in one of its formats).
pub fn on_arena(card: &CardInfo) -> bool {
    ["timeless", "historic", "brawl", "standardbrawl", "alchemy", "explorer"]
        .iter()
        .any(|f| matches!(card.legalities.get(*f).map(String::as_str), Some("legal" | "restricted" | "banned")))
}

/// A card's name as Arena writes it: a split card ("Fire // Ice") and a Room keep both names,
/// everything else (adventure, transforming, modal double-faced) is known by its front.
pub fn arena_name(name: &str, type_line: &str) -> String {
    if !name.contains(" // ") {
        return name.to_string();
    }
    let faces: Vec<&str> = type_line.split(" // ").map(str::trim).collect();
    let spell = |f: &str| (f.starts_with("Instant") || f.starts_with("Sorcery")) && !f.contains("Adventure");
    if faces.len() == 2 && (faces.iter().all(|f| spell(f)) || faces.iter().all(|f| f.contains("Room"))) {
        return name.to_string();
    }
    name.split(" // ").next().unwrap_or(name).to_string()
}

#[derive(Debug, Clone, Serialize)]
pub struct CraftCard {
    pub name: String,
    pub rarity: String,
    pub copies: i64,
}

/// A deck as text for Arena's Import button, and whether it can be built in Arena.
///
/// Names only (the deck's printings are paper ones, which Arena often lacks; with a name alone
/// Arena takes a printing the user has). Left out, by name: cards not on Arena and cards the
/// card data doesn't know. A commander deck's side board is cards being considered: not written,
/// not counted. Basic lands are free in Arena. `owned` is the Arena collection (lower-case name).
pub fn arena_check(
    detail: &DeckDetail,
    cards_db: &CardsDb,
    owned: &HashMap<String, i64>,
    summary: &crate::arena::ArenaSummary,
) -> Value {
    let commander = is_commander_format(&detail.deck.format);
    let names: Vec<String> = detail.cards.iter().map(|c| c.card_name.clone()).collect();
    let by_name = cards_by_names(cards_db, &names);
    let owned = by_front(owned);
    let mut left_out: Vec<String> = Vec::new();
    let mut sections = Vec::new();
    let mut have = 0i64;
    let mut written = 0i64;
    let mut absent = 0i64;
    let mut considered = 0i64;
    let mut craft: Vec<CraftCard> = Vec::new();
    for (board, title) in [("commander", "Commander"), ("main", "Deck"), ("side", "Sideboard")] {
        if board == "side" && commander {
            considered = detail.cards.iter().filter(|c| c.board == "side").map(|c| c.quantity).sum();
            continue;
        }
        let mut lines = Vec::new();
        let mut entries: Vec<_> = detail.cards.iter().filter(|c| c.board == board && c.quantity > 0).collect();
        entries.sort_by(|a, b| a.card_name.cmp(&b.card_name));
        for c in entries {
            let card = by_name.get(&front_key(&c.card_name)).filter(|card| on_arena(card));
            let Some(card) = card else {
                left_out.push(c.card_name.clone());
                absent += c.quantity;
                continue;
            };
            lines.push(format!("{} {}", c.quantity, arena_name(&card.name, &card.type_line)));
            written += c.quantity;
            let got = if is_basic_land(&card.type_line, &card.name) {
                c.quantity
            } else {
                owned.get(&front_key(&card.name)).copied().unwrap_or(0).min(c.quantity)
            };
            have += got;
            if got < c.quantity {
                match craft.iter_mut().find(|k| k.name == card.name) {
                    Some(k) => k.copies += c.quantity - got,
                    None => craft.push(CraftCard { name: card.name.clone(), rarity: card.rarity.clone(), copies: c.quantity - got }),
                }
            }
        }
        if !lines.is_empty() {
            sections.push(format!("{title}\n{}", lines.join("\n")));
        }
    }
    left_out.sort();
    left_out.dedup();
    let mut needed = json!({"common": 0, "uncommon": 0, "rare": 0, "mythic": 0});
    for k in &craft {
        if let Some(n) = needed.get_mut(k.rarity.as_str()) {
            *n = json!(n.as_i64().unwrap_or(0) + k.copies);
        }
    }
    let text = if sections.is_empty() { String::new() } else { sections.join("\n\n") + "\n" };
    json!({
        "success": true,
        "text": text,
        "cards": written,
        "left_out": left_out,
        "check": {
            "imported": summary.exported,
            "have": have,
            "craft": craft,
            "not_on_arena": absent,
            "considered": considered,
            "wildcards": {"needed": needed, "have": summary.wildcards},
        },
    })
}

// -- "What can I build?" runs -------------------------------------------------

/// One run's state, polled by the page.
#[derive(Debug, Clone, Serialize, Default)]
pub struct Run {
    pub running: bool,
    pub stopped: bool,
    pub done: usize,
    pub total: usize,
    pub error: Option<String>,
    pub card: Option<String>,
    pub format: Option<String>,
    pub collection: String,
    pub items: Vec<Value>,
}

/// The runs, per user and kind: one user never sees or stops another's.
#[derive(Default)]
pub struct Runs {
    runs: Mutex<HashMap<(String, String), Arc<Mutex<Run>>>>,
}

impl Runs {
    pub fn get(&self, user: &str, kind: &str) -> Option<Arc<Mutex<Run>>> {
        self.runs.lock().unwrap_or_else(|p| p.into_inner()).get(&(user.to_string(), kind.to_string())).cloned()
    }

    /// A new run, replacing (and stopping) the one there was.
    pub fn start(&self, user: &str, kind: &str, run: Run) -> Arc<Mutex<Run>> {
        let fresh = Arc::new(Mutex::new(run));
        let old = self
            .runs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert((user.to_string(), kind.to_string()), fresh.clone());
        if let Some(old) = old {
            old.lock().unwrap_or_else(|p| p.into_inner()).stopped = true;
        }
        fresh
    }
}

fn stopped(run: &Mutex<Run>) -> bool {
    run.lock().unwrap_or_else(|p| p.into_inner()).stopped
}

fn with<R>(run: &Mutex<Run>, f: impl FnOnce(&mut Run) -> R) -> R {
    f(&mut run.lock().unwrap_or_else(|p| p.into_inner()))
}

/// A legendary creature (or a card that says it can be a commander) can lead a deck.
pub fn can_be_commander(card: &CardInfo) -> bool {
    let t = card.type_line.to_ascii_lowercase();
    let front = t.split(" // ").next().unwrap_or(&t);
    (front.contains("legendary") && front.contains("creature")) || card.oracle_text.to_ascii_lowercase().contains("can be your commander")
}

/// Owned legendary creatures, by how much of what EDHREC sees played with them is owned (the
/// share weighted by how often each card is played). `legends`: the candidates, from the card data.
pub async fn run_commanders(rec: Arc<Recommendations>, run: Arc<Mutex<Run>>, legends: Vec<CardInfo>, owned: HashMap<String, i64>) {
    let owned = by_front(&owned);
    with(&run, |r| r.total = legends.len());
    for card in legends {
        if stopped(&run) {
            break;
        }
        match rec.commander_cards(std::slice::from_ref(&card.name)).await {
            Err(e) => {
                with(&run, |r| r.error = Some(e.0));
                break;
            }
            Ok(Some(found)) => {
                let mut played: HashMap<String, i64> = HashMap::new();
                for s in found.categories.iter().flat_map(|c| &c.cards) {
                    played.insert(front_key(&s.name), s.inclusion);
                }
                let weight: i64 = played.values().sum();
                let have: Vec<(&String, &i64)> = played.iter().filter(|(k, _)| owned.get(*k).copied().unwrap_or(0) > 0).collect();
                let have_weight: i64 = have.iter().map(|(_, w)| **w).sum();
                let item = json!({
                    "name": card.name, "image_uri": card.image_uri, "identity": card.color_identity,
                    "decks": found.decks, "owned": have.len(), "total": played.len(),
                    "fit": if weight > 0 { (100.0 * have_weight as f64 / weight as f64).round() as i64 } else { 0 },
                });
                with(&run, |r| r.items.push(item));
            }
            Ok(None) => {}
        }
        with(&run, |r| r.done += 1);
    }
    with(&run, |r| r.running = false);
}

/// Public decks that play a card in a format (Archidekt), by the share of each that is owned.
pub async fn run_card(rec: Arc<Recommendations>, run: Arc<Mutex<Run>>, card: String, format: String, owned: HashMap<String, i64>) {
    let owned = by_front(&owned);
    let (found, problems) = rec.popular_decks(None, &format, 10, Some(&card)).await;
    with(&run, |r| {
        r.total = found.len();
        if found.is_empty() {
            r.error = problems.first().cloned();
        }
    });
    for deck in found {
        if stopped(&run) {
            break;
        }
        // A deck made private since it was listed has nothing to count
        if let Ok(site) = rec.deck_from_url(&deck.url).await {
            let played: Vec<&SiteEntry> = site.entries.iter().filter(|e| e.board == "main" || e.board == "commander").collect();
            let total: i64 = played.iter().map(|e| e.quantity).sum();
            let have: i64 = played.iter().map(|e| e.quantity.min(owned.get(&front_key(&e.name)).copied().unwrap_or(0))).sum();
            if total > 0 {
                let mut item = serde_json::to_value(&deck).unwrap_or_default();
                item["owned"] = json!(have);
                item["total"] = json!(total);
                item["percent"] = json!((100.0 * have as f64 / total as f64).round() as i64);
                with(&run, |r| r.items.push(item));
            }
        }
        with(&run, |r| r.done += 1);
    }
    with(&run, |r| r.running = false);
}

/// A run as the page reads it: the items best first.
pub fn run_view(run: &Run, kind: &str) -> Value {
    let order = if kind == "commanders" { "fit" } else { "percent" };
    let mut items = run.items.clone();
    items.sort_by(|a, b| b[order].as_i64().unwrap_or(0).cmp(&a[order].as_i64().unwrap_or(0)));
    json!({
        "success": true, "started": true, "running": run.running, "done": run.done, "total": run.total,
        "error": run.error, "stopped": run.stopped, "card": run.card, "format": run.format,
        "collection": run.collection, "items": items,
    })
}
