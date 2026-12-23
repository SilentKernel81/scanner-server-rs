//! The picture index as one file (porting plan, Phase 3): exported whole and checked, imported
//! only when every part is whole (a damaged, foreign, incomplete or oversized file changes
//! nothing), the index it replaces kept as the one backup, an older server's 3-file export
//! accepted, and the admin routes. Everything runs on temporary folders.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use card_server::reading::image_index::HASH_BYTES;
use card_server::reading::index_archive::{self, IndexFiles, Rows};
use card_server::reading::index_builder::{
    write_image_index_generation_built, write_shield_index_generation_built,
};
use card_server::reading::set_symbol::PATCH_BYTES;
use card_server::state::AppState;
use card_server::build_router;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use tower::ServiceExt;

struct Dir(PathBuf);
impl Dir {
    fn new(prefix: &str) -> Self {
        let p = std::env::temp_dir().join(format!("{prefix}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&p).unwrap();
        Dir(p)
    }
    fn index(&self) -> PathBuf {
        self.0.join("image_index")
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `n` printings with distinct fingerprints derived from `seed`; every third has a back; every
/// second has a shield.
fn sample(n: usize, seed: u8) -> IndexFiles {
    let id = |i: usize| format!("{:08x}-0000-4000-8000-{:012x}", seed as usize, i);
    let item = |i: usize, len: usize| -> Vec<u8> {
        (0..len).map(|k| (i * 31 + k * 7 + seed as usize) as u8).collect()
    };
    let front = Rows {
        ids: (0..n).map(id).collect(),
        items: (0..n).flat_map(|i| item(i, HASH_BYTES)).collect(),
    };
    let back_rows: Vec<usize> = (0..n).step_by(3).collect();
    let backs = Rows {
        ids: back_rows.iter().map(|&i| id(i)).collect(),
        items: back_rows.iter().flat_map(|&i| item(i + 1000, HASH_BYTES)).collect(),
    };
    let shield_rows: Vec<usize> = (0..n).step_by(2).collect();
    let shields = Rows {
        ids: shield_rows.iter().map(|&i| id(i)).collect(),
        items: shield_rows.iter().flat_map(|&i| item(i + 2000, PATCH_BYTES)).collect(),
    };
    IndexFiles {
        built: Some(format!("2026-11-0{} 10:00:00", seed % 9 + 1)),
        front,
        backs: Some(backs),
        shields: Some((shields, Some("2026-11-01 09:00:00".into()))),
    }
}

/// Publish `files` into `index_dir` as the builder does.
fn publish(index_dir: &Path, files: &IndexFiles) {
    let fps = |r: &Rows| -> Vec<(String, [u8; HASH_BYTES])> {
        r.ids
            .iter()
            .zip(r.items.chunks_exact(HASH_BYTES))
            .map(|(i, h)| (i.clone(), h.try_into().unwrap()))
            .collect()
    };
    let backs = files.backs.as_ref().map(fps).unwrap_or_default();
    write_image_index_generation_built(index_dir, &fps(&files.front), &backs, files.built.as_deref()).unwrap();
    if let Some((ref s, ref built)) = files.shields {
        let entries: Vec<(String, Vec<u8>)> =
            s.ids.iter().zip(s.items.chunks_exact(PATCH_BYTES)).map(|(i, p)| (i.clone(), p.to_vec())).collect();
        write_shield_index_generation_built(index_dir, &entries, built.as_deref()).unwrap();
    }
}

fn zip_of(files: &IndexFiles) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    index_archive::write_archive(files, &mut out).unwrap();
    out.into_inner()
}

fn assert_same(a: &IndexFiles, b: &IndexFiles) {
    assert_eq!(a.front, b.front);
    assert_eq!(a.backs, b.backs);
    assert_eq!(a.shields.as_ref().map(|s| &s.0), b.shields.as_ref().map(|s| &s.0));
    assert_eq!(a.built, b.built);
}

/// A zip of raw entries, for files no export of ours would write.
fn raw_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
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

fn sha(b: &[u8]) -> String {
    hex::encode(Sha256::digest(b))
}

/// An index as the legacy Python server exports it: three files, its own names, no backs.
fn legacy_zip(files: &IndexFiles) -> Vec<u8> {
    let ids: String = files.front.ids.iter().map(|i| format!("{i}\n")).collect();
    let manifest = json!({
        "descriptor": "phash_rgb_v1", "count": files.front.ids.len(), "hash_bytes": HASH_BYTES,
        "built": "2026-10-22 09:47:00", "generation": "1792000000-abcdef12",
        "ids": "ids-1792000000-abcdef12.txt", "hashes": "hashes-1792000000-abcdef12.bin",
        "ids_sha256": sha(ids.as_bytes()), "hashes_sha256": sha(&files.front.items),
    });
    raw_zip(&[
        ("manifest.json", serde_json::to_vec_pretty(&manifest).unwrap().as_slice()),
        ("ids-1792000000-abcdef12.txt", ids.as_bytes()),
        ("hashes-1792000000-abcdef12.bin", &files.front.items),
    ])
}

#[test]
fn an_exported_index_imports_whole_elsewhere() {
    let (a, b) = (Dir::new("idx-a"), Dir::new("idx-b"));
    let original = sample(300, 1);
    publish(&a.index(), &original);

    let current = index_archive::read_current(&a.index()).unwrap().unwrap();
    assert_same(&current, &original);
    let zip = zip_of(&current);
    let read = index_archive::read_archive(Cursor::new(&zip)).unwrap();
    assert_same(&read, &original);

    // Into a server with no index: nothing to back up
    let done = index_archive::import(&b.0, &b.index(), &read).unwrap();
    assert!(!done.unchanged && !done.backup);
    assert_eq!((done.count, done.backs, done.shields), (300, 100, Some(150)));
    let there = index_archive::read_current(&b.index()).unwrap().unwrap();
    assert_same(&there, &original);
    assert_eq!(there.built.as_deref(), Some("2026-11-02 10:00:00"), "keeps its own build time");

    // The same file again: nothing changes, and no backup replaces a good older one
    let again = index_archive::import(&b.0, &b.index(), &read).unwrap();
    assert!(again.unchanged && !again.backup);
    assert!(!index_archive::backup_path(&b.0).exists());
}

#[test]
fn an_import_keeps_the_index_it_replaces_as_the_backup() {
    let d = Dir::new("idx-backup");
    let old = sample(120, 2);
    publish(&d.index(), &old);
    let new = sample(150, 3);
    let done = index_archive::import(&d.0, &d.index(), &new).unwrap();
    assert!(done.backup && !done.unchanged);
    assert_same(&index_archive::read_current(&d.index()).unwrap().unwrap(), &new);
    // The backup is the old index, and imports back
    let (count, built) = index_archive::backup_info(&d.0).unwrap();
    assert_eq!((count, built.as_deref()), (120, Some("2026-11-03 10:00:00")));
    let backup = std::fs::File::open(index_archive::backup_path(&d.0)).unwrap();
    let back = index_archive::read_archive(backup).unwrap();
    assert_same(&back, &old);
    // Only the current generation's files are left in the folder
    let names: Vec<String> = std::fs::read_dir(d.index()).unwrap().flatten()
        .map(|e| e.file_name().to_string_lossy().to_string()).collect();
    assert_eq!(names.iter().filter(|n| n.starts_with("hashes-")).count(), 1, "{names:?}");
    assert_eq!(names.iter().filter(|n| n.starts_with("shields-")).count(), 1, "{names:?}");
}

#[test]
fn an_older_servers_export_imports_and_keeps_the_shields() {
    let d = Dir::new("idx-legacy");
    let mine = sample(80, 4);
    publish(&d.index(), &mine);
    let theirs = sample(200, 5);
    let read = index_archive::read_archive(Cursor::new(legacy_zip(&theirs))).unwrap();
    assert!(read.backs.is_none() && read.shields.is_none());
    let done = index_archive::import(&d.0, &d.index(), &read).unwrap();
    assert_eq!((done.count, done.shields), (200, None));
    let now = index_archive::read_current(&d.index()).unwrap().unwrap();
    assert_eq!(now.front, theirs.front);
    assert_eq!(now.built.as_deref(), Some("2026-10-22 09:47:00"));
    assert_eq!(now.shields.unwrap().0, mine.shields.unwrap().0, "the server's own shields are kept");
}

#[test]
fn a_bad_file_is_refused_and_changes_nothing() {
    let good = sample(60, 6);
    let zip = zip_of(&good);
    let refused = |bytes: Vec<u8>| index_archive::read_archive(Cursor::new(bytes)).unwrap_err().0;

    // Not a zip at all
    assert!(refused(b"not a zip".to_vec()).contains("not a picture index"));

    // A fingerprint changed: its checksum no longer holds
    let mut files = good.clone();
    files.front.items[5] ^= 0xff;
    let tampered = {
        let ids: String = good.front.ids.iter().map(|i| format!("{i}\n")).collect();
        let m = json!({"descriptor": "phash_rgb_v1", "count": 60, "hash_bytes": HASH_BYTES,
            "ids": "ids.txt", "hashes": "hashes.bin",
            "ids_sha256": sha(ids.as_bytes()), "hashes_sha256": sha(&good.front.items)});
        raw_zip(&[("manifest.json", m.to_string().as_bytes()), ("ids.txt", ids.as_bytes()), ("hashes.bin", &files.front.items)])
    };
    assert!(refused(tampered).contains("checksums"));

    // Another fingerprint
    let foreign = {
        let m = json!({"descriptor": "phash_rgb_v2", "count": 1, "ids": "ids.txt", "hashes": "hashes.bin"});
        raw_zip(&[("manifest.json", m.to_string().as_bytes()), ("ids.txt", b"x\n"), ("hashes.bin", &[0u8; HASH_BYTES])])
    };
    assert!(refused(foreign).contains("another kind"));

    // A file more than the manifests name
    let mut extra_entries: Vec<(String, Vec<u8>)> = Vec::new();
    {
        let mut z = zip::ZipArchive::new(Cursor::new(&zip)).unwrap();
        for i in 0..z.len() {
            let mut f = z.by_index(i).unwrap();
            let mut buf = Vec::new();
            std::io::Read::read_to_end(&mut f, &mut buf).unwrap();
            extra_entries.push((f.name().unwrap().to_string(), buf));
        }
    }
    extra_entries.push(("../../evil.sh".into(), b"rm -rf /".to_vec()));
    let refs: Vec<(&str, &[u8])> = extra_entries.iter().map(|(n, d)| (n.as_str(), d.as_slice())).collect();
    assert!(refused(raw_zip(&refs)).contains("not complete"));

    // A manifest naming a path, not a file
    let pathy = {
        let m = json!({"descriptor": "phash_rgb_v1", "count": 1, "ids": "../ids.txt", "hashes": "hashes.bin"});
        raw_zip(&[("manifest.json", m.to_string().as_bytes())])
    };
    assert!(refused(pathy).contains("not a picture index"));

    // Bigger than its manifest allows (a small file that would unpack to gigabytes): refused
    // from the zip's directory, before unpacking
    let bomb = {
        let m = json!({"descriptor": "phash_rgb_v1", "count": 1, "hash_bytes": HASH_BYTES,
            "ids": "ids.txt", "hashes": "hashes.bin", "ids_sha256": "", "hashes_sha256": ""});
        let zeros = vec![0u8; 8 * 1024 * 1024];
        let mut out = Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut out);
            let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            z.start_file("manifest.json", opts).unwrap();
            z.write_all(m.to_string().as_bytes()).unwrap();
            z.start_file("ids.txt", opts).unwrap();
            z.write_all(b"x\n").unwrap();
            z.start_file("hashes.bin", opts).unwrap();
            z.write_all(&zeros).unwrap();
            z.finish().unwrap();
        }
        out.into_inner()
    };
    assert!(bomb.len() < 100_000, "the file itself is small");
    assert!(refused(bomb).contains("not complete"));
}

// ------------------------------------------------------------------ the admin routes

async fn send(app: &axum::Router, req: Request<Body>) -> (StatusCode, Vec<u8>) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    (status, axum::body::to_bytes(res.into_body(), 1 << 28).await.unwrap().to_vec())
}

