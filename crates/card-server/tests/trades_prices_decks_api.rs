use axum::body::{to_bytes, Body};
use axum::http::{header, Method, Request, StatusCode};
use card_server::build_router;
use card_server::prices::ShopPriceRow;
use card_server::state::AppState;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::path::Path;
use tower::ServiceExt;

fn seed_catalog(data_dir: &Path) {
    let conn = Connection::open(data_dir.join("cards_database.db")).unwrap();
    conn.execute_batch(
        "CREATE TABLE cards (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            set_code TEXT,
            set_name TEXT,
            collector_number TEXT,
            rarity TEXT,
            type_line TEXT,
            mana_cost TEXT,
            cmc REAL,
            colors TEXT,
            color_identity TEXT,
            oracle_text TEXT,
            price REAL,
            price_foil REAL,
            price_etched REAL,
            price_usd REAL,
            price_usd_foil REAL,
            price_usd_etched REAL,
            price_eur REAL,
            price_eur_foil REAL,
            image_uri TEXT,
            back_image_uri TEXT,
            released_at TEXT,
            oracle_id TEXT,
            frame TEXT,
            border_color TEXT,
            finishes TEXT,
            layout TEXT,
            arena_id INTEGER,
            legalities TEXT
        );",
    )
    .unwrap();
    let insert = |id: &str,
                      name: &str,
                      sc: &str,
                      sn: &str,
                      cn: &str,
                      rar: &str,
                      tl: &str,
                      mc: &str,
                      cmc: f64,
                      ci: &str,
                      usd: f64,
                      eur: f64,
                      leg: &str| {
        conn.execute(
            "INSERT INTO cards
             (id, name, set_code, set_name, collector_number, rarity, type_line, mana_cost, cmc,
              colors, color_identity, oracle_text, price_usd, price_usd_foil, price_usd_etched,
              price_eur, price_eur_foil, image_uri, back_image_uri, legalities)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?10,'',?11,?12,?12,?13,?13,'','',?14)",
            params![id, name, sc, sn, cn, rar, tl, mc, cmc, ci, usd, usd * 2.0, eur, leg],
        )
        .unwrap();
    };
    let std_legal = r#"{"standard":"legal","commander":"legal","modern":"legal","pauper":"legal"}"#;
    let banned_cmd = r#"{"standard":"not_legal","commander":"banned","modern":"not_legal"}"#;
    insert("c-bolt-lea", "Lightning Bolt", "lea", "Alpha", "161", "common", "Instant", "{R}", 1.0, "R", 10.0, 8.5, std_legal);
    insert("c-bolt-m11", "Lightning Bolt", "m11", "Magic 2011", "149", "common", "Instant", "{R}", 1.0, "R", 2.0, 1.5, std_legal);
    insert("c-sol", "Sol Ring", "cmm", "Commander Masters", "410", "uncommon", "Artifact", "{1}", 1.0, "", 1.5, 1.1, r#"{"standard":"not_legal","commander":"legal"}"#);
    insert("c-mtn", "Mountain", "fdn", "Foundations", "279", "common", "Basic Land — Mountain", "", 0.0, "R", 0.1, 0.05, std_legal);
    insert("c-krenko", "Krenko, Mob Boss", "fdn", "Foundations", "204", "rare", "Legendary Creature — Goblin Warrior", "{2}{R}{R}", 4.0, "R", 3.0, 2.2, std_legal);
    insert("c-counter", "Counterspell", "cmm", "Commander Masters", "81", "common", "Instant", "{U}{U}", 2.0, "U", 1.2, 0.9, r#"{"standard":"not_legal","commander":"legal"}"#);
    insert("c-lotus", "Black Lotus", "lea", "Alpha", "232", "rare", "Artifact", "{0}", 0.0, "", 50000.0, 45000.0, banned_cmd);
}

async fn send_req(
    app: &axum::Router,
    method: Method,
    uri: &str,
    cookie: Option<&str>,
    bearer: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value, Option<String>) {
    let mut b = Request::builder().method(method).uri(uri);
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    if let Some(t) = bearer {
        b = b.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    let req = if let Some(v) = body {
        b.header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(v.to_string()))
            .unwrap()
    } else {
        b.body(Body::empty()).unwrap()
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let set_cookie = resp
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.split(';').next().unwrap_or(s).to_string());
    let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    let val: Value = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).to_string()));
    (status, val, set_cookie)
}

