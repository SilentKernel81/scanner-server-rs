//! Backups (porting plan, Phase 4): a user's backup holds the paper and Arena collections and
//! the photos, and restores them into the live databases; older single-`.db` backups still
//! work; a backup file from outside is checked whole; the whole server backs up to one zip that
//! restores into an empty folder as a working server; writes pause for a backup or a restore;
//! and two servers never share a data folder. Everything runs on temporary folders.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use card_server::backups::{self, Kind};
use card_server::build_router;
use card_server::reading::image_index::HASH_BYTES;
use card_server::reading::index_builder::write_image_index_generation_built;
use card_server::state::AppState;
use card_server::user_store::UserStore;
use card_server::{instance, server_backup};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tower::ServiceExt;

struct Dir(PathBuf);
impl Dir {
    fn new(prefix: &str) -> Self {
        let p = std::env::temp_dir().join(format!("{prefix}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&p).unwrap();
        Dir(p)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ------------------------------------------------------------------ a user's data, by hand

fn add_cards(store: &UserStore, name: &str, qty: i64) {
    let cdb = card_server::collection_db::CollectionDb::open(&store.collection_db()).unwrap();
    drop(cdb);
    let conn = Connection::open(store.collection_db()).unwrap();
    conn.execute(
        "INSERT INTO inventory (card_name, set_name, quantity, timestamp) VALUES (?1, 'Test Set', ?2, '2026-12-18 10:00:00')",
        rusqlite::params![name, qty],
    )
    .unwrap();
}

fn cards(path: &Path) -> i64 {
    Connection::open(path)
        .unwrap()
        .query_row("SELECT COALESCE(SUM(quantity), 0) FROM inventory", [], |r| r.get(0))
        .unwrap()
}

fn set_arena(store: &UserStore, qty: i64) {
    let conn = Connection::open(store.arena_inventory_db()).unwrap();
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         CREATE TABLE IF NOT EXISTS inventory (id INTEGER PRIMARY KEY, card_name TEXT, quantity INTEGER);
         DELETE FROM inventory;",
    )
    .unwrap();
    conn.execute("INSERT INTO inventory (card_name, quantity) VALUES ('Opt', ?1)", [qty]).unwrap();
}

fn put_photo(store: &UserStore, name: &str) {
    store.ensure_dirs().unwrap();
    std::fs::write(store.captures_dir().join(name), format!("jpeg of {name}")).unwrap();
}

fn user(d: &Dir, id: &str) -> UserStore {
    let s = UserStore::for_user(&d.0, id).unwrap();
    s.ensure_dirs().unwrap();
    s
}

#[test]
fn a_backup_holds_both_collections_and_the_photos_and_restores_them() {
    let d = Dir::new("bk-user");
    let store = user(&d, "u1");
    add_cards(&store, "Lightning Bolt", 4);
    set_arena(&store, 3);
    put_photo(&store, "aaaa.jpg");
    std::fs::create_dir_all(store.captures_dir().join("frames")).unwrap();
    std::fs::write(store.captures_dir().join("frames").join("x_frame.jpg"), b"debug").unwrap();

    let b = backups::create_backup(&store, "before the big load").unwrap();
    assert_eq!((b.cards, b.arena, b.photos, b.kind, b.format), (4, Some(3), 1, Kind::Manual, 2));

    // Things change: cards gone, Arena re-imported, the photo pruned
    add_cards(&store, "Counterspell", 2);
    Connection::open(store.collection_db()).unwrap().execute("DELETE FROM inventory WHERE card_name = 'Lightning Bolt'", []).unwrap();
    set_arena(&store, 10);
    std::fs::remove_file(store.captures_dir().join("aaaa.jpg")).unwrap();

    // A connection that stays open across the restore sees the restored content (the restore
    // goes through SQLite, not a file swap under it)
    let open = Connection::open(store.collection_db()).unwrap();
    let done = backups::restore_backup(&store, &b.id).unwrap();
    let seen: i64 = open
        .query_row("SELECT COALESCE(SUM(quantity), 0) FROM inventory", [], |r| r.get(0))
        .unwrap();
    assert_eq!(seen, 4);
    assert_eq!(cards(&store.collection_db()), 4);
    assert_eq!(cards(&store.arena_inventory_db()), 3);
    assert_eq!(std::fs::read(store.captures_dir().join("aaaa.jpg")).unwrap(), b"jpeg of aaaa.jpg");

    // What was there is the automatic backup made first: restoring it takes the restore back
    assert_eq!(done.previous.kind, Kind::Automatic);
    assert_eq!((done.previous.cards, done.previous.arena), (2, Some(10)));
    backups::restore_backup(&store, &done.previous.id).unwrap();
    assert_eq!(cards(&store.collection_db()), 2);
    assert_eq!(cards(&store.arena_inventory_db()), 10);
}

#[test]
fn older_single_db_backups_list_and_restore_and_leave_arena_alone() {
    let d = Dir::new("bk-old");
    let store = user(&d, "u1");
    add_cards(&store, "Island", 7);
    let bdir = store.root.join("backups");
    let old = bdir.join("2026-01-02_03-04-05.db");
    Connection::open(store.collection_db())
        .unwrap()
        .execute("VACUUM INTO ?1", [old.to_string_lossy()])
        .unwrap();
    std::fs::write(
        bdir.join("2026-01-02_03-04-05.json"),
        r#"{"note":"Manual snapshot","created_at":"2026-01-02 03:04:05 UTC","cards":7,"decks":0}"#,
    )
    .unwrap();
    add_cards(&store, "Forest", 1);
    set_arena(&store, 5);

    let list = backups::list_backups(&store).unwrap();
    let b = list.iter().find(|b| b.id == "2026-01-02_03-04-05").unwrap();
    assert_eq!((b.format, b.cards, b.arena, b.kind), (1, 7, None, Kind::Manual));
    backups::restore_backup(&store, &b.id).unwrap();
    assert_eq!(cards(&store.collection_db()), 7);
    assert_eq!(cards(&store.arena_inventory_db()), 5, "a backup without Arena leaves it as it is");
    // Downloaded as the .db it is
    let (path, name, temporary) = backups::backup_download(&store, &b.id).unwrap();
    assert_eq!((path, name.as_str(), temporary), (old, "collection-2026-01-02_03-04-05.db", false));
}

#[test]
fn a_downloaded_backup_restores_on_another_server_with_its_photos() {
    let a = Dir::new("bk-from");
    let from = user(&a, "u1");
    add_cards(&from, "Sol Ring", 1);
    set_arena(&from, 8);
    put_photo(&from, "p1.jpg");
    put_photo(&from, "p1_foil.jpg");
    let b = backups::create_backup(&from, "to move").unwrap();
    let (zip, name, temporary) = backups::backup_download(&from, &b.id).unwrap();
    assert!(temporary && name.ends_with(".zip"));

    let other = Dir::new("bk-to");
    let to = user(&other, "someone-else");
    let id = backups::add_uploaded_backup(&to, &zip, &name).unwrap();
    std::fs::remove_file(&zip).unwrap();
    let listed = backups::list_backups(&to).unwrap();
    let up = listed.iter().find(|x| x.id == id).unwrap();
    assert_eq!((up.cards, up.arena, up.photos), (1, Some(8), 2));
    assert!(up.note.contains("to move"), "{}", up.note);
    backups::restore_backup(&to, &id).unwrap();
    assert_eq!(cards(&to.collection_db()), 1);
    assert_eq!(cards(&to.arena_inventory_db()), 8);
    assert!(to.captures_dir().join("p1_foil.jpg").is_file());

    // An older .db uploads too
    let dbfile = other.0.join("old.db");
    Connection::open(from.collection_db()).unwrap().execute("VACUUM INTO ?1", [dbfile.to_string_lossy()]).unwrap();
    let id = backups::add_uploaded_backup(&to, &dbfile, "old.db").unwrap();
    assert_eq!(backups::list_backups(&to).unwrap().iter().find(|x| x.id == id).unwrap().cards, 1);
}

fn zip_with(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut out);
        for (name, data) in entries {
            z.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(data).unwrap();
        }
        z.finish().unwrap();
    }
    out.into_inner()
}

#[test]
fn a_backup_file_from_outside_is_checked_whole() {
    let d = Dir::new("bk-bad");
    let store = user(&d, "u1");
    add_cards(&store, "Plains", 2);
    let db = d.0.join("c.db");
    Connection::open(store.collection_db()).unwrap().execute("VACUUM INTO ?1", [db.to_string_lossy()]).unwrap();
    let dbbytes = std::fs::read(&db).unwrap();
    let try_zip = |entries: &[(&str, &[u8])]| -> String {
        let f = d.0.join("up.zip");
        std::fs::write(&f, zip_with(entries)).unwrap();
        match backups::add_uploaded_backup(&store, &f, "up.zip") {
            Ok(id) => panic!("accepted as {id}"),
            Err(e) => e.to_string(),
        }
    };
    let before = std::fs::read_dir(store.root.join("backups")).unwrap().count();

    // Names that would land outside the backup's folder, or aren't this format's
    for name in ["../evil.db", "captures/../../evil.jpg", "captures/x.sh", "notes.txt", "/etc/passwd"] {
        let e = try_zip(&[("collection.db", &dbbytes), (name, b"x")]);
        assert!(e.contains("unexpected"), "{name}: {e}");
    }
    // No collection, not a database, the old Python server's backup, not a zip
    assert!(try_zip(&[("info.json", b"{}")]).contains("not a backup"));
    assert!(try_zip(&[("collection.db", b"SQLite format 3\0 but no")]).contains("collection is"));
    assert!(try_zip(&[("2025-01-01_00-00-00/backup.db", &dbbytes)]).contains("old Python server"));
    let junk = d.0.join("junk.bin");
    std::fs::write(&junk, b"hello").unwrap();
    assert!(backups::add_uploaded_backup(&store, &junk, "junk.bin").is_err());
    // A database that is not a collection
    let other = d.0.join("o.db");
    Connection::open(&other).unwrap().execute_batch("CREATE TABLE t (x)").unwrap();
    assert!(backups::add_uploaded_backup(&store, &other, "o.db").unwrap_err().to_string().contains("no inventory"));

    // Nothing was added, and nothing half-made stays behind
    assert_eq!(std::fs::read_dir(store.root.join("backups")).unwrap().count(), before);
    assert_eq!(cards(&store.collection_db()), 2);
}

#[test]
fn only_the_last_automatic_backups_are_kept() {
    let d = Dir::new("bk-keep");
    let store = user(&d, "u1");
    add_cards(&store, "Swamp", 1);
    let mine = backups::create_backup(&store, "mine").unwrap();
    for _ in 0..(backups::KEEP_AUTOMATIC + 2) {
        backups::restore_backup(&store, &mine.id).unwrap();
    }
    let list = backups::list_backups(&store).unwrap();
    assert_eq!(list.iter().filter(|b| b.kind == Kind::Automatic).count(), backups::KEEP_AUTOMATIC);
    assert!(list.iter().any(|b| b.id == mine.id), "the user's own are kept");
}

// ------------------------------------------------------------------ the instance lock

#[test]
fn a_second_server_on_the_same_data_folder_is_refused() {
    let d = Dir::new("lock");
    let first = instance::lock_data_dir(&d.0).unwrap();
    let err = instance::lock_data_dir(&d.0).unwrap_err();
    assert!(err.contains("Another card-server"), "{err}");
    assert!(err.contains(&std::process::id().to_string()), "names the holder: {err}");
    // Another folder is fine
    let other = Dir::new("lock2");
    drop(instance::lock_data_dir(&other.0).unwrap());
    drop(first);
    instance::lock_data_dir(&d.0).unwrap();
}

#[test]
fn the_binary_refuses_a_second_server() {
    let d = Dir::new("lock-bin");
    let _held = instance::lock_data_dir(&d.0).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_card-server"))
        .args(["--data-dir", d.0.to_str().unwrap(), "--port", "0"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("Another card-server is already using the data folder"), "{err}");
    assert!(!d.0.join("server.db").exists(), "nothing was opened");
}

// ------------------------------------------------------------------ through the server

async fn send(app: &axum::Router, req: Request<Body>) -> (StatusCode, Vec<u8>) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    (status, axum::body::to_bytes(res.into_body(), 1 << 30).await.unwrap().to_vec())
}

fn json_req(method: &str, uri: &str, cookie: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header("cookie", cookie)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn get(uri: &str, cookie: &str) -> Request<Body> {
    Request::builder().uri(uri).header("cookie", cookie).body(Body::empty()).unwrap()
}

async fn login(app: &axum::Router, user: &str, pw: &str) -> String {
    let res = app
        .clone()
        .oneshot(json_req("POST", "/api/auth/login", "", json!({"username": user, "password": pw})))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK, "login {user}");
    res.headers().get("set-cookie").unwrap().to_str().unwrap().split(';').next().unwrap().to_string()
}

/// A server with an admin and a member, each with cards and a photo, and a picture index.
async fn populated(d: &Dir) -> (AppState, axum::Router, String, String) {
    let state = AppState::open(&d.0).unwrap();
    let app = build_router(state.clone());
    let boot = app
        .clone()
        .oneshot(json_req("POST", "/api/auth/bootstrap", "", json!({"username":"admin","display_name":"Admin","password":"secretpassword123"})))
        .await
        .unwrap();
    let admin = boot.headers().get("set-cookie").unwrap().to_str().unwrap().split(';').next().unwrap().to_string();
    let (c, _) = send(&app, json_req("POST", "/api/admin/users", &admin, json!({"username":"bob","display_name":"Bob","password":"bobspassword123","role":"member"}))).await;
    assert_eq!(c, StatusCode::CREATED);
    let bob = login(&app, "bob", "bobspassword123").await;
    for (cookie, name, qty) in [(&admin, "Llanowar Elves", 3), (&bob, "Dark Ritual", 9)] {
        let (c, out) = send(&app, json_req("POST", "/api/collection", cookie, json!({"card_name": name, "set_name": "Test", "quantity": qty}))).await;
        assert!(c.is_success(), "{c} {}", String::from_utf8_lossy(&out));
    }
    let bob_id = state.db.list_users().unwrap().into_iter().find(|u| u.username == "bob").unwrap().id;
    put_photo(&state.user_store(&bob_id).unwrap(), "bobs.jpg");
    set_arena(&state.user_store(&bob_id).unwrap(), 12);
    let fps: Vec<(String, [u8; HASH_BYTES])> = (0..50).map(|i| (format!("card-{i}"), [i as u8; HASH_BYTES])).collect();
    write_image_index_generation_built(&d.0.join("image_index"), &fps, &[], Some("2026-12-01 00:00:00")).unwrap();
    (state, app, admin, bob)
}

async fn collection_total(app: &axum::Router, cookie: &str) -> i64 {
    let (c, out) = send(app, get("/api/collection/stats", cookie)).await;
    assert_eq!(c, StatusCode::OK, "{}", String::from_utf8_lossy(&out));
    let v: Value = serde_json::from_slice(&out).unwrap();
    v["total_cards"].as_i64().or_else(|| v["stats"]["total_cards"].as_i64()).unwrap_or_else(|| panic!("{v}"))
}

#[tokio::test]
async fn a_server_backup_restores_into_an_empty_folder_as_a_working_server() {
    let d = Dir::new("srv-from");
    let (state, app, admin, bob) = populated(&d).await;
    assert_eq!(collection_total(&app, &bob).await, 9);

    // Members can't take it
    assert_eq!(send(&app, get("/api/admin/server-backup", &bob)).await.0, StatusCode::FORBIDDEN);
    // Taken while the server runs (its databases open, their writes still in the WAL)
    let (c, zip) = send(&app, get("/api/admin/server-backup", &admin)).await;
    assert_eq!(c, StatusCode::OK, "{}", String::from_utf8_lossy(&zip));
    let leftovers: Vec<_> = std::fs::read_dir(&d.0).unwrap().flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.starts_with('.'))
        .collect();
    assert!(leftovers.is_empty(), "temporaries left: {leftovers:?}");
    let file = d.0.join("backup.zip");
    std::fs::write(&file, &zip).unwrap();

