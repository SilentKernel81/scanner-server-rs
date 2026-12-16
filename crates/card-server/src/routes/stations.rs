use crate::auth::{generate_token, hash_token, AdminUser, ApiError, AuthUser};
use crate::db::Role;
use crate::state::AppState;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;
use serde_json::json;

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

    // Plaintext token is returned ONCE here; only its SHA-256 hash is stored in server.db.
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
    Ok(Json(json!({ "success": true, "stations": stations })))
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
