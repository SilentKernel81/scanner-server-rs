//! Deck ideas from other sites (porting plan, Phase 7), through the routes on temporary folders,
//! against a stand-in for EDHREC / Archidekt / Moxfield that serves answers the real sites gave
//! (`tests/fixtures/web/`, trimmed from the old server's web cache; the Moxfield answers are
//! written from legacy's parser, no real one was at hand). No real network.
//!
//! - suggestions for a commander: owned counted by front face (a double-faced card, accented
//!   names), the deck's own cards left out, other decks named; a commander pair that redirects;
//!   answers cached (asked once); a site that fails is a 502 that names it, never a 500;
//! - "used by another deck" on a deck's cards: same kind only, a commander deck's side board
//!   not counted;
//! - a deck from an Archidekt / Moxfield URL: name, format, boards, printings, unknown names;
//!   only the deck id is taken from the address pasted;
//! - an Arena deck's text and wildcard cost: basics free, cards not on Arena left out;
//! - the "What can I build?" runs (commanders, decks with a card), per user;
//! - the web cache: legacy's file read as it is; requests to a site spaced out;
//! - printed precons (MTGJSON): the list, a deck's printings, "I own this precon" (cards in as one
//!   batch, a deck of them), under the write gate.

use axum::body::{to_bytes, Body};
use axum::http::{header, Method, Request, StatusCode, Uri};
use axum::response::IntoResponse;
use card_server::build_router;
use card_server::recommendations::{Recommendations, Sites};
use card_server::state::AppState;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tower::ServiceExt;