    // Into an empty folder, offline
    let e = Dir::new("srv-to");
    let target = e.0.join("data");
    let done = server_backup::restore(&file, &target).unwrap();
    assert_eq!(done.users, 2);
    assert_eq!(done.photos, 1);
    assert_eq!(done.index.as_ref().unwrap().count, 50);
    // Never over a server
    let again = server_backup::restore(&file, &target).unwrap_err();
    assert!(again.contains("already holds a server"), "{again}");
    // Never beside a running one
    let f = Dir::new("srv-locked");
    let _held = instance::lock_data_dir(&f.0).unwrap();
    assert!(server_backup::restore(&file, &f.0).unwrap_err().contains("Another card-server"));

    // The restored server: same accounts, collections, Arena, photos and picture index
    let restored = AppState::open(&target).unwrap();
    let app2 = build_router(restored.clone());
    let bob2 = login(&app2, "bob", "bobspassword123").await;
    let admin2 = login(&app2, "admin", "secretpassword123").await;
    assert_eq!(collection_total(&app2, &bob2).await, 9);
    assert_eq!(collection_total(&app2, &admin2).await, 3);
    let bob_id = restored.db.list_users().unwrap().into_iter().find(|u| u.username == "bob").unwrap().id;
    let bob_store = restored.user_store(&bob_id).unwrap();
    assert_eq!(std::fs::read(bob_store.captures_dir().join("bobs.jpg")).unwrap(), b"jpeg of bobs.jpg");
    assert_eq!(cards(&bob_store.arena_inventory_db()), 12);
    assert_eq!(restored.reading.health().image_index_count, 50);
    // A session from the old server still works too (sessions are in server.db)
    assert_eq!(collection_total(&app2, &bob).await, 9);
    drop(state);
}

