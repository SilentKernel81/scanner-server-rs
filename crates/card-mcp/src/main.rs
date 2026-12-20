use card_mcp::api::ScannerApi;
use card_mcp::{protocol, tools};
use clap::Parser;
use tokio::io::BufReader;

#[derive(Debug, Parser)]
#[command(
    name = "card-mcp",
    version,
    about = "Native Rust MCP stdio server for Card Scanner collections & decks"
)]
struct Cli {
    /// Card Scanner server URL
    #[arg(long, env = "CARD_SCANNER_URL", default_value = "http://127.0.0.1:5000")]
    server: String,

    /// Personal API token created in Sharing & Stations -> AI Assistant (MCP) API Tokens
    #[arg(long, env = "CARD_SCANNER_TOKEN")]
    token: Option<String>,

    /// Enable deck creation/editing tools (create_deck, change_deck, rename_deck). Default: read-only.
    #[arg(long, env = "CARD_SCANNER_DECK_WRITES", default_value_t = false)]
    allow_deck_writes: bool,

    /// Enable import_arena: replace the MTG Arena collection (never the paper one) with
    /// mtga-export's files. Needs a token with edits enabled.
    #[arg(long, env = "CARD_SCANNER_ARENA_IMPORT", default_value_t = false)]
    allow_arena_import: bool,

    /// mtga-export's folder (default: $MTGA_EXPORT_DIR, else ~/Work/mtga/collection)
    #[arg(long)]
    arena_folder: Option<std::path::PathBuf>,

    /// Verify server connectivity & token authentication, print decks, and exit.
    #[arg(long, default_value_t = false)]
    check: bool,
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let api = match ScannerApi::new(&cli.server, cli.token.clone()) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("card-mcp error: {e}");
            std::process::exit(1);
        }
    };

    if cli.check {
        match api.get("/api/auth/status").await {
            Ok(st) => {
                if st.get("authenticated").and_then(|v| v.as_bool()) != Some(true) {
                    eprintln!(
                        "{}: not authenticated — generate a token in Sharing & Stations and pass --token / CARD_SCANNER_TOKEN",
                        api.base_url()
                    );
                    std::process::exit(1);
                }
                let uname = st
                    .get("user")
                    .and_then(|u| u.get("username"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown");
                match tools::list_decks(&api).await {
                    Ok(decks) => {
                        let cur = api.active_currency().await;
                        println!(
                            "{}: authenticated as '{}' · {} deck(s) · prices_in={}",
                            api.base_url(),
                            uname,
                            decks.len(),
                            cur
                        );
                        for d in decks {
                            println!(
                                "  #{} {} ({}, {}) {}% owned",
                                d["id"],
                                d["name"].as_str().unwrap_or("?"),
                                d["format"].as_str().unwrap_or("?"),
                                d["kind"].as_str().unwrap_or("paper"),
                                d["owned_percent"]
                            );
                        }
                    }
                    Err(e) => {
                        eprintln!("card-mcp error: {e}");
                        std::process::exit(1);
                    }
                }
            }
            Err(e) => {
                eprintln!("card-mcp error: {e}");
                std::process::exit(1);
            }
        }
        return;
    }

    let stdin = BufReader::new(tokio::io::stdin());
    let stdout = tokio::io::stdout();
    if let Err(e) = protocol::run_stdio(
        api,
        tools::Access {
            deck_writes: cli.allow_deck_writes,
            arena_import: cli.allow_arena_import,
            arena_folder: cli.arena_folder.clone(),
        },
        stdin,
        stdout,
    ).await {
        eprintln!("card-mcp stdio error: {e}");
        std::process::exit(1);
    }
}
