use crate::auth::{generate_token, hash_token, AdminUser, ApiError, AuthUser};
use crate::collection_db::{AddInventoryInput, CollectionDb};
use crate::db::{Role, StationRecord};
use crate::state::AppState;
use axum::body::Body;
use axum::extract::{Multipart, Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Debug, Deserialize)]
pub struct CreateStationTokenReq {
    pub label: Option<String>,
    /// True creates a shared station token (admin only); false/omitted creates a personal token for the caller.
    pub shared: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct ClaimStationReq {
    /// Admins may pass `force: true` to take over a shared station from another user.
    pub force: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct SetStationOwnerReq {
    /// `null` makes the station shared; a user ID assigns it as that user's personal station.
    pub owner_user_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct StationCommandReq {
    pub method: String,
    #[serde(default)]
    pub args: Vec<Value>,
    #[serde(default)]
    pub kwargs: serde_json::Map<String, Value>,
}

#[derive(Debug, Deserialize)]
pub struct AutoCaptureReq {
    pub enabled: bool,
}

fn can_view_station(rec: &StationRecord, user_id: &str, is_admin: bool) -> bool {
    if is_admin {
        return true;
    }
    match rec.owner_user_id.as_deref() {
        Some(owner) => owner == user_id,
        None => true, // shared station visible to all authenticated users
    }
}

fn can_control_station(rec: &StationRecord, user_id: &str, is_admin: bool) -> bool {
    if is_admin {
        return true;
    }
    match rec.owner_user_id.as_deref() {
        Some(owner) => owner == user_id,
        None => rec.active_user_id.as_deref() == Some(user_id),
    }
}

pub async fn list_station_tokens(
    State(st): State<AppState>,
    auth: AuthUser,
) -> Result<impl IntoResponse, ApiError> {
    let tokens = st
        .db
        .list_station_tokens(&auth.user.id, auth.user.role == Role::Admin)?;
    Ok(Json(json!({ "success": true, "tokens": tokens })))
}

pub async fn create_station_token(
    State(st): State<AppState>,
    auth: AuthUser,
    Json(req): Json<CreateStationTokenReq>,
) -> Result<impl IntoResponse, ApiError> {
    let is_shared = req.shared.unwrap_or(false);
    if is_shared && auth.user.role != Role::Admin {
        return Err(ApiError::forbidden(
            "Only admins can create shared station tokens",
        ));
    }
    let label = req.label.as_deref().unwrap_or("").trim();
    if label.len() > 80 {
        return Err(ApiError::bad_request("Label must be 80 characters or fewer"));
    }
    let owner = if is_shared {
        None
    } else {
        Some(auth.user.id.as_str())
    };
    let raw_token = generate_token();
    let info = st
        .db
        .create_station_token(&hash_token(&raw_token), owner, label)?;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "success": true,
            "token": raw_token,
            "info": info,
        })),
    ))
}

