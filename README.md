# Card Scanner (Rust)

Pure-Rust rewrite of the Card Scanner suite — camera station, PP-OCRv6 OCR engine (CPU + WebGPU), and web server.

## Workspace Layout

| Crate | Purpose | Status |
|---|---|---|
| `crates/card-cv` | Pure-Rust image ops, geometry, and ONNX Runtime loader (CPU + WebGPU plugin EP) | Ready |
| `crates/card-ocr` | Native PP-OCRv6 OCR library & CLI sidecar (`auto` / `webgpu` / `cpu`) | Ready |
| `crates/card-station` | Native Linux USB camera station (V4L2, CornerNet, Wi-Fi feeder, setup web UI, D-Bus tray) | Ready |
| `crates/card-server` | Native Axum + SQLite + Socket.IO/WS server with in-process OCR, multi-user collections, shareable view-only links, personal/shared stations, per-user backups, and Scryfall sync (see [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)) | Ready |

## Build & Test

```bash
cargo test --workspace
cargo build --release --workspace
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
