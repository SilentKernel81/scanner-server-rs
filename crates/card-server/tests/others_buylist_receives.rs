//! Other people's collections, the buy list and what a trade receives (porting plan, Phase 6),
//! ported from legacy `tests/test_others.py`, through the routes on temporary folders: files of
//! every format read with their cards found the way legacy found them, browsing, the buy list
//! with its caps, a trade that receives (confirming it adds nothing to the collection), exports
//! in every format and on both sides, and the scans a sale picture shows.

use axum::body::{to_bytes, Body};
use axum::http::{header, Method, Request, StatusCode};
use card_server::build_router;
use card_server::collection_db::CollectionDb;
use card_server::others::OthersDb;
use card_server::state::AppState;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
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
    let add = |id: &str, name: &str, set: &str, set_name: &str, num: &str, tl: &str, usd: f64| {
        conn.execute(
            "INSERT INTO cards (id, name, set_code, set_name, collector_number, rarity, type_line, mana_cost, cmc,
                 colors, color_identity, oracle_text, price_usd, price_usd_foil, price_usd_etched, price_eur,
                 price_eur_foil, image_uri, back_image_uri, legalities, finishes)
             VALUES (?1, ?2, ?3, ?4, ?5, 'common', ?6, '', 1, 'G', 'G', '', ?7, ?8, ?9, ?7, ?7, ?10, '', '{}', 'nonfoil,foil')",
            params![id, name, set, set_name, num, tl, usd, usd * 3.0, usd * 5.0, format!("https://cards.example/normal/{id}.jpg")],
        )
        .unwrap();
    };
    add("id-mtn", "Mountain", "tst", "Test Set", "2", "Basic Land — Mountain", 0.1);
    add("id-forest", "Forest", "tst", "Test Set", "3", "Basic Land — Forest", 0.2);
    add("id-elves", "Llanowar Elves", "tst", "Test Set", "7", "Creature — Elf Druid", 0.5);
    add("id-bolt", "Lightning Bolt", "m11", "Magic 2011", "149", "Instant", 2.0);
    add("id-delver", "Delver of Secrets // Insectile Aberration", "isd", "Innistrad", "51", "Creature — Human Wizard", 1.0);
}

struct Server {
    _dir: Dir,
    data: PathBuf,
    state: AppState,
    app: axum::Router,
    cookie: String,
}

async fn server() -> Server {
    let dir = Dir::new("others-test");
    let data = dir.0.clone();
    seed_catalog(&data);
    let state = AppState::open(&data).unwrap();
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
    Server { _dir: dir, data, state, app, cookie: cookie.unwrap() }
}

async fn call(app: &axum::Router, method: Method, uri: &str, cookie: Option<&str>, body: Option<Value>) -> (StatusCode, Value, Option<String>) {
    let (st, bytes, set) = call_raw(app, method, uri, cookie, body).await;
    let v = serde_json::from_slice(&bytes).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).to_string()));
    (st, v, set)
}

async fn call_raw(app: &axum::Router, method: Method, uri: &str, cookie: Option<&str>, body: Option<Value>) -> (StatusCode, Vec<u8>, Option<String>) {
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
    (status, to_bytes(resp.into_body(), usize::MAX).await.unwrap().to_vec(), set)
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
    async fn text(&self, uri: &str) -> (StatusCode, String) {
        let (s, b, _) = call_raw(&self.app, Method::GET, uri, Some(&self.cookie), None).await;
        (s, String::from_utf8(b).unwrap())
    }
    async fn upload(&self, csv: &str, name: &str, replace: bool) -> (StatusCode, Value) {
        self.send(Method::POST, "/api/others/import", json!({"name": name, "csv": csv, "filename": "file.csv", "replace": replace}))
            .await
    }
    async fn collection_total(&self) -> i64 {
        let (_, v) = self.get("/api/collection/stats").await;
        v["total_cards"].as_i64().or_else(|| v["stats"]["total_cards"].as_i64()).unwrap_or_else(|| panic!("{v}"))
    }
    fn user_root(&self) -> PathBuf {
        let id = self.state.db.list_users().unwrap()[0].id.clone();
        self.state.user_store(&id).unwrap().root
    }
    async fn collections(&self) -> Vec<Value> {
        self.get("/api/others").await.1["collections"].as_array().unwrap().clone()
    }
    async fn cards_of(&self, id: i64, query: &str) -> Value {
        self.get(&format!("/api/others/{id}/cards?{query}")).await.1
    }
    async fn trades(&self) -> Vec<Value> {
        self.get("/api/trades").await.1["trades"].as_array().unwrap().clone()
    }
}

