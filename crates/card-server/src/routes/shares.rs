use crate::auth::{generate_token, ApiError, AuthUser, ShareAccess};
use crate::db::{now_unix, Role, ShareScope};
use crate::state::AppState;
use crate::web::auth_pages;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse};
use axum::Json;
use serde::Deserialize;
use serde_json::json;

#[derive(Debug, Deserialize)]
pub struct CreateShareReq {
    pub label: Option<String>,
    pub scope: Option<String>,
    pub show_prices: Option<bool>,
    pub show_locations: Option<bool>,
    /// Optional lifetime in days (omit or 0 for non-expiring).
    pub expires_in_days: Option<u64>,
}

pub async fn list_shares(
    State(st): State<AppState>,
    auth: AuthUser,
) -> Result<impl IntoResponse, ApiError> {
    let shares = st.db.list_share_links(&auth.user.id)?;
    Ok(Json(json!({ "success": true, "shares": shares })))
}

pub async fn create_share(
    State(st): State<AppState>,
    auth: AuthUser,
    Json(req): Json<CreateShareReq>,
) -> Result<impl IntoResponse, ApiError> {
    let label = req.label.as_deref().unwrap_or("").trim();
    if label.len() > 80 {
        return Err(ApiError::bad_request("Label must be 80 characters or fewer"));
    }
    let scope = match req.scope.as_deref() {
        Some(s) => ShareScope::parse(s)?,
        None => ShareScope::CollectionAndDecks,
    };
    let show_prices = req.show_prices.unwrap_or(true);
    let show_locations = req.show_locations.unwrap_or(false);
    let expires_at = req
        .expires_in_days
        .filter(|&d| d > 0)
        .map(|d| now_unix() + (d.min(3650) as i64) * 86_400);

    let token = generate_token();
    let link = st.db.create_share_link(
        &token,
        &auth.user.id,
        label,
        scope,
        show_prices,
        show_locations,
        expires_at,
    )?;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "success": true,
            "share": link,
            "path": format!("/share/{token}"),
        })),
    ))
}

pub async fn revoke_share(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(token): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    st.db
        .revoke_share_link(&token, &auth.user.id, auth.user.role == Role::Admin)?;
    Ok(Json(json!({ "success": true })))
}

/// Public read-only HTML shell for a shared collection/decks link.
pub async fn share_page(share: ShareAccess) -> impl IntoResponse {
    Html(auth_pages::render_share_page(&share.owner.display_name, &share.share))
}

/// Public read-only metadata endpoint for a share token (never leaks user_id or username).
pub async fn share_info(share: ShareAccess) -> impl IntoResponse {
    Json(json!({
        "success": true,
        "read_only": true,
        "owner": share.owner.display_name,
        "label": share.share.label,
        "scope": share.share.scope,
        "allows_collection": share.share.scope.allows_collection(),
        "allows_decks": share.share.scope.allows_decks(),
        "show_prices": share.share.show_prices,
        "show_locations": share.share.show_locations,
        "expires_at": share.share.expires_at,
    }))
}
