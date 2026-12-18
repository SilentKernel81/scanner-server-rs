//! Station settings (porting plan, Phase 5), through the routes and the real Socket.IO link:
//! - switches are checked (true / false);
//! - the station's own (fast scan, debug trace) go to it; the server's reading settings (stop at a
//!   card back, cards all the same way) stay on the server and are used when its captures are read;
//! - set while the station is offline, they are kept and handed to it when it connects again
//!   (a restarted station used to lose its dropper and timings);
//! - Forget Feeder: the dropper off with no feeder, sent and kept.

use card_server::reading::ReadOptions;
use card_server::routes::scan::station_read_options;
use card_server::state::AppState;
use card_server::build_router;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect(ws_url: &str, token: &str) -> Ws {
    let (mut ws, _) = tokio_tungstenite::connect_async(ws_url).await.unwrap();
    let _open = ws.next().await.unwrap().unwrap();
    ws.send(Message::Text(
        format!("40/station,{}", json!({"id": "desk-cam", "name": "Desk", "token": token})).into(),
    ))
    .await
    .unwrap();
    let ok = ws.next().await.unwrap().unwrap().into_text().unwrap();
    assert!(ok.starts_with("40/station"), "{ok}");
    ws
}

/// The station's hello, and the server's answer to it.
async fn hello(ws: &mut Ws) -> Value {
    ws.send(Message::Text("42/station,7[\"hello\",{}]".into())).await.unwrap();
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), ws.next()).await.unwrap().unwrap().unwrap();
        let text = msg.into_text().unwrap().to_string();
        if let Some(rest) = text.strip_prefix("43/station,7") {
            let arr: Vec<Value> = serde_json::from_str(rest).unwrap();
            return arr[0].clone();
        }
    }
}

/// The next `set` the server sends the station.
async fn next_set(ws: &mut Ws) -> Value {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), ws.next()).await.unwrap().unwrap().unwrap();
        let Ok(text) = msg.into_text() else { continue };
        if let Some(rest) = text.strip_prefix("42/station,") {
            let arr: Vec<Value> = serde_json::from_str(rest).unwrap();
            if arr[0] == "set" {
                return arr[1].clone();
            }
        }
    }
}

#[tokio::test]
async fn settings_go_where_they_belong_and_come_back_on_reconnect() {
    let dir = std::env::temp_dir().join(format!("st-settings-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    let state = AppState::open(&dir).unwrap();
    let app = build_router(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let base = format!("http://{addr}");
    let ws_url = format!("ws://{addr}/socket.io/?EIO=4&transport=websocket");
    let http = reqwest::Client::new();

    let boot = http
        .post(format!("{base}/api/auth/bootstrap"))
        .json(&json!({"username": "admin", "password": "admin-password-1"}))
        .send()
        .await
        .unwrap();
    let ck = boot.headers().get("set-cookie").unwrap().to_str().unwrap().split(';').next().unwrap().to_string();
    let tok: Value = http
        .post(format!("{base}/api/station-tokens"))
        .header("cookie", &ck)
        .json(&json!({"label": "Desk"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let token = tok["token"].as_str().unwrap().to_string();
    let set = |body: Value| {
        http.post(format!("{base}/api/stations/desk-cam/set")).header("cookie", &ck).json(&body).send()
    };

    let mut ws = connect(&ws_url, &token).await;
    let first = hello(&mut ws).await;
    assert!(first["set"].get("fast_scan_mode").is_none(), "nothing kept yet: {first}");

    // Switches are switches
    for bad in [json!({"fast_scan_mode": "yes"}), json!({"cards_same_way": 1}), json!({"stop_at_card_back": null})] {
        let r = set(bad.clone()).await.unwrap();
        assert_eq!(r.status(), 400, "{bad}");
    }

    // Defaults before anything is set: a card back stops, cards are read either way up
    let d = station_read_options(&state, "desk-cam");
    assert!(d.stop_at_card_back && !d.cards_same_way);

    let r = set(json!({"fast_scan_mode": false, "debug_trace_enabled": true, "stop_at_card_back": false, "cards_same_way": true}))
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    // The station gets its own two, never the server's reading settings
    let got = next_set(&mut ws).await;
    assert_eq!((got["fast_scan_mode"].as_bool(), got["debug_trace_enabled"].as_bool()), (Some(false), Some(true)));
    assert!(got.get("stop_at_card_back").is_none() && got.get("cards_same_way").is_none(), "{got}");
    // ...which the reading of its captures uses; an upload from no station keeps the defaults
    let o = station_read_options(&state, "desk-cam");
    assert!(!o.stop_at_card_back && o.cards_same_way);
    let none = station_read_options(&state, "");
    let def = ReadOptions::default();
    assert_eq!((none.stop_at_card_back, none.cards_same_way), (def.stop_at_card_back, def.cards_same_way));
    // A reading setting alone sends the station nothing
    assert_eq!(set(json!({"cards_same_way": false})).await.unwrap().status(), 200);
    assert!(!station_read_options(&state, "desk-cam").cards_same_way);

    // A paired feeder, then Forget Feeder: the station is sent the dropper off with no feeder
    let feeder = json!({"dropper": {"enabled": true, "feeder": {"ip": "192.168.1.77", "name": "Feeder"}, "pair_key": "0123456789abcdef0123"}});
    assert_eq!(set(feeder).await.unwrap().status(), 200);
    assert_eq!(next_set(&mut ws).await["dropper"]["feeder"]["ip"], "192.168.1.77");
    let forget = json!({"dropper": {"enabled": false, "feeder": null, "pair_key": null}});
    assert_eq!(set(forget).await.unwrap().status(), 200);
    let got = next_set(&mut ws).await;
    assert_eq!(got["dropper"], json!({"enabled": false, "feeder": null, "pair_key": null}), "{got}");

    // Offline: kept, and handed over when it connects again
    drop(ws);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let r: Value = set(json!({"fast_scan_mode": true, "auto_capture_delay": 2.5})).await.unwrap().json().await.unwrap();
    assert_eq!(r["success"], true);
    assert_eq!(r["station_offline"], true);
    let mut ws = connect(&ws_url, &token).await;
    let again = hello(&mut ws).await;
    let s = &again["set"];
    assert_eq!(s["fast_scan_mode"], true, "{again}");
    assert_eq!(s["debug_trace_enabled"], true);
    assert_eq!(s["auto_capture_delay"], 2.5);
    assert!(s.get("cards_same_way").is_none());
    assert_eq!(s["dropper"]["enabled"], false);
    assert!(s["dropper"]["feeder"].is_null() && s["dropper"]["pair_key"].is_null(), "the feeder stays forgotten: {s}");
    assert!(s["_revision"].is_array(), "still a revisioned set: {s}");
    let _ = std::fs::remove_dir_all(&dir);
}
