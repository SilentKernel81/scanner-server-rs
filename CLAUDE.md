# scanner-server-rs

Pure-Rust Card Scanner workspace replacing the legacy Python/Node.js `scanner-server` repository.

## Workspace Crates
- `crates/card-cv`: Shared pure-Rust image processing, perspective warp, polygon geometry, and dynamic ONNX Runtime loader (`libonnxruntime.so.1` + optional `libonnxruntime_providers_webgpu.so` plugin EP).
- `crates/card-ocr`: PP-OCRv6 detection + batched/single CTC recognition exposed as both a Rust library (`card_ocr::PpOcrEngine`) and CLI binary (`card-ocr`).
- `crates/card-station`: Standalone Linux USB camera station (V4L2 mmap, half-res live tracking + full-res MJPEG capture, CornerNet ONNX, Wi-Fi card feeder, Axum setup page, `ksni` Linux system tray, Socket.IO `/station` protocol).
- `crates/card-server`: Native Rust web server reusing the existing SQLite database schemas (`cards_database.db`, `scan_inventory.db`, `arena_inventory.db`, `decks.db`, `others.db`, `pending_captures.db`) and frontend assets in `web/`, with multi-user isolated collections, shareable view-only links, and personal/shared stations (see `docs/ARCHITECTURE.md`).

## Local Models & Runtime
- `models/corner_net.onnx` is tracked in git.
- `models/runtime/` (gitignored) holds local `libonnxruntime.so.1`, `libonnxruntime_providers_webgpu.so`, and `ocr_models/` (`normalized-config.json`, `det/`, `rec/`).
- `models/ocr-bundle/package*.json` pins the exact upstream model/ORT package hashes for reproducible Docker builds without shipping Node.js in final images.

## Rules
- Never touch live user data in `~/.mtg-scanner-station` or remote servers during tests; use temp dirs.
- License is PolyForm Noncommercial 1.0.0 (source-available, never call it "open source").
- Keep `cargo test --workspace` green with zero compiler warnings.
