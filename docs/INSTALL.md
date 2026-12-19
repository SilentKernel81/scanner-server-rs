# Installation

Two ways, Linux only:

- **The desktop program** (section 0): one AppImage on one computer with a webcam, the server
  and the camera station in one.
- **A server and camera stations** (sections 1 and 2): **one server** (reads the cards, keeps
  every person's collection, serves the pages) and **one or more camera stations** (a Linux
  computer with a USB webcam), on the same machine or not. A house with several cameras or a
  phone uses this.

## 0. The desktop program (AppImage)

```bash
scripts/fetch-ocr-runtime.sh        # once: models/runtime/ (needs npm while it runs)
scripts/build-appimage.sh           # dist/Card_Scanner-<arch>.AppImage (about 52 MB)
./dist/Card_Scanner-x86_64.AppImage
```

- It is `card-server --app`. Its data is in `~/.mtg-scanner/` (`MTG_SCANNER_HOME=<folder>` puts it
  elsewhere): `data/` as a server's, plus `station_captures/` (captures waiting to be read).
- It opens the browser at `http://127.0.0.1:5000` (the first free port of 5000–5010). The first
  visit creates the admin account; a banner then offers **Download card data** (about 270 MB)
  and points at the picture index: build it (hours) or import a file from another Card Scanner
  (Admin > Card Data & Prices).
- The camera station runs beside it (its setup page, for the camera and crop: tray > Camera
  Settings, `http://127.0.0.1:8080`). Signed-in people claim it with **Use station**.
- **Tray icon:** Open, Camera Settings, the station's state, Restart, Quit. On a desktop without
  a tray: **Admin > Program** has Restart and Quit, or `Card_Scanner-x86_64.AppImage --quit`.
- **Network access** (Admin > Program, from the next start): phones and other computers on the
  network can reach it (they still sign in). Off, only this computer can.
