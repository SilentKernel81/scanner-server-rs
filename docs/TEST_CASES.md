# Test cases

What to check, and what each check stands on today. **Auto** names the automated test
(`OCR_PROVIDER=cpu cargo test --workspace -- --test-threads=1`, temporary folders only);
**Live** is what was done by hand on the real program, a real camera or a copy of real data;
**Never** is not tried at all. Priority: **P0** data integrity or a core workflow, **P1**
features, **P2** robustness.

Rules for running them by hand: a scratch server on its own port with its own data folder (a
copy of real data when the case needs it), never the live `data/` or `~/.mtg-scanner-station`;
compare database rows, quantities, scans and batches before and after, not the page's counters.

## 1. People, sessions, sharing

| ID | P | Case | Expected | Stands on |
|---|---|---|---|---|
| AUTH-01 | P0 | First visit on an empty folder; a second bootstrap | Admin created, legacy data adopted; the second refused | Auto `auth_users_shares_stations` |
| AUTH-02 | P0 | A member reads or writes another person's collection, captures, decks | 404 / 403, nothing leaks | Auto `auth_users_shares_stations` |
| AUTH-03 | P1 | Wrong passwords in a row | Back-off | **No test** (code only) |
| AUTH-04 | P0 | A share link: each scope, prices / locations / scans off and on, expired, revoked | Only what was chosen; no write route | Auto `collection_decks_shares`, `collection_review_share_stations`; Live (headless) |
| AUTH-06 | P1 | Sign in over plain HTTP, then through an HTTPS proxy (`X-Forwarded-Proto`, `Forwarded`); sign out | `Secure` only over HTTPS, the clearing cookie too | Auto `operations` (`the_session_cookie_is_secure_only_over_https`) |
| AUTH-05 | P1 | API token read-only, then with writes; an admin route with a token | Writes refused, then allowed; admin always refused | Auto `trades_prices_decks_api` (read-only / writes); the admin refusal: code only |
| SEC-01 | P0 | A POST from another origin, another port, `Origin: null`; a cross-site API GET | 403, nothing written | Auto `operations`; Live (curl) |
| SEC-02 | P1 | Stations, API clients, a link into a share page from another site | Pass | Auto `operations` |
| SEC-03 | P2 | A reverse proxy without `X-Forwarded-Host` | Browser writes refused (documented) | Never |
| SEC-04 | P0 | Another user's personal station token connecting as an existing station's id (the station socket) | Refused ("This station token is not for this station"), the station's connection, name and settings untouched; the token still makes its own station | Auto `station_hub_and_ocr` (mutation-checked) |
| SEC-05 | P0 | A "Read + Deck Edits" API token: add, bulk delete or import cards, a share, a backup, a trade; a deck's cards | Every write but decks (and the Arena import) refused 403; deck cards change | Auto `trades_prices_decks_api` (mutation-checked); the Arena import through it: **Never** (card-mcp's own tests only) |

## 2. Stations and capture

