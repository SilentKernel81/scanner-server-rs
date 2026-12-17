use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use card_server::build_router;
use card_server::cards_db::CardsDb;
use card_server::scryfall::{write_cards_db_atomic, ScryfallCard};
use card_server::state::AppState;
use serde_json::{json, Value};
use std::path::PathBuf;
use tower::ServiceExt;

fn temp_data_dir(prefix: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("{prefix}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&p).unwrap();
    p
}

async fn send(
    app: &axum::Router,
    method: Method,
    uri: &str,
    cookie: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Option<String>, Vec<u8>) {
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
        .unwrap()
        .to_vec();
    (status, ck, bytes)
}

#[tokio::test]
async fn dashboard_auth_redirect_and_per_user_backups_roundtrip() {
    let dir = temp_data_dir("card-server-phase4");
    let state = AppState::open(&dir).unwrap();
    let app = build_router(state);

    // Unauthenticated GET / redirects to /login
    let (st, _, _) = send(&app, Method::GET, "/", None, None).await;
    assert_eq!(st, StatusCode::SEE_OTHER);

    // Bootstrap admin & create Bob
    let (st, admin_ck, _) = send(
        &app,
        Method::POST,
        "/api/auth/bootstrap",
        None,
        Some(json!({ "username": "admin", "password": "admin-password-1" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let admin_ck = admin_ck.unwrap();

    // Authenticated GET / serves dashboard HTML and static assets
    let (st, _, html_bytes) = send(&app, Method::GET, "/", Some(&admin_ck), None).await;
    assert_eq!(st, StatusCode::OK);
    let html = String::from_utf8(html_bytes).unwrap();
    assert!(html.contains("Card Scanner"));
    assert!(html.contains("/assets/app.js"));
    assert!(html.contains("/assets/app.css"));

    let (st, _, js_bytes) = send(&app, Method::GET, "/assets/app.js", None, None).await;
    assert_eq!(st, StatusCode::OK);
    let js = String::from_utf8(js_bytes).unwrap();
    assert!(js.contains("EventSource('/api/events')"));
    let (st, _, _) = send(&app, Method::GET, "/assets/app.css", None, None).await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _) = send(&app, Method::GET, "/assets/share.js", None, None).await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = send(
        &app,
        Method::POST,
        "/api/admin/users",
        Some(&admin_ck),
        Some(json!({ "username": "bob", "password": "bob-password-1" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (_, bob_ck, _) = send(
        &app,
        Method::POST,
        "/api/auth/login",
        None,
        Some(json!({ "username": "bob", "password": "bob-password-1" })),
    )
    .await;
    let bob_ck = bob_ck.unwrap();

    // Admin adds a card & creates a deck, then snapshots a backup
    let (st, _, add_b) = send(
        &app,
        Method::POST,
        "/api/collection",
        Some(&admin_ck),
        Some(json!({ "card_name": "Lightning Bolt", "set_name": "Alpha", "set_code": "lea", "card_number": "161", "quantity": 4 })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let item_id = serde_json::from_slice::<Value>(&add_b).unwrap()["item"]["id"]
        .as_i64()
        .unwrap();

    let (st, _, _) = send(
        &app,
        Method::POST,
        "/api/decks",
        Some(&admin_ck),
        Some(json!({ "name": "Red Deck Wins", "format": "modern" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _, bk_b) = send(
        &app,
        Method::POST,
        "/api/backups",
        Some(&admin_ck),
        Some(json!({ "note": "Before edit" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let bk_json: Value = serde_json::from_slice(&bk_b).unwrap();
    let bk_id = bk_json["backup"]["id"].as_str().unwrap().to_string();
    assert_eq!(bk_json["backup"]["cards"], 4);
    assert_eq!(bk_json["backup"]["decks"], 1);

    // Bob cannot see or restore Admin's backup
    let (_, _, bob_bks) = send(&app, Method::GET, "/api/backups", Some(&bob_ck), None).await;
    assert_eq!(
        serde_json::from_slice::<Value>(&bob_bks).unwrap()["backups"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    let (st, _, _) = send(
        &app,
        Method::POST,
        &format!("/api/backups/{bk_id}/restore"),
        Some(&bob_ck),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Admin deletes the card -> restores backup -> Lightning Bolt x4 is back!
    let (st, _, _) = send(
        &app,
        Method::DELETE,
        &format!("/api/collection/{item_id}"),
        Some(&admin_ck),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (_, _, col_empty) = send(&app, Method::GET, "/api/collection", Some(&admin_ck), None).await;
    assert_eq!(serde_json::from_slice::<Value>(&col_empty).unwrap()["stats"]["total_cards"], 0);

    let (st, _, _) = send(
        &app,
        Method::POST,
        &format!("/api/backups/{bk_id}/restore"),
        Some(&admin_ck),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (_, _, col_restored) = send(&app, Method::GET, "/api/collection", Some(&admin_ck), None).await;
    let col_v: Value = serde_json::from_slice(&col_restored).unwrap();
    assert_eq!(col_v["stats"]["total_cards"], 4);
    assert_eq!(col_v["items"][0]["card_name"], "Lightning Bolt");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn scryfall_atomic_writer_builds_queryable_cards_db() {
    let dir = temp_data_dir("card-server-scryfall");
    let db_path = dir.join("cards_database.db");
    let sample_json = r#"[
        {
            "id": "scry-1",
            "name": "Black Lotus",
            "set": "lea",
            "set_name": "Limited Edition Alpha",
            "collector_number": "232",
            "rarity": "rare",
            "type_line": "Artifact",
            "mana_cost": "{0}",
            "oracle_text": "{T}, Sacrifice Black Lotus: Add three mana of any one color.",
            "colors": [],
            "color_identity": [],
            "cmc": 0.0,
            "released_at": "1993-08-05",
            "prices": { "usd": "50000.00" },
            "image_uris": { "normal": "https://cards.scryfall.io/normal/front/b/d/lotus.jpg" }
        }
    ]"#;
    let cards: Vec<ScryfallCard> = serde_json::from_str(sample_json).unwrap();
    let count = write_cards_db_atomic(&db_path, &cards, Some("2026-12-16T00:00:00Z")).unwrap();
    assert_eq!(count, 1);

    let cdb = CardsDb::new(db_path);
    assert_eq!(cdb.stats().card_count, 1);
    let lotus = cdb.get_by_set_number("LEA", "232").unwrap();
    assert_eq!(lotus.name, "Black Lotus");
    assert_eq!(lotus.price_usd, Some(50000.0));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn bulk_csv_and_deck_import_export_roundtrip() {
    let dir = temp_data_dir("card-server-rich-api");
    let state = AppState::open(&dir).unwrap();
    let app = build_router(state);

    let (st, admin_ck, _) = send(
        &app,
        Method::POST,
        "/api/auth/bootstrap",
        None,
        Some(json!({ "username": "admin", "password": "admin-password-1" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let ck = admin_ck.unwrap();

    // CSV import
    let csv = "Quantity,Name,Set Code,Set Name,Collector Number,Finish,Condition,Location,Tags\n2,Sol Ring,CMM,Commander Masters,410,foil,Near Mint,Binder 1,staple\n1,Arcane Signet,CMM,Commander Masters,367,regular,Near Mint,Box A,\n";
    let (st, _, b) = send(
        &app,
        Method::POST,
        "/api/collection/import",
        Some(&ck),
        Some(json!({ "csv": csv })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(serde_json::from_slice::<Value>(&b).unwrap()["imported"], 2);

    // Fetch all (limit=0)
    let (st, _, b) = send(&app, Method::GET, "/api/collection?limit=0", Some(&ck), None).await;
    assert_eq!(st, StatusCode::OK);
    let col: Value = serde_json::from_slice(&b).unwrap();
    let ids: Vec<i64> = col["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids.len(), 2);

    // Bulk move location & add tag
    let (st, _, _) = send(
        &app,
        Method::POST,
        "/api/collection/bulk",
        Some(&ck),
        Some(json!({ "ids": ids, "action": "location", "value": "Trade Binder" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = send(
        &app,
        Method::POST,
        "/api/collection/bulk",
        Some(&ck),
        Some(json!({ "ids": ids, "action": "add_tag", "value": "edh" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Export Moxfield CSV
    let (st, _, csv_out) = send(
        &app,
        Method::GET,
        "/api/collection/export?format=moxfield",
        Some(&ck),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let csv_str = String::from_utf8(csv_out).unwrap();
    assert!(csv_str.contains("Sol Ring"));
    assert!(csv_str.contains("edh"));

    // Create deck, import decklist text, export buylist & duplicate
    let (st, _, db) = send(
        &app,
        Method::POST,
        "/api/decks",
        Some(&ck),
        Some(json!({ "name": "Artifacts", "format": "commander" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let deck_id = serde_json::from_slice::<Value>(&db).unwrap()["deck"]["id"]
        .as_i64()
        .unwrap();

    let (st, _, imp_b) = send(
        &app,
        Method::POST,
        &format!("/api/decks/{deck_id}/import"),
        Some(&ck),
        Some(json!({ "text": "Commander\n1 Urza, Lord High Artificer\n\nDeck\n1 Sol Ring\n1 Mana Crypt\n" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let imp_v: Value = serde_json::from_slice(&imp_b).unwrap();
    assert_eq!(imp_v["added"], 3);
    // Sol Ring is owned (1/1), Urza and Mana Crypt are missing (2)
    assert_eq!(imp_v["detail"]["deck"]["owned_count"], 1);
    assert_eq!(imp_v["detail"]["deck"]["missing_count"], 2);

    let (st, _, buy_b) = send(
        &app,
        Method::GET,
        &format!("/api/decks/{deck_id}/export?kind=buylist"),
        Some(&ck),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let buy_str = String::from_utf8(buy_b).unwrap();
    assert!(buy_str.contains("Mana Crypt"));
    assert!(!buy_str.contains("Sol Ring"));

    let (st, _, dup_b) = send(
        &app,
        Method::POST,
        &format!("/api/decks/{deck_id}/duplicate"),
        Some(&ck),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(
        serde_json::from_slice::<Value>(&dup_b).unwrap()["deck"]["name"],
        "Artifacts (Copy)"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn arena_import_and_paper_separation_roundtrip() {
    let dir = temp_data_dir("card-server-arena");
    // Seed minimal Scryfall catalog for Arena resolution
    let sample_json = r#"[
        {
            "id": "scry-bolt",
            "name": "Lightning Bolt",
            "set": "sta",
            "set_name": "Strixhaven Mystical Archive",
            "collector_number": "42",
            "rarity": "rare",
            "type_line": "Instant",
            "mana_cost": "{R}",
            "colors": ["R"],
            "color_identity": ["R"],
            "cmc": 1.0,
            "prices": { "usd": "2.50" },
            "image_uris": { "normal": "https://cards.scryfall.io/normal/front/b/o/bolt.jpg" }
        }
    ]"#;
    let cards: Vec<ScryfallCard> = serde_json::from_str(sample_json).unwrap();
    write_cards_db_atomic(&dir.join("cards_database.db"), &cards, None).unwrap();

    let state = AppState::open(&dir).unwrap();
    let cdb_path = dir.join("users").join("test");
    std::fs::create_dir_all(&cdb_path).unwrap();
    let cdb = card_server::collection_db::CollectionDb::open(&cdb_path.join("collection.db")).unwrap();
    let arena_db = cdb_path.join("arena_inventory.db");

    let mtga_col = r#"{
        "export_date": "2026-12-16T10:00:00",
        "cards": [
            { "name": "Lightning Bolt", "set": "STA", "collector_number": "42", "count": 4, "rarity": "rare" },
            { "name": "A-Lightning Bolt", "set": "STA", "collector_number": "42", "count": 4, "rebalanced": true }
        ],
        "inventory": { "WildCardCommons": 10, "WildCardUnCommons": 8, "WildCardRares": 5, "WildCardMythics": 2, "Gold": 12500, "Gems": 400 }
    }"#;
    let mtga_decks = r#"{
        "decks": [
            { "id": "arena-deck-1", "name": "Historic Burn", "format": "Historic", "deck": [
                { "name": "Lightning Bolt", "set": "STA", "collector_number": "42", "count": 4 }
            ]}
        ]
    }"#;

    let res = card_server::arena::import_arena_files(
        &arena_db,
        &cdb,
        &state.cards_db,
        &[mtga_col.to_string(), mtga_decks.to_string()],
    )
    .unwrap();

    assert!(res.collection_imported);
    assert_eq!(res.decks_imported, Some(1));
    assert_eq!(res.rebalanced_skipped, 1);
    assert_eq!(res.arena.cards, 4);
    assert_eq!(res.arena.wildcards.mythic, 2);
    assert_eq!(res.arena.gold, 12500);

    // Paper inventory remains completely untouched (0 cards)
    assert_eq!(cdb.inventory_stats(true, true).unwrap().total_cards, 0);

    // Arena deck accurately counts owned copies from Arena inventory (4/4 owned, 0 missing)
    let decks = cdb
        .list_decks_enriched(Some("arena"), &state.cards_db, Some(&arena_db), true)
        .unwrap();
    assert_eq!(decks.len(), 1);
    assert_eq!(decks[0].owned_count, 4);
    assert_eq!(decks[0].missing_count, 0);
    assert_eq!(decks[0].total_value, None); // digital deck has no paper cash value

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn scan_staging_tray_review_queue_undo_and_vision_ai_config() {
    let dir = temp_data_dir("card-server-scan-flow");
    let sample_json = r#"[
        {
            "id": "scry-sol",
            "name": "Sol Ring",
            "set": "cmm",
            "set_name": "Commander Masters",
            "collector_number": "410",
            "rarity": "uncommon",
            "type_line": "Artifact",
            "mana_cost": "{1}",
            "colors": [],
            "color_identity": [],
            "cmc": 1.0,
            "prices": { "usd": "1.99" },
            "image_uris": { "normal": "https://cards.scryfall.io/normal/front/s/r/sol.jpg" }
        }
    ]"#;
    let cards: Vec<ScryfallCard> = serde_json::from_str(sample_json).unwrap();
    write_cards_db_atomic(&dir.join("cards_database.db"), &cards, None).unwrap();

    let state = AppState::open(&dir).unwrap();
    let app = build_router(state.clone());

    let (st, admin_ck, _) = send(
        &app,
        Method::POST,
        "/api/auth/bootstrap",
        None,
        Some(json!({ "username": "admin", "password": "admin-password-1" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let ck = admin_ck.unwrap();

    // Update scan prefs to staging_mode = true
    let (st, _, pb) = send(
        &app,
        Method::PATCH,
        "/api/scan/prefs",
        Some(&ck),
        Some(json!({
            "staging_mode": true,
            "default_location": "Scan Box",
            "default_condition": "Near Mint",
            "sound_enabled": true,
            "high_value_threshold": 10.0
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(serde_json::from_slice::<Value>(&pb).unwrap()["prefs"]["staging_mode"], true);

    // Seed an unidentified capture into review queue directly via CollectionDb, then approve to tray -> commit to collection
    let admin_user = state.db.find_user_by_username("admin").unwrap().unwrap().user;
    let store = state.user_store(&admin_user.id).unwrap();
    let cdb = card_server::collection_db::CollectionDb::open(&store.collection_db()).unwrap();
    let rev = cdb
        .add_review_item("cap-r1", "", "cap-r1.jpg", "Glare", "Sol Rng", "CMM", "410", "regular", "cpu")
        .unwrap();

    // Approve review into staging tray
    let (st, _, ab) = send(
        &app,
        Method::POST,
        &format!("/api/review/{}/approve", rev.id),
        Some(&ck),
        Some(json!({ "card_id": "scry-sol", "finish": "foil", "destination": "tray" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let av: Value = serde_json::from_slice(&ab).unwrap();
    assert_eq!(av["tray_count"], 1);
    assert_eq!(av["review_count"], 0);
    let tray_id = av["tray_item"]["id"].as_i64().unwrap();

    // Bounce tray item back to review -> re-approve directly to collection
    let (st, _, trb) = send(
        &app,
        Method::POST,
        &format!("/api/scan/tray/{tray_id}/to-review"),
        Some(&ck),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let rev2_id = serde_json::from_slice::<Value>(&trb).unwrap()["review"]["id"]
        .as_i64()
        .unwrap();

    let (st, _, _) = send(
        &app,
        Method::POST,
        &format!("/api/review/{rev2_id}/approve"),
        Some(&ck),
        Some(json!({ "card_id": "scry-sol", "location": "Binder 2", "destination": "collection" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Verify Sol Ring is now in Binder 2
    let (_, _, cb) = send(&app, Method::GET, "/api/collection", Some(&ck), None).await;
    let cv: Value = serde_json::from_slice(&cb).unwrap();
    assert_eq!(cv["stats"]["total_cards"], 1);
    assert_eq!(cv["items"][0]["location"], "Binder 2");

    // Admin Vision AI config persists and never leaks plaintext API key
    let (st, _, vb) = send(
        &app,
        Method::PATCH,
        "/api/admin/vision-ai",
        Some(&ck),
        Some(json!({ "enabled": true, "provider": "gemini", "model": "gemini-2.5-flash", "api_key": "secret-test-key" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let vv: Value = serde_json::from_slice(&vb).unwrap();
    assert_eq!(vv["vision_ai"]["enabled"], true);
    assert_eq!(vv["vision_ai"]["has_api_key"], true);
    assert!(vv["vision_ai"].get("api_key").is_none());

    // Vision AI JSON parser extracts wrapped markdown JSON cleanly
    let parsed = card_server::vision_ai::parse_guess_json(
        "```json\n{\"name\":\"Sol Ring\",\"set_code\":\"cmm\",\"collector_number\":\"410\",\"foil\":true}\n```",
    )
    .unwrap();
    assert_eq!(parsed.name, "Sol Ring");
    assert_eq!(parsed.set_code, "CMM");
    assert!(parsed.foil);

    let _ = std::fs::remove_dir_all(&dir);
}
