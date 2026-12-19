//! The deck builder's card search (`GET /api/cards/deck-search`, legacy `GET /api/cards/search`)
//! through the routes, on temporary folders, over card data written by the catalog update
//! (`write_cards_db_atomic`, the shape a Rust update leaves): one card per name; name, rules
//! text, type, identity, colours, mana value, the card's rarity, legal in a format, mana made,
//! popularity, pages; and per user: the copies owned (paper, or the Arena collection), the owned
//! printing's picture, cards on Arena only for an Arena deck, "not used by another deck" (the
//! deck being built not counted). Two users never see each other's copies or decks.

use axum::body::{to_bytes, Body};
use axum::http::{header, Method, Request, StatusCode};
use card_server::build_router;
use card_server::scryfall::{write_cards_db_atomic, ScryfallCard};
use card_server::state::AppState;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::path::PathBuf;
use tower::ServiceExt;

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Made-up printings: a card of two printings (a promo of another rarity, a cheaper one),
/// a double-faced card, an accented name, a token (legal nowhere), a paper-only card, an
/// Arena-only one, a rock and lands
fn catalog() -> Vec<ScryfallCard> {
    let card = |id: &str, name: &str, extra: Value| -> Value {
        let mut c = json!({"id": id, "name": name, "set": "tst", "set_name": "Test", "collector_number": id,
            "rarity": "common", "type_line": "Creature — Elf", "cmc": 1.0, "colors": ["G"], "color_identity": ["G"],
            "legalities": {"commander": "legal", "historic": "legal", "modern": "legal"}, "games": ["paper", "arena"],
            "finishes": ["nonfoil", "foil"], "released_at": "2020-01-01",
            "image_uris": {"normal": format!("https://img/{id}.jpg")}, "prices": {"usd": "1.00"}});
        for (k, v) in extra.as_object().unwrap() {
            c[k] = v.clone();
        }
        c
    };
    let cards = vec![
        card("elf1", "Llanowar Elves", json!({"oracle_text": "{T}: Add {G}.", "produced_mana": ["G"], "edhrec_rank": 54, "power": "1", "toughness": "1", "prices": {"usd": "0.25", "eur": "0.40"}})),
        card("elf2", "Llanowar Elves", json!({"oracle_text": "{T}: Add {G}.", "produced_mana": ["G"], "edhrec_rank": 54, "power": "1", "toughness": "1", "rarity": "rare", "games": ["paper"], "released_at": "2024-01-01", "prices": {"usd": "3.00", "eur": "0.30"}})),
        card("delv", "Delver of Secrets // Insectile Aberration", json!({"layout": "transform", "type_line": "Creature — Human Wizard // Creature — Human Insect",
            "colors": null, "color_identity": ["U"], "image_uris": null, "edhrec_rank": 900,
            "card_faces": [{"name": "Delver of Secrets", "oracle_text": "Look at the top card of your library.", "mana_cost": "{U}", "colors": ["U"], "image_uris": {"normal": "https://img/delv-f.jpg"}},
                           {"name": "Insectile Aberration", "oracle_text": "Flying", "colors": ["U"], "image_uris": {"normal": "https://img/delv-b.jpg"}}]})),
        card("eow", "Éowyn, Lady of Rohan", json!({"type_line": "Legendary Creature — Human Noble", "colors": ["W"], "color_identity": ["W"], "cmc": 3.0,
            "oracle_text": "Lifelink. Other creatures you control have lifelink.", "rarity": "uncommon", "edhrec_rank": 3000})),
        card("tok", "Soldier", json!({"layout": "token", "type_line": "Token Creature — Soldier", "colors": ["W"], "color_identity": ["W"], "legalities": {}})),
        card("lotus", "Black Lotus", json!({"type_line": "Artifact", "colors": [], "color_identity": [], "cmc": 0.0, "produced_mana": ["B", "G", "R", "U", "W"],
            "games": ["paper"], "legalities": {"vintage": "restricted"}, "rarity": "rare"})),
        // Listed on Arena (an event's), but in no Arena format: no Arena deck plays it
        card("anc", "Ancestral Recall", json!({"type_line": "Instant", "colors": ["U"], "color_identity": ["U"], "games": ["paper", "arena"],
            "legalities": {"vintage": "restricted"}, "rarity": "rare"})),
        card("alch", "Alchemy Thing", json!({"type_line": "Creature — Elf", "games": ["arena"], "legalities": {"alchemy": "legal"}})),
        card("ring", "Sol Ring", json!({"type_line": "Artifact", "colors": [], "color_identity": [], "cmc": 1.0, "produced_mana": ["C"], "edhrec_rank": 1,
            "legalities": {"commander": "legal"}, "games": ["paper"]})),
        card("big", "Craterhoof Behemoth", json!({"cmc": 8.0, "rarity": "mythic", "edhrec_rank": 200, "type_line": "Creature — Beast"})),
        card("seven", "Seven Drop", json!({"cmc": 7.0})),
        card("wl", "Hallowed Fountain", json!({"type_line": "Land — Plains Island", "colors": [], "color_identity": ["U", "W"], "cmc": 0.0, "produced_mana": ["U", "W"], "edhrec_rank": 400})),
    ];
    serde_json::from_value(Value::Array(cards)).unwrap()
}

