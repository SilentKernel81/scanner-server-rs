use crate::auth::{AdminUser, ApiError, AuthUser};
use crate::cards_db::CardInfo;
use crate::collection_db::{
    AddInventoryInput, ApproveReviewInput, CollectionDb, InventoryItem, ReviewQueueItem,
    ScanTrayItem, UserScanPrefs,
};
use crate::reading::ReadOutcome;
use crate::state::AppState;
use crate::user_store::UserStore;
use crate::vision_ai::{self, VisionAiConfig};
use axum::extract::{Multipart, Path, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use card_cv::detector::{warp_card, ObjectDetector};
use card_cv::geom::Point;
use card_cv::img::ImgRgb;
use image::codecs::jpeg::JpegEncoder;
use image::{ColorType, ImageEncoder};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::Cursor;

pub struct CaptureOutcome {
    pub status: &'static str,
    pub capture_id: String,
    pub file: String,
    pub identify_json: Value,
    pub added: Option<InventoryItem>,
    pub tray_item: Option<ScanTrayItem>,
    pub review_item: Option<ReviewQueueItem>,
    pub tray_count: i64,
    pub review_count: i64,
}

/// Core capture pipeline shared by camera stations (`POST /api/stations/{id}/captures`)
/// and manual photo uploads (`POST /api/scan/upload`). Saves the capture first then processes it.
#[allow(clippy::too_many_arguments)]
pub async fn process_capture_for_user(
    st: &AppState,
    target_user_id: &str,
    user_store: &UserStore,
    station_id: &str,
    capture_id: String,
    mode: &str,
    bytes: Vec<u8>,
    foil_bytes: Option<Vec<u8>>,
) -> Result<CaptureOutcome, ApiError> {
    let captured_at_ms = crate::db::now_unix_ms();
    user_store
        .ensure_dirs()
        .map_err(|e| ApiError::internal(format!("failed preparing user dirs: {e}")))?;

    let filename = format!("{capture_id}.jpg");
    let dest = user_store.captures_dir().join(&filename);
    std::fs::write(&dest, &bytes)
        .map_err(|e| ApiError::internal(format!("failed saving capture: {e}")))?;

    process_saved_capture_for_user(
        st,
        target_user_id,
        user_store,
        station_id,
        capture_id,
        filename,
        mode,
        captured_at_ms,
        bytes,
        foil_bytes,
    )
    .await
}

/// Write a capture's reading to the reading log with what became of the card: `outcome`
/// (added / staged / review / duplicate_skipped / card_back), the station, the capture id (a review
/// pick names it too) and, for a card left to review, why (the final reason, which a duplicate or
/// an unread finish gives after the reading itself matched).
fn log_reading(
    st: &AppState,
    record: Option<Value>,
    station_id: &str,
    capture_id: &str,
    outcome: &str,
    reason: Option<&str>,
) {
    let Some(mut record) = record else { return };
    if let Some(obj) = record.as_object_mut() {
        obj.insert("outcome".into(), json!(outcome));
        obj.insert("station".into(), json!(station_id));
        obj.insert("capture_id".into(), json!(capture_id));
        if let Some(r) = reason {
            obj.insert("reason".into(), json!(r));
        }
    }
    st.reading.append_record(&record);
}

/// The reading log's record of a review settled by a person: the printing picked and where it
/// stood among the picture's five candidates the review showed (`rank` 0: the picture's best was
/// right and a guard held it back; null: the picture did not have it). Joined to the capture's
/// reading by `capture_id`. Written in the background: the approval never waits for it.
fn log_review_pick(st: &AppState, capture_path: &std::path::Path, rev: &crate::collection_db::ReviewQueueItem, picked: &str) {
    let reading = st.reading.clone();
    let cards_db = st.cards_db.clone();
    let path = capture_path.to_path_buf();
    let mut record = json!({
        "kind": "review_pick",
        "capture_id": rev.capture_id,
        "station": rev.station_id,
        "reason": rev.reason,
        "picked": picked,
    });
    tokio::task::spawn_blocking(move || {
        let candidates: Vec<String> = std::fs::read(&path)
            .ok()
            .and_then(|bytes| image::load_from_memory(&bytes).ok())
            .map(|img| {
                let rgb = img.to_rgb8();
                let img = card_cv::img::ImgRgb::from_raw(rgb.width() as usize, rgb.height() as usize, rgb.into_raw());
                reading.visual_candidates_for_rgb(&img, &cards_db).into_iter().map(|c| c.id).collect()
            })
            .unwrap_or_default();
        let picked = record["picked"].as_str().unwrap_or_default().to_string();
        record["rank"] = json!(candidates.iter().position(|id| *id == picked));
        record["candidates"] = json!(candidates);
        reading.append_record(&record);
    });
}

/// The reading settings of the station a capture comes from (its record's settings: Scanner >
/// station settings); the defaults for an upload from no station (the phone's own camera, a
/// picture uploaded by hand).
pub fn station_read_options(st: &AppState, station_id: &str) -> crate::reading::ReadOptions {
    let mut opts = crate::reading::ReadOptions::default();
    if station_id.is_empty() {
        return opts;
    }
    if let Ok(Some(rec)) = st.db.get_station(station_id) {
        if let Some(v) = rec.settings.get("stop_at_card_back").and_then(Value::as_bool) {
            opts.stop_at_card_back = v;
        }
        if let Some(v) = rec.settings.get("cards_same_way").and_then(Value::as_bool) {
            opts.cards_same_way = v;
        }
    }
    opts
}

/// Process a capture whose JPEG has already been saved to `user_store.captures_dir()/filename`.
/// Used both synchronously and by the durable async `pending_captures` worker.
#[allow(clippy::too_many_arguments)]
pub async fn process_saved_capture_for_user(
    st: &AppState,
    target_user_id: &str,
    user_store: &UserStore,
    station_id: &str,
    capture_id: String,
    filename: String,
    mode: &str,
    // When the station took the picture (epoch ms): the double-scan guard measures between these
    captured_at_ms: i64,
    bytes: Vec<u8>,
    foil_bytes: Option<Vec<u8>>,
) -> Result<CaptureOutcome, ApiError> {
    // Stage 1 + 2: Full ReadingEngine (phash_rgb_v1 + card-back stop + Rule A2 + premodern tiebreak +
    // foil_net.onnx + in-process PP-OCRv6 confirmation/fallback) off the async executor.
    let reading = st.reading.clone();
    let ocr = st.ocr.clone();
    let cards_db = st.cards_db.clone();
    let bytes_for_read = bytes.clone();
    let foil_for_read = foil_bytes;
    let opts = station_read_options(st, station_id);
    let read_res = tokio::task::spawn_blocking(move || {
        reading.read_jpeg_traced(
            &bytes_for_read,
            foil_for_read.as_deref(),
            &cards_db,
            &ocr,
            opts,
        )
    })
    .await
    .map_err(|e| ApiError::internal(format!("Reading worker panicked: {e}")))?;
    // The reading log's line for this capture: written once what became of the card is known
    let mut record = read_res
        .as_ref()
        .ok()
        .map(|(outcome, trace)| crate::reading::engine::read_record(outcome, Some(trace)));
    let read_res = read_res.map(|(outcome, _)| outcome);

    let mut matched_card: Option<CardInfo> = None;
    let mut foil_str = "regular".to_string();
    let mut match_source = "ocr".to_string();
    let mut ocr_name = String::new();
    let mut ocr_set = String::new();
    let mut ocr_number = String::new();
    let mut provider_used = String::new();
    let mut identify_json = Value::Null;
    let mut fail_reason = "No card matched".to_string();

    match read_res {
        Ok(ReadOutcome::CardBack {
            similarity,
            elapsed_ms,
        }) => {
            // Card-back stop sign: halt station auto-capture cleanly and delete the capture image
            if !station_id.is_empty() {
                let _ = st.station_hub.set_auto_capture(station_id, false);
            }
            let _ = std::fs::remove_file(user_store.captures_dir().join(&filename));
            log_reading(st, record.take(), station_id, &capture_id, "card_back", None);
            let cdb = CollectionDb::open(&user_store.collection_db())?;
            let (tray_count, review_count) = cdb.tray_and_review_counts();
            let id_json = json!({
                "kind": "card_back",
                "similarity": similarity,
                "elapsed_ms": elapsed_ms,
            });
            st.event_hub.emit_to_user(
                target_user_id,
                "card_back_stop",
                json!({
                    "station": station_id,
                    "capture_id": capture_id,
                    "similarity": similarity,
                    "elapsed_ms": elapsed_ms,
                    "message": "Card back detected — auto-capture paused",
                }),
            );
            return Ok(CaptureOutcome {
                status: "card_back",
                capture_id,
                file: String::new(),
                identify_json: id_json,
                added: None,
                tray_item: None,
                review_item: None,
                tray_count,
                review_count,
            });
        }
        Ok(ReadOutcome::Matched {
            card,
            finish,
            finish_source,
            reader,
            similarity,
            lead,
            rotated,
            ocr_name: oname,
            ocr_set: oset,
            ocr_number: onum,
            provider,
            elapsed_ms,
        }) => {
            provider_used = provider.clone();
            ocr_name = oname.clone();
            ocr_set = oset.clone();
            ocr_number = onum.clone();
            match_source = reader.clone();
            // If finish was genuinely unknown on a dual-finish printing, route to review rather than
            // silently guessing 'regular' — matching legacy `decide_finish` safety guarantee.
            if finish == "unknown" {
                fail_reason = format!("finish_unknown ({finish_source})");
                // The reading named the printing but left the card to review
                if let Some(obj) = record.as_mut().and_then(Value::as_object_mut) {
                    obj.insert("kind".into(), json!("review"));
                }
                foil_str = "regular".to_string();
                identify_json = json!({
                    "matched": card,
                    "reader": reader,
                    "finish": finish,
                    "finish_source": finish_source,
                    "similarity": similarity,
                    "lead": lead,
                    "rotated": rotated,
                    "provider": provider,
                    "elapsed_ms": elapsed_ms,
                });
                // Pre-fill ocr fields so reviewer sees the exact printing
                if ocr_name.is_empty() {
                    ocr_name = card.name.clone();
                }
                if ocr_set.is_empty() {
                    ocr_set = card.set_code.clone();
                }
                if ocr_number.is_empty() {
                    ocr_number = card.collector_number.clone();
                }
            } else {
                foil_str = finish.clone();
                matched_card = Some(card.clone());
                identify_json = json!({
                    "matched": card,
                    "match_kind": reader,
                    "reader": reader,
                    "finish": finish,
                    "finish_source": finish_source,
                    "similarity": similarity,
                    "lead": lead,
                    "rotated": rotated,
                    "ocr": {
                        "name": ocr_name,
                        "set_code": ocr_set,
                        "collector_number": ocr_number,
                        "foil": finish,
                    },
                    "provider": provider,
                    "elapsed_ms": elapsed_ms,
                });
            }
        }
        Ok(ReadOutcome::Review {
            reason,
            ocr_name: oname,
            ocr_set: oset,
            ocr_number: onum,
            foil,
            rotated,
            candidates,
            provider,
            elapsed_ms,
        }) => {
            provider_used = provider.clone();
            ocr_name = oname;
            ocr_set = oset;
            ocr_number = onum;
            foil_str = foil;
            fail_reason = reason.clone();
            identify_json = json!({
                "kind": "review",
                "reason": reason,
                "rotated": rotated,
                "candidates": candidates,
                "provider": provider,
                "elapsed_ms": elapsed_ms,
            });
        }
        Err(e) => {
            tracing::warn!("ReadingEngine failed for capture {capture_id}: {e}");
            fail_reason = format!("Reading failed: {e}");
        }
    }

    // (No Vision AI here: a card not read waits in review, where "Search with AI" asks the
    // provider for that one card, only when someone presses it)

    let cdb = CollectionDb::open(&user_store.collection_db())?;
    let prefs = cdb.get_scan_prefs();

    let mut added_item = None;
    let mut tray_item = None;
    let mut review_item = None;
    let mut status_label = "review";

    // Double-scan guard: the same printing + finish taken twice by this station faster than a
    // card can be dropped
    if let Some(ref card) = matched_card {
        if let Some(dt_ms) = st.duplicate_guard.check_and_record(
            target_user_id,
            station_id,
            &card.id,
            &foil_str,
            captured_at_ms,
            prefs.duplicate_guard_ms,
        ) {
            let action = prefs.duplicate_guard_action.trim().to_ascii_lowercase();
            let msg = format!(
                "Same card as the one before, taken {dt_ms} ms after it - probably photographed twice: {} ({} #{})",
                card.name,
                card.set_code.to_uppercase(),
                card.collector_number,
            );
            if action == "pause" && !station_id.is_empty() {
                let _ = st.station_hub.set_auto_capture(station_id, false);
            }
            st.event_hub.emit_to_user(
                target_user_id,
                "duplicate_scan",
                json!({
                    "station": station_id,
                    "capture_id": capture_id,
                    "card_name": card.name,
                    "set_code": card.set_code,
                    "collector_number": card.collector_number,
                    "finish": foil_str,
                    "elapsed_ms": dt_ms,
                    "action": action,
                    "message": msg,
                }),
            );
            if action == "skip" {
                if let Some(obj) = identify_json.as_object_mut() {
                    obj.insert("reason".into(), json!(format!("{msg} - skipped, not added again")));
                }
                let _ = std::fs::remove_file(user_store.captures_dir().join(&filename));
                st.station_hub.send_review_done(station_id, &capture_id);
                log_reading(st, record.take(), station_id, &capture_id, "duplicate_skipped", Some(&msg));
                let (tray_count, review_count) = cdb.tray_and_review_counts();
                return Ok(CaptureOutcome {
                    status: "duplicate_skipped",
                    capture_id,
                    file: String::new(),
                    identify_json,
                    added: None,
                    tray_item: None,
                    review_item: None,
                    tray_count,
                    review_count,
                });
            }
            // "review" or "pause": send to review queue instead of silently double-adding
            fail_reason = if action == "pause" {
                format!("{msg} (auto-capture paused)")
            } else {
                msg
            };
            if ocr_name.is_empty() {
                ocr_name = card.name.clone();
            }
            if ocr_set.is_empty() {
                ocr_set = card.set_code.clone();
            }
            if ocr_number.is_empty() {
                ocr_number = card.collector_number.clone();
            }
            matched_card = None;
        }
    }

    if let Some(ref card) = matched_card {
        // Force review if caller explicitly asked for review_only? Normal manual capture ("review")
        // and auto-capture ("auto") both route cleanly based on user's staging_mode preference.
        if prefs.staging_mode {
            let t = cdb.record_scan_tray(
                &capture_id,
                station_id,
                &filename,
                card,
                &prefs.default_condition,
                &foil_str,
                &match_source,
                None,
            )?;
            tray_item = Some(t);
            status_label = "staged";
        } else {
            let input = AddInventoryInput {
                game: Some("mtg".into()),
                card_id: Some(card.id.clone()),
                card_name: Some(card.name.clone()),
                set_name: Some(card.set_name.clone()),
                set_code: Some(card.set_code.clone()),
                card_number: Some(card.collector_number.clone()),
                rarity: Some(card.rarity.clone()),
                type_line: Some(card.type_line.clone()),
                mana_cost: Some(card.mana_cost.clone()),
                colors: Some(card.colors.clone()),
                color_identity: Some(card.color_identity.clone()),
                price_usd: None,
                quantity: Some(1),
                condition: Some(prefs.default_condition.clone()),
                finish: Some(foil_str.clone()),
                location: if prefs.default_location.is_empty() {
                    None
                } else {
                    Some(prefs.default_location.clone())
                },
                tags: None,
            };
            // The copy and its history row (which carries the capture_id) are written together:
            // a capture read again after a crash finds the row and is not added twice.
            let added = cdb.atomically(|| {
                let item = cdb.add_inventory(&input, &st.cards_db)?;
                cdb.link_capture(item.id, &filename, station_id, &capture_id)?;
                let t = cdb.record_scan_tray(
                    &capture_id,
                    station_id,
                    &filename,
                    card,
                    &prefs.default_condition,
                    &foil_str,
                    &match_source,
                    Some(item.id),
                )?;
                Ok((item, t))
            });
            match added {
                Ok((item, t)) => {
                    added_item = Some(item);
                    tray_item = Some(t);
                    status_label = "added";
                }
                Err(e) => {
                    // Not lost: it waits in review instead (it used to say "review" with nothing queued)
                    tracing::warn!("Adding {} ({capture_id}) to the collection failed: {e}", card.name);
                    fail_reason = format!("could not add to the collection: {e}");
                    review_item = Some(cdb.add_review_item(
                        &capture_id,
                        station_id,
                        &filename,
                        &format!("could not add to the collection: {e}"),
                        &card.name,
                        &card.set_code,
                        &card.collector_number,
                        &foil_str,
                        &provider_used,
                    )?);
                }
            }
        }
        // Matched card completed — tell station dropper it may advance to next card
        st.station_hub.send_review_done(station_id, &capture_id);
    } else {
        // Unidentified card -> add to per-user visual Review Queue (dropper waits for approve/discard)
        let rev = cdb.add_review_item(
            &capture_id,
            station_id,
            &filename,
            &fail_reason,
            &ocr_name,
            &ocr_set,
            &ocr_number,
            &foil_str,
            &provider_used,
        )?;
        review_item = Some(rev);
        status_label = "review";
    }

    log_reading(
        st,
        record.take(),
        station_id,
        &capture_id,
        status_label,
        (status_label == "review").then_some(fail_reason.as_str()),
    );
    let (tray_count, review_count) = cdb.tray_and_review_counts();
    let pending_captures = st.db.pending_capture_count();

    st.event_hub.emit_to_user(
        target_user_id,
        "card_captured",
        json!({
            "station": station_id,
            "capture_id": capture_id,
            "file": filename,
            "mode": mode,
            "status": status_label,
            "identify": identify_json,
            "added": added_item,
            "tray_item": tray_item,
            "review_item": review_item,
            "tray_count": tray_count,
            "review_count": review_count,
            "pending_captures": pending_captures,
        }),
    );

    Ok(CaptureOutcome {
        status: status_label,
        capture_id,
        file: filename,
        identify_json,
        added: added_item,
        tray_item,
        review_item,
        tray_count,
        review_count,
    })
}

/// Prune old committed capture JPEGs for `user_store` that are older than `retention_days`
/// and not referenced by `review_queue` or `scan_tray`. Returns number of deleted files.
pub fn prune_old_captures(
    user_store: &UserStore,
    cdb: &CollectionDb,
    retention_days: u32,
) -> usize {
    if retention_days == 0 {
        return 0;
    }
    let dir = user_store.captures_dir();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return 0;
    };
    let keep = cdb.active_capture_files();
    let max_age = std::time::Duration::from_secs(retention_days as u64 * 86_400);
    let now = std::time::SystemTime::now();
    let mut removed = 0usize;
    for ent in entries.flatten() {
        let path = ent.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = ent.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if keep.contains(&name) {
            continue;
        }
        if let Ok(meta) = ent.metadata() {
            if let Ok(modified) = meta.modified() {
                if let Ok(age) = now.duration_since(modified) {
                    if age >= max_age && std::fs::remove_file(&path).is_ok() {
                        removed += 1;
                    }
                }
            }
        }
    }
    removed
}

