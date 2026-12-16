use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use card_server::auth::hash_token;
use card_server::build_router;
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
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(c) = cookie {
        builder = builder.header(header::COOKIE, c);
    }
    let req = if let Some(b) = body {
        builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(b.to_string()))
            .unwrap()
    } else {
        builder.body(Body::empty()).unwrap()
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let set_cookie = resp
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.split(';').next().unwrap_or("").to_string());
    let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    (status, set_cookie, bytes)
}

async fn send_json(
    app: &axum::Router,
    method: Method,
    uri: &str,
    cookie: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Option<String>, Value) {
    let (status, ck, bytes) = send(app, method, uri, cookie, body).await;
    let val = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, ck, val)
}

#[tokio::test]
async fn bootstrap_adopts_legacy_data_and_blocks_second_bootstrap() {
    let dir = temp_data_dir("card-server-bootstrap");
    // Seed fake legacy single-user files + shared cards_database.db
    std::fs::write(dir.join("cards_database.db"), b"shared-cards").unwrap();
    std::fs::write(dir.join("scan_inventory.db"), b"legacy-scan").unwrap();
    std::fs::write(dir.join("decks.db"), b"legacy-decks").unwrap();
    std::fs::create_dir_all(dir.join("captures")).unwrap();
    std::fs::write(dir.join("captures/card1.jpg"), b"jpg").unwrap();

    let state = AppState::open(&dir).unwrap();
    let app = build_router(state);

    let (st, _, body) = send_json(&app, Method::GET, "/api/auth/status", None, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(body["needs_bootstrap"], true);
    assert_eq!(body["authenticated"], false);

    let (st, cookie, body) = send_json(
        &app,
        Method::POST,
        "/api/auth/bootstrap",
        None,
        Some(json!({
            "username": "fernando",
            "display_name": "Fernando",
            "password": "super-secret-password"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert!(cookie.is_some());
    let admin_id = body["user"]["id"].as_str().unwrap().to_string();
    assert_eq!(body["user"]["role"], "admin");

    // Shared DB stayed in data/, legacy user files moved to data/users/<admin_id>/
    assert!(dir.join("cards_database.db").is_file());
    assert!(!dir.join("scan_inventory.db").exists());
    assert!(dir.join("users").join(&admin_id).join("scan_inventory.db").is_file());
    assert!(dir.join("users").join(&admin_id).join("decks.db").is_file());
    assert!(dir.join("users").join(&admin_id).join("captures/card1.jpg").is_file());

    // Second bootstrap must fail with 409 Conflict
    let (st2, _, _) = send_json(
        &app,
        Method::POST,
        "/api/auth/bootstrap",
        None,
        Some(json!({
            "username": "attacker",
            "password": "another-password"
        })),
    )
    .await;
    assert_eq!(st2, StatusCode::CONFLICT);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn user_lifecycle_roles_and_session_revocation() {
    let dir = temp_data_dir("card-server-users");
    let state = AppState::open(&dir).unwrap();
    let app = build_router(state);

    let (_, admin_ck, admin_body) = send_json(
        &app,
        Method::POST,
        "/api/auth/bootstrap",
        None,
        Some(json!({ "username": "admin", "password": "admin-password-1" })),
    )
    .await;
    let admin_ck = admin_ck.unwrap();
    let admin_id = admin_body["user"]["id"].as_str().unwrap().to_string();

    // Admin creates a member account
    let (st, _, body) = send_json(
        &app,
        Method::POST,
        "/api/admin/users",
        Some(&admin_ck),
        Some(json!({
            "username": "alice",
            "display_name": "Alice",
            "password": "alice-password-1",
            "role": "member"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let alice_id = body["user"]["id"].as_str().unwrap().to_string();

    // Wrong password rejected
    let (st, _, _) = send_json(
        &app,
        Method::POST,
        "/api/auth/login",
        None,
        Some(json!({ "username": "alice", "password": "wrong-password" })),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // Wait out 1s backoff or clear? Test throttle returns 429 immediately after failure!
    let (st, _, _) = send_json(
        &app,
        Method::POST,
        "/api/auth/login",
        None,
        Some(json!({ "username": "alice", "password": "alice-password-1" })),
    )
    .await;
    assert_eq!(st, StatusCode::TOO_MANY_REQUESTS);

    // Admin creates Bob and Bob logs in cleanly on first try
    let (st, _, bob_body) = send_json(
        &app,
        Method::POST,
        "/api/admin/users",
        Some(&admin_ck),
        Some(json!({ "username": "bob", "display_name": "Bob", "password": "bob-password-1" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let bob_id = bob_body["user"]["id"].as_str().unwrap().to_string();

    let (st, bob_ck, _) = send_json(
        &app,
        Method::POST,
        "/api/auth/login",
        None,
        Some(json!({ "username": "bob", "password": "bob-password-1" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let bob_ck = bob_ck.unwrap();

    // Member Bob cannot access admin user list (403)
    let (st, _, _) = send_json(&app, Method::GET, "/api/admin/users", Some(&bob_ck), None).await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Admin cannot disable the last active admin (409)
    let (st, _, _) = send_json(
        &app,
        Method::PATCH,
        &format!("/api/admin/users/{admin_id}"),
        Some(&admin_ck),
        Some(json!({ "disabled": true })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);

    // Disabling Bob immediately invalidates Bob's existing session
    let (st, _, _) = send_json(
        &app,
        Method::PATCH,
        &format!("/api/admin/users/{bob_id}"),
        Some(&admin_ck),
        Some(json!({ "disabled": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = send_json(&app, Method::GET, "/api/shares", Some(&bob_ck), None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // Admin deletes Alice cleanly
    let (st, _, _) = send_json(
        &app,
        Method::DELETE,
        &format!("/api/admin/users/{alice_id}"),
        Some(&admin_ck),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn share_links_are_read_only_scoped_and_revocable() {
    let dir = temp_data_dir("card-server-shares");
    let state = AppState::open(&dir).unwrap();
    let app = build_router(state);

    let (_, admin_ck, _) = send_json(
        &app,
        Method::POST,
        "/api/auth/bootstrap",
        None,
        Some(json!({ "username": "admin", "display_name": "Admin", "password": "admin-password-1" })),
    )
    .await;
    let admin_ck = admin_ck.unwrap();

    // Create Alice & Bob
    for (u, dn, pw) in [("alice", "Alice W.", "alice-pass-1"), ("bob", "Bob", "bob-pass-1")] {
        let (st, _, _) = send_json(
            &app,
            Method::POST,
            "/api/admin/users",
            Some(&admin_ck),
            Some(json!({ "username": u, "display_name": dn, "password": pw })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
    }
    let (_, alice_ck, _) = send_json(
        &app,
        Method::POST,
        "/api/auth/login",
        None,
        Some(json!({ "username": "alice", "password": "alice-pass-1" })),
    )
    .await;
    let alice_ck = alice_ck.unwrap();
    let (_, bob_ck, _) = send_json(
        &app,
        Method::POST,
        "/api/auth/login",
        None,
        Some(json!({ "username": "bob", "password": "bob-pass-1" })),
    )
    .await;
    let bob_ck = bob_ck.unwrap();

    // Alice creates a collection-only share link with prices hidden
    let (st, _, created) = send_json(
        &app,
        Method::POST,
        "/api/shares",
        Some(&alice_ck),
        Some(json!({
            "label": "Trade Binder",
            "scope": "collection",
            "show_prices": false,
            "show_locations": false
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let token = created["share"]["token"].as_str().unwrap().to_string();

    // Anonymous visitor can view share info and HTML page
    let (st, _, info) = send_json(&app, Method::GET, &format!("/api/share/{token}/info"), None, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(info["read_only"], true);
    assert_eq!(info["owner"], "Alice W.");
    assert_eq!(info["allows_collection"], true);
    assert_eq!(info["allows_decks"], false);
    assert_eq!(info["show_prices"], false);
    assert!(info.get("owner_user_id").is_none());

    let (st, _, html_bytes) = send(&app, Method::GET, &format!("/share/{token}"), None, None).await;
    assert_eq!(st, StatusCode::OK);
    let html = String::from_utf8(html_bytes).unwrap();
    assert!(html.contains("VIEW ONLY"));
    assert!(html.contains("Alice W."));
    assert!(html.contains("Trade Binder"));

    // Bob cannot revoke Alice's share link
    let (st, _, _) = send_json(
        &app,
        Method::DELETE,
        &format!("/api/shares/{token}"),
        Some(&bob_ck),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Alice revokes it -> public endpoint immediately returns 404
    let (st, _, _) = send_json(
        &app,
        Method::DELETE,
        &format!("/api/shares/{token}"),
        Some(&alice_ck),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = send_json(&app, Method::GET, &format!("/api/share/{token}/info"), None, None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn personal_and_shared_stations_enforce_ownership_and_claiming() {
    let dir = temp_data_dir("card-server-stations");
    let state = AppState::open(&dir).unwrap();
    let app = build_router(state.clone());

    let (_, admin_ck, _) = send_json(
        &app,
        Method::POST,
        "/api/auth/bootstrap",
        None,
        Some(json!({ "username": "admin", "display_name": "Admin", "password": "admin-password-1" })),
    )
    .await;
    let admin_ck = admin_ck.unwrap();

    let (_, _, alice_res) = send_json(
        &app,
        Method::POST,
        "/api/admin/users",
        Some(&admin_ck),
        Some(json!({ "username": "alice", "display_name": "Alice", "password": "alice-pass-1" })),
    )
    .await;
    let alice_id = alice_res["user"]["id"].as_str().unwrap().to_string();

    let (_, _, _) = send_json(
        &app,
        Method::POST,
        "/api/admin/users",
        Some(&admin_ck),
        Some(json!({ "username": "bob", "display_name": "Bob", "password": "bob-pass-1" })),
    )
    .await;

    let (_, alice_ck, _) = send_json(
        &app,
        Method::POST,
        "/api/auth/login",
        None,
        Some(json!({ "username": "alice", "password": "alice-pass-1" })),
    )
    .await;
    let alice_ck = alice_ck.unwrap();

    let (_, bob_ck, _) = send_json(
        &app,
        Method::POST,
        "/api/auth/login",
        None,
        Some(json!({ "username": "bob", "password": "bob-pass-1" })),
    )
    .await;
    let bob_ck = bob_ck.unwrap();

    // Alice cannot create a shared station token (403)
    let (st, _, _) = send_json(
        &app,
        Method::POST,
        "/api/station-tokens",
        Some(&alice_ck),
        Some(json!({ "label": "Shared rig", "shared": true })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Alice creates a personal token; Admin creates a shared token
    let (st, _, alice_tok) = send_json(
        &app,
        Method::POST,
        "/api/station-tokens",
        Some(&alice_ck),
        Some(json!({ "label": "Alice laptop" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let raw_alice_tok = alice_tok["token"].as_str().unwrap();
    assert_eq!(
        state.db.resolve_station_token(&hash_token(raw_alice_tok)).unwrap(),
        Some(Some(alice_id.clone()))
    );

    let (st, _, shared_tok) = send_json(
        &app,
        Method::POST,
        "/api/station-tokens",
        Some(&admin_ck),
        Some(json!({ "label": "Living room feeder", "shared": true })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let raw_shared_tok = shared_tok["token"].as_str().unwrap();
    assert_eq!(
        state.db.resolve_station_token(&hash_token(raw_shared_tok)).unwrap(),
        Some(None)
    );

    // Register one personal station (Alice) and one shared station
    state.db.upsert_station("alice-cam", "Alice Desk", Some(&alice_id)).unwrap();
    state.db.upsert_station("shared-box", "Feeder Box", None).unwrap();

    // Alice sees both stations; Bob sees ONLY the shared station
    let (_, _, alice_list) = send_json(&app, Method::GET, "/api/stations", Some(&alice_ck), None).await;
    assert_eq!(alice_list["stations"].as_array().unwrap().len(), 2);

    let (_, _, bob_list) = send_json(&app, Method::GET, "/api/stations", Some(&bob_ck), None).await;
    let bob_stations = bob_list["stations"].as_array().unwrap();
    assert_eq!(bob_stations.len(), 1);
    assert_eq!(bob_stations[0]["id"], "shared-box");

    // Bob cannot claim Alice's personal station (403)
    let (st, _, _) = send_json(
        &app,
        Method::POST,
        "/api/stations/alice-cam/claim",
        Some(&bob_ck),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Alice claims shared-box -> Bob gets 409 Conflict -> Bob cannot release it (403)
    let (st, _, _) = send_json(
        &app,
        Method::POST,
        "/api/stations/shared-box/claim",
        Some(&alice_ck),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = send_json(
        &app,
        Method::POST,
        "/api/stations/shared-box/claim",
        Some(&bob_ck),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);

    let (st, _, _) = send_json(
        &app,
        Method::POST,
        "/api/stations/shared-box/release",
        Some(&bob_ck),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Alice releases -> Bob claims cleanly
    let (st, _, _) = send_json(
        &app,
        Method::POST,
        "/api/stations/shared-box/release",
        Some(&alice_ck),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, claimed) = send_json(
        &app,
        Method::POST,
        "/api/stations/shared-box/claim",
        Some(&bob_ck),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(claimed["station"]["active_display_name"], "Bob");

    // Admin can force-claim shared-box from Bob
    let (st, _, forced) = send_json(
        &app,
        Method::POST,
        "/api/stations/shared-box/claim",
        Some(&admin_ck),
        Some(json!({ "force": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(forced["station"]["active_display_name"], "Admin");

    let _ = std::fs::remove_dir_all(&dir);
}
