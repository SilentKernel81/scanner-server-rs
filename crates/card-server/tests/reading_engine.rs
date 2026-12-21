use card_server::cards_db::CardsDb;
use card_server::identify::{parse_strip_lines, InProcessOcr};
use card_server::reading::card_back::{self, CARD_BACK_FINGERPRINT};
use card_server::reading::decide::{
    accept_printing, confirm_by_ocr, decide_finish, decide_premodern_tie, decide_printing,
    AcceptFacts, OcrConfirmFacts, PictureCandidate, PremodernTiebreakFacts, PrintingDecision,
    StripEvidence, AGREE_BELOW, FINISH_SURE, IMAGE_LEAD, IMAGE_MIN_SIMILARITY, LEAD_WAIVES_NAME,
    STRONG_MIN_SIMILARITY,
};
use card_server::reading::foil_marker::{find_foil_model, fixed_crop, FoilMarker};
use card_server::reading::ft_index::{find_ft_model, FtEmbedder, FtIndex};
use card_server::reading::image_index::{hash_card, rotate_180, ImageIndex};
use card_server::reading::set_symbol::ShieldIndex;
use card_server::reading::{ReadOptions, ReadOutcome, ReadingEngine};
use serde::Deserialize;
use std::path::{Path, PathBuf};

fn fixture_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

#[derive(Deserialize)]
struct PictureWrap {
    candidates: Vec<PictureCandidate>,
}

#[derive(Deserialize)]
struct DecisionThresholds {
    agree_below: Option<f64>,
    image_lead: Option<f64>,
}

#[derive(Deserialize)]
struct DecisionExpected {
    path: String,
    printing_id: Option<String>,
    similarity: Option<f64>,
    lead: Option<f64>,
}

#[derive(Deserialize)]
struct DecisionCase {
    name: String,
    picture: PictureWrap,
    strip: Option<StripEvidence>,
    thresholds: Option<DecisionThresholds>,
    expected: DecisionExpected,
}

#[derive(Deserialize)]
struct DecisionFile {
    cases: Vec<DecisionCase>,
}

#[test]
fn passes_all_legacy_rule_a2_decision_cases() {
    let raw = std::fs::read_to_string(fixture_path("reading_decision_cases.json")).unwrap();
    let file: DecisionFile = serde_json::from_str(&raw).unwrap();
    assert!(!file.cases.is_empty());

    for c in &file.cases {
        let agree = c
            .thresholds
            .as_ref()
            .and_then(|t| t.agree_below)
            .unwrap_or(AGREE_BELOW);
        let lead_t = c
            .thresholds
            .as_ref()
            .and_then(|t| t.image_lead)
            .unwrap_or(IMAGE_LEAD);
        let got = decide_printing(&c.picture.candidates, c.strip.as_ref(), agree, lead_t);
        assert_eq!(got.path, c.expected.path, "case: {}", c.name);
        assert_eq!(got.printing_id, c.expected.printing_id, "case: {}", c.name);
        match (got.lead, c.expected.lead) {
            (Some(a), Some(b)) => assert!(
                (a - b).abs() < 1e-9,
                "case {} lead mismatch: got {a}, expected {b}",
                c.name
            ),
            (None, None) => {}
            other => panic!("case {} lead mismatch: {other:?}", c.name),
        }
    }
}

#[test]
fn passes_all_legacy_reading_regression_cases() {
    let raw = std::fs::read_to_string(fixture_path("reading_regression_cases.json")).unwrap();
    let file: DecisionFile = serde_json::from_str(&raw).unwrap();
    assert!(file.cases.len() >= 100);

    for c in &file.cases {
        let got = decide_printing(
            &c.picture.candidates,
            c.strip.as_ref(),
            AGREE_BELOW,
            IMAGE_LEAD,
        );
        assert_eq!(got.path, c.expected.path, "regression case: {}", c.name);
        assert_eq!(
            got.printing_id, c.expected.printing_id,
            "regression case: {}",
            c.name
        );
        if let Some(exp_sim) = c.expected.similarity {
            let got_sim = got.similarity.expect("expected similarity");
            assert!(
                ((got_sim * 10000.0).round_ties_even() / 10000.0 - exp_sim).abs() <= 1e-4,
                "case {} sim mismatch: got {got_sim}, exp {exp_sim}",
                c.name
            );
        }
        if let Some(exp_lead) = c.expected.lead {
            let got_lead = got.lead.expect("expected lead");
            assert!(
                ((got_lead * 10000.0).round_ties_even() / 10000.0 - exp_lead).abs() <= 1e-4,
                "case {} lead mismatch: got {got_lead}, exp {exp_lead}",
                c.name
            );
        }
    }
}

