# Features

Everything the Rust version does, section by section, as found in the code on 2026-12-18. Each
item says how it was checked: **tests** (the automated suite, on temporary data; the test
names are in [TEST_CASES.md](TEST_CASES.md)), **live** (the real program, a real camera or a
copy of real data, as recorded in PORTING_PLAN.md), **code only** (written, read, not tested),
or **never tried**. [INSTALL.md](INSTALL.md)
says how to run it, [TEST_CASES.md](TEST_CASES.md) is the list to check by hand, and
[PORTING_PLAN.md](PORTING_PLAN.md) has the details of each change.

The program has two parts: **camera stations** (find and capture the card) and **one server**
(read it, match it, keep each person's collection and decks). Magic: The Gathering only.

## 1. People and sharing

- **Accounts:** the first visit creates the admin. Admins add members, disable them and reset
  passwords; nobody signs up alone and nobody is signed in automatically, on a home server or
  the desktop program. Each person has a workspace of their own (`data/users/<id>/`): collection,
  scanned cards, review queue, decks, trades, Arena collection, other people's collections,
  photos and backups. *Tests (`auth_users_shares_stations`, `collection_decks_shares`).*
- **Share links (view only):** the collection, the decks or both, with or without prices,
  locations and scans; they can expire and be revoked. Nothing can be changed through one.
  *Tests; the page in a headless browser.*
- **API tokens** for tools such as the MCP server: read-only unless writes are allowed (*tests*);
  a read-only one may start the *What can I build?* commanders search, which changes nothing of the user's
  (*tests*); never admin actions (*code only*).
- **Requests from other web pages are refused:** a change sent by another site, or another
  program on the same machine, gets a 403; so does reading the API cross-site. Stations, the
  phone and API tokens send no `Origin` and pass. *Tests; live with curl.*

## 2. Scanning (the camera station, `card-station`)

- **USB webcams (V4L2)** on Linux; the Android app as a camera through the same protocol (the
  app itself is not part of this repository and is being refactored). Raspberry Pi cameras and
  GPIO droppers were dropped (2026-12-17).
- **Finds the card by its outline** with the corner network (`models/corner_net.onnx`), on a
  half-size live picture; captures the full-size frame once the card lies still and sharp, and
  beeps. Manual capture and a fixed-area mode are there too. *Live (Anker PowerConf C200);
  the corner network on a real frame in a unit test.*
- **Focus:** a sweep finds the sharpest lens position and locks it; a focus check every N cards,
  a check before the first card of a run, a sweep when cards get blurrier and when a still card
  stays blurry. *Unit tests; live on the C200.*
- **A card back stops the camera** (per station, on by default): a card face down at the end of
  a stack ends the run; the back is not added. *Tests; never with a real card back on camera.*
- **A Wi-Fi card feeder** (the card-dropper project): found on the network, paired once with
  the feeder's own key (the one set on its Wi-Fi page), one numbered request per card, waiting
  for focus checks. A card it cannot release (empty, a card stuck on the ramp, the feeder away)
  switches auto-capture off, and the page says why; Auto-Capture on again releases the first
  card. *Its settings' validation is tested; pairing, a test drop and the stop when empty live
  with a stand-in feeder (the firmware's key checks); pairing and runs with the real feeder.*
- **A station's settings** are in **Sharing & Stations > Stations > Settings** (for an admin,
  the owner of a personal station, whoever uses a shared one): focus checks, fast scan, stop at
  a card back, cards the same way up, debug trace, the card dropper. The Scanner page keeps what
  is the account's (where scans go, the default location and condition, the chime, the
  double-scan guard, photo keeping) and what needs the live picture (Reset Autofocus, Lock /
  Unlock Card Area). *Live (headless page, a test station).*
- **Nothing is lost on the way:** captures wait on disk while the server is away and are sent
  later (*live; the station's outbox has no test*); a capture sent twice is one card (the server
  keeps a record per capture; *tests*).
