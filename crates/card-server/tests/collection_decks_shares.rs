use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use card_server::build_router;
use card_server::cards_db::CardsDb;
use card_server::state::AppState;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use tower::ServiceExt;

fn temp_data_dir(prefix: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("{prefix}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn seed_cards_db(path: &Path, with_legacy_user_data: bool) {
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(
        "CREATE TABLE cards (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            flavor_name TEXT,
            set_code TEXT,
            set_name TEXT,
            collector_number TEXT,
            rarity TEXT,
            price_usd REAL,
            price_usd_foil REAL,
            price_usd_etched REAL,
            price REAL,
            price_foil REAL,
            price_etched REAL,
            image_uri TEXT,
            oracle_text TEXT,
            type_line TEXT,
            colors TEXT,
            mana_cost TEXT,
            color_identity TEXT,
            cmc REAL,
            released_at TEXT
        );
        INSERT INTO cards (id, name, set_code, set_name, collector_number, rarity, price_usd, price_usd_foil, price, price_foil, image_uri, type_line, mana_cost, released_at)
        VALUES
          ('card-sol-ring', 'Sol Ring', 'cmm', 'Commander Masters', '410', 'uncommon', 1.50, 4.25, 1.50, 4.25, 'https://img.example/sol.jpg', 'Artifact', '{1}', '2023-08-04'),
          ('card-atraxa', 'Atraxa, Praetors'' Voice', '2xm', 'Double Masters', '190', 'mythic', 18.00, 29.00, 18.00, 29.00, 'https://img.example/atraxa.jpg', 'Legendary Creature — Phyrexian Angel Horror', '{G}{W}{U}{B}', '2020-08-07');",
    )
    .unwrap();

    if with_legacy_user_data {
        conn.execute_batch(
            "CREATE TABLE inventory (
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
            INSERT INTO inventory (game, card_id, card_name, set_name, set_code, card_number, price_usd, quantity, condition, finish, timestamp, location)
            VALUES ('mtg', 'card-sol-ring', 'Sol Ring', 'Commander Masters', 'cmm', '410', 1.50, 3, 'Near Mint', 'regular', '2026-12-01 12:00:00', 'Binder A');

            CREATE TABLE decks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                game TEXT NOT NULL,
                name TEXT NOT NULL,
                format TEXT NOT NULL,
                notes TEXT NOT NULL DEFAULT '',
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            INSERT INTO decks (id, game, name, format, notes, created_at, updated_at)
            VALUES (1, 'mtg', 'Atraxa Superfriends', 'commander', 'Legacy deck', '2026-12-01 12:00:00', '2026-12-01 12:00:00');

            CREATE TABLE deck_cards (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                deck_id INTEGER NOT NULL,
                card_name TEXT NOT NULL,
                card_id TEXT,
                quantity INTEGER NOT NULL DEFAULT 1,
                board TEXT NOT NULL DEFAULT 'main'
            );
            INSERT INTO deck_cards (deck_id, card_name, card_id, quantity, board)
            VALUES
              (1, 'Atraxa, Praetors'' Voice', 'card-atraxa', 1, 'commander'),
              (1, 'Sol Ring', 'card-sol-ring', 1, 'main');",
        )
        .unwrap();
    }
}

async fn req_json(
    app: &axum::Router,
    method: Method,
    uri: &str,
    cookie: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Option<String>, Value) {
    let mut b = Request::builder().method(method).uri(uri);
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    let req = if let Some(val) = body {
        b.header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(val.to_string()))
            .unwrap()
    } else {
        b.body(Body::empty()).unwrap()
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let ck = resp
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.split(';').next().unwrap_or("").to_string());
    let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let val = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, ck, val)
}

