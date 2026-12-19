# Features

Everything the Rust version does, section by section, as found in the code on 2026-12-18. Each
item says how it was checked: **tests** (the automated suite, on temporary data), **live** (the
real program, a real camera or a copy of real data), or **never tried**. [INSTALL.md](INSTALL.md)
says how to run it, [TEST_CASES.md](TEST_CASES.md) is the list to check by hand, and
[PORTING_PLAN.md](PORTING_PLAN.md) has the details of each change.

The program has two parts: **camera stations** (find and capture the card) and **one server**
(read it, match it, keep each person's collection and decks). Magic: The Gathering only.

## 1. People and sharing

- **Accounts:** the first visit creates the admin. Admins add members, disable them and reset
  passwords; nobody signs up alone and nobody is signed in automatically, on a home server or
  the desktop program. Each person has a workspace of their own (`data/users/<id>/`): collection,
  scanned cards, review queue, decks, trades, Arena collection, other people's collections,
  photos and backups. *Tests.*
- **Share links (view only):** the collection, the decks or both, with or without prices,
  locations and scans; they can expire and be revoked. Nothing can be changed through one.
  *Tests; the page in a headless browser.*
- **API tokens** for tools such as the MCP server: read-only unless writes are allowed; never
  admin actions. *Tests.*
- **Requests from other web pages are refused:** a change sent by another site, or another
  program on the same machine, gets a 403; so does reading the API cross-site. Stations, the
  phone and API tokens send no `Origin` and pass. *Tests; live with curl.*

## 2. Scanning (the camera station, `card-station`)

- **USB webcams (V4L2)** on Linux; the Android app as a camera through the same protocol (the
  app itself is not part of this repository and is being refactored). Raspberry Pi cameras and
  GPIO droppers were dropped (2026-12-17).
- **Finds the card by its outline** with the corner network (`models/corner_net.onnx`), on a
  half-size live picture; captures the full-size frame once the card lies still and sharp, and
  beeps. Manual capture and a fixed-area mode are there too. *Live (Anker PowerConf C200).*
- **Focus:** a sweep finds the sharpest lens position and locks it; a focus check every N cards,
  a check before the first card of a run, a sweep when cards get blurrier and when a still card
  stays blurry. *Unit tests; live on the C200.*
- **A card back stops the camera** (per station, on by default): a card face down at the end of
  a stack ends the run; the back is not added. *Tests; never with a real card back on camera.*
- **A Wi-Fi card feeder** (the card-dropper project): found on the network, paired once, one
  numbered request per card, waiting for focus checks. *Tests with a stand-in feeder; never with
  the real feeder.*
- **Nothing is lost on the way:** captures wait on disk while the server is away and are sent
  later; a capture sent twice is one card (the server keeps a record per capture). *Tests.*
- **Setup page** (port 8080, password-protected): the server's address, name, token, camera,
  crop, a test picture. **System tray** (Open Setup Page, Open Server, Restart, Quit),
  single-instance lock, `--quit`. *Live on Omarchy/Hyprland.*
- **Debug trace:** the frames before and after a doubtful moment, kept on disk. *Unit tests.*
- **Log file** `station.log` and `crash-station.log` in the station's data folder. *Tests.*
- **Runs as** a Docker container or the station AppImage (`scripts/build-station-appimage.sh`).

## 3. Reading and matching (the server)

- **The picture first:** a fingerprint of the capture against every printing of the card data
  (the picture index), with the set symbol's shield for old frames; then **OCR** (PP-OCRv6 in
  process, WebGPU or CPU) for the name, set code and collector number. *Tests on real
  captures; live scans since the port.*
- **Foil or regular** from the ★ / • next to the set code (a dash counts as a dot), the foil
  network on the set line, and which finishes the printing exists in. *Tests.*