pub async fn get_scan_state(
    State(st): State<AppState>,
    auth: AuthUser,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let tray = cdb.list_scan_tray(&st.cards_db)?;
    let review = cdb.list_review_queue()?;
    let prefs = cdb.get_scan_prefs();
    let (tray_count, review_count) = cdb.tray_and_review_counts();
    let (staged_entries, staged_copies) = cdb.staged_counts(None);
    Ok(Json(json!({
        "success": true,
        "tray": tray,
        "review": review,
        // The latest review approval's card, while its Undo can still take it back
        "review_undo": cdb.last_review_approval(),
        "prefs": prefs,
        "tray_count": tray_count,
        "staged_entries": staged_entries,
        "staged_copies": staged_copies,
        "review_count": review_count,
        "pending_captures": st.db.pending_capture_count(),
        // Whether the review screen offers "Search with AI"
        "ai_search": VisionAiConfig::load(&st.db).is_usable(),
    })))
}

/// Live reading engine telemetry (`GET /api/scan/telemetry`): queue depth, index health,
/// recent reader breakdown, median/p95 latency, and last read summary.
pub async fn get_scan_telemetry(
    State(st): State<AppState>,
    _auth: AuthUser,
) -> impl IntoResponse {
    let reading = st.reading.clone();
    let telemetry = tokio::task::spawn_blocking(move || reading.recent_telemetry(200))
        .await
        .unwrap_or_default();
    Json(json!({
        "success": true,
        "pending_captures": st.db.pending_capture_count(),
        "health": st.reading.health(),
        "telemetry": telemetry,
    }))
}

