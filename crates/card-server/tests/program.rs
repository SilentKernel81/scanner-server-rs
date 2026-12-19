//! Phase 12: the desktop program (`card-server --app`), run as the real binary on a temporary
//! home folder (never `~/.mtg-scanner`), with no browser and no tray:
//! - it listens on this computer only, asks for a login like a server, a second start leaves
//!   the running one alone, `--quit` stops it;
//! - its routes (Quit, Restart, Network access) exist only in that mode;
//! - this computer's station (a stand-in script) gets the server's address, the program's home
//!   and a shared station token, is started again when it stops, and stops with the program.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use tower::ServiceExt;

const BIN: &str = env!("CARGO_BIN_EXE_card-server");

fn temp_home(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("card-program-{name}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn app(home: &Path, extra: &[&str], env: &[(&str, &Path)]) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.args(["--app", "--no-browser", "--no-tray", "--port", "0"])
        .args(extra)
        .env("MTG_SCANNER_HOME", home)
        .env("OCR_PROVIDER", "cpu")
        .env_remove("SCANNER_HOST")
        .env_remove("SCANNER_PORT")
        .env_remove("SCANNER_DATA_DIR")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd
}

/// The address the program recorded in its lock, once it listens.
fn wait_url(home: &Path, child: &mut Child) -> String {
    let until = Instant::now() + Duration::from_secs(60);
    while Instant::now() < until {
        if let Some((_, Some(url))) = card_server::instance::holder(&home.join("data")) {
            return url;
        }
        assert!(child.try_wait().unwrap().is_none(), "the program stopped before listening");
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("the program never listened");
}

fn wait_exit(child: &mut Child, within: Duration) -> std::process::ExitStatus {
    let until = Instant::now() + within;
    while Instant::now() < until {
        if let Some(st) = child.try_wait().unwrap() {
            return st;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = child.kill();
    panic!("the program did not stop within {within:?}");
}

/// Signs up the first admin; returns a client holding the session.
async fn admin_client(url: &str) -> reqwest::Client {
    let res = reqwest::Client::new()
        .post(format!("{url}/api/auth/bootstrap"))
        .json(&json!({"username": "admin", "password": "secretpassword123"}))
        .send()
        .await
        .unwrap();
    assert!(res.status().is_success());
    let cookie = res.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string();
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(reqwest::header::COOKIE, cookie.parse().unwrap());
    reqwest::Client::builder().default_headers(headers).build().unwrap()
}

/// This machine's address on its network, if it has one (a UDP "connect" sends nothing).
fn lan_ip() -> Option<std::net::IpAddr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    let ip = s.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
}

#[tokio::test]
async fn the_desktop_program_is_for_this_computer_asks_for_a_login_and_quits() {
    let home = temp_home("app");
    let mut first = app(&home, &["--no-station"], &[]).spawn().unwrap();
    let url = wait_url(&home, &mut first);
    assert!(url.starts_with("http://127.0.0.1:"), "{url}");
    let port: u16 = url.rsplit(':').next().unwrap().parse().unwrap();
    // This computer only: not on the machine's network address
    if let Some(ip) = lan_ip() {
        assert!(std::net::TcpStream::connect_timeout(&(ip, port).into(), Duration::from_secs(2)).is_err(), "reachable on {ip}");
    }
    // Its data in the home folder given
    assert!(home.join("data/server.db").is_file());

    // A login as on a server: nothing without one, the first visit creates the admin
    let anon = reqwest::Client::new();
    let st: Value = anon.get(format!("{url}/api/auth/status")).send().await.unwrap().json().await.unwrap();
    assert_eq!(st["needs_bootstrap"], true);
    assert_eq!(anon.get(format!("{url}/api/collection")).send().await.unwrap().status(), StatusCode::UNAUTHORIZED);
    assert_eq!(anon.get(format!("{url}/api/program")).send().await.unwrap().status(), StatusCode::UNAUTHORIZED);

    // A second start shows the running one and leaves
    let mut second = app(&home, &["--no-station"], &[]).spawn().unwrap();
    assert!(wait_exit(&mut second, Duration::from_secs(20)).success());
    assert!(first.try_wait().unwrap().is_none(), "the first one still runs");

    // Admin > Program
    let admin = admin_client(&url).await;
    let v: Value = admin.get(format!("{url}/api/program")).send().await.unwrap().json().await.unwrap();
    assert_eq!(v["program"]["home"], home.display().to_string(), "{v}");
    assert_eq!((v["program"]["on_network"].as_bool(), v["program"]["network_access"].as_bool()), (Some(false), Some(false)), "{v}");
    assert_eq!(v["program"]["station"]["state"], "off", "{v}");
    let v: Value = admin
        .post(format!("{url}/api/program/network-access"))
        .json(&json!({"enabled": true}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!((v["restart_needed"].as_bool(), v["program"]["network_access"].as_bool()), (Some(true), Some(true)), "{v}");
    // ... saved, and it still listens on this computer only until the next start
    let v: Value = admin.get(format!("{url}/api/program")).send().await.unwrap().json().await.unwrap();
    assert_eq!(v["program"]["on_network"], false);

    // Restart from the page: the same process starts again, now with Network access on
    let pid = first.id() as i32;
    let res = admin.post(format!("{url}/api/program/restart")).send().await.unwrap();
    assert!(res.status().is_success());
    let until = Instant::now() + Duration::from_secs(30);
    let url = loop {
        if let Some((p, Some(u))) = card_server::instance::holder(&home.join("data")) {
            if u != url {
                assert_eq!(p, pid, "started again in the same process");
                break u;
            }
        }
        assert!(first.try_wait().unwrap().is_none(), "it stopped instead of starting again");
        assert!(Instant::now() < until, "it did not start again");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let port: u16 = url.rsplit(':').next().unwrap().parse().unwrap();
    let v: Value = admin.get(format!("{url}/api/program")).send().await.unwrap().json().await.unwrap();
    assert_eq!(v["program"]["on_network"], true, "{v}");
    if let Some(ip) = lan_ip() {
        assert_eq!(v["program"]["network_url"], format!("http://{ip}:{port}"), "{v}");
    }

    // A page left open (its live socket and its event stream, a response that never ends)
    // doesn't keep it from stopping
    let mut events = admin.get(format!("{url}/api/events")).send().await.unwrap();
    assert!(events.status().is_success());
    let _ = tokio::time::timeout(Duration::from_millis(500), events.chunk()).await;
    let (_open_socket, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/socket.io/?EIO=4&transport=websocket")).await.expect("a live socket open");
    let mut keep_alive = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    tokio::io::AsyncWriteExt::write_all(&mut keep_alive, format!("GET /api/auth/status HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes()).await.unwrap();
    let started = Instant::now();
    let quit = Command::new(BIN).args(["--app", "--quit"]).env("MTG_SCANNER_HOME", &home).env_remove("SCANNER_DATA_DIR").output().unwrap();
    assert!(quit.status.success());
    assert!(wait_exit(&mut first, Duration::from_secs(20)).success());
    assert!(started.elapsed() < Duration::from_secs(15), "{:?}", started.elapsed());
    assert!(card_server::instance::holder(&home.join("data")).is_none());
    let _ = std::fs::remove_dir_all(&home);
}

#[tokio::test]
async fn the_program_routes_are_not_on_a_server() {
    let home = temp_home("server");
    let state = card_server::state::AppState::open(&home).unwrap();
    let app = card_server::build_router(state);
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/auth/bootstrap")
                .header("content-type", "application/json")
                .body(Body::from(json!({"username": "admin", "password": "secretpassword123"}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(res.status().is_success());
    let cookie = res.headers().get("set-cookie").unwrap().to_str().unwrap().split(';').next().unwrap().to_string();
    for (method, uri) in [
        (Method::GET, "/api/program"),
        (Method::POST, "/api/program/quit"),
        (Method::POST, "/api/program/restart"),
        (Method::POST, "/api/program/network-access"),
    ] {
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method.clone())
                    .uri(uri)
                    .header("cookie", &cookie)
                    .header("content-type", "application/json")
                    .body(Body::from(json!({"enabled": true}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{method} {uri}");
    }
    let _ = std::fs::remove_dir_all(&home);
}

/// The stand-in station: notes each start (pid, home, token, options), stops on SIGTERM.
const STUB: &str = r#"#!/bin/sh
echo "start $$ $MTG_SCANNER_HOME $SCANNER_STATION_TOKEN $SCANNER_SETUP_HOST $*" >> "$STUB_LOG"
trap 'echo "term $$" >> "$STUB_LOG"; exit 0' TERM
while true; do sleep 0.1; done
"#;

fn starts(log: &Path) -> Vec<Vec<String>> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter(|l| l.starts_with("start "))
        .map(|l| l.split(' ').map(str::to_string).collect())
        .collect()
}

fn wait_for(what: &str, within: Duration, mut ok: impl FnMut() -> bool) {
    let until = Instant::now() + within;
    while Instant::now() < until {
        if ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("{what}: not within {within:?}");
}

#[tokio::test]
async fn this_computers_station_runs_beside_the_program() {
    use std::os::unix::fs::PermissionsExt;
    let home = temp_home("station");
    let tools = temp_home("station-stub");
    let stub = tools.join("card-station");
    std::fs::write(&stub, STUB).unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    let log = tools.join("starts.log");

    let mut program = app(&home, &["--station-setup-port", "0"], &[("CARD_STATION_BIN", &stub), ("STUB_LOG", &log)]).spawn().unwrap();
    let url = wait_url(&home, &mut program);
    wait_for("the station started", Duration::from_secs(20), || !starts(&log).is_empty());
    let first = starts(&log).remove(0);
    // start <pid> <home> <token> <setup host> --server <url> --no-tray --no-browser --setup-port 0
    assert_eq!(first[2], home.display().to_string(), "its data beside the program's: {first:?}");
    assert_eq!(first[4], "127.0.0.1", "its setup page on this computer only, as the program");
    assert_eq!(first[5..], ["--server", url.as_str(), "--no-tray", "--no-browser", "--setup-port", "0"].map(String::from), "{first:?}");
    // The token is a shared station token of this server (only its hash is kept)
    let token = &first[3];
    let db = rusqlite::Connection::open_with_flags(home.join("data/server.db"), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let (owner, label): (Option<String>, String) = db
        .query_row(
            "SELECT owner_user_id, label FROM station_tokens WHERE token_hash = ?1 AND revoked_at IS NULL",
            [card_server::auth::hash_token(token)],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((owner, label.as_str()), (None, card_server::program::station::TOKEN_LABEL));
    // ... and not on the process list
    let cmdline = std::fs::read(format!("/proc/{}/cmdline", first[1])).unwrap_or_default();
    assert!(!String::from_utf8_lossy(&cmdline).contains(token.as_str()));

    // It stops on its own: started again
    let pid1: i32 = first[1].parse().unwrap();
    unsafe {
        libc::kill(pid1, libc::SIGKILL);
    }
    wait_for("the station started again", Duration::from_secs(15), || starts(&log).len() >= 2);
    let admin = admin_client(&url).await;
    let v: Value = admin.get(format!("{url}/api/program")).send().await.unwrap().json().await.unwrap();
    assert_eq!((v["program"]["station"]["state"].as_str(), v["program"]["station"]["starts"].as_u64()), (Some("running"), Some(2)), "{v}");

    // Quit from the page: the program stops, and the station with it
    let pid2: i32 = starts(&log)[1][1].parse().unwrap();
    let res = admin.post(format!("{url}/api/program/quit")).send().await.unwrap();
    assert!(res.status().is_success());
    assert!(wait_exit(&mut program, Duration::from_secs(20)).success());
    assert!(!card_server::program::alive(pid2), "the station outlived the program");
    assert!(std::fs::read_to_string(&log).unwrap().contains(&format!("term {pid2}")), "stopped, not killed");

    // A program that dies hard takes its station with it
    let mut program = app(&home, &["--station-setup-port", "0"], &[("CARD_STATION_BIN", &stub), ("STUB_LOG", &log)]).spawn().unwrap();
    wait_url(&home, &mut program);
    wait_for("the station started", Duration::from_secs(20), || starts(&log).len() >= 3);
    let third = starts(&log)[2].clone();
    assert_ne!(&third[3], token, "a new token at each start");
    let pid3: i32 = third[1].parse().unwrap();
    program.kill().unwrap();
    let _ = program.wait();
    wait_for("the station gone with the program", Duration::from_secs(10), || !card_server::program::alive(pid3));
    // The previous token is gone (no rows pile up)
    let rows: i64 = db
        .query_row("SELECT COUNT(*) FROM station_tokens WHERE label = ?1", [card_server::program::station::TOKEN_LABEL], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 1);
    let _ = std::fs::remove_dir_all(&home);
    let _ = std::fs::remove_dir_all(&tools);
}