#[tokio::test]
async fn per_user_isolation_and_share_link_privacy() {
    let dir = temp_data_dir("card-server-phase2");
    seed_cards_db(&dir.join("cards_database.db"), false);

    let state = AppState::open(&dir).unwrap();
    let app = build_router(state);

    // Bootstrap Admin, create Alice & Bob
    let (_, admin_ck, _) = req_json(
        &app,
        Method::POST,
        "/api/auth/bootstrap",
        None,
        Some(json!({ "username": "admin", "password": "admin-password-1" })),
    )
    .await;
    let admin_ck = admin_ck.unwrap();

    for (u, dn, pw) in [("alice", "Alice", "alice-pass-1"), ("bob", "Bob", "bob-pass-1")] {
        let (st, _, _) = req_json(
            &app,
            Method::POST,
            "/api/admin/users",
            Some(&admin_ck),
            Some(json!({ "username": u, "display_name": dn, "password": pw })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
    }
    let (_, alice_ck, alice_login) = req_json(
        &app,
        Method::POST,
        "/api/auth/login",
        None,
        Some(json!({ "username": "alice", "password": "alice-pass-1" })),
    )
    .await;
    let alice_ck = alice_ck.unwrap();
    let alice_id = alice_login["user"]["id"].as_str().unwrap().to_string();

    let (_, bob_ck, _) = req_json(
        &app,
        Method::POST,
        "/api/auth/login",
        None,
        Some(json!({ "username": "bob", "password": "bob-pass-1" })),
    )
    .await;
    let bob_ck = bob_ck.unwrap();

    // Shared catalog search works for Alice
    let (st, _, search) = req_json(
        &app,
        Method::GET,
        "/api/cards/search?q=Sol+Ring",
        Some(&alice_ck),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(search["count"], 1);
    assert_eq!(search["cards"][0]["id"], "card-sol-ring");

    // Alice adds 2 foil Sol Rings by card_id (auto-enriched with foil price $4.25 & image_uri)
    let (st, _, added) = req_json(
        &app,
        Method::POST,
        "/api/collection",
        Some(&alice_ck),
        Some(json!({
            "card_id": "card-sol-ring",
            "quantity": 2,
            "finish": "foil",
            "location": "Secret Safe"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(added["item"]["card_name"], "Sol Ring");
    assert_eq!(added["item"]["price_usd"], 4.25);
    assert_eq!(added["item"]["image_uri"], "https://img.example/sol.jpg");

    // Adding 1 more with same key merges quantity -> 3
    let (st, _, merged) = req_json(
        &app,
        Method::POST,
        "/api/collection",
        Some(&alice_ck),
        Some(json!({
            "card_id": "card-sol-ring",
            "quantity": 1,
            "finish": "foil",
            "location": "Secret Safe"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(merged["item"]["quantity"], 3);

    // Alice creates a deck and adds Sol Ring (owned_quantity = 3) & Atraxa (owned_quantity = 0)
    let (st, _, deck_res) = req_json(
        &app,
        Method::POST,
        "/api/decks",
        Some(&alice_ck),
        Some(json!({ "name": "Alice EDH", "format": "commander" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let deck_id = deck_res["deck"]["id"].as_i64().unwrap();

    let (st, _, _) = req_json(
        &app,
        Method::POST,
        &format!("/api/decks/{deck_id}/cards"),
        Some(&alice_ck),
        Some(json!({ "card_name": "Atraxa, Praetors' Voice", "card_id": "card-atraxa", "quantity": 1, "board": "commander" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, detail) = req_json(
        &app,
        Method::POST,
        &format!("/api/decks/{deck_id}/cards"),
        Some(&alice_ck),
        Some(json!({ "card_name": "Sol Ring", "card_id": "card-sol-ring", "quantity": 1, "board": "main" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let deck_cards = detail["detail"]["cards"].as_array().unwrap();
    assert_eq!(deck_cards.len(), 2);
    let sol_row = deck_cards.iter().find(|c| c["card_name"] == "Sol Ring").unwrap();
    assert_eq!(sol_row["owned_quantity"], 3);

    // Put a capture image in Alice's folder -> Bob gets 404 on Alice's capture, collection, and deck!
    std::fs::write(dir.join("users").join(&alice_id).join("captures/mine.jpg"), b"JPEG").unwrap();
    let (st, _, bob_col) = req_json(&app, Method::GET, "/api/collection", Some(&bob_ck), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(bob_col["total"], 0);

    let (st, _, _) = req_json(&app, Method::GET, &format!("/api/decks/{deck_id}"), Some(&bob_ck), None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    let (st, _, _) = req_json(&app, Method::GET, "/api/collection/captures/mine.jpg", Some(&bob_ck), None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Share link #1: collection-only, prices & locations hidden
    let (st, _, s1) = req_json(
        &app,
        Method::POST,
        "/api/shares",
        Some(&alice_ck),
        Some(json!({
            "label": "Public Trades",
            "scope": "collection",
            "show_prices": false,
            "show_locations": false
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let tok1 = s1["share"]["token"].as_str().unwrap();

    let (st, _, shared_col) = req_json(&app, Method::GET, &format!("/api/share/{tok1}/collection"), None, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(shared_col["read_only"], true);
    assert_eq!(shared_col["items"][0]["card_name"], "Sol Ring");
    assert_eq!(shared_col["items"][0]["price_usd"], Value::Null);
    assert_eq!(shared_col["items"][0]["location"], "");
    assert_eq!(shared_col["stats"]["total_value"], Value::Null);

    // Decks must be forbidden on collection-only share
    let (st, _, _) = req_json(&app, Method::GET, &format!("/api/share/{tok1}/decks"), None, None).await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Share link #2: collection+decks with prices shown
    let (st, _, s2) = req_json(
        &app,
        Method::POST,
        "/api/shares",
        Some(&alice_ck),
        Some(json!({
            "label": "Full Share",
            "scope": "collection+decks",
            "show_prices": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let tok2 = s2["share"]["token"].as_str().unwrap();

    let (st, _, shared_col2) = req_json(&app, Method::GET, &format!("/api/share/{tok2}/collection"), None, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(shared_col2["items"][0]["price_usd"], 4.25);

    let (st, _, shared_decks) = req_json(&app, Method::GET, &format!("/api/share/{tok2}/decks"), None, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(shared_decks["decks"].as_array().unwrap().len(), 1);

    let (st, _, shared_dd) = req_json(
        &app,
        Method::GET,
        &format!("/api/share/{tok2}/decks/{deck_id}"),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(shared_dd["detail"]["deck"]["name"], "Alice EDH");
    assert_eq!(shared_dd["detail"]["total_value"], 19.5);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn legacy_cards_database_inventory_and_decks_adopted_on_bootstrap() {
    let dir = temp_data_dir("card-server-legacy-adopt");
    seed_cards_db(&dir.join("cards_database.db"), true);

    let state = AppState::open(&dir).unwrap();
    let app = build_router(state);

    let (st, admin_ck, boot) = req_json(
        &app,
        Method::POST,
        "/api/auth/bootstrap",
        None,
        Some(json!({ "username": "owner", "password": "owner-password-1" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let admin_ck = admin_ck.unwrap();
    let adopted = boot["adopted_legacy_items"].as_array().unwrap();
    assert!(adopted.iter().any(|v| v.as_str().unwrap_or("").starts_with("inventory")));
    assert!(adopted.iter().any(|v| v.as_str().unwrap_or("").starts_with("decks")));

    let (st, _, col) = req_json(&app, Method::GET, "/api/collection", Some(&admin_ck), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(col["stats"]["total_cards"], 3);
    assert_eq!(col["items"][0]["card_name"], "Sol Ring");

    let (st, _, decks) = req_json(&app, Method::GET, "/api/decks", Some(&admin_ck), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(decks["decks"][0]["name"], "Atraxa Superfriends");
    assert_eq!(decks["decks"][0]["commanders"][0], "Atraxa, Praetors' Voice");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cards_db_reads_real_scryfall_database_if_present() {
    let real = PathBuf::from("/home/fsibinel/Projects/scanner-server/data/cards_database.db");
    if !real.is_file() {
        return;
    }
    let db = CardsDb::new(real);
    let stats = db.stats();
    assert!(stats.available);
    assert!(stats.card_count > 100_000, "expected >100k cards, got {}", stats.card_count);
    let found = db.get_by_set_number("ltr", "0208").expect("Gandalf's Sanction in LTR");
    assert_eq!(found.name, "Gandalf's Sanction");
    let hits = db.search("Pick Your Poison", None, 10);
    assert!(!hits.is_empty());
}
