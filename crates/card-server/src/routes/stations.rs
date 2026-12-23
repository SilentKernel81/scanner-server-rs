use crate::auth::{
    extract_session_cookie, generate_token, hash_token, AdminUser, ApiError, AuthUser,
};
use crate::capture_answer;
use crate::collection_db::CollectionDb;
use crate::db::{CaptureRegistration, Role, StationCapture, StationRecord};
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

/// Who may rename or forget a station: an admin, or the owner of a personal one. A personal
/// station of someone else is "not found" (its existence is not theirs to learn).
fn manageable_station(st: &AppState, auth: &AuthUser, station_id: &str) -> Result<StationRecord, ApiError> {
    let is_admin = auth.user.role == Role::Admin;
    let rec = st
        .db
        .get_station(station_id)?
        .ok_or_else(|| ApiError::not_found("Station not found"))?;
    match rec.owner_user_id.as_deref() {
        _ if is_admin => Ok(rec),
        Some(owner) if owner == auth.user.id => Ok(rec),
        Some(_) => Err(ApiError::not_found("Station not found")),
        None => Err(ApiError::forbidden("Only an admin can rename or forget a shared station")),
    }
}

#[derive(Debug, Deserialize)]
pub struct RenameStationReq {
    pub name: String,
}

/// Rename a station (kept over the name the station itself sends; an empty name gives the
/// naming back to the station).
pub async fn rename_station(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(station_id): Path<String>,
    Json(req): Json<RenameStationReq>,
) -> Result<impl IntoResponse, ApiError> {
    manageable_station(&st, &auth, &station_id)?;
    // Empty: the station names itself again
    let name = req.name.trim();
    if name.chars().count() > 60 {
        return Err(ApiError::bad_request("A station's name is at most 60 characters"));
    }
    st.db.rename_station(&station_id, name)?;
    let rec = st.db.get_station(&station_id)?.ok_or_else(|| ApiError::not_found("Station not found"))?;
    Ok(Json(json!({ "success": true, "station": rec })))
}