#[derive(Deserialize)]
struct FinishThresholds {
    sure: Option<f64>,
}

#[derive(Deserialize)]
struct FinishExpected {
    finish: String,
    source: String,
}

#[derive(Deserialize)]
struct FinishCase {
    name: String,
    finishes: Vec<String>,
    symbol: String,
    net: Option<f64>,
    thresholds: Option<FinishThresholds>,
    expected: FinishExpected,
}

#[derive(Deserialize)]
struct FinishFile {
    cases: Vec<FinishCase>,
}

#[test]
fn passes_all_legacy_finish_cases() {
    let raw = std::fs::read_to_string(fixture_path("reading_finish_cases.json")).unwrap();
    let file: FinishFile = serde_json::from_str(&raw).unwrap();
    assert!(!file.cases.is_empty());

    for c in &file.cases {
        let sure = c
            .thresholds
            .as_ref()
            .and_then(|t| t.sure)
            .unwrap_or(FINISH_SURE);
        let got = decide_finish(&c.finishes, &c.symbol, c.net, sure);
        assert_eq!(got.finish, c.expected.finish, "finish case: {}", c.name);
        assert_eq!(got.source, c.expected.source, "finish case: {}", c.name);
    }
}

#[derive(Deserialize)]
struct GuardThresholds {
    image_min_similarity: Option<f64>,
    strong_min_similarity: Option<f64>,
    lead_waives_name: Option<f64>,
}

#[derive(Deserialize)]
struct GuardExpected {
    accepted: bool,
    refused: Option<String>,
    needs_ocr: Option<bool>,
}

#[derive(Deserialize)]
struct GuardCase {
    name: String,
    kind: String,
    decision: Option<PrintingDecision>,
    facts: Option<AcceptFacts>,
    ocr: Option<OcrConfirmFacts>,
    lead: Option<f64>,
    thresholds: Option<GuardThresholds>,
    expected: GuardExpected,
}

#[derive(Deserialize)]
struct GuardFile {
    cases: Vec<GuardCase>,
}

#[test]
fn passes_all_legacy_guard_and_confirm_cases() {
    let raw = std::fs::read_to_string(fixture_path("reading_guard_cases.json")).unwrap();
    let file: GuardFile = serde_json::from_str(&raw).unwrap();
    assert!(!file.cases.is_empty());

    for c in &file.cases {
        match c.kind.as_str() {
            "accept" => {
                let dec = c.decision.as_ref().unwrap();
                let facts = c.facts.as_ref().unwrap();
                let img_min = c
                    .thresholds
                    .as_ref()
                    .and_then(|t| t.image_min_similarity)
                    .unwrap_or(IMAGE_MIN_SIMILARITY);
                let strong_min = c
                    .thresholds
                    .as_ref()
                    .and_then(|t| t.strong_min_similarity)
                    .unwrap_or(STRONG_MIN_SIMILARITY);
                let got = accept_printing(dec, facts, img_min, strong_min);
                assert_eq!(got.accepted, c.expected.accepted, "guard case: {}", c.name);
                assert_eq!(got.refused, c.expected.refused, "guard case: {}", c.name);
                if let Some(exp_needs) = c.expected.needs_ocr {
                    assert_eq!(got.needs_ocr, exp_needs, "guard case: {}", c.name);
                }
            }
            "confirm" => {
                let facts = c.ocr.clone().unwrap_or_default();
                let lwn = c
                    .thresholds
                    .as_ref()
                    .and_then(|t| t.lead_waives_name)
                    .unwrap_or(LEAD_WAIVES_NAME);
                let got = confirm_by_ocr(&facts, c.lead, lwn);
                assert_eq!(got.accepted, c.expected.accepted, "confirm case: {}", c.name);
                assert_eq!(got.refused, c.expected.refused, "confirm case: {}", c.name);
            }
            other => panic!("unexpected guard case kind: {other}"),
        }
    }
}