- **Setup page** (port 8080, password-protected): the server's address, name, token, camera,
  crop, a test picture. Opened from the server's **Sharing & Stations > Stations** (*Camera
  settings* on an online station: on the machine it connected from, or at the server's own
  address for a station on the server's computer). **System tray** (Open Setup Page, Open Server, Restart, Quit),
  single-instance lock, `--quit`. *Live on Omarchy/Hyprland (used throughout the port); the
  setup login has a unit test.*
- **Debug trace:** the frames before and after a doubtful moment, kept on disk. *Unit tests.*
- **Log file** `station.log` and `crash-station.log` in the station's data folder
  (`~/.mtg-scanner-station/data/logs/` for the AppImage). *The log writer and crash hook are
  unit-tested; the station's own log never looked at.*
- **Runs as** a Docker container or the station AppImage (`scripts/build-station-appimage.sh`).

## 3. Reading and matching (the server)

- **The picture first:** a fingerprint of the capture against every printing of the card data
  (the picture index), with the set symbol's shield for old frames; then **OCR** (PP-OCRv6 in
  process, WebGPU or CPU) for the name, set code and collector number; about 1.4 s a card on the
  CPU. *Tests on real captures and the legacy decision cases; live (the reading log holds real
  scans).*
- **Foil or regular** from the ★ / • next to the set code (a dash counts as a dot), the foil
  network on the set line, and which finishes the printing exists in. *Tests (the legacy finish
  cases; the dash in a unit test).*
- **Tokens** are matched by the `T 0001` collector line (filed under the token set, `t` + the
  code). *Code only.*
- **Options per station:** cards all the same way up, stop at a card back, fast scan.
  **Double-scan guard:** the same card twice within 1,000 ms (by the station's clock) goes to
  review. *Tests; live.*
- **Added or reviewed:** a confirmed card goes to the scanned cards (with Undo) or straight into
  the collection; anything uncertain waits in the **review queue** with the capture, the
  picture index's five nearest printings, a search, rotate and finish. *Tests; the page in a
  headless browser.*
- **Review workspace:** the queue as a strip of thumbnails (a dot by reason); Prev / Next
  move without deleting; the item's reason; the capture with its collector line and
  ★ / • marker enlarged from the capture's own pixels, square, never smoothed or shown smaller
  than they are (it follows a 180° turn; the scale and the capture's size shown), and a zoom of
  the whole capture at 2× or more, opened at the collector line; a search by name, set, collector
  number and **treatment** (borderless, showcase, extended art, full art, retro frame,
  etched, surge foil), *All printings*; a **quantity per finish** (click a finish for one copy
  of it); **Undo** of the latest approval, which takes back only what it added and puts the
  item back with its capture, reason and reading (refused, nothing changed, once that card
  was changed, moved or added from the scanned cards; it survives a restart). Keys: `←` `→`
  item, `1`–`5` the picture's candidates, `F` finish, `R` rotate, `Z` zoom, `Ctrl+Enter` add.
  A scan arriving adds a thumbnail and leaves what was typed. *Tests; the page in a headless
  browser with real captures.* The treatment filter needs card data downloaded since this
  version (or the old server's): an older download says so.
- **Search with AI** (off unless an admin chooses a provider: OpenAI, Gemini, Anthropic or
  Ollama): a button on the review screen sends that one picture and offers the card it names.
  Scanning never sends a picture to an AI. *Tests with a stand-in provider; never against a
  real one since the change.*
- **The reading log** `data/logs/reading.jsonl`: one line per capture with what became of the
  card (`outcome`: added / staged / review / duplicate_skipped / card_back, the final `reason`, the
  station and capture id) and what each step saw: the picture's five best printings and their
  similarity, the lead, the collector line read (set, number, ★/•, the foil network), Rule A2's
  path and the guard that stopped it, the full-card OCR's read, milliseconds per step. A review
  settled by hand adds a `review_pick` line naming the same capture: the printing picked and its
  rank among the picture's candidates. *Tests on a station capture and a review approval; live.*
  Nothing sums it up yet (legacy `reading_report` not ported).
- **Card data** from Scryfall: download (gzipped JSON Lines, as Scryfall publishes it now, or
  the older JSON array), safe replacement, automatic updates. After an update
  every collection takes the new data's prices (*tests, with a stand-in Scryfall*; see Prices), and the
  picture index fetches the new printings' pictures itself when an index exists; the first
  build is only ever the admin's button (*tests*; the extension itself *code only*).
- **The picture index as one file:** export, import (checked whole, the previous one kept as a
  backup), so a second server or the desktop program needn't build its own. *Tests; live on
  copies of real data (117,466 printings).*

## 4. The collection

- **Scanned cards** wait for *Add to collection* (per station or all, with a location).
- **Browse and edit:** list or card images; filters; a search language (`set:`, `name:`,
  `type:`, `qty:>4`, `loc:"Binder 2"`, `trade:`, a minus to leave out); sorting; bulk edits;
  another printing, finish, condition, location. **Some copies of an entry** can take a new
  condition, finish, location or printing (*Copies to change*); an entry that becomes the same
  as another is merged into it; the copies' scans, batches and history go with them. *Tests.*
- **The photo of every scanned card** stays with its entry; photos no card uses are pruned after
  the days chosen. *Tests.* A scanned card's window opens on **your scan** (a click shows the
  next of its scans), with *Your scan* / *Card picture* to switch; picking another printing
  shows that printing's picture. *Headless browser.*
- **Send back to review:** one copy, with the scan shown, goes back to the review queue. *Tests;
  headless browser.*
- **Statistics:** totals, value, breakdowns, the most valuable cards. *Code only.*
- **Prices:** TCGplayer (USD) or Cardmarket (EUR) from Scryfall, or Card Kingdom / Mana Pool
  from MTGJSON; Card Kingdom's buylist offer beside each card. Prices follow the card data: a
  card data or shop price update reprices every collection (an entry the new data can't price
  keeps its price); a change of source reprices too, and clears what the new source can't
  price. A price typed in the entry window lasts until the next update. A copy moved to another
  finish or printing takes that one's price. *Tests (shop prices, the buylist, the finish
  price, a card data update); a change of source and a shop price update repricing: code
  only.*
- **Import and export:** the collection imports a CSV by its column names (this program's,
  and files with Moxfield's or ManaBox's usual names) and exports this program's CSV, Moxfield
  and Archidekt; other people's collections import each format by name. *Tests (round trips,
  every format for other collections); never a real ManaBox or Archidekt file.*