pub async fn update_scan_prefs(
    auth: AuthUser,
    Json(raw): Json<Value>,
) -> Result<impl IntoResponse, ApiError> {
    let prefs = UserScanPrefs::from_json(raw)
        .ok_or_else(|| ApiError::bad_request("Invalid scan preferences"))?;
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let saved = cdb.save_scan_prefs(&prefs)?;
    Ok(Json(json!({ "success": true, "prefs": saved })))
}

/// Manual card image upload (`POST /api/scan/upload`) for testing or scanning from a photo file.
pub async fn upload_manual_scan(
    State(st): State<AppState>,
    auth: AuthUser,
    mut multipart: Multipart,
) -> Result<impl IntoResponse, ApiError> {
    let mut image_bytes: Option<Vec<u8>> = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(format!("Invalid upload: {e}")))?
    {
        if field.name() == Some("image") || image_bytes.is_none() {
            let data = field
                .bytes()
                .await
                .map_err(|e| ApiError::bad_request(format!("Read image failed: {e}")))?;
            if !data.is_empty() {
                image_bytes = Some(data.to_vec());
            }
        }
    }
    let bytes = image_bytes.ok_or_else(|| ApiError::bad_request("Missing image file"))?;
    let capture_id = format!("up-{}", uuid::Uuid::new_v4().simple());
    let out = process_capture_for_user(
        &st,
        &auth.user.id,
        &auth.store,
        "",
        capture_id,
        "manual",
        bytes,
        None,
    )
    .await?;
    Ok((
        StatusCode::OK,
        Json(json!({
            "success": true,
            "status": out.status,
            "capture_id": out.capture_id,
            "file": out.file,
            "identify": out.identify_json,
            "added": out.added,
            "tray_item": out.tray_item,
            "review_item": out.review_item,
            "tray_count": out.tray_count,
            "review_count": out.review_count,
        })),
    ))
}

