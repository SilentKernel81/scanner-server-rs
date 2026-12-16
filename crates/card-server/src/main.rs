use card_server::state::AppState;
use card_server::build_router;
use clap::Parser;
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
    #[arg(long, env = "SCANNER_DATA_DIR", default_value = "data")]
    data_dir: PathBuf,
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();
    let state = AppState::open(&cli.data_dir).expect("open server database");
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
    axum::serve(listener, app).await.expect("serve failed");
}