#[tokio::test]
async fn a_server_backup_file_from_outside_is_checked_whole() {
    let d = Dir::new("srv-bad");
    let db = d.0.join("s.db");
    Connection::open(&db).unwrap().execute_batch("CREATE TABLE users (id TEXT)").unwrap();
    let dbbytes = std::fs::read(&db).unwrap();
    let info = serde_json::to_vec(&json!({"format": 1, "server": "card-server-rs", "created_at": "x", "users": [], "index_printings": null})).unwrap();
    let attempt = |entries: &[(&str, &[u8])]| -> (String, PathBuf) {
        let f = d.0.join(format!("{}.zip", uuid::Uuid::new_v4().simple()));
        std::fs::write(&f, zip_with(entries)).unwrap();
        let target = d.0.join(format!("t-{}", uuid::Uuid::new_v4().simple()));
        (server_backup::restore(&f, &target).unwrap_err(), target)
    };
    for name in ["users/../../x/collection.db", "users/a b/collection.db", "users/u1/captures/../../server.db", "cards_database.db", "users/u1/backups/x.db"] {
        let (e, target) = attempt(&[("server-backup.json", &info), ("server.db", &dbbytes), (name, b"x")]);
        assert!(e.contains("unexpected"), "{name}: {e}");
        assert!(!target.join("server.db").exists());
    }
    let (e, _) = attempt(&[("server.db", &dbbytes)]);
    assert!(e.contains("not a server backup"), "{e}");
    let newer = serde_json::to_vec(&json!({"format": 99, "server": "x", "created_at": "x", "users": [], "index_printings": null})).unwrap();
    let (e, _) = attempt(&[("server-backup.json", &newer), ("server.db", &dbbytes)]);
    assert!(e.contains("newer version"), "{e}");
    let (e, target) = attempt(&[("server-backup.json", &info), ("server.db", &dbbytes), ("users/u1/collection.db", b"garbage")]);
    assert!(e.contains("collection.db of user u1"), "{e}");
    assert!(!target.join("server.db").exists() && !target.join("users").join("u1").exists(), "nothing put in place");
}

