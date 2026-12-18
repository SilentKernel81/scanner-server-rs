use card_mcp::api::ScannerApi;
use card_mcp::protocol::run_stdio;
use card_server::auth::{generate_token, hash_password, hash_token};
use card_server::build_router;
use card_server::collection_db::{AddInventoryInput, CollectionDb, CreateDeckInput, UpsertDeckCardInput};
use card_server::prices;
use card_server::state::AppState;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::path::Path;
use tokio::net::TcpListener;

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
    let std_legal = r#"{"standard":"legal","commander":"legal","modern":"legal","pauper":"legal"}"#;
    conn.execute(
        "INSERT INTO cards
         (id, name, set_code, set_name, collector_number, rarity, type_line, mana_cost, cmc,
          colors, color_identity, oracle_text, price_usd, price_eur, image_uri, back_image_uri, legalities)
         VALUES ('c-bolt','Lightning Bolt','m11','Magic 2011','149','common','Instant','{R}',1.0,'R','R',
                 'Lightning Bolt deals 3 damage to any target.',2.5,1.8,'','',?1)",
        params![std_legal],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO cards
         (id, name, set_code, set_name, collector_number, rarity, type_line, mana_cost, cmc,
          colors, color_identity, oracle_text, price_usd, price_eur, image_uri, back_image_uri, legalities)
         VALUES ('c-mtn','Mountain','fdn','Foundations','279','common','Basic Land — Mountain','',0.0,'R','R',
                 '',0.1,0.05,'','',?1)",
        params![std_legal],
    )
    .unwrap();
}

async fn run_mcp_session(api: ScannerApi, allow_writes: bool, requests: &[Value]) -> Vec<Value> {
    let mut input = String::new();
    for r in requests {
        input.push_str(&r.to_string());
        input.push('\n');
    }
    let mut output = Vec::new();
    run_stdio(api, allow_writes, input.as_bytes(), &mut output)
        .await
        .unwrap();
    let out_str = String::from_utf8(output).unwrap();
    out_str
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .collect()
}

