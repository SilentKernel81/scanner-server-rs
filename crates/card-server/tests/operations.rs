//! Porting plan, Phase 10 (operations), through the HTTP routes on a temporary data folder:
//! - the support file: admins only; every secret the server keeps (password hashes, session,
//!   share, station and API tokens and their hashes, station sync keys, the AI key) is absent from
//!   every file of it, also when a log line carries one; people appear as aliases; the
//!   databases are counted, never read out;
//! - requests from another web page: refused when they would change something (another Origin)
//!   or read the API cross-site; stations, API clients and links into share pages are not;
//! - an entry's copies split and merged (legacy `update_card`): some copies take a new condition /
//!   finish / location, the rest stay; an entry that becomes another's key is merged into it;
//!   the copies' scans, batches and add history go with them; trade-held copies stay;
//! - the session cookie gets `Secure` only for a request that came over HTTPS (a proxy says so);
//! - a card data update reprices every collection (legacy: prices follow the card data) and
//!   never starts a first picture index build.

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
                 "prices": {"usd": "2.50", "usd_foil": "6.00"}},
                {"id": "c-sol", "name": "Sol Ring", "set": "cmd", "set_name": "Commander",
                 "collector_number": "1", "rarity": "uncommon", "type_line": "Artifact", "finishes": ["nonfoil"],
                 "prices": {"usd": "1.00"}}]"#,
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
        let b = "----phase10test";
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

}

async fn unzip(bytes: &[u8]) -> Vec<(String, String)> {
    use std::io::Read;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    (0..archive.len())
        .map(|i| {
            let mut f = archive.by_index(i).unwrap();
            let mut text = String::new();
            f.read_to_string(&mut text).unwrap();
            (f.name().unwrap().to_string(), text)
        })
        .collect()
}

