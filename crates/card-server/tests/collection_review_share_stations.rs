//! Porting plan, Phase 8, through the HTTP routes on a temporary data folder:
//! - a collection copy sent back to review: the scan the page showed, one copy only (a repeat is
//!   a 409), one transaction; the item gets a capture id of its own (an old station sync can't
//!   delete it), a direct add's history row goes (no second Undo of the copy), the batch it came
//!   in with gives the copy up (the batch's undo takes no copy it didn't bring);
//! - share links show scans only when the owner chose so, only collection scans, only to a
//!   link that includes the collection;
//! - a station renamed keeps its name over the one it sends; who can rename / forget; a
//!   forgotten station's cards stay, and whoever registers its id next can't reach them;
//! - Phase 13, the review workspace: an approval with a quantity per finish (only finishes the
//!   printing has; the photo goes with the first), its Undo (only what it added; the item back
//!   with its capture identity and id; refused with nothing changed once the card was changed,
//!   or its scanned-cards row added), the search's Treatment and collector number filters;
//! - Search with AI: never asked while scanning, only by the review screen's button; its guess
//!   names the card; a provider's failure is a 502 that never shows the key.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use card_server::scryfall::{write_cards_db_atomic, ScryfallCard};
use card_server::state::AppState;
use card_server::{build_router, pending::spawn_pending_worker};
use serde_json::{json, Value};
use std::path::PathBuf;
use tower::ServiceExt;

/// One server at a time (each starts its own ONNX sessions)
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Server {
    dir: PathBuf,
    state: AppState,
    app: axum::Router,
    worker: tokio::task::JoinHandle<()>,
    cookie: String,
    token: String,
    _serial: tokio::sync::MutexGuard<'static, ()>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.worker.abort();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn raw(app: &axum::Router, method: Method, uri: &str, headers: &[(&str, &str)], body: Body) -> (StatusCode, Vec<u8>, String) {
    let mut req = Request::builder().method(method).uri(uri);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let res = app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
    let status = res.status();
    let mime = res
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 22).await.unwrap();
    (status, bytes.to_vec(), mime)
}