#[derive(Debug)]
enum WebcamCrop {
    Detected {
        jpeg: Vec<u8>,
        quad: [[f32; 2]; 4],
        score: f32,
    },
    GuideFallback {
        jpeg: Vec<u8>,
    },
    Clipped {
        quad: [[f32; 2]; 4],
    },
    NoCard,
}

fn parse_guide_rect(raw: &str) -> Option<(f32, f32, f32, f32)> {
    let parts: Vec<f32> = raw
        .split(',')
        .map(|s| s.trim().parse::<f32>().ok())
        .collect::<Option<Vec<_>>>()?;
    if parts.len() != 4 || parts.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let (x0, y0, x1, y1) = (
        parts[0].clamp(0.0, 1.0),
        parts[1].clamp(0.0, 1.0),
        parts[2].clamp(0.0, 1.0),
        parts[3].clamp(0.0, 1.0),
    );
    if x1 - x0 < 0.08 || y1 - y0 < 0.08 {
        return None;
    }
    Some((x0, y0, x1, y1))
}

fn encode_rgb_jpeg(rgb: &ImgRgb, quality: u8) -> Option<Vec<u8>> {
    let mut buf = Cursor::new(Vec::with_capacity((rgb.w * rgb.h) / 4));
    let enc = JpegEncoder::new_with_quality(&mut buf, quality);
    enc.write_image(&rgb.data, rgb.w as u32, rgb.h as u32, ColorType::Rgb8.into())
        .ok()?;
    Some(buf.into_inner())
}

fn normalize_quad(corners: &[Point; 4], w: usize, h: usize) -> [[f32; 2]; 4] {
    let fw = (w.max(1)) as f32;
    let fh = (h.max(1)) as f32;
    std::array::from_fn(|i| [corners[i].x / fw, corners[i].y / fh])
}