const MOXFIELD: &str = "Count,Name,Edition,Condition,Foil,Collector Number,Tags\n3,Mountain,tst,Near Mint,,2,\n1,Forest,tst,Lightly Played,foil,3,\n";
const LEGACY_OWN: &str = "Card Name,Set,Set Code,Card Number,Finish,Quantity,Condition,Price (USD)\n\
    Llanowar Elves,Test Set,tst,7,regular,2,Near Mint,$0.50\n\
    Llanowar Elves,Test Set,tst,7,foil,1,Near Mint,$2.00\n";

#[tokio::test]
async fn every_format_is_read_and_a_wrong_file_is_refused() {
    let s = server().await;
    let (st, v) = s.upload(MOXFIELD, "Sam", false).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!((v["format"].as_str(), v["cards"].as_i64(), v["entries"].as_i64()), (Some("Moxfield"), Some(4), Some(2)));
    // The card data's printing and price (the price source's), Moxfield's conditions as this server's
    let page = s.cards_of(v["id"].as_i64().unwrap(), "sort=name").await;
    let forest = &page["cards"][0];
    assert_eq!((forest["name"].as_str(), forest["finish"].as_str(), forest["condition"].as_str()), (Some("Forest"), Some("foil"), Some("Lightly Played")));
    assert_eq!((forest["card_id"].as_str(), forest["price"].as_f64()), (Some("id-forest"), Some(0.6000000000000001)));
    assert!(forest["image_uri"].as_str().unwrap().contains("id-forest"));

    // Legacy's own columns: two finishes, two entries
    let (st, v) = s.upload(LEGACY_OWN, "Ana", false).await;
    assert_eq!((st, v["format"].as_str(), v["entries"].as_i64()), (StatusCode::OK, Some("Card Scanner"), Some(2)));

    // This server's own export has ManaBox's columns too: it is read as itself, its Finish kept
    let own = "Quantity,Name,Set Code,Set Name,Collector Number,Rarity,Finish,Condition,Location,Tags,Price USD,Scryfall ID,Timestamp\n\
               2,Lightning Bolt,m11,Magic 2011,149,common,foil,Heavily Played,Box,,6.00,id-bolt,2026-12-18 10:00:00\n";
    let (st, v) = s.upload(own, "Cy", false).await;
    assert_eq!((st, v["format"].as_str()), (StatusCode::OK, Some("Card Scanner")), "{v}");
    let bolt = &s.cards_of(v["id"].as_i64().unwrap(), "").await["cards"][0];
    assert_eq!((bolt["finish"].as_str(), bolt["condition"].as_str(), bolt["quantity"].as_i64()), (Some("foil"), Some("Heavily Played"), Some(2)));

    // ManaBox: the card by its Scryfall id with its finish, condition and count
    let manabox = "Name,Set code,Set name,Collector number,Foil,Rarity,Quantity,ManaBox ID,Scryfall ID,Purchase price,Misprint,Altered,Condition,Language,Purchase price currency\n\
                   Mountain,TST,Test,99,foil,common,3,1,id-mtn,0.10,false,false,lightly_played,en,USD\n\
                   Forest,tst,Test,7,normal,common,1,1,id-mtn,0,false,false,near_mint,en,USD\n";
    let (st, v) = s.upload(manabox, "Dee", false).await;
    assert_eq!((st, v["format"].as_str(), v["cards"].as_i64()), (StatusCode::OK, Some("ManaBox"), Some(4)), "{v}");
    let cards = s.cards_of(v["id"].as_i64().unwrap(), "sort=name").await;
    // An id or a set + number that belong to another card are never taken: Forest found by name
    let (f, m) = (&cards["cards"][0], &cards["cards"][1]);
    assert_eq!((f["name"].as_str(), f["card_id"].as_str(), f["finish"].as_str()), (Some("Forest"), Some("id-forest"), Some("regular")));
    assert_eq!((m["name"].as_str(), m["finish"].as_str(), m["condition"].as_str()), (Some("Mountain"), Some("foil"), Some("Lightly Played")));

    // Archidekt (and this server's Archidekt export)
    let archidekt = "Quantity,Name,Finish,Condition,Date Added,Language,Purchase Price,Tags,Edition Name,Edition Code,Collector Number,Scryfall ID\n\
                     1,Delver of Secrets,Etched,Near Mint,,EN,,,Innistrad,isd,51,\n";
    let (st, v) = s.upload(archidekt, "Eve", false).await;
    assert_eq!((st, v["format"].as_str()), (StatusCode::OK, Some("Archidekt")), "{v}");
    let delver = &s.cards_of(v["id"].as_i64().unwrap(), "").await["cards"][0];
    assert_eq!((delver["name"].as_str(), delver["finish"].as_str()), (Some("Delver of Secrets // Insectile Aberration"), Some("etched")));

    // Wrong columns, a file that isn't a CSV, a name in use (unless replacing)
    assert_eq!(s.upload("a,b\n1,2\n", "Bob", false).await.0, StatusCode::BAD_REQUEST);
    let (st, _) = s
        .send(Method::POST, "/api/others/import", json!({"name": "Bob", "csv": MOXFIELD, "filename": "sam.txt"}))
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, v) = s.upload(MOXFIELD, " sam ", false).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    let (st, v) = s.upload(MOXFIELD, "SAM", true).await;
    assert_eq!((st, v["replaced"].as_bool()), (StatusCode::OK, Some(true)));
    assert_eq!(s.upload(MOXFIELD, "   ", false).await.0, StatusCode::BAD_REQUEST);
    // The user's collection never changed
    assert_eq!(s.collection_total().await, 0);
}