struct Dir(PathBuf);
impl Dir {
    fn new(prefix: &str) -> Self {
        let p = std::env::temp_dir().join(format!("{prefix}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&p).unwrap();
        Dir(p)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixture(name: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/web").join(name)).unwrap()
}

const ARENA_LEGAL: &str = r#"{"historic":"legal","standard":"legal","commander":"legal"}"#;
const PAPER_ONLY: &str = r#"{"commander":"legal","legacy":"legal"}"#;

fn seed_catalog(data_dir: &Path) {
    let conn = Connection::open(data_dir.join("cards_database.db")).unwrap();
    conn.execute_batch(
        "CREATE TABLE cards (
            id TEXT PRIMARY KEY, name TEXT NOT NULL, set_code TEXT, set_name TEXT, collector_number TEXT,
            rarity TEXT, type_line TEXT, mana_cost TEXT, cmc REAL, colors TEXT, color_identity TEXT,
            oracle_text TEXT, price REAL, price_foil REAL, price_etched REAL, price_usd REAL,
            price_usd_foil REAL, price_usd_etched REAL, price_eur REAL, price_eur_foil REAL,
            image_uri TEXT, back_image_uri TEXT, released_at TEXT, oracle_id TEXT, frame TEXT,
            border_color TEXT, finishes TEXT, layout TEXT, arena_id INTEGER, legalities TEXT
        );",
    )
    .unwrap();
    let add = |id: &str, name: &str, tl: &str, rarity: &str, legal: &str| {
        conn.execute(
            "INSERT INTO cards (id, name, set_code, set_name, collector_number, rarity, type_line, mana_cost, cmc,
                 colors, color_identity, oracle_text, price_usd, image_uri, back_image_uri, legalities, released_at)
             VALUES (?1, ?2, 'tst', 'Test Set', '1', ?3, ?4, '{W}', 1, 'W', 'W', '', 1.5, ?5, '', ?6, '2024-01-01')",
            params![id, name, rarity, tl, format!("https://cards.example/normal/{id}.jpg"), legal],
        )
        .unwrap();
    };
    // EDHREC's Aragorn page
    add("c-aragorn", "Aragorn, King of Gondor", "Legendary Creature — Human Noble", "mythic", ARENA_LEGAL);
    add("c-eowyn", "Éowyn, Shieldmaiden", "Legendary Creature — Human Knight", "mythic", ARENA_LEGAL);
    add("c-wear", "Wear // Tear", "Instant // Instant", "uncommon", ARENA_LEGAL);
    add("c-lorien", "Lórien Revealed", "Sorcery", "common", ARENA_LEGAL);
    add("c-swords", "Swords to Plowshares", "Instant", "uncommon", PAPER_ONLY);
    add("c-solring", "Sol Ring", "Artifact", "uncommon", PAPER_ONLY);
    add("c-plains", "Plains", "Basic Land — Plains", "common", ARENA_LEGAL);
    add("c-island", "Island", "Basic Land — Island", "common", ARENA_LEGAL);
    add("c-forest", "Forest", "Basic Land — Forest", "common", ARENA_LEGAL);
    // Archidekt deck 4302529 (Rugged Prairie left out on purpose: a name the card data doesn't know)
    add("c-plargg", "Plargg, Dean of Chaos // Augusta, Dean of Order", "Legendary Creature — Orc Shaman // Legendary Creature — Human Cleric", "rare", PAPER_ONLY);
    add("c-pathway", "Needleverge Pathway // Pillarverge Pathway", "Land // Land", "rare", PAPER_ONLY);
    add("c-bottled", "Bottled Cloister", "Artifact", "rare", PAPER_ONLY);
    add("c-war-room", "War Room", "Land", "rare", PAPER_ONLY);
    add("c-hedron-other", "Hedron Archive", "Artifact", "uncommon", PAPER_ONLY);
    // The ordinary-bear decks
    add("c-bear", "Ordinary Bear", "Creature — Bear", "common", ARENA_LEGAL);
    add("c-large-bear", "Large Bear", "Creature — Bear", "common", ARENA_LEGAL);
    add("c-elves", "Wood Elves", "Creature — Elf Scout", "common", ARENA_LEGAL);
    add("c-bolt", "Lightning Bolt", "Instant", "uncommon", PAPER_ONLY);
    add("c-fable", "Fable of the Mirror-Breaker // Reflection of Kiki-Jiki", "Enchantment — Saga // Enchantment Creature — Goblin Shaman", "rare", PAPER_ONLY);
}

/// The printing Archidekt names for Hedron Archive in deck 4302529 (kept when it is the card)
fn hedron_uid() -> String {
    let deck: Value = serde_json::from_str(&fixture("archidekt_deck_4302529.json")).unwrap();
    deck["cards"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["card"]["oracleCard"]["name"] == "Hedron Archive")
        .unwrap()["card"]["uid"]
        .as_str()
        .unwrap()
        .to_string()
}

/// The stand-in sites: what was asked for, and answers from the fixtures.
#[derive(Clone, Default)]
struct Sitesim {
    asked: Arc<Mutex<Vec<String>>>,
}

async fn sitesim_answer(axum::extract::State(sim): axum::extract::State<Sitesim>, uri: Uri) -> axum::response::Response {
    let path = uri.path().to_string();
    sim.asked.lock().unwrap().push(uri.to_string());
    let json_of = |s: String| ([(header::CONTENT_TYPE, "application/json")], s).into_response();
    match path.as_str() {
        "/edhrec/commanders/aragorn-king-of-gondor.json" => json_of(fixture("edhrec_aragorn-king-of-gondor.json")),
        // A pair is filed under the other order
        "/edhrec/commanders/pair-one-pair-two.json" => json_of(json!({"redirect": "/commanders/aragorn-king-of-gondor"}).to_string()),
        // EDHREC names adventure / modal / transforming cards by their front face alone
        "/edhrec/commanders/front-test.json" => json_of(
            json!({"container": {"json_dict": {"cardlists": [{"header": "Top Cards", "cardviews": [
                {"name": "Fable of the Mirror-Breaker", "num_decks": 30, "potential_decks": 60, "synergy": 0.2},
                {"name": "Sol Ring", "num_decks": 60, "potential_decks": 60, "synergy": 0.0}
            ]}]}}})
            .to_string(),
        ),
        "/edhrec/commanders/broken-commander.json" => (StatusCode::INTERNAL_SERVER_ERROR, "oops").into_response(),
        "/archidekt/v3/" => json_of(fixture("archidekt_search_ordinary-bear.json")),
        // MTGJSON's deck list (a theme deck, two commander decks, a Secret Lair that is no precon)
        // and one deck, trimmed
        "/mtgjson/DeckList.json" => json_of(fixture("mtgjson_decklist.json")),
        "/mtgjson/decks/FirstFlight_SCD.json" => json_of(fixture("mtgjson_deck_FirstFlight_SCD.json")),
        "/archidekt/4302529/" => json_of(fixture("archidekt_deck_4302529.json")),
        "/archidekt/26293897/" => json_of(fixture("archidekt_deck_26293897.json")),
        "/archidekt/25446709/" => json_of(fixture("archidekt_deck_25446709.json")),
        "/moxfield/v3/decks/all/MoxDeck1" => json_of(
            json!({
                "name": "Mox Bears", "format": "standard",
                "boards": {
                    "mainboard": {"cards": {"a": {"quantity": 4, "card": {"name": "Ordinary Bear", "scryfall_id": "c-bear"}},
                                            "b": {"quantity": 20, "card": {"name": "Forest", "scryfall_id": "zzz"}}}},
                    "sideboard": {"cards": {"c": {"quantity": 2, "card": {"name": "Lightning Bolt"}}}},
                    "maybeboard": {"cards": {"d": {"quantity": 1, "card": {"name": "Wood Elves"}}}}
                }
            })
            .to_string(),
        ),
        "/moxfield/v2/decks/search" => json_of(
            json!({"data": [{"name": "Popular Mox", "createdByUser": {"userName": "player9"}, "viewCount": 5000,
                             "mainboardCount": 60, "publicUrl": "https://moxfield.com/decks/MoxDeck1"}]})
            .to_string(),
        ),
        _ => (StatusCode::NOT_FOUND, "{}").into_response(),
    }
}

async fn start_sitesim() -> (Sitesim, String) {
    let sim = Sitesim::default();
    let app = axum::Router::new().fallback(sitesim_answer).with_state(sim.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (sim, format!("http://{addr}"))
}

fn sites(base: &str) -> Sites {
    Sites {
        edhrec: format!("{base}/edhrec"),
        archidekt: format!("{base}/archidekt"),
        moxfield: format!("{base}/moxfield"),
        mtgjson: format!("{base}/mtgjson"),
    }
}

struct Server {
    _dir: Dir,
    data: PathBuf,
    state: AppState,
    app: axum::Router,
    cookie: String,
    sim: Sitesim,
}

async fn server() -> Server {
    let dir = Dir::new("deck-ideas-test");
    let data = dir.0.clone();
    seed_catalog(&data);
    let (sim, base) = start_sitesim().await;
    let mut state = AppState::open(&data).unwrap();
    state.recommend = Arc::new(Recommendations::with_sites(&data, sites(&base), Duration::ZERO));
    let app = build_router(state.clone());
    let (st, _, cookie) = call(
        &app,
        Method::POST,
        "/api/auth/bootstrap",
        None,
        Some(json!({"username": "alice", "display_name": "Alice", "password": "password123"})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    Server { _dir: dir, data, state, app, cookie: cookie.unwrap(), sim }
}

async fn call(app: &axum::Router, method: Method, uri: &str, cookie: Option<&str>, body: Option<Value>) -> (StatusCode, Value, Option<String>) {
    let mut b = Request::builder().method(method).uri(uri);
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    let req = match body {
        Some(v) => b.header(header::CONTENT_TYPE, "application/json").body(Body::from(v.to_string())).unwrap(),
        None => b.body(Body::empty()).unwrap(),
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let set = resp
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.split(';').next().unwrap_or(s).to_string());
    let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    let v = serde_json::from_slice(&bytes).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).to_string()));
    (status, v, set)
}

impl Server {
    async fn get(&self, uri: &str) -> (StatusCode, Value) {
        let (s, v, _) = call(&self.app, Method::GET, uri, Some(&self.cookie), None).await;
        (s, v)
    }
    async fn send(&self, method: Method, uri: &str, body: Value) -> (StatusCode, Value) {
        let (s, v, _) = call(&self.app, method, uri, Some(&self.cookie), Some(body)).await;
        (s, v)
    }
    fn user_root(&self) -> PathBuf {
        let id = self.state.db.list_users().unwrap()[0].id.clone();
        self.state.user_store(&id).unwrap().root
    }
    fn own(&self, name: &str, qty: i64) {
        let conn = Connection::open(self.user_root().join("collection.db")).unwrap();
        conn.execute(
            "INSERT INTO inventory (game, card_name, set_name, quantity, timestamp, type_line) VALUES ('mtg', ?1, 'Test Set', ?2, '2026-12-18 10:00:00', '')",
            params![name, qty],
        )
        .unwrap();
    }
    fn own_arena(&self, cards: &[(&str, i64)], wildcards: Value) {
        let conn = Connection::open(self.user_root().join("arena_inventory.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS inventory (id INTEGER PRIMARY KEY, card_name TEXT, quantity INTEGER);
             CREATE TABLE IF NOT EXISTS arena_account (key TEXT PRIMARY KEY, value TEXT);",
        )
        .unwrap();
        for (name, qty) in cards {
            conn.execute("INSERT INTO inventory (card_name, quantity) VALUES (?1, ?2)", params![name, qty]).unwrap();
        }
        conn.execute("INSERT OR REPLACE INTO arena_account VALUES ('wildcards', ?1)", [wildcards.to_string()]).unwrap();
        conn.execute("INSERT OR REPLACE INTO arena_account VALUES ('exported', '\"2026-12-01\"')", []).unwrap();
    }
    async fn deck(&self, name: &str, format: &str, kind: &str, cards: &[(&str, i64, &str)]) -> i64 {
        let (st, v) = self.send(Method::POST, "/api/decks", json!({"name": name, "format": format, "kind": kind})).await;
        assert_eq!(st, StatusCode::CREATED, "{v}");
        let id = v["deck"]["id"].as_i64().unwrap();
        for (card, qty, board) in cards {
            let (st, v) = self.send(Method::POST, &format!("/api/decks/{id}/cards"), json!({"card_name": card, "quantity": qty, "board": board})).await;
            assert_eq!(st, StatusCode::OK, "{v}");
        }
        id
    }
    fn asked(&self) -> Vec<String> {
        self.sim.asked.lock().unwrap().clone()
    }
}

fn names_in(v: &Value) -> Vec<String> {
    v["categories"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|c| c["cards"].as_array().unwrap().iter().map(|k| k["name"].as_str().unwrap().to_string()))
        .collect()
}

fn suggested<'a>(v: &'a Value, name: &str) -> &'a Value {
    v["categories"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|c| c["cards"].as_array().unwrap())
        .find(|k| k["name"] == name)
        .unwrap_or_else(|| panic!("{name} not suggested"))
}

#[tokio::test]
async fn suggestions_for_a_commander() {
    let s = server().await;
    s.own("Éowyn, Shieldmaiden", 1);
    s.own("Wear // Tear", 2);
    s.own("Sol Ring", 3);
    let deck = s.deck("Aragorn", "commander", "paper", &[("Aragorn, King of Gondor", 1, "commander"), ("Lórien Revealed", 1, "main")]).await;
    let other = s.deck("Rohan", "commander", "paper", &[("Éowyn, Shieldmaiden", 1, "main"), ("Sol Ring", 1, "side")]).await;
    s.deck("Arena Rohan", "brawl", "arena", &[("Wear // Tear", 1, "main")]).await;

    let (st, v) = s.get(&format!("/api/decks/{deck}/suggestions")).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["decks"], 6594, "the decks EDHREC counted");
    assert_eq!(v["url"], "https://edhrec.com/commanders/aragorn-king-of-gondor");
    let names = names_in(&v);
    assert!(!names.contains(&"Lórien Revealed".to_string()), "the deck's own card is left out: {names:?}");
    assert!(!names.contains(&"Bard, King of Dale".to_string()), "a card the card data doesn't know is left out");
    let eowyn = suggested(&v, "Éowyn, Shieldmaiden");
    assert_eq!(eowyn["owned"], 1, "an accented name is owned");
    assert_eq!(eowyn["inclusion"], 59, "3908 of 6594 decks");
    assert_eq!(eowyn["synergy"], 58);
    assert_eq!(eowyn["elsewhere"], json!(["Rohan"]), "another paper deck plays it");
    let wear = suggested(&v, "Wear // Tear");
    assert_eq!(wear["owned"], 2, "a two-part name is owned");
    assert_eq!(wear["elsewhere"], json!([]), "an Arena deck never uses a paper copy");
    let sol = suggested(&v, "Sol Ring");
    assert_eq!(sol["owned"], 3);
    assert_eq!(sol["elsewhere"], json!([]), "a commander deck's side board is not counted");
    assert_eq!(sol["price_usd"], 1.5);

