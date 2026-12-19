# Porting gaps: legacy `scanner-server` (Python) → `scanner-server-rs`

Audit date: 2026-12-17. Sources compared:
- Legacy side: `tests/app_surface.json` (108 routes, 39 Socket.IO events), the station protocol lists in `remote_scanner.py`, and the endpoints the Android app calls (`../mtg-scanner-android`). `docs/FEATURES.md` was only skimmed.
- Rust side: the Axum router (`crates/card-server/src/lib.rs`), `web/app/app.js` (the only UI that is served), `crates/card-station` and `crates/card-mcp`.

**How each item is known:** **[read]** = confirmed by reading the Rust code; **[grep]** = only by the absence of
any related name, so it's likely but not proven.

> `web/templates/` and `web/static/` hold a copy of the legacy UI that **no route serves** (only
> `web/app/*` is `include_str!`-ed). Anything that exists only there is missing for users.

---

## 1. Data-correctness bugs (fix first)

| # | Legacy guarantee | Rust state |
|---|---|---|
| 1.1 | ✔ *Fixed in Phase 2.* **An upload counts once.** `capture_id` is checked against `seen_captures` / `settled_captures`, and the station asks for the outcome before it re-sends. | **[read]** `upload_capture` → `enqueue_pending_capture` inserts with no `capture_id` lookup, and the table has no UNIQUE on it. `probe_capture` (`GET .../captures/{n}`) **always answers 404**. `card-station/uploader.rs` re-sends the same `capture_id` after a send error or a 90 s timeout. **Result:** if the server got the card but the answer was lost, the card is added twice. |
| 1.2 | ✔ *Fixed in Phase 1.* **Moving scanned cards to the collection is all or nothing** (note-first `pending_moves` / `arrived_moves`). | **[read]** `commit_scan_tray` runs no transaction. It adds each item to the inventory and deletes the tray rows only at the end. If anything fails partway (card 5 of 10), cards 1–4 are both in the collection and still in the tray, and **the next commit adds them again**. Both tables are in `collection.db`, so one transaction fixes it. |
| 1.3 | ✔ *Fixed in Phase 1.* **Copies an open trade holds can't be removed** (DB triggers cover every path). | **[read]** Rust uses checks in code, not triggers. Delete, quantity edit, batch removal and bulk delete check. **Bulk change of location/condition/finish doesn't:** when the new key matches an existing row, it merges into that row and `DELETE`s the held entry without a check. |
| 1.4 | ✔ *Fixed in Phase 4* (`data/server.lock`). **One server per data folder** (`data/app.lock` flock). | **[grep]** No instance lock. |
| 1.5 | ✔ *Fixed in Phase 4* (user backups with Arena and photos; admin server backup; maintenance gate). **Full backup** = every DB + pictures, behind a maintenance barrier. | **[read]** `backups::create_backup` only `VACUUM INTO`s `collection.db`. It doesn't include `arena_inventory.db`, capture photos, or `server.db` (users, station/API tokens). `/api/admin/backups/all` just runs that per user. |
| 1.6 | ✔ (Phase 10) **Cross-site requests refused** (`access.py`: Origin / `Sec-Fetch-Site` check). | **[read]** The only protection is a `SameSite=Lax` cookie. That's acceptable for POSTs, but there's no Origin check. Lower priority. |

## 2. Android app compatibility

✔ *Upload answer, probe, sync and undo done in Phase 2* (the app itself untested); the picture index download is deferred until the Android app is refactored (admin export/import done in Phase 3).

The phone calls 6 server endpoints. **[read]**

| Endpoint | Rust |
|---|---|
| `GET /api/stations` | present |
| `POST /api/stations/{id}/captures` | **answer doesn't match the phone's parser.** `ScannerServer.kt` `ServerOutcome.parse` accepts `added` / `review` / `pending` / `card_back` and reads `card{name,set,number,finish}`, `read{name,number,set,reader}`, `sync_key`, `reason`, `message`. Rust answers `staged` / `queued` / `duplicate_skipped` / `added` / `review` / `card_back` with `identify` / `tray_item` / `review_item`. The phone shows **any unknown status as an error**, so every card staged in the tray shows as an error on the phone. `capture` is a pending id, tray id, review id or a literal `1`, never a stable number. |
| `GET /api/stations/{id}/captures/{n}` | **stub, always 404** (see 1.1) |
| `GET/DELETE /api/stations/{id}/captures/{n}/sync` | **missing**. The columns to support it exist (`inventory_captures.capture_key`, `scan_tray.capture_id`, `review_queue.capture_id`), but there's no route and no per-station capture number. |
| `POST /api/stations/{id}/undo` | **missing** (only a global `/api/scan/tray/undo`) |
| `GET /api/image_index/download`, `/download/{kind}?generation=` | **missing**. The app's standalone mode depends on it. *Deferred until the Android refactor; the admin export/import of the index was done in Phase 3.* |

