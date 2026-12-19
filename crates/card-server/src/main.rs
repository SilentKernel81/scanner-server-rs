use card_server::build_router;
use card_server::program::{self, station, Action};
use card_server::state::AppState;
use clap::{Parser, Subcommand};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How long a stop waits for open connections (a page's event stream never ends by itself);
/// then it waits for a write or restore under way to finish (the write gate), at most
/// `WRITES_DEADLINE`, before it stops
const SHUTDOWN_DEADLINE: Duration = Duration::from_secs(5);
const WRITES_DEADLINE: Duration = Duration::from_secs(600);

#[derive(Parser, Debug)]
#[command(name = "card-server", about = "Native Rust multi-user Card Scanner server")]
struct Cli {
    /// Listen host [default: 127.0.0.1; with --app, 0.0.0.0 once Network access is on]
    #[arg(long, env = "SCANNER_HOST")]
    host: Option<String>,

    /// Listen port [default: 5000; with --app, the first free of 5000-5010]
    #[arg(long, env = "SCANNER_PORT")]
    port: Option<u16>,

    /// Data directory (contains server.db, cards_database.db, users/) [default: data; with
    /// --app, ~/.mtg-scanner/data or $MTG_SCANNER_HOME/data]
    #[arg(long, env = "SCANNER_DATA_DIR", global = true)]
    data_dir: Option<PathBuf>,

    /// The desktop program: data in your home folder, this computer's camera station started
    /// beside it, a tray icon, the browser opened
    #[arg(long)]
    app: bool,

    /// With --app: don't open the browser
    #[arg(long)]
    no_browser: bool,

    /// With --app: don't start this computer's camera station
    #[arg(long)]
    no_station: bool,

    /// With --app: no tray icon
    #[arg(long)]
    no_tray: bool,

    /// With --app: the camera station's setup page port (0 = none)
    #[arg(long, default_value_t = 8080)]
    station_setup_port: u16,

    /// Stop the server running on this data directory, then exit
    #[arg(long)]
    quit: bool,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Fill an empty data directory from a server backup (Admin > Storage & Backups >
    /// Download server backup), then exit. Start the server on it afterwards.
    RestoreServerBackup {
        /// The backup zip
        zip: PathBuf,
    },
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let home = cli.app.then(program::app_home);
    let data_dir = cli
        .data_dir
        .clone()
        .unwrap_or_else(|| home.as_ref().map(|h| h.join("data")).unwrap_or_else(|| PathBuf::from("data")));
    if let Some(Command::RestoreServerBackup { zip }) = &cli.command {
        card_log::init_stdout();
        match card_server::server_backup::restore(zip, &data_dir) {
            Ok(done) => {
                println!(
                    "Restored the backup of {} into {}: {} user(s), {} photo(s), picture index: {}",
                    done.info.created_at,
                    data_dir.display(),
                    done.users,
                    done.photos,
                    done.index
                        .as_ref()
                        .map(|i| format!("{} printings", i.count))
                        .unwrap_or_else(|| "none in the backup".into()),
                );
                println!("The card catalog is not part of a backup: download it from Admin once the server runs.");
                return;
            }
            Err(e) => {
                eprintln!("Restore failed: {e}");
                std::process::exit(1);
            }
        }
    }
    if cli.quit {
        program::quit_running(&data_dir);
        return;
    }
    // One server per data folder, taken before anything in it is opened
    let mut instance = match card_server::instance::lock_data_dir(&data_dir) {
        Ok(lock) => lock,
        Err(e) => {
            // The desktop program started again: show the one that runs
            if cli.app {
                if let Some((_, Some(url))) = card_server::instance::holder(&data_dir) {
                    println!("Card Scanner is already running: {url}");
                    if !cli.no_browser {
                        program::open_url(&url);
                    }
                    return;
                }
            }
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    // Logs in the data folder from here on (only the server that holds the folder writes them)
    let logs = data_dir.join("logs");
    card_log::init(
        &logs,
        "server",
        &[
            ("app.log", tracing::level_filters::LevelFilter::INFO),
            ("errors.log", tracing::level_filters::LevelFilter::WARN),
        ],
    );
    let state = AppState::open(&data_dir).expect("open server database");

    let on_network_setting = cli.app && program::network_access(&state.db);
    let host = cli
        .host
        .clone()
        .unwrap_or_else(|| if on_network_setting { "0.0.0.0".into() } else { "127.0.0.1".into() });
    let ports: Vec<u16> = match cli.port {
        Some(p) => vec![p],
        None if cli.app => (5000..=5010).collect(),
        None => vec![5000],
    };
    let mut listener = None;
    let mut last_error = String::new();
    for port in ports {
        let addr: SocketAddr = match format!("{host}:{port}").parse() {
            Ok(a) => a,
            Err(e) => {
                eprintln!("Invalid listen address {host}:{port}: {e}");
                std::process::exit(1);
            }
        };
        match tokio::net::TcpListener::bind(addr).await {
            Ok(l) => {
                listener = Some(l);
                break;
            }
            Err(e) => last_error = format!("{addr}: {e}"),
        }
    }
    let Some(listener) = listener else {
        tracing::error!("Could not listen on {last_error}");
        eprintln!("Could not listen on {last_error}");
        std::process::exit(1);
    };
    let bound = listener.local_addr().expect("bound address");
    let url = format!("http://127.0.0.1:{}", bound.port());
    instance.record_url(&url);
    let on_network = !bound.ip().is_loopback();

    let worker = card_server::pending::spawn_pending_worker(state.clone());

    // The desktop program around the server
    let mut action_rx = None;
    let mut supervisor = None;
    let mut tray = None;
    if let Some(home) = home.clone() {
        let station_setup_url = (!cli.no_station && cli.station_setup_port > 0)
            .then(|| format!("http://127.0.0.1:{}", cli.station_setup_port));
        let (p, rx) = program::Program::new(home.clone(), url.clone(), on_network, station_setup_url);
        let _ = state.program.set(p);
        action_rx = Some(rx);
        let p = state.program.get().expect("program set");
        if !cli.no_station {
            match station::find_binary() {
                Ok(binary) => match station::mint_token(&state.db) {
                    Ok(token) => {
                        supervisor = Some(station::Supervisor::start(
                            station::Launch {
                                binary,
                                home: home.clone(),
                                server_url: url.clone(),
                                token,
                                setup_port: cli.station_setup_port,
                                setup_host: if on_network { "0.0.0.0".into() } else { "127.0.0.1".into() },
                            },
                            p.station.clone(),
                        ))
                    }
                    Err(e) => tracing::warn!("No station token for this computer's camera: {e}"),
                },
                Err(path) => {
                    tracing::warn!("No camera station beside this program ({path}): scanning needs one");
                    *p.station.lock().unwrap() = station::Status::Missing(path);
                }
            }
        }
        if !cli.no_tray {
            tray = program::tray::start(p).await;
        }
        if !cli.no_browser {
            program::open_url(&url);
        }
    }

    let gate = state.maintenance.clone();
    let app = build_router(state);
    tracing::info!(
        "card-server listening at http://{bound} (data_dir={}){}",
        data_dir.display(),
        if cli.app { if on_network { ", desktop program, on the network" } else { ", desktop program, this computer only" } } else { "" }
    );

    // Stopped by a signal, or by Quit / Restart (tray or page)
    let asked = Arc::new(Mutex::new(Action::Quit));
    let (stopping_tx, mut stopping_rx) = tokio::sync::watch::channel(false);
    let shutdown = {
        let asked = asked.clone();
        async move {
            let action = match action_rx {
                Some(mut rx) => tokio::select! {
                    _ = shutdown_signal() => Action::Quit,
                    a = async move {
                        loop {
                            if rx.changed().await.is_err() {
                                std::future::pending::<()>().await;
                            }
                            let a = *rx.borrow();
                            if a != Action::Run {
                                break a;
                            }
                        }
                    } => a,
                },
                None => {
                    shutdown_signal().await;
                    Action::Quit
                }
            };
            tracing::info!("{}", if action == Action::Restart { "Restarting" } else { "Stopping" });
            *asked.lock().unwrap() = action;
            let _ = stopping_tx.send(true);
        }
    };
    // The peer's address: a station's setup page is on the machine it connects from
    let serve = axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>())
        .with_graceful_shutdown(shutdown);
    tokio::select! {
        res = std::future::IntoFuture::into_future(serve) => res.expect("serve failed"),
        _quiet = async {
            let _ = stopping_rx.wait_for(|s| *s).await;
            tokio::time::sleep(SHUTDOWN_DEADLINE).await;
            // Never in the middle of a change: a write or a restore under way finishes first
            // (a request still waiting for the gate is dropped before it writes anything)
            tokio::time::timeout(WRITES_DEADLINE, gate.write_owned()).await
        } => tracing::info!("Connections still open after {} s: stopping anyway", SHUTDOWN_DEADLINE.as_secs()),
    }
    worker.abort();
    if let Some(s) = supervisor {
        s.stop().await;
    }
    if let Some(t) = tray {
        t.shutdown().await;
    }
    let action = *asked.lock().unwrap();
    if action == Action::Restart {
        drop(instance);
        restart_in_place();
    }
    tracing::info!("card-server stopped cleanly");
}

/// Run this program again in this process (same pid: an AppImage stays mounted), with the same
/// options and no new browser tab (the page open reconnects by itself).
fn restart_in_place() -> ! {
    use std::os::unix::process::CommandExt;
    let mut args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if !args.iter().any(|a| a == "--no-browser") {
        args.push("--no-browser".into());
    }
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from(std::env::args_os().next().unwrap_or_default()));
    tracing::info!("Starting again: {}", exe.display());
    let err = std::process::Command::new(&exe).args(&args).exec();
    tracing::error!("Could not start again ({}): {err}", exe.display());
    std::process::exit(1);
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    let which = tokio::select! {
        _ = ctrl_c => "Ctrl+C (SIGINT)",
        _ = terminate => "SIGTERM",
    };
    tracing::info!("shutdown signal received: {which}");
}