pub async fn revoke_station_token(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(token_id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    st.db
        .revoke_station_token(&token_id, &auth.user.id, auth.user.role == Role::Admin)?;
    Ok(Json(json!({ "success": true })))
}

pub async fn list_stations(
    State(st): State<AppState>,
    auth: AuthUser,
) -> Result<impl IntoResponse, ApiError> {
    let stations = st
        .db
        .list_visible_stations(&auth.user.id, auth.user.role == Role::Admin)?;
    let enriched: Vec<Value> = stations
        .into_iter()
        .map(|rec| {
            let live = st.station_hub.snapshot(&rec.id);
            let mut v = serde_json::to_value(&rec).unwrap_or(Value::Null);
            if let Some(obj) = v.as_object_mut() {
                obj.insert("connected".into(), json!(live.connected));
                obj.insert("setup_port".into(), json!(live.setup_port));
                obj.insert("live_state".into(), live.state);
                obj.insert("detection".into(), live.detection);
            }
            v
        })
        .collect();
    Ok(Json(json!({ "success": true, "stations": enriched })))
}

pub async fn claim_station(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(station_id): Path<String>,
    body: Option<Json<ClaimStationReq>>,
) -> Result<impl IntoResponse, ApiError> {
    let force = body.and_then(|b| b.0.force).unwrap_or(false);
    let station = st.db.claim_shared_station(
        &station_id,
        &auth.user.id,
        auth.user.role == Role::Admin,
        force,
    )?;
    Ok(Json(json!({ "success": true, "station": station })))
}

pub async fn release_station(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(station_id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let station = st
        .db
        .release_shared_station(&station_id, &auth.user.id, auth.user.role == Role::Admin)?;
    Ok(Json(json!({ "success": true, "station": station })))
}

pub async fn set_station_owner(
    State(st): State<AppState>,
    _admin: AdminUser,
    Path(station_id): Path<String>,
    Json(req): Json<SetStationOwnerReq>,
) -> Result<impl IntoResponse, ApiError> {
    if let Some(ref uid) = req.owner_user_id {
        if st.db.find_user_by_id(uid)?.is_none() {
            return Err(ApiError::bad_request("Target user does not exist"));
        }
    }
    let station = st
        .db
        .set_station_owner(&station_id, req.owner_user_id.as_deref())?;
    Ok(Json(json!({ "success": true, "station": station })))
}

pub async fn station_command(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(station_id): Path<String>,
    Json(req): Json<StationCommandReq>,
) -> Result<impl IntoResponse, ApiError> {
    let rec = st
        .db
        .get_station(&station_id)?
        .ok_or_else(|| ApiError::not_found("Station not found"))?;
    if !can_control_station(&rec, &auth.user.id, auth.user.role == Role::Admin) {
        return Err(ApiError::forbidden(
            "You do not have control of this station (claim it first if shared)",
        ));
    }
    let reply = st
        .station_hub
        .send_command(
            &station_id,
            &req.method,
            req.args,
            req.kwargs,
            Duration::from_secs(10),
        )
        .await
        .map_err(ApiError::bad_request)?;
    Ok(Json(json!({ "success": true, "reply": reply })))
}

pub async fn set_auto_capture(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(station_id): Path<String>,
    Json(req): Json<AutoCaptureReq>,
) -> Result<impl IntoResponse, ApiError> {
    let rec = st
        .db
        .get_station(&station_id)?
        .ok_or_else(|| ApiError::not_found("Station not found"))?;
    if !can_control_station(&rec, &auth.user.id, auth.user.role == Role::Admin) {
        return Err(ApiError::forbidden(
            "You do not have control of this station (claim it first if shared)",
        ));
    }
    st.station_hub
        .set_auto_capture(&station_id, req.enabled)
        .map_err(ApiError::bad_request)?;
    Ok(Json(json!({ "success": true, "auto_capture_enabled": req.enabled })))
}

/// Live MJPEG video stream (`/api/stations/{id}/video_feed`).
/// Keeps `last_watched` fresh while connected so `card-station` wakes from idle and returns to idle on close.
pub async fn video_feed(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(station_id): Path<String>,
) -> Result<Response, ApiError> {
    let rec = st
        .db
        .get_station(&station_id)?
        .ok_or_else(|| ApiError::not_found("Station not found"))?;
    if !can_view_station(&rec, &auth.user.id, auth.user.role == Role::Admin) {
        return Err(ApiError::forbidden("Station belongs to another user"));
    }
    let rx = st
        .station_hub
        .mark_preview_watched(&station_id)
        .ok_or_else(|| ApiError::not_found("Station is not connected"))?;

    let hub = st.station_hub.clone();
    let sid = station_id.clone();

    let stream = futures_util::stream::unfold(
        (rx, 0u64, hub, sid),
        |(mut rx, mut last_seq, hub, sid)| async move {
            loop {
                hub.touch_preview_watched(&sid);
                let maybe_frame = {
                    let cur = rx.borrow();
                    cur.as_ref().and_then(|(seq, jpg)| {
                        if *seq != last_seq {
                            Some((*seq, jpg.clone()))
                        } else {
                            None
                        }
                    })
                };
                if let Some((seq, jpg)) = maybe_frame {
                    last_seq = seq;
                    let mut chunk = Vec::with_capacity(jpg.len() + 64);
                    chunk.extend_from_slice(b"--frame\r\nContent-Type: image/jpeg\r\n\r\n");
                    chunk.extend_from_slice(&jpg);
                    chunk.extend_from_slice(b"\r\n");
                    return Some((Ok::<_, std::io::Error>(chunk), (rx, last_seq, hub, sid)));
                }
                match tokio::time::timeout(Duration::from_millis(500), rx.changed()).await {
                    Ok(Ok(())) => continue,
                    Ok(Err(_)) => return None, // station disconnected
                    Err(_) => continue,        // refresh watched timestamp while waiting
                }
            }
        },
    );

    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(
            header::CONTENT_TYPE,
            "multipart/x-mixed-replace; boundary=frame",
        )
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from_stream(stream))
        .unwrap())
}

