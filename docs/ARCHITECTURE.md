# Card Scanner (Rust) — Architecture & Multi-User Server Plan

This document defines the architecture for `crates/card-server` in `scanner-server-rs`: a pure-Rust web server with multi-user isolated collections, shareable view-only links, personal + shared camera stations, and in-process PP-OCRv6 (CPU + WebGPU).

---

## 1. Workspace Crates

| Crate | Role | Status |
|---|---|---|
| `crates/card-cv` | Pure-Rust image ops, geometry, dynamic ONNX Runtime loader (`libonnxruntime.so.1` + optional `libonnxruntime_providers_webgpu.so` plugin EP) | Ready |
| `crates/card-ocr` | PP-OCRv6 detection + adaptive batched recognition (`card_ocr::PpOcrEngine` library + `card-ocr` CLI) | Ready |
| `crates/card-station` | Standalone Linux USB camera station (V4L2 mmap, CornerNet, Wi-Fi feeder, Axum setup UI, D-Bus tray, Socket.IO `/station` client) | Ready |
| `crates/card-server` | Axum + SQLite (`rusqlite`) web server, multi-user auth/sharing, station hub, in-process OCR & visual matching | In progress |

---

## 2. Data Layout (Shared Reference + Per-User Isolation)

```text
data/
├── cards_database.db          # Shared Scryfall card catalog + prices (117k+ printings)
├── image_index/               # Shared visual matching index
├── server.db                  # Shared users, sessions, share_links, stations, server_settings
└── users/
    └── <user_id>/
        ├── inventory.db       # User's main collection + trades
        ├── scan_inventory.db  # User's active scan session queue
        ├── arena_inventory.db # User's MTG Arena collection
        ├── decks.db           # User's decks
        ├── others.db          # Other tracked collections / buy list
        ├── pending_captures.db
        ├── captures/          # Cropped card thumbnails
        ├── captures_full/     # High-res card captures
        ├── review/            # Cards awaiting user review
        └── backups/           # Per-user backups: one folder each (collection.db, arena_inventory.db, photo links, info.json)
```

### Why SQLite-per-user?
- **Zero migration:** Existing single-user production databases (`scan_inventory.db`, `arena_inventory.db`, `decks.db`, `others.db`, `captures/`, etc.) adopt directly into `data/users/<first_admin_id>/` on first bootstrap.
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
    token_hash     TEXT PRIMARY KEY,         -- SHA-256 of bearer token presented by card-station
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
```

---

## 4. Auth, Roles & Axum Extractors

- **Bootstrap:** When `users` is empty, the server shows a one-time setup screen to create the initial `admin` account and adopts any legacy single-user DBs in `data/` into `data/users/<admin_id>/`.
- **Account management:** Admins create/disable/reset accounts in **Settings → Users** (no open self-signup by default).
- **Session cookies:** `HttpOnly; SameSite=Lax; Path=/` (plus `Secure` when behind HTTPS/reverse proxy); wrong-password backoff prevents brute force.
- **Compile-time enforcement via Axum extractors:**
  - `AuthUser`: validates session cookie, loads user record + scoped `UserStore` (`data/users/<id>/`).
  - `AdminUser`: wraps `AuthUser` and requires `role == Role::Admin`.
  - `ShareAccess`: validates `/share/:token` or `/api/share/:token/...` (non-revoked, non-expired) and resolves `(owner_user_id, scope, show_prices, show_locations)`.

---

## 5. Shareable View-Only Links

- Any logged-in user can create, label, configure, and revoke share links from **Settings → Sharing** (or a **Share** button on Collection / Decks).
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
  - Any user can generate a personal station token in Settings and paste it into their own `card-station` setup page (or an admin can assign an existing station to a user).
  - Visible and controllable only by its owner (and admins).
  - Captures, live preview, and review items always route directly to `owner_user_id` with no claiming step.
- **Shared station (`owner_user_id = None`):**
  - Paired with an admin/shared station token; visible to all users (e.g., a dedicated scanning box/feeder).
  - Shows **Available** or **In use by `<display_name>`** on the Scanner page.
  - Clicking **Use station** sets `active_user_id = Some(me)` and `claimed_at = now`; clicking **Release** (or inactivity timeout / admin force-release) clears it.
  - While claimed, captures, live preview stream, and Socket.IO/WS events route exclusively to `user:<active_user_id>`.

---

## 7. Implementation Roadmap (`crates/card-server`)

1. **Phase 1 — Auth, Users, Share Links & Per-User Store Core**
   - Add `rusqlite` (bundled), `argon2`, `tower-http` to workspace.
   - Implement `server.db` migrations, `AuthUser` / `AdminUser` / `ShareAccess` extractors, `/api/auth/*`, `/api/admin/users/*`, `/api/shares/*`, login/bootstrap page, and legacy single-user adoption.
2. **Phase 2 — Collection, Decks, Arena, Trades & Read-Only Share UI**
   - Port read/write REST endpoints against shared `cards_database.db` + per-user SQLite DBs, serving the existing frontend in `web/`.
   - Wire `/share/:token` and `/api/share/:token/*` read-only views (with `show_prices` / `show_locations` filtering).
3. **Phase 3 — Station Hub & In-Process Scanning Pipeline**
   - Implement Socket.IO `/station` hub (wire-compatible with `crates/card-station`), personal + shared station routing, per-user live event rooms.
   - Run visual matching (`image_index/`), in-process `card_ocr::PpOcrEngine` (WebGPU + CPU), and Vision AI fallback directly in Rust.
4. **Phase 4 — Settings, Scryfall Updater, Per-User Backups & Production Cutover**
   - Scryfall bulk data & price refresh, per-user backup/restore archives, full Docker cutover on `192.168.51.23`.