#[derive(Deserialize)]
struct TiebreakExpected {
    path: String,
    printing_id: Option<String>,
    source: String,
    reason: Option<String>,
}

#[derive(Deserialize)]
struct TiebreakCase {
    name: String,
    picture: PictureWrap,
    tiebreak: PremodernTiebreakFacts,
    expected: TiebreakExpected,
}

#[derive(Deserialize)]
struct TiebreakFile {
    cases: Vec<TiebreakCase>,
}

#[test]
fn passes_all_legacy_premodern_tiebreak_cases() {
    let raw = std::fs::read_to_string(fixture_path("reading_tiebreak_cases.json")).unwrap();
    let file: TiebreakFile = serde_json::from_str(&raw).unwrap();
    assert!(!file.cases.is_empty());

    for c in &file.cases {
        let got = decide_premodern_tie(&c.picture.candidates, &c.tiebreak);
        assert_eq!(got.path, c.expected.path, "tiebreak case: {}", c.name);
        assert_eq!(
            got.printing_id, c.expected.printing_id,
            "tiebreak case: {}",
            c.name
        );
        assert_eq!(got.source, c.expected.source, "tiebreak case: {}", c.name);
        assert_eq!(got.reason, c.expected.reason, "tiebreak case: {}", c.name);
    }
}

#[test]
fn card_back_fingerprint_and_strip_parser_work() {
    assert!(card_back::is_card_back_from_hashes(
        &CARD_BACK_FINGERPRINT,
        &[0u8; 96]
    ));
    let sim = card_back::card_back_similarity_from_hashes(&CARD_BACK_FINGERPRINT, &[0u8; 96]);
    assert!((sim - 1.0).abs() < 1e-9);

    let lines = vec![
        card_ocr::OcrLine {
            text: "T 0001".into(),
            confidence: 0.99,
            bbox: [[10.0, 10.0], [90.0, 10.0], [90.0, 30.0], [10.0, 30.0]],
        },
        card_ocr::OcrLine {
            text: "FRA★EN ARTIST".into(),
            confidence: 0.98,
            bbox: [[10.0, 40.0], [200.0, 40.0], [200.0, 60.0], [10.0, 60.0]],
        },
    ];
    let s = parse_strip_lines(&lines);
    assert_eq!(s.collector_number, "1");
    assert_eq!(s.set_code, "tfra");
    assert_eq!(s.symbol, "foil");
    assert!(s.set_line_box.is_some());
}

