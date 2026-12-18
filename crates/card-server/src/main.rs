use card_server::state::AppState;
use card_server::build_router;
use clap::{Parser, Subcommand};
use std::net::SocketAddr;
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(name = "card-server", about = "Native Rust multi-user Card Scanner server")]
struct Cli {
    /// Listen host
    #[arg(long, env = "SCANNER_HOST", default_value = "127.0.0.1")]
    host: String,

    /// Listen port
    #[arg(long, env = "SCANNER_PORT", default_value_t = 5000)]
    port: u16,

    /// Data directory (contains server.db, cards_database.db, users/)
    #[arg(long, env = "SCANNER_DATA_DIR", default_value = "data", global = true)]
    data_dir: PathBuf,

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
    if let Some(Command::RestoreServerBackup { zip }) = &cli.command {
        card_log::init_stdout();
        match card_server::server_backup::restore(zip, &cli.data_dir) {
            Ok(done) => {
                println!(
                    "Restored the backup of {} into {}: {} user(s), {} photo(s), picture index: {}",
                    done.info.created_at,
                    cli.data_dir.display(),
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
    // One server per data folder, taken before anything in it is opened
    let _instance = match card_server::instance::lock_data_dir(&cli.data_dir) {
        Ok(lock) => lock,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    // Logs in the data folder from here on (only the server that holds the folder writes them)
    let logs = cli.data_dir.join("logs");
    card_log::init(
        &logs,
        "server",
        &[
            ("app.log", tracing::level_filters::LevelFilter::INFO),
            ("errors.log", tracing::level_filters::LevelFilter::WARN),
        ],
    );
    let state = AppState::open(&cli.data_dir).expect("open server database");
    let worker = card_server::pending::spawn_pending_worker(state.clone());
    let app = build_router(state);

    let addr: SocketAddr = format!("{}:{}", cli.host, cli.port)
        .parse()
        .expect("invalid listen address");
    tracing::info!(
        "card-server listening at http://{addr} (data_dir={})",
        cli.data_dir.display()
    );
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("bind TCP listener");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .expect("serve failed");
    worker.abort();
    tracing::info!("card-server stopped cleanly");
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

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    tracing::info!("shutdown signal received");
}
