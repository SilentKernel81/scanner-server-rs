//! Station captures on record (porting plan, Phase 2), through the HTTP routes the stations and
//! the Android app use:
//! - an upload sent again (same capture_id) is the same capture: same number, same answer,
//!   no second card; a capture whose reading failed is read again when sent again;
//! - `GET .../captures/{n}` answers pending / the settled answer / 404;
//! - the answer has the fields the phone parses (`ServerOutcome.parse`);
//! - `.../captures/{n}/sync` follows the copy (review -> scanned -> removed / resolved) and never
//!   touches the collection; `?sync_key=` makes the question exact;
//! - `POST .../undo` takes back the station's last card;
//! - one user's station token can't act on another user's station;
//! - a queued capture already read before a restart is answered from its rows, not read again.
//! Everything runs on a temporary data folder.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use card_server::collection_db::CollectionDb;
use card_server::scryfall::{write_cards_db_atomic, ScryfallCard};
use card_server::state::AppState;
use card_server::{build_router, pending::spawn_pending_worker};
use serde_json::{json, Value};
use std::path::PathBuf;
use tower::ServiceExt;

/// One server at a time: each starts its own ONNX sessions, and several on the GPU at once in
/// one test process crash ONNX Runtime's WebGPU backend (seen: SIGSEGV). A server has one.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Server {
    dir: PathBuf,
    state: AppState,
    app: axum::Router,
    worker: tokio::task::JoinHandle<()>,
    cookie: String,
    token: String,
    // Last: released after Drop has stopped the worker and removed the folder
    _serial: tokio::sync::MutexGuard<'static, ()>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.worker.abort();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn call(
    app: &axum::Router,
    method: Method,
    uri: &str,
    headers: &[(&str, &str)],
    body: Body,
) -> (StatusCode, Value) {
    let mut req = Request::builder().method(method).uri(uri);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let res = app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn call_json(app: &axum::Router, method: Method, uri: &str, cookie: &str, body: Value) -> (StatusCode, Value) {
    call(
        app,
        method,
        uri,
        &[("cookie", cookie), ("content-type", "application/json")],
        Body::from(body.to_string()),
    )
    .await
}

fn cookie_of(res: &axum::response::Response) -> String {
    res.headers()
        .get("set-cookie")
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string()
}

async fn personal_token(app: &axum::Router, cookie: &str) -> String {
    let (st, tok) = call_json(app, Method::POST, "/api/station-tokens", cookie, json!({"label": "Desk", "shared": false})).await;
    assert_eq!(st, StatusCode::CREATED);
    tok["token"].as_str().unwrap().to_string()
}

impl Server {
    async fn start(prefix: &str) -> Self {
        let serial = SERIAL.lock().await;
        // The CPU reader: same answers, no GPU needed on the machine running the tests
        std::env::set_var("OCR_PROVIDER", "cpu");
        let dir = std::env::temp_dir().join(format!("{prefix}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let catalog: Vec<ScryfallCard> = serde_json::from_str(
            r#"[{"id": "c-bolt", "name": "Lightning Bolt", "set": "sta", "set_name": "Mystical Archive",
                 "collector_number": "42", "rarity": "rare", "type_line": "Instant", "finishes": ["nonfoil", "foil"],
                 "prices": {"usd": "2.50"}},
                {"id": "ltr-208", "name": "Gandalf's Sanction", "set": "ltr", "set_name": "Tales of Middle-earth",
                 "collector_number": "208", "rarity": "uncommon", "type_line": "Sorcery", "finishes": ["nonfoil", "foil"],
                 "prices": {"usd": "0.25"}}]"#,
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
        let token = personal_token(&app, &cookie).await;
        Server { dir, state, app, worker, cookie, token, _serial: serial }
    }

    /// Upload a plain picture (it can't be read, so it goes to review) as `capture_id`.
    async fn upload(&self, station: &str, capture_id: &str, wait: &str) -> (StatusCode, Value) {
        self.upload_with(station, capture_id, wait, &self.token).await
    }

    async fn upload_with(&self, station: &str, capture_id: &str, wait: &str, token: &str) -> (StatusCode, Value) {
        let img = image::RgbImage::from_pixel(32, 44, image::Rgb([40, 80, 120]));
        let mut jpg = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut jpg), image::ImageFormat::Jpeg)
            .unwrap();
        let b = "----stationcapturetest";
        let mut body = Vec::new();
        body.extend_from_slice(
            format!(
                "--{b}\r\nContent-Disposition: form-data; name=\"wait\"\r\n\r\n{wait}\r\n\
                 --{b}\r\nContent-Disposition: form-data; name=\"capture_id\"\r\n\r\n{capture_id}\r\n\
                 --{b}\r\nContent-Disposition: form-data; name=\"accepts\"\r\n\r\ncard_back\r\n\
                 --{b}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"card.jpg\"\r\nContent-Type: image/jpeg\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(&jpg);
        body.extend_from_slice(format!("\r\n--{b}--\r\n").as_bytes());
        call(
            &self.app,
            Method::POST,
            &format!("/api/stations/{station}/captures"),
            &[("X-Station-Token", token), ("content-type", &format!("multipart/form-data; boundary={b}"))],
            Body::from(body),
        )
        .await
    }

    /// Upload `jpg` as `capture_id`, taken at `captured_at_ms` by the station.
    async fn upload_taken(&self, station: &str, capture_id: &str, jpg: &[u8], captured_at_ms: i64) -> (StatusCode, Value) {
        let b = "----stationcapturetest";
        let mut body = Vec::new();
        body.extend_from_slice(
            format!(
                "--{b}\r\nContent-Disposition: form-data; name=\"wait\"\r\n\r\n60\r\n\
                 --{b}\r\nContent-Disposition: form-data; name=\"capture_id\"\r\n\r\n{capture_id}\r\n\
                 --{b}\r\nContent-Disposition: form-data; name=\"captured_at_ms\"\r\n\r\n{captured_at_ms}\r\n\
                 --{b}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"card.jpg\"\r\nContent-Type: image/jpeg\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(jpg);
        body.extend_from_slice(format!("\r\n--{b}--\r\n").as_bytes());
        call(
            &self.app,
            Method::POST,
            &format!("/api/stations/{station}/captures"),
            &[("X-Station-Token", &self.token), ("content-type", &format!("multipart/form-data; boundary={b}"))],
            Body::from(body),
        )
        .await
    }

    async fn station_get(&self, uri: &str) -> (StatusCode, Value) {
        call(&self.app, Method::GET, uri, &[("X-Station-Token", &self.token)], Body::empty()).await
    }

    async fn station_send(&self, method: Method, uri: &str) -> (StatusCode, Value) {
        call(&self.app, method, uri, &[("X-Station-Token", &self.token)], Body::empty()).await
    }

    async fn scan_state(&self) -> Value {
        call(&self.app, Method::GET, "/api/scan/state", &[("cookie", &self.cookie)], Body::empty()).await.1
    }

    fn inventory_rows(&self) -> i64 {
        let admin = self.state.db.find_user_by_username("admin").unwrap().unwrap().user;
        let store = self.state.user_store(&admin.id).unwrap();
        rusqlite::Connection::open(store.collection_db())
            .unwrap()
            .query_row("SELECT COUNT(*) FROM inventory", [], |r| r.get(0))
            .unwrap()
    }

    fn admin_collection(&self) -> CollectionDb {
        let admin = self.state.db.find_user_by_username("admin").unwrap().unwrap().user;
        let store = self.state.user_store(&admin.id).unwrap();
        CollectionDb::open(&store.collection_db()).unwrap()
    }
}

/// The fields `ServerOutcome.parse` (Android) reads, with the types it reads them as.
fn assert_phone_answer(a: &Value) {
    let status = a["status"].as_str().expect("status");
    assert!(["added", "review", "pending", "card_back"].contains(&status), "phone-unknown status {status}");
    assert!(a["capture"].is_i64(), "capture must be an integer: {a}");
    if status != "pending" {
        assert!(a["sync_key"].as_str().is_some_and(|k| !k.is_empty()), "sync_key: {a}");
    }
    if status == "review" {
        assert!(a["reason"].is_string(), "reason: {a}");
        let read = a["read"].as_object().expect("read object");
        for k in ["name", "number", "set"] {
            assert!(read.get(k).is_some_and(Value::is_string), "read.{k}: {a}");
        }
    }
    if status == "added" {
        let card = a["card"].as_object().expect("card object");
        for k in ["name", "set", "number", "finish"] {
            assert!(card.get(k).is_some_and(Value::is_string), "card.{k}: {a}");
        }
    }
}

#[tokio::test]
async fn an_upload_sent_again_is_the_same_capture() {
    let s = Server::start("cap-repeat").await;
    let (st1, a1) = s.upload("desk-1", "phone-cap-1", "10").await;
    assert_eq!(st1, StatusCode::OK, "{a1}");
    assert_eq!(a1["status"], "review");
    assert_phone_answer(&a1);
    assert_eq!(a1["capture"], 1);

    // The phone got no answer and sends it again: the same capture, not a second card
    let (st2, a2) = s.upload("desk-1", "phone-cap-1", "10").await;
    assert_eq!(st2, StatusCode::OK);
    assert_eq!(a2["capture"], 1);
    assert_eq!(a2["sync_key"], a1["sync_key"]);
    assert!(a2.get("recovered").is_none(), "answered from the record, not queued and read again: {a2}");
    assert_eq!(s.state.db.pending_capture_count(), 0, "nothing queued for the repeat");
    assert_eq!(s.scan_state().await["review_count"], 1);

    // A new capture gets the next number
    let (_, a3) = s.upload("desk-1", "phone-cap-2", "10").await;
    assert_eq!(a3["capture"], 2);
    assert_eq!(s.scan_state().await["review_count"], 2);

    // The outcome can be asked for later; an unknown number is 404 with a message the phone shows
    let (st4, a4) = s.station_get("/api/stations/desk-1/captures/1").await;
    assert_eq!(st4, StatusCode::OK);
    assert_eq!(a4["sync_key"], a1["sync_key"]);
    let (st5, a5) = s.station_get("/api/stations/desk-1/captures/99").await;
    assert_eq!(st5, StatusCode::NOT_FOUND);
    assert!(a5["message"].as_str().is_some_and(|m| !m.is_empty()), "{a5}");
}

#[tokio::test]
async fn wait_zero_answers_pending_and_the_probe_settles() {
    let s = Server::start("cap-pending").await;
    let (st, a) = s.upload("desk-1", "station-cap-1", "0").await;
    assert_eq!(st, StatusCode::ACCEPTED);
    assert_eq!(a["status"], "pending");
    assert_phone_answer(&a);
    let n = a["capture"].as_i64().unwrap();
    let mut settled = Value::Null;
    for _ in 0..60 {
        let (code, ans) = s.station_get(&format!("/api/stations/desk-1/captures/{n}")).await;
        if code == StatusCode::OK {
            settled = ans;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(settled["status"], "review", "{settled}");
    assert_phone_answer(&settled);
}

#[tokio::test]
async fn a_capture_whose_reading_failed_is_read_again_when_sent_again() {
    let s = Server::start("cap-retry").await;
    let (_, a1) = s.upload("desk-1", "cap-x", "10").await;
    // As if its reading had failed
    s.state
        .db
        .settle_capture("desk-1", "cap-x", "error", &json!({"success": false, "status": "error"}))
        .unwrap();
    let admin_cdb = s.admin_collection();
    let rid = admin_cdb.capture_rows("desk-1", "cap-x").unwrap().1.unwrap();
    admin_cdb.discard_review_item(rid).unwrap();

    let (st2, a2) = s.upload("desk-1", "cap-x", "10").await;
    assert_eq!(st2, StatusCode::OK);
    assert_eq!(a2["status"], "review", "read again: {a2}");
    assert_eq!(a2["capture"], a1["capture"], "still the same capture");
    assert_eq!(s.scan_state().await["review_count"], 1);
}

#[tokio::test]
async fn sync_follows_the_copy_and_never_touches_the_collection() {
    let s = Server::start("cap-sync").await;
    let (_, a) = s.upload("desk-1", "cap-s", "10").await;
    let n = a["capture"].as_i64().unwrap();
    let key = a["sync_key"].as_str().unwrap().to_string();
    let sync = format!("/api/stations/desk-1/captures/{n}/sync");

    assert_eq!(s.station_get(&sync).await.1["state"], "review");

    // A number that now names another capture is refused, not answered
    let (bad, _) = s.station_get(&format!("{sync}?sync_key=not-the-key")).await;
    assert_eq!(bad, StatusCode::CONFLICT);

    // Approved into the scanned cards: the same capture is "scanned" there
    let rid = s.scan_state().await["review"][0]["id"].as_i64().unwrap();
    let (ok, body) = call_json(
        &s.app,
        Method::POST,
        &format!("/api/review/{rid}/approve"),
        &s.cookie,
        json!({"card_id": "c-bolt", "finish": "regular", "destination": "tray"}),
    )
    .await;
    assert_eq!(ok, StatusCode::OK, "{body}");
    assert_eq!(s.station_get(&format!("{sync}?sync_key={key}")).await.1["state"], "scanned");

    // DELETE takes it out of the scanned cards, and only that
    let (_, del) = s.station_send(Method::DELETE, &format!("{sync}?sync_key={key}")).await;
    assert_eq!(del["state"], "removed");
    assert_eq!(s.scan_state().await["tray"].as_array().unwrap().len(), 0);
    assert_eq!(s.station_get(&sync).await.1["state"], "resolved");

    // A card that went into the collection is "resolved", and DELETE leaves it there
    let (_, b) = s.upload("desk-1", "cap-t", "10").await;
    let n2 = b["capture"].as_i64().unwrap();
    let rid2 = s.scan_state().await["review"][0]["id"].as_i64().unwrap();
    call_json(&s.app, Method::POST, &format!("/api/review/{rid2}/approve"), &s.cookie,
        json!({"card_id": "c-bolt", "finish": "regular", "destination": "tray"})).await;
    let (c, _) = call_json(&s.app, Method::POST, "/api/scan/tray/commit", &s.cookie, json!({})).await;
    assert_eq!(c, StatusCode::OK);
    let before = s.inventory_rows();
    let (_, del2) = s.station_send(Method::DELETE, &format!("/api/stations/desk-1/captures/{n2}/sync")).await;
    assert_eq!(del2["state"], "resolved");
    assert_eq!(s.inventory_rows(), before, "the collection is never touched");
}

#[tokio::test]
async fn undo_takes_back_the_stations_last_card() {
    let s = Server::start("cap-undo").await;
    s.upload("desk-1", "cap-u", "10").await;
    let rid = s.scan_state().await["review"][0]["id"].as_i64().unwrap();
    call_json(&s.app, Method::POST, &format!("/api/review/{rid}/approve"), &s.cookie,
        json!({"card_id": "c-bolt", "finish": "regular", "destination": "tray"})).await;

    let (st, a) = s.station_send(Method::POST, "/api/stations/desk-1/undo").await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(a["success"], true);
    assert_eq!(a["name"], "Lightning Bolt");
    let (_, again) = s.station_send(Method::POST, "/api/stations/desk-1/undo").await;
    assert_eq!(again["success"], false);
    assert_eq!(again["message"], "Nothing to undo");
}

#[tokio::test]
async fn another_users_token_cannot_act_on_this_station() {
    let s = Server::start("cap-tokens").await;
    let (_, a) = s.upload("desk-1", "cap-a", "10").await;
    let n = a["capture"].as_i64().unwrap();

    let (created, _) = call_json(&s.app, Method::POST, "/api/admin/users", &s.cookie,
        json!({"username": "bob", "display_name": "Bob", "password": "bobspassword123", "role": "member"})).await;
    assert_eq!(created, StatusCode::CREATED);
    let login = s
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/login")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"username":"bob","password":"bobspassword123"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    let bob_cookie = cookie_of(&login);
    let bob_token = personal_token(&s.app, &bob_cookie).await;

    for (method, uri) in [
        (Method::GET, format!("/api/stations/desk-1/captures/{n}")),
        (Method::GET, format!("/api/stations/desk-1/captures/{n}/sync")),
        (Method::DELETE, format!("/api/stations/desk-1/captures/{n}/sync")),
        (Method::POST, "/api/stations/desk-1/undo".to_string()),
    ] {
        let (code, _) = call(&s.app, method.clone(), &uri, &[("X-Station-Token", &bob_token)], Body::empty()).await;
        assert_eq!(code, StatusCode::FORBIDDEN, "{method} {uri}");
    }
    let (up, _) = s.upload_with("desk-1", "cap-bob", "10", &bob_token).await;
    assert_eq!(up, StatusCode::FORBIDDEN, "no cards into another user's station");
    assert_eq!(s.scan_state().await["review_count"], 1, "admin's review queue untouched");
}

#[tokio::test]
async fn a_capture_read_before_a_restart_is_not_read_twice() {
    let s = Server::start("cap-recover").await;
    let admin = s.state.db.find_user_by_username("admin").unwrap().unwrap().user;
    s.state.db.upsert_station("desk-1", "desk-1", Some(&admin.id)).unwrap();
    s.state.db.register_capture("desk-1", "cap-r", &admin.id, "key-r").unwrap();
    // Its result was written, then the server stopped before the queue row was removed
    let cdb = s.admin_collection();
    cdb.add_review_item("cap-r", "desk-1", "cap-r.jpg", "not read", "", "", "", "regular", "").unwrap();
    let store = s.state.user_store(&admin.id).unwrap();
    std::fs::write(store.captures_dir().join("cap-r.jpg"), b"not a picture").unwrap();
    s.state.db.enqueue_pending_capture(&admin.id, "desk-1", "cap-r", "cap-r.jpg", "", "auto", 1).unwrap();
    s.state.pending_notify.notify_one();

    let mut answer = Value::Null;
    for _ in 0..60 {
        let (code, a) = s.station_get("/api/stations/desk-1/captures/1").await;
        if code == StatusCode::OK {
            answer = a;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(answer["status"], "review", "{answer}");
    assert_eq!(answer["recovered"], true);
    assert_eq!(answer["sync_key"], "key-r");
    assert_eq!(s.scan_state().await["review_count"], 1, "not queued for review a second time");
}

#[tokio::test]
async fn a_capture_on_record_but_never_queued_is_read_when_sent_again() {
    let s = Server::start("cap-stuck").await;
    let admin = s.state.db.find_user_by_username("admin").unwrap().unwrap().user;
    s.state.db.upsert_station("desk-1", "desk-1", Some(&admin.id)).unwrap();
    // The server stopped between putting it on record and queueing it
    s.state.db.register_capture("desk-1", "cap-lost", &admin.id, "key-lost").unwrap();

    let (code, a) = s.upload("desk-1", "cap-lost", "10").await;
    assert_eq!(code, StatusCode::OK, "read now, not 'pending' forever: {a}");
    assert_eq!(a["status"], "review");
    assert_eq!(a["capture"], 1);
    assert_eq!(a["sync_key"], "key-lost");
    assert_eq!(s.scan_state().await["review_count"], 1);
}

#[tokio::test]
async fn a_repeat_is_answered_after_a_shared_station_is_released() {
    let s = Server::start("cap-released").await;
    let (c, tok) = call_json(&s.app, Method::POST, "/api/station-tokens", &s.cookie, json!({"label": "Hall", "shared": true})).await;
    assert_eq!(c, StatusCode::CREATED, "{tok}");
    let shared = tok["token"].as_str().unwrap().to_string();
    // Seen once, then claimed
    let (first, _) = s.upload_with("hall", "warmup", "10", &shared).await;
    assert_eq!(first, StatusCode::CONFLICT, "unclaimed shared station refuses cards");
    let (claim, body) = call_json(&s.app, Method::POST, "/api/stations/hall/claim", &s.cookie, json!({})).await;
    assert_eq!(claim, StatusCode::OK, "{body}");
    let (_, a1) = s.upload_with("hall", "cap-h", "10", &shared).await;
    assert_eq!(a1["status"], "review", "{a1}");
    let (rel, body) = call_json(&s.app, Method::POST, "/api/stations/hall/release", &s.cookie, json!({})).await;
    assert_eq!(rel, StatusCode::OK, "{body}");

    let (again, a2) = s.upload_with("hall", "cap-h", "10", &shared).await;
    assert_eq!(again, StatusCode::OK, "answered from the record: {a2}");
    assert_eq!(a2["capture"], a1["capture"]);
    let (new, _) = s.upload_with("hall", "cap-new", "10", &shared).await;
    assert_eq!(new, StatusCode::CONFLICT, "a new card still needs a claim");
}

/// A sorted stack: the same card dropped again and again. Each copy is counted; only a card taken
/// twice faster than a drop (default 1000 ms, between the times the pictures were taken) is held
/// for review. Needs a real card picture and the OCR models (skipped without them).
#[tokio::test]
async fn a_sorted_stack_counts_every_copy_and_holds_a_double() {
    let fixture = std::path::Path::new("/home/fsibinel/Projects/scanner-server/brag-output/work/card.jpg");
    if !(fixture.is_file()
        && card_ocr::find_bundle(None).is_some()
        && card_cv::ort_loader::find_ort_dylib().is_some())
    {
        eprintln!("skipped: no real card picture or OCR models here");
        return;
    }
    let jpg = std::fs::read(fixture).unwrap();
    let s = Server::start("cap-sorted").await;
    let t0 = 1_800_000_000_000_i64;

    let (_, a) = s.upload_taken("desk-1", "copy-1", &jpg, t0).await;
    assert_eq!(a["status"], "added", "{a}");
    assert_eq!(a["card"]["name"], "Gandalf's Sanction");
    // The next copy, a drop later
    let (_, b) = s.upload_taken("desk-1", "copy-2", &jpg, t0 + 1_400).await;
    assert_eq!(b["status"], "added", "next copy of a sorted stack: {b}");
    // The same card taken again 300 ms later: photographed twice, held for review
    let (_, c) = s.upload_taken("desk-1", "copy-2-again", &jpg, t0 + 1_700).await;
    assert_eq!(c["status"], "review", "{c}");
    assert!(c["reason"].as_str().unwrap().contains("300 ms"), "{c}");
    // Another station at the same moment is another card
    let (_, d) = s.upload_taken("desk-2", "other-station", &jpg, t0 + 1_750).await;
    assert_eq!(d["status"], "added", "{d}");
    // And the stack goes on
    let (_, e) = s.upload_taken("desk-1", "copy-3", &jpg, t0 + 3_100).await;
    assert_eq!(e["status"], "added", "{e}");

    let state = s.scan_state().await;
    assert_eq!(state["tray"].as_array().unwrap().len(), 4, "four copies staged");
    assert_eq!(state["review_count"], 1, "the double, held for review");
}

/// Photos saved for the admin (station captures go to the token owner's workspace).
fn saved_photos(s: &Server) -> usize {
    let admin = s.state.db.find_user_by_username("admin").unwrap().unwrap().user;
    let dir = s.state.user_store(&admin.id).unwrap().captures_dir();
    std::fs::read_dir(dir).map(|d| d.flatten().filter(|e| e.path().is_file()).count()).unwrap_or(0)
}

/// Phase 4's maintenance gate, from the station's side: a capture is not saved or queued while
/// a backup or restore holds the gate; the worker reads nothing then either; and a capture
/// waiting for its answer never holds a backup back (the gate is let go before the wait).
#[tokio::test]
async fn captures_pause_for_a_backup_and_never_hold_one_back() {
    use std::time::Duration;
    let s = Server::start("cap-gate").await;

    // 1. Held: the upload waits before saving anything
    let hold = s.state.maintenance.clone().write_owned().await;
    let check = async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        let seen = (s.state.db.pending_capture_count(), saved_photos(&s));
        drop(hold);
        seen
    };
    let ((st, a), (queued, photos)) = tokio::join!(s.upload("desk-1", "gate-1", "0"), check);
    assert_eq!((queued, photos), (0, 0), "saved or queued during a backup");
    assert_eq!(st, StatusCode::ACCEPTED, "{a}");

    // 2. The worker: a queued capture is not read while the gate is held. Queued straight
    // into the database (an upload would wait for the gate), with the worker already running
    // past its start (where its photo pruning takes the gate too)
    for _ in 0..300 {
        if s.state.db.pending_capture_count() == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(s.state.db.pending_capture_count(), 0, "the first capture was read");
    let admin = s.state.db.find_user_by_username("admin").unwrap().unwrap().user;
    let store = s.state.user_store(&admin.id).unwrap();
    let img = image::RgbImage::from_pixel(32, 44, image::Rgb([40, 80, 120]));
    image::DynamicImage::ImageRgb8(img).save(store.captures_dir().join("gate-2.jpg")).unwrap();
    let reviews_before = s.scan_state().await["review_count"].as_i64().unwrap();
    let hold = s.state.maintenance.clone().write_owned().await;
    s.state.db.enqueue_pending_capture(&admin.id, "desk-1", "gate-2", "gate-2.jpg", "", "", card_server::db::now_unix_ms()).unwrap();
    s.state.pending_notify.notify_one();
    // Long enough for a read to finish (~1.5 s on the CPU) had the worker gone ahead
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(s.state.db.pending_capture_count(), 1, "read during a backup");
    drop(hold);
    for _ in 0..300 {
        if s.state.db.pending_capture_count() == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(s.state.db.pending_capture_count(), 0, "read once the gate was let go");
    assert_eq!(s.scan_state().await["review_count"].as_i64().unwrap(), reviews_before + 1);
    s.worker.abort();

    // 3. A capture waiting for its answer (no worker: it waits the whole 5 s) holds nothing:
    // a backup gets the gate at once
    let wait = async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(s.state.db.pending_capture_count(), 1, "saved and queued, now waiting");
        let got = tokio::time::timeout(Duration::from_secs(1), s.state.maintenance.clone().write_owned()).await;
        got.is_ok()
    };
    let ((st, _), granted) = tokio::join!(s.upload("desk-1", "gate-3", "5"), wait);
    assert!(granted, "a capture waiting for its answer held a backup back");
    assert_eq!(st, StatusCode::ACCEPTED);
}

/// Phase 6: a capture added to the collection is that copy's scan (the sale picture shows it),
/// whether it went straight in (staging off) or through review. Needs a real card picture and
/// the OCR models (skipped without them).
#[tokio::test]
async fn a_capture_added_to_the_collection_is_linked_to_its_entry() {
    let fixture = std::path::Path::new("/home/fsibinel/Projects/scanner-server/brag-output/work/card.jpg");
    if !(fixture.is_file()
        && card_ocr::find_bundle(None).is_some()
        && card_cv::ort_loader::find_ort_dylib().is_some())
    {
        eprintln!("skipped: no real card picture or OCR models here");
        return;
    }
    let jpg = std::fs::read(fixture).unwrap();
    let s = Server::start("cap-link").await;
    let (st, v) = call_json(&s.app, Method::PATCH, "/api/scan/prefs", &s.cookie, json!({"staging_mode": false})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let t0 = 1_800_000_000_000_i64;

    // Straight in
    let (_, a) = s.upload_taken("desk-1", "link-1", &jpg, t0).await;
    assert_eq!(a["status"], "added", "{a}");
    let cdb = s.admin_collection();
    let (entry, card_id): (i64, String) = rusqlite::Connection::open(
        s.state.user_store(&s.state.db.find_user_by_username("admin").unwrap().unwrap().user.id).unwrap().collection_db(),
    )
    .unwrap()
    .query_row("SELECT id, card_id FROM inventory LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?)))
    .unwrap();
    assert_eq!(cdb.entry_captures(entry).len(), 1, "the direct add links its scan");

    // Taken twice faster than a drop: held for review, then approved into the collection
    let (_, b) = s.upload_taken("desk-1", "link-2", &jpg, t0 + 300).await;
    assert_eq!(b["status"], "review", "{b}");
    let review = s.scan_state().await["review"][0].clone();
    let (st, v) = call_json(
        &s.app,
        Method::POST,
        &format!("/api/review/{}/approve", review["id"]),
        &s.cookie,
        json!({"card_id": card_id}),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let scans = cdb.entry_captures(entry);
    assert_eq!(scans.len(), 2, "the approved review links its scan too: {scans:?}");
    assert_eq!(scans[0], review["capture_file"].as_str().unwrap(), "newest first");
}

/// A capture over the 2 MB default (the card at quality 95 with a debug frame) is taken, not refused
#[tokio::test]
async fn a_capture_over_two_megabytes_is_taken() {
    let s = Server::start("cap-large").await;
    let img = image::RgbImage::from_fn(1600, 2200, |x, y| {
        let v = (x.wrapping_mul(2654435761) ^ y.wrapping_mul(40503)).wrapping_mul(2246822519) >> 24;
        image::Rgb([v as u8, (v >> 1) as u8, (v >> 2) as u8])
    });
    let mut jpg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpg, 95).encode_image(&img).unwrap();
    assert!(jpg.len() > 3 * 1024 * 1024, "the test picture is {} bytes", jpg.len());
    let (st, a) = s.upload_taken("desk-1", "large-cap-1", &jpg, 1_797_800_000_000).await;
    assert_eq!(st, StatusCode::OK, "{a}");
    assert_ne!(a["success"], false, "{a}");
}

/// Phase 1 Android compat: `GET /api/stations/{id}/status` validates `X-Station-Token`,
/// reports personal vs shared + claim state, enforces station entitlement, and `/scan/{id}`
/// redirects to `/?tab=scanner`; legacy `"Card ID"` CSV imports resolve exact Scryfall IDs.
#[tokio::test]
async fn station_status_probe_redirect_and_legacy_csv_alias() {
    let s = Server::start("cap-status-probe").await;

    // Missing or wrong token -> 401
    let (st, _) = call(&s.app, Method::GET, "/api/stations/phone-1/status", &[], Body::empty()).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, _) = call(
        &s.app,
        Method::GET,
        "/api/stations/phone-1/status",
        &[("X-Station-Token", "not-a-real-token")],
        Body::empty(),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // Personal token -> 200 ready
    let (st, a) = s.station_get("/api/stations/phone-1/status").await;
    assert_eq!(st, StatusCode::OK, "{a}");
    assert_eq!(a["token_kind"], "personal");
    assert_eq!(a["owner"], "Admin");
    assert_eq!(a["ready"], true);
    assert_eq!(a["station_known"], false);

    // Shared token -> unclaimed until claimed
    let (c, tok) = call_json(&s.app, Method::POST, "/api/station-tokens", &s.cookie, json!({"label": "Hall", "shared": true})).await;
    assert_eq!(c, StatusCode::CREATED);
    let shared = tok["token"].as_str().unwrap().to_string();
    let (st, a) = call(&s.app, Method::GET, "/api/stations/hall-phone/status", &[("X-Station-Token", &shared)], Body::empty()).await;
    assert_eq!(st, StatusCode::OK, "{a}");
    assert_eq!(a["token_kind"], "shared");
    assert_eq!(a["claimed"], false);
    assert_eq!(a["ready"], false);

    // Register & claim hall-phone -> claimed=true, ready=true
    let _ = s.upload_with("hall-phone", "warmup", "0", &shared).await;
    let (cl, _) = call_json(&s.app, Method::POST, "/api/stations/hall-phone/claim", &s.cookie, json!({})).await;
    assert_eq!(cl, StatusCode::OK);
    let (st, a) = call(&s.app, Method::GET, "/api/stations/hall-phone/status", &[("X-Station-Token", &shared)], Body::empty()).await;
    assert_eq!(st, StatusCode::OK, "{a}");
    assert_eq!(a["claimed"], true);
    assert_eq!(a["claimed_by"], "Admin");
    assert_eq!(a["ready"], true);

    // Another user's personal token cannot probe admin's personal station -> 403
    s.upload("desk-admin", "cap-1", "10").await;
    let (cu, _) = call_json(&s.app, Method::POST, "/api/admin/users", &s.cookie,
        json!({"username": "carol", "display_name": "Carol", "password": "carolpassword123", "role": "member"})).await;
    assert_eq!(cu, StatusCode::CREATED);
    let login = s.app.clone().oneshot(
        Request::builder().method("POST").uri("/api/auth/login")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"username":"carol","password":"carolpassword123"}"#)).unwrap(),
    ).await.unwrap();
    let carol_tok = personal_token(&s.app, &cookie_of(&login)).await;
    let (st, _) = call(&s.app, Method::GET, "/api/stations/desk-admin/status", &[("X-Station-Token", &carol_tok)], Body::empty()).await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Legacy /scan/{id} redirects to /?tab=scanner
    let redir = s.app.clone().oneshot(
        Request::builder().method("GET").uri("/scan/phone-1").body(Body::empty()).unwrap(),
    ).await.unwrap();
    assert!(redir.status().is_redirection());
    assert_eq!(redir.headers().get("location").unwrap(), "/?tab=scanner");

    // Legacy CSV with "Card ID" header imports with exact Scryfall ID
    let csv = "Card Name,Set,Set Code,Card Number,Finish,Quantity,Condition,Card ID\nLightning Bolt,Mystical Archive,sta,42,foil,2,Near Mint,c-bolt\n";
    let (st, res) = call_json(&s.app, Method::POST, "/api/collection/import", &s.cookie, json!({"csv": csv})).await;
    assert_eq!(st, StatusCode::OK, "{res}");
    assert_eq!(res["imported"], 1);
    let cdb = s.admin_collection();
    let (items, _) = cdb.list_inventory(&Default::default(), &s.state.cards_db, true, true).unwrap();
    assert_eq!(items[0].card_id.as_deref(), Some("c-bolt"));
    assert_eq!(items[0].finish, "foil");
    assert_eq!(items[0].quantity, 2);
}