struct Server {
    _dir: Dir,
    state: AppState,
    app: axum::Router,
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
    let set = resp.headers().get(header::SET_COOKIE).and_then(|v| v.to_str().ok()).map(|s| s.split(';').next().unwrap_or(s).to_string());
    let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null), set)
}

impl Server {
    async fn new() -> (Server, String, String) {
        let dir = Dir(std::env::temp_dir().join(format!("deck-search-{}", uuid::Uuid::new_v4().simple())));
        std::fs::create_dir_all(&dir.0).unwrap();
        write_cards_db_atomic(&dir.0.join("cards_database.db"), &catalog(), None).unwrap();
        let state = AppState::open(&dir.0).unwrap();
        let app = build_router(state.clone());
        let (st, _, alice) = call(&app, Method::POST, "/api/auth/bootstrap", None,
            Some(json!({"username": "alice", "display_name": "Alice", "password": "password123"}))).await;
        assert_eq!(st, StatusCode::CREATED);
        let alice = alice.unwrap();
        let (st, _, _) = call(&app, Method::POST, "/api/admin/users", Some(&alice),
            Some(json!({"username": "bob", "display_name": "Bob", "password": "password456"}))).await;
        assert_eq!(st, StatusCode::CREATED);
        let (st, _, bob) = call(&app, Method::POST, "/api/auth/login", None, Some(json!({"username": "bob", "password": "password456"}))).await;
        assert_eq!(st, StatusCode::OK);
        (Server { _dir: dir, state, app }, alice, bob.unwrap())
    }
    fn root(&self, username: &str) -> PathBuf {
        let id = self.state.db.list_users().unwrap().into_iter().find(|u| u.username == username).unwrap().id;
        self.state.user_store(&id).unwrap().root
    }
    fn own(&self, user: &str, name: &str, card_id: &str, qty: i64) {
        let conn = Connection::open(self.root(user).join("collection.db")).unwrap();
        conn.execute(
            "INSERT INTO inventory (game, card_id, card_name, set_name, card_number, quantity, timestamp, type_line)
             VALUES ('mtg', ?1, ?2, 'Test', ?1, ?3, '2026-12-19 10:00:00', '')",
            params![card_id, name, qty],
        )
        .unwrap();
    }
    fn own_arena(&self, user: &str, name: &str, qty: i64) {
        let conn = Connection::open(self.root(user).join("arena_inventory.db")).unwrap();
        conn.execute_batch("CREATE TABLE IF NOT EXISTS inventory (id INTEGER PRIMARY KEY, card_name TEXT, quantity INTEGER);").unwrap();
        conn.execute("INSERT INTO inventory (card_name, quantity) VALUES (?1, ?2)", params![name, qty]).unwrap();
    }
    async fn get(&self, cookie: &str, uri: &str) -> Value {
        let (st, v, _) = call(&self.app, Method::GET, uri, Some(cookie), None).await;
        assert_eq!(st, StatusCode::OK, "{uri}: {v}");
        v
    }
    async fn deck(&self, cookie: &str, name: &str, kind: &str, cards: &[&str]) -> i64 {
        let (st, v, _) = call(&self.app, Method::POST, "/api/decks", Some(cookie), Some(json!({"name": name, "format": "commander", "kind": kind}))).await;
        assert_eq!(st, StatusCode::CREATED, "{v}");
        let id = v["deck"]["id"].as_i64().unwrap();
        for c in cards {
            let (st, v, _) = call(&self.app, Method::POST, &format!("/api/decks/{id}/cards"), Some(cookie), Some(json!({"card_name": c, "quantity": 1, "board": "main"}))).await;
            assert_eq!(st, StatusCode::OK, "{v}");
        }
        id
    }
}

fn names(v: &Value) -> Vec<String> {
    v["cards"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap().to_string()).collect()
}

fn card<'a>(v: &'a Value, name: &str) -> &'a Value {
    v["cards"].as_array().unwrap().iter().find(|c| c["name"] == name).unwrap_or_else(|| panic!("{name} not found in {v}"))
}