- **Tokens** are matched by the `T 0001` collector line. *Tests.*
- **Options per station:** cards all the same way up, stop at a card back, fast scan.
  **Double-scan guard:** the same card twice within 1,000 ms (by the station's clock) goes to
  review. *Tests; live.*
- **Added or reviewed:** a confirmed card goes to the scanned cards (with Undo) or straight into
  the collection; anything uncertain waits in the **review queue** with the capture, the
  picture index's five nearest printings, a search, rotate and finish. *Tests; the page in a
  headless browser.* The old server's full-width review workspace (a thumbnail strip, Prev /
  Next, a zoomed collector line, keyboard shortcuts, several finishes at once) is **not
  ported** (see PORTING_PLAN.md).
- **Search with AI** (off unless an admin chooses a provider: OpenAI, Gemini, Anthropic or
  Ollama): a button on the review screen sends that one picture and offers the card it names.
  Scanning never sends a picture to an AI. *Tests with a stand-in provider; never against a
  real one since the change.*
- **The reading log** `data/logs/reading.jsonl`: what each step said about every capture.
- **Card data** from Scryfall: download, safe replacement, automatic updates; after an update
  the picture index fetches the new printings' pictures itself. *Live.*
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
  the days chosen. *Tests.*
- **Send back to review:** one copy, with its scan, goes back to the review queue. *Tests;
  headless browser.*
- **Statistics:** totals, value, breakdowns, the most valuable cards.
- **Prices:** TCGplayer (USD) or Cardmarket (EUR) from Scryfall, or Card Kingdom / Mana Pool
  from MTGJSON; Card Kingdom's buylist offer beside each card.
- **Import and export:** this program's CSV, Moxfield, Archidekt and ManaBox. *Tests; never a
  real ManaBox or Archidekt file.*
- **MTG Arena collection** from an exporter's files, kept beside the paper one, with wildcards.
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
- **Ownership:** copies owned, copies used by another deck, *exact set* for rebuilding a printed
  deck. **Decklists:** paste, a Moxfield or Archidekt URL, export as text, a buy list or Arena's
  Import format with the wildcards needed.
- **Ideas from other sites** (kept apart from scanning, cached): EDHREC suggestions for a
  commander, popular decks (Archidekt, Moxfield), *What can I build?* (commanders, decks with a
  card, precons), MTGJSON's printed precons and *I own this precon*, spare cards. *Tests against
  stand-ins; live against the real sites once.*
- **An MCP server** (`card-mcp`) lets an AI assistant read decks and collections, check a deck,
  suggest cards and, with `--allow-deck-writes`, create and change decks (never delete).

## 6. Trades and other people's collections

- **Trades:** set copies aside, change them, confirm (they leave) or cancel; history; export.
- **What a trade receives** from someone else's imported collection (a record only).
- **Other people's collections** imported under their name, browsed, searched, deleted.
- **A buy list** grouped by seller, capped at what each has, exported.
- **A sale picture:** a 3 × 3 grid of your own scans of a trade's cards. *Headless browser;
  never posted anywhere.*

## 7. Running it

- **Docker** images for the server (with an NVIDIA option) and a station (`deploy/`); a station
  AppImage; systemd units (`deploy/systemd/`). A desktop program with server and station in one
  is Phase 12 (not done).
- **Logs:** `data/logs/app.log`, `errors.log`, `crash-server.log` (size-capped, rotated); every
  start logs which build it is.
- **Support file** (Admin > Storage & Backups): one zip of plain text to send to whoever helps, with every key,
  password hash, token, share link, person's name, address and this computer's name removed.
  *Tests with every secret planted; live on a copy of real data.*

## Limits and what was not tried

- Linux only (V4L2 cameras; the server builds elsewhere but was never tried there).
- Never tried: a real ManaBox or Archidekt export file; a real feeder; a real card back on
  camera; Search with AI against a real provider since it became a button; the Docker images
  since the Phase 10 changes; any device but the author's machines.
- The pages were checked in headless Chromium, not on phones or other browsers.