fn detect_and_warp_webcam(
    detector: &ObjectDetector,
    rgb: &ImgRgb,
    guide: Option<(f32, f32, f32, f32)>,
    auto_mode: bool,
) -> WebcamCrop {
    let mut best_det: Option<([Point; 4], f32, bool)> = None;

    // 1. Search a generous padded ROI around the on-screen guide first so CornerNet sees the card
    //    at a large, clean scale even on wide 16:9 laptop webcams.
    if let Some((gx0, gy0, gx1, gy1)) = guide {
        let gw = gx1 - gx0;
        let gh = gy1 - gy0;
        let pad_x = gw * 0.35;
        let pad_y = gh * 0.35;
        let rx0 = ((gx0 - pad_x).max(0.0) * rgb.w as f32).floor() as usize;
        let ry0 = ((gy0 - pad_y).max(0.0) * rgb.h as f32).floor() as usize;
        let rx1 = (((gx1 + pad_x).min(1.0) * rgb.w as f32).ceil() as usize).min(rgb.w);
        let ry1 = (((gy1 + pad_y).min(1.0) * rgb.h as f32).ceil() as usize).min(rgb.h);
        if rx1 > rx0 + 64 && ry1 > ry0 + 64 {
            let roi = rgb.crop(rx0, ry0, rx1 - rx0, ry1 - ry0);
            if let Some(det) = detector.detect_with(&roi, None, true) {
                let translated: [Point; 4] = std::array::from_fn(|i| {
                    Point::new(det.corners[i].x + rx0 as f32, det.corners[i].y + ry0 as f32)
                });
                // Re-check clipping against the FULL frame bounds (not just the padded ROI)
                let pad_fx = rgb.w as f32 * 0.03;
                let pad_fy = rgb.h as f32 * 0.03;
                let clipped_full = !translated.iter().all(|p| {
                    p.x >= -pad_fx
                        && p.x <= rgb.w as f32 + pad_fx
                        && p.y >= -pad_fy
                        && p.y <= rgb.h as f32 + pad_fy
                });
                best_det = Some((translated, det.score, clipped_full));
            }
        }
    }

    // 2. If not cleanly found inside the guide ROI, fall back to a full-frame search.
    if best_det.as_ref().is_none_or(|(_, _, clipped)| *clipped) {
        if let Some(det) = detector.detect_with(rgb, None, true) {
            if !det.clipped || best_det.is_none() {
                best_det = Some((det.corners, det.score, det.clipped));
            }
        }
    }

    if let Some((corners, score, clipped)) = best_det {
        let quad = normalize_quad(&corners, rgb.w, rgb.h);
        if clipped {
            return WebcamCrop::Clipped { quad };
        }
        if let Some(warped) = warp_card(rgb, corners) {
            if warped.w >= 80 && warped.h >= 110 {
                if let Some(jpeg) = encode_rgb_jpeg(&warped, 92) {
                    return WebcamCrop::Detected { jpeg, quad, score };
                }
            }
        }
    }

    // 3. Auto-scan strictly requires a detected unclipped card; manual capture can fall back to
    //    cropping the guide rectangle (helpful when fingers occlude card corners).
    if !auto_mode {
        if let Some((gx0, gy0, gx1, gy1)) = guide {
            let x0 = (gx0 * rgb.w as f32).floor() as usize;
            let y0 = (gy0 * rgb.h as f32).floor() as usize;
            let x1 = ((gx1 * rgb.w as f32).ceil() as usize).min(rgb.w);
            let y1 = ((gy1 * rgb.h as f32).ceil() as usize).min(rgb.h);
            if x1 > x0 + 80 && y1 > y0 + 110 {
                let cropped = rgb.crop(x0, y0, x1 - x0, y1 - y0);
                if let Some(jpeg) = encode_rgb_jpeg(&cropped, 92) {
                    return WebcamCrop::GuideFallback { jpeg };
                }
            }
        }
    }

    WebcamCrop::NoCard
}

/// Browser webcam frame capture (`POST /api/scan/webcam`).
/// Runs server-side `CornerNet` + perspective dewarp before feeding into `ReadingEngine`.
pub async fn upload_webcam_scan(
    State(st): State<AppState>,
    auth: AuthUser,
    mut multipart: Multipart,
) -> Result<impl IntoResponse, ApiError> {
    let mut image_bytes: Option<Vec<u8>> = None;
    let mut auto_mode = false;
    let mut guide_raw: Option<String> = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(format!("Invalid webcam upload: {e}")))?
    {
        match field.name() {
            Some("auto") => {
                if let Ok(t) = field.text().await {
                    let s = t.trim().to_ascii_lowercase();
                    auto_mode = matches!(s.as_str(), "1" | "true" | "yes" | "on");
                }
            }
            Some("guide") => {
                if let Ok(t) = field.text().await {
                    if !t.trim().is_empty() {
                        guide_raw = Some(t);
                    }
                }
            }
            Some("image") => {
                let data = field
                    .bytes()
                    .await
                    .map_err(|e| ApiError::bad_request(format!("Read webcam image failed: {e}")))?;
                if !data.is_empty() {
                    image_bytes = Some(data.to_vec());
                }
            }
            _ => {
                if image_bytes.is_none() {
                    if let Ok(data) = field.bytes().await {
                        if !data.is_empty() {
                            image_bytes = Some(data.to_vec());
                        }
                    }
                }
            }
        }
    }

    let raw_bytes = image_bytes.ok_or_else(|| ApiError::bad_request("Missing image file"))?;
    let guide = guide_raw.as_deref().and_then(parse_guide_rect);
    let detector = st.card_detector.clone();

    let crop_res = tokio::task::spawn_blocking(move || -> Result<WebcamCrop, String> {
        let dyn_img = image::load_from_memory(&raw_bytes)
            .map_err(|e| format!("Invalid webcam image: {e}"))?;
        let rgb8 = dyn_img.into_rgb8();
        let rgb = ImgRgb::from_raw(rgb8.width() as usize, rgb8.height() as usize, rgb8.into_raw());
        Ok(detect_and_warp_webcam(&detector, &rgb, guide, auto_mode))
    })
    .await
    .map_err(|e| ApiError::internal(format!("webcam detect join error: {e}")))?
    .map_err(ApiError::bad_request)?;

    let (card_jpeg, detected, used_guide_crop, quad, detect_score) = match crop_res {
        WebcamCrop::NoCard => {
            return Ok((
                StatusCode::OK,
                Json(json!({
                    "success": true,
                    "status": "no_card",
                    "detected": false,
                    "message": "No card detected — hold the card upright inside the guide frame",
                })),
            ));
        }
        WebcamCrop::Clipped { quad } => {
            return Ok((
                StatusCode::OK,
                Json(json!({
                    "success": true,
                    "status": "clipped",
                    "detected": true,
                    "quad": quad,
                    "message": "Card edge cut off — center the whole card inside the guide frame",
                })),
            ));
        }
        WebcamCrop::Detected { jpeg, quad, score } => (jpeg, true, false, Some(quad), Some(score)),
        WebcamCrop::GuideFallback { jpeg } => (jpeg, false, true, None, None),
    };

    let capture_id = format!("wc-{}", uuid::Uuid::new_v4().simple());
    let out = process_capture_for_user(
        &st,
        &auth.user.id,
        &auth.store,
        "webcam",
        capture_id,
        "webcam",
        card_jpeg,
        None,
    )
    .await?;

    Ok((
        StatusCode::OK,
        Json(json!({
            "success": true,
            "status": out.status,
            "detected": detected,
            "used_guide_crop": used_guide_crop,
            "quad": quad,
            "detect_score": detect_score,
            "capture_id": out.capture_id,
            "file": out.file,
            "identify": out.identify_json,
            "added": out.added,
            "tray_item": out.tray_item,
            "review_item": out.review_item,
            "tray_count": out.tray_count,
            "review_count": out.review_count,
        })),
    ))
}