#[test]
fn live_image_index_shields_and_foil_net_integration() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let data_dir = repo_root.join("data");
    let index_dir = data_dir.join("image_index");
    if !index_dir.join("manifest.json").is_file() {
        eprintln!("Skipping live index test (no data/image_index/manifest.json)");
        return;
    }

    let idx = ImageIndex::load(&index_dir).expect("load real image index");
    assert!(idx.len() > 100_000, "expected full Scryfall index, got {}", idx.len());
    assert!(idx.back_count() > 1_000, "expected DFC backs, got {}", idx.back_count());

    let shields = ShieldIndex::load(&index_dir).expect("load real shield index");
    assert!(shields.len() > 30_000, "expected pre-modern shields, got {}", shields.len());

    // Test real sample card photo if available
    let sample_card = Path::new("/home/fsibinel/Projects/scanner-server/brag-output/work/card.jpg");
    if sample_card.is_file() && data_dir.join("cards_database.db").is_file() {
        let jpeg = std::fs::read(sample_card).unwrap();
        let dyn_img = image::load_from_memory(&jpeg).unwrap();
        let rgb8 = dyn_img.to_rgb8();
        let rgb = card_cv::img::ImgRgb::from_raw(
            rgb8.width() as usize,
            rgb8.height() as usize,
            rgb8.into_raw(),
        );
        let cards_db = CardsDb::new(data_dir.join("cards_database.db"));

        // Verify both 0° and 180° orientations match Gandalf's Sanction (LTR #208) at rank #1
        let s0 = idx.search_both_orientations(&rgb, 5);
        assert!(!s0.turned, "upright sample card should not report turned");
        let top0 = cards_db.get_by_id(&s0.candidates[0].id).unwrap();
        assert_eq!(top0.name, "Gandalf's Sanction");
        assert_eq!(top0.set_code.to_ascii_lowercase(), "ltr");
        assert_eq!(top0.collector_number, "208");
        assert!(
            s0.candidates[0].similarity > 0.50,
            "expected strong similarity, got {}",
            s0.candidates[0].similarity
        );

        let rgb_180 = rotate_180(&rgb);
        let s180 = idx.search_both_orientations(&rgb_180, 5);
        assert!(s180.turned, "180°-rotated sample card must detect turned=true");
        assert_eq!(s180.candidates[0].id, s0.candidates[0].id);

        // Verify foil_net.onnx runs cleanly on the real card crop if ORT is present
        if let Some(model_path) = find_foil_model() {
            if card_cv::ort_loader::find_ort_dylib().is_some() {
                let net = FoilMarker::load(&model_path).expect("load foil_net.onnx");
                let crop = fixed_crop(&rgb).expect("fixed_crop");
                let prob = net.probability(&crop).expect("foil_net inference");
                assert!(
                    prob.is_finite() && (0.0..=1.0).contains(&prob),
                    "invalid foil probability: {prob}"
                );
            }
        }

        // Verify ft_net.onnx + ft_emb_i8_v1 gallery rank the same card #1 in both orientations
        if index_dir.join("ft_manifest.json").is_file() {
            if let Some(ft_model_path) = find_ft_model() {
                if card_cv::ort_loader::find_ort_dylib().is_some() {
                    let ft_idx = FtIndex::load(&index_dir).expect("load real ft index");
                    assert!(ft_idx.len() > 100_000, "expected full ft index, got {}", ft_idx.len());
                    let ft_emb = FtEmbedder::load(&ft_model_path).expect("load ft_net.onnx");
                    let (ft0, _) = ft_idx
                        .search_oriented(&ft_emb, &rgb, 5, false)
                        .expect("ft search upright");
                    assert!(!ft0.rotated, "upright sample card should not report ft rotated");
                    assert_eq!(ft0.matches[0].id, s0.candidates[0].id);
                    assert!(
                        ft0.matches[0].similarity > 0.70,
                        "expected strong ft cosine similarity, got {}",
                        ft0.matches[0].similarity
                    );
                    let (ft180, _) = ft_idx
                        .search_oriented(&ft_emb, &rgb_180, 5, false)
                        .expect("ft search rotated");
                    assert!(ft180.rotated, "180°-rotated sample card should report ft rotated");
                    assert_eq!(ft180.matches[0].id, s0.candidates[0].id);
                }
            }
        }

        // Full end-to-end ReadingEngine read on the sample card (works even with OCR unavailable or available)
        let engine = ReadingEngine::load(&data_dir, &cards_db);
        let ocr = InProcessOcr::new("cpu");
        let outcome = engine
            .read_jpeg(&jpeg, None, &cards_db, &ocr)
            .expect("ReadingEngine::read_jpeg");
        match outcome {
            ReadOutcome::Matched { card, finish, reader, .. } => {
                assert_eq!(card.name, "Gandalf's Sanction");
                assert_eq!(card.set_code.to_ascii_lowercase(), "ltr");
                assert_eq!(card.collector_number, "208");
                assert_ne!(finish, "foil", "sample card is non-foil");
                assert!(
                    matches!(reader.as_str(), "picture+strip" | "picture" | "ocr"),
                    "unexpected reader: {reader}"
                );
            }
            other => panic!("expected Matched for Gandalf's Sanction, got: {other:?}"),
        }
        // A camera whose cards all lie the same way up: upright still reads; turned round, the
        // picture is no longer read as the same card upside down
        let same_way = ReadOptions { cards_same_way: true, ..ReadOptions::default() };
        match engine.read_jpeg_with(&jpeg, None, &cards_db, &ocr, same_way).expect("read upright") {
            ReadOutcome::Matched { card, .. } => assert_eq!(card.name, "Gandalf's Sanction"),
            other => panic!("upright with cards_same_way: {other:?}"),
        }
        let mut turned_jpeg = Vec::new();
        let rot = image::DynamicImage::ImageRgb8(image::load_from_memory(&jpeg).unwrap().to_rgb8()).rotate180();
        rot.write_to(&mut std::io::Cursor::new(&mut turned_jpeg), image::ImageFormat::Jpeg).unwrap();
        match engine.read_jpeg(&turned_jpeg, None, &cards_db, &ocr).expect("read turned") {
            ReadOutcome::Matched { card, .. } => assert_eq!(card.name, "Gandalf's Sanction", "either way up by default"),
            other => panic!("turned, default options: {other:?}"),
        }
        let turned = engine.read_jpeg_with(&turned_jpeg, None, &cards_db, &ocr, same_way).expect("read turned");
        if let ReadOutcome::Matched { card, reader, .. } = &turned {
            assert!(
                !(card.name == "Gandalf's Sanction" && reader.contains("picture")),
                "an upside-down picture matched by picture with cards_same_way: {turned:?}"
            );
        }
        // Hash stability sanity check
        let h1 = hash_card(&rgb);
        let h2 = hash_card(&rgb);
        assert_eq!(h1, h2);
    }
}