#[tokio::test]
async fn a_replacement_with_rows_left_out_changes_nothing() {
    let s = server().await;
    s.upload(LEGACY_OWN, "Sam", false).await;
    let before = s.collections().await;
    let bad = format!("{LEGACY_OWN}Odd,Test Set,tst,8,sparkly,1,Near Mint,$1\n");
    let (st, v) = s.upload(&bad, "Sam", true).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(v["error"].as_str().unwrap().contains("not replaced"), "{v}");
    assert_eq!(s.collections().await, before);
    // A row with no name, or a card not in the card data, is only counted in a new collection
    let unnamed = format!("{MOXFIELD}1,,tst,Near Mint,,2,\n1,No Such Card,tst,Near Mint,,9,\n");
    s.upload(MOXFIELD, "Bob", false).await;
    assert_eq!(s.upload(&unnamed, "Bob", true).await.0, StatusCode::BAD_REQUEST);
    let (st, v) = s.upload(&unnamed, "Cy", false).await;
    assert_eq!((st, v["not_found_count"].as_i64()), (StatusCode::OK, Some(2)), "{v}");
    assert!(v["not_found"].as_array().unwrap().iter().any(|n| n == "No Such Card"));
    // Nothing usable at all
    assert_eq!(s.upload("Count,Name,Edition\n1,No Such Card,tst\n", "Dee", false).await.0, StatusCode::BAD_REQUEST);
}

async fn sam(s: &Server) -> i64 {
    let csv = "Count,Name,Edition,Condition,Foil,Collector Number\n4,Llanowar Elves,tst,Near Mint,,7\n20,Forest,tst,Near Mint,,3\n1,Lightning Bolt,m11,Near Mint,,149\n1,Lightning Bolt,m11,Near Mint,foil,149\n";
    let (st, v) = s.upload(csv, "Sam", false).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    v["id"].as_i64().unwrap()
}

fn row_named(page: &Value, name: &str, finish: &str) -> (i64, i64) {
    let c = page["cards"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == name && c["finish"] == finish)
        .unwrap_or_else(|| panic!("{name} {finish} in {page}"));
    (c["row"].as_i64().unwrap(), c["quantity"].as_i64().unwrap())
}

