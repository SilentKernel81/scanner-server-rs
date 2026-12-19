//! This computer's camera station, run beside the desktop program as a child process: its own
//! camera, ONNX and upload queue as ever (the server never opens a camera), pointed at this
//! server with a shared station token minted at every start (any signed-in person claims it with
//! "Use station"). Restarted when it stops on its own (after 1 s, doubling to a minute; a run of
//! a minute resets that), stopped with the server, and gone with it even when the server dies
//! hard (`PR_SET_PDEATHSIG`).

use crate::db::ServerDb;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;

/// The label of the station token the program mints (the previous one is revoked at each start)
pub const TOKEN_LABEL: &str = "This computer's camera (desktop program)";
const LONGEST_WAIT: Duration = Duration::from_secs(60);
const STOP_WAIT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub enum Status {
    /// Not started (`--no-station`)
    Off,
    /// No `card-station` beside this program
    Missing(String),
    Running { pid: u32, since: Instant, starts: u32 },
    /// It stopped; started again at `until`
    Waiting { until: Instant, exit: String, starts: u32 },
    Stopped,
}

impl Status {
    pub fn describe(&self) -> serde_json::Value {
        match self {
            Status::Off => json!({"state": "off", "text": "Not started (--no-station)"}),
            Status::Missing(path) => json!({"state": "missing", "text": format!("card-station not found ({path})")}),
            Status::Running { pid, since, starts } => json!({
                "state": "running", "pid": pid, "starts": starts,
                "text": format!("Running for {}", ago(since.elapsed())),
            }),
            Status::Waiting { until, exit, starts } => json!({
                "state": "waiting", "starts": starts, "exit": exit,
                "text": format!("Stopped ({exit}); starting again in {} s", until.saturating_duration_since(Instant::now()).as_secs().max(1)),
            }),
            Status::Stopped => json!({"state": "stopped", "text": "Stopped"}),
        }
    }

    /// One line for the tray
    pub fn short(&self) -> String {
        match self {
            Status::Off => "Camera station: off".into(),
            Status::Missing(_) => "Camera station: not found".into(),
            Status::Running { .. } => "Camera station: running".into(),
            Status::Waiting { .. } => "Camera station: restarting".into(),
            Status::Stopped => "Camera station: stopped".into(),
        }
    }
}

fn ago(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 {
        format!("{s} s")
    } else if s < 3600 {
        format!("{} min", s / 60)
    } else {
        format!("{} h {} min", s / 3600, s / 60 % 60)
    }
}

/// `card-station` beside this program (`CARD_STATION_BIN` overrides, for tests).
pub fn find_binary() -> Result<PathBuf, String> {
    if let Some(p) = std::env::var_os("CARD_STATION_BIN").filter(|p| !p.is_empty()) {
        return Ok(PathBuf::from(p));
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let p = exe.with_file_name("card-station");
    if p.is_file() {
        Ok(p)
    } else {
        Err(p.display().to_string())
    }
}

/// A new shared station token for this computer's station (the raw value, never stored).
pub fn mint_token(db: &ServerDb) -> Result<String, crate::db::DbError> {
    let raw = crate::auth::generate_token();
    db.replace_station_token_labelled(&crate::auth::hash_token(&raw), TOKEN_LABEL)?;
    Ok(raw)
}

pub struct Launch {
    pub binary: PathBuf,
    /// The program's home: the station keeps its settings and log in `<home>/data` beside the
    /// server's (a support file then holds its log) and its waiting captures in
    /// `<home>/station_captures`
    pub home: PathBuf,
    pub server_url: String,
    pub token: String,
    pub setup_port: u16,
    /// Where its setup page listens: this computer only, unless the program is on the network
    pub setup_host: String,
}

pub struct Supervisor {
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

impl Supervisor {
    pub fn start(launch: Launch, status: Arc<Mutex<Status>>) -> Self {
        let (stop, stop_rx) = watch::channel(false);
        stop_leftover(&launch.home.join("data"));
        let task = tokio::spawn(run(launch, status, stop_rx));
        Self { stop, task }
    }

    /// Stop the station and wait for it.
    pub async fn stop(self) {
        let _ = self.stop.send(true);
        let _ = tokio::time::timeout(STOP_WAIT + Duration::from_secs(2), self.task).await;
    }
}

/// A station left on this folder by a program that died hard (it would hold the camera and its
/// lock): stopped first.
fn stop_leftover(data_dir: &Path) {
    let Ok(text) = std::fs::read_to_string(data_dir.join("station.lock")) else { return };
    let Ok(pid) = text.trim().parse::<i32>() else { return };
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
    if super::alive(pid) && comm.trim().starts_with("card-station") {
        tracing::warn!("A camera station from an earlier run is still running (process {pid}): stopping it");
        super::stop_process(pid, STOP_WAIT);
    }
}

async fn run(launch: Launch, status: Arc<Mutex<Status>>, mut stop: watch::Receiver<bool>) {
    let mut wait = Duration::from_secs(1);
    let mut starts = 0u32;
    loop {
        if *stop.borrow() {
            break;
        }
        let mut cmd = tokio::process::Command::new(&launch.binary);
        cmd.args(["--server", &launch.server_url, "--no-tray", "--no-browser", "--setup-port", &launch.setup_port.to_string()])
            .env("MTG_SCANNER_HOME", &launch.home)
            .env("SCANNER_STATION_TOKEN", &launch.token)
            .env("SCANNER_SETUP_HOST", &launch.setup_host)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::inherit())
            .kill_on_drop(true);
        unsafe {
            cmd.pre_exec(|| {
                // Gone with the server, however the server ends
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("Could not start the camera station {}: {e}", launch.binary.display());
                *status.lock().unwrap() = Status::Missing(launch.binary.display().to_string());
                return;
            }
        };
        starts += 1;
        let started = Instant::now();
        let pid = child.id().unwrap_or(0);
        tracing::info!("Camera station started (process {pid})");
        *status.lock().unwrap() = Status::Running { pid, since: started, starts };
        tokio::select! {
            exit = child.wait() => {
                let exit = match exit {
                    Ok(s) => s.to_string(),
                    Err(e) => e.to_string(),
                };
                if started.elapsed() >= LONGEST_WAIT {
                    wait = Duration::from_secs(1);
                }
                tracing::warn!("The camera station stopped ({exit}); starting it again in {} s", wait.as_secs());
                *status.lock().unwrap() = Status::Waiting { until: Instant::now() + wait, exit, starts };
                tokio::select! {
                    _ = tokio::time::sleep(wait) => {}
                    _ = stop.changed() => break,
                }
                wait = (wait * 2).min(LONGEST_WAIT);
            }
            _ = stop.changed() => {
                if let Some(pid) = child.id() {
                    unsafe { libc::kill(pid as i32, libc::SIGTERM); }
                }
                if tokio::time::timeout(STOP_WAIT, child.wait()).await.is_err() {
                    tracing::warn!("The camera station did not stop in {} s: killed", STOP_WAIT.as_secs());
                    let _ = child.kill().await;
                }
                break;
            }
        }
    }
    *status.lock().unwrap() = Status::Stopped;
    tracing::info!("Camera station stopped");
}