/// Forget a station that is not connected (a connected one would only come back: turn it off,
/// or revoke its token, first). Its scanned cards stay in the trays and review queues.
pub async fn forget_station(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(station_id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    manageable_station(&st, &auth, &station_id)?;
    if st.station_hub.snapshot(&station_id).connected {
        return Err(ApiError::conflict(
            "This station is connected: turn it off (or revoke its token) first, then forget it",
        ));
    }
    st.db.forget_station(&station_id)?;
    Ok(Json(json!({ "success": true })))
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
                obj.insert("setup_host".into(), json!(live.setup_host));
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
/// Station settings that are switches.
const STATION_BOOL_SETTINGS: [&str; 2] = ["fast_scan_mode", "debug_trace_enabled"];
/// Station settings `station_set` keeps on the station's record, sent back to the station when it
/// connects (`station_hub` hello).
pub const PERSISTED_SET_KEYS: [&str; 5] = [
    "dropper",
    "auto_capture_delay",
    "required_stable_frames",
    "fast_scan_mode",
    "debug_trace_enabled",
];
/// The server's own settings of a station: how its captures are read (never sent to it).
const READING_SETTINGS: [&str; 2] = ["stop_at_card_back", "cards_same_way"];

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
    for key in STATION_BOOL_SETTINGS.iter().chain(READING_SETTINGS.iter()) {
        if let Some(val) = updates.get(*key) {
            if !val.is_boolean() {
                return Err(ApiError::bad_request(format!("{key} must be true or false")));
            }
        }
    }
    // Persisted on the station record: the station gets its own back when it reconnects
    // (station_hub's hello), and the reading settings are the server's (station_read_options)
    for key in PERSISTED_SET_KEYS.iter().chain(READING_SETTINGS.iter()) {
        if let Some(val) = updates.get(*key) {
            let _ = st.db.update_station_setting(&station_id, key, val);
        }
    }
    // The reading settings stay here; the rest goes to the station (which may be offline: they
    // are kept and sent when it connects)
    let mut to_station = updates;
    for key in READING_SETTINGS {
        to_station.remove(key);
    }
    if !to_station.is_empty() {
        match st.station_hub.send_set(&station_id, to_station) {
            Ok(()) => {}
            Err(e) if e == "Station is not connected" => {
                return Ok(Json(json!({ "success": true, "station_offline": true })));
            }
            Err(e) => return Err(ApiError::bad_request(e)),
        }
    }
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
                    Ok(Err(_)) => {
                        // The station went away (restarted, its camera changed): the picture
                        // carries on with its frames once it is back, rather than ending - a
                        // page's picture does not notice its stream ended and stayed on its
                        // last frame. Ended after 30 minutes without the station.
                        let mut back = None;
                        for _ in 0..1800 {
                            tokio::time::sleep(Duration::from_secs(1)).await;
                            if let Some(new_rx) = hub.mark_preview_watched(&sid) {
                                back = Some(new_rx);
                                break;
                            }
                        }
                        rx = back?;
                        last_seq = 0;
                        continue;
                    }
                    Err(_) => continue, // refresh watched timestamp while waiting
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

/// The station token a request carries: `Ok(owner)` (`None` for a shared, admin-issued token),
/// or 401.
fn station_token_owner(st: &AppState, headers: &HeaderMap) -> Result<Option<String>, ApiError> {
    let raw_token = headers
        .get("X-Station-Token")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    st.db
        .resolve_station_token(&hash_token(raw_token))?
        .ok_or_else(|| ApiError::unauthorized("Invalid station token"))
}

/// Whether a token may act for a station: a shared (admin-issued) token for any station, a
/// personal token only for its own owner's stations. Without this, one user's token could send
/// cards into - or remove cards from - another user's workspace through their station.
pub(crate) fn token_entitled(token_owner: &Option<String>, station: &StationRecord) -> bool {
    match token_owner {
        None => true,
        Some(user) => station.owner_user_id.as_deref() == Some(user.as_str()),
    }
}

/// The station, if this token may act for it: 404 when unknown, 403 when it isn't the token's.
fn entitled_station(
    st: &AppState,
    headers: &HeaderMap,
    station_id: &str,
) -> Result<StationRecord, ApiError> {
    let owner = station_token_owner(st, headers)?;
    let station = st
        .db
        .get_station(station_id)?
        .ok_or_else(|| ApiError::not_found("No such station"))?;
    if !token_entitled(&owner, &station) {
        return Err(ApiError::forbidden("This station token is not for this station"));
    }
    Ok(station)
}

/// Token-authenticated station status probe (`GET /api/stations/{id}/status`).
/// Used by Android's "Test connection" and station setup to verify the server address,
/// `X-Station-Token`, station entitlement, and (for shared stations) whether it is claimed.
pub async fn station_status(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(station_id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let token_owner = station_token_owner(&st, &headers)?;
    let existing = st.db.get_station(&station_id)?;
    if let Some(ref rec) = existing {
        if !token_entitled(&token_owner, rec) {
            return Err(ApiError::forbidden("This station token is not for this station"));
        }
    }
    let user_name = |uid: &str| -> Option<String> {
        st.db
            .find_user_by_id(uid)
            .ok()
            .flatten()
            .map(|u| if u.display_name.trim().is_empty() { u.username } else { u.display_name })
    };
    let (token_kind, owner_name, claimed, claimed_by, ready) = match token_owner.as_deref() {
        Some(uid) => {
            let name = user_name(uid);
            ("personal", name.clone(), true, name, true)
        }
        None => {
            let claimer_id = existing.as_ref().and_then(|s| s.active_user_id.as_deref());
            let claimer_name = claimer_id.and_then(user_name);
            let is_claimed = claimer_id.is_some();
            ("shared", None, is_claimed, claimer_name, is_claimed)
        }
    };
    Ok(Json(json!({
        "success": true,
        "server": "card-server-rs",
        "station_id": station_id,
        "station_known": existing.is_some(),
        "station_name": existing.as_ref().map(|s| s.name.as_str()),
        "token_kind": token_kind,
        "owner": owner_name,
        "claimed": claimed,
        "claimed_by": claimed_by,
        "ready": ready,
    })))
}

/// The answer for a capture on record, with its HTTP status: 202 while it is being read.
fn capture_response(rec: &StationCapture) -> (StatusCode, Json<Value>) {
    if rec.state == "pending" {
        return (StatusCode::ACCEPTED, Json(capture_answer::pending(rec.number)));
    }
    let answer = rec
        .outcome_json
        .as_deref()
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .unwrap_or_else(|| capture_answer::error(rec.number, &rec.sync_key, "No answer was kept for this capture"));
    (StatusCode::OK, Json(answer))
}

/// The longest an upload waits for its answer (`wait` field, seconds).
const MAX_CAPTURE_WAIT_SECS: f64 = 120.0;
/// When an upload names no `wait`.
const DEFAULT_CAPTURE_WAIT_SECS: f64 = 30.0;

/// A card captured by a station (`card-station`, the Android app). Multipart form:
/// `image` (required), `foil_image`, `frame` + `frame_meta`, `name`, `mode`,
/// `capture_id` (the station's own id: sent again, it is the same capture, not a new one),
/// `wait` (seconds to wait for the answer, default 30, at most 120; 0 answers at once),
/// `captured_at_ms` (when the station took the picture, epoch ms: the double-scan guard measures
/// between these; without it, when the upload arrived).
///
/// Every capture goes on record first (`station_captures`: a number at this station that never
/// repeats, and a `sync_key`), then into the durable queue; the answer is what is known after
/// `wait`: settled (200: `added` / `review` / `card_back`), or `pending` (202, ask again with
/// `GET .../captures/{number}`). A repeat of a capture gets that capture's answer and is not
/// read or added again; a repeat of one whose reading failed is read again.
pub async fn upload_capture(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(station_id): Path<String>,
    mut multipart: Multipart,
) -> Result<impl IntoResponse, ApiError> {
    let token_owner = station_token_owner(&st, &headers)?;

    let mut image_bytes: Option<Vec<u8>> = None;
    let mut foil_bytes: Option<Vec<u8>> = None;
    let mut frame_bytes: Option<Vec<u8>> = None;
    let mut frame_meta: Option<String> = None;
    let mut wait_secs = DEFAULT_CAPTURE_WAIT_SECS;
    let mut mode = "review".to_string();
    let mut capture_id = uuid::Uuid::new_v4().simple().to_string();
    let mut station_name = station_id.clone();
    // When the station took the picture (epoch ms), if it says: the double-scan guard measures
    // between these. Otherwise when the upload arrived.
    let mut captured_at_ms: Option<i64> = None;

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
                    wait_secs = match v.as_str() {
                        "false" | "no" => 0.0,
                        "true" | "yes" => DEFAULT_CAPTURE_WAIT_SECS,
                        other => other
                            .parse::<f64>()
                            .ok()
                            .filter(|w| w.is_finite())
                            .unwrap_or(DEFAULT_CAPTURE_WAIT_SECS),
                    }
                    .clamp(0.0, MAX_CAPTURE_WAIT_SECS);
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
                        .take(64)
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
            "captured_at_ms" => {
                if let Ok(t) = field.text().await {
                    captured_at_ms = t.trim().parse::<i64>().ok().filter(|ms| *ms > 0);
                }
            }
            _ => {}
        }
    }

    let bytes = image_bytes.ok_or_else(|| ApiError::bad_request("missing 'image' file field"))?;
    if bytes.is_empty() {
        return Err(ApiError::bad_request("empty image upload"));
    }

    if let Some(existing) = st.db.get_station(&station_id)? {
        if !token_entitled(&token_owner, &existing) {
            return Err(ApiError::forbidden("This station token is not for this station"));
        }
    }
    let station = st
        .db
        .upsert_station(&station_id, &station_name, token_owner.as_deref())?;

    // A capture on record is answered before anything else - also once a shared station has
    // been released - unless it was never queued (or its job was lost): then it is read now.
    // A repeat of a capture whose reading failed is read again too (register_capture).
    let known = st.db.find_station_capture(&station_id, &capture_id)?;
    if let Some(rec) = &known {
        let unread = rec.state == "pending" && !st.db.has_queued_capture(&station_id, &capture_id)?;
        if rec.state == "settled" || (rec.state == "pending" && !unread) {
            tracing::info!(
                "Station {station_id} sent capture {capture_id} again: answered as capture {}",
                rec.number
            );
            return Ok(capture_response(rec));
        }
    }

    let record = match known.filter(|r| r.state == "pending") {
        // On record but in no queue (stopped between the two, or its job was dropped)
        Some(rec) => {
            tracing::warn!(
                "Station {station_id} capture {capture_id} was on record but not queued: reading it now"
            );
            rec
        }
        None => {
            // Resolve target user: personal station -> owner; shared station -> active claimer
            let target_user_id = match station.owner_user_id.as_deref() {
                Some(owner) => owner.to_string(),
                None => station.active_user_id.clone().ok_or_else(|| {
                    ApiError::conflict(
                        "Shared station is not claimed by any user; claim it before scanning",
                    )
                })?,
            };
            // On record before anything is saved or read: a repeat is answered, not read again
            let sync_key = uuid::Uuid::new_v4().simple().to_string();
            match st
                .db
                .register_capture(&station_id, &capture_id, &target_user_id, &sync_key)?
            {
                CaptureRegistration::Known(rec) => {
                    // Sent twice at once: the other request is reading it
                    return Ok(capture_response(&rec));
                }
                CaptureRegistration::New(rec) | CaptureRegistration::Retried(rec) => rec,
            }
        }
    };
    // A capture read again goes to the workspace it was first sent to
    let target_user_id = record.user_id.clone();
    // From here on, a failure is put on record, so the station's next try is read again
    let fail = |e: ApiError| -> ApiError {
        let _ = st.db.settle_capture(
            &station_id,
            &capture_id,
            "error",
            &capture_answer::error(record.number, &record.sync_key, &e.message),
        );
        e
    };

    let user_store = st
        .user_store(&target_user_id)
        .map_err(ApiError::internal)
        .map_err(fail)?;
    user_store
        .ensure_dirs()
        .map_err(|e| fail(ApiError::internal(format!("failed preparing user dirs: {e}"))))?;

    // The files and the queue entry are written under the maintenance gate, which is let go
    // before the wait for the answer below (a backup or a restore waits for it)
    let writing = crate::maintenance::writing(&st).await;

    // Persist optional full-camera diagnostic frame if station sent one
    if let Some(ref fb) = frame_bytes {
        let frames_dir = user_store.captures_dir().join("frames");
        let _ = std::fs::create_dir_all(&frames_dir);
        let _ = std::fs::write(frames_dir.join(format!("{capture_id}_frame.jpg")), fb);
        if let Some(ref fm) = frame_meta {
            let _ = std::fs::write(frames_dir.join(format!("{capture_id}_frame.json")), fm);
        }
    }

    let queued = (|| -> Result<(), ApiError> {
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
        st.db.enqueue_pending_capture(
            &target_user_id,
            &station_id,
            &capture_id,
            &filename,
            &foil_file,
            &mode,
            captured_at_ms.unwrap_or_else(crate::db::now_unix_ms),
        )?;
        Ok(())
    })();
    drop(writing);
    if let Err(e) = queued {
        return Err(fail(e));
    }
    st.pending_notify.notify_one();
    // The page shows the capture at once, "reading", until its card_captured comes
    st.event_hub.emit_to_user(
        &target_user_id,
        "capture_received",
        json!({ "station": station_id, "capture_id": capture_id, "file": format!("{capture_id}.jpg") }),
    );

    // Wait as long as the station asked for the answer (the queue reads it either way)
    let deadline = tokio::time::Instant::now() + Duration::from_secs_f64(wait_secs);
    loop {
        if let Some(rec) = st.db.get_station_capture(&station_id, record.number)? {
            if rec.state != "pending" || tokio::time::Instant::now() >= deadline {
                return Ok(capture_response(&rec));
            }
        } else {
            return Ok((StatusCode::ACCEPTED, Json(capture_answer::pending(record.number))));
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

/// What became of a station's capture: its answer once read (200), `pending` while it is being
/// read (202), 404 when this server has no record of it (never sent, or forgotten after 30 days).
pub async fn probe_capture(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path((station_id, number)): Path<(String, i64)>,
) -> Result<impl IntoResponse, ApiError> {
    entitled_station(&st, &headers, &station_id)?;
    let rec = st
        .db
        .get_station_capture(&station_id, number)?
        .ok_or_else(|| ApiError::not_found("No such capture (answers are kept for 30 days)"))?;
    Ok(capture_response(&rec))
}

#[derive(Debug, Deserialize)]
pub struct SyncQuery {
    pub sync_key: Option<String>,
}

/// Where a capture's copy is now, for a phone's list of the cards it scanned
/// (GET; DELETE also removes it). `{"success": true, "state": ...}`:
/// - `pending`: still being read (DELETE removes nothing yet: ask again)
/// - `scanned`: in the scanned cards (staged)
/// - `review`: waiting in the review queue
/// - `resolved`: in neither: moved into the collection, added straight to it, skipped,
///   removed or cleared here
/// - `removed`: DELETE took it out of the scanned cards or the review queue just now
///
/// The state is the one of this moment: a card approved from review is `scanned`, and
/// `resolved` once it is in the collection. DELETE removes this capture's copy and no other,
/// and **never anything in the collection**. Refused rather than answered `resolved`: a capture
/// with no record (404) or one whose reading failed (409); with `?sync_key=` a number that now
/// names another capture is refused too (409).
pub async fn sync_capture(
    State(st): State<AppState>,
    headers: HeaderMap,
    method: axum::http::Method,
    Path((station_id, number)): Path<(String, i64)>,
    axum::extract::Query(q): axum::extract::Query<SyncQuery>,
) -> Result<impl IntoResponse, ApiError> {
    entitled_station(&st, &headers, &station_id)?;
    let remove = method == axum::http::Method::DELETE;
    let rec = st
        .db
        .get_station_capture(&station_id, number)?
        .ok_or_else(|| ApiError::not_found("No such capture (answers are kept for 30 days)"))?;
    if let Some(key) = q.sync_key.as_deref().filter(|k| !k.is_empty()) {
        if key != rec.sync_key {
            return Err(ApiError::conflict("That capture number now names another capture"));
        }
    }
    match rec.state.as_str() {
        "pending" => return Ok(Json(json!({ "success": true, "state": "pending" }))),
        "error" => {
            return Err(ApiError::conflict(
                "This capture's reading failed: it cannot be followed (send it again)",
            ))
        }
        _ => {}
    }
    let user_store = st.user_store(&rec.user_id).map_err(ApiError::internal)?;
    let cdb = CollectionDb::open(&user_store.collection_db())?;
    let (tray_id, review_id) = cdb.capture_rows(&station_id, &rec.capture_id)?;
    if let Some(rid) = review_id {
        if !remove {
            return Ok(Json(json!({ "success": true, "state": "review" })));
        }
        let rev = cdb.discard_review_item(rid)?;
        st.station_hub.send_review_done(&rev.station_id, &rev.capture_id);
        st.event_hub.emit_to_user(&rec.user_id, "review_changed", json!({ "removed": rid }));
        return Ok(Json(json!({ "success": true, "state": "removed" })));
    }
    if let Some(tid) = tray_id {
        let staged = cdb
            .get_tray_item(tid, &st.cards_db)?
            .filter(|t| t.committed_inventory_id.is_none());
        if staged.is_some() {
            if !remove {
                return Ok(Json(json!({ "success": true, "state": "scanned" })));
            }
            // Only the staged row: undo_inventory=false never touches the collection
            cdb.remove_tray_item(tid, false)?;
            st.event_hub.emit_to_user(&rec.user_id, "tray_changed", json!({ "removed": tid }));
            return Ok(Json(json!({ "success": true, "state": "removed" })));
        }
    }
    Ok(Json(json!({ "success": true, "state": "resolved" })))
}

/// A station takes back its last card (the newest one it staged, or added straight to the
/// collection when staging is off - as the app's own Undo does). `{"success", "name", "message"}`.
pub async fn undo_station_capture(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(station_id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let station = entitled_station(&st, &headers, &station_id)?;
    // The workspace its cards go to now: its owner, or whoever has claimed it
    let Some(user_id) = station.owner_user_id.clone().or(station.active_user_id.clone()) else {
        return Ok(Json(json!({ "success": false, "name": null, "message": "Nothing to undo" })));
    };
    let user_store = st.user_store(&user_id).map_err(ApiError::internal)?;
    let cdb = CollectionDb::open(&user_store.collection_db())?;
    match cdb.undo_last_scan_for_station(&station_id)? {
        Some(item) => {
            st.event_hub.emit_to_user(&user_id, "tray_changed", json!({ "removed": item.id }));
            Ok(Json(json!({ "success": true, "name": item.card_name, "message": null })))
        }
        None => Ok(Json(json!({ "success": false, "name": null, "message": "Nothing to undo" }))),
    }
}

