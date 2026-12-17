use crate::auth::{
    clear_session_cookie_header, extract_bearer_token, extract_session_cookie, generate_token,
    hash_password, hash_token, session_cookie_header, validate_username, verify_password, ApiError,
    AuthUser, SESSION_TTL_SECS,
};
use crate::state::AppState;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;
use serde_json::json;

#[derive(Debug, Deserialize)]
pub struct BootstrapReq {
    pub username: String,
    pub display_name: Option<String>,
    pub password: String,
}

#[derive(Debug, Deserialize)]
pub struct LoginReq {
    pub username: String,
    pub password: String,
}

#[derive(Debug, Deserialize)]
pub struct ChangePasswordReq {
    pub current_password: String,
    pub new_password: String,
}

pub async fn status(
    State(st): State<AppState>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let count = st.db.user_count()?;
    let (user, via_api_token, api_allow_writes) = if let Some(raw) = extract_session_cookie(&headers) {
        (st.db.validate_session(&hash_token(&raw))?, false, true)
    } else if let Some(raw) = extract_bearer_token(&headers) {
        match st.db.resolve_api_token(&hash_token(&raw))? {
            Some((u, w)) => (Some(u), true, w),
            None => (None, false, false),
        }
    } else {
        (None, false, false)
    };
    Ok(Json(json!({
        "needs_bootstrap": count == 0,
        "authenticated": user.is_some(),
        "user": user,
        "via_api_token": via_api_token,
        "api_allow_writes": api_allow_writes,
    })))
}

pub async fn bootstrap(
    State(st): State<AppState>,
    Json(req): Json<BootstrapReq>,
) -> Result<impl IntoResponse, ApiError> {
    let username = validate_username(&req.username).map_err(ApiError::bad_request)?;
    let display_name = req
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&username)
        .to_string();
    let pw_hash = hash_password(&req.password).map_err(ApiError::bad_request)?;

    let user = st
        .db
        .bootstrap_first_admin(&username, &display_name, &pw_hash)?;
    let store = st.user_store(&user.id).map_err(ApiError::internal)?;
    let adopted = store
        .adopt_legacy_data(&st.data_dir)
        .map_err(|e| ApiError::internal(format!("failed to initialize user folder: {e}")))?;

    let raw_token = generate_token();
    st.db
        .create_session(&hash_token(&raw_token), &user.id, SESSION_TTL_SECS)?;
    let mut headers = HeaderMap::new();
    headers.insert(
        header::SET_COOKIE,
        session_cookie_header(&raw_token, SESSION_TTL_SECS)
            .parse()
            .unwrap(),
    );

    tracing::info!(
        "Bootstrapped initial admin '{}' (adopted {} legacy items)",
        user.username,
        adopted.len()
    );
    Ok((
        StatusCode::CREATED,
        headers,
        Json(json!({
            "success": true,
            "user": user,
            "adopted_legacy_items": adopted,
        })),
    ))
}

pub async fn login(
    State(st): State<AppState>,
    Json(req): Json<LoginReq>,
) -> Result<impl IntoResponse, ApiError> {
    let username = req.username.trim();
    if username.is_empty() || req.password.is_empty() {
        return Err(ApiError::bad_request("Username and password are required"));
    }
    if let Some(wait) = st.throttle.check_blocked(username) {
        return Err(ApiError::too_many_requests(format!(
            "Too many failed attempts; try again in {wait}s"
        )));
    }

    let found = st.db.find_user_by_username(username)?;
    let valid = found
        .as_ref()
        .is_some_and(|u| !u.user.disabled && verify_password(&req.password, &u.password_hash));

    if !valid {
        st.throttle.record_failure(username);
        return Err(ApiError::unauthorized("Invalid username or password"));
    }
    st.throttle.clear(username);

    let user = found.unwrap().user;
    let store = st.user_store(&user.id).map_err(ApiError::internal)?;
    let _ = store.ensure_dirs();

    let raw_token = generate_token();
    st.db
        .create_session(&hash_token(&raw_token), &user.id, SESSION_TTL_SECS)?;
    let mut headers = HeaderMap::new();
    headers.insert(
        header::SET_COOKIE,
        session_cookie_header(&raw_token, SESSION_TTL_SECS)
            .parse()
            .unwrap(),
    );
    Ok((
        StatusCode::OK,
        headers,
        Json(json!({
            "success": true,
            "user": user,
        })),
    ))
}

pub async fn logout(
    State(st): State<AppState>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    if let Some(raw) = extract_session_cookie(&headers) {
        let _ = st.db.delete_session(&hash_token(&raw));
    }
    let mut out_headers = HeaderMap::new();
    out_headers.insert(
        header::SET_COOKIE,
        clear_session_cookie_header().parse().unwrap(),
    );
    Ok((StatusCode::OK, out_headers, Json(json!({ "success": true }))))
}

pub async fn change_password(
    State(st): State<AppState>,
    auth: AuthUser,
    Json(req): Json<ChangePasswordReq>,
) -> Result<impl IntoResponse, ApiError> {
    if auth.via_api_token {
        return Err(ApiError::forbidden("Password changes require a browser session"));
    }
    let cur = st
        .db
        .find_user_by_username(&auth.user.username)?
        .ok_or_else(|| ApiError::unauthorized("User not found"))?;
    if !verify_password(&req.current_password, &cur.password_hash) {
        return Err(ApiError::unauthorized("Current password is incorrect"));
    }
    let new_hash = hash_password(&req.new_password).map_err(ApiError::bad_request)?;
    st.db.set_user_password(&auth.user.id, &new_hash, true)?;

    // Issue a fresh session for this caller so changing password keeps them signed in
    let raw_token = generate_token();
    st.db
        .create_session(&hash_token(&raw_token), &auth.user.id, SESSION_TTL_SECS)?;
    let mut headers = HeaderMap::new();
    headers.insert(
        header::SET_COOKIE,
        session_cookie_header(&raw_token, SESSION_TTL_SECS)
            .parse()
            .unwrap(),
    );
    let _ = auth.token_hash;
    Ok((StatusCode::OK, headers, Json(json!({ "success": true }))))
}

// ---- Per-User API Tokens (MCP / scripts) ----

#[derive(Debug, Deserialize)]
pub struct CreateApiTokenReq {
    pub label: Option<String>,
    #[serde(default)]
    pub allow_writes: bool,
}

pub async fn list_api_tokens(
    State(st): State<AppState>,
    auth: AuthUser,
) -> Result<impl IntoResponse, ApiError> {
    if auth.via_api_token {
        return Err(ApiError::forbidden("Token management requires a browser session"));
    }
    let tokens = st.db.list_api_tokens(&auth.user.id)?;
    Ok(Json(json!({ "success": true, "tokens": tokens })))
}

pub async fn create_api_token(
    State(st): State<AppState>,
    auth: AuthUser,
    Json(req): Json<CreateApiTokenReq>,
) -> Result<impl IntoResponse, ApiError> {
    if auth.via_api_token {
        return Err(ApiError::forbidden("Token management requires a browser session"));
    }
    let label = req
        .label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("MCP Assistant");
    let raw_token = format!("csapi_{}", generate_token());
    let info = st
        .db
        .create_api_token(&hash_token(&raw_token), &auth.user.id, label, req.allow_writes)?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "success": true,
            "token": raw_token,
            "info": info,
        })),
    ))
}

pub async fn revoke_api_token(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    if auth.via_api_token {
        return Err(ApiError::forbidden("Token management requires a browser session"));
    }
    st.db.revoke_api_token(&id, &auth.user.id)?;
    Ok(Json(json!({ "success": true })))
}