#[tokio::test]
async fn browsing_searches_sorts_and_pages_and_rows_stay_in_their_collection() {
    let s = server().await;
    let sam = sam(&s).await;
    let listed = s.collections().await;
    assert_eq!((listed[0]["entries"].as_i64(), listed[0]["cards"].as_i64()), (Some(4), Some(26)));
    // By the type line, the set code, the name
    assert_eq!(s.cards_of(sam, "q=elf").await["total"], 1);
    assert_eq!(s.cards_of(sam, "q=m11").await["total"], 2);
    let page = s.cards_of(sam, "q=lightning%20bolt&sort=price_each").await;
    assert_eq!(page["cards"][0]["finish"], "foil");
    let page = s.cards_of(sam, "size=2&page=1").await;
    assert_eq!((page["cards"].as_array().unwrap().len(), page["total"].as_i64()), (2, Some(4)));
    let page = s.cards_of(sam, "sort=quantity").await;
    assert_eq!(page["cards"][0]["name"], "Forest");

    // A row of another collection is not found through this one, for any action
    let (_, ana) = s.upload("Count,Name,Edition\n2,Mountain,tst\n", "Ana", false).await;
    let ana_row = s.cards_of(ana["id"].as_i64().unwrap(), "").await["cards"][0]["row"].as_i64().unwrap();
    for path in ["receive", "buy"] {
        let (st, _) = s.send(Method::POST, &format!("/api/others/{sam}/{path}"), json!({"name": "Jo", "items": [{"row": ana_row}]})).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        let (st, _) = s.send(Method::POST, &format!("/api/others/{sam}/{path}"), json!({"name": "Jo", "items": []})).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
    }
    // Deleting one removes its cards only
    let (st, _) = s.send(Method::DELETE, &format!("/api/others/{sam}"), json!({})).await;
    assert_eq!(st, StatusCode::OK);
    let names: Vec<_> = s.collections().await.iter().map(|c| c["name"].clone()).collect();
    assert_eq!(names, vec![json!("Ana")]);
    assert_eq!(s.get(&format!("/api/others/{sam}/cards")).await.0, StatusCode::BAD_REQUEST);
}

async fn add_bolts(s: &Server, qty: i64) -> i64 {
    let (st, v) = s.send(Method::POST, "/api/collection", json!({"card_id": "id-bolt", "quantity": qty})).await;
    assert_eq!(st, StatusCode::CREATED, "{v}");
    v["item"]["id"].as_i64().unwrap()
}