#[derive(Debug, Deserialize)]
pub struct ToCollectionQuery {
    pub station_id: Option<String>,
}

/// Preview moving Scanned Inventory into Collection (`GET /api/scan/tray/to-collection`):
/// returns waiting entry/copy counts, existing collection locations, and paper deck names.
pub async fn tray_to_collection_info(
    auth: AuthUser,
    Query(q): Query<ToCollectionQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let (entries, cards) = cdb.staged_counts(q.station_id.as_deref());
    let locations = cdb.list_locations();
    let decks = cdb.list_paper_deck_names();
    Ok(Json(json!({
        "success": true,
        "entries": entries,
        "cards": cards,
        "locations": locations,
        "decks": decks,
    })))
}

#[derive(Debug, Deserialize)]
pub struct UpdateTrayItemReq {
    pub quantity: Option<i64>,
    pub condition: Option<String>,
    pub finish: Option<String>,
}

pub async fn update_tray_item(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(id): Path<i64>,
    Json(req): Json<UpdateTrayItemReq>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let item = cdb.update_tray_item(
        id,
        req.quantity,
        req.condition.as_deref(),
        req.finish.as_deref(),
        &st.cards_db,
    )?;
    let (tray_count, review_count) = cdb.tray_and_review_counts();
    let (staged_entries, staged_copies) = cdb.staged_counts(None);
    Ok(Json(json!({
        "success": true,
        "item": item,
        "tray_count": tray_count,
        "staged_entries": staged_entries,
        "staged_copies": staged_copies,
        "review_count": review_count,
    })))
}

#[derive(Debug, Deserialize)]
pub struct CommitTrayReq {
    pub location: Option<String>,
    pub condition: Option<String>,
    pub station_id: Option<String>,
}

pub async fn commit_tray(
    State(st): State<AppState>,
    auth: AuthUser,
    Json(req): Json<CommitTrayReq>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let (committed, moved_copies) = cdb.commit_scan_tray(
        req.location.as_deref(),
        req.condition.as_deref(),
        req.station_id.as_deref(),
        &st.cards_db,
    )?;
    let (tray_count, review_count) = cdb.tray_and_review_counts();
    let (staged_entries, staged_copies) = cdb.staged_counts(None);
    Ok(Json(json!({
        "success": true,
        "committed": committed,
        "moved_copies": moved_copies,
        "tray_count": tray_count,
        "staged_entries": staged_entries,
        "staged_copies": staged_copies,
        "review_count": review_count,
    })))
}

#[derive(Debug, Deserialize, Default)]
pub struct ClearTrayReq {
    pub station_id: Option<String>,
}

pub async fn undo_last_scan(auth: AuthUser) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let undone = cdb.undo_last_scan()?;
    let (tray_count, review_count) = cdb.tray_and_review_counts();
    Ok(Json(json!({
        "success": true,
        "undone": undone,
        "tray_count": tray_count,
        "review_count": review_count,
    })))
}

pub async fn delete_tray_item(
    auth: AuthUser,
    Path(id): Path<i64>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let removed = cdb.remove_tray_item(id, true)?;
    let (tray_count, review_count) = cdb.tray_and_review_counts();
    Ok(Json(json!({
        "success": true,
        "removed": removed,
        "tray_count": tray_count,
        "review_count": review_count,
    })))
}

pub async fn tray_item_to_review(
    auth: AuthUser,
    Path(id): Path<i64>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let review = cdb.move_tray_item_to_review(id)?;
    let (tray_count, review_count) = cdb.tray_and_review_counts();
    Ok(Json(json!({
        "success": true,
        "review": review,
        "tray_count": tray_count,
        "review_count": review_count,
    })))
}

pub async fn clear_tray(
    auth: AuthUser,
    body: Option<Json<ClearTrayReq>>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let station_id = body.and_then(|b| b.0.station_id);
    let cleared = cdb.clear_scan_tray(station_id.as_deref())?;
    Ok(Json(json!({ "success": true, "cleared": cleared })))
}

pub async fn approve_review(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(id): Path<i64>,
    Json(input): Json<ApproveReviewInput>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let (rev, added, tray_item) = cdb.approve_review_item(id, &input, &st.cards_db)?;
    // Unblock card dropper on station if waiting for this capture
    st.station_hub.send_review_done(&rev.station_id, &rev.capture_id);
    log_review_pick(&st, &auth.store.captures_dir().join(&rev.capture_file), &rev, &input.card_id);
    let (tray_count, review_count) = cdb.tray_and_review_counts();
    Ok(Json(json!({
        "success": true,
        "added": added,
        "tray_item": tray_item,
        "tray_count": tray_count,
        "review_count": review_count,
        "review_undo": cdb.last_review_approval(),
    })))
}

