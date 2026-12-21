# Card Scanner (Rust) — Architecture & Multi-User Server Plan

This document defines the architecture for `crates/card-server` in `scanner-server-rs`: a pure-Rust web server with multi-user isolated collections, shareable view-only links, personal + shared camera stations, and in-process PP-OCRv6 (CPU + WebGPU).

---

## 1. Workspace Crates

| Crate | Role | Status |
|---|---|---|
| `crates/card-cv` | Pure-Rust image ops, geometry, dynamic ONNX Runtime loader (`libonnxruntime.so.1` + optional `libonnxruntime_providers_webgpu.so` plugin EP) | Ready |
| `crates/card-ocr` | PP-OCRv6 detection + adaptive batched recognition (`card_ocr::PpOcrEngine` library + `card-ocr` CLI) | Ready |
| `crates/card-station` | Standalone Linux USB camera station (V4L2 mmap, CornerNet, Wi-Fi feeder, Axum setup UI, D-Bus tray, Socket.IO `/station` client) | Ready |
| `crates/card-server` | Axum + SQLite (`rusqlite`) web server, multi-user auth/sharing, station hub, in-process OCR & visual matching | Ready |
| `crates/card-mcp` | MCP server (stdio) for AI assistants: decks and collections through the server's API with an API token | Ready |
| `crates/card-log` | Log files for the server and the station (size-capped, rotated), the crash log, the build stamp | Ready |

---

## 2. Data Layout (Shared Reference + Per-User Isolation)

```text
data/
├── server.db                  # Accounts, sessions, share links, station tokens, stations, settings,
│                              # API tokens, the capture registry and the capture queue
├── server.lock                # One server per data folder (its pid, then the address it answers on)
├── cards_database.db          # Shared Scryfall card catalog + prices (117k+ printings)
├── image_index/               # Shared picture index (fingerprints, backs, set-symbol shields)
├── image_index_backup.zip     # The index an import replaced
├── shop_prices.db             # Card Kingdom / Mana Pool prices from MTGJSON
├── web_cache.db               # EDHREC / Archidekt / Moxfield / MTGJSON answers (disposable)
├── logs/                      # app.log, errors.log, crash-server.log, reading.jsonl
└── users/
    └── <user_id>/
        ├── collection.db      # Collection, scanned cards, review queue, decks, trades, batches
        ├── arena_inventory.db # MTG Arena collection
        ├── others.db          # Other people's collections, the buy list
        ├── captures/          # The photo of each capture (about 1000 px)
        ├── captures_full/     # Large copies (none written today)
        ├── review/            # Captures waiting in review
        └── backups/           # One folder per backup (collection.db, arena_inventory.db, others.db, photo links, info.json)
```

### Why SQLite-per-user?
- **Zero migration:** The old single-user server's databases and photos found in the data folder are adopted into `data/users/<first_admin_id>/` on first bootstrap.
- **Structural isolation:** Every authenticated request resolves a scoped handle to only that user's folder — a missing `WHERE user_id = ?` clause can never leak another user's collection, trades, or capture images.
- **Clean per-user backups/exports:** Each user can back up, restore, or export their own collection independently. A restore pauses every user's writes for the moment it takes (the maintenance gate); reads go on.

---

## 3. `server.db` Schema

```sql
CREATE TABLE users (
    id            TEXT PRIMARY KEY,          -- UUIDv4
    username      TEXT NOT NULL UNIQUE COLLATE NOCASE,
    display_name  TEXT NOT NULL,
    password_hash TEXT NOT NULL,             -- Argon2id PHC string
    role          TEXT NOT NULL CHECK (role IN ('admin', 'member')),
    disabled      INTEGER NOT NULL DEFAULT 0,
    created_at    INTEGER NOT NULL
);

CREATE TABLE sessions (
    token_hash    TEXT PRIMARY KEY,          -- SHA-256 of 256-bit random cookie token
    user_id       TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at    INTEGER NOT NULL,
    expires_at    INTEGER NOT NULL
);

CREATE TABLE share_links (
    token          TEXT PRIMARY KEY,         -- URL-safe 256-bit random token
    owner_user_id  TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    label          TEXT NOT NULL DEFAULT '',
    scope          TEXT NOT NULL CHECK (scope IN ('collection', 'decks', 'collection+decks')),
    show_prices    INTEGER NOT NULL DEFAULT 1,
    show_locations INTEGER NOT NULL DEFAULT 0,
    show_scans     INTEGER NOT NULL DEFAULT 0,   -- photos of scanned cards (added by migration)
    created_at     INTEGER NOT NULL,
    expires_at     INTEGER NULL,
    revoked_at     INTEGER NULL
);

CREATE TABLE station_tokens (
    id             TEXT PRIMARY KEY,
    token_hash     TEXT NOT NULL UNIQUE,     -- SHA-256 of bearer token presented by card-station
    owner_user_id  TEXT NULL REFERENCES users(id) ON DELETE CASCADE,  -- NULL = shared station token
    label          TEXT NOT NULL DEFAULT '',
    created_at     INTEGER NOT NULL,
    revoked_at     INTEGER NULL
);

CREATE TABLE stations (
    id             TEXT PRIMARY KEY,         -- station ID sent by card-station (e.g. "omarchy")
    name           TEXT NOT NULL,
    owner_user_id  TEXT NULL REFERENCES users(id) ON DELETE SET NULL, -- NULL = shared; non-NULL = personal
    active_user_id TEXT NULL REFERENCES users(id) ON DELETE SET NULL, -- personal: owner; shared: current claimer
    claimed_at     INTEGER NULL,             -- timestamp for idle auto-release on shared stations
    settings_json  TEXT NOT NULL DEFAULT '{}',
    created_at     INTEGER NOT NULL,
    last_seen      INTEGER NOT NULL
);

CREATE TABLE server_settings (
    key            TEXT PRIMARY KEY,
    value_json     TEXT NOT NULL
);

-- Also: api_tokens (hashed, per user, read-only; allow_writes: deck writes and the Arena import only), pending_captures (the
-- durable capture queue), station_captures + station_capture_counters (one record per capture
-- a station sent: its number, its answer; see PORTING_PLAN.md Phase 2). The full definitions
-- are in crates/card-server/src/db.rs.
```