    // Cached: asked once
    let before = s.asked().len();
    let (_, again) = s.get(&format!("/api/decks/{deck}/suggestions")).await;
    assert_eq!(names_in(&again), names);
    assert_eq!(s.asked().len(), before, "the second time comes from the cache");

    // The deck's own page says which other decks want a card
    let (_, d) = s.get(&format!("/api/decks/{other}")).await;
    let row = d["detail"]["cards"].as_array().unwrap().iter().find(|c| c["card_name"] == "Éowyn, Shieldmaiden").unwrap().clone();
    assert_eq!(row["elsewhere"], json!([]), "Aragorn's deck doesn't play Éowyn");
    let (_, d) = s.get(&format!("/api/decks/{deck}")).await;
    assert!(d["detail"]["cards"].as_array().unwrap().iter().all(|c| c["elsewhere"] == json!([])));
    let shared = s.deck("Gondor", "commander", "paper", &[("Lórien Revealed", 2, "main")]).await;
    let (_, d) = s.get(&format!("/api/decks/{deck}")).await;
    let lorien = d["detail"]["cards"].as_array().unwrap().iter().find(|c| c["card_name"] == "Lórien Revealed").unwrap().clone();
    assert_eq!(lorien["elsewhere"], json!([{"deck_id": shared, "deck": "Gondor", "quantity": 2}]));

