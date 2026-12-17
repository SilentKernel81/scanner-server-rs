use crate::auth::{
    extract_session_cookie, generate_token, hash_token, AdminUser, ApiError, AuthUser,
};
use crate::db::{Role, StationRecord};
use crate::routes::scan::process_capture_for_user;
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
    /// Optional user-chosen token secret (6..=128 chars). When omitted/empty, a secure random token is generated.
    pub custom_token: Option<String>,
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
    let raw_token = match req.custom_token.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(custom) => {
            if custom.len() < 6 || custom.len() > 128 {
                return Err(ApiError::bad_request(
                    "Custom token must be between 6 and 128 characters",
                ));
            }
            custom.to_string()
        }
        None => generate_token(),
    };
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
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let authed = extract_session_cookie(&headers)
        .and_then(|raw| st.db.validate_session(&hash_token(&raw)).ok().flatten());
    let Some(user) = authed else {
        // Unauthenticated probe (used by `card-station` setup page to verify server & token requirement).
        // Never leaks any user or station information.
        return Ok(Json(json!({
            "success": true,
            "token_required": true,
            "stations": [],
        })));
    };
    let stations = st
        .db
        .list_visible_stations(&user.id, user.role == Role::Admin)?;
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
    Ok(Json(json!({
        "success": true,
        "token_required": true,
        "stations": enriched,
    })))
}

/// Token probe endpoint called by `card-station` setup page (`GET /api/stations/{id}/captures/{number}`).
/// Returns `401` if `X-Station-Token` is missing/invalid, or `404` when the token is valid.
pub async fn probe_capture(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path((_station_id, _number)): Path<(String, String)>,
) -> Result<impl IntoResponse, ApiError> {
    let raw_token = headers
        .get("X-Station-Token")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    if st.db.resolve_station_token(&hash_token(raw_token))?.is_none() {
        return Err(ApiError::unauthorized("Invalid station token"));
    }
    Err::<StatusCode, ApiError>(ApiError::not_found("Capture not found"))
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

/// Push `set` updates (dropper config, auto_capture_delay, required_stable_frames, etc.) to a station.
pub async fn station_set(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(station_id): Path<String>,
    Json(updates): Json<serde_json::Map<String, Value>>,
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
    // Persist dropper / timing settings on the station record so reconnects restore them
    for key in ["dropper", "auto_capture_delay", "required_stable_frames"] {
        if let Some(val) = updates.get(key) {
            let _ = st.db.update_station_setting(&station_id, key, val);
        }
    }
    st.station_hub
        .send_set(&station_id, updates)
        .map_err(ApiError::bad_request)?;
    Ok(Json(json!({ "success": true })))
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
    let mut foil_bytes: Option<Vec<u8>> = None;
    let mut frame_bytes: Option<Vec<u8>> = None;
    let mut frame_meta: Option<String> = None;
    let mut wait_for_result = true;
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
            "foil_image" => {
                if let Ok(data) = field.bytes().await {
                    if !data.is_empty() {
                        foil_bytes = Some(data.to_vec());
                    }
                }
            }
            "frame" => {
                if let Ok(data) = field.bytes().await {
                    if !data.is_empty() {
                        frame_bytes = Some(data.to_vec());
                    }
                }
            }
            "frame_meta" => {
                if let Ok(t) = field.text().await {
                    if !t.trim().is_empty() {
                        frame_meta = Some(t);
                    }
                }
            }
            "wait" => {
                if let Ok(t) = field.text().await {
                    let v = t.trim().to_ascii_lowercase();
                    if matches!(v.as_str(), "0" | "false" | "no") {
                        wait_for_result = false;
                    }
                }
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

    // Persist optional full-camera diagnostic frame if station sent one
    if let Some(ref fb) = frame_bytes {
        let frames_dir = user_store.captures_dir().join("frames");
        let _ = std::fs::create_dir_all(&frames_dir);
        let _ = std::fs::write(frames_dir.join(format!("{capture_id}_frame.jpg")), fb);
        if let Some(ref fm) = frame_meta {
            let _ = std::fs::write(frames_dir.join(format!("{capture_id}_frame.json")), fm);
        }
    }

    if !wait_for_result {
        let filename = format!("{capture_id}.jpg");
        std::fs::write(user_store.captures_dir().join(&filename), &bytes)
            .map_err(|e| ApiError::internal(format!("failed saving capture: {e}")))?;
        let foil_file = if let Some(ref fb) = foil_bytes {
            let fnm = format!("{capture_id}_foil.jpg");
            let _ = std::fs::write(user_store.captures_dir().join(&fnm), fb);
            fnm
        } else {
            String::new()
        };
        let pending_id = st.db.enqueue_pending_capture(
            &target_user_id,
            &station_id,
            &capture_id,
            &filename,
            &foil_file,
            &mode,
        )?;
        st.pending_notify.notify_one();
        return Ok((
            StatusCode::ACCEPTED,
            Json(json!({
                "success": true,
                "capture": pending_id,
                "status": "queued",
                "capture_id": capture_id,
                "file": filename,
            })),
        ));
    }

    let out = process_capture_for_user(
        &st,
        &target_user_id,
        &user_store,
        &station_id,
        capture_id,
        &mode,
        bytes,
        foil_bytes,
    )
    .await?;

    let capture_num = out
        .tray_item
        .as_ref()
        .map(|t| t.id)
        .or_else(|| out.review_item.as_ref().map(|r| r.id))
        .unwrap_or(1);

    Ok((
        StatusCode::OK,
        Json(json!({
            "success": true,
            "capture": capture_num,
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