#[tokio::test]
async fn mcp_stdio_end_to_end_readonly_and_writes() {
    let tmp = std::env::temp_dir().join(format!("card-mcp-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    seed_catalog(&tmp);

    let state = AppState::open(&tmp).unwrap();
    let pw = hash_password("password123").unwrap();
    let user = state.db.bootstrap_first_admin("alice", "Alice", &pw).unwrap();
    let store = state.user_store(&user.id).unwrap();
    let cdb = CollectionDb::open(&store.collection_db()).unwrap();
    cdb.add_inventory(
        &AddInventoryInput {
            game: None,
            card_id: Some("c-bolt".into()),
            card_name: None,
            set_name: None,
            set_code: None,
            card_number: None,
            rarity: None,
            type_line: None,
            mana_cost: None,
            colors: None,
            color_identity: None,
            price_usd: None,
            quantity: Some(4),
            condition: None,
            finish: None,
            location: Some("Binder".into()),
            tags: None,
        },
        &state.cards_db,
    )
    .unwrap();
    let dk = cdb
        .create_deck(&CreateDeckInput {
            game: None,
            name: "Red Burn".into(),
            format: Some("standard".into()),
            notes: None,
            kind: None,
            exact_set: None,
        })
        .unwrap();
    cdb.upsert_deck_card(
        dk.id,
        &UpsertDeckCardInput {
            card_id: Some("c-bolt".into()),
            card_name: "Lightning Bolt".into(),
            quantity: Some(4),
            board: Some("main".into()),
        },
        &state.cards_db,
    )
    .unwrap();

    // Create a read-only token and a write-enabled token
    let ro_raw = format!("csapi_{}", generate_token());
    state
        .db
        .create_api_token(&hash_token(&ro_raw), &user.id, "RO", false)
        .unwrap();
    let rw_raw = format!("csapi_{}", generate_token());
    state
        .db
        .create_api_token(&hash_token(&rw_raw), &user.id, "RW", true)
        .unwrap();

    // Start real HTTP server on ephemeral port
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let db_for_currency = state.db.clone();
    let router = build_router(state);
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let base_url = format!("http://{addr}");

    // 1. Read-only MCP session
    let ro_api = ScannerApi::new(&base_url, Some(ro_raw)).unwrap();
    let resps = run_mcp_session(
        ro_api.clone(),
        false,
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"list_decks","arguments":{}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"collection_summary","arguments":{}}}),
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"propose_deck_changes","arguments":{"deck":"Red Burn","add":[{"name":"Lightning Bolt","quantity":1}]}}}),
            json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"what_can_i_build","arguments":{"format":"pauper"}}}),
        ],
    )
    .await;

    assert_eq!(resps.len(), 6); // notification produced no response
    assert_eq!(resps[0]["result"]["serverInfo"]["name"], "card-mcp");
    let tool_names: Vec<&str> = resps[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(tool_names.len(), 12);
    assert!(tool_names.contains(&"suggest_for_deck"));
    assert!(!tool_names.contains(&"create_deck"));

    // list_decks + prices_in USD
    assert_eq!(resps[2]["result"]["isError"], false);
    assert_eq!(resps[2]["result"]["structuredContent"]["prices_in"], "USD");
    assert_eq!(resps[2]["result"]["structuredContent"]["decks"][0]["name"], "Red Burn");

    // collection_summary
    assert_eq!(resps[3]["result"]["structuredContent"]["total_cards"], 4);

    // propose_deck_changes flags 5th Lightning Bolt copy!
    let probs = resps[4]["result"]["structuredContent"]["problems"]
        .as_array()
        .unwrap();
    assert!(!probs.is_empty(), "expected 5-copy problem");

    // what_can_i_build returns scored precons
    assert!(!resps[5]["result"]["structuredContent"]["ideas"].as_array().unwrap().is_empty());

    // Switch server price source to EUR -> MCP automatically annotates prices_in="EUR"!
    prices::save_price_source(&db_for_currency, "scryfall_eur").unwrap();
    let eur_resps = run_mcp_session(
        ro_api,
        false,
        &[json!({"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"list_decks","arguments":{}}})],
    )
    .await;
    assert_eq!(eur_resps[0]["result"]["structuredContent"]["prices_in"], "EUR");

    // 2. Write-enabled MCP session (--allow-deck-writes)
    let rw_api = ScannerApi::new(&base_url, Some(rw_raw)).unwrap();
    let wr_resps = run_mcp_session(
        rw_api,
        true,
        &[
            json!({"jsonrpc":"2.0","id":20,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":21,"method":"tools/call","params":{"name":"create_deck","arguments":{"name":"MCP Burn","deck_format":"standard","cards":[{"name":"Lightning Bolt","quantity":4},{"name":"Mountain","quantity":20}]}}}),
            json!({"jsonrpc":"2.0","id":22,"method":"tools/call","params":{"name":"rename_deck","arguments":{"deck":"MCP Burn","name":"MCP Burn v2","notes":"Built via Rust MCP"}}}),
            json!({"jsonrpc":"2.0","id":23,"method":"tools/call","params":{"name":"change_deck","arguments":{"deck":"MCP Burn v2","add":[{"name":"Lightning Bolt","quantity":1}]}}}),
        ],
    )
    .await;

    let rw_tools: Vec<&str> = wr_resps[0]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(rw_tools.len(), 15);
    assert!(rw_tools.contains(&"create_deck"));
    assert_eq!(wr_resps[1]["result"]["structuredContent"]["created"], true);
    assert_eq!(wr_resps[2]["result"]["structuredContent"]["deck"]["name"], "MCP Burn v2");
    // Adding a 5th Bolt is refused without allow_problems=true!
    assert_eq!(wr_resps[3]["result"]["structuredContent"]["changed"], false);

    srv.abort();
    let _ = std::fs::remove_dir_all(&tmp);
}

/// `suggest_for_deck` through the real server, against a stand-in EDHREC (no real network):
/// owned copies, the other decks playing a card, `owned_only`, and `also_in_decks` on get_deck.
#[tokio::test]
async fn mcp_suggest_for_deck() {
    let tmp = std::env::temp_dir().join(format!("card-mcp-suggest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    seed_catalog(&tmp);
    let conn = Connection::open(tmp.join("cards_database.db")).unwrap();
    for (id, name, tl) in [
        ("c-krenko", "Krenko, Mob Boss", "Legendary Creature — Goblin Warrior"),
        ("c-chief", "Goblin Chieftain", "Creature — Goblin"),
    ] {
        conn.execute(
            "INSERT INTO cards (id, name, set_code, rarity, type_line, mana_cost, price_usd, image_uri, legalities)
             VALUES (?1, ?2, 'tst', 'rare', ?3, '{R}', 3.0, '', '{}')",
            params![id, name, tl],
        )
        .unwrap();
    }
    drop(conn);

    // The stand-in EDHREC page (EDHREC's shape: container.json_dict.cardlists[].cardviews[])
    let page = json!({"container": {"json_dict": {"cardlists": [{"header": "Top Cards", "cardviews": [
        {"name": "Lightning Bolt", "num_decks": 60, "potential_decks": 100, "synergy": 0.05},
        {"name": "Goblin Chieftain", "num_decks": 40, "potential_decks": 100, "synergy": 0.31},
        {"name": "Krenko, Mob Boss", "num_decks": 100, "potential_decks": 100, "synergy": 0.0}
    ]}]}}});
    let edhrec = axum::Router::new().route(
        "/commanders/krenko-mob-boss.json",
        axum::routing::get(move || {
            let page = page.clone();
            async move { axum::Json(page) }
        }),
    );
    let site = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let site_addr = site.local_addr().unwrap();
    let site_srv = tokio::spawn(async move { axum::serve(site, edhrec).await.unwrap() });

    let mut state = AppState::open(&tmp).unwrap();
    state.recommend = std::sync::Arc::new(card_server::recommendations::Recommendations::with_sites(
        &tmp,
        card_server::recommendations::Sites {
            edhrec: format!("http://{site_addr}"),
            archidekt: format!("http://{site_addr}/a"),
            moxfield: format!("http://{site_addr}/m"),
            mtgjson: format!("http://{site_addr}/j"),
        },
        std::time::Duration::ZERO,
    ));
    let pw = hash_password("password123").unwrap();
    let user = state.db.bootstrap_first_admin("alice", "Alice", &pw).unwrap();
    let store = state.user_store(&user.id).unwrap();
    let cdb = CollectionDb::open(&store.collection_db()).unwrap();
    Connection::open(store.collection_db())
        .unwrap()
        .execute(
            "INSERT INTO inventory (game, card_name, set_name, quantity, timestamp) VALUES ('mtg', 'Lightning Bolt', 'M11', 4, '2026-12-18 10:00:00')",
            [],
        )
        .unwrap();
    for (deck, cards) in [
        ("Krenko", vec![("Krenko, Mob Boss", "commander")]),
        ("Red Burn", vec![("Lightning Bolt", "main")]),
    ] {
        let dk = cdb
            .create_deck(&CreateDeckInput {
                game: None,
                name: deck.into(),
                format: Some("commander".into()),
                notes: None,
                kind: None,
                exact_set: None,
            })
            .unwrap();
        for (name, board) in cards {
            cdb.upsert_deck_card(
                dk.id,
                &UpsertDeckCardInput { card_id: None, card_name: name.into(), quantity: Some(1), board: Some(board.into()) },
                &state.cards_db,
            )
            .unwrap();
        }
    }
    let raw = format!("csapi_{}", generate_token());
    state.db.create_api_token(&hash_token(&raw), &user.id, "RO", false).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = build_router(state);
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let api = ScannerApi::new(&format!("http://{addr}"), Some(raw)).unwrap();
    let r = run_mcp_session(
        api,
        false,
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"suggest_for_deck","arguments":{"deck":"Krenko"}}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"suggest_for_deck","arguments":{"deck":"Krenko","owned_only":true}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"suggest_for_deck","arguments":{"deck":"Red Burn"}}}),
        ],
    )
    .await;
    let all = &r[0]["result"]["structuredContent"];
    assert_eq!(r[0]["result"]["isError"], false, "{}", r[0]);
    assert_eq!(all["edhrec_decks"], 100);
    let cards = all["categories"][0]["cards"].as_array().unwrap();
    assert_eq!(cards.len(), 2, "the commander itself is in the deck: {all}");
    assert_eq!(cards[0]["name"], "Lightning Bolt");
    assert_eq!(cards[0]["owned"], 4);
    assert_eq!(cards[0]["inclusion_percent"], 60);
    assert_eq!(cards[0]["also_in_decks"], json!(["Red Burn"]));
    assert_eq!(cards[1]["name"], "Goblin Chieftain");
    assert_eq!(cards[1]["owned"], 0);
    assert_eq!(cards[1]["price"], 3.0);
    assert!(cards[1].get("also_in_decks").is_none());
    let owned = r[1]["result"]["structuredContent"]["categories"][0]["cards"].as_array().unwrap();
    assert_eq!(owned.len(), 1, "owned_only");
    assert_eq!(r[2]["result"]["structuredContent"]["message"], "Choose a commander to get suggestions");

    srv.abort();
    site_srv.abort();
    let _ = std::fs::remove_dir_all(&tmp);
}