    // No commander, no EDHREC page: said, not an error
    let none = s.deck("Empty", "commander", "paper", &[]).await;
    let (st, v) = s.get(&format!("/api/decks/{none}/suggestions")).await;
    assert_eq!((st, v["message"].as_str().unwrap()), (StatusCode::OK, "Choose a commander to get suggestions"));
    let unknown = s.deck("Unknown", "commander", "paper", &[("Sol Ring", 1, "commander")]).await;
    let (st, v) = s.get(&format!("/api/decks/{unknown}/suggestions")).await;
    assert_eq!((st, v["message"].as_str().unwrap()), (StatusCode::OK, "EDHREC has no data for this commander"));

    // A pair filed under the other order: followed
    let pair = s.deck("Pair", "commander", "paper", &[("Pair One", 1, "commander"), ("Pair Two", 1, "commander")]).await;
    let (st, v) = s.get(&format!("/api/decks/{pair}/suggestions")).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert!(names_in(&v).contains(&"Sol Ring".to_string()), "{v}");
    assert!(s.asked().iter().any(|u| u.ends_with("/commanders/pair-one-pair-two.json")));

    // A card EDHREC names by its front face is found, and owned
    s.own("Fable of the Mirror-Breaker // Reflection of Kiki-Jiki", 1);
    let front = s.deck("Front", "commander", "paper", &[("Front Test", 1, "commander")]).await;
    let (_, v) = s.get(&format!("/api/decks/{front}/suggestions")).await;
    let fable = suggested(&v, "Fable of the Mirror-Breaker // Reflection of Kiki-Jiki");
    assert_eq!((fable["owned"].as_i64(), fable["card_id"].as_str()), (Some(1), Some("c-fable")), "{v}");

    // A site that fails: 502 naming it, and the rest of the page works
    let broken = s.deck("Broken", "commander", "paper", &[("Broken Commander", 1, "commander")]).await;
    let (st, v) = s.get(&format!("/api/decks/{broken}/suggestions")).await;
    assert_eq!(st, StatusCode::BAD_GATEWAY, "{v}");
    assert!(v["error"].as_str().unwrap().contains("is not available right now"), "{v}");
    let (st, _) = s.get(&format!("/api/decks/{broken}")).await;
    assert_eq!(st, StatusCode::OK);
}

