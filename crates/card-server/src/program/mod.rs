//! The desktop program (`card-server --app`): one computer with a webcam, no separate server.
//! The same binary as the house server, in another launch mode: its data in the person's home
//! folder, listening on this computer only unless an admin turns Network access on, this
//! computer's camera station started beside it, one tray icon, and Quit / Restart from the page.
//! Signing in works exactly as on a server (no automatic sign-in, no loopback bypass).

pub mod station;
pub mod tray;

use crate::db::ServerDb;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::sync::watch;

/// `server_settings` key: whether the desktop program listens on the network (takes effect on
/// the next start).
pub const NETWORK_ACCESS_KEY: &str = "program_network_access";

/// What the program is asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Run,
    Quit,
    Restart,
}

/// The running desktop program, as the page and the tray see it. Only set in `--app` mode: the
/// program routes answer 404 without it.
pub struct Program {
    /// Where everything lives (`~/.mtg-scanner`, or `MTG_SCANNER_HOME`)
    pub home: PathBuf,
    /// The address this program answers on, on this computer
    pub url: String,
    /// Whether it listens on the network now (the saved setting applies from the next start)
    pub on_network: bool,
    /// The station's setup page, when the station is started beside the server
    pub station_setup_url: Option<String>,
    pub station: Arc<Mutex<station::Status>>,
    action: watch::Sender<Action>,
}

impl Program {
    pub fn new(home: PathBuf, url: String, on_network: bool, station_setup_url: Option<String>) -> (Self, watch::Receiver<Action>) {
        let (tx, rx) = watch::channel(Action::Run);
        let program = Self {
            home,
            url,
            on_network,
            station_setup_url,
            station: Arc::new(Mutex::new(station::Status::Off)),
            action: tx,
        };
        (program, rx)
    }

    pub fn request(&self, action: Action) {
        let _ = self.action.send(action);
    }

    pub fn sender(&self) -> watch::Sender<Action> {
        self.action.clone()
    }

    pub fn describe(&self, db: &ServerDb) -> serde_json::Value {
        json!({
            "home": self.home.display().to_string(),
            "url": self.url,
            "on_network": self.on_network,
            "network_url": self.on_network.then(|| lan_ip().map(|ip| self.url.replacen("127.0.0.1", &ip.to_string(), 1))).flatten(),
            "network_access": network_access(db),
            "station": self.station.lock().unwrap().describe(),
            "station_setup_url": self.station_setup_url,
        })
    }
}

/// This computer's address on its network, for a phone to use (a UDP "connect" sends nothing).
pub fn lan_ip() -> Option<std::net::IpAddr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    let ip = s.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
}

/// The desktop program's folder: `MTG_SCANNER_HOME`, else `~/.mtg-scanner`.
pub fn app_home() -> PathBuf {
    if let Some(home) = std::env::var_os("MTG_SCANNER_HOME").filter(|h| !h.is_empty()) {
        return PathBuf::from(home);
    }
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty()).unwrap_or_else(|| ".".into());
    PathBuf::from(home).join(".mtg-scanner")
}

/// Whether an admin turned Network access on (saved; read at start).
pub fn network_access(db: &ServerDb) -> bool {
    db.get_server_setting(NETWORK_ACCESS_KEY)
        .ok()
        .flatten()
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// Open a page in the person's browser (best effort: a desktop without `xdg-open` just doesn't).
pub fn open_url(url: &str) {
    match std::process::Command::new("xdg-open")
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(_) => {}
        Err(e) => tracing::info!("Open {url} in a browser (could not start one: {e})"),
    }
}

/// Ask the program running on `data_dir` to stop, and wait for it. False when none runs or it
/// didn't stop within 20 s.
pub fn quit_running(data_dir: &Path) -> bool {
    let Some((pid, _)) = crate::instance::holder(data_dir) else {
        println!("No Card Scanner runs on {}", data_dir.display());
        return false;
    };
    if !stop_process(pid, std::time::Duration::from_secs(20)) {
        eprintln!("Card Scanner (process {pid}) did not stop in time");
        return false;
    }
    println!("Card Scanner stopped");
    true
}

/// SIGTERM to `pid`, then wait until it is gone (true) or `wait` passes (false).
pub fn stop_process(pid: i32, wait: std::time::Duration) -> bool {
    if pid <= 1 {
        return false;
    }
    unsafe {
        libc::kill(pid, libc::SIGTERM);
    }
    let until = std::time::Instant::now() + wait;
    while std::time::Instant::now() < until {
        if !alive(pid) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    !alive(pid)
}

/// Whether a process runs (a zombie child counts as gone).
pub fn alive(pid: i32) -> bool {
    if pid <= 1 || unsafe { libc::kill(pid, 0) } != 0 {
        return false;
    }
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    // "pid (name) S ...": the state follows the last ')'
    !stat.rsplit_once(')').is_some_and(|(_, rest)| rest.trim_start().starts_with('Z'))
}