#[tokio::test]
async fn async_wait0_station_upload_returns_202_and_drains_via_pending_worker() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use card_server::{build_router, pending::spawn_pending_worker, state::AppState};
    use tower::ServiceExt;

    let tmp = std::env::temp_dir().join(format!("cs_async_test_{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&tmp).unwrap();
    let state = AppState::open(&tmp).unwrap();
    let worker = spawn_pending_worker(state.clone());
    let app = build_router(state.clone());

    // 1. Bootstrap admin user
    let boot = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/bootstrap")
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"username":"admin","display_name":"Admin","password":"secretpassword123"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(boot.status(), StatusCode::CREATED);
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

    // 2. Create personal station token
    let tok_res = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/station-tokens")
                .header("cookie", &cookie)
                .header("content-type", "application/json")
                .body(Body::from(r#"{"label":"Desk","shared":false}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(tok_res.status(), StatusCode::CREATED);
    let tok_bytes = axum::body::to_bytes(tok_res.into_body(), 65536).await.unwrap();
    let tok_json: serde_json::Value = serde_json::from_slice(&tok_bytes).unwrap();
    let raw_token = tok_json["token"].as_str().unwrap().to_string();

    // 3. Build a tiny valid JPEG and upload with wait=0 (as card-station does)
    let img = image::RgbImage::from_pixel(32, 44, image::Rgb([40, 80, 120]));
    let mut jpg = Vec::new();
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut std::io::Cursor::new(&mut jpg), image::ImageFormat::Jpeg)
        .unwrap();

    let boundary = "----testbound123";
    let mut body = Vec::new();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"wait\"\r\n\r\n0\r\n\
             --{boundary}\r\nContent-Disposition: form-data; name=\"capture_id\"\r\n\r\nasync-cap-1\r\n\
             --{boundary}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"cap.jpg\"\r\nContent-Type: image/jpeg\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(&jpg);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let up_res = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/stations/desk-1/captures")
                .header("X-Station-Token", &raw_token)
                .header(
                    "content-type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(up_res.status(), StatusCode::ACCEPTED);
    let up_bytes = axum::body::to_bytes(up_res.into_body(), 65536).await.unwrap();
    let up_json: serde_json::Value = serde_json::from_slice(&up_bytes).unwrap();
    assert!(up_json["capture"].is_i64(), "card-station requires integer capture id");
    assert_eq!(up_json["status"], "pending"); // the phone's and the legacy name (was "queued")

    // 4. Wait up to 3s for background worker to drain pending_captures into review queue
    for _ in 0..30 {
        if state.db.pending_capture_count() == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(state.db.pending_capture_count(), 0);

    let st_res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/scan/state")
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let st_bytes = axum::body::to_bytes(st_res.into_body(), 65536).await.unwrap();
    let st_json: serde_json::Value = serde_json::from_slice(&st_bytes).unwrap();
    assert_eq!(st_json["review_count"], 1);
    worker.abort();
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn index_builder_writes_atomic_generations_and_hot_reloads() {
    use card_server::reading::index_builder::{
        write_image_index_generation, write_shield_index_generation,
    };
    use card_server::reading::set_symbol::extract_shield_patch;
    use card_server::scryfall::{write_cards_db_atomic, ScryfallCard};

    let tmp = std::env::temp_dir().join(format!(
        "cs_idx_builder_{}",
        uuid::Uuid::new_v4().simple()
    ));
    let idx_dir = tmp.join("image_index");
    std::fs::create_dir_all(&idx_dir).unwrap();

    // Seed a 2-card Scryfall catalog (including frame, finishes, oracle_id, back_image_uri)
    let cards: Vec<ScryfallCard> = serde_json::from_str(
        r#"[
            {"id":"card-1","oracle_id":"o1","name":"Lightning Bolt","set":"lea","set_name":"Alpha","collector_number":"161","rarity":"common","frame":"1993","border_color":"black","finishes":["nonfoil"],"image_uris":{"normal":"https://example.invalid/1.jpg"}},
            {"id":"card-2","oracle_id":"o2","name":"Delver of Secrets // Insectile Aberration","set":"isd","set_name":"Innistrad","collector_number":"51","rarity":"common","frame":"2003","border_color":"black","finishes":["nonfoil","foil"],"card_faces":[{"image_uris":{"normal":"https://example.invalid/2f.jpg"}},{"image_uris":{"normal":"https://example.invalid/2b.jpg"}}]}
        ]"#,
    )
    .unwrap();
    let db_path = tmp.join("cards_database.db");
    write_cards_db_atomic(&db_path, &cards, Some("2026-12-16")).unwrap();
    let cards_db = CardsDb::new(db_path);

    // Confirm enriched fields survived Scryfall atomic writer
    let c2 = cards_db.get_by_id("card-2").unwrap();
    assert_eq!(c2.oracle_id, "o2");
    assert_eq!(c2.frame, "2003");
    assert_eq!(c2.border_color, "black");
    assert_eq!(c2.finishes, vec!["nonfoil", "foil"]);
    assert_eq!(c2.back_image_uri, "https://example.invalid/2b.jpg");

    // Generation 1: only card-1 indexed (missing card-2 -> index_covers_catalog = false)
    let fp1 = [0xAAu8; 96];
    let g1 = write_image_index_generation(&idx_dir, &[("card-1".into(), fp1)], &[]).unwrap();
    let engine = ReadingEngine::load(&tmp, &cards_db);
    let h1 = engine.health();
    assert_eq!(h1.image_index_count, 1);
    assert_eq!(h1.missing_from_index, 1);
    assert!(!h1.index_covers_catalog);

    // Generation 2: append card-2 front + DFC back + extracted shield patch, then hot-reload
    let fp2 = [0x55u8; 96];
    let fp2_back = [0x33u8; 96];
    let synth_rgb = card_cv::img::ImgRgb::from_raw(488, 680, vec![128u8; 488 * 680 * 3]);
    let patch = extract_shield_patch(&synth_rgb, "2003").expect("shield patch");
    assert_eq!(patch.len(), 32 * 24);

    let g2 = write_image_index_generation(
        &idx_dir,
        &[("card-1".into(), fp1), ("card-2".into(), fp2)],
        &[("card-2".into(), fp2_back)],
    )
    .unwrap();
    assert_ne!(g1, g2);
    write_shield_index_generation(&idx_dir, &[("card-2".into(), patch)]).unwrap();

    // Old generation files were cleaned up
    assert!(!idx_dir.join(format!("hashes-{g1}.bin")).exists());
    assert!(idx_dir.join(format!("hashes-{g2}.bin")).exists());

    // Live hot-reload updates counts and coverage with zero restart
    let h2 = engine.reload(&tmp, &cards_db);
    assert_eq!(h2.image_index_count, 2);
    assert_eq!(h2.image_index_backs, 1);
    assert_eq!(h2.shield_index_count, 1);
    assert_eq!(h2.missing_from_index, 0);
    assert!(h2.index_covers_catalog);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn duplicate_guard_capture_retention_and_telemetry_work() {
    use card_server::collection_db::CollectionDb;
    use card_server::routes::scan::prune_old_captures;
    use card_server::state::DuplicateGuard;
    use card_server::user_store::UserStore;

    // 1. DuplicateGuard: the same (card_id, finish) taken twice by one station within the window
    //    (measured between the times the pictures were taken)
    let guard = DuplicateGuard::default();
    assert!(guard.check_and_record("u1", "s1", "c1", "regular", 10_000, 1000).is_none());
    assert_eq!(guard.check_and_record("u1", "s1", "c1", "regular", 10_400, 1000), Some(400));
    // The next copy of a sorted stack, a drop later, is a card of its own
    assert!(guard.check_and_record("u1", "s1", "c1", "regular", 11_500, 1000).is_none());
    // Different finish is allowed
    assert!(guard.check_and_record("u1", "s1", "c1", "foil", 11_600, 1000).is_none());
    // Another station is another card, even at the same moment
    assert!(guard.check_and_record("u1", "s2", "c1", "foil", 11_650, 1000).is_none());
    // Read out of order (a resend), still the gap between the pictures
    assert_eq!(guard.check_and_record("u1", "s1", "c1", "foil", 11_300, 1000), Some(300));
    // Window = 0 disables guard
    assert!(guard.check_and_record("u1", "s1", "c1", "foil", 11_300, 0).is_none());

    // Settings: in milliseconds, 1000 by default; an older value in seconds is converted
    use card_server::collection_db::UserScanPrefs;
    assert_eq!(UserScanPrefs::default().duplicate_guard_ms, 1000);
    let old = UserScanPrefs::from_json(serde_json::json!({"duplicate_guard_secs": 2, "staging_mode": false})).unwrap();
    assert_eq!(old.duplicate_guard_ms, 2000);
    assert!(!old.staging_mode);
    let off = UserScanPrefs::from_json(serde_json::json!({"duplicate_guard_secs": 0})).unwrap();
    assert_eq!(off.duplicate_guard_ms, 0, "a guard turned off stays off");
    let both = UserScanPrefs::from_json(serde_json::json!({"duplicate_guard_secs": 5, "duplicate_guard_ms": 750})).unwrap();
    assert_eq!(both.duplicate_guard_ms, 750);
    assert_eq!(UserScanPrefs::from_json(serde_json::json!({})).unwrap().duplicate_guard_ms, 1000);
    assert_eq!(UserScanPrefs::from_json(serde_json::json!({"duplicate_guard_ms": 999_999})).unwrap().duplicate_guard_ms, 60_000);

    // 2. Capture retention protects active review/tray files
    let tmp = std::env::temp_dir().join(format!(
        "cs_ret_test_{}",
        uuid::Uuid::new_v4().simple()
    ));
    let store = UserStore::for_user(&tmp, "u1").unwrap();
    store.ensure_dirs().unwrap();
    let cdb = CollectionDb::open(&store.collection_db()).unwrap();
    cdb.add_review_item("cap-keep", "st1", "keep.jpg", "test", "", "", "", "regular", "")
        .unwrap();
    std::fs::write(store.captures_dir().join("keep.jpg"), b"jpg").unwrap();
    std::fs::write(store.captures_dir().join("fresh.jpg"), b"jpg").unwrap();
    // Fresh files are not deleted with 30-day retention
    assert_eq!(prune_old_captures(&store, &cdb, 30), 0);
    assert!(store.captures_dir().join("keep.jpg").is_file());
    assert!(store.captures_dir().join("fresh.jpg").is_file());

    // 3. Telemetry summarizes reading.jsonl tail
    let logs_dir = tmp.join("logs");
    std::fs::create_dir_all(&logs_dir).unwrap();
    std::fs::write(
        logs_dir.join("reading.jsonl"),
        concat!(
            r#"{"ts":1,"kind":"matched","reader":"picture+strip","elapsed_ms":120,"similarity":0.91,"finish":"regular"}"#, "\n",
            r#"{"ts":2,"kind":"matched","reader":"picture","elapsed_ms":180,"similarity":0.85,"finish":"foil"}"#, "\n",
            r#"{"ts":3,"kind":"review","reason":"below_image_floor","elapsed_ms":250}"#, "\n",
        ),
    )
    .unwrap();
    let engine = ReadingEngine::load(&tmp, &CardsDb::new(tmp.join("cards_database.db")));
    let tel = engine.recent_telemetry(50);
    assert_eq!(tel.total_reads, 3);
    assert_eq!(tel.matched_count, 2);
    assert_eq!(tel.review_count, 1);
    assert_eq!(tel.by_reader.get("picture+strip"), Some(&1));
    assert_eq!(tel.median_ms, 180);
    assert!(tel.p95_ms >= 180);
    assert!(tel.last_read.is_some());

    let _ = std::fs::remove_dir_all(&tmp);
}