/// `POST /api/review/undo`: take back the latest review approval (what it added) and put its
/// review item back with its capture identity, to be reviewed again.
pub async fn undo_review_approval(
    State(st): State<AppState>,
    auth: AuthUser,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let item = match cdb.undo_review_approval() {
        Ok(item) => {
            // The reading log: that pick no longer stands (the last pick of a capture is its answer)
            st.reading.append_record(&json!({ "kind": "review_pick_undone", "capture_id": item.capture_id }));
            item
        }
        Err(e) => {
            // That card was changed since: its Undo can never work, it goes (a trade's hold
            // can be released, and the Undo tried again)
            if matches!(&e, crate::db::DbError::Conflict(m) if m.starts_with("Cannot undo")) {
                cdb.forget_review_approval();
            }
            return Err(e.into());
        }
    };
    let (tray_count, review_count) = cdb.tray_and_review_counts();
    Ok(Json(json!({
        "success": true,
        "review_item": item,
        "tray_count": tray_count,
        "review_count": review_count,
    })))
}

pub async fn discard_review(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(id): Path<i64>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let rev = cdb.discard_review_item(id)?;
    // Unblock card dropper on station if waiting for this capture
    st.station_hub.send_review_done(&rev.station_id, &rev.capture_id);
    let (tray_count, review_count) = cdb.tray_and_review_counts();
    Ok(Json(json!({
        "success": true,
        "tray_count": tray_count,
        "review_count": review_count,
    })))
}

/// Top-5 visual image-index candidates for a capture in the Review Queue (`GET /api/review/{id}/candidates`).
pub async fn review_candidates(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(id): Path<i64>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let items = cdb.list_review_queue()?;
    let item = items
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| ApiError::not_found("Review item not found"))?;
    let img_path = auth.store.captures_dir().join(&item.capture_file);
    let bytes = std::fs::read(&img_path)
        .map_err(|_| ApiError::not_found("Capture image not found"))?;
    let reading = st.reading.clone();
    let cards_db = st.cards_db.clone();
    let candidates = tokio::task::spawn_blocking(move || {
        let dyn_img = image::load_from_memory(&bytes).ok()?;
        let rgb = dyn_img.to_rgb8();
        let img = card_cv::img::ImgRgb::from_raw(
            rgb.width() as usize,
            rgb.height() as usize,
            rgb.into_raw(),
        );
        Some(reading.visual_candidates_for_rgb(&img, &cards_db))
    })
    .await
    .ok()
    .flatten()
    .unwrap_or_default();
    // Each as the whole card (prices, finishes, treatments), as the search gives it
    let ids: Vec<String> = candidates.iter().map(|c| c.id.clone()).collect();
    let full = st.cards_db.lookup_many(&ids);
    let candidates: Vec<Value> = candidates
        .iter()
        .map(|c| {
            let mut v = full
                .get(&c.id)
                .and_then(|card| serde_json::to_value(card).ok())
                .unwrap_or_else(|| serde_json::to_value(c).unwrap_or(Value::Null));
            v["similarity"] = json!(c.similarity);
            v
        })
        .collect();
    Ok(Json(json!({ "success": true, "candidates": candidates })))
}

/// `POST /api/review/{id}/ai`: "Search with AI": the review item's picture goes to the Vision
/// AI provider the admin chose (only when someone presses the button; scanning never sends
/// one), and its guess comes back with the card it names, if the card data has it, and
/// whether the picture disagrees with that card. Writes nothing (outside the write gate: a
/// provider can take seconds).
pub async fn review_ai(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(id): Path<i64>,
) -> Result<impl IntoResponse, ApiError> {
    let cfg = VisionAiConfig::load(&st.db);
    if !cfg.is_usable() {
        return Err(ApiError::bad_request(
            "Search with AI is off: an admin chooses a provider and turns it on in Settings",
        ));
    }
    let item = {
        let cdb = CollectionDb::open(&auth.store.collection_db())?;
        cdb.get_review_item(id)?
            .ok_or_else(|| ApiError::not_found("Review item not found"))?
    };
    let path = auth
        .store
        .safe_capture_path(&item.capture_file)
        .ok_or_else(|| ApiError::not_found("Capture image not found"))?;
    let bytes = std::fs::read(&path).map_err(|_| ApiError::not_found("Capture image not found"))?;
    let res = vision_ai::identify_with_vision_ai(&bytes, &cfg, &st.cards_db)
        .await
        .map_err(|e| {
            // A provider's error can carry the request's address, and Gemini's has the key in it
            let key = cfg.api_key.trim();
            let msg = if key.is_empty() { e } else { e.replace(key, "***") };
            tracing::warn!("Search with AI failed for review item {id}: {msg}");
            ApiError {
                status: StatusCode::BAD_GATEWAY,
                message: format!("The AI did not answer: {msg}"),
                code: Some("unavailable"),
            }
        })?;
    let disagrees = match res.matched.clone() {
        Some(card) => {
            let reading = st.reading.clone();
            let name = res.guess.name.clone();
            tokio::task::spawn_blocking(move || reading.picture_disagrees_with_card(&bytes, &card, &name))
                .await
                .ok()
                .flatten()
        }
        None => None,
    };
    Ok(Json(json!({
        "success": true,
        "guess": res.guess,
        "card": res.matched,
        "provider": res.provider,
        // The picture index sees another card (gap >= 0.06): say so beside the guess
        "disagrees": disagrees,
    })))
}

/* ---- Admin Vision AI Configuration ---- */

pub async fn admin_get_vision_ai(
    State(st): State<AppState>,
    _admin: AdminUser,
) -> impl IntoResponse {
    let cfg = VisionAiConfig::load(&st.db);
    Json(json!({ "success": true, "vision_ai": cfg.to_public() }))
}

#[derive(Debug, Deserialize)]
pub struct UpdateVisionAiReq {
    pub enabled: Option<bool>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub api_key: Option<String>,
    pub clear_api_key: Option<bool>,
    pub base_url: Option<String>,
    pub prompt: Option<String>,
    pub reset_prompt: Option<bool>,
}