async fn call(app: &axum::Router, method: Method, uri: &str, headers: &[(&str, &str)], body: Body) -> (StatusCode, Value) {
    let (st, bytes, _) = raw(app, method, uri, headers, body).await;
    (st, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn call_json(app: &axum::Router, method: Method, uri: &str, cookie: &str, body: Value) -> (StatusCode, Value) {
    call(app, method, uri, &[("cookie", cookie), ("content-type", "application/json")], Body::from(body.to_string())).await
}

async fn login(app: &axum::Router, username: &str, password: &str) -> String {
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/login")
                .header("content-type", "application/json")
                .body(Body::from(json!({"username": username, "password": password}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    cookie_of(&res)
}

fn cookie_of(res: &axum::response::Response) -> String {
    res.headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .map(|v| v.split(';').next().unwrap_or("").to_string())
        .collect::<Vec<_>>()
        .join("; ")
}

impl Server {
    async fn start(prefix: &str) -> Self {
        let serial = SERIAL.lock().await;
        std::env::set_var("OCR_PROVIDER", "cpu");
        let dir = std::env::temp_dir().join(format!("{prefix}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let catalog: Vec<ScryfallCard> = serde_json::from_str(
            r#"[{"id": "c-bolt", "name": "Lightning Bolt", "set": "sta", "set_name": "Mystical Archive",
                 "collector_number": "42", "rarity": "rare", "type_line": "Instant", "finishes": ["nonfoil", "foil"],
                 "prices": {"usd": "2.50"}},
                {"id": "c-sol", "name": "Sol Ring", "set": "cmd", "set_name": "Commander",
                 "collector_number": "1", "rarity": "uncommon", "type_line": "Artifact", "finishes": ["nonfoil"],
                 "prices": {"usd": "1.00"}},
                {"id": "c-bolt-show", "name": "Lightning Bolt", "set": "sta", "set_name": "Mystical Archive",
                 "collector_number": "100", "rarity": "rare", "type_line": "Instant", "finishes": ["foil"],
                 "border_color": "borderless", "frame_effects": ["showcase"], "promo_types": ["surgefoil"],
                 "prices": {"usd_foil": "9.00"}}]"#,
        )
        .unwrap();
        write_cards_db_atomic(&dir.join("cards_database.db"), &catalog, None).unwrap();
        let state = AppState::open(&dir).unwrap();
        let worker = spawn_pending_worker(state.clone());
        let app = build_router(state.clone());
        let boot = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/bootstrap")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"username":"admin","display_name":"Admin","password":"secretpassword123"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(boot.status(), StatusCode::CREATED);
        let cookie = cookie_of(&boot);
        let (st, tok) = call_json(&app, Method::POST, "/api/station-tokens", &cookie, json!({"label": "Desk", "shared": false})).await;
        assert_eq!(st, StatusCode::CREATED);
        let token = tok["token"].as_str().unwrap().to_string();
        Server { dir, state, app, worker, cookie, token, _serial: serial }
    }

    /// A plain picture (it can't be read: it goes to review) as `capture_id`, from `station`.
    async fn upload(&self, station: &str, capture_id: &str, name: &str) -> Value {
        let img = image::RgbImage::from_pixel(32, 44, image::Rgb([40, 80, 120]));
        let mut jpg = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut jpg), image::ImageFormat::Jpeg)
            .unwrap();
        let b = "----phase8test";
        let mut body = Vec::new();
        body.extend_from_slice(
            format!(
                "--{b}\r\nContent-Disposition: form-data; name=\"wait\"\r\n\r\n10\r\n\
                 --{b}\r\nContent-Disposition: form-data; name=\"capture_id\"\r\n\r\n{capture_id}\r\n\
                 --{b}\r\nContent-Disposition: form-data; name=\"name\"\r\n\r\n{name}\r\n\
                 --{b}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"card.jpg\"\r\nContent-Type: image/jpeg\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(&jpg);
        body.extend_from_slice(format!("\r\n--{b}--\r\n").as_bytes());
        let (st, v) = call(
            &self.app,
            Method::POST,
            &format!("/api/stations/{station}/captures"),
            &[("X-Station-Token", &self.token), ("content-type", &format!("multipart/form-data; boundary={b}"))],
            Body::from(body),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{v}");
        v
    }

    async fn get(&self, uri: &str) -> (StatusCode, Value) {
        call(&self.app, Method::GET, uri, &[("cookie", &self.cookie)], Body::empty()).await
    }

    async fn send(&self, method: Method, uri: &str, body: Value) -> (StatusCode, Value) {
        call_json(&self.app, method, uri, &self.cookie, body).await
    }

    async fn review(&self) -> Vec<Value> {
        self.get("/api/scan/state").await.1["review"].as_array().unwrap().clone()
    }

    fn conn(&self) -> rusqlite::Connection {
        let admin = self.state.db.find_user_by_username("admin").unwrap().unwrap().user;
        rusqlite::Connection::open(self.state.user_store(&admin.id).unwrap().collection_db()).unwrap()
    }

    fn captures_dir(&self) -> PathBuf {
        let admin = self.state.db.find_user_by_username("admin").unwrap().unwrap().user;
        self.state.user_store(&admin.id).unwrap().captures_dir()
    }

    /// Two scanned Lightning Bolts committed from the tray into one collection entry (one
    /// batch, two scans), the newest captured as `cap-2`: (entry id, batch, capture numbers).
    async fn two_scanned_bolts(&self) -> (i64, String, Vec<i64>) {
        let mut numbers = Vec::new();
        for cid in ["cap-1", "cap-2"] {
            let a = self.upload("desk-1", cid, "Desk").await;
            numbers.push(a["capture"].as_i64().unwrap());
            let rid = self.review().await[0]["id"].as_i64().unwrap();
            let (st, v) = self
                .send(Method::POST, &format!("/api/review/{rid}/approve"), json!({"card_id": "c-bolt", "finish": "regular", "destination": "tray"}))
                .await;
            assert_eq!(st, StatusCode::OK, "{v}");
        }
        let (st, v) = self.send(Method::POST, "/api/scan/tray/commit", json!({})).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        let (entry, batch): (i64, String) = self
            .conn()
            .query_row("SELECT i.id, b.batch FROM inventory i JOIN inventory_batches b ON b.inventory_id = i.id", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        (entry, batch, numbers)
    }

    fn quantity(&self, entry: i64) -> Option<i64> {
        self.conn().query_row("SELECT quantity FROM inventory WHERE id = ?1", [entry], |r| r.get(0)).ok()
    }
}

#[tokio::test]
async fn a_collection_copy_goes_back_to_review() {
    let s = Server::start("p8-review").await;
    let (entry, batch, numbers) = s.two_scanned_bolts().await;
    // One more copy added by hand (not of the batch): the batch's undo must leave it
    let (st, _) = s.send(Method::PATCH, &format!("/api/collection/{entry}"), json!({"quantity": 3})).await;
    assert_eq!(st, StatusCode::OK);

    let (_, scans) = s.get(&format!("/api/collection/{entry}/scans")).await;
    let scans: Vec<String> = scans["scans"].as_array().unwrap().iter().map(|f| f.as_str().unwrap().to_string()).collect();
    assert_eq!(scans.len(), 2, "newest first: {scans:?}");
    let newest = scans[0].clone();
    // A direct add would have left this history row: Undo must not take this copy again
    s.conn()
        .execute(
            "INSERT INTO scan_tray (capture_id, station_id, capture_file, card_id, card_name, set_name, set_code, card_number,
                 rarity, type_line, price_usd, quantity, committed_inventory_id, scanned_at)
             VALUES ('cap-2', 'desk-1', ?1, 'c-bolt', 'Lightning Bolt', 'Mystical Archive', 'sta', '42', 'rare', 'Instant',
                 2.5, 1, ?2, '2026-12-18 10:00:00')",
            rusqlite::params![newest, entry],
        )
        .unwrap();

    let (st, v) = s.send(Method::POST, &format!("/api/collection/{entry}/to-review"), json!({"capture": newest})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(s.quantity(entry), Some(2), "one copy left the entry");
    let review = s.review().await;
    assert_eq!(review.len(), 1);
    assert_eq!(review[0]["capture_file"], newest.as_str());
    assert_eq!(review[0]["ocr_name"], "Lightning Bolt");
    assert_eq!(review[0]["ocr_set"], "sta");
    assert_eq!(review[0]["station_id"], "desk-1");
    assert_ne!(review[0]["capture_id"], "cap-2", "a capture id of its own");
    let (_, left) = s.get(&format!("/api/collection/{entry}/scans")).await;
    assert_eq!(left["scans"], json!([scans[1]]), "its scan went with it");
    assert!(s.captures_dir().join(&newest).is_file(), "the picture is kept for the review");

    // The same request again (its answer lost): that copy is gone, no other is taken
    let (st, v) = s.send(Method::POST, &format!("/api/collection/{entry}/to-review"), json!({"capture": newest})).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    assert_eq!(s.quantity(entry), Some(2));

    // The station asking about its old capture doesn't find (nor delete) the review item
    let (_, sync) = call(
        &s.app,
        Method::DELETE,
        &format!("/api/stations/desk-1/captures/{}/sync", numbers[1]),
        &[("X-Station-Token", &s.token)],
        Body::empty(),
    )
    .await;
    assert_eq!(sync["state"], "resolved", "{sync}");
    assert_eq!(s.review().await.len(), 1, "still waiting in review");
    // ... and its Undo has nothing of this copy to take back
    let (_, undo) = call(&s.app, Method::POST, "/api/stations/desk-1/undo", &[("X-Station-Token", &s.token)], Body::empty()).await;
    assert_eq!(undo["success"], false, "{undo}");
    assert_eq!(s.quantity(entry), Some(2));

    // The batch gave the copy up: its undo takes one copy (the one left of it), not two
    let (st, v) = s.send(Method::DELETE, &format!("/api/collection/batches/{batch}"), json!({})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(s.quantity(entry), Some(1), "the copy added by hand stays");

    // Approved again (the right printing this time), it is a card again
    let rid = review[0]["id"].as_i64().unwrap();
    let (st, v) = s.send(Method::POST, &format!("/api/review/{rid}/approve"), json!({"card_id": "c-sol"})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let sol: i64 = s.conn().query_row("SELECT quantity FROM inventory WHERE card_id = 'c-sol'", [], |r| r.get(0)).unwrap();
    assert_eq!(sol, 1);
}

#[tokio::test]
async fn the_last_copy_and_the_cards_that_cant_go() {
    let s = Server::start("p8-review-last").await;
    let (entry, _, _) = s.two_scanned_bolts().await;
    // Without naming a scan: the newest; twice, and the entry is gone with its last copy
    for left in [Some(1), None] {
        let (st, v) = s.send(Method::POST, &format!("/api/collection/{entry}/to-review"), json!({})).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        assert_eq!(s.quantity(entry), left);
    }
    assert_eq!(s.review().await.len(), 2);
    let (st, _) = s.send(Method::POST, &format!("/api/collection/{entry}/to-review"), json!({})).await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // A card typed in has no scan to review it by
    let (st, v) = s.send(Method::POST, "/api/collection", json!({"card_id": "c-sol", "quantity": 1})).await;
    assert!(st.is_success(), "{v}");
    let typed: i64 = s.conn().query_row("SELECT id FROM inventory WHERE card_id = 'c-sol'", [], |r| r.get(0)).unwrap();
    let (st, v) = s.send(Method::POST, &format!("/api/collection/{typed}/to-review"), json!({})).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");

    // A scan whose picture is gone from the disk: nothing to review, the card stays
    let a = s.upload("desk-1", "cap-9", "Desk").await;
    assert!(a["capture"].is_i64());
    let rid = s.review().await.iter().find(|r| r["capture_id"] == "cap-9").unwrap()["id"].as_i64().unwrap();
    s.send(Method::POST, &format!("/api/review/{rid}/approve"), json!({"card_id": "c-bolt"})).await;
    let (bolt, file): (i64, String) = s
        .conn()
        .query_row("SELECT inventory_id, file FROM inventory_captures ORDER BY id DESC LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap();
    std::fs::remove_file(s.captures_dir().join(&file)).unwrap();
    let (st, v) = s.send(Method::POST, &format!("/api/collection/{bolt}/to-review"), json!({"capture": file})).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    assert_eq!(s.quantity(bolt), Some(1));
}

#[tokio::test]
async fn share_links_show_scans_only_when_chosen() {
    let s = Server::start("p8-share").await;
    let (entry, _, _) = s.two_scanned_bolts().await;
    let newest = s.get(&format!("/api/collection/{entry}/scans")).await.1["scans"][0].as_str().unwrap().to_string();
    // A picture waiting in review: never shown
    s.upload("desk-1", "cap-r", "Desk").await;
    let in_review = s.review().await[0]["capture_file"].as_str().unwrap().to_string();

    let share = |body: Value| {
        let app = s.app.clone();
        let cookie = s.cookie.clone();
        async move {
            let (st, v) = call_json(&app, Method::POST, "/api/shares", &cookie, body).await;
            assert_eq!(st, StatusCode::CREATED, "{v}");
            v["share"]["token"].as_str().unwrap().to_string()
        }
    };
    let picture = |token: String, file: String| {
        let app = s.app.clone();
        async move {
            let (st, bytes, mime) = raw(&app, Method::GET, &format!("/api/share/{token}/captures/{file}"), &[], Body::empty()).await;
            (st, bytes.len(), mime)
        }
    };

    // Not chosen (the default, and every link made before): no scan named, none served
    let plain = share(json!({"scope": "collection"})).await;
    let (_, col) = call(&s.app, Method::GET, &format!("/api/share/{plain}/collection"), &[], Body::empty()).await;
    assert!(col["items"][0].get("scan").is_none(), "{}", col["items"][0]);
    assert_eq!(picture(plain.clone(), newest.clone()).await.0, StatusCode::NOT_FOUND);
    let (_, info) = call(&s.app, Method::GET, &format!("/api/share/{plain}/info"), &[], Body::empty()).await;
    assert_eq!(info["show_scans"], false);

    // Chosen: the newest scan of each entry, and that picture
    let scans = share(json!({"scope": "collection", "show_scans": true})).await;
    let (_, col) = call(&s.app, Method::GET, &format!("/api/share/{scans}/collection"), &[], Body::empty()).await;
    assert_eq!(col["items"][0]["scan"], newest.as_str());
    let (st, len, mime) = picture(scans.clone(), newest.clone()).await;
    assert_eq!(st, StatusCode::OK);
    assert!(len > 100);
    assert_eq!(mime, "image/jpeg");
    // ... never a review picture, nor anything outside the photos
    assert_eq!(picture(scans.clone(), in_review.clone()).await.0, StatusCode::NOT_FOUND);
    assert_eq!(picture(scans.clone(), "..%2Fcollection.db".into()).await.0, StatusCode::NOT_FOUND);
    assert_eq!(picture(scans.clone(), "frames".into()).await.0, StatusCode::NOT_FOUND);
    let (_, list) = s.get("/api/shares").await;
    assert!(list["shares"].as_array().unwrap().iter().any(|l| l["token"] == scans.as_str() && l["show_scans"] == true));

    // The share form's default ("Collection + Decks") makes a link, whichever way it is spelled
    for scope in ["collection+decks", "collection_and_decks"] {
        let (st, v) = s.send(Method::POST, "/api/shares", json!({"scope": scope})).await;
        assert_eq!(st, StatusCode::CREATED, "{scope}: {v}");
        assert_eq!(v["share"]["scope"], "collection+decks");
    }

    // A decks-only link shows no collection pictures, whatever it says
    let decks = share(json!({"scope": "decks", "show_scans": true})).await;
    assert_eq!(picture(decks, newest.clone()).await.0, StatusCode::NOT_FOUND);

    // Revoked: gone
    let (st, _) = s.send(Method::DELETE, &format!("/api/shares/{scans}"), json!({})).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(picture(scans, newest).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn stations_are_renamed_and_forgotten() {
    let s = Server::start("p8-stations").await;
    s.upload("desk-1", "cap-a", "Desk").await;
    let (_, list) = s.get("/api/stations").await;
    assert_eq!(list["stations"][0]["name"], "Desk");

    // Renamed by its owner, the name stays when the station says its own again
    let (st, v) = s.send(Method::PATCH, "/api/stations/desk-1", json!({"name": "Sorting table"})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    s.upload("desk-1", "cap-b", "Desk").await;
    let (_, list) = s.get("/api/stations").await;
    assert_eq!(list["stations"][0]["name"], "Sorting table");
    let (st, _) = s.send(Method::PATCH, "/api/stations/desk-1", json!({"name": "x".repeat(61)})).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    // An empty name gives the naming back to the station: its next capture names it
    let (st, _) = s.send(Method::PATCH, "/api/stations/desk-1", json!({"name": "  "})).await;
    assert_eq!(st, StatusCode::OK);
    s.upload("desk-1", "cap-b2", "Desk").await;
    let (_, list) = s.get("/api/stations").await;
    assert_eq!(list["stations"][0]["name"], "Desk");
    let (st, _) = s.send(Method::PATCH, "/api/stations/desk-1", json!({"name": "Sorting table"})).await;
    assert_eq!(st, StatusCode::OK);

    // Another user: someone's personal station is not theirs to find; a shared one is an admin's
    let (st, v) = s
        .send(Method::POST, "/api/admin/users", json!({"username": "bob", "display_name": "Bob", "password": "bobpassword123", "role": "member"}))
        .await;
    assert!(st.is_success(), "{v}");
    let bob = login(&s.app, "bob", "bobpassword123").await;
    let (st, _) = call_json(&s.app, Method::PATCH, "/api/stations/desk-1", &bob, json!({"name": "Mine"})).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = call_json(&s.app, Method::DELETE, "/api/stations/desk-1", &bob, json!({})).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    s.state.db.upsert_station("shared-1", "Shared", None).unwrap();
    let (st, _) = call_json(&s.app, Method::PATCH, "/api/stations/shared-1", &bob, json!({"name": "Mine"})).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = s.send(Method::PATCH, "/api/stations/shared-1", json!({"name": "Club table"})).await;
    assert_eq!(st, StatusCode::OK, "an admin can");

    // Forgotten: off the list; the cards it scanned stay where they are
    let waiting = s.review().await.len();
    assert_eq!(waiting, 3);
    // Not while a capture of it is still being read
    let admin = s.state.db.find_user_by_username("admin").unwrap().unwrap().user;
    let server_db = rusqlite::Connection::open(s.dir.join("server.db")).unwrap();
    server_db
        .execute(
            "INSERT INTO pending_captures (user_id, station_id, capture_id, file, created_at) VALUES (?1, 'desk-1', 'queued', 'queued.jpg', 0)",
            [&admin.id],
        )
        .unwrap();
    let (st, v) = s.send(Method::DELETE, "/api/stations/desk-1", json!({})).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    server_db.execute("DELETE FROM pending_captures WHERE capture_id = 'queued'", []).unwrap();
    let (st, v) = s.send(Method::DELETE, "/api/stations/desk-1", json!({})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (_, list) = s.get("/api/stations").await;
    assert!(list["stations"].as_array().unwrap().iter().all(|x| x["id"] != "desk-1"));
    assert_eq!(s.review().await.len(), waiting);
    let (st, _) = s.send(Method::DELETE, "/api/stations/desk-1", json!({})).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    // A forgotten station that sends again is back, with the name it says
    s.upload("desk-1", "cap-c", "Desk again").await;
    let (_, list) = s.get("/api/stations").await;
    assert!(list["stations"].as_array().unwrap().iter().any(|x| x["id"] == "desk-1" && x["name"] == "Desk again"));
}

#[tokio::test]
async fn a_forgotten_station_id_gives_nobody_the_old_cards() {
    let s = Server::start("p8-forget-reuse").await;
    // Bob, with a station token of his own
    let (st, v) = s
        .send(Method::POST, "/api/admin/users", json!({"username": "bob", "display_name": "Bob", "password": "bobpassword123", "role": "member"}))
        .await;
    assert!(st.is_success(), "{v}");
    let bob = login(&s.app, "bob", "bobpassword123").await;
    let (st, tok) = call_json(&s.app, Method::POST, "/api/station-tokens", &bob, json!({"label": "Bob's", "shared": false})).await;
    assert_eq!(st, StatusCode::CREATED);
    let bob_token = tok["token"].as_str().unwrap().to_string();

    for (station, shared) in [("desk-1", false), ("club-1", true)] {
        // The admin's card from this station waits in review; the station is forgotten
        let n = if shared {
            s.state.db.upsert_station(station, "Club", None).unwrap();
            let (st, _) = s.send(Method::POST, &format!("/api/stations/{station}/claim"), json!({})).await;
            assert_eq!(st, StatusCode::OK);
            let (st, tok) = s.send(Method::POST, "/api/station-tokens", json!({"label": "Club", "shared": true})).await;
            assert_eq!(st, StatusCode::CREATED);
            let shared_token = tok["token"].as_str().unwrap().to_string();
            let a = upload_with(&s, station, "old-cap", "Club", &shared_token).await;
            a["capture"].as_i64().unwrap()
        } else {
            s.upload(station, "old-cap", "Desk").await["capture"].as_i64().unwrap()
        };
        let waiting = s.review().await.len();
        assert!(waiting >= 1);
        let (st, v) = s.send(Method::DELETE, &format!("/api/stations/{station}"), json!({})).await;
        assert_eq!(st, StatusCode::OK, "{v}");

        // Bob's station takes the id: the old capture is no longer on record for anyone
        upload_with(&s, station, "bob-cap", "Bob's desk", &bob_token).await;
        let sync = format!("/api/stations/{station}/captures/{n}/sync");
        let (st, _) = call(&s.app, Method::DELETE, &sync, &[("X-Station-Token", &bob_token)], Body::empty()).await;
        assert_eq!(st, StatusCode::NOT_FOUND, "{station}: the old capture's record is gone");
        let (st, _) = call(&s.app, Method::GET, &format!("/api/stations/{station}/captures/{n}"), &[("X-Station-Token", &bob_token)], Body::empty()).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        // Sending the old capture id again is a new capture of Bob's, not the admin's answer
        let again = upload_with(&s, station, "old-cap", "Bob's desk", &bob_token).await;
        assert_ne!(again["capture"].as_i64(), Some(n), "{again}");
        assert_eq!(s.review().await.len(), waiting, "{station}: the admin's cards are untouched");
        // Bob's queue holds his own two captures of each round, nothing of the admin's
        let (_, bob_state) = call(&s.app, Method::GET, "/api/scan/state", &[("cookie", &bob)], Body::empty()).await;
        let rounds = if shared { 2 } else { 1 };
        assert_eq!(bob_state["review"].as_array().unwrap().len(), 2 * rounds, "{bob_state}");
    }
}

async fn upload_with(s: &Server, station: &str, capture_id: &str, name: &str, token: &str) -> Value {
    let img = image::RgbImage::from_pixel(32, 44, image::Rgb([90, 30, 60]));
    let mut jpg = Vec::new();
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut std::io::Cursor::new(&mut jpg), image::ImageFormat::Jpeg)
        .unwrap();
    let b = "----phase8reuse";
    let mut body = Vec::new();
    body.extend_from_slice(
        format!(
            "--{b}\r\nContent-Disposition: form-data; name=\"wait\"\r\n\r\n10\r\n\
             --{b}\r\nContent-Disposition: form-data; name=\"capture_id\"\r\n\r\n{capture_id}\r\n\
             --{b}\r\nContent-Disposition: form-data; name=\"name\"\r\n\r\n{name}\r\n\
             --{b}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"card.jpg\"\r\nContent-Type: image/jpeg\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(&jpg);
    body.extend_from_slice(format!("\r\n--{b}--\r\n").as_bytes());
    let (st, v) = call(
        &s.app,
        Method::POST,
        &format!("/api/stations/{station}/captures"),
        &[("X-Station-Token", token), ("content-type", &format!("multipart/form-data; boundary={b}"))],
        Body::from(body),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    v
}

/// A stand-in OpenAI: answers Lightning Bolt, or fails echoing the request's Authorization
/// header (as an address with a key in it would be echoed in an error).
async fn start_fake_openai(fail: bool) -> (std::sync::Arc<std::sync::atomic::AtomicUsize>, String) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let asked = std::sync::Arc::new(AtomicUsize::new(0));
    let counter = asked.clone();
    let app = axum::Router::new().route(
        "/v1/chat/completions",
        axum::routing::post(move |headers: axum::http::HeaderMap| {
            let counter = counter.clone();
            async move {
                counter.fetch_add(1, Ordering::SeqCst);
                if fail {
                    let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
                    return (StatusCode::INTERNAL_SERVER_ERROR, axum::Json(json!({"error": format!("bad request with {auth}")})));
                }
                let content = r#"{"name":"Lightning Bolt","set_code":"sta","collector_number":"42","foil":false}"#;
                (StatusCode::OK, axum::Json(json!({"choices": [{"message": {"content": content}}]})))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (asked, format!("http://{addr}/v1"))
}

#[tokio::test]
async fn search_with_ai_only_when_asked() {
    use std::sync::atomic::Ordering;
    let s = Server::start("p8-ai").await;
    let (asked, base) = start_fake_openai(false).await;

    // Off: not offered, and refused
    s.upload("desk-1", "cap-x", "Desk").await;
    let rid = s.review().await[0]["id"].as_i64().unwrap();
    assert_eq!(s.get("/api/scan/state").await.1["ai_search"], false);
    let (st, _) = s.send(Method::POST, &format!("/api/review/{rid}/ai"), json!({})).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let (st, v) = s
        .send(Method::PATCH, "/api/admin/vision-ai", json!({"enabled": true, "provider": "openai", "api_key": "sk-test-SECRET", "base_url": base}))
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(s.get("/api/scan/state").await.1["ai_search"], true);

    // Scanning never asks it: a card not read waits in review
    let a = s.upload("desk-1", "cap-y", "Desk").await;
    assert_eq!(a["status"], "review", "{a}");
    assert_eq!(asked.load(Ordering::SeqCst), 0, "no picture sent while scanning");

    // The button asks, once, and the guess names the card
    let (st, v) = s.send(Method::POST, &format!("/api/review/{rid}/ai"), json!({})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    assert_eq!(v["guess"]["name"], "Lightning Bolt");
    assert_eq!(v["card"]["id"], "c-bolt");
    assert_eq!(s.review().await.len(), 2, "nothing approved by itself");

    // A provider that fails: a 502, the key never in the message
    let (_, bad) = start_fake_openai(true).await;
    s.send(Method::PATCH, "/api/admin/vision-ai", json!({"base_url": bad})).await;
    let (st, v) = s.send(Method::POST, &format!("/api/review/{rid}/ai"), json!({})).await;
    assert_eq!(st, StatusCode::BAD_GATEWAY, "{v}");
    assert!(!v.to_string().contains("sk-test-SECRET"), "{v}");
    assert!(v.to_string().contains("***"), "{v}");
}

#[tokio::test]
async fn the_review_workspace_adds_several_finishes_and_undoes_an_approval() {
    let s = Server::start("phase13-review").await;
    // A Bolt already in the box: an approval merges into it, and its Undo leaves it be
    let (st, v) = s
        .send(Method::POST, "/api/collection", json!({"card_id": "c-bolt", "quantity": 1, "finish": "regular", "condition": "Near Mint", "location": "Box"}))
        .await;
    assert!(st.is_success(), "{v}");
    let mine: i64 = s.conn().query_row("SELECT id FROM inventory", [], |r| r.get(0)).unwrap();

    s.upload("desk-1", "cap-a", "Desk").await;
    s.upload("desk-1", "cap-b", "Desk").await;
    let queue = s.review().await;
    assert_eq!(queue.len(), 2);
    let first = queue[0].clone();
    let rid = first["id"].as_i64().unwrap();

    // Refused, nothing changed: a finish the printing lacks; every quantity 0
    let (st, v) = s
        .send(Method::POST, &format!("/api/review/{rid}/approve"), json!({"card_id": "c-sol", "finishes": [{"finish": "foil", "quantity": 1}]}))
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    let (st, v) = s
        .send(Method::POST, &format!("/api/review/{rid}/approve"), json!({"card_id": "c-bolt", "finishes": [{"finish": "foil", "quantity": 0}]}))
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    let (st, v) = s
        .send(Method::POST, &format!("/api/review/{rid}/approve"), json!({"card_id": "c-bolt", "finishes": [{"finish": "foil", "quantity": 1}, {"finish": "foil", "quantity": 1}]}))
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    assert_eq!(s.review().await.len(), 2);

    // Two regular and one foil at once; the photo goes with the first finish
    let (st, v) = s
        .send(
            Method::POST,
            &format!("/api/review/{rid}/approve"),
            json!({"card_id": "c-bolt", "condition": "Near Mint", "location": "Box",
                   "finishes": [{"finish": "regular", "quantity": 2}, {"finish": "foil", "quantity": 1}]}),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["review_undo"], "Lightning Bolt");
    assert_eq!(s.quantity(mine), Some(3));
    let foil: (i64, i64) = s
        .conn()
        .query_row("SELECT id, quantity FROM inventory WHERE finish = 'foil'", [], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap();
    assert_eq!(foil.1, 1);
    let scans = |id: i64| -> i64 {
        s.conn().query_row("SELECT COUNT(*) FROM inventory_captures WHERE inventory_id = ?1", [id], |r| r.get(0)).unwrap()
    };
    assert_eq!((scans(mine), scans(foil.0)), (1, 0));
    assert_eq!(s.get("/api/scan/state").await.1["review_undo"], "Lightning Bolt");

    // Undo: only what the approval added goes; the item is back as it was, by its id
    let (st, v) = s.send(Method::POST, "/api/review/undo", json!({})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(s.quantity(mine), Some(1));
    assert_eq!(scans(mine), 0);
    assert_eq!(s.quantity(foil.0), None);
    let back = s.review().await;
    assert_eq!(back.len(), 2);
    for key in ["id", "capture_id", "station_id", "capture_file", "reason", "ocr_name", "created_at"] {
        assert_eq!(back[0][key], first[key], "{key}");
    }
    assert!(s.get("/api/scan/state").await.1["review_undo"].is_null());
    let (st, _) = s.send(Method::POST, "/api/review/undo", json!({})).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // An entry changed since (lowered): the Undo is refused, nothing changed
    let (st, v) = s
        .send(Method::POST, &format!("/api/review/{rid}/approve"), json!({"card_id": "c-bolt", "location": "Box", "finishes": [{"finish": "regular", "quantity": 2}]}))
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    s.conn().execute("UPDATE inventory SET quantity = 2 WHERE id = ?1", [mine]).unwrap();
    let (st, v) = s.send(Method::POST, "/api/review/undo", json!({})).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    assert_eq!(s.quantity(mine), Some(2));
    assert_eq!(s.review().await.len(), 1);
    // It can never work now: the Undo is no longer offered
    assert!(s.get("/api/scan/state").await.1["review_undo"].is_null());

    // To the scanned cards, two copies; once added to the collection the Undo is refused
    let rid2 = s.review().await[0]["id"].as_i64().unwrap();
    let (st, v) = s
        .send(Method::POST, &format!("/api/review/{rid2}/approve"), json!({"card_id": "c-bolt-show", "destination": "tray", "finishes": [{"finish": "foil", "quantity": 2}]}))
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["tray_item"]["quantity"], 2);
    let (st, v) = s.send(Method::POST, "/api/scan/tray/commit", json!({})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, v) = s.send(Method::POST, "/api/review/undo", json!({})).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    assert!(s.review().await.is_empty());

    // The search: treatment, collector number (leading zeros), an unknown treatment
    let (_, v) = s.get("/api/cards/search?q=bolt&treatment=showcase").await;
    let ids: Vec<&str> = v["cards"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["c-bolt-show"]);
    assert_eq!(v["cards"][0]["treatments"], json!(["Borderless", "Showcase", "Surge Foil"]));
    let (_, v) = s.get("/api/cards/search?q=bolt&treatment=regular").await;
    assert_eq!(v["cards"][0]["id"], "c-bolt");
    assert_eq!(v["count"], 1);
    let (_, v) = s.get("/api/cards/search?set=sta&number=042").await;
    assert_eq!(v["cards"][0]["id"], "c-bolt");
    assert_eq!(v["count"], 1);
    let (st, _) = s.get("/api/cards/search?q=bolt&treatment=bogus").await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (_, v) = s.get("/api/cards/treatments").await;
    assert_eq!(v["treatments"].as_array().unwrap().len(), 8);
    // Older card data without the treatment details: say so, never every card
    rusqlite::Connection::open(s.dir.join("cards_database.db"))
        .unwrap()
        .execute_batch("ALTER TABLE cards DROP COLUMN frame_effects")
        .unwrap();
    let (st, v) = s.get("/api/cards/search?q=bolt&treatment=showcase").await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    assert!(v.to_string().contains("update the card data"), "{v}");
    let (st, v) = s.get("/api/cards/search?q=bolt&treatment=borderless").await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["count"], 1);
}

/// The page's − / + send a change, not a count: a copy added meanwhile (a scan, another tab) stays
#[tokio::test]
async fn a_quantity_change_adds_to_what_the_entry_has_now() {
    let s = Server::start("p8-delta").await;
    let (entry, _batch, _numbers) = s.two_scanned_bolts().await;
    // Another tab sets 5; this page, which still shows 2, clicks + : 6, not 3
    let (st, _) = s.send(Method::PATCH, &format!("/api/collection/{entry}"), json!({"quantity": 5})).await;
    assert_eq!(st, StatusCode::OK);
    let (st, v) = s.send(Method::PATCH, &format!("/api/collection/{entry}"), json!({"quantity_delta": 1})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["item"]["quantity"], 6);
    let (_, v) = s.send(Method::PATCH, &format!("/api/collection/{entry}"), json!({"quantity_delta": -2})).await;
    assert_eq!(v["item"]["quantity"], 4);
    // Never to 0 or below this way (a delete is its own action), and never overflow
    let (st, _) = s.send(Method::PATCH, &format!("/api/collection/{entry}"), json!({"quantity_delta": -4})).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = s.send(Method::PATCH, &format!("/api/collection/{entry}"), json!({"quantity_delta": i64::MAX})).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}
