use crate::camera::take_usb_picture;
use crate::config::{
    camera_index_from, checked_form, list_usb_cameras, load_saved, machine_temperature,
    save_settings, tidy_server_url, ResolvedStation,
};
use crate::login::{session_from_cookie, Login};
use crate::scanner::SharedScanner;
use crate::server_link::ServerLink;
use crate::uploader::Uploader;
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;

const SETUP_HTML: &str = include_str!("../../../web/station_setup.html");

#[derive(Clone)]
pub struct SetupAppState {
    pub data_dir: PathBuf,
    pub resolved: ResolvedStation,
    pub login: Arc<Login>,
    pub scanner: Option<SharedScanner>,
    pub link: Option<ServerLink>,
    pub uploader: Option<Uploader>,
    pub http: reqwest::Client,
    pub restart_tx: watch::Sender<bool>,
}

fn unauthorized(login: &Login) -> Response {
    let mode = if login.has_password() { "needed" } else { "create" };
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({"error": "Log in first", "login": mode})),
    )
        .into_response()
}

fn check_auth(headers: &HeaderMap, login: &Login) -> Result<(), Response> {
    let cookie = headers.get(header::COOKIE).and_then(|v| v.to_str().ok());
    let token = session_from_cookie(cookie);
    if login.valid_session(token.as_deref()) {
        Ok(())
    } else {
        Err(unauthorized(login))
    }
}

async fn index_page() -> Html<&'static str> {
    Html(SETUP_HTML)
}

async fn api_login(State(st): State<SetupAppState>, Json(body): Json<Value>) -> Response {
    let pw = body.get("password").and_then(|v| v.as_str()).unwrap_or("");
    let new_pw = body.get("new_password").and_then(|v| v.as_str()).unwrap_or("");

    if !st.login.has_password() {
        if let Err(e) = st.login.set_password(new_pw) {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": e}))).into_response();
        }
    } else {
        match st.login.check(pw) {
            Ok(true) => {}
            Ok(false) => {
                return (StatusCode::UNAUTHORIZED, Json(json!({"error": "Wrong password"}))).into_response();
            }
            Err(e) => {
                return (StatusCode::TOO_MANY_REQUESTS, Json(json!({"error": e}))).into_response();
            }
        }
    }

    let session = st.login.new_session().unwrap_or_default();
    let mut headers = HeaderMap::new();
    headers.insert(
        header::SET_COOKIE,
        Login::cookie_header(&session).parse().unwrap(),
    );
    (StatusCode::OK, headers, Json(json!({"ok": true}))).into_response()
}

async fn api_logout() -> Response {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::SET_COOKIE,
        Login::cookie_header("").parse().unwrap(),
    );
    (StatusCode::OK, headers, Json(json!({"ok": true}))).into_response()
}

async fn api_state(State(st): State<SetupAppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = check_auth(&headers, &st.login) {
        return resp;
    }
    let (cam_open, cam_err, fps) = match st.scanner.as_ref() {
        Some(sc) => {
            let s = sc.state.lock().unwrap();
            (
                s.camera_open,
                s.camera_error.clone(),
                if s.camera_open {
                    Some((s.frame_rate * 10.0).round() / 10.0)
                } else {
                    None
                },
            )
        }
        None => (false, None, None),
    };
    let set_up = !st.resolved.server.is_empty();
    let connected = st.link.as_ref().is_some_and(|l| l.is_connected());
    let waiting = st.uploader.as_ref().map_or(0, |u| u.pending_count());
    let held = st.uploader.as_ref().and_then(|u| u.held_summary());

    Json(json!({
        "settings": {
            "server": st.resolved.server,
            "id": st.resolved.id,
            "name": st.resolved.name,
            "camera": st.resolved.camera,
            "camera_index": st.resolved.camera_index.clone().unwrap_or_else(|| "auto".to_string()),
            "crop": st.resolved.crop,
        },
        "has_token": !st.resolved.token.is_empty(),
        "fixed": st.resolved.fixed,
        "password_fixed": st.login.fixed,
        "cameras": list_usb_cameras(),
        "status": {
            "set_up": set_up,
            "connected": connected,
            "camera_type": if cam_open { Value::String("usb".into()) } else { Value::Null },
            "camera_error": cam_err,
            "scanning": cam_open,
            "frames_per_second": fps,
            "waiting_uploads": waiting,
            "held_uploads": held,
            "temperature": machine_temperature(),
        }
    }))
    .into_response()
}