- Starting it again while it runs opens the browser on the running one.
- Options: `--no-browser`, `--no-station`, `--no-tray`, `--port`, `--station-setup-port`, `--quit`.
- **Bringing a server's collection in:** the program starts empty. Download the server backup
  there (Admin > Storage & Backups > Download server backup), quit the program, then
  `Card_Scanner-x86_64.AppImage restore-server-backup <zip>` (into an empty `~/.mtg-scanner/data`:
  move a first try's folder away) and start it. Or, with both stopped, copy the server's `data/`
  folder to `~/.mtg-scanner/data`.
- **Not beside a server on the same computer:** both answer on 127.0.0.1 (the program then on
  5001), and a browser keeps one sign-in per address, so signing in to one signs you out of the
  other. Stop one first.
- The card data and the picture index are not in the AppImage; the OCR models and ONNX Runtime
  (CPU, and WebGPU when the computer has a GPU) are.

**Tried (2026-12-18), from outside the checkout, on a scratch `MTG_SCANNER_HOME`:** it started
(port 5001: 5000 was taken), loaded every model from inside the AppImage, showed the tray icon,
started the station (it signed in with its own token, opened the webcam, its setup page on
127.0.0.1); the admin created;
the card data downloaded (120,308 cards); the picture index copied in (not built or imported
there); two captures from the program's own station read (no card under the camera: to review);
Restart and Quit from the page, `--quit` (no process and no mount left). **Not tried:** opening the
browser, the tray's menu, a real card scanned, Network access from another device.

## 1. The server

### With Docker

```bash
cd deploy
docker compose up -d --build        # http://<this machine>:5000
```

- The data lives in `data/` beside the project (`../data` from `deploy/`): `server.db`, the
  card data, the picture index, `users/<id>/` per person, `logs/`.
- `SCANNER_PORT` (default 5000) and `SCANNER_BIND` (e.g. `127.0.0.1` to keep it to this machine)
  in `deploy/.env` or the environment; `SCANNER_UID` / `SCANNER_GID` for the owner of `data/`.
- **NVIDIA GPU:** `docker compose -f docker-compose.yml -f docker-compose.gpu.yml up -d`.
  Without a GPU, OCR runs on the CPU (reading takes about 1.4 s a card).
- To stamp the build into the logs and the support file (else "unknown build"):
  `CARD_BUILD=$(git rev-parse --short=12 HEAD) docker compose up -d --build`.

### Without Docker

```bash
cargo build --release -p card-server
scripts/fetch-ocr-runtime.sh        # fills models/runtime/ (needs npm while it runs)
./target/release/card-server --host 0.0.0.0 --port 5000 --data-dir data
```

- Options: `--host` (default `127.0.0.1`: this machine only), `--port` (5000), `--data-dir`
  (`data`); or `SCANNER_HOST`, `SCANNER_PORT`, `SCANNER_DATA_DIR`.
- `OCR_PROVIDER=auto|webgpu|cpu` (default auto). `ORT_DYLIB_PATH`, `CARD_OCR_BUNDLE` and
  `FOIL_NET_PATH` point at the runtime and models when they are not in the checkout.
- As a service: `deploy/systemd/card-server.service` (the instructions are at its top).
- One server per data folder: a second one exits with a message naming the first.

### First start

1. Open the page: the first visit creates the **admin** account. Data of the old single-user
   Python server found in the data folder is adopted into the admin's workspace.
2. **Admin > Card Data & Prices:** download the card data (Scryfall Card Catalog, about
   270 MB), then build the picture index (hours: it fetches every printing's picture), **or**
   import a picture index file from another server (Picture & Shield Index, same page).
3. **Admin > Users & Stations:** add the other people. Each gets a workspace of their own.

### Behind a reverse proxy (HTTPS)

Pass the original address: `X-Forwarded-Host` (and `Host`). Without it every change made from
the browser is refused as coming from another page. Station uploads and API tokens are not
affected.

## 2. A camera station

Each station needs a **station token**: on the server, Sharing & Stations > Camera Station
Tokens (personal: your own stations; an admin can make a shared one for a station anyone can
use).

### As an AppImage (with a tray icon)

```bash
scripts/build-station-appimage.sh   # dist/Card_Scanner_Station-<arch>.AppImage
./dist/Card_Scanner_Station-x86_64.AppImage
```

The setup page opens (http://localhost:8080): the server's address, the token, the camera. The
tray icon has Open Setup Page, Open Server, Restart and Quit. Its data is in
`~/.mtg-scanner-station/data/` (settings, captures waiting to be sent, `logs/station.log`).

### With Docker

```bash
cd deploy
SCANNER_SERVER=http://192.168.1.20:5000 SCANNER_STATION_TOKEN=<token> docker compose -f docker-compose.client.yml up -d
```

Also `SCANNER_CAMERA`, `SCANNER_STATION_ID`, `SCANNER_STATION_NAME`, `SCANNER_SETUP_PASSWORD`;
a value set here is shown as fixed on the setup page.

### Without Docker

```bash
cargo build --release -p card-station
./target/release/card-station --server http://192.168.1.20:5000 --token <token>
```

Options: `--id`, `--name`, `--setup-port` (8080; 0 = no setup page), `--no-tray`,
`--no-browser`, `--quit`. As a user service: `deploy/systemd/card-station.service`. Your user
must be in the `video` group. A station built from a checkout keeps its data in the checkout's
`data/` (beside a server's, when both run from there); `MTG_SCANNER_HOME=<folder>` puts it
elsewhere.

## 3. Updating

- **Docker:** `git pull && cd deploy && CARD_BUILD=$(git rev-parse --short=12 HEAD) docker compose up -d --build`.
- **Native:** stop the server, `git pull && cargo build --release`, start it.
- A new version migrates its databases when it opens them. Before updating a server with data
  you care about, take a backup (below).

## 4. Backups

- **Each person's:** automatic (only when something changed, the last 7 kept), or on demand,
  under Collection > Backups; downloaded and uploaded there.
- **The whole server:** Admin > Storage & Backups > Download server backup (every account,
  collection, photo and the picture index; not the card data, which downloads again). Keep it
  private: it holds password hashes and live sessions. Restore into an empty folder, with no
  server running on it:
  `card-server --data-dir <empty folder> restore-server-backup <file.zip>`.
- **From a script, while the server runs:** `scripts/backup-data.sh <data folder> <backup
  folder> [keep]` (each database copied consistently with SQLite's online backup, photos and
  index copied; the newest 7 kept). Needs `sqlite3`.

## 5. If something goes wrong

- **Logs:** `data/logs/app.log` (everything), `errors.log` (warnings and errors),
  `crash-server.log` (a crash, with where it happened); on a station `station.log` and
  `crash-station.log` in its data folder. Every start says which build it is.
- **The support file:** Admin > Storage & Backups > Support File (What goes in? / Download
  support file). One zip
  of plain text with keys, passwords, tokens, share links, people's names, addresses and this
  computer's name removed; card and camera names stay. Nothing is sent anywhere: read it, then
  decide whether to send it.
- **"Another card-server is already using the data folder":** a server is running on it (the
  message names the process), or was started twice.
- **A 403 "Requests from other web pages are not accepted":** a page of another address sent the
  request, or a reverse proxy rewrote `Host` without `X-Forwarded-Host`.