#[tokio::test]
async fn writes_wait_for_a_restore_and_a_restore_waits_for_writes() {
    let d = Dir::new("gate");
    let (state, app, admin, _bob) = populated(&d).await;
    let (c, out) = send(&app, json_req("POST", "/api/backups", &admin, json!({"note": "x"}))).await;
    assert_eq!(c, StatusCode::CREATED, "{}", String::from_utf8_lossy(&out));
    let id = serde_json::from_slice::<Value>(&out).unwrap()["backup"]["id"].as_str().unwrap().to_string();

    // A write in flight (held as a request holds it): the restore waits for it
    let writing = state.maintenance.clone().read_owned().await;
    let restore = tokio::spawn({
        let (app, admin, id) = (app.clone(), admin.clone(), id.clone());
        async move { send(&app, json_req("POST", &format!("/api/backups/{id}/restore"), &admin, json!({}))).await }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!restore.is_finished(), "the restore went ahead during a write");
    drop(writing);
    let (c, out) = tokio::time::timeout(Duration::from_secs(10), restore).await.unwrap().unwrap();
    assert_eq!(c, StatusCode::OK, "{}", String::from_utf8_lossy(&out));

    // A restore (or snapshot) in progress: a write through the routes waits for it
    let hold = state.maintenance.clone().write_owned().await;
    let write = tokio::spawn({
        let (app, admin) = (app.clone(), admin.clone());
        async move { send(&app, json_req("POST", "/api/collection", &admin, json!({"card_name": "Giant Growth", "set_name": "Test", "quantity": 1}))).await }
    });
    // Reads go on meanwhile
    let (c, _) = tokio::time::timeout(Duration::from_secs(5), send(&app, get("/api/collection/stats", &admin))).await.unwrap();
    assert_eq!(c, StatusCode::OK);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!write.is_finished(), "a write went ahead during a restore");
    drop(hold);
    let (c, _) = tokio::time::timeout(Duration::from_secs(10), write).await.unwrap().unwrap();
    assert!(c.is_success());
    assert_eq!(collection_total(&app, &admin).await, 4);
}

