# Porting plan: what's left of legacy `scanner-server` → `scanner-server-rs`

Status: **proposal** (2026-12-17; desktop program confirmed the same day). It covers everything in [`PORTING_GAPS.md`](PORTING_GAPS.md) except Raspberry Pi
support, which is dropped (the board is too expensive). The phase order is a suggestion. Open scope questions are at the end.

**Rules for every phase**
- Tests use temp dirs only. Never `~/.mtg-scanner-station`, the server's real `data/`, or a remote server.
- Keep `cargo test --workspace` green with zero warnings.
- Each phase ends with a commit and a tick in the status table below.
- A schema change to an existing table is a migration. Back up first, run it in one transaction, compare row counts, and also put the new definition in the `CREATE TABLE` for new files. Try it on a *copy* of real data before deploying.
- **A Rust instance is already in use** (run locally from this checkout, `data/`: `server.db` + `users/<id>/`). Every schema change must also open *that* layout: a phase's migration test runs on a copy of it, never the folder itself. Stop the running server before deploying a migration.
- Before porting a behaviour, read the legacy code it comes from (path given in each phase) and port its rules, not just its route.
- Items marked **[grep]** in the gaps doc were inferred, not read. Confirm them as the first step of their phase.

| Phase | What | Size | Status |
|---|---|---|---|
| 0 | Remove Raspberry Pi leftovers | S | ☑ |
| 1 | Data-correctness fixes | M | ☑ |
| 2 | Capture registry: dedup, outcomes, phone answer, sync, undo | L | ☑ |
| 3 | Picture index export/import (phone download deferred) | M | ☑ |
| 4 | Full backups + instance lock | M | ☑ |
| 5 | Station stubs + lost toggles | M | ☑ |
| 6 | Other collections, buy list, trade receives, sale picture | L | ☑ |
| 7 | Deck features: EDHREC, ideas, URL import, Arena deck cost | L | ☑ |
| 8 | Smaller collection/station gaps | M | ☑ |
| 9 | Vision AI: on request only ("Search with AI"); management dropped | S | ☑ |
| 10 | Operations: logs, support bundle, Origin check (compress not needed) | M | ☑ |
| 11 | Docs, dead code, packaging (+ entry split / merge, build stamp) | M | ☑ |
| 12 | Standalone desktop program (AppImage: server + station in one) | L | ☑ |
| 13 | Review workspace (legacy 2026-11-26) (the `Secure` cookie done ahead) | M | ✔ |
| 14 | Photo size setting, storage compress, high-res capture copies, EDHREC average deck | M | ☐ |
| 15 | Training / detector tools in Rust; made-up test fixtures | L | ☐ |

---

## Phase 0: Remove Raspberry Pi leftovers ✔ done 2026-12-17

The Rust code never implemented a Pi camera or GPIO dropper. Only the dropper settings needed changing.
- `crates/card-station/src/dropper.rs`:
  - The legacy GPIO keys (`transport`, `chip`, `pin`, `pulse_ms`, `active_low`) are named as `LEGACY_GPIO_KEYS`, accepted and ignored.
  - A config whose `transport` isn't `wifi` now loads as **dropper off** with one warning. Before, it was refused with "Pair a feeder first" at every settings update.
  - The reported `transport` is kept (always `"wifi"`): legacy `scanner.js:208` reads it to show the feeder as online, so removing it would break the house server's page while it still runs Python.
- Test `dropper_legacy_gpio_keys` (`card-station/src/main.rs`).
- `docs/ARCHITECTURE.md` §6 states the station hardware and the Pi decision.

## Phase 1: Data-correctness fixes ✔ done 2026-12-17

- `CollectionDb::atomically`: `BEGIN IMMEDIATE` outermost, `SAVEPOINT` when nested; commit or roll back as one.
- These now run in one transaction: `commit_scan_tray`, `bulk_inventory`, `remove_tray_item`, `confirm_trade`, `remove_batch`.
- **Bulk merge** (location/condition/finish onto an existing key) refuses an entry an open trade holds (decision 7: refuse).
  - Before the fix, the target row got the extra copies, and then the foreign key failed the `DELETE`, **so copies were duplicated**.
- **Undoing a staged card** (`remove_tray_item(.., undo_inventory)`) refuses to take held copies and no longer ignores SQL errors (`let _ =`).
- **Backstop triggers** on `inventory`: `inventory_keeps_trade_held_qty` (an UPDATE below the held quantity) and `inventory_keeps_trade_held_entry` (a DELETE of a held entry).
  - Confirm still works, because it releases its entries first.
  - A refusal maps to HTTP 409 with one message (`TRADE_HELD_MESSAGE`).
- Audited the rest:
  - These already checked the hold: delete, quantity edit, batch removal, bulk delete.
  - Trade quantities are capped at what's owned.
  - `record_batch` sums repeated entries, so batch removal counts correctly.
  - `arena.rs` replaces a separate DB with no trades.
- Tests: `crates/card-server/tests/collection_integrity.rs` (5). Checked that they fail with the fixes removed.
- Migration tried on a copy of the in-use `data/users/<id>/collection.db`: counts unchanged (6,427 entries / 12,920 copies / 58 decks), integrity ok, idempotent.

## Phase 2: Capture registry ✔ done 2026-12-17

- **`server.db`, two new tables:**
  - `station_captures` holds one row per capture: per-station `number`, `capture_id` (UNIQUE per station), `sync_key`, `user_id`, `state` pending/settled/error, the answer, and timestamps.
  - `station_capture_counters` hands out numbers, which never go back even after pruning.
  - Settled rows are kept 30 days (`STATION_CAPTURE_KEEP_SECS`).
  - No existing table changed. Tried on a copy of the in-use `server.db`: counts unchanged, integrity ok.
- **Upload** (`routes/stations.rs::upload_capture`):
  - A capture on record is answered before anything else, also after a shared station is released. One on record but in no queue (the server stopped in between, or its job was dropped) is read when sent again, not left `pending` forever. A failure after the record (folders, saving, queueing, an unknown workspace in the worker) is put on record as failed, so the next try reads it.
  - A capture goes on record before anything is saved. A repeat gets the same number and answer and is neither queued nor read again. A repeat of a capture whose reading *failed* is read again (legacy replayed the error, and the phone retries errors forever).
  - Every capture goes through the durable queue. `wait` is seconds, default 30, max 120, as in legacy; the upload answers what is known by then, or 202 `pending`.
  - `queued` is now `pending`.
- **Queue worker** (`pending.rs::run_capture_job`):
  - It settles the record with the answer, or `error`.
  - A capture that already has a tray or review row (read before a restart) is answered from those rows and not read twice.
  - Adding straight to the collection plus its history row is now one transaction.
  - A card that failed to be added goes to review instead of vanishing.
- **Answer** (`capture_answer.rs`) has the phone's shape: `added` / `review` / `pending` / `card_back` plus `card{}`, `read{}`, `reason`, `sync_key`; the server's fields ride along, with `internal_status`.
  - `staged` → `added`.
  - **`duplicate_skipped` → `review` with its reason**, because an unknown status would make the phone resend forever (decision 8).
  - Reader names in the phone's words: `ocr` → `light-ocr`, `tiebreak` → `picture+strip` (it would say "AI (...)" otherwise).
  - `card_back` is sent to every sender; the Rust station never sees settled answers (`wait=0`), and the current app accepts it.