## 3. Features missing entirely

### Collection / trades
- ✔ (Phase 6) **Other people's collections** (`others.db`: import their CSV/Moxfield/ManaBox, browse, delete). **[read]** `others.db` is only listed in `user_store.rs`; it has no routes and no UI.
- ✔ (Phase 6) **Buy list** (their cards grouped by seller, export). **[read]** Every `buylist` hit in Rust is a Card Kingdom *price*.
- ✔ (Phase 6) **Trade "receives"** (what a trade gets from someone's collection) **[read]**, and the receive-side trade export. Rust has a single CSV format; legacy has one per export format.
- ✔ (Phase 6) **Sale picture** (a 3×3 grid of a trade's scans). **[grep]** Scans are now linked to their entry (they weren't in Rust) and kept.
- ✔ (Phase 8) **Send a collection entry back to review** (`/api/inventory/<id>/to_review`). **[read]** Only tray items can go.
- ✔ (Phase 8, opt-in per link) **Share-link capture images** (`/api/share/{token}/captures/{file}`). `ARCHITECTURE.md` §5 specifies it, but it isn't in the router. **[read]**
- `capture_copy` (keep a high-res copy): confirmed missing, left to the user (Rust's captures are already ~1000 px; Phase 8). `/api/inventory/suggested`: dropped, legacy never called it. **[grep]** `scan_location` *is* covered by `default_location` in scan prefs.

### Decks
- ✔ (Phase 7) **EDHREC card suggestions for a commander** (`/api/decks/<id>/suggestions`). **[read]** Absent from the server and the UI. `card-mcp` also lacks `suggest_for_deck`.
- ✔ (Phase 7) **Deck ideas beyond precons.** Legacy kinds: `commanders` (which commanders your collection builds, from EDHREC), `card` (decks using a card), popular decks from Archidekt/Moxfield. **[read]** Rust `/api/decks/ideas` scores precons only.
- ✔ (Phase 7) **Import a deck from a Moxfield/Archidekt URL.** **[read]** `ImportDeckReq` has only `text`.
- ✔ (Phase 7) **Arena wildcard cost of a user's own Arena deck** (`/api/decks/<id>/arena`). **[read]** Wildcards are only counted for precons and the account total.
- ✔ (Phase 7) **"Used by another deck"** (ownership across decks). **[read]** Only `card-mcp` computes it, on the client side.
- ✔ (Phase 8) `/api/precons/<file>/own` (add a precon to the collection), with MTGJSON's precon list. **[grep]**
- **EDHREC's average deck for a commander** (legacy `average_deck`, a new deck's source `average`). **[read]** Not ported in Phase 7.

### Reading / AI
- **AI provider management:** listing models per provider, discovering local Ollama models, editing/testing/resetting prompts, per-provider credentials. **[read]** `vision_ai.rs` has one fixed `MTG_PROMPT` and one provider/model/key.
- **Picture index transfer:** zip export/import, backup, and phone download (§2). **[read]** Rust only has `index/status` and `index/update`.

### Stations
- ✔ (Phase 8) **Rename / forget a station** (`PUT/DELETE /api/stations/<id>`). **[read]**
- **Per-station undo** (§2).

### Operations
- ✔ (Phase 10) **Support bundle**: `/api/admin/support`, `/api/admin/support/bundle`. **Storage compress**: not ported, since `captures_full` is empty (it belongs to the open photo-size question). **[read]**
- ✔ (Phase 10) **Log files**: `app.log`, `errors.log`, `crash-server.log`, `station.log`, `crash-station.log`. **[grep]** The server logs through `tracing` to stdout. `reading.jsonl` *is* ported.

## 4. Settings that lost their control

Legacy browser events became REST + SSE, which is fine. These are the event-level abilities with no equivalent:
- **[read]** Rust settings surfaces checked: `UserScanPrefs`, `ReadingPipelineConfig` (`use_picture`, `picture_alone`, `premodern_tiebreak`, `use_ocr`), `station_set` (`auto_capture_delay`, `dropper`, `required_stable_frames`).

| Legacy event | Rust |
|---|---|
| `toggle_fast_scan` | ✔ *Phase 5:* `station_set` `fast_scan_mode`, kept and restored; Fast scan switch. |
| `toggle_debug_trace`, `toggle_debug_mode` | ✔ *Phase 5* (`toggle_debug_trace`: `debug_trace_enabled`, Debug trace switch). `toggle_debug_mode` is not ported. |
| `toggle_cards_same_way` (assume every card is the same way up) | ✔ *Phase 5:* the station's `cards_same_way` on the server, used when its captures are read (upright search only, no upside-down retry). |
| `toggle_stop_at_card_back` | ✔ *Phase 5:* the station's `stop_at_card_back` on the server (default on). |
| `set_refocus_on_drop` | ✔ *Phase 5:* UI field (percent), the station acts on it (§5). |
| `forget_feeder`, `test_dropper` | ✔ *Phase 5:* Forget Feeder button; `test_dropper` was already there as Test Drop Card (`drop_card`). |
| `set_reading_mode` | replaced by the pipeline toggles (fine) |
| `save_prompt` / `test_prompt` / `reset_prompt` | missing (§3) |
| `set_sound` | `sound_enabled` only, no per-sound/volume |
| `search_card`, `select_printing`, `dismiss_card` | covered by the review modal (candidates + approve/discard) |

## 5. Station (`card-station`) stubs

The wire protocol is complete: every legacy `METHODS` / `DECIDED` / `SENT` / `REPORTED` / `CAMERA_SETTINGS` key
has a match arm in `server_link.rs`. Several of them only store a value:

| Setting | State **[read]** |
|---|---|
| `refocus_every` (refocus every N cards) | ✔ *Phase 5:* a focus probe every N captures (`focus.rs`) |
| `refocus_on_drop` (refocus on a sharpness drop) | ✔ *Phase 5:* a sweep when the last 3 captures fall below the ratio |
| Focus check before the first card / drift following | ✔ *Phase 5* |
| `debug_trace_enabled` / debug frames | ✔ *Phase 5:* frame dumps in `data/debug_frames/`, the capture's frame sent with it |

The focus **sweep** is real (`scanner.rs::run_focus_sweep`). Card back works: the server pauses auto-capture
through the hub. ~~The station's own `status == "card_back"` branch in `main.rs` is dead code~~: since Phase 2
the upload answers `card_back` (it waits for the read), so the branch is live and keeps the dropper from
feeding past a stop sign.

## 6. Redesigned on purpose or out of scope (not gaps)

- **Raspberry Pi support dropped (decision, 2026-12-17: the board is too expensive):** Pi camera (picamera2/libcamera), GPIO-pin card dropper, `client-pi` / `client-gpio` Docker targets. Stations are USB webcams (V4L2) + the Wi-Fi feeder, and the Android app.

- Settings password lock → multi-user auth + admin role.
- Per-camera "desks" → per-user / claimed-station routing.
- Socket.IO browser events → REST + SSE (see §4 for what didn't come along).
- `/api/games`: legacy only ever shipped Magic.

## 7. Ported (spot-checked)

These were spot-checked, not exhaustively compared:
- **Collection:** CRUD, bulk edits, batches, CSV. Import matches headers by alias, which looks like it covers Moxfield/ManaBox columns, but no real export file was tested.
- **Arena:** collection + account wildcards.
- **Decks:** 13 formats in `legality.rs`; text/buylist/Arena export; precons.
- **Trades:** fingerprint-checked confirm, CSV export; spares.
- **Prices and schedules:** TCGplayer/Cardmarket/Card Kingdom; catalog/prices/backup schedules; per-user backup upload/restore; storage cleanup.
- **Reading engine:** image index, shields/pre-modern, foil net, card back, OCR, `T 0001` token numbers, reading log.
- **Vision AI and stations:** Vision AI fallback (4 providers); station hub, MJPEG, claim/release.
- **MCP:** gains `find_spare_cards`.

## 8. Non-code gaps (lower priority)

- ✔ (Phase 12) **Server desktop mode:** `card-server --app` and `scripts/build-appimage.sh` (server + station in one AppImage), Quit / Restart / Network access under Admin > Program and in the tray.
- **Scripts:** catalog update and cleanup moved to the admin UI. Not ported:
  - ✔ (Phase 11) `backup.sh` → `scripts/backup-data.sh` (online SQLite backups + photos)
  - ✔ (Phase 11) systemd units → `deploy/systemd/`; `deploy.sh` / `start.sh`: not needed (`docker compose`, the binary's flags)
  - ✔ (Phase 11, new) `scripts/fetch-ocr-runtime.sh`: `models/runtime/` for a native run
  - `reading_report` / `printing_check_report`
  - the `label_frames` / `train_corner_net` / `score_detector` training pipeline
  - `walk_server.py`, `check_*_page.py`
- ✔ (Phase 11) **Docs:** `FEATURES.md`, `INSTALL.md`, `TEST_CASES.md` written; `ARCHITECTURE.md` brought up to date. PROGRAM_DOCUMENTATION is not written (the plan and the code's comments carry it).
- ✔ (Phase 11) **Dead code:** `web/templates/` and `web/static/` deleted (the favicon kept, now served).

## 9. Found by reading legacy `docs/FEATURES.md` in full (Phase 11)

- ✔ (Phase 11) **Splitting an entry** (`update_card(split_quantity)`): some copies take a new condition / finish / location / printing. **And merging on a single edit:** Rust refused (409) an edit that made an entry the same as another; the bulk edit merged but its cascade **dropped the merged copies' scans and batches**. Both now go through `CollectionDb::move_copies`.
- ✔ (Phase 11) **Build stamp:** every start logs which build it is; the support file and crash log name it (`card-log`, `CARD_BUILD`).
- **The review workspace** (legacy 2026-11-26): Rust's review shows the first item only, with search, the picture's candidates, rotate and finish. Missing: the thumbnail strip and Prev / Next, the zoomed collector line and ★ / • crop, keyboard shortcuts (`←` `→` `1`–`5` `F` `R` `Z` `Ctrl+Enter`), several finishes at once, the search's Treatment filter and *All printings*, an Undo that puts the review item back. **[read]** Plan Phase 13. **Done (Phase 13).**
- ✔ (2026-12-18) **`Secure` session cookie** over HTTPS (behind a proxy that says so); plain HTTP unchanged.
- **Login back-off:** in the code, no test. **[read]**
- **`reading_report` / `printing_check_report`:** not ported (the reading log is written; nothing sums it up).
- Superseded, not ported: the settings password (admin accounts), network access (`--host`), restart / quit from the page (a service or the Phase 12 tray), per-area logs (`ai.log`, `ocr.log`, `database.log`: one `app.log`).
- ✔ (Phase 11) **Prices following the card data:** a card data or shop price update didn't reprice the collections (only a change of source did, and it also wiped the price of an entry the new source couldn't price). Both updates now reprice; an entry the new data can't price keeps its price (legacy `reprice_collections`).
- **Scan photos left behind by the move to Rust:** the live collection links 9,958 scans, and none of the files is in `data/users/<id>/captures/` (the links are intact; nothing drops a link whose file is missing). ✔ (2026-12-18) All copied back: 1,226 from the legacy checkout, the rest (and the 7,620 high-res copies in `captures_full/`) from the legacy server's `data/`, read-only there; every link now has its file.
- Checked and present (the audit had not named them): the picture index extending itself after a card data update (only an index that exists, as legacy), Mana Pool, Card Kingdom's buylist, exact set, all 12 formats, tokens, a dash read as a dot, the double-scan guard, fixed area, sounds, spares, no CDN.

## 10. Card search and the MCP (found 2026-12-19, comparing the two MCP servers' tools)

**Done 2026-12-19** (the page: the deck builder's Add Cards panel and Decks With a Card's list of
your cards, as legacy's Build around a card): the server's `/api/cards/deck-search` is legacy's search (same names on 19 queries over the real
card data); `search_cards` asks it; `only_owned` taken; `what_can_i_build kind='commanders'`
runs the server's search, which a read-only token may start. Every legacy tool input is taken
(the `tools/list` diff). Found then:

All 14 legacy MCP tools exist in `card-mcp` (plus `find_spare_cards`), but:
- **The card search** (`GET /api/cards/search`). Legacy: one result per name with the copies owned,
  filtered by rules text (`text`), type line (`type`), colour identity within (`identity`),
  colours (`colors`, `C` colourless), mana value (`cmc`), rarity, legal in a format (`format`),
  owned only (`owned`), the Arena collection and only cards on Arena / on paper (`kind`), mana
  it can make (`produces`), not used by another deck (`free`, `deck_id`), a commander
  (`commander`), `sort=popularity` (EDHREC rank), pages (`offset`, `more`), the owned printing's
  picture. Rust: name / set / number / treatment only.
- **The deck builder's card panel** (legacy `decks.js`: text, type, rules text, mana value,
  rarity, colours, owned, not in another deck, legal, the commander's identity, More) is
  missing: the Rust deck page adds cards through Quick Add (name and set).
- **"Build around a card"** (What can I build: your cards legal in a format, then the public
  decks that play one) lists its cards with the same search.
- **`card-mcp` `search_cards`** filters on its own: no `cmc`, `produces`, `sort`, `offset`;
  `deck_format` ignored for owned cards; a search by rules text alone looks only among names
  (it sends `q=text`); the other filters see only the first `limit x 3` cards; Arena / paper
  availability not checked; no power / toughness / loyalty / produces / game changer.
- **`card-mcp` `suggest_for_deck`**: its filter is `owned_only`, legacy's `only_owned` (an
  assistant told the legacy name gets every card).
- **`card-mcp` `what_can_i_build`**: precons only, scored at once (`format`, `query`); legacy's
  `kind='commanders'` (owned legendary creatures by the share of their EDHREC deck owned, a run
  that waits `wait_seconds` and answers `running` to ask again) is missing, although the server
  has the run (`/api/decks/ideas/commanders`).

## Plan

See [`PORTING_PLAN.md`](PORTING_PLAN.md).