#[test]
fn a_scheduled_backup_is_made_only_when_something_changed() {
    let d = Dir::new("bk-sched");
    let store = user(&d, "u1");
    // Nothing to keep yet
    assert!(backups::create_scheduled(&store).unwrap().is_none());
    add_cards(&store, "Mox Pearl", 1);
    let first = backups::create_scheduled(&store).unwrap().expect("a change: made");
    assert_eq!(first.kind, Kind::Scheduled);
    // Nothing changed: none, however often the schedule runs
    for _ in 0..3 {
        assert!(backups::create_scheduled(&store).unwrap().is_none());
    }
    // The Arena collection counts as a change too
    set_arena(&store, 2);
    assert!(backups::create_scheduled(&store).unwrap().is_some());
    // The newest backup of any kind counts: after the user's own, the same state is not
    // backed up again by the schedule
    add_cards(&store, "Mox Jet", 1);
    backups::create_backup(&store, "mine").unwrap();
    assert!(backups::create_scheduled(&store).unwrap().is_none());
    let list = backups::list_backups(&store).unwrap();
    assert_eq!(list.iter().filter(|b| b.kind == Kind::Scheduled).count(), 2);
    // And they rotate: only the last KEEP_SCHEDULED stay
    for i in 0..(backups::KEEP_SCHEDULED + 2) {
        add_cards(&store, &format!("Card {i}"), 1);
        assert!(backups::create_scheduled(&store).unwrap().is_some());
    }
    let list = backups::list_backups(&store).unwrap();
    assert_eq!(list.iter().filter(|b| b.kind == Kind::Scheduled).count(), backups::KEEP_SCHEDULED);
}