#[tokio::test]
async fn a_trade_receives_cut_at_what_the_seller_has_and_confirming_adds_nothing() {
    let s = server().await;
    let sam = sam(&s).await;
    let page = s.cards_of(sam, "").await;
    let (elves, has) = row_named(&page, "Llanowar Elves", "regular");
    assert_eq!(has, 4);

    // A trade that only receives
    let (st, v) = s.send(Method::POST, &format!("/api/others/{sam}/receive"), json!({"name": "Jo", "items": [{"row": elves, "quantity": 3}]})).await;
    assert_eq!((st, v["cards"].as_i64(), v["seller"].as_str()), (StatusCode::OK, Some(3), Some("Sam")), "{v}");
    // The same name (any case) is the same trade; the copies add up to what Sam has, and the
    // answer says what went in
    let (_, again) = s.send(Method::POST, &format!("/api/others/{sam}/receive"), json!({"name": "jo", "items": [{"row": elves, "quantity": 3}]})).await;
    assert_eq!(again["cards"].as_i64(), Some(1));
    let trades = s.trades().await;
    assert_eq!(trades.len(), 1);
    let t = &trades[0];
    assert_eq!((t["total_copies"].as_i64(), t["receive_copies"].as_i64()), (Some(0), Some(4)));
    let received = &t["receives"][0];
    assert_eq!((received["seller"].as_str(), received["most"].as_i64(), received["name"].as_str()), (Some("Sam"), Some(4), Some("Llanowar Elves")));
    let (trade_id, row) = (t["id"].as_i64().unwrap(), received["row"].as_i64().unwrap());

    // The number is changed, cut at what the seller has; 0 takes it out
    let uri = format!("/api/trades/{trade_id}/receives/{row}");
    assert_eq!(s.send(Method::PUT, &uri, json!({"quantity": 5})).await.0, StatusCode::BAD_REQUEST);
    let fp_before = s.trades().await[0]["fingerprint"].clone();
    let (st, v) = s.send(Method::PUT, &uri, json!({"quantity": 2})).await;
    assert_eq!((st, v["trade"]["receive_copies"].as_i64()), (StatusCode::OK, Some(2)));
    // What it receives is in what the confirm dialog agreed to
    assert_ne!(s.trades().await[0]["fingerprint"], fp_before);
    let (st, _) = s.send(Method::POST, &format!("/api/trades/{trade_id}/confirm"), json!({"fingerprint": fp_before})).await;
    assert_eq!(st, StatusCode::CONFLICT);

    // A card of the collection given in the same trade: confirming takes that, adds nothing
    let bolt_entry = add_bolts(&s, 3).await;
    let (st, _) = s.send(Method::POST, "/api/trades", json!({"name": "JO", "ids": [bolt_entry], "quantities": {bolt_entry.to_string(): 1}})).await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(s.trades().await.len(), 1, "the same trade");
    let fp = s.trades().await[0]["fingerprint"].as_str().unwrap().to_string();
    let (st, v) = s.send(Method::POST, &format!("/api/trades/{trade_id}/confirm"), json!({"fingerprint": fp})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(s.collection_total().await, 2, "only the card given left; nothing received came in");
    let done = &s.trades().await[0];
    assert_eq!((done["status"].as_str(), done["receive_copies"].as_i64()), (Some("done"), Some(2)));
    // A confirmed trade's receives can't change
    assert_eq!(s.send(Method::PUT, &uri, json!({"quantity": 1})).await.0, StatusCode::CONFLICT);

    // A trade that only receives can be confirmed too; cancelling one takes its receives away
    let (_, v) = s.send(Method::POST, &format!("/api/others/{sam}/receive"), json!({"name": "Ana", "items": [{"row": elves, "quantity": 1}]})).await;
    let ana_trade = v["trade"].as_i64().unwrap();
    s.send(Method::POST, &format!("/api/others/{sam}/receive"), json!({"name": "Kim", "items": [{"row": elves, "quantity": 1}]})).await;
    let kim = s.trades().await.into_iter().find(|t| t["name"] == "Kim").unwrap();
    let (st, _) = s.send(Method::POST, &format!("/api/trades/{}/confirm", kim["id"]), json!({"fingerprint": kim["fingerprint"]})).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(s.collection_total().await, 2);
    let (st, _) = s.send(Method::DELETE, &format!("/api/trades/{ana_trade}?action=cancel"), json!({})).await;
    assert_eq!(st, StatusCode::OK);
    let conn = Connection::open(s.user_root().join("collection.db")).unwrap();
    let left: i64 = conn.query_row("SELECT COUNT(*) FROM trade_receives", [], |r| r.get(0)).unwrap();
    assert_eq!(left, 2, "Jo's and Kim's records stay; Ana's went with the trade");

    // Deleting the imported collection leaves the trades whole
    s.send(Method::DELETE, &format!("/api/others/{sam}"), json!({})).await;
    let jo = s.trades().await.into_iter().find(|t| t["name"] == "Jo").unwrap();
    assert_eq!((jo["receive_copies"].as_i64(), jo["receives"][0]["name"].as_str()), (Some(2), Some("Llanowar Elves")));
}

#[tokio::test]
async fn the_buy_list_caps_merges_outlives_the_collection_and_exports() {
    let s = server().await;
    let sam = sam(&s).await;
    let (_, ana) = s.upload("Count,Name,Edition,Condition,Foil,Collector Number\n2,Mountain,tst,Near Mint,,2\n", "Ana", false).await;
    let ana = ana["id"].as_i64().unwrap();
    let (elves, _) = row_named(&s.cards_of(sam, "").await, "Llanowar Elves", "regular");
    for _ in 0..2 {
        let (st, v) = s.send(Method::POST, &format!("/api/others/{sam}/buy"), json!({"items": [{"row": elves, "quantity": 3}]})).await;
        assert_eq!(st, StatusCode::OK, "{v}");
    }
    let mtn = s.cards_of(ana, "").await["cards"][0]["row"].as_i64().unwrap();
    s.send(Method::POST, &format!("/api/others/{ana}/buy"), json!({"items": [{"row": mtn}]})).await;
    let list = s.get("/api/buy_list").await.1["cards"].as_array().unwrap().clone();
    let got: Vec<_> = list.iter().map(|c| (c["seller"].clone(), c["name"].clone(), c["quantity"].clone(), c["most"].clone())).collect();
    assert_eq!(got, vec![(json!("Ana"), json!("Mountain"), json!(1), json!(2)), (json!("Sam"), json!("Llanowar Elves"), json!(4), json!(4))]);
    let elves_row = list[1]["row"].as_i64().unwrap();
    assert_eq!(s.send(Method::PUT, &format!("/api/buy_list/{elves_row}"), json!({"quantity": 2})).await.0, StatusCode::OK);
    let (st, v) = s.send(Method::PUT, &format!("/api/buy_list/{elves_row}"), json!({"quantity": 5})).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(v["error"].as_str().unwrap().contains("Sam has only 4"), "{v}");

    // Exports: every format, one seller's part, an unknown format
    let (st, csv) = s.text("/api/buy_list/export/csv").await;
    assert_eq!(st, StatusCode::OK);
    assert!(csv.starts_with("Quantity,Name,Set Code") && csv.contains("2,Llanowar Elves,tst,Test Set,7") && csv.contains("Mountain"), "{csv}");
    let (_, mox) = s.text("/api/buy_list/export/moxfield?seller=sam").await;
    assert!(mox.starts_with("Count,Tradelist Count") && mox.contains("2,0,Llanowar Elves,tst,") && !mox.contains("Mountain"), "{mox}");
    let (_, arch) = s.text("/api/buy_list/export/archidekt?seller=Ana").await;
    assert!(arch.contains("1,Mountain,Normal,Near Mint") && arch.contains("id-mtn"), "{arch}");
    assert_eq!(s.text("/api/buy_list/export/pdf").await.0, StatusCode::NOT_FOUND);

    // The list outlives the imported collection; cleared by seller, then whole
    s.send(Method::DELETE, &format!("/api/others/{sam}"), json!({})).await;
    assert_eq!(s.get("/api/buy_list").await.1["cards"].as_array().unwrap().len(), 2);
    let (_, v) = s.send(Method::DELETE, "/api/buy_list?seller=SAM", json!({})).await;
    assert_eq!(v["removed"].as_i64(), Some(1));
    assert_eq!(s.send(Method::PUT, &format!("/api/buy_list/{elves_row}"), json!({"quantity": 1})).await.0, StatusCode::BAD_REQUEST);
    s.send(Method::DELETE, "/api/buy_list", json!({})).await;
    assert!(s.get("/api/buy_list").await.1["cards"].as_array().unwrap().is_empty());
    assert_eq!(s.collection_total().await, 0);
}

#[tokio::test]
async fn a_trade_exports_both_sides_in_every_format() {
    let s = server().await;
    let sam = sam(&s).await;
    let (elves, _) = row_named(&s.cards_of(sam, "").await, "Llanowar Elves", "regular");
    let (_, v) = s.send(Method::POST, &format!("/api/others/{sam}/receive"), json!({"name": "Jo", "items": [{"row": elves, "quantity": 2}]})).await;
    let tid = v["trade"].as_i64().unwrap();
    let bolt = add_bolts(&s, 2).await;
    s.send(Method::POST, "/api/trades", json!({"name": "Jo", "ids": [bolt]})).await;

    let (st, give) = s.text(&format!("/api/trades/{tid}/export/moxfield")).await;
    assert_eq!(st, StatusCode::OK);
    assert!(give.contains("2,0,Lightning Bolt,m11,") && !give.contains("Llanowar"), "{give}");
    let (_, get) = s.text(&format!("/api/trades/{tid}/export/csv?side=receive")).await;
    assert!(get.contains("2,Llanowar Elves,tst,Test Set,7") && !get.contains("Lightning Bolt"), "{get}");
    let (_, arch) = s.text(&format!("/api/trades/{tid}/export/archidekt?side=receive")).await;
    assert!(arch.contains("2,Llanowar Elves,Normal"), "{arch}");
    // The older single CSV still answers
    assert_eq!(s.text(&format!("/api/trades/{tid}/export")).await.0, StatusCode::OK);
    assert_eq!(s.text(&format!("/api/trades/{tid}/export/xml")).await.0, StatusCode::NOT_FOUND);
    assert_eq!(s.text("/api/trades/999/export/csv").await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_collection_export_writes_the_same_columns_as_before() {
    // The writers moved to card_csv (shared with the buy list and trades): the bytes are the same
    let s = server().await;
    let (st, v) = s
        .send(Method::POST, "/api/collection", json!({"card_id": "id-bolt", "quantity": 2, "finish": "foil", "location": "Box", "tags": "edh"}))
        .await;
    assert_eq!(st, StatusCode::CREATED, "{v}");
    let ts = v["item"]["timestamp"].as_str().unwrap().to_string();
    let price = format!("{:.2}", v["item"]["price_usd"].as_f64().unwrap());
    let (_, csv) = s.text("/api/collection/export?format=csv").await;
    assert_eq!(
        csv,
        format!("Quantity,Name,Set Code,Set Name,Collector Number,Rarity,Finish,Condition,Location,Tags,Price USD,Scryfall ID,Timestamp\n2,Lightning Bolt,m11,Magic 2011,149,common,foil,Near Mint,Box,edh,{price},id-bolt,{ts}\n")
    );
    let (_, mox) = s.text("/api/collection/export?format=moxfield").await;
    assert_eq!(
        mox,
        format!("Count,Tradelist Count,Name,Edition,Condition,Language,Foil,Tags,Last Modified,Collector Number,Alter,Proxy,Purchase Price\n2,0,Lightning Bolt,m11,Near Mint,English,foil,edh,{ts},149,False,False,{price}\n")
    );
    let (_, arch) = s.text("/api/collection/export?format=archidekt").await;
    assert_eq!(
        arch,
        format!("Quantity,Name,Finish,Condition,Date Added,Language,Purchase Price,Tags,Edition Name,Edition Code,Collector Number,Scryfall ID\n2,Lightning Bolt,Foil,Near Mint,{ts},EN,{price},edh,Magic 2011,m11,149,id-bolt\n")
    );
}

#[test]
fn a_legacy_others_db_opens_as_it_is() {
    // The legacy server's file, adopted into users/<id>/: its rows and its snapshots are read
    let d = Dir::new("others-legacy");
    let path = d.0.join("others.db");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "CREATE TABLE other_collections (id INTEGER PRIMARY KEY AUTOINCREMENT, game TEXT NOT NULL, name TEXT NOT NULL,
             format TEXT, file TEXT, imported_at TEXT NOT NULL);
         CREATE UNIQUE INDEX idx_other_collections_name ON other_collections(game, name COLLATE NOCASE);
         CREATE TABLE other_cards (id INTEGER PRIMARY KEY AUTOINCREMENT,
             collection_id INTEGER NOT NULL REFERENCES other_collections(id) ON DELETE CASCADE, key TEXT NOT NULL,
             card_id TEXT, card_name TEXT NOT NULL, set_name TEXT NOT NULL DEFAULT '', set_code TEXT,
             card_number TEXT NOT NULL DEFAULT '', rarity TEXT, type_line TEXT, mana_cost TEXT, colors TEXT,
             color_identity TEXT, price_usd REAL NOT NULL DEFAULT 0,
             quantity INTEGER NOT NULL CHECK (typeof(quantity) = 'integer' AND quantity > 0),
             condition TEXT NOT NULL DEFAULT 'Near Mint', finish TEXT NOT NULL, UNIQUE (collection_id, key));
         CREATE TABLE buy_list (id INTEGER PRIMARY KEY AUTOINCREMENT, game TEXT NOT NULL, seller TEXT NOT NULL,
             key TEXT NOT NULL, card TEXT NOT NULL,
             quantity INTEGER NOT NULL CHECK (typeof(quantity) = 'integer' AND quantity > 0),
             most INTEGER NOT NULL, added_at TEXT NOT NULL, UNIQUE (game, seller, key));
         INSERT INTO other_collections VALUES (1, 'mtg', 'Sam', 'Moxfield', 'sam.csv', '2026-11-01 10:00:00');
         INSERT INTO other_cards VALUES (1, 1, 'abc|near mint|surge', 'abc', 'Rare Thing', 'Test Set', 'tst', '3',
             'rare', 'Creature', '{G}', 'G', 'G', 30.0, 1, 'Near Mint', 'surge');",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO buy_list VALUES (1, 'mtg', 'Sam', 'abc|near mint|surge', ?1, 1, 1, '2026-11-01 10:00:00')",
        [r#"{"id": null, "row": 1, "game": "mtg", "card_id": "abc", "name": "Rare Thing", "set_name": "Test Set", "set_code": "tst", "number": "3", "rarity": "rare", "type_line": "Creature", "mana_cost": "{G}", "colors": "G", "color_identity": "G", "price": 30.0, "quantity": 1, "condition": "Near Mint", "finish": "surge", "timestamp": "", "location": "", "tags": [], "added_at": "", "added_quantity": 0, "batches": [], "seller": "Sam"}"#],
    )
    .unwrap();
    drop(conn);
    let db = OthersDb::open(&path).unwrap();
    let listed = db.collections().unwrap();
    assert_eq!((listed[0].name.as_str(), listed[0].cards, listed[0].value), ("Sam", 1, 30.0));
    let (cards, total) = db.cards(1, "", "name", 0, 50).unwrap();
    assert_eq!((total, cards[0].name.as_str(), cards[0].key()), (1, "Rare Thing", "abc|near mint|surge".to_string()));
    let list = db.buy_list().unwrap();
    assert_eq!((list[0].name.as_str(), list[0].price, list[0].most), ("Rare Thing", 30.0, Some(1)));
    // A surge foil exports as a foil (Moxfield and Archidekt have no surge)
    let mox = card_server::others::buy_list_file(&list, "moxfield");
    assert!(mox.contains(",Near Mint,English,foil,"), "{mox}");
    assert!(card_server::others::buy_list_file(&list, "archidekt").contains("1,Rare Thing,Foil,"));
    // The same card bought again merges with the legacy row (same key)
    db.buy(1, &[(1, 1)]).unwrap();
    assert_eq!(db.buy_list().unwrap().len(), 1);
}

#[tokio::test]
async fn scans_are_linked_to_their_entry_shown_in_a_trade_and_kept() {
    let s = server().await;
    let root = s.user_root();
    std::fs::create_dir_all(root.join("captures")).unwrap();
    let cdb = CollectionDb::open(&root.join("collection.db")).unwrap();
    let bolt = s.state.cards_db.get_by_id("id-bolt").unwrap();
    // Two scans through the tray, committed into one entry
    for (n, file) in ["scan_a.jpg", "scan_b.jpg"].iter().enumerate() {
        std::fs::write(root.join("captures").join(file), b"jpeg").unwrap();
        cdb.record_scan_tray(&format!("cap-{n}"), "station-1", file, &bolt, "Near Mint", "regular", "picture", None).unwrap();
    }
    cdb.commit_scan_tray(None, None, None, &s.state.cards_db).unwrap();
    let entry: i64 = Connection::open(root.join("collection.db"))
        .unwrap()
        .query_row("SELECT id FROM inventory WHERE card_id = 'id-bolt'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(cdb.entry_captures(entry), vec!["scan_b.jpg".to_string(), "scan_a.jpg".to_string()]);
    // A trade's card carries them (the sale picture)
    let (st, _) = s.send(Method::POST, "/api/trades", json!({"name": "Sale", "ids": [entry], "quantities": {entry.to_string(): 1}})).await;
    assert_eq!(st, StatusCode::CREATED);
    let t = &s.trades().await[0];
    assert_eq!(t["cards"][0]["captures"], json!(["scan_b.jpg", "scan_a.jpg"]));
    // A scan whose file is gone (pruned before, never moved from the old server) is not offered
    cdb.link_capture(entry, "gone.jpg", "station-1", "").unwrap();
    assert_eq!(s.trades().await[0]["cards"][0]["captures"], json!(["scan_b.jpg", "scan_a.jpg"]));
    Connection::open(root.join("collection.db")).unwrap().execute("DELETE FROM inventory_captures WHERE file = 'gone.jpg'", []).unwrap();
    // Old photos are pruned, the scans of an entry are not
    std::fs::write(root.join("captures").join("old_unlinked.jpg"), b"jpeg").unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(90 * 86_400);
    for f in ["scan_a.jpg", "scan_b.jpg", "old_unlinked.jpg"] {
        std::fs::File::options().write(true).open(root.join("captures").join(f)).unwrap().set_modified(old).unwrap();
    }
    let id = s.state.db.list_users().unwrap()[0].id.clone();
    let removed = card_server::routes::scan::prune_old_captures(&s.state.user_store(&id).unwrap(), &cdb, 30);
    assert_eq!(removed, 1);
    assert!(root.join("captures/scan_a.jpg").is_file() && !root.join("captures/old_unlinked.jpg").exists());

    // A direct add links its scan, and undoing that copy takes the link away
    std::fs::write(root.join("captures").join("scan_c.jpg"), b"jpeg").unwrap();
    let added = cdb.add_inventory(
        &card_server::collection_db::AddInventoryInput {
            game: Some("mtg".into()),
            card_id: Some("id-bolt".into()),
            card_name: Some("Lightning Bolt".into()),
            set_name: Some("Magic 2011".into()),
            set_code: Some("m11".into()),
            card_number: Some("149".into()),
            rarity: None,
            type_line: None,
            mana_cost: None,
            colors: None,
            color_identity: None,
            price_usd: None,
            quantity: Some(1),
            condition: Some("Near Mint".into()),
            finish: Some("regular".into()),
            location: None,
            tags: None,
        },
        &s.state.cards_db,
    );
    let added = added.unwrap();
    assert_eq!(added.id, entry, "the same entry");
    cdb.link_capture(added.id, "scan_c.jpg", "station-1", "cap-c").unwrap();
    cdb.record_scan_tray("cap-c", "station-1", "scan_c.jpg", &bolt, "Near Mint", "regular", "picture", Some(added.id)).unwrap();
    assert_eq!(cdb.entry_captures(entry).len(), 3);
    cdb.undo_last_scan().unwrap();
    assert_eq!(cdb.entry_captures(entry), vec!["scan_b.jpg".to_string(), "scan_a.jpg".to_string()]);
    let _ = s.data;
}