- **Double-scan guard** (added after, at the user's request: sorted stacks drop the same card again and again):
  - It's in **milliseconds, on at 1000 ms by default**, and the action is review.
  - It measures between the times the **station took the pictures** (`captured_at_ms`, sent by `card-station`, kept in its outbox note and in `pending_captures.captured_at_ms`), not when they were read. Reading takes about 1.4 s on the CPU, so read times would hide real doubles.
  - It's **per station**.
  - The phone doesn't send a capture time yet; its uploads use the arrival time.
  - A saved `duplicate_guard_secs` is converted (an explicit 0 stays off).
- **`GET /api/stations/{id}/captures/{n}`:** 202 pending, the answer, or 404.
- **`GET/DELETE /api/stations/{id}/captures/{n}/sync`:** `pending` / `scanned` / `review` / `resolved` / `removed`.
  - Read from the live tray and review rows, by station and `capture_id`.
  - `?sync_key=` mismatch or a failed capture → 409.
  - **Never touches the collection.** With staging off the card is already in the collection, so it's `resolved`.
- **`POST /api/stations/{id}/undo`:** the station's newest staged row, using the same rules as the app's Undo, so with staging off it takes the copy back out of the collection.
- **Station tokens:**
  - A personal token now only acts for its owner's stations (upload, probe, sync, undo). A shared, admin-issued token acts for any station.
  - Before, any valid token could upload into another user's station.
  - The in-use data's station (`omarchy`) is owned, with a live personal token, so it is unaffected.
- **Error bodies** carry `message` too (the phone shows it). The web app reloads the scan state on `tray_changed` / `review_changed`.
- **Tests:**
  - `tests/station_captures.rs` (9) and `capture_answer` unit tests (3). Mutation-checked: without dedup, with the token check off, or without the never-queued recovery, they fail.
  - `station_hub_and_ocr` now runs the worker and checks a real card (Gandalf's Sanction) answers `added` with `card{}`.
  - The tests run one server at a time on CPU OCR. Several test servers in one process, each with its own OCR on WebGPU at once, crashed ONNX Runtime (SIGSEGV). Either measure alone stopped it in 12 runs. A real server can't do this: its OCR runs under one lock, and the foil model is CPU-only.
- **Not tested: the Android app itself.** The answer is checked against the fields `ServerOutcome.parse` reads. The Rust station's uploader doesn't probe before resending; the server's dedup makes a resend harmless.

## Phase 3: Picture index export and import ✔ done 2026-12-17

Rescoped by the user: the Android app will be refactored, so the work stays on the server, the desktop program and the station. The phone's download routes moved to "Android app follow-ups" below.

- **Why it matters without the phone:** the standalone desktop program (Phase 12) can take the house server's index in one file instead of building its own (hours, about 12 GB of pictures).
- **The file** (`reading/index_archive.rs`): one zip with `manifest.json` and the front fingerprints, plus the double-faced backs (`backs`) and the set-symbol shields (`shields_manifest.json`) when the server has them.
  - Fingerprints are stored uncompressed.
  - Today's index is a 40 MB file, exported in about 1 s (release build).
- **`GET /api/admin/index/export`:** every part is checked against its manifest's size and SHA-256. If a build publishes a new generation in the middle of reading, it reads again.
- **`POST /api/admin/index/import`** (multipart `file`, up to 512 MB on this route only; the server's usual limit is 2 MB):
  - Checked whole before anything changes:
    - exactly the files the manifests name, by plain name only;
    - sizes read from the zip's directory before unpacking (a zip bomb is refused);
    - descriptor and patch sizes;
    - checksums, plus the zip's own CRC.
  - Refused (409) while the index is being built. While an import runs no build can start (`IndexUpdater::exclusive`), since a build would publish what it held in memory over it.
  - The index in use is saved first as the one backup, `data/image_index_backup.zip`, written to a temporary name, synced and renamed; if that fails, nothing changes.
  - Then it's published as a new generation that keeps its own `built` time, and the reader reloads at once.
  - The same file as the index in use changes nothing and makes no backup.
  - **An export from the legacy Python server imports** (3 files, no backs); the server's own shields are kept.
- **`GET /api/admin/index/backup`:** downloads that backup, to import again to go back.
- **Admin > Picture & Shield Index:** buttons to download the index file, replace it from a file, and download the last backup.
- **Tests:**
  - `tests/index_archive.rs` (5): round trip, backup, legacy file, refusals (damaged, foreign, extra file, path names, zip bomb), and the routes (admin-only, over 2 MB, 409 during a build, reader reloads).
  - Mutation-checked: without the checksum check, the size-before-unpack check or the build guard, a test fails.
- **Tried on copies of real data:**
  - The Rust index (117,466 printings, 1,600 backs, 35,707 shields) exported, imported into an empty folder, and loaded by the reader.
  - Legacy's own `export_archive` of its index (112,765 printings) imported over it, with the backup made and the shields kept.
- **Full backups including the index:** done in Phase 4 (the server backup holds this same file).

## Phase 4: Full backups and the instance lock ✔ done 2026-12-18

- **A user's backup** (`backups.rs`) is a folder per backup in `users/<id>/backups/<backup id>/`:
  - `collection.db` (collection, decks, trades, scanned cards, review queue) and `arena_inventory.db`, both consistent SQLite copies (`VACUUM INTO`);
  - `captures/` and `captures_full/` as hard links (no extra space; they survive the photo retention pruning);
  - `info.json` with the counts (cards, decks, Arena cards, photos) and the kind.
  - Ids carry milliseconds, so they sort as the backups were made.
- **Restore:**
  - What is there now is backed up first ("before a restore": the last 5 are kept; the user's own are kept until deleted).
  - The backup is checked (`quick_check`, the right tables) before anything changes.
  - It is written into the live databases through SQLite's backup API, not a file swap, so a connection that has the file open sees the new content instead of writing into a replaced file.
  - A backup without an Arena part leaves the Arena collection as it is. Photos deleted since come back; none are removed.
- **Scheduled backups** keep the last 7, and one is made only when something changed since the newest backup of any kind (a hash of every row of both databases in `info.json`) and there is something to keep. Without that, seven hourly backups after a mistake would all hold it (legacy's `create_scheduled` rule).
- **Older single-`.db` backups** still list (marked "collection only"), restore and download as `.db`.
- **Download** is a zip of the folder (streamed from disk). **Upload** takes that zip or an older `.db` (up to 8 GB on this route; before, the route had the server's 2 MB limit, so most real collections could not be uploaded): it is checked whole (only this format's names, plain photo names, sizes from the zip's directory before unpacking, databases of the right kind), added to the list, then restored. The old Python server's backup zip is refused with a message saying so.
- **Server backup** (`server_backup.rs`, `GET /api/admin/server-backup`, Admin > Storage & Backups > Download server backup): one zip with `server.db` (accounts, sessions, stations, tokens, shares, settings), every user's two databases and photos, and the picture index as the Phase 3 file.
  - Not in it: the card catalog (~270 MB, downloads again), shop prices, the precon cache, users' own backups (they would nest), the previous index, logs.
  - The databases and photos are taken with the maintenance gate held alone (seconds); the index and the zip are written after it is let go. Your data: 51 MB in 6.5 s (debug build), most of it after writes resumed.
- **Restore of a server backup is offline:** `card-server --data-dir <empty folder> restore-server-backup <zip>`. It takes the folder's instance lock, refuses a folder that already holds a server (`server.db` or users), checks everything (names, user ids, photo names, sizes, every database, the index file) before putting anything in place, then imports the index. A restore from the admin page over a running server is not offered.
- **Maintenance gate** (`maintenance.rs`, `AppState::maintenance`, a `tokio::sync::RwLock`):
  - Shared by every request that changes something (middleware on non-GET routes), the capture worker per job, the photo pruning and the scheduled backups.
  - Held alone by a restore and by the server backup's snapshot; they give up with 503 after 60 s.
  - Routes that take it themselves are exempt: the restores, the station upload (it holds it only while saving and queueing, not during its wait of up to 2 minutes for the answer, which would hold back everything queued behind a waiting backup), and the picture index import.
- **Instance lock** (`instance.rs`): `data/server.lock` (`flock` through `File::try_lock`), taken in `main` before anything is opened. A second server, or a restore into the folder, exits with "Another card-server is already using the data folder … (process N)". The lock goes away with the process however it ends.
- **Tests:** `tests/backups.rs` (12) and one in `tests/station_captures.rs`:
  - a user's backup round trip (both collections, photos, a connection left open across the restore, taking the restore back);
  - older `.db` backups; a download restored on another server; refused upload files; pruning of automatic backups;
  - the instance lock (library and binary);
  - a server backup taken while the server runs, restored into an empty folder: same logins (and sessions), collections, Arena collection, photos and index;
  - refused server backup files; writes waiting for a restore and a restore waiting for writes;
  - scheduled backups only on a change, and their rotation; a backup over 2 MB downloaded and uploaded through the routes;
  - from the station's side: a capture is neither saved nor queued while the gate is held, the worker reads nothing then, and a capture waiting for its answer doesn't hold a backup back.
  - Mutation-checked: without the gate's middleware, the worker's or the upload's guard, with the upload's guard held through the wait, with the restore route not exempt (it deadlocks), with a file-swap restore, with plain file copies instead of `VACUUM INTO` (`server.db` came out with no users table: its data was still in the WAL), without the unchanged check, or without the upload size limit, a test fails.
- **Keep the server backup file private:** it holds password hashes, live sessions (they work on the restored server) and station tokens.
- **Tried on a copy of your data:** your backup (12,920 cards, 58 decks, 3,970 Arena cards, 33 photos) in 27 ms, downloaded (10.8 MB), uploaded and restored in 65 ms; the server backup restored into an empty folder, and the binary started on it with your account and the full index (117,466 printings, 1,600 backs, 35,707 shields); a second server on it was refused.

## Phase 5: Station stubs and lost toggles ✔ done 2026-12-18

Tried on the Anker PowerConf C200 (`/dev/video2`, focus 300–650) with the station and a server in scratch folders.
- **Keeping the locked focus sharp** (`card-station/src/focus.rs`, run from the capture loop in `scanner.rs`). Measured as legacy does: the card's box scaled to 320 px wide, the variance of the Laplacian, the median of 3 frames.
  - **Focus check every N captures** (`refocus_every`, 0 = off, at most 100): one step (10) one way, kept when ≥ 1.12x sharper, otherwise back, and the next probe tries the other way. A card that changes meanwhile (16x16 thumbnail) decides nothing.
  - **Check before the first card of a scanning run** (when `refocus_every` is on, not within 30 s of a sweep): both ways, up to 3 steps; the card then settles again and is captured. Live: 430 → 420 (1.56x), then the capture.
  - **Sharpness drop** (`refocus_on_drop`, 0–0.9): the last 3 captures all below the ratio × the median of the ones before (8 at least, a median ≥ 600, once a minute at most) → a sweep. Live: the lens moved behind the station's back (`v4l2-ctl`, 416 → 470); captures at 63, 64, 65 against 3459 → sweep → 416.
  - **Drift**: while scanning, a still card blurry for 3 s → a sweep (every 15 s at most). Live: started at 470 (sharpness 60) → sweep after 3 s → captured at 4400.
  - Every job emits the new `focus_value`, so the server keeps it.
  - **The dropper waits for them** (legacy `_release`): a card release (after a capture, after a review, at the start of a run) waits up to 20 s for a check or sweep, queued or running, then only if the same scanning run still wants a card; otherwise "drop the next card by hand". The capture beep (the signal to drop by hand) waits up to 2.5 s for the check that capture started. Without it the next card fell during every probe and spoiled it.
  - **Now on for every station:** the station's defaults (`refocus_every` 10, `refocus_on_drop` 0.35) were stored but did nothing; they now act.
- **Two sweep bugs found on the camera** (older than this phase):
  - The first reading came right after the long move from where autofocus had left the lens: a frame still showing the old, sharp picture won, and the lens locked at 300 with the card a blur. The lens is now parked at the start of the range first.
  - 220 ms after a move a frame still showed the position before (frames queued in the driver, and the lens itself); the lock landed a step off and the probe then disagreed with the sweep. Now 600 ms (`FOCUS_SETTLE_MS`), with frames drained as they come; sweep and probe agree. A sweep takes ~13 s.
  - The sweep measures on the card when one is in view (the centre was the hopper's floor: locked at 440 against the card's ~410).
- **Debug trace** (`debug_trace.rs`): the last 30 frames (640 px) are kept; a dump writes them and the next 20 to `data/debug_frames/<time to the ms>_<reason>/` with `info.json`. Reasons: `waiting` (scanning, no card ready for 2 s) and `card_gone_soon_after_capture`. 30 kept per reason, 500 MB in all. Each capture also sends its whole frame and metadata (corners, sizes, rotation, stable frames, seconds since the previous capture, sharpness, focus), which the server keeps beside the capture. Legacy's `new_card_soon_after_capture` reason is not ported.
- **Controls** (Station settings panel; `station_set`):
  - Fast scan, Debug trace (sent to the station, kept by the server, handed back in the hello);
  - Stop at a card back, Cards all the same way up: kept on the server only and used when that station's captures are read (`ReadOptions`; "the same way" = the upright search only and no upside-down strip retry, legacy `_known_upright`);
  - "Refocus when cards get blurrier than N %"; "Focus check every N cards" (now 0–100, refused outside);
  - Forget Feeder. Test Drop Card was already there.
  - Setting a station that is offline is kept and answers `station_offline` instead of an error.
- **Fixed on the way:**
  - A restarted station lost the dropper, the capture delay and the stability count: the server kept them but its hello answer didn't hand them back. It now hands back every kept station setting.
  - The Scanner page leaked a camera stream each time it refreshed the station list (claim, release, the dropper, these switches): the browser kept the old MJPEG connection open, and after six of them every request to the server waited. The stream of the same station is now kept, and an old one is ended before a new one starts.
- The `card_back` branch in the station's `main.rs` is live since Phase 2 and stays (the gaps doc said dead).
- **Tests:** `focus.rs` (6: probe, check both ways, disturbed, the counts per run, the drop rule, drift), `debug_trace.rs` (2: frames before and after, the waiting dump once, the size cap); `tests/station_settings.rs` (validation, what goes to the station and what stays, Forget Feeder, offline and back in the hello; mutation-checked on the hello); the sample-card test reads with `cards_same_way`.
- **Checked live as well:** the sample card upside down, uploaded through the station route: read with "cards all the same way" off, "no card matched" with it on (so the setting reaches the reader). Every new control clicked in headless Chromium: saved, shown, and still shown after a reload.
- **Untested:**
  - stop at a card back turned off, on a real card back (no picture of one; the code path is one `if`);
  - fast scan off with a real review;
  - anything with a feeder dropping cards, including the release waiting for a focus check (no feeder here);
  - the `card_gone_soon_after_capture` dump (it needs a card taken away within 2 s of its capture).

## Phase 6: Other collections, buy list, trade receives, sale picture ✔ done 2026-12-18

Ported from legacy `core/others.py`, `server/others_api.py`, `core/trades.py` (`receive`, `set_receive_quantity`), `games/mtg.py` (`import_rows`, `_collection_rows`) and `static/js/collection.js`; the cases of legacy `tests/test_others.py` are ported in `tests/others_buylist_receives.rs`.
- **`others.db` per user** (`src/others.rs`, `users/<id>/others.db`), the legacy schema as it is: an adopted legacy file opens unchanged (tested with a legacy file and its JSON snapshots). Its ids are never taken by a collection route.
- **Import** (`POST /api/others/import`, JSON `{name, csv, filename, replace}`, up to 64 MB): Moxfield, ManaBox, Archidekt, and this app's own files (legacy's "Card Scanner" columns and this server's export). This server's export has ManaBox's columns too, so it is detected first (else its Finish was lost). Cards are found as legacy did: the file's Scryfall id, then set + number as written, then written another way, then the exact name, each only when it is the card the row names. Prices come from the price source chosen. Conditions map to this server's names (Lightly/Moderately/Heavily Played, Damaged); `etched` is kept. A name in use is refused unless replacing; a replacement with any row left out is refused whole. An app file's row not in the card data is kept as written. **Speed:** the card data has no index on set, number or name, so the first version (a lookup per row) took 5 min 9 s for a 6,467-row Moxfield export of the collection; the file is now matched against one pass over the card data (1.7 s, debug build, the same rows). The file is read on a blocking thread outside the maintenance gate, which is taken only for the write.
- **Browse, receive, buy** (`/api/others`, `/{id}`, `/{id}/cards`, `/{id}/receive`, `/{id}/buy`); **buy list** (`/api/buy_list` get/delete `?seller=`, `/{row}`, `/export/{fmt}?seller=`). Copies are capped at what the seller has; the list and trades keep a snapshot, so deleting an import changes neither.
- **Trade receives** (`trade_receives` in `collection.db`, new table, nothing migrated): `PUT /api/trades/{id}/receives/{row}`. The trade's fingerprint now covers what it receives (a confirm shown before a receive changed is refused). A trade that only receives can be confirmed; confirming adds nothing to the collection. The same open-trade name rule as giving (any case = the same trade).
- **Exports in every format** (`src/card_csv.rs`: Card Scanner CSV, Moxfield, Archidekt), shared by the collection, the buy list and both sides of a trade (`/api/trades/{id}/export/{fmt}?side=receive`). The collection export writes the same bytes as before (pinned by a test). The old `/api/trades/{id}/export` stays.
- **Backups:** `others.db` is in a user's backup (made, fingerprinted, restored, downloaded, uploaded) and in the server backup (`USER_DBS`). A user with only an import is backed up by the schedule; a buy-list change counts as a change. A backup made before this leaves the live `others.db` as it is (as Arena).
- **Sale picture** (Trades > an open trade > Sale Picture…): the legacy canvas port: 3 × 3, the trade's scans (newest ticked), a click turns a card, 2048 px or full size, three backgrounds, Download / Download all. A card without a scan shows Scryfall's large picture, captioned "stock picture".
- **Scans now belong to their entry** (needed for the sale picture, as in legacy): a capture added to the collection (direct add, the tray committed, or a review approved into the collection) is linked in `inventory_captures`, in the order scanned; Undo takes the link of the copy it removes. **Linked photos are no longer pruned** after 30 days (retention now prunes only photos no entry, tray or review row names; the "Keep photos N d" setting's tooltip says so). Disk use and backups now grow with the cards scanned: the user's call whether to keep this or go back to pruning them (the sale picture then shows Scryfall's picture for older cards). Not ported: legacy's trimming of an entry's scans to its quantity when copies are removed. Only scans whose file is on disk are offered: the live collection holds 9,958 links from the old server, most of whose photos are not in this data folder; those cards show Scryfall's picture.
- **UI:** Trades > Others' Collections (import, list, browse with search/sort/pages, Receive / Buy with a copy count) and Buy List (by seller, steppers, export all or one seller, empty); open trades show "You give / You receive", a receive stepper, both export selects, and the confirm dialog says received cards are a record only. History lists both sides.
- **Tests:** `tests/others_buylist_receives.rs` (9), a backup test in `tests/backups.rs`, and in `tests/station_captures.rs` a real card through the station route linked by a direct add and by an approved review. Mutation-checked: the server-backup list, the fingerprint input, receives in the trade fingerprint, the receive-only confirm, this server's export detection, the pruning of linked scans, the missing-file filter, both station-route links.
- **Tried on a copy of the live `data/` layout:** it opens, row counts unchanged (6,427 entries, 12,920 cards, 9,958 scan links), `trade_receives` added.
- **Checked live:** headless Chromium on a scratch server (a copy of the card data): a Moxfield file imported (the unknown row said), searched, 3 received into a new trade and 9 asked to buy (4 kept: all Sam has), a card given in the same trade, the receive stepper to 4 and back, the receive side exported, the sale picture drawn from the scan and with Scryfall's picture (canvas still saves: CORS fine), turned and downloaded, the trade confirmed (the collection lost only the 2 given), the history, the buy list's stepper and seller export, and the import deleted with the buy list kept.
- **Untested:** a real ManaBox or Archidekt export file (written from their known columns, as legacy's was); the sale picture with more than nine cards ticked (its pages and Download all); legacy's surge foil exports as foil (unit-tested only).

## Phase 7: Deck features ✔ done 2026-12-18

Done as listed below the line; what it came to:
- **`src/recommendations.rs`**: EDHREC (a commander's cards, a pair's redirect followed), Archidekt (popular by commander / format / card, a deck by id), Moxfield (popular by format, a deck by id). One reqwest client, one request at a time per site, 1 s apart; `data/web_cache.db` with legacy's schema and file (zlib bodies, 90-day and 200 MB pruning, a 404 remembered), shared by all users (public data), in no backup and outside the change fingerprint. A failure is `Unavailable`: a 502 naming the site, never a 500. A pasted deck address only gives the deck id: the request always goes to the site's own host. Site addresses and the spacing are fields of `AppState.recommend`, so tests point them at a stand-in.
- **Suggestions** (`GET /api/decks/{id}/suggestions`): by category, each card with inclusion %, synergy, the copies owned in the deck's collection (paper or Arena), its price (paper) and the user's other decks playing it; the deck's own cards and cards the card data doesn't know left out. Names are matched by front face, letters and digits only (double-faced cards, accents). EDHREC names adventure, modal and transforming cards by their front alone (226 of the 9,177 names in the old server's cached pages): a name not found whole is looked up as the front of a two-part card (`CardsDb::lookup_by_front_names`, one query); the first version dropped those silently.
- **"Used by another deck"**: every card of `GET /api/decks/{id}` (and a share's deck view) carries `elsewhere` (`[{deck_id, deck, quantity}]`): decks of the same kind only, a commander deck's side board (cards being considered) not counted. `card-mcp`'s `get_deck` passes it on as `also_in_decks`.
- **A deck from a URL**: `POST /api/decks {url, kind?, name?, format?}` and `POST /api/decks/{id}/import {url, replace?}` (a pasted list as before). Name and format from the site (an unknown format: commander when it has one, else legacy); boards as legacy (the maybeboard is the side board of a commander deck, left out of a 60-card one); the site's printing kept when it is the card; names the card data doesn't know kept as written and listed. Resolved with one name lookup and one id lookup. The site is asked outside the maintenance gate (both routes exempt), which is taken for the write only; made and filled in one transaction.
- **Arena** (`GET /api/decks/{id}/arena`): the deck as Arena's Import takes it (names only, two-part names as Arena writes them; cards not on Arena or unknown left out and named; a commander deck's considered cards not written), and the check: copies held (basic lands free), cards to craft by rarity, wildcards needed beside those of the last import. **Fixed on the way:** the Arena export wrote paper set codes and kept cards not on Arena; it is now this same text. An Arena deck's basic lands count as owned on the deck page and in the list (as legacy), so its missing count agrees with the check.
- **A commander deck's side board is "being considered"** (legacy's rule, now everywhere): not in the card count, owned / missing, value or buy list, and not checked for copies, colour identity or legality; the old "Commander has no sideboard" warning now says how many are considered. Needed because an imported maybeboard lands there. None of the live decks (58) had a commander-format side board, so nothing shown for them changes.
- **What can I build?** `GET/POST /api/decks/ideas/{commanders|card}`: background runs per user and kind (one user never reads or stops another's; in memory, a restart forgets them), polled, `{"stop": true}` keeps what was found. `commanders`: owned cards that can lead a deck, by the share of EDHREC's cards owned weighted by inclusion; `card`: Archidekt's decks playing a card in a format, by the share owned. The precon scoring stays as it was. `GET /api/decks/popular?deck_id=|format=`.
- **`card-mcp`**: `suggest_for_deck` (`owned_only`, `per_category`), `also_in_decks` on `get_deck`, the instructions text.
- **UI:** the deck page's Suggestions (owned-only filter, add with +), Popular Decks (a new deck from one), Arena… (text to copy or download, wildcards needed / held, the craft list, what was left out), Import with a URL (and Replace), "also in" marks on the rows; the gallery's + From URL; What Can I Build? has tabs for precons, commanders and decks with a card.
- **Tests:** `tests/deck_ideas.rs` (7) against a stand-in serving real answers trimmed from the old server's web cache (`tests/fixtures/web/`; usernames replaced): an EDHREC page with a double-faced card and accented names, Archidekt decks with a commander, a maybeboard and double-faced cards, a search by card. The Moxfield answers are written from legacy's parser (no real one was cached). `card-mcp/tests/mcp_stdio.rs` gained `suggest_for_deck`. Mutation-checked: front-face names, the considered side board (totals and legality), both import branches under the gate, the commander side board in `elsewhere`, Arena basics (page and check), the maybeboard, cards not on Arena, the deck's own cards in suggestions, the write gate and its exemption, the cache store, the pair redirect, the spacing.
- **Checked live** on a scratch server (a copy of the card data, its legacy user tables dropped): EDHREC (Atraxa: 47,510 decks, 288 cards), Archidekt and Moxfield popular decks, decks from a real Moxfield and a real Archidekt URL (75 cards each, none unknown), a private/unknown Moxfield deck refused with the reason; then the page in headless Chromium: suggestions (filter, add), popular decks, the Arena window, import from a URL with Replace, From URL, "also in" marks (15 between two paper decks, none across kinds), the commanders run.
- **Not done (gaps):** EDHREC's average deck (legacy `average_deck`, a deck source `average`); the MTGJSON precon list, its covers and "I own this precon" (✔ Phase 8, covers not); `/api/inventory/suggested` (dropped in Phase 8: never called).
- **Untested:** a partner pair against the real EDHREC (no redirect was cached; the stand-in's follows legacy's handling); in the browser: Popular's "New deck from it", "+ New Deck Around It", Stop, and the card tab; the `card` run and popular decks against the real Archidekt search by card (legacy noted it can take half a minute the first time; the timeout is 45 s); a commanders run over a large collection (one EDHREC request per legendary creature, 1 s apart: some minutes the first time).

Legacy reference: `core/recommendations.py` (EDHREC, Archidekt, Moxfield; `_get` cache + 1 request/s throttle, `Unavailable`), `server/deck_ideas_api.py`, `server/decks_api.py` (`deck_suggestions`, `deck_arena`, `resolve_entries`).
1. A `recommendations` module: a reqwest client, a disposable cache in `data/web_cache.db` (never backed up), a per-site throttle, and failures that map to "unavailable", never a 500. Never call it from the scanning path.
2. `GET /api/decks/{id}/suggestions`: EDHREC cards for the commander, marked owned / not owned.
3. Deck ideas kinds `commanders` (which commanders the collection builds) and `card` (decks using a card), plus popular decks; keep `precons`.
4. Deck import from a Moxfield or Archidekt URL (`ImportDeckReq.url`).
5. `GET /api/decks/{id}/arena`: an Arena deck's wildcard cost by rarity (basics free) against the wildcards held.
6. "Used by another deck" in `get_deck` (owned copies already allotted to other decks). Then `card-mcp` can read it instead of computing it.
7. `card-mcp`: add `suggest_for_deck`. Update the server instructions text, and test with a stand-in API as the existing tests do.
8. Tests run against canned HTTP responses; no real network in tests.

## Phase 8: Smaller collection and station gaps ✔ done 2026-12-18

Done as listed below the line, except item 5; what it came to:
- **The [grep] items confirmed.** `capture_copy` is a real gap (legacy kept a 1200 px copy of each capture in `captures_full/`; Rust writes none) but see item 5. `/api/inventory/suggested` is **dropped**: no page of the old server ever called it. "I own this precon" was missing, and so was the precon list behind it: Rust had only 8 hand-written lists and never fetched MTGJSON.
- **Send a collection copy back to review** (`POST /api/collection/{id}/to-review {capture?}`, `GET /api/collection/{id}/scans`): the copy whose scan the page showed (the newest without one; a repeat finds that copy gone: 409; no scan: 400; its picture gone from disk: 400; held by an open trade: 409) leaves the entry and waits in review with the entry's printing as the suggestion, in one transaction (legacy needed a transfer/confirm dance across two databases). Unlike the plan said, the capture id is **not** carried: the item gets one of its own (`back-…`), so a station asking about its old capture (`…/sync`, DELETE) can't find and delete a card that is now only in review. A direct add's history row in `scan_tray` goes too (Undo would otherwise take the copy twice), and the newest batch the copy came in with gives it up (that batch's undo takes no copy it didn't bring). Paper only (the Arena collection is never scanned).
- **Scans on share links**: a new opt-in, `show_scans` (a column of `share_links`, default 0: every link made before shows none; tried on a copy of the live `server.db`, whose `share_links` was empty: see the fix below). When on, each shared entry names its newest scan and `GET /api/share/{token}/captures/{file}` serves it; only files linked to a collection entry (never review, tray or frame pictures), only for a link that includes the collection, else 404. The share form's Scans box; the shared card window shows the scan.
- **Station rename / forget**: `PATCH / DELETE /api/stations/{id}` (an admin, or the owner of a personal station; someone else's personal station is 404, a shared one 403 for a member). A rename is kept over the name the station sends (`renamed` in its settings); an empty name gives the naming back to the station. Forget removes the record **and its capture records**: unlike legacy, the cards it scanned stay in the trays and review queues (on a shared station they may be other users'). The capture records must go: any valid token can register a station id that has no record, and the records name the workspace each capture went to, so the next holder of the id could have followed, and deleted through `…/sync`, the previous user's cards (found in review before the commit, tested). Its capture counter stays (numbers never reused). Refused while the station is connected (409: turn it off or revoke its token; it would come back) or has captures still being read (409). Buttons on the Scanner page and in Admin.
- **Printed precons (MTGJSON)**: `GET /api/precons?q=&format=`, `GET /api/precons/{file}` (its printings, copies owned), `POST /api/precons/{file}/own {name?, location?}`. Legacy's precon kinds and formats; the list fetched at most weekly, a deck file once (`Recommendations`, the Phase 7 cache and spacing). A printing by MTGJSON's Scryfall id when it is the card, else set and number, else the name; the box's finish when the printing has it (else the nearest). "I own this precon" adds the cards Near Mint at the location as one batch (`precon-…`, undoable) and makes a paper deck of them, in one transaction under the gate (MTGJSON asked before, outside it). The "What Can I Build?" window's Printed Precons tab.
- **Fixed on the way:** the share form's default scope (`collection_and_decks`) was refused by the server, and the page showed no error: no share link could be made from the page with its default choice. The form now sends `collection+decks` (the old spelling is accepted too) and shows a failure.
- **Tests:** `tests/collection_review_share_stations.rs` (5) and `printed_precons_and_owning_one` in `tests/deck_ideas.rs`, against MTGJSON answers trimmed from the old server's cache (`tests/fixtures/web/mtgjson_*`). Mutation-checked (20, all caught): the capture records on forget, the refusal while captures are being read, the precon gate's exemption (the deck's page dropped from the cache first), the history row, the batch, the exact copy, the scan on disk, the own capture id, the share's file check / opt-in / scope / list, the rename kept, personal 404, shared admin-only, the precon gate, finish, printing by id, batch.
- **Checked** on a scratch server in headless Chromium (15 checks): the entry window's scan and Send Back to Review, no scan box on Arena, a share link with Scans and the scan on the shared card, rename and forget on the Scanner page (its review item stays), the real MTGJSON list (1,480 precons) and First Flight owned (100 cards, its deck opened).
- **Not done:** item 5, the high-res copy: Rust's `captures/` already keeps each capture at about 1000 px (200 to 280 KB, measured on the live data), so a second "large" copy would duplicate it; what Rust lacks is the reverse, a small thumbnail for lists. Left for the user to decide. A ranking of the printed precons against the collection (legacy's `precons` run, one request per deck) is not ported: the tab looks precons up one at a time; the 8 hand-written lists keep their own tab. No "new deck from it" without owning it.
- **Untested:** forgetting a connected station (the 409) is not in a test (no live station socket in that test file); the rename / forget buttons in the Admin table (the Scanner page's were driven).

First confirm the **[grep]** items (`capture_copy`, `/api/inventory/suggested`, `/api/precons/{file}/own`).
1. `POST /api/collection/{id}/to-review`: send a collection entry back to review. It needs its photo row; carry the `capture_key` along (Phase 2).
2. `GET /api/share/{token}/captures/{file}`: serve only photos of cards in the shared collection, and only when `show_*` allows it (`ARCHITECTURE.md` §5).
3. Station rename / forget: `PATCH` / `DELETE /api/stations/{id}` (admin, or the owner).
4. Mark a precon owned (add its cards to the collection as one batch, so batch undo works).
5. Keeping a high-res copy of each capture (`capture_copy`), if wanted. `captures_full/` already exists.

## Phase 9: Vision AI management ✔ changed 2026-12-18

The user is phasing Vision AI out of scanning and asked for a button instead; what it came to:
- **Scanning never sends a picture to an AI any more**: the automatic "stage 3" fallback in the capture path is gone; a card the local reader can't name waits in review.
- **"Search with AI"** on the review screen (`POST /api/review/{id}/ai`, shown when `GET /api/scan/state` says `ai_search`): that one picture goes to the provider the admin chose; its guess fills the search, the card it names is offered as a candidate (never approved by itself), with a warning when the picture index sees another card. A provider's failure is a 502 with the API key masked (a Gemini error carries its URL, key included). Exempt from the write gate (writes nothing, can take seconds). The admin card is now "Search with AI", off by default.
- **Dropped:** the rest of this phase (per-provider keys, model lists, Ollama discovery, the editable prompt). The single saved key is still never sent to the browser.
- **Tests:** `search_with_ai_only_when_asked` against a stand-in OpenAI: not offered / refused when off, no request while scanning, one per press, the key masked (mutation-checked).

The original plan:

Legacy reference: `core/api_keys.py`, `core/prompts.py`, `server/ai_events.py`, and the `/api/ai_*` routes.
1. Per-provider credentials. Store them masked and never send a full key to the browser; the UI can only replace or remove a key.
2. List the models per provider; discover local Ollama models (`/api/tags`).
3. Editable prompt with "test on a capture" and "reset to default". Store it in server settings; keep `MTG_PROMPT` as the default.

## Phase 10: Operations ✔ 2026-12-18

What was done:
- **Log files** (new crate `card-log`). Each program writes size-capped files with fixed names in its log folder, 5 MB each plus two older parts (`.1`, `.2`), whole lines only and no colour codes:
  - the server writes `data/logs/app.log` (INFO and up) and `errors.log` (warnings and errors);
  - the station writes `station.log` in its data folder.
  - The files open only after the program holds its folder's lock, so a refused second copy never writes into the running one's logs. A restore, or `--quit`, prints only.
  - A panic is appended to `crash-server.log` / `crash-station.log`, with the time, version, thread, place and backtrace, and then handled as before. It is tested in a child process. Backups already leave `logs/` out.
- **Support file** (admin: "What goes in?" then "Download support file"; `GET /api/admin/support` previews it, `GET /api/admin/support/bundle` downloads it; `support.rs`). It is ported from legacy `core/support.py` and its tests, with the same three rules:
  1. Only what is named goes in:
     - files: `manifest.json`, `server.json` (the old diagnostics JSON), `settings.json`, `stations.json` and `databases.json` (sizes and row counts per database, the server's and each person's, opened read-only);
     - logs from a fixed list, the newest 2 MB of each.
  2. Secrets are removed by their exact value, read from `server.db`:
     - password hashes, session hashes, share tokens, station and API token hashes, station sync keys, and any `*key*`/`*token*` field in the settings;
     - secret environment values.
  3. Secrets are also removed by shape. The shapes are the legacy ones (`sk-…`, `AIza…`, auth headers, URL logins and queries), plus 64-hex tokens (the database keeps only their hashes, so a raw token in a log is known by its shape alone), `/share/<token>` paths and `sync_key`. The finished zip is then searched for every value, and if one survives there is no file.
  - New with workspaces: people appear as `person-1`, `person-2` (usernames, display names and ids are all replaced), and logins, tokens and links are only counted.
  - Addresses, MACs, this computer's name, the home folder and the data folder become aliases, as in legacy.
  - What still shows: card and camera names. A station named after the computer shows as `host-1`.
  - The environment: only the variables the server reads, each as set or not.
  - A plain password can't be removed by value or shape: the server keeps only its hash, and never logs one.
  - The station writes its log in its own folder, so the server's support file includes it only when both run from the same data folder.
- **Requests from other web pages** (`origin.rs`, outermost layer, as legacy `access.py`):
  - A request that changes something and carries an `Origin` other than its `Host` (or `X-Forwarded-Host`) is refused with 403. So is `Origin: null`.
  - So is any `/api/` request the browser marks `Sec-Fetch-Site: cross-site`, and the station socket opened by another page.
  - The `SameSite=Lax` cookie alone let in another program on the same machine (another port); this closes that.
  - Clients that send no Origin (stations, the phone, API tokens, `card-mcp`) pass, and so does a link into a share page.
  - Behind a reverse proxy that rewrites `Host`, the proxy must send `X-Forwarded-Host`; otherwise every browser write is refused.
  - **Open decision:** legacy also checked the Host name itself, against DNS rebinding; that is not ported. A rebinding page gets no session (the cookie is bound to the server's own address), but it can still reach the routes that need none: login, and bootstrap before the first admin exists.
- **Not done:** storage compress. `captures_full` is empty, so there is nothing to compress; it belongs to the open photo-size question.
- **Tests:**
  - `card-log` unit tests: rotation, the crash log, and the panic hook in a child process.
  - `support` unit tests: the legacy cases, plus tokens and people.
  - `origin` unit test.
  - `tests/operations.rs`:
    - every kind of secret is planted in the databases and in a log line, and none appears in any file of the zip; members are refused;
    - a foreign POST is refused and writes nothing; same-origin and no-Origin requests pass; a cross-site API read is refused; a share link from another site and a station upload pass.
  - Mutation check: 13 mutants, all caught.
  - Tried on a scratch copy of the local data with the release build: logs written, the bundle with no hash, token, id, name or home folder in it, 403/403/200 over real HTTP.

The original plan:

1. Log files: a `tracing-appender` rolling file in `data/logs/` (app + errors), alongside stdout. Add a panic hook that writes `crash-server.log`, with the same pattern in the station.
2. Support bundle (admin): a preview, then a zip of plain text. Include the build, OS, safe settings, stations, per-user row counts and the tails of the logs. Leave out keys, tokens and password hashes. Port the legacy allow-list from `core/support.py`.
3. Storage compress (legacy `storage_compress`: re-encode old capture photos), if wanted.
4. An Origin / `Sec-Fetch-Site` check on state-changing `/api/` requests (legacy `access.py`). Exempt the station and API-token routes.

## Phase 11: Docs, dead code, packaging ✔ 2026-12-18

- **Legacy `docs/FEATURES.md` read in full** and every item checked in the Rust code: the findings are `PORTING_GAPS.md` §9. Most items the audit had not named were present. Missing, and fixed here: an entry's copies split and merged; the build stamp. Missing, and planned: the review workspace (Phase 13), the `Secure` cookie (open decision 13). Not ported: `reading_report`.
- **Some copies of an entry** (`PATCH /api/collection/{id}` `split_quantity`; the entry window's *Copies to change*): `CollectionDb::move_copies` moves N copies to the entry with the new key (a matching entry takes them, else this one changes when all move, else a new one), with the newest N scans, their batches (an undo of that batch now finds them where they are), and drops their "added" history (its Undo would take from the wrong entry). Copies held by an open trade can't be split off (the database's trigger is the second guard). A single edit that makes an entry the same as another now merges instead of a 409, and the **bulk edit's merge kept no scans or batches** (the cascade deleted them): it uses the same helper. One transaction.
- **Build stamp** (`card-log/build.rs`): the commit, its date and "+changes" for a modified tree, or `CARD_BUILD` (the Dockerfile takes it as a build argument), or "unknown build"; in the first log line, the crash log and the support file.
- **Docs:** `FEATURES.md`, `INSTALL.md`, `TEST_CASES.md` (each case with the test it stands on, or "no test" / "never"); `ARCHITECTURE.md` (the real data layout, the new crates, the cross-cutting rules; the roadmap of the first port dropped); the README links them.
- **Dead code:** `web/templates/` and `web/static/` deleted (nothing referred to them; the sale picture was ported in Phase 6). The favicon moved to `web/app/` and is now served (the pages had none). The server's compose file no longer mounts `scanned_cards/` (unused).
- **Scripts:** `scripts/fetch-ocr-runtime.sh` (the Dockerfile's model and runtime fetch for a native run; tried: byte-identical to the working `models/runtime/`), `scripts/backup-data.sh` (tried on a copy: three runs, two kept, databases intact with the same counts, photos identical, mode 700), `deploy/systemd/card-server.service` and `card-station.service` (**never run**).
- **Tests:** `copies_split_and_merge_with_their_scans` (split, merge, out of range, bulk merge keeps scans, trade-held copies), the favicon routes, the foil marker and dash (`identify.rs`). Mutation-checked: scans, batches, history, tags, the split amount, the order of scans, bulk through the helper, the dash (all caught; the trade check is backed by the trigger).
- **After the review of the phase:**
  - A copy moved to another finish or printing kept the old price: the page always sends the price it showed. Now the page sends a price only when it was edited, and the server ignores an unchanged one when the finish or printing changes (test, mutation-checked).
  - **Prices didn't follow a card data or shop price update** (legacy did): both now reprice every collection under the write gate, from the buttons and the schedule (`start_catalog_update`, `start_price_update`), in one transaction per collection. An entry the new data can't price keeps its price (it used to be wiped); only a change of source clears it, as legacy. A typed price lasts until the next update (legacy had none). Scryfall's address is a field of the updater, so the test uses a stand-in. After an update the picture index is extended only when one exists: the first build (hours) stays the admin's button. Test, mutation-checked (both).
  - `FEATURES.md`'s labels say what stands behind each line: a test, live, code only or never.
  - The compose files pass `CARD_BUILD` to the build.
- **Tried:** *Copies to change* in headless Chromium on a copy of the real collection: 3 of 24 copies to foil (a new entry at the foil price), then back (one entry of 24, the scans with it); totals (12,920 copies, 9,958 scan links, 6,427 entries) unchanged, no script errors. A server started on a `backup-data.sh` copy: the same collection, a photo byte-identical, the session valid.
- **Found:** none of the 9,958 scan links in the live collection has its photo in `data/` (it holds 33 photos, none linked). 1,226 are in the legacy checkout's `data/captures/`; the rest presumably on the legacy server. The links are intact, so copying the files in brings them back (PORTING_GAPS §9).
- **Built:** both Docker images (server and station) from this tree; the server image started and logged the build passed in.
- **Untested:** the systemd units.

The original plan:

1. Read legacy `docs/FEATURES.md` **in full** (the audit only skimmed it) and add anything missed to `PORTING_GAPS.md` / this plan.
2. Write `docs/FEATURES.md`, `docs/INSTALL.md` and a test-case list for the Rust version. Mark what was measured and what was never tested.
3. Delete `web/templates/` and `web/static/` **after** Phase 6 has lifted the sale picture; check nothing else still references them.
4. Optional scripts: backup, deploy/start + systemd units.

## Phase 12: Standalone desktop program ✔ 2026-12-18

- **`card-server --app`** (`program/`): data in `~/.mtg-scanner/data` (or `MTG_SCANNER_HOME`); 127.0.0.1, or 0.0.0.0 once an admin turns Network access on (saved, from the next start); the first free port of 5000–5010; the browser opened (`--no-browser`); a second start opens the browser on the running one (the lock file now holds the pid and the address); `--quit` (also on a server); `--no-tray`, `--no-station`, `--station-setup-port`.
- **This computer's station** (`program/station.rs`): `card-station` beside the binary (`CARD_STATION_BIN` for tests), started with `--server http://127.0.0.1:<port> --no-tray --no-browser`, `MTG_SCANNER_HOME` = the program's home (its settings and `station.log` in the same `data/`, so a support file holds its log; its captures in `station_captures/`), and a **shared station token minted at every start** (the previous one revoked; passed in `SCANNER_STATION_TOKEN`, never on the process list). Restarted after 1 s, doubling to a minute (a minute's run resets it); SIGTERM then a kill after 5 s on stop; `PR_SET_PDEATHSIG` so a killed program takes it along; a station left by a program that died hard is stopped first.
- **Tray** (`program/tray.rs`, ksni): Open, Camera Settings, the station's state (followed every 2 s), Restart, Quit. Without a tray host it runs without one.
- **Admin > Program** (`GET /api/program`, `POST /api/program/{quit,restart,network-access}`; admin, browser session only; **404 on a server**): the address, on the network or not (with the address a phone uses), the data folder, the station's state, Network access, Restart, Quit.
- **Restart** re-executes the binary in the same process after a clean stop (an AppImage stays mounted; the lock is released on exec), with `--no-browser` (the open page reconnects).
- **A stop has a 5 s deadline:** a page's event stream (`/api/events`) is a response that never ends, and a stop waited for it **forever, on a server too** (`docker stop`, Ctrl+C with a page open). Found by the test.
- **First-start banner** (admins): no card data → *Download card data*, with the failure shown; no picture index → where to build or import it.
- **Found in the trial: the card data no longer downloaded at all**, on a server too: Scryfall's bulk description now names only `jsonl_download_uri` (gzipped JSON Lines). Read as legacy does (that first, else `download_uri`), gzipped or not, lines or an array (`scryfall::parse_bulk`, a unit test; the stand-in Scryfall serves today's form).
- **Packaging:** `scripts/build-appimage.sh` → `dist/Card_Scanner-<arch>.AppImage` (52 MB): both binaries, ONNX Runtime with the WebGPU plugin, the OCR models, corner_net, foil_net, `config.yaml`; `packaging/AppRun` (`card-server --app "$@"`), `mtg-scanner.desktop`, `mtg-scanner.svg`. The station-only AppImage stays.
- **Tests** (`tests/program.rs`, the real binary on a temp home, no browser, no tray): this computer only (not on the machine's network address), a login asked, a second start leaves, Admin > Program, Network access saved, **Restart in the same process with Network access applied**, `--quit` with a page's socket and event stream open (mutation: without the deadline it never stops); the routes 404 on a server; a stand-in station: its options, home and token (a shared token of this server, not on the process list), started again after a kill, stopped (SIGTERM) by Quit, gone when the program is killed, a new token each start with the old revoked.
- **Tried:** INSTALL.md section 0 (from outside the checkout on a scratch home: models from the AppImage, the webcam opened by the program's station, card data downloaded, two captures read, Restart and Quit from the page, `--quit`, nothing left behind). **Not tried:** the browser opening, the tray's menu, a real card, Network access from another device, the program on a computer with no Rust checkout.
- **After the review of the phase:** the station's setup page listened on every address (`SCANNER_SETUP_HOST` unset): the program now sets 127.0.0.1, 0.0.0.0 only with Network access (test). A stop's 5 s deadline waits for a write or restore under way (the write gate) before it stops (code only). The program's earlier station tokens are deleted, not left revoked. The server logs which signal stopped it. The AppImage built as INSTALL says names its commit (from git when `CARD_BUILD` is unset).
- **Not done of the plan:** item 6's "scanning says what's missing": only the admin's banner says it (a capture without card data goes to review as "No card matched"). `restore-server-backup` through the AppImage: the folder it aims at checked, a restore not run there (it was tried on a server earlier: FEATURES.md §4, Backups).

The original plan:

**Decided (2026-12-17):** keep a desktop / AppImage program for standalone use: one computer with a webcam, no
separate server. The house setup stays server + stations (Docker). Both are the **same `card-server` binary**: the
standalone is a launch mode, never a fork, and anything only it needs sits behind that mode or in `packaging/`.

Legacy reference: `server/program.py` (`--app`, `--no-browser`, `--no-station`, `--quit`, `network_access`,
`listen_host`, `start_station` / `stop_station`, `restart_program`, `quit_program`, `exec_again_if_requested`),
`packaging/AppRun`, `scripts/build-appimage.sh`, `templates/_program.html`.

1. **Launch mode `card-server --app`** (`crates/card-server/src/main.rs`):
   - Data goes in the user's folder (`~/.mtg-scanner`, or `MTG_SCANNER_HOME`), never inside the AppImage.
   - Opens the browser at the local URL (`--no-browser` turns this off).
   - Starts this computer's station (below; `--no-station` turns this off).
   - `--quit` stops a running instance.
   - Uses the Phase 4 instance lock: a second start just opens the browser on the running one.
2. **Who can reach it.** It listens on `127.0.0.1` by default. A **Network access** switch in Settings (saved, takes effect on restart) makes it listen on `0.0.0.0`, so a phone or a second station can connect. The server (Docker) mode is unchanged and always listens on the network.
3. **User workspaces, same as the server** (decided 2026-12-17: per-user workspaces are one of the redesign's changes and apply to the standalone too):
   - There is no automatic sign-in and no loopback bypass. `AuthUser` works exactly as in server mode.
   - First start shows the normal bootstrap page (create the admin). Other people get their own accounts and workspaces from Settings → Users.
   - Sessions are long-lived, as on the server, so a single-person desktop isn't asked for its password on every start.
   - Network access only changes who can *reach* the login page, never who is signed in.
4. **The station beside the server.** The server spawns `card-station` as a child process:
   - Point it at `http://127.0.0.1:<port>`.
   - Give it a station token. A **shared** station token (decided) created automatically, so any signed-in user claims the camera with "Use station" as on the server.
   - Stop it when the server quits, and restart it if it crashes (with a backoff).
   - It is not a thread inside the server: the station keeps its own V4L2/ONNX setup and its offline upload queue, and the server never opens a camera.
   - The station's own tray icon is replaced by one program tray (next item).
5. **Desktop integration:**
   - One tray icon (reuse `card-station/src/tray.rs` / `ksni`) with Open, station status, Restart and Quit.
   - Settings get a "Program" section in `--app` mode only, with Quit, Restart and Network access. The routes are `POST /api/program/quit|restart|network-access`, admin-only, and exist only in `--app` mode.
   - Restart re-executes the binary after a clean shutdown.
6. **First start:**
   - The card catalog (`cards_database.db`) and the picture index aren't bundled (too big). Settings shows a "Download card data" step with progress (the existing catalog/index update), and scanning says what's missing until it's done.
   - OCR models and ONNX Runtime (CPU + optional WebGPU plugin) *are* bundled, as the station AppImage already does for its own runtime.
7. **Packaging:**
   - `scripts/build-appimage.sh` builds one AppImage holding both binaries (`card-server`, `card-station`), `corner_net.onnx`, `models/runtime/*` (ORT libs, OCR models), and `web/app` (already compiled in).
   - Add `packaging/AppRun` (runs `card-server --app "$@"`), plus `mtg-scanner.desktop` and an icon.
   - Keep the station-only AppImage for extra cameras.
   - A CI build is optional.
8. **Tests:**
   - `--app` with a temp `MTG_SCANNER_HOME`: listens on loopback only.
   - `--app` mode still requires login: an unauthenticated request gets the login page and no data.
   - Program routes return 404 in server mode.
   - Spawning the station starts and stops with the server (use a stub binary in tests).
- **Done when:** on a clean machine (or a fresh `MTG_SCANNER_HOME`), the AppImage starts, opens the bootstrap/login page, creates the admin, downloads card data, finds the webcam, and a scanned card arrives in the tray; Quit stops both programs. Record what was tried in `docs/INSTALL.md`.

---

## Phase 13: Review workspace (found in Phase 11)

Legacy reference: `static/js/scanner.js` (the review workspace, 2026-11-26), `server/scan_events.py`, `core/review.py`.
1. The queue as a strip of thumbnails, Prev / Next that don't delete, the item's reason kept.
2. A zoomed crop of the collector line and the ★ / • marker beside the capture.
3. Several finishes at once (a quantity per finish), a single copy by clicking a finish.
4. The search's Treatment filter and *All printings*.
5. Keyboard shortcuts: `←` / `→`, `1`–`5` (candidate), `F` (finish), `R` (rotate), `Z` (zoom), `Ctrl+Enter` (add).
6. Undo of an approval that puts the review item back with its capture identity.

**Done (2026-12-19):**
- **Server:** an approval takes `finishes: [{finish, quantity}]` (the old `finish` / `quantity` still work), only finishes the printing exists in, each once; one transaction; the photo goes with the first finish; to the scanned cards a row carries its quantity. Its record (`review_approvals`, one row, so it survives a restart) lets `POST /api/review/undo` take back exactly what it added and put the item back with its id, capture id, station, picture, reason and reading. Refused with nothing changed when an entry's quantity is no longer what the approval left (raised, lowered, merged), its photo or finish changed, a trade holds it, or its scanned-cards row was added. `GET /api/scan/state` says what can be undone.
- **Search:** `/api/cards/search` takes `number` (leading zeros ignored) and `treatment` (legacy's eight: `GET /api/cards/treatments`); cards carry `treatments` (Borderless, Showcase, Surge Foil…). The card data download now writes `frame_effects`, `full_art`, `promo_types`; an older download answers "update the card data" instead of every card. *All printings* uses `/api/cards/printings`.
- **Page:** the workspace as in FEATURES.md; one key listener; answers for an item no longer shown are dropped; a scan arriving redraws only the strip.
- **After review:** the picture's candidates come as whole cards (prices, finishes, treatments: a foil-only printing offers Foil only); the card picked by default is fixed whichever answer comes first (set and number as read, else the picture's closest, else the search's first; a hand pick stays); an Undo that can never work is forgotten. Legacy's `surge` finish (140 entries in the adopted collection) is priced as a foil (it was priced as non-foil; no harm yet: those without a foil price fall back alike, and no reprice had run). Tried on a copy of the whole live `data/`: the new table created, a surge-foil card approved and undone, the collection unchanged (6,427 entries, 12,920 copies).
- **Not as legacy:** Prev / Next don't release the station's dropper (as legacy; Delete and Add do). No queue filter by station (legacy's desk filter).
- **Checks:** RD-07..10; mutations: the unchanged-quantity guard, the item's own id, the duplicate finish (each fails the test). Headless Chromium on a scratch copy with six real captures: real key events, a `1` and an `f` typed into the search box stay text, screenshots read.

## Android app follow-ups (in `../mtg-scanner-android`, for later)

The app is to be refactored (user, 2026-12-17). Until then, server work doesn't target it.

- [ ] **Picture index download for the phone's standalone mode** (deferred from Phase 3). Legacy: `stations_api.py` `image_index_download` / `image_index_file`; the app: `reading/IndexDownload.kt`, `ImageIndex.kt`.
  - **Listing:** `descriptor`, `generation`, `count`, `hash_bytes`, `built`, `building{running,done,total}`, `card_data_updating`, and `files[{kind,bytes,sha256,url}]`.
  - **Files:** the hashes and ids as on disk, plus the gzipped `printings` TSV (columns by name: `id set number oracle_id finishes name released_at frame`; deterministic gzip with mtime 0; its URL carries `&version=<sha>`).
  - **Requests:**
    - Range/If-Range against ETag `"<sha256>"`, answered 206;
    - a 409 when the generation or the table changed;
    - station-token auth.
  - The Rust index files are already in legacy's layout, and every table column is in `cards_database.db`. Revisit after the refactor: the new app may want the export zip above instead.

- [ ] **Send `captured_at_ms` with each capture** (epoch ms, when the picture was taken), as `card-station` does since 837937b.
  - Where: `ScannerServer.kt` `sendCapture`, next to `capture_id`.
  - Store it in the outbox item (`Outbox.kt`), so a resend carries the original time.
  - Why: the server's double-scan guard measures between capture times. Without the field it uses the upload's arrival time. The phone waits for each answer and a read takes about 1.4 s, so phone doubles arrive more than a second apart and get through.
  - Test: two uploads of the same card 300 ms apart by `captured_at_ms` → the second is `review` with "photographed twice" in its reason.

## Open decisions (answered 2026-12-18)

1. ~~Server desktop / AppImage mode~~. **Decided: yes**, for standalone use (Phase 12).
2. ~~Other people's collections and the buy list~~. **Done** (Phase 6).
3. ~~EDHREC / external deck ideas~~. **Done** (Phase 7).
4. ~~Support bundle + log files~~. **Done** (Phase 10).
5. ~~Storage compress and high-res capture copies~~. **Decided: port both** (Phase 14).
6. ~~The training / detector tools~~. **Decided: port them to Rust, and improve where it pays** (Phase 15).
7. ~~Bulk merge of an entry a trade holds~~. **Decided: refuse** (as now).
8. **`duplicate_skipped` on the phone:** deferred to the Android refactor. The server needs no change: a duplicate goes to review with its reason, which the current app understands; a new status would only change what the phone shows.
9. ~~Login in the standalone program~~. **Decided: normal user workspaces and login**, no automatic sign-in (Phase 12.3).
10. ~~The standalone's own camera~~. **Decided: shared** (any signed-in user claims it; Phase 12.4).
11. ~~The Host name check~~. **Decided: no** (local network only, no proxy).
12. ~~A station's own support file~~. **Decided: no.**
13. ~~`Secure` on the session cookie~~. **Done 2026-12-18:** added only for a request that came over HTTPS (`X-Forwarded-Proto: https` or `Forwarded: proto=https`); plain HTTP keeps working (`auth::secure_cookie_over_https`, a test, mutation-checked).
14. ~~Photo sizes~~. **Decided: one picture per scan, its size a setting** (Phase 14).
15. ~~EDHREC's average deck~~. **Decided: port it** (Phase 14).
16. ~~Real third-party data in the test fixtures~~. **Decided: replace it with made-up data** (Phase 15).
17. ~~Reverse proxy~~. **Decided: none**; the server stays on the local network.
18. ~~The scan photos left with the legacy checkout~~. **Done 2026-12-18:** the 1,226 linked photos in `~/Projects/scanner-server/data/captures/` copied into the live workspace (after a `backup-data.sh` copy in `~/card-scanner-backups/`); the rest, and the 7,620 high-res copies (`captures_full/`), from the legacy server's `~/scanner-server/data/` (rsync, read-only there, nothing overwritten). All 9,958 links have their file.