fn multipart(bytes: &[u8]) -> (String, Vec<u8>) {
    let b = "----indexuploadtest";
    let mut body = format!(
        "--{b}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"index.zip\"\r\nContent-Type: application/zip\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{b}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={b}"), body)
}

#[tokio::test]
async fn admins_export_and_import_through_the_routes() {
    let d = Dir::new("idx-routes");
    let state = AppState::open(&d.0).unwrap();
    let app = build_router(state.clone());
    let boot = app
        .clone()
        .oneshot(
            Request::builder().method("POST").uri("/api/auth/bootstrap")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"username":"admin","display_name":"Admin","password":"secretpassword123"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    let cookie = boot.headers().get("set-cookie").unwrap().to_str().unwrap().split(';').next().unwrap().to_string();
    let get = |uri: &str| Request::builder().uri(uri).header("cookie", &cookie).body(Body::empty()).unwrap();

    // No index yet
    assert_eq!(send(&app, get("/api/admin/index/export")).await.0, StatusCode::NOT_FOUND);
    assert_eq!(send(&app, get("/api/admin/index/backup")).await.0, StatusCode::NOT_FOUND);

    // Import one (bigger than the server's usual 2 MB upload limit)
    let files = sample(25_000, 7);
    let zip = zip_of(&files);
    assert!(zip.len() > 2 * 1024 * 1024, "{} bytes", zip.len());
    let (ct, body) = multipart(&zip);
    let post = |ct: &str, body: Vec<u8>| Request::builder().method("POST").uri("/api/admin/index/import")
        .header("cookie", &cookie).header("content-type", ct).body(Body::from(body)).unwrap();
    let (code, out) = send(&app, post(&ct, body.clone())).await;
    assert_eq!(code, StatusCode::OK, "{}", String::from_utf8_lossy(&out));
    let res: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(res["imported"]["count"], 25_000);
    // The reader uses it at once
    assert_eq!(state.reading.health().image_index_count, 25_000);
    assert_eq!(state.reading.health().shield_index_count, 12_500);
    assert_eq!(res["sync"]["running"], false, "builds may start again");

    // Export gives the same index back
    let (code, exported) = send(&app, get("/api/admin/index/export")).await;
    assert_eq!(code, StatusCode::OK);
    assert_same(&index_archive::read_archive(Cursor::new(exported)).unwrap(), &files);

    // A damaged file is refused and the index stays
    let (ct2, bad_body) = multipart(b"PK\x03\x04 not really");
    let (code, out) = send(&app, post(&ct2, bad_body)).await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{}", String::from_utf8_lossy(&out));
    assert_eq!(state.reading.health().image_index_count, 25_000);

    // While the index is being built, an import waits
    let hold = state.index_updater.exclusive("building").unwrap();
    let (ct3, other) = multipart(&zip_of(&sample(10, 8)));
    assert_eq!(send(&app, post(&ct3, other.clone())).await.0, StatusCode::CONFLICT);
    drop(hold);
    let (code, _) = send(&app, post(&ct3, other)).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(state.reading.health().image_index_count, 10);
    // ...and the one it replaced is the backup
    let (code, backup) = send(&app, get("/api/admin/index/backup")).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(index_archive::read_archive(Cursor::new(backup)).unwrap().count(), 25_000);

    // Not for members
    let (c, _) = send(&app, Request::builder().method("POST").uri("/api/admin/users").header("cookie", &cookie)
        .header("content-type", "application/json")
        .body(Body::from(r#"{"username":"bob","display_name":"Bob","password":"bobspassword123","role":"member"}"#)).unwrap()).await;
    assert_eq!(c, StatusCode::CREATED);
    let login = app.clone().oneshot(Request::builder().method("POST").uri("/api/auth/login")
        .header("content-type", "application/json")
        .body(Body::from(r#"{"username":"bob","password":"bobspassword123"}"#)).unwrap()).await.unwrap();
    let bob = login.headers().get("set-cookie").unwrap().to_str().unwrap().split(';').next().unwrap().to_string();
    let as_bob = Request::builder().uri("/api/admin/index/export").header("cookie", &bob).body(Body::empty()).unwrap();
    assert_eq!(send(&app, as_bob).await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn android_index_download_reading_report_and_vision_ai_routes() {
    use flate2::read::GzDecoder;
    use std::io::Read;

    let d = Dir::new("android-dl");
    let state = AppState::open(&d.0).unwrap();
    let app = build_router(state.clone());

    // Bootstrap admin & create a station token
    let boot = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/bootstrap")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"username":"admin","display_name":"Admin","password":"secretpassword123"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    let cookie = boot
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();

    let (tok_code, tok_body) = send(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/station-tokens")
            .header("cookie", &cookie)
            .header("content-type", "application/json")
            .body(Body::from(r#"{"name":"android-phone","scope":"personal"}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(tok_code, StatusCode::CREATED, "{}", String::from_utf8_lossy(&tok_body));
    let tok_json: Value = serde_json::from_slice(&tok_body).unwrap();
    let station_token = tok_json["token"].as_str().unwrap().to_string();

    // 1. Android index download: 401 without token, 404 before any index exists
    assert_eq!(
        send(&app, Request::builder().uri("/api/image_index/download").body(Body::empty()).unwrap())
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        send(
            &app,
            Request::builder()
                .uri("/api/image_index/download")
                .header("X-Station-Token", &station_token)
                .body(Body::empty())
                .unwrap()
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );

    // Publish a small index & reload ReadingEngine
    let files = sample(12, 9);
    publish(&d.index(), &files);
    state.reading.reload(&d.0, &state.cards_db);

    let (code, body) = send(
        &app,
        Request::builder()
            .uri("/api/image_index/download")
            .header("X-Station-Token", &station_token)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let listing: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(listing["count"], 12);
    assert_eq!(listing["descriptor"], "phash_rgb_v1");
    let listed_files = listing["files"].as_array().unwrap();
    assert_eq!(listed_files.len(), 3);

    // Stale generation -> 409 Conflict
    assert_eq!(
        send(
            &app,
            Request::builder()
                .uri("/api/image_index/download/hashes?generation=stale-gen")
                .header("X-Station-Token", &station_token)
                .body(Body::empty())
                .unwrap()
        )
        .await
        .0,
        StatusCode::CONFLICT
    );

    // Full download + Range resume for hashes
    let hashes_url = listed_files[0]["url"].as_str().unwrap();
    let hashes_sha = listed_files[0]["sha256"].as_str().unwrap();
    let (hcode, hbytes) = send(
        &app,
        Request::builder()
            .uri(hashes_url)
            .header("X-Station-Token", &station_token)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(hcode, StatusCode::OK);
    assert_eq!(sha(&hbytes), hashes_sha);

    let (pcode, pbytes) = send(
        &app,
        Request::builder()
            .uri(hashes_url)
            .header("X-Station-Token", &station_token)
            .header("Range", "bytes=0-15")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(pcode, StatusCode::PARTIAL_CONTENT);
    assert_eq!(pbytes.len(), 16);
    assert_eq!(&pbytes[..], &hbytes[..16]);

    // Printings gzipped TSV download + stale version 409
    let pr_url = listed_files[2]["url"].as_str().unwrap();
    let pr_sha = listed_files[2]["sha256"].as_str().unwrap();
    let (pr_code, pr_gz) = send(
        &app,
        Request::builder()
            .uri(pr_url)
            .header("X-Station-Token", &station_token)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(pr_code, StatusCode::OK);
    assert_eq!(sha(&pr_gz), pr_sha);
    let mut tsv = String::new();
    GzDecoder::new(&pr_gz[..]).read_to_string(&mut tsv).unwrap();
    assert!(
        tsv.starts_with("id\tset\tnumber\toracle_id\tfinishes\tname\treleased_at\tframe\tborder_color\n"),
        "unexpected printings header: {tsv:?}"
    );

    // Optional backs & shields sections are listed and downloadable with SHA-256 verification
    assert_eq!(listing["backs"]["count"], 4);
    let back_hashes_url = listing["backs"]["files"][0]["url"].as_str().unwrap();
    let back_hashes_sha = listing["backs"]["files"][0]["sha256"].as_str().unwrap();
    let (bh_code, bh_bytes) = send(
        &app,
        Request::builder()
            .uri(back_hashes_url)
            .header("X-Station-Token", &station_token)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(bh_code, StatusCode::OK);
    assert_eq!(sha(&bh_bytes), back_hashes_sha);

    assert_eq!(listing["shields"]["count"], 6);
    let shields_url = listing["shields"]["files"][0]["url"].as_str().unwrap();
    let shields_sha = listing["shields"]["files"][0]["sha256"].as_str().unwrap();
    let (sh_code, sh_bytes) = send(
        &app,
        Request::builder()
            .uri(shields_url)
            .header("X-Station-Token", &station_token)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(sh_code, StatusCode::OK);
    assert_eq!(sha(&sh_bytes), shields_sha);

    // ft_index (when present) is also listed and downloadable
    let ft_entries = vec![(files.front.ids[0].clone(), [1i8; card_server::reading::ft_index::FT_DIM])];
    card_server::reading::ft_index::write_ft_index_generation(&d.index(), &ft_entries).unwrap();
    let (lc2, lbody2) = send(
        &app,
        Request::builder()
            .uri("/api/image_index/download")
            .header("X-Station-Token", &station_token)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(lc2, StatusCode::OK);
    let listing2: Value = serde_json::from_slice(&lbody2).unwrap();
    assert_eq!(listing2["ft"]["count"], 1);
    let ft_vecs_url = listing2["ft"]["files"][0]["url"].as_str().unwrap();
    let ft_vecs_sha = listing2["ft"]["files"][0]["sha256"].as_str().unwrap();
    let (fv_code, fv_bytes) = send(
        &app,
        Request::builder()
            .uri(ft_vecs_url)
            .header("X-Station-Token", &station_token)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(fv_code, StatusCode::OK);
    assert_eq!(sha(&fv_bytes), ft_vecs_sha);
    let gen = listing["generation"].as_str().unwrap();
    assert_eq!(
        send(
            &app,
            Request::builder()
                .uri(format!("/api/image_index/download/printings?generation={gen}&version=wrong"))
                .header("X-Station-Token", &station_token)
                .body(Body::empty())
                .unwrap()
        )
        .await
        .0,
        StatusCode::CONFLICT
    );

    // 2. Reading Report route summarizes reading.jsonl accurately
    let log_dir = d.0.join("logs");
    std::fs::create_dir_all(&log_dir).unwrap();
    std::fs::write(
        log_dir.join("reading.jsonl"),
        concat!(
            r#"{"ts":1,"kind":"matched","reader":"picture+strip","name":"Sol Ring","set":"cmd","number":"1","finish":"regular","finish_source":"symbol","elapsed_ms":120,"ms":{"picture":8,"strip":60,"ocr":0}}"#, "\n",
            r#"{"ts":2,"kind":"matched","reader":"ft+strip","name":"Foil Card","set":"ltr","number":"2","finish":"foil","finish_source":"network","elapsed_ms":210,"ms":{"picture":9,"strip":70,"ft":18,"ocr":0}}"#, "\n",
            r#"{"ts":3,"kind":"review","reason":"low_lead","elapsed_ms":260,"capture_id":"c3","candidates":[{"id":"id-a"}],"ms":{"picture":8,"strip":80,"ocr":55}}"#, "\n",
            r#"{"ts":4,"kind":"review_pick","capture_id":"c3","chosen":"id-a"}"#, "\n"
        ),
    )
    .unwrap();
    let (rc, rbody) = send(
        &app,
        Request::builder()
            .uri("/api/admin/reading/report?limit=100")
            .header("cookie", &cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(rc, StatusCode::OK, "{}", String::from_utf8_lossy(&rbody));
    let rj: Value = serde_json::from_slice(&rbody).unwrap();
    assert_eq!(rj["report"]["total_reads"], 3);
    assert_eq!(rj["report"]["matched_count"], 2);
    assert_eq!(rj["report"]["review_count"], 1);
    assert_eq!(rj["report"]["by_reader"]["ft+strip"], 1);
    assert_eq!(rj["report"]["steps"]["ft_count"], 1);
    assert_eq!(rj["report"]["review_picks"], 1);
    assert_eq!(rj["report"]["review_top1_agreed"], 1);

    // 3. Vision AI provider management routes (models list + per-provider keys + custom prompt/reset)
    let (mc, mbody) = send(
        &app,
        Request::builder()
            .uri("/api/admin/vision-ai/models?provider=openai")
            .header("cookie", &cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(mc, StatusCode::OK);
    let mj: Value = serde_json::from_slice(&mbody).unwrap();
    assert!(mj["models"].as_array().unwrap().iter().any(|m| m == "gpt-4o-mini"));

    let (pc, pbody) = send(
        &app,
        Request::builder()
            .method("PATCH")
            .uri("/api/admin/vision-ai")
            .header("cookie", &cookie)
            .header("content-type", "application/json")
            .body(Body::from(r#"{"provider":"openai","api_key":"sk-test-123","model":"gpt-4o","prompt":"Custom MTG prompt"}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(pc, StatusCode::OK, "{}", String::from_utf8_lossy(&pbody));
    let pj: Value = serde_json::from_slice(&pbody).unwrap();
    assert_eq!(pj["vision_ai"]["has_api_key"], true);
    assert_eq!(pj["vision_ai"]["prompt_is_custom"], true);
    assert_eq!(pj["vision_ai"]["prompt"], "Custom MTG prompt");

    let (rc2, rbody2) = send(
        &app,
        Request::builder()
            .method("PATCH")
            .uri("/api/admin/vision-ai")
            .header("cookie", &cookie)
            .header("content-type", "application/json")
            .body(Body::from(r#"{"reset_prompt":true}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(rc2, StatusCode::OK);
    let rj2: Value = serde_json::from_slice(&rbody2).unwrap();
    assert_eq!(rj2["vision_ai"]["prompt_is_custom"], false);
}