---

## 4. Auth, Roles & Axum Extractors

- **Bootstrap:** When `users` is empty, the server shows a one-time setup screen to create the initial `admin` account and adopts any legacy single-user DBs in `data/` into `data/users/<admin_id>/`.
- **Account management:** Admins create/disable/reset accounts in **Admin → Users & Stations** (no self-signup).
- **Session cookies:** `HttpOnly; SameSite=Lax; Path=/`; wrong-password backoff slows brute force. `Secure` is added when the request came over HTTPS (a proxy's `X-Forwarded-Proto: https` or `Forwarded: proto=https`; the server itself speaks HTTP), so plain HTTP on the home network keeps working.
- **Compile-time enforcement via Axum extractors:**
  - `AuthUser`: validates session cookie, loads user record + scoped `UserStore` (`data/users/<id>/`).
  - `AdminUser`: wraps `AuthUser` and requires `role == Role::Admin`.
  - `ShareAccess`: validates `/share/:token` or `/api/share/:token/...` (non-revoked, non-expired) and resolves `(owner_user_id, scope, show_prices, show_locations)`.

---

## 5. Shareable View-Only Links

- Any logged-in user can create, label, configure, and revoke share links from **Sharing & Stations**.
- Routes:
  - `GET /share/:token` — renders the read-only Collection/Decks page (hides all add/edit/delete/scan/trade/settings controls).
  - `GET /api/share/:token/collection` — allowed when `scope` includes `collection`.
  - `GET /api/share/:token/decks` and `GET /api/share/:token/decks/:deck_id` — allowed when `scope` includes `decks`.
  - `GET /api/share/:token/captures/:file` — only serves capture images linked to an entry of the owner's collection, and only when the link includes the collection and has `show_scans` on (else 404).
- **Strict read-only guarantees:** No `POST`/`PUT`/`PATCH`/`DELETE` routes exist under `/share` or `/api/share`; private trades, cost basis, other users, and server settings are never exposed.

---

## 6. Personal & Shared Camera Stations

**Station hardware:** a Linux PC or laptop with a USB webcam (V4L2) and, optionally, a Wi-Fi card feeder, or the Android app in client mode. Raspberry Pi support (Pi camera, GPIO-pin dropper, Pi Docker images) was dropped on 2026-12-17 because the board is too expensive. The station still accepts the legacy server's GPIO dropper keys and ignores them; a GPIO dropper loads as switched off.

No changes are required in `crates/card-station` — ownership and routing live entirely on the server:

- **Personal station (`owner_user_id = Some(uid)`):**
  - Any user can generate a personal station token in Sharing & Stations and paste it into their own `card-station` setup page (or an admin can assign an existing station to a user).
  - Visible and controllable only by its owner (and admins).
  - Captures, live preview, and review items always route directly to `owner_user_id` with no claiming step.
- **Shared station (`owner_user_id = None`):**
  - Paired with an admin/shared station token; visible to all users (e.g., a dedicated scanning box/feeder).
  - Shows **Available** or **In use by `<display_name>`** on the Scanner page.
  - Clicking **Use station** sets `active_user_id = Some(me)` and `claimed_at = now`; clicking **Release** (or inactivity timeout / admin force-release) clears it.
  - While claimed, captures, live preview stream, and Socket.IO/WS events route exclusively to `user:<active_user_id>`.

---

## 7. Cross-cutting rules

- **One transaction per change:** `CollectionDb::atomically` (BEGIN IMMEDIATE, SAVEPOINT when
  nested); copies held by an open trade are also guarded by triggers.
- **The maintenance gate** (`maintenance.rs`): every write shares it; a restore or the server
  backup's snapshot holds it alone. Slow routes take it themselves only for their write.
- **Other web pages** are refused by an `Origin` / `Sec-Fetch-Site` check outermost
  (`origin.rs`).
- **One server per data folder** (`server.lock`, an OS lock holding the pid and, once
  listening, the address: `--quit` and a second desktop start read it).
- **Two launch modes, one binary:** a server (`card-server`, `--host` / `--port` /
  `--data-dir`) and the desktop program (`card-server --app`: `~/.mtg-scanner/data`, 127.0.0.1
  unless Network access is on, this computer's `card-station` as a child with a shared token
  minted at each start, a tray icon, `/api/program/*`, which answer 404 on a server). See
  `crates/card-server/src/program/`.
- **A stop** (SIGTERM, Ctrl+C, Quit, Restart) waits 5 s for open connections (a page's event
  stream never ends by itself), then for a write or restore under way (the write gate), then
  stops. Restart re-executes the binary in the same process.
- **Scanning never calls out:** no AI or recommendation site is asked while reading a capture;
  "Search with AI" is a button on the review screen.
- **Logs** go to stdout and `data/logs/` (`card-log`); the support file (`support.rs`) is the
  way to hand them to someone, with every secret removed.

What was ported when, and what is left: [PORTING_PLAN.md](PORTING_PLAN.md).