#[derive(Deserialize)]
struct PictureQuery {
    kind: Option<String>,
    index: Option<String>,
}

async fn api_picture(
    State(st): State<SetupAppState>,
    headers: HeaderMap,
    Query(q): Query<PictureQuery>,
) -> Response {
    if let Err(resp) = check_auth(&headers, &st.login) {
        return resp;
    }
    let kind = q.kind.as_deref().unwrap_or("usb");
    if kind != "usb" {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "Unknown kind of camera"}))).into_response();
    }
    let idx_str = q.index.unwrap_or_else(|| "auto".to_string());
    if let Some(ref sc) = st.scanner {
        if sc.state.lock().unwrap().camera_open {
            if let Some(jpg) = sc.get_whole_picture_jpeg() {
                return ([(header::CONTENT_TYPE, "image/jpeg")], jpg).into_response();
            }
        }
    }
    let res = tokio::task::spawn_blocking(move || {
        let num = camera_index_from(&idx_str)?;
        take_usb_picture(num)
    })
    .await;
    match res {
        Ok(Ok(jpg)) => ([(header::CONTENT_TYPE, "image/jpeg")], jpg).into_response(),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({"error": e}))).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))).into_response(),
    }
}

async fn api_test(
    State(st): State<SetupAppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Err(resp) = check_auth(&headers, &st.login) {
        return resp;
    }
    let raw_server = body.get("server").and_then(|v| v.as_str()).unwrap_or("");
    let server = match tidy_server_url(raw_server) {
        Ok(s) if !s.is_empty() => s,
        Ok(_) => return Json(json!({"ok": false, "message": "Type the server's address first"})).into_response(),
        Err(e) => return Json(json!({"ok": false, "message": e})).into_response(),
    };
    let typed_tok = body.get("token").and_then(|v| v.as_str()).unwrap_or("");
    let token = if !typed_tok.is_empty() {
        typed_tok.to_string()
    } else if st.resolved.server.is_empty() || st.resolved.server == server {
        st.resolved.token.clone()
    } else {
        String::new()
    };

    // 1. Probe /api/health first (Rust card-server-rs), falling back to legacy /api/stations
    let mut is_rust_server = false;
    let mut needs_token = true;
    match st
        .http
        .get(format!("{server}/api/health"))
        .timeout(Duration::from_secs(5))
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => {
            if let Ok(h) = r.json::<Value>().await {
                if h.get("server").and_then(Value::as_str) == Some("card-server-rs")
                    || h.get("status").and_then(Value::as_str) == Some("ok")
                {
                    is_rust_server = true;
                    needs_token = true;
                }
            }
        }
        Ok(_) => {}
        Err(e) => {
            return Json(json!({"ok": false, "message": format!("No answer from {server} ({e})")})).into_response();
        }
    }

    if !is_rust_server {
        let ans = match st
            .http
            .get(format!("{server}/api/stations"))
            .timeout(Duration::from_secs(5))
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                return Json(json!({"ok": false, "message": format!("No answer from {server} ({e})")})).into_response();
            }
        };
        let info: Value = match ans.json::<Value>().await {
            Ok(v) if v.get("stations").is_some() => v,
            _ => {
                return Json(json!({"ok": false, "message": format!("{server} answered, but it is not a Card Scanner server")})).into_response();
            }
        };
        needs_token = info
            .get("token_required")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
    }

    if needs_token {
        if token.is_empty() {
            return Json(json!({
                "ok": false,
                "address": server,
                "message": "Server reached, but a station token is required (create one in Sharing & Stations)"
            }))
            .into_response();
        }
        let check = st
            .http
            .get(format!("{server}/api/stations/{}/captures/0", st.resolved.id))
            .header("X-Station-Token", &token)
            .timeout(Duration::from_secs(5))
            .send()
            .await;
        match check {
            Ok(r) if r.status().as_u16() == 401 => {
                return Json(json!({"ok": false, "address": server, "message": "Server reached, but the station token was refused"})).into_response();
            }
            Ok(_) => {}
            Err(e) => {
                return Json(json!({"ok": false, "address": server, "message": format!("Token check failed ({e})")})).into_response();
            }
        }
    }
    Json(json!({"ok": true, "address": server, "message": "Connected to Card Scanner server (token verified)"})).into_response()
}