#[tokio::test]
async fn a_deck_from_a_url() {
    let s = server().await;
    let asked = s.asked().len();
    // Not a deck address: refused, nothing asked (the address itself is never fetched)
    let (st, v) = s.send(Method::POST, "/api/decks", json!({"url": "https://evil.example/decks/1"})).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    assert_eq!(s.asked().len(), asked);

    let (st, v) = s.send(Method::POST, "/api/decks", json!({"url": "https://archidekt.com/decks/4302529/plargg_shifting_shadow"})).await;
    assert_eq!(st, StatusCode::CREATED, "{v}");
    assert_eq!(v["deck"]["name"], "Plargg Shifting Shadow");
    assert_eq!(v["deck"]["format"], "commander");
    assert_eq!(v["deck"]["card_count"], 7, "the deck as made, its 2 maybeboard cards considered, not counted");
    assert!(v["unknown"].as_array().unwrap().contains(&json!("Rugged Prairie")), "{v}");
    assert!(s.asked().last().unwrap().ends_with("/archidekt/4302529/"), "only the id was taken: {:?}", s.asked());
    let id = v["deck"]["id"].as_i64().unwrap();
    let (_, d) = s.get(&format!("/api/decks/{id}")).await;
    let cards = d["detail"]["cards"].as_array().unwrap().clone();
    let card = |n: &str| cards.iter().find(|c| c["card_name"] == n).unwrap_or_else(|| panic!("{n} missing")).clone();
    assert_eq!(card("Plargg, Dean of Chaos // Augusta, Dean of Order")["board"], "commander");
    assert_eq!(card("Bottled Cloister")["board"], "side", "Archidekt's maybeboard: considered");
    assert_eq!(card("Needleverge Pathway // Pillarverge Pathway")["board"], "main");
    assert_eq!(card("Rugged Prairie")["card_id"], Value::Null, "kept as written");
    assert_eq!(card("Hedron Archive")["card_id"], "c-hedron-other", "the site's printing isn't in the card data: the card's own");
    assert_eq!(cards.iter().map(|c| c["quantity"].as_i64().unwrap()).sum::<i64>(), 9);
    // The considered cards are neither missing, priced, nor checked
    let deck = &d["detail"]["deck"];
    assert_eq!((deck["card_count"].as_i64(), deck["missing_count"].as_i64()), (Some(7), Some(7)), "{deck}");
    let legality = d["detail"]["legality"].to_string();
    assert!(!legality.contains("Bottled Cloister"), "a considered card is not checked: {legality}");
    assert!(legality.contains("2 card(s) in the side board are being considered"), "{legality}");
    // A card both in the deck and considered is one copy, not two (singleton)
    let (st, v) = s.send(Method::POST, &format!("/api/decks/{id}/cards"), json!({"card_name": "War Room", "quantity": 1, "board": "side"})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert!(!v["detail"]["legality"].to_string().contains("Too many copies of War Room"), "{}", v["detail"]["legality"]);
    let (_, v) = s.send(Method::POST, &format!("/api/decks/{id}/cards"), json!({"card_name": "War Room", "quantity": 2, "board": "main"})).await;
    assert!(v["detail"]["legality"].to_string().contains("Too many copies of War Room"), "the check still works: {}", v["detail"]["legality"]);

    // Into an existing deck, replacing it; the printing the site names is kept when it is the card
    Connection::open(s.data.join("cards_database.db"))
        .unwrap()
        .execute(
            "INSERT INTO cards (id, name, rarity, type_line, legalities) VALUES (?1, 'Hedron Archive', 'uncommon', 'Artifact', '{}')",
            [hedron_uid()],
        )
        .unwrap();
    let (st, v) = s.send(Method::POST, &format!("/api/decks/{id}/import"), json!({"url": "archidekt.com/decks/4302529", "replace": true})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["added"], 9);
    let hedron = v["detail"]["cards"].as_array().unwrap().iter().find(|c| c["card_name"] == "Hedron Archive").unwrap().clone();
    assert_eq!(hedron["card_id"], hedron_uid().as_str());
    assert_eq!(hedron["quantity"], 1, "replaced, not added to");

    // Moxfield: a 60-card format leaves the maybeboard out
    let (st, v) = s.send(Method::POST, "/api/decks", json!({"url": "https://www.moxfield.com/decks/MoxDeck1", "kind": "arena"})).await;
    assert_eq!(st, StatusCode::CREATED, "{v}");
    assert_eq!((v["deck"]["name"].as_str(), v["deck"]["format"].as_str(), v["deck"]["kind"].as_str()), (Some("Mox Bears"), Some("standard"), Some("arena")));
    let (_, d) = s.get(&format!("/api/decks/{}", v["deck"]["id"])).await;
    let rows: Vec<(String, i64, String)> = d["detail"]["cards"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["card_name"].as_str().unwrap().into(), c["quantity"].as_i64().unwrap(), c["board"].as_str().unwrap().into()))
        .collect();
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert!(rows.contains(&("Lightning Bolt".into(), 2, "side".into())));

    // A deck the site doesn't show: 502 with the reason; nothing made
    let decks_before = s.get("/api/decks").await.1["decks"].as_array().unwrap().len();
    let (st, v) = s.send(Method::POST, "/api/decks", json!({"url": "https://archidekt.com/decks/999"})).await;
    assert_eq!(st, StatusCode::BAD_GATEWAY, "{v}");
    assert!(v["error"].as_str().unwrap().contains("Archidekt does not show this deck"));
    assert_eq!(s.get("/api/decks").await.1["decks"].as_array().unwrap().len(), decks_before);

    // A plain list still imports as before
    let (st, v) = s.send(Method::POST, &format!("/api/decks/{id}/import"), json!({"text": "2 Sol Ring"})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
}

#[tokio::test]
async fn an_arena_deck_in_wildcards() {
    let s = server().await;
    s.own_arena(&[("Ordinary Bear", 1), ("Éowyn, Shieldmaiden", 1)], json!({"common": 5, "uncommon": 2, "rare": 0, "mythic": 1}));
    let deck = s
        .deck(
            "Bears",
            "standard",
            "arena",
            &[("Ordinary Bear", 4, "main"), ("Island", 10, "main"), ("Lightning Bolt", 2, "main"), ("Éowyn, Shieldmaiden", 2, "main"), ("Wear // Tear", 1, "side")],
        )
        .await;
    let (st, v) = s.get(&format!("/api/decks/{deck}/arena")).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["text"], "Deck\n10 Island\n4 Ordinary Bear\n2 Éowyn, Shieldmaiden\n\nSideboard\n1 Wear // Tear\n");
    assert_eq!(v["left_out"], json!(["Lightning Bolt"]), "not on Arena");
    let check = &v["check"];
    assert_eq!(check["imported"], "2026-12-01");
    assert_eq!(check["not_on_arena"], 2);
    assert_eq!(check["have"], 10 + 1 + 1, "basic lands are free");
    assert_eq!(check["wildcards"]["needed"], json!({"common": 3, "uncommon": 1, "rare": 0, "mythic": 1}));
    assert_eq!(check["wildcards"]["have"], json!({"common": 5, "uncommon": 2, "rare": 0, "mythic": 1}));
    // The deck's page counts the same: basics owned
    let (_, d) = s.get(&format!("/api/decks/{deck}")).await;
    assert_eq!(d["detail"]["deck"]["missing_count"], 3 + 1 + 2 + 1, "{}", d["detail"]["deck"]);
    let island = d["detail"]["cards"].as_array().unwrap().iter().find(|c| c["card_name"] == "Island").unwrap().clone();
    assert_eq!(island["owned_quantity"], 10);
    let (_, list) = s.get("/api/decks").await;
    assert_eq!(list["decks"][0]["missing_count"], 7);
    // The export is the same text
    let (st, text) = {
        let req = Request::builder().uri(format!("/api/decks/{deck}/export?kind=arena")).header(header::COOKIE, &s.cookie).body(Body::empty()).unwrap();
        let resp = s.app.clone().oneshot(req).await.unwrap();
        (resp.status(), String::from_utf8(to_bytes(resp.into_body(), usize::MAX).await.unwrap().to_vec()).unwrap())
    };
    assert_eq!(st, StatusCode::OK);
    assert_eq!(text, v["text"].as_str().unwrap());

    // A commander deck's considered cards are neither written nor counted
    let brawl = s.deck("Brawl", "brawl", "arena", &[("Éowyn, Shieldmaiden", 1, "commander"), ("Ordinary Bear", 1, "main"), ("Large Bear", 3, "side")]).await;
    let (_, v) = s.get(&format!("/api/decks/{brawl}/arena")).await;
    assert_eq!(v["text"], "Commander\n1 Éowyn, Shieldmaiden\n\nDeck\n1 Ordinary Bear\n");
    assert_eq!(v["check"]["considered"], 3);
    assert_eq!(v["check"]["craft"], json!([]));
}