#[tokio::test]
async fn the_deck_builder_card_search() {
    let (s, alice, bob) = Server::new().await;
    let q = |uri: &str| format!("/api/cards/deck-search?{uri}");

    // Everything playable on paper, one card per name, by name; never the token, never the
    // Arena-only card
    let all = s.get(&alice, &q("")).await;
    assert_eq!(names(&all), ["Ancestral Recall", "Black Lotus", "Craterhoof Behemoth", "Delver of Secrets // Insectile Aberration", "Hallowed Fountain",
        "Llanowar Elves", "Seven Drop", "Sol Ring", "Éowyn, Lady of Rohan"]);
    assert_eq!(all["more"], false);
    // The card's rarity is its Arena printing's, the price the cheapest printing's, the picture
    // the printing with one in non-foil, the newest
    let elves = card(&all, "Llanowar Elves");
    assert_eq!((elves["rarity"].as_str(), elves["price"].as_f64(), elves["owned"].as_i64()), (Some("common"), Some(0.25), Some(0)));
    assert_eq!(elves["image_uri"], "https://img/elf2.jpg");
    assert_eq!((elves["power"].as_str(), elves["produced_mana"].clone()), (Some("1"), json!(["G"])));
    let delver = card(&all, "Delver of Secrets // Insectile Aberration");
    assert_eq!(delver["oracle_text"], "Look at the top card of your library. // Flying");
    assert_eq!(delver["back_image_uri"], "https://img/delv-b.jpg");

    // Name (accents, the front face, the exact name first), rules text, type words, mana value
    assert_eq!(names(&s.get(&alice, &q("q=eowyn")).await), ["Éowyn, Lady of Rohan"]);
    assert_eq!(names(&s.get(&alice, &q("q=delver")).await), ["Delver of Secrets // Insectile Aberration"]);
    assert_eq!(names(&s.get(&alice, &q("text=lifelink")).await), ["Éowyn, Lady of Rohan"]);
    assert_eq!(names(&s.get(&alice, &q("type=Legendary%20Creature")).await), ["Éowyn, Lady of Rohan"]);
    assert_eq!(names(&s.get(&alice, &q("cmc=7")).await), ["Craterhoof Behemoth", "Seven Drop"], "7: seven or more");
    assert_eq!(names(&s.get(&alice, &q("cmc=3")).await), ["Éowyn, Lady of Rohan"]);
    // Colours: within an identity ('' colourless only), including colours, 'C'
    assert_eq!(names(&s.get(&alice, &q("identity=&type=Artifact")).await), ["Black Lotus", "Sol Ring"]);
    assert_eq!(names(&s.get(&alice, &q("identity=UW")).await),
        ["Ancestral Recall", "Black Lotus", "Delver of Secrets // Insectile Aberration", "Hallowed Fountain", "Sol Ring", "Éowyn, Lady of Rohan"]);
    assert_eq!(names(&s.get(&alice, &q("colors=WU")).await), ["Hallowed Fountain"]);
    assert_eq!(names(&s.get(&alice, &q("colors=C")).await), ["Black Lotus", "Sol Ring"]);
    // The card's rarity (the paper-only promo's "rare" is not the Elves'), a format, mana made, popularity
    assert!(!names(&s.get(&alice, &q("rarity=rare")).await).contains(&"Llanowar Elves".to_string()));
    assert_eq!(names(&s.get(&alice, &q("rarity=mythic")).await), ["Craterhoof Behemoth"]);
    assert_eq!(names(&s.get(&alice, &q("format=vintage")).await), ["Ancestral Recall", "Black Lotus"]);
    assert_eq!(names(&s.get(&alice, &q("produces=G")).await), ["Black Lotus", "Llanowar Elves"]);
    assert_eq!(names(&s.get(&alice, &q("produces=C")).await), ["Sol Ring"]);
    assert_eq!(names(&s.get(&alice, &q("sort=popularity&type=Creature")).await),
        ["Llanowar Elves", "Craterhoof Behemoth", "Delver of Secrets // Insectile Aberration", "Éowyn, Lady of Rohan", "Seven Drop"]);
    assert_eq!(names(&s.get(&alice, &q("commander=1")).await), ["Éowyn, Lady of Rohan"]);
    // Pages
    let first = s.get(&alice, &q("limit=3")).await;
    assert_eq!((names(&first).len(), first["more"].as_bool()), (3, Some(true)));
    let last = s.get(&alice, &q("limit=3&offset=6")).await;
    assert_eq!((names(&last), last["more"].as_bool()), (vec!["Seven Drop".to_string(), "Sol Ring".to_string(), "Éowyn, Lady of Rohan".to_string()], Some(false)));
    // Arena: only cards on Arena (no Black Lotus, no Sol Ring), the Alchemy card too
    assert_eq!(names(&s.get(&alice, &q("kind=arena&type=Creature")).await),
        ["Alchemy Thing", "Craterhoof Behemoth", "Delver of Secrets // Insectile Aberration", "Llanowar Elves", "Seven Drop", "Éowyn, Lady of Rohan"]);
    assert!(names(&s.get(&alice, &q("kind=arena&q=ancestral")).await).is_empty(), "on Arena in no format");
    // Refused: an unknown sort or format, a mana value that is no number
    for bad in ["sort=price", "format=modern;drop", "cmc=lots"] {
        let (st, _, _) = call(&s.app, Method::GET, &q(bad), Some(&alice), None).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{bad}");
    }

    // Owned: Alice's copies (accents and case as the collection writes them), shown in the
    // printing she has; Bob owns nothing of hers
    // (a user's collection file is made at its first use)
    s.get(&alice, "/api/collection").await;
    s.get(&bob, "/api/collection").await;
    s.own("alice", "Llanowar Elves", "elf1", 3);
    s.own("alice", "Llanowar Elves", "elf2", 1);
    s.own("alice", "ÉOWYN, Lady of Rohan", "eow", 1);
    s.own("bob", "Sol Ring", "ring", 2);
    let mine = s.get(&alice, &q("owned=1")).await;
    assert_eq!(names(&mine), ["Llanowar Elves", "Éowyn, Lady of Rohan"]);
    assert_eq!(card(&mine, "Llanowar Elves")["owned"], 4);
    assert_eq!(card(&mine, "Llanowar Elves")["image_uri"], "https://img/elf1.jpg", "the printing she has most of");
    assert_eq!(names(&s.get(&bob, &q("owned=1")).await), ["Sol Ring"]);
    assert_eq!(card(&s.get(&bob, &q("q=llanowar")).await, "Llanowar Elves")["owned"], 0);
    // Owned in Arena: the Arena collection, not the paper one
    s.own_arena("alice", "Delver of Secrets // Insectile Aberration", 4);
    assert_eq!(names(&s.get(&alice, &q("kind=arena&owned=1")).await), ["Delver of Secrets // Insectile Aberration"]);
    let empty = s.get(&bob, &q("kind=arena&owned=1")).await;
    assert!(names(&empty).is_empty());

    // Not used by another deck: Alice's other paper decks; the deck being built not counted;
    // an Arena deck and Bob's decks never count
    let gondor = s.deck(&alice, "Gondor", "paper", &["Llanowar Elves"]).await;
    s.deck(&alice, "On Arena", "arena", &["Éowyn, Lady of Rohan"]).await;
    s.deck(&bob, "Bob's", "paper", &["Éowyn, Lady of Rohan"]).await;
    assert_eq!(names(&s.get(&alice, &q("owned=1&free=1")).await), ["Éowyn, Lady of Rohan"]);
    assert_eq!(names(&s.get(&alice, &q(&format!("owned=1&free=1&deck_id={gondor}"))).await), ["Llanowar Elves", "Éowyn, Lady of Rohan"]);
    assert_eq!(names(&s.get(&alice, &q("kind=arena&free=1&q=eowyn")).await), Vec::<String>::new());
    assert_eq!(names(&s.get(&bob, &q("free=1&q=llanowar")).await), ["Llanowar Elves"]);

    // Prices in the source shown, never another's: euros (the cheapest in euros is the promo),
    // a shop's (its own file), a currency with no price for a card
    card_server::prices::save_price_source(&s.state.db, "scryfall_eur").unwrap();
    let eur = s.get(&alice, &q("q=llanowar")).await;
    assert_eq!(card(&eur, "Llanowar Elves")["price"].as_f64(), Some(0.3));
    assert!(card(&s.get(&alice, &q("q=sol%20ring")).await, "Sol Ring")["price"].is_null(), "no euro price: none, never dollars");
    s.state
        .shop_prices
        .replace_all(&[card_server::prices::ShopPriceRow { id: "elf2".into(), manapool: Some(0.15), ..Default::default() }], "2026-12-19")
        .unwrap();
    card_server::prices::save_price_source(&s.state.db, "manapool_usd").unwrap();
    assert_eq!(card(&s.get(&alice, &q("q=llanowar")).await, "Llanowar Elves")["price"].as_f64(), Some(0.15));
    card_server::prices::save_price_source(&s.state.db, "scryfall_usd").unwrap();
    assert_eq!(card(&s.get(&alice, &q("q=llanowar")).await, "Llanowar Elves")["price"].as_f64(), Some(0.25));

    // Signed out: refused
    let (st, _, _) = call(&s.app, Method::GET, &q(""), None, None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
}