/// Capture upload endpoint called by `card-station` (`POST /api/stations/{id}/captures`).
/// Authenticates `X-Station-Token`, routes strictly to the station's owner (personal) or
/// active claimer (shared), saves capture into that user's folder, runs in-process Rust OCR,
/// and emits live SSE events only to that user.
pub async fn upload_capture(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(station_id): Path<String>,
    mut multipart: Multipart,
) -> Result<impl IntoResponse, ApiError> {
    let raw_token = headers
        .get("X-Station-Token")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    let token_owner = st
        .db
        .resolve_station_token(&hash_token(raw_token))?
        .ok_or_else(|| ApiError::unauthorized("Invalid station token"))?;

    let mut image_bytes: Option<Vec<u8>> = None;
    let mut mode = "review".to_string();
    let mut capture_id = uuid::Uuid::new_v4().simple().to_string();
    let mut station_name = station_id.clone();

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(format!("malformed multipart: {e}")))?
    {
        let name = field.name().unwrap_or("").to_string();
        match name.as_str() {
            "image" => {
                let data = field
                    .bytes()
                    .await
                    .map_err(|e| ApiError::bad_request(format!("failed reading image: {e}")))?;
                image_bytes = Some(data.to_vec());
            }
            "mode" => {
                if let Ok(t) = field.text().await {
                    if !t.trim().is_empty() {
                        mode = t.trim().to_string();
                    }
                }
            }
            "capture_id" => {
                if let Ok(t) = field.text().await {
                    let clean: String = t
                        .trim()
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                        .take(48)
                        .collect();
                    if !clean.is_empty() {
                        capture_id = clean;
                    }
                }
            }
            "name" => {
                if let Ok(t) = field.text().await {
                    if !t.trim().is_empty() {
                        station_name = t.trim().to_string();
                    }
                }
            }
            _ => {}
        }
    }

    let bytes = image_bytes.ok_or_else(|| ApiError::bad_request("missing 'image' file field"))?;
    if bytes.is_empty() {
        return Err(ApiError::bad_request("empty image upload"));
    }

    let station = st
        .db
        .upsert_station(&station_id, &station_name, token_owner.as_deref())?;

    // Resolve target user: personal station -> owner; shared station -> active claimer
    let target_user_id = match station.owner_user_id.as_deref() {
        Some(owner) => owner.to_string(),
        None => station.active_user_id.clone().ok_or_else(|| {
            ApiError::conflict("Shared station is not claimed by any user; claim it before scanning")
        })?,
    };

    let user_store = st.user_store(&target_user_id).map_err(ApiError::internal)?;
    user_store
        .ensure_dirs()
        .map_err(|e| ApiError::internal(format!("failed preparing user dirs: {e}")))?;

    let filename = format!("{capture_id}.jpg");
    let dest = user_store.captures_dir().join(&filename);
    std::fs::write(&dest, &bytes)
        .map_err(|e| ApiError::internal(format!("failed saving capture: {e}")))?;

    // Run in-process Rust PP-OCRv6 identification off the async executor
    let ocr = st.ocr.clone();
    let cards_db = st.cards_db.clone();
    let bytes_for_ocr = bytes;
    let id_res = tokio::task::spawn_blocking(move || ocr.identify_jpeg(&bytes_for_ocr, &cards_db))
        .await
        .map_err(|e| ApiError::internal(format!("OCR worker panicked: {e}")))?;

    let mut added_item = None;
    let mut identify_json = Value::Null;
    let mut status_label = "received";

    match id_res {
        Ok(res) => {
            if mode == "auto" {
                if let Some(ref card) = res.matched {
                    let finish = res
                        .ocr
                        .as_ref()
                        .map(|o| if o.foil == "foil" { "foil" } else { "regular" })
                        .unwrap_or("regular")
                        .to_string();
                    let cdb = CollectionDb::open(&user_store.collection_db())?;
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
                        condition: Some("Near Mint".into()),
                        finish: Some(finish),
                        location: None,
                        tags: None,
                    };
                    if let Ok(item) = cdb.add_inventory(&input, &st.cards_db) {
                        added_item = Some(item);
                        status_label = "added";
                    }
                }
            }
            identify_json = serde_json::to_value(&res).unwrap_or(Value::Null);
        }
        Err(e) => {
            tracing::warn!("OCR failed for capture {capture_id}: {e}");
        }
    }

    st.event_hub.emit_to_user(
        &target_user_id,
        "card_captured",
        json!({
            "station": station_id,
            "capture_id": capture_id,
            "file": filename,
            "mode": mode,
            "status": status_label,
            "identify": identify_json,
            "added": added_item,
        }),
    );

    Ok((
        StatusCode::OK,
        Json(json!({
            "success": true,
            "status": status_label,
            "capture_id": capture_id,
            "file": filename,
            "identify": identify_json,
            "added": added_item,
        })),
    ))
}