async fn wait_run(s: &Server, kind: &str) -> Value {
    for _ in 0..200 {
        let (_, v) = s.get(&format!("/api/decks/ideas/{kind}")).await;
        if v["running"] == false {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the {kind} run never ended");
}

#[tokio::test]
async fn what_can_i_build_runs() {
    let s = server().await;
    let (_, v) = s.get("/api/decks/ideas/commanders").await;
    assert_eq!(v["started"], false);
    s.own("Aragorn, King of Gondor", 1);
    s.own("Plargg, Dean of Chaos // Augusta, Dean of Order", 1);
    s.own("Éowyn, Shieldmaiden", 1);
    s.own("Sol Ring", 1);
    s.own("Plains", 30);

    let (st, v) = s.send(Method::POST, "/api/decks/ideas/commanders", json!({})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let v = wait_run(&s, "commanders").await;
    assert_eq!(v["total"], 3, "the owned cards that can lead a deck: {v}");
    assert_eq!(v["done"], 3);
    let items = v["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "EDHREC has no page for Plargg or Éowyn here: {v}");
    let aragorn = items.iter().find(|i| i["name"] == "Aragorn, King of Gondor").unwrap();
    // Éowyn, Shieldmaiden + Sol Ring + Plains of the page's 57 cards, weighted by inclusion
    assert_eq!(aragorn["owned"], 3);
    assert_eq!(aragorn["total"], 57);
    let page: Value = serde_json::from_str(&fixture("edhrec_aragorn-king-of-gondor.json")).unwrap();
    let mut weight = 0.0;
    let mut have = 0.0;
    for v in page["container"]["json_dict"]["cardlists"].as_array().unwrap().iter().flat_map(|l| l["cardviews"].as_array().unwrap()) {
        let inc = (100.0 * v["num_decks"].as_f64().unwrap() / v["potential_decks"].as_f64().unwrap()).round();
        weight += inc;
        if ["Éowyn, Shieldmaiden", "Sol Ring", "Plains"].contains(&v["name"].as_str().unwrap()) {
            have += inc;
        }
    }
    assert_eq!(aragorn["fit"], (100.0 * have / weight).round() as i64);

    // Decks that play a card, by the share owned
    s.own("Ordinary Bear", 4);
    s.own("Forest", 20);
    let (st, v) = s.send(Method::POST, "/api/decks/ideas/card", json!({"card": "Ordinary Bear"})).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "a format is needed: {v}");
    let (st, _) = s.send(Method::POST, "/api/decks/ideas/card", json!({"card": "Ordinary Bear", "format": "standard"})).await;
    assert_eq!(st, StatusCode::OK);
    let v = wait_run(&s, "card").await;
    assert_eq!(v["total"], 2, "{v}");
    assert!(s.asked().iter().any(|u| u.contains("cardName=Ordinary%20Bear&deckFormat=1")), "{:?}", s.asked());
    for item in v["items"].as_array().unwrap() {
        let id = item["url"].as_str().unwrap().rsplit('/').next().unwrap();
        let deck: Value = serde_json::from_str(&fixture(&format!("archidekt_deck_{id}.json"))).unwrap();
        let owned = |n: &str| match n {
            "Ordinary Bear" => 4,
            "Forest" => 20,
            "Plains" => 30,
            "Sol Ring" | "Éowyn, Shieldmaiden" => 1,
            _ => 0,
        };
        let outside: Vec<&str> = deck["categories"].as_array().unwrap().iter().filter(|c| c["includedInDeck"] == false).map(|c| c["name"].as_str().unwrap()).collect();
        let (mut total, mut got) = (0, 0);
        for c in deck["cards"].as_array().unwrap() {
            let cat = c["categories"][0].as_str().unwrap_or("");
            if cat == "Sideboard" || outside.contains(&cat) {
                continue;
            }
            let q = c["quantity"].as_i64().unwrap();
            total += q;
            got += q.min(owned(c["card"]["oracleCard"]["name"].as_str().unwrap()));
        }
        assert_eq!((item["owned"].as_i64().unwrap(), item["total"].as_i64().unwrap()), (got, total), "{item}");
        assert!(got > 0);
    }
    let first = v["items"][0]["percent"].as_i64().unwrap();
    assert!(v["items"].as_array().unwrap().iter().all(|i| i["percent"].as_i64().unwrap() <= first), "best first");

    // Stopped: kept what it found
    let (_, v) = s.send(Method::POST, "/api/decks/ideas/card", json!({"stop": true})).await;
    assert_eq!(v["stopped"], true);
    assert_eq!(v["items"].as_array().unwrap().len(), 2);

    // Another user's runs are their own
    assert!(s.state.deck_ideas.get("someone-else", "card").is_none());
    let (st, _) = s.get("/api/decks/ideas/nonsense").await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn popular_decks() {
    let s = server().await;
    let deck = s.deck("Aragorn", "commander", "paper", &[("Aragorn, King of Gondor", 1, "commander")]).await;
    let (st, v) = s.get(&format!("/api/decks/popular?deck_id={deck}")).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["commander"], "Aragorn, King of Gondor");
    assert!(s.asked().iter().any(|u| u.contains("commanderName=Aragorn%2C%20King%20of%20Gondor&deckFormat=3")), "{:?}", s.asked());
    assert_eq!(v["decks"].as_array().unwrap().len(), 2, "Archidekt only for a commander (Moxfield can't be narrowed): {v}");
    let (_, v) = s.get("/api/decks/popular?format=standard").await;
    let sources: Vec<&str> = v["decks"].as_array().unwrap().iter().map(|d| d["source"].as_str().unwrap()).collect();
    assert_eq!(sources, ["Moxfield", "Archidekt", "Archidekt"], "both sites, most viewed first: {v}");
    assert_eq!(v["decks"][0]["author"], "player9");
}

#[tokio::test]
async fn the_web_cache_file_of_the_old_server_and_spaced_requests() {
    let dir = Dir::new("web-cache-test");
    // Legacy's file, as it left it: an answer is read from it, nothing asked
    let conn = Connection::open(dir.0.join("web_cache.db")).unwrap();
    conn.execute_batch(
        "CREATE TABLE web_cache (url TEXT PRIMARY KEY, fetched_at REAL NOT NULL, size INTEGER NOT NULL, body BLOB NOT NULL);
         CREATE INDEX idx_web_cache_age ON web_cache(fetched_at);",
    )
    .unwrap();
    let packed = {
        use std::io::Write;
        let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(br#"{"hello": "old server"}"#).unwrap();
        e.finish().unwrap()
    };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64();
    conn.execute("INSERT INTO web_cache VALUES ('http://127.0.0.1:9/x', ?1, ?2, ?3)", params![now, packed.len() as i64, packed]).unwrap();
    conn.execute("INSERT INTO web_cache VALUES ('http://127.0.0.1:9/old', ?1, 1, x'00')", params![now - 100.0 * 86400.0]).unwrap();
    drop(conn);
    let rec = Recommendations::with_sites(&dir.0, Sites::default(), Duration::from_millis(300));
    let got = rec.get("http://127.0.0.1:9/x", 86400.0, Duration::from_secs(1)).await.unwrap();
    assert_eq!(got, json!({"hello": "old server"}));
    let left: i64 = Connection::open(dir.0.join("web_cache.db")).unwrap().query_row("SELECT COUNT(*) FROM web_cache", [], |r| r.get(0)).unwrap();
    assert_eq!(left, 1, "an answer older than 90 days is pruned");

    // Two requests to one site are spaced out; a 404 is remembered
    let (sim, base) = start_sitesim().await;
    let t = Instant::now();
    let a = rec.get(&format!("{base}/nothing/1"), 86400.0, Duration::from_secs(2)).await.unwrap();
    let b = rec.get(&format!("{base}/nothing/2"), 86400.0, Duration::from_secs(2)).await.unwrap();
    assert!(t.elapsed() >= Duration::from_millis(300), "{:?}", t.elapsed());
    assert_eq!((a.clone(), b), (json!({"_missing": true}), json!({"_missing": true})));
    let n = sim.asked.lock().unwrap().len();
    rec.get(&format!("{base}/nothing/1"), 86400.0, Duration::from_secs(2)).await.unwrap();
    assert_eq!(sim.asked.lock().unwrap().len(), n, "a 404 is not asked again");
}

/// A deck from a URL asks the site without the maintenance gate (a backup is never held up by a
/// slow site) and writes with it (nothing is written during a backup).
#[tokio::test]
async fn a_deck_from_a_url_waits_for_a_backup_only_to_write() {
    let s = server().await;
    let hold = s.state.maintenance.clone().write_owned().await;
    let app = s.app.clone();
    let cookie = s.cookie.clone();
    let req = tokio::spawn(async move {
        call(&app, Method::POST, "/api/decks", Some(&cookie), Some(json!({"url": "https://archidekt.com/decks/4302529"}))).await
    });
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(s.asked().iter().any(|u| u.ends_with("/archidekt/4302529/")), "the site is asked while the gate is held");
    let decks: i64 = Connection::open(s.user_root().join("collection.db")).unwrap().query_row("SELECT COUNT(*) FROM decks", [], |r| r.get(0)).unwrap();
    assert_eq!(decks, 0, "nothing written while the gate is held");
    assert!(!req.is_finished());
    drop(hold);
    let (st, v, _) = req.await.unwrap();
    assert_eq!(st, StatusCode::CREATED, "{v}");
    let id = v["deck"]["id"].as_i64().unwrap();

    // Both kinds of import into a deck wait for a backup too (the route is exempt from the gate)
    let count = |s: &Server| -> i64 {
        Connection::open(s.user_root().join("collection.db")).unwrap().query_row("SELECT COALESCE(SUM(quantity), 0) FROM deck_cards", [], |r| r.get(0)).unwrap()
    };
    for body in [json!({"url": "https://archidekt.com/decks/4302529"}), json!({"text": "3 Sol Ring"})] {
        let before = count(&s);
        let hold = s.state.maintenance.clone().write_owned().await;
        let (app, cookie, uri) = (s.app.clone(), s.cookie.clone(), format!("/api/decks/{id}/import"));
        let req = tokio::spawn(async move { call(&app, Method::POST, &uri, Some(&cookie), Some(body)).await });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(count(&s), before, "nothing written while the gate is held");
        assert!(!req.is_finished());
        drop(hold);
        let (st, v, _) = req.await.unwrap();
        assert_eq!(st, StatusCode::OK, "{v}");
        assert!(count(&s) > before);
    }
}

#[tokio::test]
async fn printed_precons_and_owning_one() {
    let s = server().await;
    // First Flight's cards: by MTGJSON's Scryfall id, by set and number, by name; True Conviction unknown
    {
        let conn = Connection::open(s.data.join("cards_database.db")).unwrap();
        let add = |id: &str, name: &str, tl: &str, set: &str, number: &str, finishes: &str| {
            conn.execute(
                "INSERT INTO cards (id, name, set_code, set_name, collector_number, rarity, type_line, mana_cost, cmc,
                     colors, color_identity, oracle_text, price_usd, image_uri, back_image_uri, legalities, released_at, finishes)
                 VALUES (?1, ?2, ?4, 'Starter Commander Decks', ?5, 'rare', ?3, '{W}', 1, 'W', 'W', '', 1.0, '', '', ?6, '2022-12-02', ?7)",
                params![id, name, tl, set, number, PAPER_ONLY, finishes],
            )
            .unwrap();
        };
        add("de3278de-a045-4290-b05f-3b19e7055091", "Isperia, Supreme Judge", "Legendary Creature — Sphinx", "scd", "4", r#"["nonfoil","foil"]"#);
        // The box's printing, its number written otherwise than MTGJSON's (only the id finds it),
        // and a newer printing (what the name alone would give)
        add("2243270a-2e7c-4239-af2e-9b6b47124237", "Archon of Redemption", "Creature — Archon", "scd", "7a", "");
        conn.execute(
            "INSERT INTO cards (id, name, set_code, collector_number, rarity, type_line, image_uri, released_at, legalities)
             VALUES ('c-archon-new', 'Archon of Redemption', 'new', '1', 'rare', 'Creature — Archon', 'https://cards.example/a.jpg', '2026-01-01', ?1)",
            [PAPER_ONLY],
        )
        .unwrap();
        add("c-hawk", "Cartographer's Hawk", "Creature — Bird", "scd", "10", "");
        add("c-nova", "Cleansing Nova", "Sorcery", "m19", "9", "");
    }

    let (st, v) = s.get("/api/precons").await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let files: Vec<&str> = v["precons"].as_array().unwrap().iter().map(|p| p["file"].as_str().unwrap()).collect();
    assert_eq!(files, ["FirstFlight_SCD", "ForcesOfTheImperium_40K", "ArcanisSGuile_10E"], "newest first, no Secret Lair");
    let (_, v) = s.get("/api/precons?format=commander&q=flight").await;
    assert_eq!(v["total"], 1);
    assert_eq!(v["precons"][0]["kind"], "Commander Deck");

    s.own("Archon of Redemption", 1);
    let (st, v) = s.get("/api/precons/FirstFlight_SCD").await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["unknown"], json!(["True Conviction"]));
    assert_eq!(v["total"], 19);
    assert_eq!(v["owned"], 1);
    let card = |name: &str| v["cards"].as_array().unwrap().iter().find(|c| c["name"] == name).unwrap().clone();
    assert_eq!(card("Isperia, Supreme Judge")["board"], "commander");
    assert_eq!(card("Cartographer's Hawk")["card_id"], "c-hawk", "by set and number");
    assert_eq!(card("Cleansing Nova")["card_id"], "c-nova", "by name");
    let (st, _) = s.get("/api/precons/No_Such_Deck").await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = s.get("/api/precons/..%2Fsecret").await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // I own it: nothing written while a backup holds the gate, MTGJSON asked meanwhile (the
    // deck's page dropped from the cache, so it must be asked again)
    Connection::open(s.data.join("web_cache.db"))
        .unwrap()
        .execute("DELETE FROM web_cache WHERE url LIKE '%/decks/FirstFlight_SCD.json'", [])
        .unwrap();
    let asked_before = s.asked().iter().filter(|u| u.ends_with("/mtgjson/decks/FirstFlight_SCD.json")).count();
    let hold = s.state.maintenance.clone().write_owned().await;
    let (app, cookie) = (s.app.clone(), s.cookie.clone());
    let req = tokio::spawn(async move {
        call(&app, Method::POST, "/api/precons/FirstFlight_SCD/own", Some(&cookie), Some(json!({"location": "Box A"}))).await
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    let copies = |s: &Server| -> i64 {
        Connection::open(s.user_root().join("collection.db")).unwrap().query_row("SELECT COALESCE(SUM(quantity), 0) FROM inventory", [], |r| r.get(0)).unwrap()
    };
    assert_eq!(copies(&s), 1, "nothing written while the gate is held");
    assert_eq!(
        s.asked().iter().filter(|u| u.ends_with("/mtgjson/decks/FirstFlight_SCD.json")).count(),
        asked_before + 1,
        "MTGJSON is asked while the gate is held"
    );
    assert!(!req.is_finished());
    drop(hold);
    let (st, v, _) = req.await.unwrap();
    assert_eq!(st, StatusCode::CREATED, "{v}");
    assert_eq!(v["added"], 19);
    assert_eq!(v["unknown"], json!(["True Conviction"]));
    assert_eq!(v["deck"]["format"], "commander");
    assert_eq!(v["deck"]["name"], "First Flight");
    assert_eq!(copies(&s), 20);

    let conn = Connection::open(s.user_root().join("collection.db")).unwrap();
    let row = |name: &str| -> (String, String, String, i64) {
        conn.query_row(
            "SELECT COALESCE(card_id,''), finish, location, quantity FROM inventory WHERE card_name = ?1 AND location = 'Box A'",
            [name],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap()
    };
    assert_eq!(row("Archon of Redemption").0, "2243270a-2e7c-4239-af2e-9b6b47124237", "the printing in the box");
    assert_eq!(row("Isperia, Supreme Judge").1, "foil", "the box's finish when the printing has it");
    assert_eq!(row("Plains").3, 15);
    let deck_id = v["deck"]["id"].as_i64().unwrap();
    let (_, d) = s.get(&format!("/api/decks/{deck_id}")).await;
    assert_eq!(d["detail"]["deck"]["card_count"], 19, "{}", d["detail"]["deck"]);
    assert_eq!(d["detail"]["deck"]["missing_count"], 0, "all owned now");

    // One batch: its undo takes the precon's cards back, the copy owned before stays, the deck too
    let (_, b) = s.get("/api/collection/batches").await;
    let batch = b["batches"].as_array().unwrap().iter().find(|x| x["batch"] == v["batch"]).unwrap().clone();
    assert_eq!(batch["total_copies"], 19);
    let (st, _) = s.send(Method::DELETE, &format!("/api/collection/batches/{}", v["batch"].as_str().unwrap()), json!({})).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(copies(&s), 1);
    let (st, _) = s.get(&format!("/api/decks/{deck_id}")).await;
    assert_eq!(st, StatusCode::OK);

    // Omitting `location` defaults both the precon deck and its added cards to the deck's own name
    let (st2, v2, _) = call(
        &s.app,
        Method::POST,
        "/api/precons/FirstFlight_SCD/own",
        Some(&s.cookie),
        Some(json!({"location": ""})),
    )
    .await;
    assert_eq!(st2, StatusCode::CREATED, "{v2}");
    assert_eq!(v2["deck"]["location"], "First Flight");
    assert_eq!(v2["deck"]["batch"], v2["batch"]);
    let at_deck_loc: i64 = conn
        .query_row(
            "SELECT COALESCE(SUM(quantity), 0) FROM inventory WHERE location = 'First Flight'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(at_deck_loc, 19);
    assert_eq!(copies(&s), 20);

    // Deleting the precon deck removes its 19 precon cards while keeping non-precon copies
    let deck2_id = v2["deck"]["id"].as_i64().unwrap();
    let (st, del_res) = s.send(Method::DELETE, &format!("/api/decks/{deck2_id}"), json!({})).await;
    assert_eq!(st, StatusCode::OK, "{del_res}");
    assert_eq!(del_res["cards_removed"], 19);
    assert_eq!(copies(&s), 1);
    let (st, _) = s.get(&format!("/api/decks/{deck2_id}")).await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Deleting a precon deck whose batch was already manually undone still succeeds cleanly
    let (st, del_old) = s.send(Method::DELETE, &format!("/api/decks/{deck_id}"), json!({})).await;
    assert_eq!(st, StatusCode::OK, "{del_old}");
    assert_eq!(del_old["cards_removed"], 0);
    assert_eq!(copies(&s), 1);

    // Deleting a precon deck with ?remove_cards=false keeps the cards in the collection
    let (st3, v3, _) = call(
        &s.app,
        Method::POST,
        "/api/precons/FirstFlight_SCD/own",
        Some(&s.cookie),
        Some(json!({})),
    )
    .await;
    assert_eq!(st3, StatusCode::CREATED, "{v3}");
    assert_eq!(copies(&s), 20);
    let deck3_id = v3["deck"]["id"].as_i64().unwrap();
    let (st, del_keep) = s
        .send(Method::DELETE, &format!("/api/decks/{deck3_id}?remove_cards=false"), json!({}))
        .await;
    assert_eq!(st, StatusCode::OK, "{del_keep}");
    assert_eq!(del_keep["cards_removed"], 0);
    assert_eq!(copies(&s), 20);
}