pub async fn admin_update_vision_ai(
    State(st): State<AppState>,
    _admin: AdminUser,
    Json(req): Json<UpdateVisionAiReq>,
) -> Result<impl IntoResponse, ApiError> {
    let mut cfg = VisionAiConfig::load(&st.db);
    if let Some(en) = req.enabled {
        cfg.enabled = en;
    }
    if let Some(p) = req.provider {
        let p_low = p.trim().to_ascii_lowercase();
        if !matches!(p_low.as_str(), "none" | "openai" | "gemini" | "anthropic" | "ollama") {
            return Err(ApiError::bad_request(
                "provider must be none, openai, gemini, anthropic, or ollama",
            ));
        }
        cfg.provider = p_low.clone();
        // Sync active api_key/model fields to the newly selected provider's saved values
        cfg.api_key = cfg.api_keys.get(&p_low).cloned().unwrap_or_default();
        if req.model.is_none() {
            cfg.model = cfg.models.get(&p_low).cloned().unwrap_or_default();
        }
    }
    if let Some(m) = req.model {
        let trimmed = m.trim().to_string();
        cfg.model = trimmed.clone();
        if !cfg.provider.is_empty() && cfg.provider != "none" {
            if trimmed.is_empty() {
                cfg.models.remove(&cfg.provider);
            } else {
                cfg.models.insert(cfg.provider.clone(), trimmed);
            }
        }
    }
    if let Some(u) = req.base_url {
        cfg.base_url = u.trim().to_string();
    }
    if req.clear_api_key == Some(true) {
        let p = cfg.provider.clone();
        cfg.clear_provider_key(&p);
    } else if let Some(k) = req.api_key {
        if !k.trim().is_empty() {
            let p = cfg.provider.clone();
            cfg.set_provider_key(&p, &k);
        }
    }
    if req.reset_prompt == Some(true) {
        cfg.prompt.clear();
    } else if let Some(pr) = req.prompt {
        let trimmed = pr.trim();
        if trimmed.is_empty() || trimmed == vision_ai::DEFAULT_MTG_PROMPT.trim() {
            cfg.prompt.clear();
        } else {
            cfg.prompt = trimmed.to_string();
        }
    }
    cfg.save(&st.db)?;
    Ok(Json(json!({ "success": true, "vision_ai": cfg.to_public() })))
}

#[derive(Debug, Deserialize, Default)]
pub struct VisionAiModelsQuery {
    pub provider: Option<String>,
    pub base_url: Option<String>,
}

pub async fn admin_list_vision_ai_models(
    State(st): State<AppState>,
    _admin: AdminUser,
    Query(q): Query<VisionAiModelsQuery>,
) -> impl IntoResponse {
    let saved = VisionAiConfig::load(&st.db);
    let provider = q
        .provider
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| saved.provider.clone());
    let base_url = q
        .base_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&saved.base_url);

    let mut discovered = false;
    let mut discovery_error: Option<String> = None;
    let saved_key = saved
        .api_keys
        .get(&provider)
        .map(String::as_str)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| (saved.provider == provider && !saved.api_key.trim().is_empty()).then_some(saved.api_key.as_str()))
        .unwrap_or("");

    let models = if provider == "ollama" || !saved_key.is_empty() {
        match vision_ai::discover_provider_models(&provider, base_url, saved_key).await {
            Ok(list) if !list.is_empty() => {
                discovered = true;
                list
            }
            Ok(_) => vision_ai::curated_models(&provider),
            Err(e) => {
                discovery_error = Some(e);
                vision_ai::curated_models(&provider)
            }
        }
    } else {
        vision_ai::curated_models(&provider)
    };
    Json(json!({
        "success": true,
        "provider": provider,
        "default_model": vision_ai::default_model_for(&provider),
        "models": models,
        "discovered": discovered,
        "discovery_error": discovery_error,
    }))
}

#[derive(Debug, Deserialize, Default)]
pub struct TestVisionAiReq {
    pub provider: Option<String>,
    pub model: Option<String>,
    pub api_key: Option<String>,
    pub base_url: Option<String>,
}

pub async fn admin_test_vision_ai(
    State(st): State<AppState>,
    _admin: AdminUser,
    Json(req): Json<TestVisionAiReq>,
) -> Result<impl IntoResponse, ApiError> {
    let mut cfg = VisionAiConfig::load(&st.db);
    if let Some(p) = req.provider.filter(|s| !s.trim().is_empty()) {
        let p_low = p.trim().to_ascii_lowercase();
        cfg.provider = p_low.clone();
        cfg.api_key = cfg.api_keys.get(&p_low).cloned().unwrap_or_default();
        cfg.model = cfg.models.get(&p_low).cloned().unwrap_or_default();
    }
    if let Some(m) = req.model.filter(|s| !s.trim().is_empty()) {
        cfg.model = m.trim().to_string();
    }
    if let Some(u) = req.base_url {
        cfg.base_url = u.trim().to_string();
    }
    if let Some(k) = req.api_key.filter(|s| !s.trim().is_empty()) {
        let p = cfg.provider.clone();
        cfg.set_provider_key(&p, &k);
    }
    match vision_ai::test_provider(&cfg).await {
        Ok(res) => Ok(Json(json!({ "success": true, "test": res }))),
        Err(e) => Err(ApiError::bad_request(e)),
    }
}

/* ---- Admin Reading Report ---- */

#[derive(Debug, Deserialize, Default)]
pub struct ReadingReportQuery {
    pub limit: Option<usize>,
}

pub async fn admin_reading_report(
    State(st): State<AppState>,
    _admin: AdminUser,
    Query(q): Query<ReadingReportQuery>,
) -> impl IntoResponse {
    let limit = q.limit.unwrap_or(500).min(10_000);
    let reading = st.reading.clone();
    let report = tokio::task::spawn_blocking(move || reading.reading_report(limit))
        .await
        .unwrap_or_default();
    Json(json!({
        "success": true,
        "limit": limit,
        "health": st.reading.health(),
        "report": report,
    }))
}

#[cfg(test)]
mod webcam_tests {
    use super::*;

    #[test]
    fn parse_guide_rect_validates_bounds() {
        assert_eq!(parse_guide_rect("0.3,0.1,0.7,0.9"), Some((0.3, 0.1, 0.7, 0.9)));
        assert_eq!(parse_guide_rect("bad"), None);
        assert_eq!(parse_guide_rect("0.5,0.1,0.51,0.9"), None); // too narrow
        assert_eq!(parse_guide_rect("0.8,0.1,0.2,0.9"), None); // inverted
    }

    #[test]
    fn blank_frame_returns_no_card_in_auto_and_fallback_in_manual() {
        let det = ObjectDetector::new(false, None);
        let blank = ImgRgb::new(640, 480);
        let guide = Some((0.3, 0.1, 0.7, 0.9));

        assert!(matches!(
            detect_and_warp_webcam(&det, &blank, guide, true),
            WebcamCrop::NoCard
        ));
        assert!(matches!(
            detect_and_warp_webcam(&det, &blank, guide, false),
            WebcamCrop::GuideFallback { .. }
        ));
    }
}