async fn api_save(
    State(st): State<SetupAppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Err(resp) = check_auth(&headers, &st.login) {
        return resp;
    }
    let current = load_saved(&st.data_dir);
    let checked = match checked_form(&body, &current) {
        Ok(v) => v,
        Err(e) => return (StatusCode::BAD_REQUEST, Json(json!({"error": e}))).into_response(),
    };
    if let Err(e) = save_settings(&st.data_dir, &checked) {
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))).into_response();
    }
    let tx = st.restart_tx.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let _ = tx.send(true);
    });
    Json(json!({"ok": true, "restarting": true})).into_response()
}

async fn api_restart(State(st): State<SetupAppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = check_auth(&headers, &st.login) {
        return resp;
    }
    let tx = st.restart_tx.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        let _ = tx.send(true);
    });
    Json(json!({"ok": true})).into_response()
}

async fn api_password(
    State(st): State<SetupAppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Err(resp) = check_auth(&headers, &st.login) {
        return resp;
    }
    let cur = body.get("password").and_then(|v| v.as_str()).unwrap_or("");
    let new_pw = body.get("new_password").and_then(|v| v.as_str()).unwrap_or("");
    match st.login.check(cur) {
        Ok(true) => {}
        Ok(false) => return (StatusCode::UNAUTHORIZED, Json(json!({"error": "Current password is wrong"}))).into_response(),
        Err(e) => return (StatusCode::TOO_MANY_REQUESTS, Json(json!({"error": e}))).into_response(),
    }
    if let Err(e) = st.login.set_password(new_pw) {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": e}))).into_response();
    }
    let session = st.login.new_session().unwrap_or_default();
    let mut hdrs = HeaderMap::new();
    hdrs.insert(header::SET_COOKIE, Login::cookie_header(&session).parse().unwrap());
    (StatusCode::OK, hdrs, Json(json!({"ok": true}))).into_response()
}

async fn api_held(
    State(st): State<SetupAppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Err(resp) = check_auth(&headers, &st.login) {
        return resp;
    }
    let action = body.get("action").and_then(|v| v.as_str()).unwrap_or("");
    let count = match (action, st.uploader.as_ref()) {
        ("send", Some(u)) => u.send_held(),
        ("delete", Some(u)) => u.delete_held(),
        _ => return (StatusCode::BAD_REQUEST, Json(json!({"error": "Unknown action"}))).into_response(),
    };
    Json(json!({"ok": true, "count": count})).into_response()
}

pub async fn serve(port: u16, state: SetupAppState, mut shutdown: watch::Receiver<bool>) {
    let app = Router::new()
        .route("/", get(index_page))
        .route("/api/login", post(api_login))
        .route("/api/logout", post(api_logout))
        .route("/api/state", get(api_state))
        .route("/api/picture", get(api_picture))
        .route("/api/test", post(api_test))
        .route("/api/save", post(api_save))
        .route("/api/restart", post(api_restart))
        .route("/api/password", post(api_password))
        .route("/api/held", post(api_held))
        .with_state(state);

    let host_ip: std::net::IpAddr = std::env::var("SCANNER_SETUP_HOST")
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED));
    let addr = std::net::SocketAddr::new(host_ip, port);
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            tracing::warn!("Setup page could not bind port {port}: {e}");
            return;
        }
    };
    tracing::info!("Setup page listening at http://localhost:{port}");
    let _ = axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = shutdown.changed().await;
        })
        .await;
}