#[tokio::test]
async fn section_b_c_d_full_server_workflow() {
    let tmp = std::env::temp_dir().join(format!("card-server-bcd-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    seed_catalog(&tmp);
    let state = AppState::open(&tmp).unwrap();

    // Seed ShopPricesDb with Card Kingdom retail + buylist for Lightning Bolt (m11)
    state
        .shop_prices
        .replace_all(
            &[ShopPriceRow {
                id: "c-bolt-m11".into(),
                cardkingdom: Some(3.25),
                cardkingdom_foil: Some(6.50),
                cardkingdom_etched: None,
                cardkingdom_buy: Some(1.40),
                cardkingdom_buy_foil: Some(3.10),
                cardkingdom_buy_etched: None,
                manapool: Some(2.80),
                manapool_foil: None,
                manapool_etched: None,
            }],
            "2026-12-16",
        )
        .unwrap();

    let app = build_router(state);

    // 1. Bootstrap admin
    let (st, _, cookie) = send_req(
        &app,
        Method::POST,
        "/api/auth/bootstrap",
        None,
        None,
        Some(json!({ "username": "alice", "display_name": "Alice", "password": "password123" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let ck = cookie.unwrap();

    // 2. Add inventory items
    let (st, r1, _) = send_req(
        &app,
        Method::POST,
        "/api/collection",
        Some(&ck),
        None,
        Some(json!({ "card_id": "c-bolt-m11", "quantity": 6, "location": "Red Box" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let bolt_id = r1["item"]["id"].as_i64().unwrap();

    let (st, r2, _) = send_req(
        &app,
        Method::POST,
        "/api/collection",
        Some(&ck),
        None,
        Some(json!({ "card_id": "c-sol", "quantity": 2, "location": "Staples" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let sol_id = r2["item"]["id"].as_i64().unwrap();

    // Verify buylist_usd is surfaced in GET /api/collection
    let (st, col, _) = send_req(&app, Method::GET, "/api/collection?limit=0", Some(&ck), None, None).await;
    assert_eq!(st, StatusCode::OK);
    let bolt_item = col["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"].as_i64() == Some(bolt_id))
        .unwrap();
    assert_eq!(bolt_item["buylist_usd"].as_f64(), Some(1.40));

    // 3. TRADES LIFECYCLE
    // Put 2 copies of Bolt on hold in "FNM Trade"
    let (st, tr_res, _) = send_req(
        &app,
        Method::POST,
        "/api/trades",
        Some(&ck),
        None,
        Some(json!({ "name": "FNM Trade", "ids": [bolt_id], "quantities": { bolt_id.to_string(): 2 } })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let trade_id = tr_res["trade"]["id"].as_i64().unwrap();
    let fp = tr_res["trade"]["fingerprint"].as_str().unwrap().to_string();
    assert_eq!(tr_res["trade"]["total_copies"].as_i64(), Some(2));

    // Held item CANNOT be deleted or reduced below held qty (2)
    let (st, _, _) = send_req(&app, Method::DELETE, &format!("/api/collection/{bolt_id}"), Some(&ck), None, None).await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (st, _, _) = send_req(
        &app,
        Method::PATCH,
        &format!("/api/collection/{bolt_id}"),
        Some(&ck),
        None,
        Some(json!({ "quantity": 1 })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);

    // Wrong fingerprint is rejected on confirm
    let (st, _, _) = send_req(
        &app,
        Method::POST,
        &format!("/api/trades/{trade_id}/confirm"),
        Some(&ck),
        None,
        Some(json!({ "fingerprint": "deadbeef" })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);

    // Valid fingerprint confirms trade, deducts 2 from Bolt (6 -> 4), archives to history
    let (st, conf, _) = send_req(
        &app,
        Method::POST,
        &format!("/api/trades/{trade_id}/confirm"),
        Some(&ck),
        None,
        Some(json!({ "fingerprint": fp })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(conf["trade"]["status"].as_str(), Some("done"));

    let (_, col_after, _) = send_req(&app, Method::GET, "/api/collection?limit=0", Some(&ck), None, None).await;
    let bolt_after = col_after["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"].as_i64() == Some(bolt_id))
        .unwrap();
    assert_eq!(bolt_after["quantity"].as_i64(), Some(4));
    assert_eq!(bolt_after["held_quantity"].as_i64(), Some(0));

    // CSV export of confirmed trade works
    let (st, csv_val, _) = send_req(&app, Method::GET, &format!("/api/trades/{trade_id}/export"), Some(&ck), None, None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(csv_val.as_str().unwrap().contains("Lightning Bolt"));

    // Spare-Card Finder presets
    let (st, sp_buy, _) = send_req(&app, Method::GET, "/api/trades/spares?preset=buylist", Some(&ck), None, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(sp_buy["items"].as_array().unwrap().len(), 1);
    assert_eq!(sp_buy["items"][0]["card_name"].as_str(), Some("Lightning Bolt"));

    let (st, sp_e1, _) = send_req(&app, Method::GET, "/api/trades/spares?preset=extra1", Some(&ck), None, None).await;
    assert_eq!(st, StatusCode::OK);
    let bolt_sp = sp_e1["items"].as_array().unwrap().iter().find(|x| x["card_name"] == "Lightning Bolt").unwrap();
    assert_eq!(bolt_sp["spare_quantity"].as_i64(), Some(3)); // 4 owned - keep 1 = 3 spare

    // 4. IMPORT BATCHES + REMOVAL
    let (st, _, _) = send_req(
        &app,
        Method::POST,
        "/api/collection/import",
        Some(&ck),
        None,
        Some(json!({ "csv": "Quantity,Name,Set Code,Card Number\n3,Mountain,fdn,279\n" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, batches_res, _) = send_req(&app, Method::GET, "/api/collection/batches", Some(&ck), None, None).await;
    assert_eq!(st, StatusCode::OK);
    let batch_name = batches_res["batches"][0]["batch"].as_str().unwrap().to_string();
    assert!(batch_name.starts_with("csv-"));
    let (st, rem_res, _) = send_req(
        &app,
        Method::DELETE,
        &format!("/api/collection/batches/{batch_name}"),
        Some(&ck),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(rem_res["removed_copies"].as_i64(), Some(3));

    // 5. BACKUP DOWNLOAD + UPLOAD / RESTORE
    let (st, bk_res, _) = send_req(&app, Method::POST, "/api/backups", Some(&ck), None, Some(json!({ "note": "pre-edit" }))).await;
    assert_eq!(st, StatusCode::CREATED);
    let bk_id = bk_res["backup"]["id"].as_str().unwrap().to_string();

    // Download: a zip holding the collection (and the Arena collection and photos, when there are)
    let req = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/backups/{bk_id}/download"))
        .header(header::COOKIE, &ck)
        .body(Body::empty())
        .unwrap();
    let dl_resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(dl_resp.status(), StatusCode::OK);
    let sqlite_bytes = to_bytes(dl_resp.into_body(), usize::MAX).await.unwrap();
    assert!(sqlite_bytes.starts_with(b"PK\x03\x04"));
    let names: Vec<String> = zip::ZipArchive::new(std::io::Cursor::new(sqlite_bytes.to_vec()))
        .unwrap()
        .file_names()
        .map(|n| n.unwrap().to_string())
        .collect();
    assert!(names.contains(&"collection.db".to_string()), "{names:?}");

    // Delete Sol Ring, then restore via multipart upload!
    let (st, _, _) = send_req(&app, Method::DELETE, &format!("/api/collection/{sol_id}"), Some(&ck), None, None).await;
    assert_eq!(st, StatusCode::OK);

    let boundary = "----CardBackupBoundary";
    let mut mp = Vec::new();
    mp.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"restore.zip\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes());
    mp.extend_from_slice(&sqlite_bytes);
    mp.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let up_req = Request::builder()
        .method(Method::POST)
        .uri("/api/backups/upload")
        .header(header::COOKIE, &ck)
        .header(header::CONTENT_TYPE, format!("multipart/form-data; boundary={boundary}"))
        .body(Body::from(mp))
        .unwrap();
    let up_resp = app.clone().oneshot(up_req).await.unwrap();
    assert_eq!(up_resp.status(), StatusCode::OK);

    // Sol Ring is back!
    let (_, col_restored, _) = send_req(&app, Method::GET, "/api/collection?limit=0", Some(&ck), None, None).await;
    assert!(col_restored["items"].as_array().unwrap().iter().any(|i| i["card_name"] == "Sol Ring"));

    // 6. PRICE SOURCES & AUTO-SCHEDULES
    let (st, pr_sw, _) = send_req(
        &app,
        Method::POST,
        "/api/admin/prices/source",
        Some(&ck),
        None,
        Some(json!({ "source": "scryfall_eur" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(pr_sw["source"]["currency"].as_str(), Some("EUR"));

    let (st, pr_ck, _) = send_req(
        &app,
        Method::POST,
        "/api/admin/prices/source",
        Some(&ck),
        None,
        Some(json!({ "source": "cardkingdom_usd" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(pr_ck["source"]["id"].as_str(), Some("cardkingdom_usd"));

    let (st, sc_res, _) = send_req(
        &app,
        Method::PATCH,
        "/api/admin/schedules",
        Some(&ck),
        None,
        Some(json!({ "catalog_every_hours": 24, "prices_every_hours": 12, "backup_every_hours": 168 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(sc_res["schedules"]["prices_every_hours"].as_u64(), Some(12));

    // 7. SECTION C: DECK LEGALITY, EXACT_SET & PRECON IDEAS
    let (st, dk_res, _) = send_req(
        &app,
        Method::POST,
        "/api/decks",
        Some(&ck),
        None,
        Some(json!({ "name": "Krenko Test", "format": "commander", "exact_set": true })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let deck_id = dk_res["deck"]["id"].as_i64().unwrap();

    // Add commander (R), an out-of-color-identity card (Counterspell U), a banned card (Black Lotus), and LEA Bolt (we only own M11 Bolt!)
    for (cid, name, qty, board) in [
        ("c-krenko", "Krenko, Mob Boss", 1, "commander"),
        ("c-counter", "Counterspell", 1, "main"),
        ("c-lotus", "Black Lotus", 1, "main"),
        ("c-bolt-lea", "Lightning Bolt", 1, "main"),
    ] {
        let (st, _, _) = send_req(
            &app,
            Method::POST,
            &format!("/api/decks/{deck_id}/cards"),
            Some(&ck),
            None,
            Some(json!({ "card_id": cid, "card_name": name, "quantity": qty, "board": board })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
    }

    let (st, det, _) = send_req(&app, Method::GET, &format!("/api/decks/{deck_id}"), Some(&ck), None, None).await;
    assert_eq!(st, StatusCode::OK);
    let leg = &det["detail"]["legality"];
    assert_eq!(leg["legal"].as_bool(), Some(false));
    let issues_txt = leg["issues"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join(" | ");
    assert!(issues_txt.contains("100 cards"), "expected size issue: {issues_txt}");
    assert!(issues_txt.contains("Counterspell"), "expected color identity issue: {issues_txt}");
    assert!(issues_txt.contains("Black Lotus"), "expected banned issue: {issues_txt}");

    // With exact_set=true, LEA Bolt should show owned_quantity = 0 (we only own M11 Bolt)
    let bolt_dc = det["detail"]["cards"].as_array().unwrap().iter().find(|c| c["card_name"] == "Lightning Bolt").unwrap();
    assert_eq!(bolt_dc["owned_quantity"].as_i64(), Some(0));

    // Toggle exact_set=false -> now M11 Bolt counts as owned!
    let (st, _, _) = send_req(
        &app,
        Method::PATCH,
        &format!("/api/decks/{deck_id}"),
        Some(&ck),
        None,
        Some(json!({ "exact_set": false })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (_, det2, _) = send_req(&app, Method::GET, &format!("/api/decks/{deck_id}"), Some(&ck), None, None).await;
    let bolt_dc2 = det2["detail"]["cards"].as_array().unwrap().iter().find(|c| c["card_name"] == "Lightning Bolt").unwrap();
    assert_eq!(bolt_dc2["owned_quantity"].as_i64(), Some(4));

    // Precon Ideas & 1-click Build Deck
    let (st, ideas, _) = send_req(&app, Method::GET, "/api/decks/ideas?kind=paper&format=pauper", Some(&ck), None, None).await;
    assert_eq!(st, StatusCode::OK);
    let precon_id = ideas["ideas"][0]["id"].as_str().unwrap().to_string();
    assert!(ideas["ideas"][0]["owned_cards"].as_i64().unwrap() >= 4); // owns 4 Bolts

    let (st, built, _) = send_req(
        &app,
        Method::POST,
        "/api/decks/from-precon",
        Some(&ck),
        None,
        Some(json!({ "precon_id": precon_id })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert!(built["detail"]["cards"].as_array().unwrap().len() >= 5);

    // 8. SECTION D: PER-USER API TOKENS (READ-ONLY vs WRITE + REVOCATION)
    let (st, ro_tok_res, _) = send_req(
        &app,
        Method::POST,
        "/api/api-tokens",
        Some(&ck),
        None,
        Some(json!({ "label": "RO MCP", "allow_writes": false })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let ro_tok = ro_tok_res["token"].as_str().unwrap().to_string();

    // Read-only token can read decks & collection
    let (st, _, _) = send_req(&app, Method::GET, "/api/decks", None, Some(&ro_tok), None).await;
    assert_eq!(st, StatusCode::OK);
    // Read-only token CANNOT create a deck (403) or hit admin routes (403)
    let (st, _, _) = send_req(
        &app,
        Method::POST,
        "/api/decks",
        None,
        Some(&ro_tok),
        Some(json!({ "name": "Blocked", "format": "casual" })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _, _) = send_req(&app, Method::GET, "/api/admin/users", None, Some(&ro_tok), None).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    // ... but may start the "What can I build?" commanders search (it writes nothing of the
    // user's: card-mcp's what_can_i_build); not the other one, nor a path that merely starts so
    let (st, _, _) = send_req(&app, Method::POST, "/api/decks/ideas/commanders", None, Some(&ro_tok), Some(json!({ "stop": true }))).await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _) = send_req(&app, Method::POST, "/api/decks/ideas/card", None, Some(&ro_tok), Some(json!({ "stop": true }))).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _, _) = send_req(&app, Method::POST, "/api/decks/ideas/commanders/x", None, Some(&ro_tok), Some(json!({}))).await;
    assert_ne!(st, StatusCode::OK);

    // Write-enabled token CAN create a deck, STILL cannot hit admin routes
    let (st, rw_tok_res, _) = send_req(
        &app,
        Method::POST,
        "/api/api-tokens",
        Some(&ck),
        None,
        Some(json!({ "label": "RW MCP", "allow_writes": true })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let rw_tok = rw_tok_res["token"].as_str().unwrap().to_string();
    let rw_tok_id = rw_tok_res["info"]["id"].as_str().unwrap().to_string();

    let (st, _, _) = send_req(
        &app,
        Method::POST,
        "/api/decks",
        None,
        Some(&rw_tok),
        Some(json!({ "name": "MCP Created", "format": "standard" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (st, _, _) = send_req(&app, Method::GET, "/api/admin/users", None, Some(&rw_tok), None).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    // ... and changes decks only: the collection, shares, backups, trades stay read-only to it
    for (method, uri, body) in [
        (Method::POST, "/api/collection", json!({ "card_name": "Lightning Bolt", "quantity": 1 })),
        (Method::POST, "/api/collection/bulk", json!({ "action": "delete", "ids": [1] })),
        (Method::POST, "/api/collection/import", json!({ "csv": "Name,Quantity\nLightning Bolt,1\n" })),
        (Method::POST, "/api/shares", json!({ "scope": "collection" })),
        (Method::POST, "/api/backups", json!({})),
        (Method::POST, "/api/trades", json!({ "name": "x" })),
    ] {
        let (st, body, _) = send_req(&app, method.clone(), uri, None, Some(&rw_tok), Some(body)).await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{method} {uri}: {body}");
    }
    // A deck's cards still change
    let (_, decks, _) = send_req(&app, Method::GET, "/api/decks", None, Some(&rw_tok), None).await;
    let did = decks["decks"].as_array().unwrap().iter().find(|d| d["name"] == "MCP Created").unwrap()["id"].as_i64().unwrap();
    let (st, body, _) = send_req(
        &app,
        Method::POST,
        &format!("/api/decks/{did}/cards"),
        None,
        Some(&rw_tok),
        Some(json!({ "card_name": "Lightning Bolt", "quantity": 1, "board": "main" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{body}");

    // Revoking immediately invalidates token
    let (st, _, _) = send_req(&app, Method::DELETE, &format!("/api/api-tokens/{rw_tok_id}"), Some(&ck), None, None).await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _) = send_req(&app, Method::GET, "/api/decks", None, Some(&rw_tok), None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    let _ = std::fs::remove_dir_all(&tmp);
}
