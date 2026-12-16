use axum::{routing::get, Json, Router};
use clap::Parser;
use serde_json::json;
use std::net::SocketAddr;

#[derive(Parser, Debug)]
#[command(name = "card-server", about = "Native Rust Card Scanner server (in progress)")]
struct Cli {
    /// Listen host
    #[arg(long, env = "SCANNER_HOST", default_value = "127.0.0.1")]
    host: String,

    /// Listen port
    #[arg(long, env = "SCANNER_PORT", default_value_t = 5000)]
    port: u16,
}

async fn health() -> Json<serde_json::Value> {
    let ort_found = card_cv::ort_loader::find_ort_dylib().is_some();
    let ocr_bundle = card_ocr::find_bundle(None).is_some();
    Json(json!({
        "status": "ok",
        "server": "card-server-rs",
        "ort_available": ort_found,
        "ocr_bundle_available": ocr_bundle,
    }))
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
    let app = Router::new().route("/api/health", get(health));

    let addr: SocketAddr = format!("{}:{}", cli.host, cli.port)
        .parse()
        .expect("invalid listen address");
    tracing::info!("card-server listening at http://{addr}");
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("bind TCP listener");
    axum::serve(listener, app).await.expect("serve failed");
}