- **MTG Arena collection** from an exporter's files, kept beside the paper one, with wildcards.
  An export with no cards, or none the card data knows, is refused (it would empty the Arena
  collection). A real export (2,577 entries) imports in about a second; it took over a minute
  when each printing was looked up without the card table's index. *Tests; live with a real
  export on a copy of the card data.*
- **Backups:** each person's (automatic only when something changed, on demand, downloaded,
  uploaded, restored; a restore first backs up what is there), and the admin's **server
  backup** (every account, collection, photo and the picture index in one zip, restored with
  `card-server restore-server-backup`). *Tests; live on a copy of real data.*
- **Safe by design:** a change is whole or not at all; copies set aside in a trade can't be
  removed or moved; one server per data folder.

## 5. Decks

- **A deck builder** for Commander, Standard, Pioneer, Modern, Legacy, Vintage, Pauper,
  Historic, Timeless, Alchemy, Brawl and Standard Brawl, paper or Arena: size, copy limits, side
  board, banned cards, colour identity. A commander deck's side board is "being considered".
  *Tests (some formats; all twelve are in `legality.rs`).* **Add Cards** is the card search
  below (name, type, rules text, mana value, rarity, colours, most played; owned, not in other
  decks, legal, the commander's colours; More), with + / Side / Cmdr; *By printing…* is Quick
  Add. *Headless browser.*
- **Ownership:** copies owned, copies used by another deck, *exact set* for rebuilding a printed
  deck. **Decklists:** paste, a Moxfield or Archidekt URL, export as text, a buy list or Arena's
  Import format with the wildcards needed. *Tests.*
- **Ideas from other sites** (kept apart from scanning, cached): EDHREC suggestions for a
  commander, popular decks (Archidekt, Moxfield), *What can I build?* (commanders, decks with a
  card - picked from your own cards legal in the format, as legacy's *Build around a card* -,
  precons), MTGJSON's printed precons and *I own this precon*, spare cards. *Tests against
  stand-ins; live against the real sites once.*
- **The card search for decks** (`/api/cards/deck-search`, legacy's deck search): every card,
  one per name, by name, rules text, type, colour identity, colours, mana value, rarity, legal
  in a format, mana made, a commander, popularity; the copies owned (paper or Arena) and the
  owned printing's picture; cards on Arena only for an Arena deck; not used by another deck;
  pages; prices in the source chosen (dollars, euros or a shop's, never another currency). Same names as legacy's on the real card data (19 queries compared). *Tests
  (`deck_search`, two users).*
- **An MCP server** (`card-mcp`) lets an AI assistant read decks and collections, check a deck,
  search cards (the deck search above), suggest cards, rank commanders or precons by what is
  owned and, with `--allow-deck-writes`, create and change decks (never delete). With
  `--allow-arena-import`, `import_arena` refreshes the **MTG Arena collection** (never the paper
  one) from mtga-export's `mtga_collection.json` in its folder (`--arena-folder`, else
  `$MTGA_EXPORT_DIR`, else `~/Work/mtga/collection`; only that file name is read):
  first a comparison with what is imported now, changing nothing; the import only with
  `confirm=true`; an older export only with `allow_older=true`; the Arena decks too only with
  `with_decks=true` (each Arena deck replaced, one made here too, named in the comparison). It
  needs a token with edits enabled. Every legacy tool input is taken. *Tests (`card-mcp`, a stand-in server and stand-in EDHREC).*

## 6. Trades and other people's collections

- **Trades:** set copies aside, change them, confirm (they leave) or cancel; history; export.
  *Tests; headless browser.*
- **What a trade receives** from someone else's imported collection (a record only). *Tests.*
- **Other people's collections** imported under their name, browsed, searched, deleted.
  *Tests; headless browser.*
- **A buy list** grouped by seller, capped at what each has, exported. *Tests.*
- **A sale picture:** a 3 × 3 grid of your own scans of a trade's cards. *Headless browser;
  never posted anywhere.*

## 7. Running it

- **Docker** images for the server (with an NVIDIA option) and a station (`deploy/`); a station
  AppImage; systemd units (`deploy/systemd/`, *never run*). *Both images built and the server
  image started (2026-12-18, before Phase 12 added the tray library to the server: not built
  since).*
- **The desktop program** (`scripts/build-appimage.sh`, `card-server --app`): server and camera
  station in one AppImage for one computer: data in `~/.mtg-scanner`, this computer only unless
  an admin turns Network access on, the station started beside it (restarted when it stops,
  stopped with it, even when the program dies hard), one tray icon, Restart / Quit / Network
  access under Admin > Program, a first-start banner for the card data and the picture index.
  Signing in as on a server. *Tests (the real binary: this computer only, a login asked, a
  second start, Restart in place, `--quit`, a page left open, a stand-in station); live once
  (INSTALL.md section 0).*
- **Logs:** `data/logs/app.log`, `errors.log`, `crash-server.log` (size-capped, rotated); every
  start logs which build it is. *Unit tests; live (a warning in errors.log, the build line).*
- **Support file** (Admin > Storage & Backups): one zip of plain text to send to whoever helps, with every key,
  password hash, token, share link, person's name, address and this computer's name removed.
  *Tests with every secret planted; live on a copy of real data.*

## Limits and what was not tried

- Linux only (V4L2 cameras; the server builds elsewhere but was never tried there).
- Never tried: a real ManaBox or Archidekt export file; a real feeder; a real card back on
  camera; Search with AI against a real provider since it became a button; the Docker station
  image with a real camera; any device but the author's machines.
- The pages were checked in headless Chromium, not on phones or other browsers.
