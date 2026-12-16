use base64::Engine as _;
use card_ocr::{find_bundle, OcrLine, PpOcrEngine};
use clap::Parser;
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(name = "card-ocr", about = "Native Rust PP-OCRv6 sidecar (drop-in replacement for src/ocr/server.mjs)")]
struct Cli {
    /// Execution provider hint (for compatibility with server.mjs CLI: auto / cpu / webgpu)
    #[arg(default_value = "auto")]
    provider: String,

    /// Path to the PP-OCRv6 model bundle directory (containing normalized-config.json)
    #[arg(long)]
    bundle: Option<PathBuf>,

    /// Number of ONNX Runtime intra-op CPU threads (0 = ORT default)
    #[arg(long, default_value_t = 4)]
    threads: usize,

    /// One-shot mode: read a single image file and print JSON lines, then exit
    #[arg(long)]
    image: Option<PathBuf>,
}

#[derive(Debug, Deserialize)]
struct Request {
    id: serde_json::Value,
    image: String,
}

#[derive(Debug, Serialize)]
struct ReadyMsg<'a> {
    ready: bool,
    provider: &'a str,
}

#[derive(Debug, Serialize)]
struct Response {
    id: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    lines: Option<Vec<OcrLine>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

fn send_json<T: Serialize>(stdout: &mut io::BufWriter<io::StdoutLock<'_>>, msg: &T) -> io::Result<()> {
    serde_json::to_writer(&mut *stdout, msg)?;
    stdout.write_all(b"\n")?;
    stdout.flush()
}

fn main() {
    let cli = Cli::parse();

    let Some(bundle) = find_bundle(cli.bundle.as_deref()) else {
        eprintln!("card-ocr: PP-OCRv6 model bundle not found (set --bundle or CARD_OCR_BUNDLE)");
        std::process::exit(1);
    };

    let mut engine = match PpOcrEngine::load(&bundle, cli.threads, &cli.provider) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("card-ocr: failed to load models from {}: {e}", bundle.display());
            std::process::exit(1);
        }
    };

    if let Some(image_path) = cli.image {
        let bytes = match std::fs::read(&image_path) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("card-ocr: cannot read {}: {e}", image_path.display());
                std::process::exit(1);
            }
        };
        match engine.recognize_encoded(&bytes) {
            Ok(lines) => {
                println!("{}", serde_json::to_string_pretty(&lines).unwrap());
            }
            Err(e) => {
                eprintln!("card-ocr: recognition failed: {e}");
                std::process::exit(1);
            }
        }
        return;
    }

    let stdout_raw = io::stdout();
    let mut stdout = io::BufWriter::new(stdout_raw.lock());
    if send_json(&mut stdout, &ReadyMsg { ready: true, provider: &engine.provider }).is_err() {
        return;
    }

    let stdin = io::stdin();
    for line_res in stdin.lock().lines() {
        let Ok(line) = line_res else { break };
        if line.trim().is_empty() {
            continue;
        }
        let req: Request = match serde_json::from_str(&line) {
            Ok(r) => r,
            Err(e) => {
                let _ = send_json(
                    &mut stdout,
                    &Response {
                        id: serde_json::Value::Null,
                        lines: None,
                        error: Some(format!("invalid request JSON: {e}")),
                    },
                );
                continue;
            }
        };
        let bytes = match base64::engine::general_purpose::STANDARD.decode(req.image.trim()) {
            Ok(b) => b,
            Err(e) => {
                if send_json(
                    &mut stdout,
                    &Response {
                        id: req.id,
                        lines: None,
                        error: Some(format!("invalid base64: {e}")),
                    },
                )
                .is_err()
                {
                    break;
                }
                continue;
            }
        };
        let resp = match engine.recognize_encoded(&bytes) {
            Ok(lines) => Response {
                id: req.id,
                lines: Some(lines),
                error: None,
            },
            Err(e) => Response {
                id: req.id,
                lines: None,
                error: Some(e.to_string()),
            },
        };
        if send_json(&mut stdout, &resp).is_err() {
            break;
        }
    }
}