#[tokio::test]
async fn the_support_file_holds_no_secret() {
    let s = Server::start("p10-support").await;
    // Someone else, with a name to hide
    let (st, v) = s
        .send(Method::POST, "/api/admin/users", json!({"username": "robertsmith", "display_name": "Roberta Quill", "password": "robertpassword123", "role": "member"}))
        .await;
    assert_eq!(st, StatusCode::CREATED, "{v}");
    let bob = login(&s.app, "robertsmith", "robertpassword123").await;
    let bob_id = s.state.db.find_user_by_username("robertsmith").unwrap().unwrap().user.id;
    // Every kind of secret
    let (_, share) = s.send(Method::POST, "/api/shares", json!({"scope": "collection"})).await;
    let share_token = share["link"]["token"].as_str().or(share["token"].as_str()).unwrap_or_default().to_string();
    let (st, api) = s.send(Method::POST, "/api/api-tokens", json!({"label": "MCP"})).await;
    assert_eq!(st, StatusCode::CREATED, "{api}");
    let api_token = api["token"].as_str().unwrap().to_string();
    let ai_key = "sk-ant-planted-AI-key-0123456789";
    let (st, _) = s.send(Method::PATCH, "/api/admin/vision-ai", json!({"enabled": true, "provider": "anthropic", "api_key": ai_key})).await;
    assert_eq!(st, StatusCode::OK);
    let a = s.upload("desk-1", "cap-1", "Desk").await;
    assert_eq!(a["status"], "review", "{a}");

    // The raw values, and what the database keeps of them
    let db = rusqlite::Connection::open(s.dir.join("server.db")).unwrap();
    let col = |sql: &str| -> Vec<String> {
        let mut st = db.prepare(sql).unwrap();
        st.query_map([], |r| r.get::<_, String>(0)).unwrap().map(|r| r.unwrap()).collect()
    };
    let mut secrets: Vec<String> = vec![
        s.token.clone(),
        api_token.clone(),
        ai_key.to_string(),
        "secretpassword123".into(),
        "robertpassword123".into(),
    ];
    let session = s.cookie.split('=').nth(1).unwrap().split(';').next().unwrap().to_string();
    secrets.push(session.clone());
    secrets.push(bob.split('=').nth(1).unwrap().to_string());
    for sql in [
        "SELECT password_hash FROM users",
        "SELECT token_hash FROM sessions",
        "SELECT token FROM share_links",
        "SELECT token_hash FROM station_tokens",
        "SELECT token_hash FROM api_tokens",
        "SELECT sync_key FROM station_captures",
    ] {
        let got = col(sql);
        assert!(!got.is_empty(), "planted: {sql}");
        secrets.extend(got);
    }
    assert!(!share_token.is_empty() || !col("SELECT token FROM share_links").is_empty());
    let share_token = col("SELECT token FROM share_links")[0].clone();
    let names = ["robertsmith", "Roberta Quill"];

    // A log that names them all, as a careless line would
    let logs = s.dir.join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    let mut planted = format!(
        "INFO login robertsmith (Roberta Quill) from 192.168.51.77 user {bob_id}\n\
         WARN GET /share/{share_token}/collection Authorization: Bearer {api_token}\n\
         WARN station X-Station-Token: {} said {{\"sync_key\": \"{}\"}}\n\
         ERROR the AI said: invalid key {ai_key} at https://api.anthropic.com/v1/messages?key={ai_key}\n\
         INFO Lightning Bolt (sta #42) read; Standard Bearer next\n",
        s.token,
        col("SELECT sync_key FROM station_captures")[0],
    );
    // Every value, as a careless line would print it; not the passwords: the server keeps only
    // their hashes and never logs one, and a password has no shape to know it by
    for secret in secrets.iter().filter(|v| !v.ends_with("password123")) {
        planted.push_str(&format!("DEBUG value {secret}\n"));
    }
    std::fs::write(logs.join("app.log"), &planted).unwrap();
    std::fs::write(logs.join("crash-server.log"), "thread 'main' panicked at src/x.rs:1:1\n").unwrap();
    std::fs::write(logs.join("not-on-the-list.log"), "nothing to see").unwrap();

    // Admins only
    for uri in ["/api/admin/support", "/api/admin/support/bundle"] {
        let (st, _) = call(&s.app, Method::GET, uri, &[("cookie", &bob)], Body::empty()).await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{uri}");
    }
    let (st, preview) = s.get("/api/admin/support").await;
    assert_eq!(st, StatusCode::OK);
    let listed: Vec<&str> = preview["files"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect();
    assert!(listed.contains(&"logs/app.log") && listed.contains(&"logs/crash-server.log"), "{listed:?}");

    let (st, bytes, mime) = raw(&s.app, Method::GET, "/api/admin/support/bundle", &[("cookie", &s.cookie)], Body::empty()).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(mime, "application/zip");
    let files = unzip(&bytes).await;
    let names_in: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
    for want in ["README.txt", "manifest.json", "server.json", "settings.json", "stations.json", "databases.json", "logs/app.log", "logs/crash-server.log"] {
        assert!(names_in.contains(&want), "{want} in {names_in:?}");
    }
    assert!(!names_in.iter().any(|n| n.contains("not-on-the-list")), "only logs by name");
    for (name, text) in &files {
        for secret in &secrets {
            assert!(!text.contains(secret.as_str()), "{secret} in {name}:\n{text}");
        }
        for n in names {
            assert!(!text.to_lowercase().contains(&n.to_lowercase()), "{n} in {name}");
        }
        assert!(!text.contains(&bob_id), "a person's id in {name}");
        assert!(!text.contains("192.168.51.77"), "an address in {name}");
        assert!(!text.contains(&s.dir.display().to_string()), "the data folder in {name}");
    }
    let file = |n: &str| files.iter().find(|(f, _)| f == n).unwrap().1.clone();
    let log = file("logs/app.log");
    assert!(log.contains("Lightning Bolt (sta #42) read; Standard Bearer next"), "{log}");
    assert!(log.contains("person-2") && log.contains("private-ip-1"), "{log}");
    let settings: Value = serde_json::from_str(&file("settings.json")).unwrap();
    assert_eq!(settings["settings"]["search_with_ai"]["api_key_set"], true);
    let ai_fields: Vec<&String> = settings["settings"]["search_with_ai"].as_object().unwrap().keys().collect();
    assert_eq!(ai_fields, ["api_key_set", "base_url_set", "enabled", "model", "provider"], "fields by name only");
    assert_eq!(settings["settings"]["search_with_ai"]["provider"], "anthropic");
    let top: Vec<&String> = settings.as_object().unwrap().keys().collect();
    assert_eq!(top, ["counts", "environment_set", "settings"], "sections by name only");
    let env: Vec<&String> = settings["environment_set"].as_object().unwrap().keys().collect();
    assert!(env.iter().all(|n| ["OCR_PROVIDER", "ORT_DYLIB_PATH", "CARD_OCR_BUNDLE", "FOIL_NET_PATH", "RUST_LOG"].contains(&n.as_str())), "{env:?}");
    assert_eq!(settings["environment_set"]["OCR_PROVIDER"], true);
    assert_eq!(settings["counts"]["people"], 2);
    assert_eq!(settings["counts"]["share_links"], 1);
    let dbs: Value = serde_json::from_str(&file("databases.json")).unwrap();
    assert!(dbs["server"]["server.db"]["rows"]["users"] == 2, "{dbs}");
    assert!(dbs["workspaces"]["person-1"]["collection.db"]["rows"]["review_queue"].as_i64().unwrap_or(0) >= 1, "{dbs}");
    assert!(dbs["workspaces"]["person-2"].is_object(), "{dbs}");
    let stations: Value = serde_json::from_str(&file("stations.json")).unwrap();
    assert_eq!(stations["desk-1"]["owner"], "person-1", "{stations}");
}

#[tokio::test]
async fn requests_from_other_web_pages_are_refused() {
    let s = Server::start("p10-origin").await;
    let host = "cards.home.lan:5000";
    let post = |origin: Option<&'static str>| {
        let s = &s;
        async move {
            let mut headers = vec![("cookie", s.cookie.as_str()), ("content-type", "application/json"), ("host", host)];
            if let Some(o) = origin {
                headers.push(("origin", o));
            }
            call(&s.app, Method::POST, "/api/decks", &headers, Body::from(json!({"name": "From a page", "format": "commander", "kind": "paper"}).to_string())).await
        }
    };
    let decks = |s: &Server| {
        let admin = s.state.db.find_user_by_username("admin").unwrap().unwrap().user;
        let db = rusqlite::Connection::open(s.state.user_store(&admin.id).unwrap().collection_db()).unwrap();
        db.query_row("SELECT COUNT(*) FROM decks", [], |r| r.get::<_, i64>(0)).unwrap_or(0)
    };
    let before = decks(&s);
    // Another site, another program on the same machine, a sandboxed frame: refused, nothing written
    for origin in ["https://evil.example", "http://cards.home.lan:8080", "null"] {
        let (st, v) = post(Some(origin)).await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{origin}: {v}");
        assert!(v["error"].as_str().unwrap().contains("other web pages"), "{v}");
    }
    assert_eq!(decks(&s), before, "nothing was written");
    // The server's own page, and a client that names no origin: pass
    let (st, v) = post(Some("http://cards.home.lan:5000")).await;
    assert!(st.is_success(), "{st} {v}");
    let (st, v) = post(None).await;
    assert!(st.is_success(), "{st} {v}");
    assert_eq!(decks(&s), before + 2);
    // A login form on another page
    let (st, _) = call(
        &s.app,
        Method::POST,
        "/api/auth/login",
        &[("content-type", "application/json"), ("host", host), ("origin", "https://evil.example")],
        Body::from(json!({"username": "admin", "password": "secretpassword123"}).to_string()),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    // Reading the API from another site
    let (st, _) = call(&s.app, Method::GET, "/api/collection", &[("cookie", &s.cookie), ("host", host), ("sec-fetch-site", "cross-site")], Body::empty()).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = call(&s.app, Method::GET, "/api/collection", &[("cookie", &s.cookie), ("host", host), ("sec-fetch-site", "same-origin")], Body::empty()).await;
    assert_eq!(st, StatusCode::OK);
    // A link to a share page, followed from another site
    let (st, share) = s.send(Method::POST, "/api/shares", json!({"scope": "collection"})).await;
    assert!(st.is_success(), "{share}");
    let token: String = rusqlite::Connection::open(s.dir.join("server.db"))
        .unwrap()
        .query_row("SELECT token FROM share_links", [], |r| r.get(0))
        .unwrap();
    let (st, _, _) = raw(&s.app, Method::GET, &format!("/share/{token}"), &[("host", host), ("sec-fetch-site", "cross-site")], Body::empty()).await;
    assert_eq!(st, StatusCode::OK);
    // The tab icon, before anyone signs in
    for (uri, mime) in [("/assets/favicon.svg", "image/svg+xml"), ("/favicon.ico", "image/x-icon")] {
        let (st, bytes, got) = raw(&s.app, Method::GET, uri, &[], Body::empty()).await;
        assert_eq!((st, got.as_str()), (StatusCode::OK, mime), "{uri}");
        assert!(!bytes.is_empty());
    }
    // A station (no Origin) still sends its cards
    let a = s.upload("desk-1", "cap-o", "Desk").await;
    assert_eq!(a["status"], "review");
}

/// The admin's collection, opened directly (to plant entries with scans and batches).
fn collection(s: &Server) -> rusqlite::Connection {
    let admin = s.state.db.find_user_by_username("admin").unwrap().unwrap().user;
    rusqlite::Connection::open(s.state.user_store(&admin.id).unwrap().collection_db()).unwrap()
}

/// An entry of Lightning Bolt with one scan, one tray history row and one batch row per copy.
fn plant(db: &rusqlite::Connection, condition: &str, finish: &str, qty: i64, tags: &str, prefix: &str) -> i64 {
    db.execute(
        "INSERT INTO inventory (game, card_id, card_name, set_name, set_code, card_number, rarity, price_usd, quantity, condition, finish, timestamp, location, tags)
         VALUES ('mtg', 'c-bolt', 'Lightning Bolt', 'Mystical Archive', 'sta', '42', 'rare', 2.5, ?1, ?2, ?3, '2026-12-01', '', ?4)",
        rusqlite::params![qty, condition, finish, tags],
    )
    .unwrap();
    let id = db.last_insert_rowid();
    for n in 1..=qty {
        let file = format!("{prefix}{n}.jpg");
        db.execute("INSERT INTO inventory_captures (inventory_id, file, captured_at, station) VALUES (?1, ?2, '2026-12-01', 'desk-1')", rusqlite::params![id, file]).unwrap();
        db.execute(
            "INSERT INTO scan_tray (capture_id, station_id, capture_file, card_name, committed_inventory_id, scanned_at) VALUES (?1, 'desk-1', ?2, 'Lightning Bolt', ?3, '2026-12-01')",
            rusqlite::params![format!("{prefix}{n}"), file, id],
        )
        .unwrap();
    }
    db.execute("INSERT INTO inventory_batches (batch, inventory_id, added_at, quantity) VALUES (?1, ?2, '2026-12-01', ?3)", rusqlite::params![format!("batch-{prefix}"), id, qty]).unwrap();
    id
}

fn files_of(db: &rusqlite::Connection, id: i64) -> Vec<String> {
    let mut st = db.prepare("SELECT file FROM inventory_captures WHERE inventory_id = ?1 ORDER BY id").unwrap();
    st.query_map([id], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
}

fn one(db: &rusqlite::Connection, sql: &str, id: i64) -> i64 {
    db.query_row(sql, [id], |r| r.get(0)).unwrap_or(-1)
}

#[tokio::test]
async fn copies_split_and_merge_with_their_scans() {
    let s = Server::start("p11-split").await;
    let db = collection(&s);
    let a = plant(&db, "Near Mint", "regular", 3, "binder", "a");

    // One of three copies is graded lower: a new entry with it, the newest scan going along
    let (st, v) = s.send(Method::PATCH, &format!("/api/collection/{a}"), json!({"condition": "Lightly Played", "split_quantity": 1})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let b = v["item"]["id"].as_i64().unwrap();
    assert_ne!(a, b);
    assert_eq!((v["item"]["quantity"].as_i64(), v["item"]["condition"].as_str()), (Some(1), Some("Lightly Played")));
    assert_eq!(one(&db, "SELECT quantity FROM inventory WHERE id = ?1", a), 2);
    assert_eq!(files_of(&db, a), ["a1.jpg", "a2.jpg"]);
    assert_eq!(files_of(&db, b), ["a3.jpg"]);
    assert_eq!(one(&db, "SELECT quantity FROM inventory_batches WHERE inventory_id = ?1", a), 2);
    assert_eq!(one(&db, "SELECT quantity FROM inventory_batches WHERE inventory_id = ?1", b), 1, "an undo of the batch finds it");
    assert_eq!(one(&db, "SELECT COUNT(*) FROM scan_tray WHERE committed_inventory_id = ?1", a), 2, "the copies that stayed keep their Undo");
    assert_eq!(one(&db, "SELECT tags = 'binder' FROM inventory WHERE id = ?1", b), 1);

    // The other two become the same: merged into it, with their scans and batch
    db.execute("UPDATE inventory SET tags = 'deck box' WHERE id = ?1", [b]).unwrap();
    let (st, v) = s.send(Method::PATCH, &format!("/api/collection/{a}"), json!({"condition": "Lightly Played"})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["item"]["id"].as_i64(), Some(b));
    assert_eq!(one(&db, "SELECT COUNT(*) FROM inventory WHERE id = ?1", a), 0);
    assert_eq!(one(&db, "SELECT quantity FROM inventory WHERE id = ?1", b), 3);
    assert_eq!(files_of(&db, b).len(), 3, "no scan lost in the merge");
    assert_eq!(one(&db, "SELECT quantity FROM inventory_batches WHERE inventory_id = ?1", b), 3);
    assert_eq!(v["item"]["tags"], "deck box, binder");

    // A copy changed to foil takes the foil price, also when the page sends back the price it showed
    let (st, v) = s.send(Method::PATCH, &format!("/api/collection/{b}"), json!({"finish": "foil", "split_quantity": 1, "price_usd": 2.5})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!((v["item"]["finish"].as_str(), v["item"]["price_usd"].as_f64()), (Some("foil"), Some(6.0)), "{v}");
    let foil = v["item"]["id"].as_i64().unwrap();
    assert_eq!(one(&db, "SELECT CAST(price_usd * 100 AS INTEGER) FROM inventory WHERE id = ?1", b), 250, "the regular copies keep theirs");
    // A price the person typed is kept
    let (st, v) = s.send(Method::PATCH, &format!("/api/collection/{foil}"), json!({"price_usd": 9.99})).await;
    assert_eq!((st, v["item"]["price_usd"].as_f64()), (StatusCode::OK, Some(9.99)), "{v}");
    // ... and an ordinary edit that sends no price (as the page does now) keeps it
    let (st, v) = s.send(Method::PATCH, &format!("/api/collection/{foil}"), json!({"condition": "Lightly Played", "tags": "x"})).await;
    assert_eq!((st, v["item"]["price_usd"].as_f64()), (StatusCode::OK, Some(9.99)), "{v}");
    // Back with the others
    let (st, v) = s.send(Method::PATCH, &format!("/api/collection/{foil}"), json!({"finish": "regular"})).await;
    assert_eq!((st, v["item"]["id"].as_i64()), (StatusCode::OK, Some(b)), "{v}");

    // Out of range
    let (st, _) = s.send(Method::PATCH, &format!("/api/collection/{b}"), json!({"finish": "foil", "split_quantity": 4})).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = s.send(Method::PATCH, &format!("/api/collection/{b}"), json!({"finish": "foil", "split_quantity": 0})).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(one(&db, "SELECT quantity FROM inventory WHERE id = ?1", b), 3, "nothing changed");

    // A bulk edit that merges keeps the scans too (it used to drop them with the entry)
    let c = plant(&db, "Near Mint", "foil", 1, "", "c");
    let (st, v) = s.send(Method::POST, "/api/collection/bulk", json!({"ids": [c], "action": "condition", "value": "Lightly Played"})).await;
    assert!(st.is_success(), "{v}");
    let (st, v) = s.send(Method::POST, "/api/collection/bulk", json!({"ids": [c], "action": "finish", "value": "regular"})).await;
    assert!(st.is_success(), "{v}");
    assert_eq!(one(&db, "SELECT COUNT(*) FROM inventory WHERE id = ?1", c), 0);
    assert_eq!(one(&db, "SELECT quantity FROM inventory WHERE id = ?1", b), 4);
    assert!(files_of(&db, b).contains(&"c1.jpg".to_string()), "{:?}", files_of(&db, b));

    // Copies set aside in an open trade stay where they are: 2 of 3 held, 1 can move
    let d = plant(&db, "Near Mint", "regular", 3, "", "d");
    let (st, v) = s.send(Method::POST, "/api/trades", json!({"name": "Sam", "ids": [d], "quantities": {d.to_string(): 2}})).await;
    assert!(st.is_success(), "{v}");
    let (st, v) = s.send(Method::PATCH, &format!("/api/collection/{d}"), json!({"location": "Box", "split_quantity": 2})).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    assert_eq!(one(&db, "SELECT quantity FROM inventory WHERE id = ?1", d), 3, "nothing changed");
    let (st, v) = s.send(Method::PATCH, &format!("/api/collection/{d}"), json!({"location": "Box", "split_quantity": 1})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["item"]["location"], "Box");
    assert_eq!(one(&db, "SELECT quantity FROM inventory WHERE id = ?1", d), 2, "the held copies stay");
    // The whole entry moving (in place) takes the trade's copies along: the trade still has them
    let (st, v) = s.send(Method::PATCH, &format!("/api/collection/{d}"), json!({"location": "Shelf"})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!((v["item"]["id"].as_i64(), v["item"]["held_quantity"].as_i64()), (Some(d), Some(2)));
}

#[tokio::test]
async fn a_card_data_update_reprices_and_builds_no_first_index() {
    let s = Server::start("p11-catalog").await;
    let db = collection(&s);
    let a = plant(&db, "Near Mint", "regular", 2, "", "p");
    assert_eq!(one(&db, "SELECT CAST(price_usd * 100 AS INTEGER) FROM inventory WHERE id = ?1", a), 250);
    // Sol Ring, which the new card data gives no price
    db.execute(
        "INSERT INTO inventory (game, card_id, card_name, set_name, set_code, card_number, rarity, price_usd, quantity, condition, finish, timestamp, location, tags)
         VALUES ('mtg', 'c-sol', 'Sol Ring', 'Commander', 'cmd', '1', 'uncommon', 0.8, 1, 'Near Mint', 'regular', '2026-12-01', '', '')",
        [],
    )
    .unwrap();
    let sol = db.last_insert_rowid();

    // A stand-in Scryfall: the bulk description, then the cards with Bolt at a new price
    let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let count = asked.clone();
    let app = axum::Router::new()
        .route(
            "/bulk",
            axum::routing::get(move || async move { axum::Json(json!({"object": "bulk_data", "type": "default_cards", "jsonl_download_uri": format!("http://{addr}/cards.jsonl.gz"), "updated_at": "2026-12-18T10:00:00Z"})) }),
        )
        .route(
            "/cards.jsonl.gz",
            axum::routing::get(move || {
                let count = count.clone();
                async move {
                    count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    // As Scryfall publishes it now: gzipped JSON Lines
                    let lines = [
                        json!({"id": "c-bolt", "name": "Lightning Bolt", "set": "sta", "set_name": "Mystical Archive", "collector_number": "42",
                               "rarity": "rare", "type_line": "Instant", "finishes": ["nonfoil", "foil"], "prices": {"usd": "3.75", "usd_foil": "7.00"}}),
                        json!({"id": "c-sol", "name": "Sol Ring", "set": "cmd", "set_name": "Commander", "collector_number": "1",
                               "rarity": "uncommon", "type_line": "Artifact", "finishes": ["nonfoil"], "prices": {"usd": null}}),
                    ]
                    .map(|c| c.to_string())
                    .join("\n");
                    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
                    std::io::Write::write_all(&mut gz, lines.as_bytes()).unwrap();
                    ([("content-type", "application/gzip")], gz.finish().unwrap())
                }
            }),
        );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    s.state.catalog_updater.set_bulk_url(&format!("http://{addr}/bulk"));

    let (st, v) = s.send(Method::POST, "/api/admin/catalog/update", json!({})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let mut price = 0;
    for _ in 0..100 {
        price = one(&db, "SELECT CAST(price_usd * 100 AS INTEGER) FROM inventory WHERE id = ?1", a);
        if price == 375 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1, "the stand-in was asked");
    assert_eq!(price, 375, "the entry takes the new card data's price");
    assert_eq!(one(&db, "SELECT CAST(price_usd * 100 AS INTEGER) FROM inventory WHERE id = ?1", sol), 80, "no price in the new data: the old one stays");
    let sync = s.state.index_updater.status();
    assert!(!sync.running && sync.phase.is_empty(), "no first index build: {sync:?}");
}

#[tokio::test]
async fn the_session_cookie_is_secure_only_over_https() {
    let s = Server::start("p13-secure").await;
    let sign_in = |extra: Option<(&'static str, &'static str)>| {
        let s = &s;
        async move {
            let mut req = Request::builder()
                .method("POST")
                .uri("/api/auth/login")
                .header("content-type", "application/json");
            if let Some((k, v)) = extra {
                req = req.header(k, v);
            }
            let res = s.app.clone().oneshot(req.body(Body::from(json!({"username": "admin", "password": "secretpassword123"}).to_string())).unwrap()).await.unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            res.headers().get("set-cookie").unwrap().to_str().unwrap().to_string()
        }
    };
    // Plain HTTP (the home network): as before, or the browser would not keep it
    let plain = sign_in(None).await;
    assert!(plain.starts_with("card_scanner_session=") && plain.contains("HttpOnly") && !plain.contains("Secure"), "{plain}");
    // Through an HTTPS proxy, either header
    for h in [("x-forwarded-proto", "https"), ("forwarded", "for=10.0.0.2;proto=https")] {
        let c = sign_in(Some(h)).await;
        assert!(c.starts_with("card_scanner_session=") && c.ends_with("; Secure") && c.matches("Secure").count() == 1, "{h:?}: {c}");
    }
    assert!(!sign_in(Some(("x-forwarded-proto", "http"))).await.contains("Secure"));
    // Signing out over HTTPS clears the same (Secure) cookie
    let res = s
        .app
        .clone()
        .oneshot(Request::builder().method("POST").uri("/api/auth/logout").header("cookie", &s.cookie).header("x-forwarded-proto", "https").body(Body::empty()).unwrap())
        .await
        .unwrap();
    let out = res.headers().get("set-cookie").unwrap().to_str().unwrap();
    assert!(out.contains("Max-Age=0") && out.ends_with("; Secure"), "{out}");
}
