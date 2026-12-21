use card_server::build_router;
use card_server::state::AppState;
use futures_util::{SinkExt, StreamExt};
use reqwest::multipart::{Form, Part};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

fn temp_data_dir(prefix: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("{prefix}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn seed_cards_db(path: &Path) {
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
          ('ltr-208', 'Gandalf''s Sanction', 'ltr', 'Tales of Middle-earth', '208', 'uncommon', 0.25, 0.75, 0.25, 0.75, 'https://img.example/gandalf.jpg', 'Sorcery', '{1}{U}{R}', '2023-06-23');",
    )
    .unwrap();
}

async fn login_cookie(http: &reqwest::Client, base: &str, user: &str, pass: &str) -> String {
    let resp = http
        .post(format!("{base}/api/auth/login"))
        .json(&json!({ "username": user, "password": pass }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    resp.headers()
        .get("set-cookie")
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn station_websocket_preview_commands_and_inprocess_ocr_capture() {
    let dir = temp_data_dir("card-server-phase3");
    seed_cards_db(&dir.join("cards_database.db"));
    let state = AppState::open(&dir).unwrap();
    // Station uploads are read by the durable queue worker (the upload waits for its answer)
    let worker = card_server::pending::spawn_pending_worker(state.clone());
    let app = build_router(state.clone());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let ws_url = format!("ws://{addr}/socket.io/?EIO=4&transport=websocket");

    // As the server runs: with the peer's address (a station's setup page is on its machine)
    let srv = tokio::spawn(async move {
        axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>())
            .await
            .unwrap();
    });

    let http = reqwest::Client::new();

    // Bootstrap admin + create Alice & Bob
    let boot = http
        .post(format!("{base}/api/auth/bootstrap"))
        .json(&json!({ "username": "admin", "password": "admin-password-1" }))
        .send()
        .await
        .unwrap();
    assert_eq!(boot.status(), 201);
    let admin_ck = boot
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();

    for (u, dn, pw) in [("alice", "Alice", "alice-pass-1"), ("bob", "Bob", "bob-pass-1")] {
        let r = http
            .post(format!("{base}/api/admin/users"))
            .header("cookie", &admin_ck)
            .json(&json!({ "username": u, "display_name": dn, "password": pw }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 201);
    }
    let alice_ck = login_cookie(&http, &base, "alice", "alice-pass-1").await;
    let bob_ck = login_cookie(&http, &base, "bob", "bob-pass-1").await;

    // Create personal station token for Alice & shared station token for Admin
    let alice_tok: Value = http
        .post(format!("{base}/api/station-tokens"))
        .header("cookie", &alice_ck)
        .json(&json!({ "label": "Alice Cam" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let raw_alice_tok = alice_tok["token"].as_str().unwrap().to_string();

    let shared_tok: Value = http
        .post(format!("{base}/api/station-tokens"))
        .header("cookie", &admin_ck)
        .json(&json!({ "label": "Shared Box", "shared": true }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let raw_shared_tok = shared_tok["token"].as_str().unwrap().to_string();

    // 1. Verify card-station setup probe, token check, and bad WS token rejection
    {
        let probe: Value = http
            .get(format!("{base}/api/stations"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(probe["token_required"], true);
        assert_eq!(probe["stations"].as_array().unwrap().len(), 0);

        let bad_tok_chk = http
            .get(format!("{base}/api/stations/alice-cam/captures/0"))
            .header("X-Station-Token", "wrong-token")
            .send()
            .await
            .unwrap();
        assert_eq!(bad_tok_chk.status(), 401);

        let ok_tok_chk = http
            .get(format!("{base}/api/stations/alice-cam/captures/0"))
            .header("X-Station-Token", &raw_alice_tok)
            .send()
            .await
            .unwrap();
        assert_eq!(ok_tok_chk.status(), 404);

        let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
        let open = ws.next().await.unwrap().unwrap();
        assert!(open.into_text().unwrap().starts_with('0'));
        ws.send(Message::Text(
            format!("40/station,{}", json!({"id": "bad", "name": "Bad", "token": "wrong"})).into(),
        ))
        .await
        .unwrap();
        let resp = ws.next().await.unwrap().unwrap().into_text().unwrap();
        assert!(resp.starts_with("44/station"), "expected 44/station, got {resp}");
    }

    // 2. Alice's personal station connects via real Socket.IO /station protocol
    let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
    let _open = ws.next().await.unwrap().unwrap();
    ws.send(Message::Text(
        format!(
            "40/station,{}",
            json!({"id": "alice-cam", "name": "Alice Desk", "token": raw_alice_tok, "setup_port": 8080})
        )
        .into(),
    ))
    .await
    .unwrap();
    let ns_ok = ws.next().await.unwrap().unwrap().into_text().unwrap();
    assert!(ns_ok.starts_with("40/station"), "expected 40/station, got {ns_ok}");

    // hello -> ack
    ws.send(Message::Text("42/station,1[\"hello\",{}]".into()))
        .await
        .unwrap();
    let hello_ack = ws.next().await.unwrap().unwrap().into_text().unwrap();
    assert!(hello_ack.starts_with("43/station,1["), "got {hello_ack}");

    // Bob's own personal token cannot connect as Alice's station (its id is guessable): refused,
    // and Alice's connection stays hers
    {
        let bob_tok: Value = http
            .post(format!("{base}/api/station-tokens"))
            .header("cookie", &bob_ck)
            .json(&json!({ "label": "Bob Cam" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let raw_bob_tok = bob_tok["token"].as_str().unwrap().to_string();
        let (mut evil, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
        let _open = evil.next().await.unwrap().unwrap();
        evil.send(Message::Text(
            format!("40/station,{}", json!({"id": "alice-cam", "name": "Taken", "token": raw_bob_tok})).into(),
        ))
        .await
        .unwrap();
        let resp = evil.next().await.unwrap().unwrap().into_text().unwrap();
        assert!(resp.starts_with("44/station"), "Bob's token as alice-cam: expected 44/station, got {resp}");
        // Bob's token still makes his own station
        let (mut own, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
        let _open = own.next().await.unwrap().unwrap();
        own.send(Message::Text(
            format!("40/station,{}", json!({"id": "bob-cam", "name": "Bob Desk", "token": raw_bob_tok})).into(),
        ))
        .await
        .unwrap();
        let ok = own.next().await.unwrap().unwrap().into_text().unwrap();
        assert!(ok.starts_with("40/station"), "Bob's own station: got {ok}");
        let list: Value = http
            .get(format!("{base}/api/stations"))
            .header("cookie", &alice_ck)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let cam = list["stations"].as_array().unwrap().iter().find(|s| s["id"] == "alice-cam").unwrap().clone();
        assert_eq!(cam["name"], "Alice Desk", "{cam}");
        assert_eq!(cam["connected"], true, "{cam}");
    }

    // status while nobody watches preview -> preview: false
    ws.send(Message::Text(
        "42/station,2[\"status\",{\"state\":{\"camera_type\":\"usb\"},\"detection\":{\"detected\":false}}]".into(),
    ))
    .await
    .unwrap();
    let st_ack = ws.next().await.unwrap().unwrap().into_text().unwrap();
    assert!(st_ack.contains("\"preview\":false"), "got {st_ack}");

    // Alice's list: the station's setup page, on the server's own machine (it connected from
    // this computer: no separate host, the browser uses the server's address)
    let list: Value = http
        .get(format!("{base}/api/stations"))
        .header("cookie", &alice_ck)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let cam = list["stations"].as_array().unwrap().iter().find(|s| s["id"] == "alice-cam").unwrap().clone();
    assert_eq!(cam["connected"], true);
    assert_eq!(cam["setup_port"], 8080);
    assert!(cam["setup_host"].is_null(), "{cam}");

    // Bob is forbidden from Alice's video feed & commands
    let bob_vid = http
        .get(format!("{base}/api/stations/alice-cam/video_feed"))
        .header("cookie", &bob_ck)
        .send()
        .await
        .unwrap();
    assert_eq!(bob_vid.status(), 403);

    let bob_cmd = http
        .post(format!("{base}/api/stations/alice-cam/command"))
        .header("cookie", &bob_ck)
        .json(&json!({ "method": "capture" }))
        .send()
        .await
        .unwrap();
    assert_eq!(bob_cmd.status(), 403);

    // Alice opens MJPEG video_feed -> next status reports preview: true -> binary preview reaches Alice!
    let http_vid = http.clone();
    let base_vid = base.clone();
    let alice_ck_vid = alice_ck.clone();
    let vid_task = tokio::spawn(async move {
        let mut resp = http_vid
            .get(format!("{base_vid}/api/stations/alice-cam/video_feed"))
            .header("cookie", &alice_ck_vid)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        let chunk = resp.chunk().await.unwrap().unwrap();
        chunk.to_vec()
    });
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;

    ws.send(Message::Text(
        "42/station,3[\"status\",{\"state\":{},\"detection\":{}}]".into(),
    ))
    .await
    .unwrap();
    let st_ack2 = ws.next().await.unwrap().unwrap().into_text().unwrap();
    assert!(st_ack2.contains("\"preview\":true"), "got {st_ack2}");

    // Station sends 451-/station + binary JPEG
    ws.send(Message::Text(
        "451-/station,[\"preview\",{\"jpeg\":{\"_placeholder\":true,\"num\":0}}]".into(),
    ))
    .await
    .unwrap();
    ws.send(Message::Binary(vec![0xFF, 0xD8, 0xFF, 0xD9].into()))
        .await
        .unwrap();
    let frame_chunk = tokio::time::timeout(std::time::Duration::from_secs(3), vid_task)
        .await
        .unwrap()
        .unwrap();
    assert!(frame_chunk.starts_with(b"--frame\r\nContent-Type: image/jpeg\r\n\r\n"));
    assert!(frame_chunk.windows(4).any(|w| w == [0xFF, 0xD8, 0xFF, 0xD9]));

    // Alice sends a station command -> station receives it and acks -> Alice gets reply
    let http_cmd = http.clone();
    let base_cmd = base.clone();
    let alice_ck_cmd = alice_ck.clone();
    let cmd_task = tokio::spawn(async move {
        http_cmd
            .post(format!("{base_cmd}/api/stations/alice-cam/command"))
            .header("cookie", &alice_ck_cmd)
            .json(&json!({ "method": "set_rotation", "args": [90] }))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()
    });
    let cmd_pkt = ws.next().await.unwrap().unwrap().into_text().unwrap();
    assert!(cmd_pkt.starts_with("42/station,") && cmd_pkt.contains("set_rotation"));
    let ack_num: u64 = cmd_pkt
        .strip_prefix("42/station,")
        .unwrap()
        .split('[')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    ws.send(Message::Text(
        format!("43/station,{ack_num}[{{\"ok\":true,\"result\":false}}]").into(),
    ))
    .await
    .unwrap();
    let cmd_reply = cmd_task.await.unwrap();
    assert_eq!(cmd_reply["success"], true);
    assert_eq!(cmd_reply["reply"]["ok"], true);

    // 3. Upload a real card JPEG (Gandalf's Sanction) from Alice's station with mode=auto
    let sample_card = PathBuf::from("/home/fsibinel/Projects/scanner-server/brag-output/work/card.jpg");
    let card_bytes = if sample_card.is_file() {
        std::fs::read(&sample_card).unwrap()
    } else {
        // Minimal valid 1x1 JPEG fallback if fixture absent
        let img = image::RgbImage::new(16, 16);
        let mut buf = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut buf, image::ImageFormat::Jpeg)
            .unwrap();
        buf.into_inner()
    };
    let has_real_card = sample_card.is_file()
        && card_ocr::find_bundle(None).is_some()
        && card_cv::ort_loader::find_ort_dylib().is_some();

    let alice_user = state.db.find_user_by_username("alice").unwrap().unwrap().user;
    let bob_user = state.db.find_user_by_username("bob").unwrap().unwrap().user;
    let mut alice_ev_rx = state.event_hub.subscribe(&alice_user.id);
    let mut bob_ev_rx = state.event_hub.subscribe(&bob_user.id);

    let form = Form::new()
        .part("image", Part::bytes(card_bytes.clone()).file_name("card.jpg").mime_str("image/jpeg").unwrap())
        .text("mode", "auto")
        .text("capture_id", "cap001");
    let up = http
        .post(format!("{base}/api/stations/alice-cam/captures"))
        .header("X-Station-Token", &raw_alice_tok)
        .multipart(form)
        .send()
        .await
        .unwrap();
    assert_eq!(up.status(), 200);
    let up_json: Value = up.json().await.unwrap();
    assert_eq!(up_json["success"], true);
    assert!(up_json["capture"].as_i64().is_some(), "uploader.rs expects integer capture field");

    // Alice received the isolated event; Bob received NOTHING
    // First the capture as it arrived (the page shows its photo, "Reading…"), then its reading
    let ev = alice_ev_rx.try_recv().expect("Alice should receive capture_received event");
    assert_eq!(ev.event, "capture_received");
    assert_eq!(ev.data["capture_id"], "cap001");
    assert_eq!(ev.data["station"], "alice-cam");
    let file = ev.data["file"].as_str().unwrap().to_string();
    let ev = alice_ev_rx.try_recv().expect("Alice should receive card_captured event");
    assert_eq!(ev.event, "card_captured");
    assert_eq!(ev.data["capture_id"], "cap001", "the page matches the two by capture_id");
    let photo = http
        .get(format!("{base}/api/collection/captures/{file}"))
        .header("Cookie", &alice_ck)
        .send()
        .await
        .unwrap();
    assert_eq!(photo.status(), 200, "the photo the event names is served to its user");
    assert!(bob_ev_rx.try_recv().is_err(), "Bob must NOT receive Alice's scan event");

    if has_real_card {
        // Default staging_mode = true: scanned card lands in Scanned Inventory first (not Collection yet)
        // "added" for the station (the phone's word); the server's own status rides along
        assert_eq!(up_json["status"], "added");
        assert_eq!(up_json["internal_status"], "staged");
        assert_eq!(up_json["card"]["name"], "Gandalf's Sanction");
        assert!(up_json["sync_key"].as_str().is_some_and(|k| !k.is_empty()));
        assert_eq!(up_json["identify"]["matched"]["name"], "Gandalf's Sanction");
        assert_eq!(up_json["identify"]["ocr"]["set_code"], "LTR");
        assert_eq!(up_json["identify"]["ocr"]["collector_number"], "0208");

        let tray_id = up_json["tray_item"]["id"].as_i64().unwrap();

        // Check Scanned Inventory edit (bump qty to 2, set condition LP) + to-collection info
        let patch_res: Value = http
            .patch(format!("{base}/api/scan/tray/{tray_id}"))
            .header("cookie", &alice_ck)
            .json(&json!({ "quantity": 2, "condition": "Lightly Played" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(patch_res["item"]["quantity"], 2);
        assert_eq!(patch_res["item"]["condition"], "Lightly Played");

        let to_col: Value = http
            .get(format!("{base}/api/scan/tray/to-collection"))
            .header("cookie", &alice_ck)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(to_col["cards"], 2);

        // Move Scanned Inventory to Collection and assign location "Trade Binder"
        let commit_res: Value = http
            .post(format!("{base}/api/scan/tray/commit"))
            .header("cookie", &alice_ck)
            .json(&json!({ "location": "Trade Binder" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(commit_res["committed"], 1);
        assert_eq!(commit_res["moved_copies"], 2);

        // Verify Alice's collection has 2x Gandalf's Sanction in "Trade Binder", Bob's has 0 cards
        let alice_col: Value = http
            .get(format!("{base}/api/collection"))
            .header("cookie", &alice_ck)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(alice_col["stats"]["total_cards"], 2);
        assert_eq!(alice_col["items"][0]["card_name"], "Gandalf's Sanction");
        assert_eq!(alice_col["items"][0]["location"], "Trade Binder");
        assert_eq!(alice_col["items"][0]["condition"], "Lightly Played");

        let bob_col: Value = http
            .get(format!("{base}/api/collection"))
            .header("cookie", &bob_ck)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(bob_col["stats"]["total_cards"], 0);
    }

    // The reading log: each capture's reading with what became of the card and what each step saw;
    // a review settled by hand as a pick that names the same capture
    let log_path = dir.join("logs").join("reading.jsonl");
    let log_lines = || -> Vec<Value> {
        std::fs::read_to_string(&log_path)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    };
    let first = log_lines().into_iter().next().expect("the capture's reading is logged");
    assert_eq!(first["station"], "alice-cam");
    assert!(first["capture_id"].as_str().is_some_and(|c| !c.is_empty()));
    assert!(first["ts"].as_u64().is_some() && first["elapsed_ms"].as_u64().is_some());
    assert!(first["ms"]["picture"].as_u64().is_some() && first["candidates"].is_array());
    if has_real_card {
        assert_eq!(first["outcome"], "staged");
        assert_eq!(first["kind"], "matched");
        assert_eq!(first["ocr"]["number"], "0208");
    }
    let blank = {
        let img = image::RgbImage::from_pixel(63, 88, image::Rgb([128, 128, 128]));
        let mut buf = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img).write_to(&mut buf, image::ImageFormat::Jpeg).unwrap();
        buf.into_inner()
    };
    let form_blank = Form::new()
        .part("image", Part::bytes(blank).file_name("blank.jpg").mime_str("image/jpeg").unwrap())
        .text("mode", "auto")
        .text("capture_id", "cap004");
    let up_blank: Value = http
        .post(format!("{base}/api/stations/alice-cam/captures"))
        .header("X-Station-Token", &raw_alice_tok)
        .multipart(form_blank)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let review_id = up_blank["review_item"]["id"].as_i64().expect("a blank picture goes to review");
    let read_row = log_lines().pop().unwrap();
    assert_eq!((read_row["outcome"].as_str(), read_row["kind"].as_str()), (Some("review"), Some("review")));
    assert!(read_row["reason"].as_str().is_some_and(|r| !r.is_empty()));
    let approve = http
        .post(format!("{base}/api/review/{review_id}/approve"))
        .header("cookie", &alice_ck)
        .json(&json!({ "card_id": "ltr-208" }))
        .send()
        .await
        .unwrap();
    assert_eq!(approve.status(), 200);
    let mut pick = None;
    for _ in 0..50 {
        pick = log_lines().into_iter().find(|v| v["kind"] == "review_pick");
        if pick.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let pick = pick.expect("the review pick is logged");
    assert_eq!(pick["capture_id"], read_row["capture_id"]);
    assert_eq!(pick["picked"], "ltr-208");
    assert!(pick["candidates"].is_array() && pick.get("rank").is_some());
    // Undone, the pick no longer stands: a line says so, for the same capture
    let undo = http
        .post(format!("{base}/api/review/undo"))
        .header("cookie", &alice_ck)
        .send()
        .await
        .unwrap();
    assert_eq!(undo.status(), 200);
    let undone = log_lines().into_iter().find(|v| v["kind"] == "review_pick_undone").expect("the undo is logged");
    assert_eq!(undone["capture_id"], read_row["capture_id"]);
    // Neither is a reading: the reading figures count the two captures only, and the last reading
    // shown is the review's, without the station or the capture (any signed-in person sees it)
    let telemetry = state.reading.recent_telemetry(200);
    assert_eq!(telemetry.total_reads, 2);
    let last = telemetry.last_read.expect("a last reading");
    assert_eq!(last["kind"], "review");
    assert!(last.get("station").is_none() && last.get("capture_id").is_none() && last.get("candidates").is_none());

    // 4. Shared station rejects upload when unclaimed (409), then routes to Bob after Bob claims it
    let form_unclaimed = Form::new()
        .part("image", Part::bytes(card_bytes.clone()).file_name("c2.jpg").mime_str("image/jpeg").unwrap())
        .text("mode", "review")
        .text("capture_id", "cap002");
    let up_unclaimed = http
        .post(format!("{base}/api/stations/shared-box/captures"))
        .header("X-Station-Token", &raw_shared_tok)
        .multipart(form_unclaimed)
        .send()
        .await
        .unwrap();
    assert_eq!(up_unclaimed.status(), 409);

    let claim = http
        .post(format!("{base}/api/stations/shared-box/claim"))
        .header("cookie", &bob_ck)
        .send()
        .await
        .unwrap();
    assert_eq!(claim.status(), 200);

    let form_claimed = Form::new()
        .part("image", Part::bytes(card_bytes).file_name("c3.jpg").mime_str("image/jpeg").unwrap())
        .text("mode", "auto")
        .text("capture_id", "cap003");
    let up_claimed = http
        .post(format!("{base}/api/stations/shared-box/captures"))
        .header("X-Station-Token", &raw_shared_tok)
        .multipart(form_claimed)
        .send()
        .await
        .unwrap();
    assert_eq!(up_claimed.status(), 200);
    assert!(bob_ev_rx.try_recv().is_ok(), "Bob should receive event for claimed shared station");

    srv.abort();
    worker.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

/// A station that reconnected before its old connection closed (Wi-Fi gone, noticed later) stays
/// connected when the old one finally closes: only its own connection ends a registration.
#[tokio::test]
async fn an_old_connection_closing_leaves_the_reconnected_station_online() {
    let dir = temp_data_dir("card-server-reconnect");
    seed_cards_db(&dir.join("cards_database.db"));
    let state = AppState::open(&dir).unwrap();
    let app = build_router(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let ws_url = format!("ws://{addr}/socket.io/?EIO=4&transport=websocket");
    let srv = tokio::spawn(async move {
        axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>())
            .await
            .unwrap();
    });
    let http = reqwest::Client::new();
    let boot = http
        .post(format!("{base}/api/auth/bootstrap"))
        .json(&json!({ "username": "admin", "password": "admin-password-1" }))
        .send()
        .await
        .unwrap();
    let admin_ck = boot.headers().get("set-cookie").unwrap().to_str().unwrap().split(';').next().unwrap().to_string();
    let tok: Value = http
        .post(format!("{base}/api/station-tokens"))
        .header("cookie", &admin_ck)
        .json(&json!({ "label": "Box", "shared": true }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let raw = tok["token"].as_str().unwrap().to_string();
    let connect = || async {
        let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
        let _open = ws.next().await.unwrap().unwrap();
        ws.send(Message::Text(format!("40/station,{}", json!({"id": "box", "name": "Box", "token": raw})).into()))
            .await
            .unwrap();
        let ok = ws.next().await.unwrap().unwrap().into_text().unwrap();
        assert!(ok.starts_with("40/station"), "got {ok}");
        ws
    };
    let connected = || async {
        let list: Value = http
            .get(format!("{base}/api/stations"))
            .header("cookie", &admin_ck)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        list["stations"].as_array().unwrap().iter().find(|s| s["id"] == "box").map(|s| s["connected"] == true)
    };
    let mut old = connect().await;
    let _new = connect().await;
    old.close(None).await.unwrap();
    drop(old);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(connected().await, Some(true), "the old connection closing took the reconnected station offline");
    drop(_new);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(connected().await, Some(false), "its own connection closing: offline");
    srv.abort();
}

/// A page that fell behind (more events than its queue holds) is told to resync, not left
/// missing them
#[tokio::test]
async fn a_page_that_missed_events_is_told_to_resync() {
    let dir = temp_data_dir("card-server-resync");
    seed_cards_db(&dir.join("cards_database.db"));
    let state = AppState::open(&dir).unwrap();
    let app = build_router(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let srv = tokio::spawn(async move {
        axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>())
            .await
            .unwrap();
    });
    let http = reqwest::Client::new();
    let boot = http
        .post(format!("{base}/api/auth/bootstrap"))
        .json(&json!({ "username": "admin", "password": "admin-password-1" }))
        .send()
        .await
        .unwrap();
    let ck = boot.headers().get("set-cookie").unwrap().to_str().unwrap().split(';').next().unwrap().to_string();
    let me: Value = http.get(format!("{base}/api/auth/status")).header("cookie", &ck).send().await.unwrap().json().await.unwrap();
    let uid = me["user"]["id"].as_str().expect("user id").to_string();
    let mut resp = http.get(format!("{base}/api/events")).header("cookie", &ck).send().await.unwrap();
    assert_eq!(resp.status(), 200);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    // More than the page's queue (64) before it reads any
    for i in 0..200 {
        state.event_hub.emit_to_user(&uid, "tray_changed", json!({ "n": i }));
    }
    let mut seen = String::new();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < until && !seen.contains("event: resync") {
        match tokio::time::timeout(std::time::Duration::from_secs(1), resp.chunk()).await {
            Ok(Ok(Some(c))) => seen.push_str(&String::from_utf8_lossy(&c)),
            _ => break,
        }
    }
    assert!(seen.contains("event: resync"), "no resync in: {}", &seen[..seen.len().min(300)]);
    srv.abort();
}

/// A capture the station could not take or save: auto-capture goes off (the station is told) and
/// the page gets capture_stop with the reason, rather than the run waiting for an answer
#[tokio::test]
async fn a_failed_capture_stops_the_run_and_tells_the_page() {
    let dir = temp_data_dir("card-server-capture-failed");
    seed_cards_db(&dir.join("cards_database.db"));
    let state = AppState::open(&dir).unwrap();
    let app = build_router(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let ws_url = format!("ws://{addr}/socket.io/?EIO=4&transport=websocket");
    let srv = tokio::spawn(async move {
        axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>())
            .await
            .unwrap();
    });
    let http = reqwest::Client::new();
    let boot = http
        .post(format!("{base}/api/auth/bootstrap"))
        .json(&json!({ "username": "admin", "password": "admin-password-1" }))
        .send()
        .await
        .unwrap();
    let ck = boot.headers().get("set-cookie").unwrap().to_str().unwrap().split(';').next().unwrap().to_string();
    let tok: Value = http
        .post(format!("{base}/api/station-tokens"))
        .header("cookie", &ck)
        .json(&json!({ "label": "Desk" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let raw = tok["token"].as_str().unwrap().to_string();
    let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
    let _open = ws.next().await.unwrap().unwrap();
    ws.send(Message::Text(format!("40/station,{}", json!({"id": "desk", "name": "Desk", "token": raw})).into()))
        .await
        .unwrap();
    let ok = ws.next().await.unwrap().unwrap().into_text().unwrap();
    assert!(ok.starts_with("40/station"), "got {ok}");
    let st: Value = http
        .post(format!("{base}/api/stations/desk/auto-capture"))
        .header("cookie", &ck)
        .json(&json!({ "enabled": true }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(st["auto_capture_enabled"], true, "{st}");
    // Station reports status while auto-capture is on, then fails a capture before sending another status
    ws.send(Message::Text(
        "42/station,1[\"status\",{\"state\":{\"camera_type\":\"usb\",\"auto_capture_enabled\":true},\"detection\":{}}]".into(),
    ))
    .await
    .unwrap();
    let _st_ack = ws.next().await.unwrap().unwrap();
    let mut events = http.get(format!("{base}/api/events")).header("cookie", &ck).send().await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    ws.send(Message::Text("42/station,[\"capture_failed\",{\"error\":\"the disk is full\"}]".into()))
        .await
        .unwrap();

    let mut seen = String::new();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < until && !seen.contains("event: capture_stop") {
        match tokio::time::timeout(std::time::Duration::from_secs(1), events.chunk()).await {
            Ok(Ok(Some(c))) => seen.push_str(&String::from_utf8_lossy(&c)),
            _ => {}
        }
    }
    assert!(seen.contains("event: capture_stop") && seen.contains("the disk is full"), "page got: {seen}");
    // Immediately on capture_stop (before the station sends another status), /api/stations must already report auto_capture_enabled: false
    let list: Value = http
        .get(format!("{base}/api/stations"))
        .header("cookie", &ck)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let desk = list["stations"].as_array().unwrap().iter().find(|s| s["id"] == "desk").unwrap();
    assert_eq!(desk["live_state"]["auto_capture_enabled"], false, "stale live_state: {desk}");
    // The station was told: auto-capture off (the last auto-capture command it got says false)
    let mut last_auto = None;
    while let Ok(Some(Ok(m))) = tokio::time::timeout(std::time::Duration::from_millis(500), ws.next()).await {
        if let Ok(t) = m.into_text() {
            if t.contains("auto_capture_enabled") {
                last_auto = Some(t.contains("\"auto_capture_enabled\":true"));
            }
        }
    }
    assert_eq!(last_auto, Some(false), "the station was not told to stop (the last auto-capture it got is on)");
    srv.abort();
}