#[tokio::test]
async fn a_backup_over_2_mb_goes_through_the_routes_both_ways() {
    let d = Dir::new("bk-route");
    let (state, app, _admin, bob) = populated(&d).await;
    let bob_id = state.db.list_users().unwrap().into_iter().find(|u| u.username == "bob").unwrap().id;
    let store = state.user_store(&bob_id).unwrap();
    // A photo that doesn't compress, so the zip is well over the server's usual 2 MB limit
    let noise: Vec<u8> = (0..3_000_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    std::fs::write(store.captures_dir().join("big.jpg"), &noise).unwrap();

    let (c, out) = send(&app, json_req("POST", "/api/backups", &bob, json!({"note": "big"}))).await;
    assert_eq!(c, StatusCode::CREATED, "{}", String::from_utf8_lossy(&out));
    let id = serde_json::from_slice::<Value>(&out).unwrap()["backup"]["id"].as_str().unwrap().to_string();
    let (c, zip) = send(&app, get(&format!("/api/backups/{id}/download"), &bob)).await;
    assert_eq!(c, StatusCode::OK);
    assert!(zip.len() > 2 * 1024 * 1024, "{} bytes", zip.len());

    // The collection and the photo go; the upload brings them back
    std::fs::remove_file(store.captures_dir().join("big.jpg")).unwrap();
    Connection::open(store.collection_db()).unwrap().execute("DELETE FROM inventory", []).unwrap();
    let b = "----backupuploadtest";
    let mut body = format!(
        "--{b}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"mine.zip\"\r\nContent-Type: application/zip\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(&zip);
    body.extend_from_slice(format!("\r\n--{b}--\r\n").as_bytes());
    let req = Request::builder()
        .method("POST")
        .uri("/api/backups/upload")
        .header("cookie", &bob)
        .header("content-type", format!("multipart/form-data; boundary={b}"))
        .body(Body::from(body))
        .unwrap();
    let (c, out) = send(&app, req).await;
    assert_eq!(c, StatusCode::OK, "{}", String::from_utf8_lossy(&out));
    let res: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!((res["cards"].as_i64(), res["arena"].as_i64()), (Some(9), Some(12)));
    assert_eq!(collection_total(&app, &bob).await, 9);
    assert_eq!(std::fs::read(store.captures_dir().join("big.jpg")).unwrap(), noise);
    // No temporaries left in the backups folder
    let stray: Vec<_> = std::fs::read_dir(store.root.join("backups")).unwrap().flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.starts_with('.'))
        .collect();
    assert!(stray.is_empty(), "{stray:?}");
}

// ------------------------------------------------------------------ others.db (Phase 6)

fn import_other(store: &UserStore, name: &str, qty: i64) {
    let db = card_server::others::OthersDb::open(&store.others_db()).unwrap();
    let card = card_server::others::NewCard {
        card_name: "Mountain".into(),
        set_name: "Test Set".into(),
        finish: "regular".into(),
        quantity: qty,
        ..Default::default()
    };
    db.import_collection(name, vec![card], "Moxfield", "x.csv", true).unwrap();
}

fn other_cards(store: &UserStore) -> Vec<(String, i64)> {
    let db = card_server::others::OthersDb::open(&store.others_db()).unwrap();
    db.collections().unwrap().into_iter().map(|c| (c.name, c.cards)).collect()
}

#[tokio::test]
async fn other_peoples_collections_are_in_every_backup() {
    // A user's backup, its download uploaded elsewhere, the scheduled one, and the server's
    let d = Dir::new("bk-others");
    let store = user(&d, "u1");
    add_cards(&store, "Island", 1);
    import_other(&store, "Sam", 3);
    let b = backups::create_backup(&store, "with Sam").unwrap();
    import_other(&store, "Sam", 9);
    import_other(&store, "Ana", 1);
    backups::restore_backup(&store, &b.id).unwrap();
    assert_eq!(other_cards(&store), vec![("Sam".to_string(), 3)]);

    // An older backup without others.db leaves the live one alone (as with Arena)
    let old = backups::create_backup(&store, "no others").unwrap();
    std::fs::remove_file(store.root.join("backups").join(&old.id).join("others.db")).unwrap();
    import_other(&store, "Ana", 2);
    backups::restore_backup(&store, &old.id).unwrap();
    assert_eq!(other_cards(&store), vec![("Ana".to_string(), 2), ("Sam".to_string(), 3)]);

    // Downloaded and uploaded on another server
    let (zip, name, _) = backups::backup_download(&store, &b.id).unwrap();
    let other = Dir::new("bk-others-to");
    let to = user(&other, "u2");
    let id = backups::add_uploaded_backup(&to, &zip, &name).unwrap();
    std::fs::remove_file(&zip).unwrap();
    backups::restore_backup(&to, &id).unwrap();
    assert_eq!(other_cards(&to), vec![("Sam".to_string(), 3)]);

    // A change there alone is a change for the schedule; a user with only an import is backed up
    let only = user(&d, "u3");
    import_other(&only, "Sam", 1);
    assert!(backups::create_scheduled(&only).unwrap().is_some(), "an import alone is something to keep");
    assert!(backups::create_scheduled(&only).unwrap().is_none());
    let db = card_server::others::OthersDb::open(&only.others_db()).unwrap();
    db.buy(db.collections().unwrap()[0].id, &[(1, 1)]).unwrap();
    assert!(backups::create_scheduled(&only).unwrap().is_some(), "a buy-list change is seen");

    // The whole server's backup holds it and puts it back
    let e = Dir::new("srv-others");
    let (state, app, _admin, bob) = populated(&e).await;
    let bob_id = state.db.list_users().unwrap().into_iter().find(|u| u.username == "bob").unwrap().id;
    import_other(&state.user_store(&bob_id).unwrap(), "Sam", 4);
    let admin = login(&app, "admin", "secretpassword123").await;
    let (c, bytes) = send(&app, get("/api/admin/server-backup", &admin)).await;
    assert_eq!(c, StatusCode::OK);
    let file = e.0.join("backup.zip");
    std::fs::write(&file, &bytes).unwrap();
    let f = Dir::new("srv-others-to");
    server_backup::restore(&file, &f.0.join("data")).unwrap();
    let restored = UserStore::for_user(&f.0.join("data"), &bob_id).unwrap();
    assert_eq!(other_cards(&restored), vec![("Sam".to_string(), 4)]);
    let _ = bob;
}
