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

async fn run_mcp_session(api: ScannerApi, allow_writes: impl Into<card_mcp::tools::Access>, requests: &[Value]) -> Vec<Value> {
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
            location: None,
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
            json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"what_can_i_build","arguments":{"kind":"precons","format":"pauper"}}}),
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
    assert!(!resps[5]["result"]["structuredContent"]["best"].as_array().unwrap().is_empty());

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
                location: None,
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
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"suggest_for_deck","arguments":{"deck":"Krenko","only_owned":true}}}),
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
    let legacy = r[2]["result"]["structuredContent"]["categories"][0]["cards"].as_array().unwrap();
    assert_eq!(legacy.len(), 1, "only_owned, the legacy tool's name");
    assert_eq!(r[3]["result"]["structuredContent"]["message"], "Choose a commander to get suggestions");

    srv.abort();
    site_srv.abort();
    let _ = std::fs::remove_dir_all(&tmp);
}

/// The tools that ask the server's searches, through the real server on card data written by the
/// catalog update, with a read-only token (an assistant's), against a stand-in EDHREC:
/// - search_cards: the decks page's search (every card, one per name; mana value, mana made,
///   popularity, pages and `more`; owned_only, the default, the user's copies; Arena), with
///   the card's facts (power_toughness, loyalty, produces, game_changer);
/// - suggest_for_deck's `only_owned` (the legacy name) beside `owned_only`;
/// - what_can_i_build kind='commanders': the server's run, started by a read-only token, waited for.
#[tokio::test]
async fn mcp_card_search_and_commanders() {
    let tmp = std::env::temp_dir().join(format!("card-mcp-search-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let card = |id: &str, name: &str, extra: Value| -> Value {
        let mut c = json!({"id": id, "name": name, "set": "tst", "set_name": "Test", "collector_number": id, "rarity": "common",
            "type_line": "Creature — Goblin", "mana_cost": "{R}", "cmc": 1.0, "colors": ["R"], "color_identity": ["R"],
            "legalities": {"commander": "legal", "modern": "legal"}, "games": ["paper", "arena"], "finishes": ["nonfoil"],
            "released_at": "2020-01-01", "prices": {"usd": "1.00"}});
        for (k, v) in extra.as_object().unwrap() {
            c[k] = v.clone();
        }
        c
    };
    let cards: Vec<card_server::scryfall::ScryfallCard> = serde_json::from_value(json!([
        card("krenko", "Krenko, Mob Boss", json!({"type_line": "Legendary Creature — Goblin Warrior", "cmc": 4.0, "power": "3", "toughness": "3", "rarity": "rare", "edhrec_rank": 300})),
        card("chief", "Goblin Chieftain", json!({"cmc": 3.0, "power": "2", "toughness": "2", "edhrec_rank": 900, "prices": {"usd": "0.50"}})),
        card("elves", "Llanowar Elves", json!({"colors": ["G"], "color_identity": ["G"], "type_line": "Creature — Elf Druid", "produced_mana": ["G"], "edhrec_rank": 50, "power": "1", "toughness": "1"})),
        card("ring", "Sol Ring", json!({"type_line": "Artifact", "colors": [], "color_identity": [], "produced_mana": ["C"], "edhrec_rank": 1, "game_changer": true, "games": ["paper"], "legalities": {"commander": "legal"}})),
        card("chandra", "Chandra, Torch of Defiance", json!({"type_line": "Legendary Planeswalker — Chandra", "cmc": 4.0, "loyalty": "4", "rarity": "mythic"})),
        card("hoof", "Craterhoof Behemoth", json!({"colors": ["G"], "color_identity": ["G"], "cmc": 8.0, "rarity": "mythic", "type_line": "Creature — Beast",
            "legalities": {"commander": "legal", "historic": "legal"}})),
    ]))
    .unwrap();
    card_server::scryfall::write_cards_db_atomic(&tmp.join("cards_database.db"), &cards, None).unwrap();

    let page = json!({"container": {"json_dict": {"cardlists": [{"header": "Top Cards", "cardviews": [
        {"name": "Goblin Chieftain", "num_decks": 80, "potential_decks": 100, "synergy": 0.3},
        {"name": "Sol Ring", "num_decks": 20, "potential_decks": 100, "synergy": 0.0}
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
    drop(cdb);
    let conn = Connection::open(store.collection_db()).unwrap();
    for (id, name, qty) in [("krenko", "Krenko, Mob Boss", 1), ("chief", "Goblin Chieftain", 2), ("elves", "Llanowar Elves", 3), ("chandra", "Chandra, Torch of Defiance", 1)] {
        conn.execute(
            "INSERT INTO inventory (game, card_id, card_name, set_name, quantity, timestamp) VALUES ('mtg', ?1, ?2, 'Test', ?3, '2026-12-19 10:00:00')",
            params![id, name, qty],
        )
        .unwrap();
    }
    drop(conn);
    let arena = Connection::open(store.root.join("arena_inventory.db")).unwrap();
    arena.execute_batch("CREATE TABLE inventory (id INTEGER PRIMARY KEY, card_name TEXT, quantity INTEGER); INSERT INTO inventory (card_name, quantity) VALUES ('Craterhoof Behemoth', 1);").unwrap();
    drop(arena);
    let raw = format!("csapi_{}", generate_token());
    state.db.create_api_token(&hash_token(&raw), &user.id, "RO", false).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = build_router(state);
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let api = ScannerApi::new(&format!("http://{addr}"), Some(raw)).unwrap();
    let call = |id: i64, name: &str, args: Value| json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}});
    let r = run_mcp_session(
        api,
        false,
        &[
            call(1, "search_cards", json!({})),
            call(2, "search_cards", json!({"owned_only": false, "produces": "G"})),
            call(3, "search_cards", json!({"owned_only": false, "cmc": 7})),
            call(4, "search_cards", json!({"owned_only": false, "sort": "popularity", "limit": 2})),
            call(5, "search_cards", json!({"owned_only": false, "sort": "popularity", "limit": 2, "offset": 4})),
            call(6, "search_cards", json!({"collection": "arena"})),
            call(7, "search_cards", json!({"owned_only": false, "identity": "", "with_card_text": true})),
            call(8, "what_can_i_build", json!({"kind": "commanders", "wait_seconds": 20})),
            call(9, "what_can_i_build", json!({"kind": "lands"})),
        ],
    )
    .await;
    let out = |i: usize| -> &Value {
        assert_eq!(r[i]["result"]["isError"], false, "{}", r[i]);
        &r[i]["result"]["structuredContent"]
    };
    let names = |i: usize| -> Vec<String> { out(i)["cards"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap().to_string()).collect() };

    // Owned only by default, with the facts of each card
    let owned = out(0);
    assert_eq!((owned["collection"].as_str(), owned["format"].as_str(), owned["owned_only"].as_bool()), (Some("paper"), Some("any"), Some(true)));
    assert_eq!(names(0), ["Chandra, Torch of Defiance", "Goblin Chieftain", "Krenko, Mob Boss", "Llanowar Elves"]);
    let chief = &owned["cards"][1];
    assert_eq!((chief["owned"].as_i64(), chief["power_toughness"].as_str(), chief["price"].as_f64()), (Some(2), Some("2/2"), Some(0.5)));
    assert_eq!((chief["cost"].as_str(), chief["identity"].as_str(), chief["type"].as_str()), (Some("{R}"), Some("R"), Some("Creature — Goblin")));
    assert!(chief.get("text").is_none() && chief.get("produces").is_none() && chief.get("loyalty").is_none());
    assert_eq!(owned["cards"][0]["loyalty"], "4");
    assert_eq!(owned["cards"][3]["produces"], "G");
    // Mana made, mana value (7: seven or more), popularity, pages
    assert_eq!(names(1), ["Llanowar Elves"]);
    assert_eq!(names(2), ["Craterhoof Behemoth"]);
    assert_eq!((names(3), out(3)["more"].as_bool()), (vec!["Sol Ring".to_string(), "Llanowar Elves".to_string()], Some(true)));
    assert_eq!(out(3)["cards"][0]["game_changer"], true);
    assert_eq!(out(3)["cards"][0]["produces"], "C");
    assert_eq!((names(4), out(4)["more"].as_bool(), out(4)["offset"].as_u64()), (vec!["Chandra, Torch of Defiance".to_string(), "Craterhoof Behemoth".to_string()], Some(false), Some(4)));
    // Arena: the Arena collection, no prices
    assert_eq!(names(5), ["Craterhoof Behemoth"]);
    assert!(out(5)["cards"][0].get("price").is_none());
    // Colourless only, with the rules text
    assert_eq!(names(6), ["Sol Ring"]);
    assert_eq!(out(6)["cards"][0]["text"], "");

    // The commanders run: Krenko (owned, legendary) ranked by its EDHREC deck; Chandra is no creature
    let built = out(7);
    assert_eq!((built["kind"].as_str(), built["running"].as_bool(), built["checked"].as_u64(), built["of"].as_u64()), (Some("commanders"), Some(false), Some(1), Some(1)), "{built}");
    assert_eq!(built["best"][0]["name"], "Krenko, Mob Boss");
    assert_eq!((built["best"][0]["owned"].as_i64(), built["best"][0]["total"].as_i64(), built["best"][0]["fit"].as_i64()), (Some(1), Some(2), Some(80)));
    assert_eq!(r[8]["result"]["isError"], true, "an unknown kind: {}", r[8]);

    srv.abort();
    site_srv.abort();
    let _ = std::fs::remove_dir_all(&tmp);
}

/// The paper side of a user's collection.db: inventory rows, and the paper decks with their cards
fn paper_snapshot(db: &Path) -> String {
    let c = Connection::open(db).unwrap();
    let mut out = String::new();
    for sql in [
        "SELECT id, card_name, card_id, quantity, location FROM inventory ORDER BY id",
        "SELECT id, name, format, kind, updated_at FROM decks WHERE kind != 'arena' ORDER BY id",
        "SELECT dc.deck_id, dc.card_name, dc.quantity, dc.board FROM deck_cards dc JOIN decks d ON d.id = dc.deck_id WHERE d.kind != 'arena' ORDER BY dc.id",
    ] {
        let mut st = c.prepare(sql).unwrap();
        let n = st.column_count();
        let rows = st
            .query_map([], |r| {
                Ok((0..n)
                    .map(|i| format!("{:?}", r.get::<_, rusqlite::types::Value>(i).unwrap()))
                    .collect::<Vec<_>>()
                    .join("|"))
            })
            .unwrap();
        for row in rows {
            out.push_str(&row.unwrap());
            out.push('\n');
        }
        out.push_str("--\n");
    }
    out
}

fn write_export(dir: &Path, exported: &str, cards: Value, decks: Option<Value>, pad: usize) {
    std::fs::create_dir_all(dir).unwrap();
    let col = json!({
        "export_date": exported,
        "inventory": { "WildCardCommons": 12, "WildCardUnCommons": 15, "WildCardRares": 6, "WildCardMythics": 5, "Gold": 13600, "Gems": 3030 },
        "cards": cards,
        // past axum's default 2 MB body limit when asked
        "padding": "x".repeat(pad),
    });
    std::fs::write(dir.join("mtga_collection.json"), col.to_string()).unwrap();
    if let Some(d) = decks {
        std::fs::write(dir.join("mtga_decks.json"), d.to_string()).unwrap();
    }
}

/// import_arena: only with --allow-arena-import; a preview changes nothing; the import replaces the
/// Arena collection through the real route (a file over 2 MB), never the paper collection or paper
/// decks; an older export, an empty one, one with no known card, a missing file and a read-only token
/// are refused; with_decks replaces the Arena decks (one made here too), never the paper ones.
#[tokio::test]
async fn mcp_import_arena() {
    use card_mcp::tools::Access;
    let tmp = std::env::temp_dir().join(format!("card-mcp-arena-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let data = tmp.join("data");
    std::fs::create_dir_all(&data).unwrap();
    seed_catalog(&data);

    let state = AppState::open(&data).unwrap();
    let pw = hash_password("password123").unwrap();
    let user = state.db.bootstrap_first_admin("alice", "Alice", &pw).unwrap();
    let store = state.user_store(&user.id).unwrap();
    let cdb = CollectionDb::open(&store.collection_db()).unwrap();
    cdb.add_inventory(
        &AddInventoryInput {
            game: None, card_id: Some("c-bolt".into()), card_name: None, set_name: None, set_code: None,
            card_number: None, rarity: None, type_line: None, mana_cost: None, colors: None,
            color_identity: None, price_usd: None, quantity: Some(4), condition: None, finish: None,
            location: Some("Binder".into()), tags: None,
        },
        &state.cards_db,
    )
    .unwrap();
    for (name, kind) in [("Red Burn", "paper"), ("Made Here", "arena")] {
        let dk = cdb
            .create_deck(&CreateDeckInput {
                game: None, name: name.into(), format: Some("standard".into()), notes: None,
                kind: Some(kind.into()), exact_set: None, location: None,
            })
            .unwrap();
        cdb.upsert_deck_card(
            dk.id,
            &UpsertDeckCardInput { card_id: Some("c-bolt".into()), card_name: "Lightning Bolt".into(), quantity: Some(4), board: Some("main".into()) },
            &state.cards_db,
        )
        .unwrap();
    }
    let paper_before = paper_snapshot(&store.collection_db());

    let ro_raw = format!("csapi_{}", generate_token());
    state.db.create_api_token(&hash_token(&ro_raw), &user.id, "RO", false).unwrap();
    let rw_raw = format!("csapi_{}", generate_token());
    state.db.create_api_token(&hash_token(&rw_raw), &user.id, "RW", true).unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = build_router(state);
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let base_url = format!("http://{addr}");

    let cards = json!([
        { "name": "Lightning Bolt", "set": "M11", "collector_number": "149", "count": 3, "rarity": "common" },
        { "name": "Mountain", "set": "XXX", "collector_number": "1", "count": 2 },
        { "name": "A-Lightning Bolt", "set": "M11", "collector_number": "149", "count": 1, "rebalanced": true },
        { "name": "Card Nobody Printed", "count": 1 }
    ]);
    let decks = json!({ "decks": [ { "id": "arena-1", "name": "Mono Red", "format": "Standard",
        "deck": [ { "name": "Lightning Bolt", "set": "M11", "collector_number": "149", "count": 4 }, { "name": "Mountain", "count": 20 } ] } ] });
    let new_dir = tmp.join("new");
    write_export(&new_dir, "2026-12-19T18:22:27.010513", cards.clone(), Some(decks), 3 * 1024 * 1024);
    let old_dir = tmp.join("old");
    write_export(&old_dir, "2026-09-18T10:00:00", json!([{ "name": "Mountain", "count": 1 }]), None, 0);
    let empty_dir = tmp.join("empty");
    write_export(&empty_dir, "2026-12-20T10:00:00", json!([]), None, 0);
    let unknown_dir = tmp.join("unknown");
    write_export(&unknown_dir, "2026-12-20T10:00:00", json!([{ "name": "Card Nobody Printed", "count": 2 }]), None, 0);
    // a file of another name in the folder is never read: only the exporter's two names
    let other_dir = tmp.join("other");
    std::fs::create_dir_all(&other_dir).unwrap();
    std::fs::write(other_dir.join("secret.json"), r#"{"cards":[{"name":"Mountain","count":1}]}"#).unwrap();

    let call = |id: i64, args: Value| {
        json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"import_arena","arguments":args}})
    };
    let s = |p: &Path| p.display().to_string();
    let arena_cards = |api: ScannerApi| async move { api.get("/api/arena").await.unwrap()["arena"]["cards"].as_i64().unwrap() };
    let rw_api = ScannerApi::new(&base_url, Some(rw_raw)).unwrap();

    // Off by default: no tool, refused if called
    let off = run_mcp_session(
        rw_api.clone(),
        true,
        &[json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}), call(2, json!({"folder": s(&new_dir), "confirm": true}))],
    )
    .await;
    assert!(!off[0]["result"]["tools"].as_array().unwrap().iter().any(|t| t["name"] == "import_arena"));
    assert_eq!(off[1]["result"]["isError"], true);
    assert!(off[1]["result"]["content"][0]["text"].as_str().unwrap().contains("--allow-arena-import"));
    assert_eq!(arena_cards(rw_api.clone()).await, 0);

    let on = Access { deck_writes: false, arena_import: true, arena_folder: Some(new_dir.clone()) };
    let r = run_mcp_session(
        rw_api.clone(),
        on.clone(),
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            // the folder it was started with; no confirm: a preview
            call(3, json!({})),
        ],
    )
    .await;
    assert!(r[0]["result"]["instructions"].as_str().unwrap().contains("import_arena"));
    let tools = r[1]["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().any(|t| t["name"] == "import_arena"));
    assert!(!tools.iter().any(|t| t["name"] == "create_deck"));
    let p = &r[2]["result"]["structuredContent"];
    assert_eq!(p["preview"], true, "{p}");
    assert_eq!(p["changed"], false);
    assert_eq!(p["export"]["cards"], 6); // 3 + 2 + 1 unknown, the rebalanced copy not
    assert_eq!(p["export"]["wildcards"]["mythic"], 5);
    assert_eq!(p["now"]["cards"], 0);
    assert_eq!(arena_cards(rw_api.clone()).await, 0, "a preview changes nothing");

    // The import, the collection file over 2 MB
    let r = run_mcp_session(rw_api.clone(), on.clone(), &[call(4, json!({"confirm": true}))]).await;
    let d = &r[0]["result"]["structuredContent"];
    assert_eq!(r[0]["result"]["isError"], false, "{}", r[0]);
    assert_eq!(d["changed"], true);
    assert_eq!(d["after"]["cards"], 5);
    assert_eq!(d["after"]["wildcards"]["rare"], 6);
    assert_eq!(d["after"]["gems"], 3030);
    assert_eq!(d["rebalanced_skipped"], 1);
    assert_eq!(d["unknown"], json!(["Card Nobody Printed"]));
    assert!(d.get("decks_imported").is_none());
    assert_eq!(paper_snapshot(&store.collection_db()), paper_before, "paper untouched");
    let made_here_kept = rw_api.get("/api/decks").await.unwrap()["decks"].as_array().unwrap().iter().any(|d| d["name"] == "Made Here");
    assert!(made_here_kept, "without with_decks the Arena decks stay");

    // Refusals, each changing nothing
    let r = run_mcp_session(
        rw_api.clone(),
        on.clone(),
        &[
            call(5, json!({"folder": s(&old_dir), "confirm": true})),
            call(6, json!({"folder": s(&empty_dir), "confirm": true})),
            call(7, json!({"folder": s(&unknown_dir), "confirm": true})),
            call(8, json!({"folder": s(&other_dir), "confirm": true})),
            call(9, json!({"folder": s(&old_dir), "confirm": true, "with_decks": true, "allow_older": true})),
        ],
    )
    .await;
    let text = |i: usize| r[i]["result"]["content"][0]["text"].as_str().unwrap().to_string();
    for i in 0..5 {
        assert_eq!(r[i]["result"]["isError"], true, "{}", r[i]);
    }
    assert!(text(0).contains("older"), "{}", text(0));
    assert!(text(1).contains("no cards"), "{}", text(1));
    assert!(text(2).contains("None of the 1 cards"), "{}", text(2)); // the server's own refusal
    assert!(text(3).contains("No mtga_collection.json"), "{}", text(3));
    assert!(text(4).contains("No mtga_decks.json"), "{}", text(4));
    assert_eq!(arena_cards(rw_api.clone()).await, 5);

    // An older export with the user's yes
    let r = run_mcp_session(rw_api.clone(), on.clone(), &[call(10, json!({"folder": s(&old_dir), "confirm": true, "allow_older": true}))]).await;
    assert_eq!(r[0]["result"]["structuredContent"]["after"]["cards"], 1, "{}", r[0]);

    // with_decks: the preview names the Arena decks replaced; the import replaces them, the paper deck stays
    let r = run_mcp_session(
        rw_api.clone(),
        on.clone(),
        &[call(11, json!({"with_decks": true})), call(12, json!({"with_decks": true, "confirm": true}))],
    )
    .await;
    let p = &r[0]["result"]["structuredContent"];
    assert_eq!(p["decks"]["arena_decks_replaced"][0]["name"], "Made Here", "{p}");
    assert_eq!(p["decks"]["in_file"][0]["name"], "Mono Red");
    assert_eq!(r[1]["result"]["structuredContent"]["decks_imported"], 1, "{}", r[1]);
    let names: Vec<String> = rw_api.get("/api/decks").await.unwrap()["decks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["name"].as_str().unwrap().to_string())
        .collect();
    assert!(names.contains(&"Mono Red".to_string()) && names.contains(&"Red Burn".to_string()), "{names:?}");
    assert!(!names.contains(&"Made Here".to_string()));
    assert_eq!(paper_snapshot(&store.collection_db()), paper_before, "paper untouched");

    // A read-only token: refused by the server
    let ro_api = ScannerApi::new(&base_url, Some(ro_raw)).unwrap();
    let r = run_mcp_session(ro_api, on, &[call(13, json!({"folder": s(&old_dir), "confirm": true, "allow_older": true}))]).await;
    assert_eq!(r[0]["result"]["isError"], true);
    assert!(r[0]["result"]["content"][0]["text"].as_str().unwrap().contains("Read-only"), "{}", r[0]);
    assert_eq!(arena_cards(rw_api.clone()).await, 5);

    srv.abort();
    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn mcp_arena_find_card_rarity_exact_set_and_compact_decks() {
    let tmp = std::env::temp_dir().join(format!("card-mcp-regressions-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let data = tmp.join("data");
    std::fs::create_dir_all(&data).unwrap();
    seed_catalog(&data);

    // Add `games` column + multiple printings of Burst Lightning (newer paper-only rare promo vs older Arena common)
    // plus two distinct Island printings and 120 alphabetical filler cards so Arena search must filter in SQL.
    {
        let conn = Connection::open(data.join("cards_database.db")).unwrap();
        conn.execute_batch("ALTER TABLE cards ADD COLUMN games TEXT;").unwrap();
        let std_legal = r#"{"standard":"legal","commander":"legal","vintage":"legal"}"#;
        conn.execute(
            "INSERT INTO cards
             (id, name, set_code, set_name, collector_number, rarity, type_line, mana_cost, cmc,
              colors, color_identity, oracle_text, price_usd, released_at, image_uri, back_image_uri, legalities, games)
             VALUES ('c-bl-pw26','Burst Lightning','pw26','Promo','25','rare','Instant','{R}',1.0,'R','R',
                     'Kicker {4}',5.0,'2026-11-20','','',?1,'[\"paper\"]')",
            params![std_legal],
        ).unwrap();
        conn.execute(
            "INSERT INTO cards
             (id, name, set_code, set_name, collector_number, rarity, type_line, mana_cost, cmc,
              colors, color_identity, oracle_text, price_usd, released_at, image_uri, back_image_uri, legalities, games)
             VALUES ('c-bl-fdn','Burst Lightning','fdn','Foundations','192','common','Instant','{R}',1.0,'R','R',
                     'Kicker {4}',0.1,'2024-11-15','','',?1,'[\"paper\",\"arena\"]')",
            params![std_legal],
        ).unwrap();
        conn.execute(
            "INSERT INTO cards
             (id, name, set_code, set_name, collector_number, rarity, type_line, mana_cost, cmc,
              colors, color_identity, oracle_text, price_usd, released_at, image_uri, back_image_uri, legalities, games)
             VALUES ('c-isl-fdn','Island','fdn','Foundations','274','common','Basic Land — Island','',0.0,'U','U',
                     '',0.05,'2024-11-15','','',?1,'[\"paper\",\"arena\"]')",
            params![std_legal],
        ).unwrap();
        conn.execute(
            "INSERT INTO cards
             (id, name, set_code, set_name, collector_number, rarity, type_line, mana_cost, cmc,
              colors, color_identity, oracle_text, price_usd, released_at, image_uri, back_image_uri, legalities, games)
             VALUES ('c-isl-st','Island','st','Star Trek','1','common','Basic Land — Island','',0.0,'U','U',
                     '',0.5,'2026-01-01','','',?1,'[\"paper\"]')",
            params![std_legal],
        ).unwrap();
        conn.execute(
            "INSERT INTO cards
             (id, name, set_code, set_name, collector_number, rarity, type_line, mana_cost, cmc,
              colors, color_identity, oracle_text, price_usd, released_at, image_uri, back_image_uri, legalities, games)
             VALUES ('c-lonely','The Lonely Mountain','ltr','LTR','260','rare','Land','',0.0,'R','R',
                     '',1.0,'2023-06-23','','',?1,'[\"paper\",\"arena\"]')",
            params![std_legal],
        ).unwrap();
        for i in 0..110 {
            conn.execute(
                "INSERT INTO cards
                 (id, name, set_code, set_name, collector_number, rarity, type_line, mana_cost, cmc,
                  colors, color_identity, oracle_text, price_usd, released_at, image_uri, back_image_uri, legalities, games)
                 VALUES (?1, ?2, 'fdn', 'Foundations', ?3, 'common', 'Creature', '{1}', 1.0, 'C', 'C',
                         '', 0.1, '2024-11-15', '', '', ?4, '[\"paper\",\"arena\"]')",
                params![format!("c-aaa-{i:03}"), format!("Aaa Filler {i:03}"), format!("{i}"), std_legal],
            ).unwrap();
        }
    }

    let state = AppState::open(&data).unwrap();
    let pw = hash_password("password123").unwrap();
    let user = state.db.bootstrap_first_admin("alice", "Alice", &pw).unwrap();
    let store = state.user_store(&user.id).unwrap();
    let cdb = CollectionDb::open(&store.collection_db()).unwrap();

    // Import 110 'Aaa Filler' cards + Burst Lightning (4) + The Lonely Mountain (1) into Arena
    let mut arena_cards = Vec::new();
    for i in 0..110 {
        arena_cards.push(json!({"name": format!("Aaa Filler {i:03}"), "set": "FDN", "collector_number": format!("{i}"), "count": 1, "rarity": "common"}));
    }
    arena_cards.push(json!({"name": "Burst Lightning", "set": "FDN", "collector_number": "192", "count": 4, "rarity": "common"}));
    arena_cards.push(json!({"name": "The Lonely Mountain", "set": "LTR", "collector_number": "260", "count": 1, "rarity": "rare"}));
    let export_json = json!({"exported_at": "2026-12-21T23:55:00", "cards": arena_cards}).to_string();
    card_server::arena::import_arena_files(&store.arena_inventory_db(), &cdb, &state.cards_db, &[export_json]).unwrap();

    // Paper collection: 20 FDN Islands (NOT Star Trek Islands), plus 2 printings of Burst Lightning
    for (cid, qty) in [("c-isl-fdn", 20), ("c-bl-fdn", 2), ("c-bl-pw26", 1)] {
        cdb.add_inventory(
            &AddInventoryInput {
                game: None, card_id: Some(cid.into()), card_name: None, set_name: None, set_code: None,
                card_number: None, rarity: None, type_line: None, mana_cost: None, colors: None,
                color_identity: None, price_usd: None, quantity: Some(qty), condition: None, finish: None,
                location: Some("Binder".into()), tags: None,
            },
            &state.cards_db,
        ).unwrap();
    }

    // Two paper decks using Burst Lightning, plus one exact_set paper deck needing 17 Star Trek Islands
    for dname in ["Deck A", "Deck B"] {
        let dk = cdb.create_deck(&CreateDeckInput {
            game: None, name: dname.into(), format: Some("vintage".into()), notes: None,
            kind: Some("paper".into()), exact_set: Some(false), location: None,
        }).unwrap();
        cdb.upsert_deck_card(
            dk.id,
            &UpsertDeckCardInput { card_id: Some("c-bl-fdn".into()), card_name: "Burst Lightning".into(), quantity: Some(1), board: Some("main".into()) },
            &state.cards_db,
        ).unwrap();
    }
    let st_deck = cdb.create_deck(&CreateDeckInput {
        game: None, name: "Welcome: Star Trek Blue".into(), format: Some("vintage".into()), notes: None,
        kind: Some("paper".into()), exact_set: Some(true), location: None,
    }).unwrap();
    cdb.upsert_deck_card(
        st_deck.id,
        &UpsertDeckCardInput { card_id: Some("c-isl-st".into()), card_name: "Island".into(), quantity: Some(17), board: Some("main".into()) },
        &state.cards_db,
    ).unwrap();
    cdb.upsert_deck_card(
        st_deck.id,
        &UpsertDeckCardInput { card_id: Some("c-bl-fdn".into()), card_name: "Burst Lightning".into(), quantity: Some(2), board: Some("main".into()) },
        &state.cards_db,
    ).unwrap();

    // Arena deck to test propose_deck_changes rarity
    let _arena_deck = cdb.create_deck(&CreateDeckInput {
        game: None, name: "Arena Red".into(), format: Some("standard".into()), notes: None,
        kind: Some("arena".into()), exact_set: Some(false), location: None,
    }).unwrap();

    let ro_raw = format!("csapi_{}", generate_token());
    state.db.create_api_token(&hash_token(&ro_raw), &user.id, "RO", false).unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = build_router(state);
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let api = ScannerApi::new(&format!("http://{addr}"), Some(ro_raw)).unwrap();

    let resps = run_mcp_session(
        api,
        false,
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"find_card","arguments":{"name":"The Lonely Mountain","collection":"arena"}}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"find_card","arguments":{"name":"Burst Lightning","collection":"arena"}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"propose_deck_changes","arguments":{"deck":"Arena Red","add":[{"name":"Burst Lightning","quantity":4}]}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"list_decks","arguments":{}}}),
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"missing_cards","arguments":{"deck":"Welcome: Star Trek Blue"}}}),
            json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"find_card","arguments":{"name":"Burst Lightning","collection":"paper"}}}),
            json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"collection_summary","arguments":{"collection":"arena"}}}),
            json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"find_card","arguments":{"name":"Island","collection":"paper"}}}),
            json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"find_spare_cards","arguments":{"preset":"buylist"}}}),
            json!({"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"check_deck","arguments":{"deck":"Welcome: Star Trek Blue"}}}),
        ],
    ).await;

    // 1. Arena find_card works even past row 100 alphabetically
    let lonely = &resps[0]["result"]["structuredContent"];
    assert_eq!(lonely["total_owned"], 1, "{lonely}");

    // 2. Arena find_card & propose_deck_changes report common (FDN Arena printing), not rare (PW26 paper promo)
    let bl_arena = &resps[1]["result"]["structuredContent"];
    assert_eq!(bl_arena["total_owned"], 4, "{bl_arena}");
    assert_eq!(bl_arena["card"]["rarity"], "common", "{bl_arena}");
    let prop = &resps[2]["result"]["structuredContent"];
    assert_eq!(prop["add"][0]["rarity"], "common", "{prop}");

    // 3. list_decks and missing_cards agree on exact_set paper deck AND surface owned_in_other_printings
    let st_summary = resps[3]["result"]["structuredContent"]["decks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["name"] == "Welcome: Star Trek Blue")
        .unwrap();
    let st_missing = &resps[4]["result"]["structuredContent"];
    assert_eq!(st_summary["missing"], 17, "{st_summary}");
    assert_eq!(st_summary["owned_in_other_printings"], 17, "{st_summary}");
    assert_eq!(st_summary["missing_any_printing"], 0, "{st_summary}");
    assert_eq!(st_missing["copies_missing"], 17, "{st_missing}");
    assert_eq!(st_missing["exact_set"], true, "{st_missing}");
    assert_eq!(st_missing["copies_owned_in_other_printings"], 17, "{st_missing}");
    assert_eq!(st_missing["copies_missing_any_printing"], 0, "{st_missing}");
    assert_eq!(st_missing["cost_excluding_other_printings"], 0.0, "{st_missing}");
    assert_eq!(st_missing["missing_cards"][0]["owned_in_other_printings"], 20, "{st_missing}");

    // 4. find_card hoists in_decks once at top level, omits per-copy decks, and does NOT assign non-exact printings to exact_set decks
    let bl_paper = &resps[5]["result"]["structuredContent"];
    assert_eq!(bl_paper["total_owned"], 3, "{bl_paper}");
    let in_decks: Vec<&str> = bl_paper["in_decks"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(in_decks.contains(&"Deck A") && in_decks.contains(&"Deck B"), "{bl_paper}");
    for entry in bl_paper["owned_entries"].as_array().unwrap() {
        assert!(entry.get("decks").is_none(), "should not repeat decks per copy: {entry}");
    }
    let isl_paper = &resps[7]["result"]["structuredContent"];
    let isl_decks: Vec<&str> = isl_paper["in_decks"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(!isl_decks.contains(&"Welcome: Star Trek Blue"), "FDN Island must not claim exact_set Star Trek deck: {isl_paper}");

    // 5. Arena imported timestamp explicitly marks UTC with 'Z'
    let summary = &resps[6]["result"]["structuredContent"];
    let imported = summary["arena"]["imported"].as_str().unwrap_or("");
    assert!(imported.ends_with('Z'), "expected UTC Z suffix, got '{imported}'");

    // 6. find_spare_cards preset=buylist explains when buylist data is not loaded
    let spares = &resps[8]["result"]["structuredContent"];
    assert!(spares["buylist_note"].as_str().unwrap_or("").contains("Update Shop Prices"), "{spares}");

    // 7. check_deck totals also include owned_in_other_printings and missing_any_printing
    let chk = &resps[9]["result"]["structuredContent"];
    assert_eq!(chk["totals"]["missing"], 17, "{chk}");
    assert_eq!(chk["totals"]["owned_in_other_printings"], 17, "{chk}");
    assert_eq!(chk["totals"]["missing_any_printing"], 0, "{chk}");

    srv.abort();
    let _ = std::fs::remove_dir_all(&tmp);
}
