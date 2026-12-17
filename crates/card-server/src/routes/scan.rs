use crate::auth::{AdminUser, ApiError, AuthUser};
use crate::cards_db::CardInfo;
use crate::collection_db::{
    AddInventoryInput, ApproveReviewInput, CollectionDb, InventoryItem, ReviewQueueItem,
    ScanTrayItem, UserScanPrefs,
};
use crate::state::AppState;
use crate::user_store::UserStore;
use crate::vision_ai::{self, VisionAiConfig};
use axum::extract::{Multipart, Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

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
/// and manual photo uploads (`POST /api/scan/upload`).
#[allow(clippy::too_many_arguments)]
pub async fn process_capture_for_user(
    st: &AppState,
    target_user_id: &str,
    user_store: &UserStore,
    station_id: &str,
    capture_id: String,
    mode: &str,
    bytes: Vec<u8>,
) -> Result<CaptureOutcome, ApiError> {
    user_store
        .ensure_dirs()
        .map_err(|e| ApiError::internal(format!("failed preparing user dirs: {e}")))?;

    let filename = format!("{capture_id}.jpg");
    let dest = user_store.captures_dir().join(&filename);
    std::fs::write(&dest, &bytes)
        .map_err(|e| ApiError::internal(format!("failed saving capture: {e}")))?;

    // Stage 2: In-process Rust PP-OCRv6 identification (off async executor)
    let ocr = st.ocr.clone();
    let cards_db = st.cards_db.clone();
    let bytes_for_ocr = bytes.clone();
    let id_res = tokio::task::spawn_blocking(move || ocr.identify_jpeg(&bytes_for_ocr, &cards_db))
        .await
        .map_err(|e| ApiError::internal(format!("OCR worker panicked: {e}")))?;

    let mut matched_card: Option<CardInfo> = None;
    let mut foil_str = "regular".to_string();
    let mut match_source = "ocr".to_string();
    let mut ocr_name = String::new();
    let mut ocr_set = String::new();
    let mut ocr_number = String::new();
    let mut provider_used = String::new();
    let mut identify_json = Value::Null;
    let mut fail_reason = "No card matched".to_string();

    match id_res {
        Ok(res) => {
            provider_used = res.provider.clone();
            if let Some(ref o) = res.ocr {
                ocr_name = o.name.clone();
                ocr_set = o.set_code.clone();
                ocr_number = o.collector_number.clone();
                if o.foil == "foil" {
                    foil_str = "foil".to_string();
                }
            }
            if let Some(ref c) = res.matched {
                matched_card = Some(c.clone());
            }
            identify_json = serde_json::to_value(&res).unwrap_or(Value::Null);
        }
        Err(e) => {
            tracing::warn!("OCR failed for capture {capture_id}: {e}");
            fail_reason = format!("OCR unavailable: {e}");
        }
    }

    // Stage 3: Optional Vision AI fallback if OCR couldn't identify the card
    if matched_card.is_none() {
        let ai_cfg = VisionAiConfig::load(&st.db);
        if ai_cfg.enabled && ai_cfg.provider != "none" {
            match vision_ai::identify_with_vision_ai(&bytes, &ai_cfg, &st.cards_db).await {
                Ok(ai_res) => {
                    provider_used = ai_res.provider.clone();
                    if ocr_name.is_empty() {
                        ocr_name = ai_res.guess.name.clone();
                    }
                    if ocr_set.is_empty() {
                        ocr_set = ai_res.guess.set_code.clone();
                    }
                    if ocr_number.is_empty() {
                        ocr_number = ai_res.guess.collector_number.clone();
                    }
                    if ai_res.guess.foil {
                        foil_str = "foil".to_string();
                    }
                    if let Some(card) = ai_res.matched {
                        matched_card = Some(card.clone());
                        match_source = ai_res.provider.clone();
                        identify_json = json!({
                            "matched": card,
                            "match_kind": "vision_ai",
                            "ocr": ai_res.guess,
                            "provider": ai_res.provider,
                            "elapsed_ms": 0,
                        });
                    }
                }
                Err(e) => {
                    tracing::warn!("Vision AI fallback failed for {capture_id}: {e}");
                }
            }
        }
    }

    let cdb = CollectionDb::open(&user_store.collection_db())?;
    let prefs = cdb.get_scan_prefs();

    let mut added_item = None;
    let mut tray_item = None;
    let mut review_item = None;
    let mut status_label = "review";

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
            if let Ok(item) = cdb.add_inventory(&input, &st.cards_db) {
                let t = cdb
                    .record_scan_tray(
                        &capture_id,
                        station_id,
                        &filename,
                        card,
                        &prefs.default_condition,
                        &foil_str,
                        &match_source,
                        Some(item.id),
                    )
                    .ok();
                added_item = Some(item);
                tray_item = t;
                status_label = "added";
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

    let (tray_count, review_count) = cdb.tray_and_review_counts();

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

pub async fn get_scan_state(
    State(st): State<AppState>,
    auth: AuthUser,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let tray = cdb.list_scan_tray(&st.cards_db)?;
    let review = cdb.list_review_queue()?;
    let prefs = cdb.get_scan_prefs();
    let (tray_count, review_count) = cdb.tray_and_review_counts();
    Ok(Json(json!({
        "success": true,
        "tray": tray,
        "review": review,
        "prefs": prefs,
        "tray_count": tray_count,
        "review_count": review_count,
    })))
}

pub async fn update_scan_prefs(
    auth: AuthUser,
    Json(prefs): Json<UserScanPrefs>,
) -> Result<impl IntoResponse, ApiError> {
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

#[derive(Debug, Deserialize)]
pub struct CommitTrayReq {
    pub location: Option<String>,
    pub condition: Option<String>,
}

pub async fn commit_tray(
    State(st): State<AppState>,
    auth: AuthUser,
    Json(req): Json<CommitTrayReq>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let committed = cdb.commit_scan_tray(
        req.location.as_deref(),
        req.condition.as_deref(),
        &st.cards_db,
    )?;
    let (tray_count, review_count) = cdb.tray_and_review_counts();
    Ok(Json(json!({
        "success": true,
        "committed": committed,
        "tray_count": tray_count,
        "review_count": review_count,
    })))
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

pub async fn clear_tray(auth: AuthUser) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let cleared = cdb.clear_scan_tray()?;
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
    let (tray_count, review_count) = cdb.tray_and_review_counts();
    Ok(Json(json!({
        "success": true,
        "added": added,
        "tray_item": tray_item,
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
    pub base_url: Option<String>,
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
        cfg.provider = p_low;
    }
    if let Some(m) = req.model {
        cfg.model = m.trim().to_string();
    }
    if let Some(u) = req.base_url {
        cfg.base_url = u.trim().to_string();
    }
    // Only overwrite api_key when a non-empty value is explicitly supplied (or cleared via "")
    if let Some(k) = req.api_key {
        if !k.trim().is_empty() {
            cfg.api_key = k.trim().to_string();
        }
    }
    cfg.save(&st.db)?;
    Ok(Json(json!({ "success": true, "vision_ai": cfg.to_public() })))
}
