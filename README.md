# Card Scanner (Rust)

Pure-Rust rewrite of the Card Scanner suite — camera station, PP-OCRv6 OCR engine (CPU + WebGPU), and web server.

## Workspace Layout

| Crate | Purpose | Status |
|---|---|---|
| `crates/card-cv` | Pure-Rust image ops, geometry, and ONNX Runtime loader (CPU + WebGPU plugin EP) | Ready |
| `crates/card-ocr` | Native PP-OCRv6 OCR library & CLI sidecar (`auto` / `webgpu` / `cpu`) | Ready |
| `crates/card-station` | Native Linux USB camera station (V4L2, CornerNet, Wi-Fi feeder, setup web UI, D-Bus tray) | Ready |
| `crates/card-server` | Native Axum + SQLite + Socket.IO/WS server with in-process OCR, multi-user collections, shareable view-only links, personal/shared stations, per-user backups, and Scryfall sync (see [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)) | Ready |
| `crates/card-mcp` | MCP server for AI assistants (decks and collections, through an API token) | Ready |
| `crates/card-log` | Log files, crash log and build stamp shared by the server and the station | Ready |

## Documentation

- [docs/FEATURES.md](docs/FEATURES.md): what it does, and how each part was checked
- [docs/INSTALL.md](docs/INSTALL.md): the server, stations, updating, backups, troubleshooting
- [docs/TEST_CASES.md](docs/TEST_CASES.md): what to check, and what each check stands on
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): data layout, accounts, sharing, stations
- [docs/PORTING_PLAN.md](docs/PORTING_PLAN.md) and [docs/PORTING_GAPS.md](docs/PORTING_GAPS.md): the port from the Python server

## Build & Test

```bash
OCR_PROVIDER=cpu cargo test --workspace -- --test-threads=1
cargo build --release --workspace
scripts/fetch-ocr-runtime.sh     # models/runtime/ for a native run (needs npm while it runs)
```

### Build the desktop program AppImage (server + station, ~52 MB)

```bash
./scripts/build-appimage.sh
```

### Build the Camera Station AppImage (~15 MB)

```bash
./scripts/build-station-appimage.sh
```

### Docker

```bash
docker build -f deploy/Dockerfile --target client -t mtg-scanner-station-rs .
docker build -f deploy/Dockerfile --target server -t mtg-scanner-server-rs .
```

## License

Source-available under the **PolyForm Noncommercial License 1.0.0** (see [LICENSE](LICENSE)).
