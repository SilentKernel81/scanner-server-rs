use crate::auth::{hash_password, validate_username, AdminUser, ApiError};
use crate::db::Role;
use crate::state::AppState;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;
use serde_json::json;

#[derive(Debug, Deserialize)]
pub struct CreateUserReq {
    pub username: String,
    pub display_name: Option<String>,
    pub password: String,
    pub role: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateUserReq {
    pub display_name: Option<String>,
    pub role: Option<String>,
    pub disabled: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct ResetPasswordReq {
    pub new_password: String,
}

pub async fn list_users(
    State(st): State<AppState>,
    _admin: AdminUser,
) -> Result<impl IntoResponse, ApiError> {
    let users = st.db.list_users()?;
    Ok(Json(json!({ "success": true, "users": users })))
}

pub async fn create_user(
    State(st): State<AppState>,
    _admin: AdminUser,
    Json(req): Json<CreateUserReq>,
) -> Result<impl IntoResponse, ApiError> {
    let username = validate_username(&req.username).map_err(ApiError::bad_request)?;
    let display_name = req
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&username)
        .to_string();
    let role = match req.role.as_deref() {
        Some(r) => Role::parse(r)?,
        None => Role::Member,
    };
    let pw_hash = hash_password(&req.password).map_err(ApiError::bad_request)?;
    let user = st.db.create_user(&username, &display_name, &pw_hash, role)?;
    let store = st.user_store(&user.id).map_err(ApiError::internal)?;
    store
        .ensure_dirs()
        .map_err(|e| ApiError::internal(format!("failed to create user dirs: {e}")))?;

    Ok((
        StatusCode::CREATED,
        Json(json!({ "success": true, "user": user })),
    ))
}

pub async fn update_user(
    State(st): State<AppState>,
    _admin: AdminUser,
    Path(user_id): Path<String>,
    Json(req): Json<UpdateUserReq>,
) -> Result<impl IntoResponse, ApiError> {
    let display_name = req
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let role = match req.role.as_deref() {
        Some(r) => Some(Role::parse(r)?),
        None => None,
    };
    let user = st
        .db
        .update_user(&user_id, display_name, role, req.disabled)?;
    Ok(Json(json!({ "success": true, "user": user })))
}

pub async fn reset_password(
    State(st): State<AppState>,
    _admin: AdminUser,
    Path(user_id): Path<String>,
    Json(req): Json<ResetPasswordReq>,
) -> Result<impl IntoResponse, ApiError> {
    let pw_hash = hash_password(&req.new_password).map_err(ApiError::bad_request)?;
    st.db.set_user_password(&user_id, &pw_hash, true)?;
    Ok(Json(json!({ "success": true })))
}

pub async fn delete_user(
    State(st): State<AppState>,
    admin: AdminUser,
    Path(user_id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    if admin.user.id == user_id {
        return Err(ApiError::conflict("Cannot delete your own admin account"));
    }
    st.db.delete_user(&user_id)?;
    Ok(Json(json!({ "success": true })))
}