| ID | P | Case | Expected | Stands on |
|---|---|---|---|---|
| ST-01 | P0 | A capture sent twice (same capture id) | One card, the same answer | Auto `station_captures` |
| ST-02 | P0 | The server stopped between saving and reading a capture | Read when sent again, never stuck pending | Auto `station_captures` |
| ST-03 | P0 | A personal token uploading to another person's station | Refused | Auto `station_captures` |
| ST-04 | P1 | The same card twice within 1,000 ms (station clock) | The second goes to review | Auto `station_captures`; Live |
| ST-05 | P1 | Station sync / undo / probe routes | As the phone expects | Auto `station_captures`; the phone itself Never |
| ST-06 | P1 | Station settings kept on the server and handed back in the hello | A restarted station gets them | Auto `station_settings` |
| ST-07 | P1 | Rename (kept over the station's own name, empty gives it back), forget (refused while connected or reading) | As said; its id reused gives nobody the old cards | Auto `collection_review_share_stations` |
| ST-08 | P1 | Focus: check every N, before a run, on a sharpness drop, on drift | Lens kept sharp | Unit `focus.rs`; Live (C200) |
| ST-09 | P1 | A card back at the end of a stack | The run stops, nothing added | Auto (picture); Never on a real camera |
| ST-10 | P1 | A feeder: pairing, one card per capture, waiting for focus | One card each time | Stand-in only; Never with the real feeder |
| ST-17 | P0 | Pair a feeder (Sharing & Stations > Settings): no key, a wrong key, the feeder's key; then Test Drop Card | No key: asked for it; wrong: the feeder's "wrong config key"; right: paired, the station keeps the key the feeder took (never one the page made up), the test card fed with it | Live 2026-12-19 (headless page, a test server and station on temp folders, a stand-in feeder with the firmware's key checks; Find stubbed: discovery searches the home network only) |
| ST-18 | P1 | Sharing & Stations > Settings of a station (also from the Scanner page's link): a switch, a focus check, pairing, a test drop, with another station (or none) on the Scanner page | Each goes to the station whose settings are open; the Scanner page keeps the account's scan settings and the live-picture controls | Live 2026-12-19 (headless page, a test station on temp folders, a stand-in feeder) |
| ST-19 | P0 | The dropper releases no card during auto-capture (empty: the feeder says "card stuck on ramp") | Auto-capture off on the station and the server, the page told why (no endless wait); refilled, Auto-Capture on releases a card and stays on | Live 2026-12-19 (test server and station on temp folders, a stand-in feeder) |
| SC-20 | P2 | The mouse over a row: Scanned Inventory (text, card picture, capture), the Collection table (name, set, thumbnail), a deck's list, Add Cards (quantity, price, type line, card name) | The big picture only over a thumbnail (the card's, or the capture over the capture), or over the card's name where a list has no thumbnail; nothing elsewhere on the row | Live 2026-12-19 (headless page, real mouse moves; EDHREC suggestions the same code, not tried) |
| ST-20 | P0 | The Scanner page's live picture across a server restart, and across a camera station restart | Starts again by itself (the page's event stream reconnects; the server keeps the picture's connection through the station's absence) - it stayed on its last frame, the browser telling nothing when a picture stream ends | Live 2026-12-19 (a test server and station; the page in headless Chromium; frames themselves from the running app) |
| ST-21 | P0 | Auto-capture started on a station whose camera can be focused but has no focus locked (a new setup, or after Reset Autofocus), a card under the camera or released by the dropper | The first card is held while a focus sweep runs on it, the sharpest position is locked and saved for the station, then the card is captured; the next runs keep that lock (the checks every N cards follow it). Before, such a station scanned the whole run on continuous autofocus, which hunts on each new card - blurred collector lines | Unit test (focus.rs); live on the webcam pending |
| SC-21 | P1 | A capture whose reading takes over 0.25 s (a queue of captures, OCR) | Its photo is in Scanned Inventory at once with "Reading…", replaced by its row when read (or removed when it went to review); "Still waiting to be read" after 30 s, dropped after 10 min. A quick reading goes straight to its row | Integration test (capture_received before card_captured, same capture_id, photo served); live 2026-12-20 in headless Chromium, 8 captures at once |
| SC-22 | P2 | Opening the Collection, or another deck | The outline of the list (grey rows) while it loads; the last deck's cards are never shown under the new deck's name | Live 2026-12-20 in headless Chromium |
| SC-23 | P2 | Pulse to confirm: a scanned card arriving; a count changing (Scanned Inventory, Review, Queue); a candidate picked in review; any action anywhere in the page ending in a success toast | The new row glows once; the count, the candidate, and the control just clicked get a short ring. Not for a "still going..." toast, an error, or a click more than 6 s before; none with reduced motion | Live 2026-12-20 in headless Chromium |
| SC-24 | P1 | Review on a screen of ordinary height (950 px) | The chosen card, the finish buttons (large, quantity beside them), condition, location and a large Add stay at the bottom of the screen under the candidates, without scrolling. Double-clicking a candidate adds it at once; when the item asks to check the finish (and the printing has more than one), it is picked, the finish buttons pulse and nothing is added - once a finish is chosen by hand, a double-click adds it. Capture and Auto-Capture are large | Live 2026-12-20 in headless Chromium |
| SC-25 | P1 | Scanning stops: the dropper released no card; a card back seen; a duplicate paused the run; the station scanning went offline for over 5 s | A slim one-line banner over the Scanner page that stays until dealt with (the rest of the page dimmed), a short title and what to do (dropper: empty -> refill, not answering -> power and Wi-Fi, key refused -> pair again, restarted -> look at the pile, else the reason and clear the ramp; a duplicate names the card), with Auto-Capture On (and Open Review for a duplicate); it goes when auto-capture is on again, the station is back, or it is dismissed. A station restarting in under 5 s shows nothing. While a review item is open, the queue's strip and the search step back (dimmed until hovered) | Live 2026-12-20: headless Chromium, a test station killed for 2.5 s and for 8 s; the slim banner at 900/1200/1600 px |
| SC-26 | P2 | A click on a thumbnail in Scanned Inventory (the card's picture or the camera's capture, also a capture being read); the review's Zoom from the capture or the collector line | The picture grows out of the thumbnail at once (the thumbnail's own picture, the large one swapped in when loaded) and shrinks back into it on a click or Esc; the review's zoom grows from what was clicked. No movement with reduced motion | Live 2026-12-20 in headless Chromium |
| SC-27 | P1 | The Scanner page's live preview: the page hidden (another tab, minimized); 5 minutes without mouse or keyboard while auto-capture is off; auto-capture on | Hidden: the preview stops (the station's camera can go idle) and comes back when the page is seen again, also after a reconnect meanwhile; untouched: "Preview paused" with a click to show it again, kept through refreshes; auto-capture on: never paused (turning it on brings a paused preview back) | Live 2026-12-21 in headless Chromium (a stand-in station). Cost measured: a preview frame 41-47 ms of one core (decode 10, card search 18-26, preview picture 7) at 10 a second |
| ST-11 | P2 | Server away during a run | Captures wait on disk, sent later | Live; **no test** of the station's outbox |
| ST-12 | P2 | Debug trace dumps | Frames before and after, size capped | Unit `debug_trace.rs`; `card_gone_soon_after_capture` Never |
| ST-13 | P1 | A capture while tracking at half resolution: corners a little off; far off (over 3% of the diagonal); no corner network | Measured again on the full-resolution frame; the tracked ones kept; kept | Unit `detector.rs` (made-up card); live frames 2026-12-19: picture similarity 0.624 -> 0.639 |
| ST-14 | P2 | Sharing & Stations lists the stations; Camera settings of an online station | The setup page on the machine it connected from (the server's address when on the server's computer, IPv4-mapped addresses too); offline: none | Auto `station_hub::setup_page_tests`, `station_hub_and_ocr`; Live (headless, a station connected over Socket.IO) |
| ST-15 | P0 | Capture clicked with no station, an offline one, or one with no camera chosen; then a camera chosen | Each click ignored with the reason (the station refuses too, never keeps it); after the camera is chosen one click is one capture, none replayed; a second click while one is taken refused | Live 2026-12-19 (test station on temp folders, the webcam; headless page) |
| ST-16 | P1 | A camera listing a control the V4L library cannot read (a laptop's built-in camera) | Opens without a focus control; the station keeps running | Live 2026-12-19 (/dev/video0) |
| ST-22 | P0 | A station reconnects before its old connection closes; then the old one closes; a station silent for 45 s | The station stays connected (only its own connection ends its registration); a silent one is let go | Auto `station_hub_and_ocr` (mutation-checked); the 45 s silence: **Never** |
| ST-23 | P0 | A capture over 2 MB (the card at quality 95 with a debug frame) | Taken (the route takes up to 32 MB; it was "malformed multipart", final to the station) | Auto `station_captures` (mutation-checked). The station still drops a capture the server refuses for good (the pictures kept, never sent again): **open** |
| ST-24 | P1 | The live preview only (auto-capture off): every other frame searched; no outline search when the network is sure there is no card; Capture clicked | The outline on the preview follows the card; a capture waits (300 ms at most) for a frame searched in full and cuts the card out | Unit `detector.rs` (a card the network sees is found either way); the reuse, the wait and the cost on the real camera: **Never** (synthetic: a no-card frame 22.4 -> 13.2 ms) |
| ST-25 | P1 | The server goes silent without closing (asleep, unplugged) | After 50 s the station connects again, and is connected once the server answers | Live 2026-12-21 (temp server frozen 62 s, station without a camera): left after 51 s, connected again |
| ST-26 | P1 | Preview on a resting station (the status goes once a second, one picture queued at most) | Pictures keep arriving, also after the camera rested and woke | Live 2026-12-21 (real camera, temp server): 111 pictures in 22 s, no gap over 0.5 s; station CPU 18-19% before, 15% after. A slow link (the queue's bound): never |
| ST-27 | P0 | An automatic capture that cannot be taken or saved | Auto-capture off, nothing left waiting, the page says "Capture failed" and that the card was not saved | `a_failed_capture_leaves_no_run_waiting`, `a_failed_capture_stops_the_run_and_tells_the_page`; banner in headless Chromium 2026-12-21. A really full disk: never |
| ST-28 | P0 | The server refuses a capture for good (400/413) | The run waiting for that capture ends as in ST-27; another run goes on; a manual one shows as an error on the page. The pictures stay on the station, not sent again | `a_refused_capture_is_reported_with_the_reason`, `a_refused_capture_ends_only_its_own_run`; toast in headless Chromium 2026-12-21. The whole way with a camera: never |
| ST-29 | P2 | A page misses events (it fell behind) | It is told to resync and loads the stations, the tray and the review queue again | `a_page_that_missed_events_is_told_to_resync`; the page's side with a made-up event in headless Chromium 2026-12-21 |

## 3. Reading

| ID | P | Case | Expected | Stands on |
|---|---|---|---|---|
| RD-01 | P0 | A real capture through the station route (Gandalf's Sanction) | Added with the right printing and finish | Auto `station_hub_and_ocr` |
| RD-02 | P1 | Cards upside down; "cards all the same way" on | Turned back; refused when on | Auto; Live |
| RD-03 | P1 | Foil marker ★ / • / dash; foil-only printing | The right finish; unread goes to review | Auto `reading_engine` (legacy finish cases), unit `identify.rs` (the dash) |
| RD-04 | P1 | Old frames tied across reprints (shields) | Decided or review, never a wrong add | Auto `reading_engine` |
| RD-05 | P1 | Search with AI: off, on, provider failing | Not offered / one request per press / 502 with the key masked; nothing sent while scanning | Auto (stand-in OpenAI); a real provider Never |
| RD-06 | P1 | Review: candidates, search, approve, discard | The card added, the item gone | Auto; Live (headless) |
| RD-07 | P1 | Review workspace: strip, Prev / Next (no delete), collector-line enlargement in the capture's real pixels (★ and • told apart on real captures; follows Rotate), the zoom at 2× opened at the collector line, the keys (none while typing in a box) | As described; a new scan keeps what was typed | Live (headless, real keys and captures) |
| RD-08 | P1 | A quantity per finish: 2 non-foil + 1 foil; a finish the printing lacks; a finish twice; all 0 | Two entries, the photo with the first; refused, nothing changed | Auto `collection_review_share_stations` |
| RD-09 | P1 | Undo of an approval: merged into an existing entry; the entry lowered since; added from the scanned cards since; twice | Only its copies go, the item back with its id, capture and reason; 409 / 409 / 400, nothing changed | Auto `collection_review_share_stations` |
| RD-10 | P2 | Search by treatment and collector number (leading zeros); an unknown treatment; card data without the columns | The printings with it; 400; "update the card data", never every card | Auto `collection_review_share_stations` |
| RD-11 | P0 | The full-card OCR reads a name with no number, a set but no number, a misread set, the year as the number, another card's set + number, a number two printings share | Added only when the name and the collector number name one printing (set misread: by name + number); otherwise review, never a wrong printing | Auto `engine::ocr_read_tests`; measured on 400 collection photos (11 wrong printings before, 0 after) |
| RD-12 | P1 | The reading log: a capture added, one left to review (a blank picture, an unread finish), a duplicate skipped; the review approved | Each a line with outcome, station, capture id, reason, candidates, collector line, path, guard, OCR, ms; the approval a `review_pick` with the same capture id and the rank, its Undo a `review_pick_undone`; neither counted as a reading; the Scan page's last reading shows no station, capture or evidence | Auto `station_hub_and_ocr` |
| RD-13 | P1 | A long review queue (60 items) on a wide and a narrow window | The page never wider than the window; thumbnails on two lines, the rest scrolled to; the current one kept in view (the strip scrolls, not the page); Add & Next on screen | Headless browser |

## 4. Collection

| ID | P | Case | Expected | Stands on |
|---|---|---|---|---|
| COL-01 | P0 | Commit the scanned cards, Undo, remove a batch | Quantities and batches exact, one transaction | Auto `collection_integrity` |
| COL-02 | P0 | Copies held by an open trade: delete, lower, merge, move | Refused (409), nothing half-done | Auto `collection_integrity`, `operations` |
| COL-03 | P0 | Some copies to a new condition / finish / location / printing | A new or matching entry takes them with their scans, batch and history, at the new finish's price; the rest stay | Auto `operations` (`copies_split_and_merge_with_their_scans`); Live (headless browser on a copy of real data: 3 of 24 to foil and back, totals and scans unchanged) |
| COL-04 | P0 | An edit that makes an entry the same as another (single and bulk) | Merged, scans and batches kept | Auto `operations` |
| COL-05 | P1 | Send a copy back to review | That copy, its scan; a repeat 409 | Auto `collection_review_share_stations`; Live (headless) |
| COL-12 | P1 | Open a scanned card in the collection | The window shows your scan, a click the next (n of N), *Card picture* the printing's picture, a printing picked shows its picture; a card never scanned shows its picture and no switch | Live 2026-12-21 in headless Chromium (temp server): grid, list, Statistics tile, share page; Esc; the pulse after Save; a fade when the tile is gone; none with reduced motion. Esc in a typed text box only leaves the box (then closes) |
| COL-13 | P2 | A click on a Collection card (grid tile, list row, Statistics tile; also a share page's card); Close, the backdrop or Esc | The card window grows out of the card's picture and shrinks back into it (into where the card is now drawn; a plain fade when it is gone); after Save the card's tile or row pulses. Esc closes any window. No movement with reduced motion | Live 2026-12-21 in headless Chromium: two quick + reach the server; two quick − both refused (intercepted 409) go back to the server's count |
| COL-14 | P1 | − / + in the Collection's list, clicked quickly | The count changes at once; the server gets them in order and ends on the last count; refused: put back with the reason | Live 2026-12-21 in headless Chromium |
| COL-15 | P1 | + clicked three times while another tab changed the count | The clicks are added to the count the server has, none lost | `a_quantity_change_adds_to_what_the_entry_has_now`; headless Chromium 2026-12-21 (page showed 2, server 10: 13 on both) |
| COL-06 | P1 | Import Moxfield / ManaBox / Archidekt / own CSV; export each | Rows found, the same bytes back | Other people's collections: Auto `others_buylist_receives` (each format). The collection's own CSV import (by column names): Auto `backups_and_ui` (round trip); a Moxfield / ManaBox file into the collection: **no test**. Real ManaBox / Archidekt files Never |
| COL-07 | P1 | Arena import and wildcards | As the exporter's files say | Auto `backups_and_ui` (import), `deck_ideas` (wildcards) |
| COL-08 | P1 | Photo pruning | Only photos no entry, tray or review row uses | Auto `reading_engine`, `others_buylist_receives` |
| COL-09 | P1 | Price source change; Card Kingdom / Mana Pool import | Every card repriced; buylist beside | Auto `trades_prices_decks_api` (shop prices, buylist); a source change repricing: **no test** |
| COL-10 | P1 | A card data update | Every collection takes the new prices; an entry the new data can't price keeps its own; no first picture index build starts | Auto `operations` (`a_card_data_update_reprices_and_builds_no_first_index`, a stand-in Scryfall). A shop price update repricing: **no test** |
| COL-11 | P1 | `scripts/backup-data.sh`, then a server on the copy | Same entries, copies and photos; sessions still valid | Live (a copy of real data, 2026-12-18; the card data was copied in before the start, so a start without it, which downloads it, was not tried) |

## 5. Decks, trades, others

| ID | P | Case | Expected | Stands on |
|---|---|---|---|---|
| DK-01 | P1 | Legality per format; a commander's side board | Errors and warnings as the format says; the side board "considered" | Auto `trades_prices_decks_api`, `deck_ideas` |
| DK-02 | P1 | Suggestions, popular decks, a deck from a URL, what can I build | As the stand-in sites answer; a site down is a 502 | Auto `deck_ideas`; Live once against the real sites |
| DK-03 | P1 | Printed precons, "I own this precon" | Cards added as one batch, a paper deck made | Auto `deck_ideas`; Live (First Flight) |
| DK-04 | P1 | Arena export and wildcard check | Names as Arena writes them, basics free | Auto `deck_ideas` |
| DK-05 | P0 | Card search for a deck: every filter, owned (paper / Arena), not used by another deck, pages, prices per source (USD / EUR / a shop) | One card per name; each user's own copies and decks | Auto `deck_search`; legacy comparison on the real card data (19 queries, same names) |
| DK-07 | P1 | Add Cards panel (name, type, rules text, mana value, rarity, colours, popularity, owned, not in other decks, legal, commander's colours, More, + / Side / Cmdr; an empty commander deck; an Arena deck) and Decks With a Card's list of your cards | The deck search's answers; the deck updated | Headless browser on a copy of the card data |
| DK-08 | P0 | MCP `import_arena`: off without `--allow-arena-import`; a comparison changes nothing; the import (a file over 2 MB) replaces the Arena collection; an older, empty or unknown-cards export, a missing file, another file name, a read-only token refused; `with_decks` replaces the Arena decks | The paper inventory and paper decks byte-for-byte the same | Auto `card-mcp` `mcp_stdio`; live with the real export (4,204 cards, 6 decks) on a copy of the card data, 1.5 s |
| DK-06 | P1 | MCP `search_cards`, `suggest_for_deck only_owned`, `what_can_i_build kind=commanders` with a read-only token | As legacy's tools; every legacy input taken | Auto `card-mcp` `mcp_stdio` |
| DK-09 | P1 | A deck's − / + (list and Visual Stacks), clicked quickly; down to 0 | The count at once (struck through at 0), the server in order, the deck drawn from the last answer and the row pulses; a Visual Stacks click shows the card large (no longer removes a copy); the legality box names the format | Live 2026-12-21 in headless Chromium: list + x2, − to 0, stacks + and −, the large picture, the legality label; the − / + hit areas never reach the next row's. − / + shown only on hover with a mouse: **not tested** (headless reports no hover; shown always there, as on touch screens) |
| DK-10 | P2 | First load of the deck gallery, Open Trades, History, Buy List, Others; Suggestions / Popular Decks / precons waiting | The list's outline, never a wrong "nothing here"; a failed load says why | Live 2026-12-21 in headless Chromium: an empty account (deck gallery, Open Trades, History, Others, Buy List: their empty text, no outline left); each list's load refused (intercepted 500): "Could not load" with why; Suggestions and Popular Decks held: the outline, then the failure. Precons: **not tested** |
| TR-01 | P0 | Confirm a trade (give and receive) | Only the given copies leave; received adds nothing | Auto `others_buylist_receives`; Live (headless) |
| TR-02 | P1 | Buy list capped at the seller's copies; export | As said | Auto `others_buylist_receives` |
| TR-03 | P2 | Sale picture with more than nine cards | Several pictures, Download all | Never |

## 6. Backups, operations

| ID | P | Case | Expected | Stands on |
|---|---|---|---|---|
| BK-01 | P0 | A person's backup and restore (photos, Arena, open connection) | Back as it was; what was there backed up first | Auto `backups`; Live (copy) |
| BK-02 | P0 | Server backup while running, restored into an empty folder | Same logins, collections, photos, index | Auto `backups`; Live (copy) |
| BK-03 | P0 | Writes during a restore; a second server on the folder | Wait / refused | Auto `backups` |
| BK-04 | P1 | Scheduled backups only on a change; rotation | As said | Auto `backups` |
| BK-05 | P1 | `scripts/backup-data.sh` while the server runs | Consistent databases, the photos, the newest N kept | Live (copy, three runs) |
| OPS-01 | P0 | Support file with every secret planted in databases and a log | None of them, nor names, ids, addresses, the data folder | Auto `operations`; Live (copy) |
| OPS-02 | P1 | Log files: rotation, errors.log, a panic | Capped, warnings there, crash written | Unit `card-log`; Live (a warning) |
| OPS-03 | P1 | Picture index export / import / backup | Checked whole, the previous kept | Auto `index_archive`; Live (copies) |
| OPS-04 | P2 | Docker images build and start | Server and station run | Live 2026-12-19, build 951963a (both built; the server image started on an empty data folder, asked for the first account, and its OCR read a real capture; the station image runs, not tried with a camera) |
| OPS-05 | P2 | The systemd units | Start, stop, restart | Never |
| OPS-06 | P1 | A stop with a page open (its socket and event stream) | Stops within 5 s anyway, but never in the middle of a write or restore | Auto `program` (fails without the deadline: the event stream held a stop forever, on a server too); waiting for a write under way: code only |
| CAT-01 | P0 | Card data as Scryfall publishes it (gzipped JSON Lines) and as it used to (a JSON array) | Read either way; a bad line named | Unit `scryfall` (`the_card_data_reads_as_scryfall_publishes_it`); Auto `operations` (a stand-in Scryfall); Live 2026-12-18 (120,308 cards) |

## 7. The desktop program

| ID | Pri | Case | Expected | How checked |
|---|---|---|---|---|
| APP-01 | P0 | `--app` on a new home folder | Data there; 127.0.0.1 only (not on the machine's network address); a login asked, the first visit creates the admin | Auto `program`; Live (AppImage) |
| APP-02 | P1 | A second start while it runs | Opens the browser on the running one, leaves | Auto `program` (no browser); the browser itself Never |
| APP-03 | P0 | Restart from the page | The same process starts again (AppImage stays mounted), the session still valid, Network access applied | Auto `program`; Live (AppImage) |
| APP-04 | P0 | Quit from the page, `--quit` | Server and station stop, no process or mount left | Auto `program`; Live (AppImage: both) |
| APP-05 | P0 | This computer's station | Started with the server's address, the program's home, a shared token (not on the process list) and its setup page on 127.0.0.1; restarted when it stops; stopped with the program, also when the program is killed; a new token each start, the old one deleted | Auto `program` (a stand-in station); Live (the real one opened the webcam, captures read) |
| APP-06 | P1 | Program routes on a server | 404 | Auto `program` |
| APP-07 | P1 | The tray: Open, Camera Settings, the station's state, Restart, Quit | Each does what it says | The icon shown (log); the menu **Never** clicked |
| APP-08 | P1 | First-start banner | Card data missing: Download; index missing: where to build or import | Live (headless browser: shown, the download failed visibly before the Scryfall fix) |
| APP-09 | P1 | A real card scanned through the AppImage | Added | **Never** (no card under the camera in the trial) |
