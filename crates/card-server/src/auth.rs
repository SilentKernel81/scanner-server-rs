use crate::db::{Role, ShareLink, User};
use crate::state::AppState;
use crate::user_store::UserStore;
use argon2::password_hash::rand_core::OsRng;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use axum::extract::{FromRef, FromRequestParts, Path as AxumPath};
use axum::http::request::Parts;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use rand::RngCore;
use serde_json::json;
use sha2::{Digest, Sha256};

pub const SESSION_COOKIE: &str = "card_scanner_session";
pub const SESSION_TTL_SECS: i64 = 14 * 24 * 3600; // 14 days
pub const MIN_PASSWORD_LEN: usize = 8;

pub fn validate_username(raw: &str) -> Result<String, String> {
    let u = raw.trim();
    if u.len() < 2 || u.len() > 32 {
        return Err("Username must be 2 to 32 characters".into());
    }
    if !u
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
    {
        return Err("Username may only contain letters, digits, ., - or _".into());
    }
    Ok(u.to_string())
}

pub fn validate_password(pw: &str) -> Result<(), String> {
    if pw.len() < MIN_PASSWORD_LEN {
        return Err(format!(
            "Password must be at least {MIN_PASSWORD_LEN} characters"
        ));
    }
    if pw.len() > 256 {
        return Err("Password is too long".into());
    }
    Ok(())
}

pub fn hash_password(password: &str) -> Result<String, String> {
    validate_password(password)?;
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| format!("password hashing failed: {e}"))
}

pub fn verify_password(password: &str, phc_hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(phc_hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

pub fn generate_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

pub fn hash_token(token: &str) -> String {
    let mut h = Sha256::new();
    h.update(token.as_bytes());
    hex::encode(h.finalize())
}

pub fn extract_session_cookie(headers: &HeaderMap) -> Option<String> {
    for val in headers.get_all(header::COOKIE) {
        let Ok(s) = val.to_str() else { continue };
        for part in s.split(';') {
            let trimmed = part.trim();
            if let Some(rest) = trimmed.strip_prefix(&format!("{SESSION_COOKIE}=")) {
                let tok = rest.trim();
                if !tok.is_empty() {
                    return Some(tok.to_string());
                }
            }
        }
    }
    None
}

pub fn extract_bearer_token(headers: &HeaderMap) -> Option<String> {
    let val = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let trimmed = val.trim();
    if trimmed.len() > 7 && trimmed[..7].eq_ignore_ascii_case("bearer ") {
        let tok = trimmed[7..].trim();
        if !tok.is_empty() {
            return Some(tok.to_string());
        }
    }
    None
}

pub fn session_cookie_header(token: &str, max_age: i64) -> String {
    format!(
        "{SESSION_COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}"
    )
}

pub fn clear_session_cookie_header() -> String {
    format!("{SESSION_COOKIE}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0")
}

/// Whether the browser reached this server over HTTPS. The server speaks plain HTTP itself, so
/// only a proxy in front can say so (`X-Forwarded-Proto` or `Forwarded: proto=https`). A client
/// that lies gets nothing but a cookie its own browser won't send over HTTP.
pub fn came_over_https(headers: &HeaderMap) -> bool {
    let forwarded_proto = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("https"));
    let forwarded = headers
        .get(axum::http::header::FORWARDED)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .is_some_and(|first| {
            first.split(';').any(|kv| kv.trim().eq_ignore_ascii_case("proto=https"))
        });
    forwarded_proto || forwarded
}

/// Middleware: the session cookie gets `Secure` when the request came over HTTPS, so the
/// browser never sends it back over plain HTTP; over plain HTTP it stays as it is (a cookie
/// with `Secure` would not be stored at all).
pub async fn secure_cookie_over_https(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let https = came_over_https(req.headers());
    let mut res = next.run(req).await;
    if https {
        let headers = res.headers_mut();
        let cookies: Vec<_> = headers.get_all(axum::http::header::SET_COOKIE).iter().cloned().collect();
        if !cookies.is_empty() {
            headers.remove(axum::http::header::SET_COOKIE);
            for c in cookies {
                let text = c.to_str().unwrap_or_default();
                let value = if text.starts_with(&format!("{SESSION_COOKIE}=")) && !text.contains("; Secure") {
                    axum::http::HeaderValue::from_str(&format!("{text}; Secure")).unwrap_or(c)
                } else {
                    c
                };
                headers.append(axum::http::header::SET_COOKIE, value);
            }
        }
    }
    res
}

/// Axum extractor for any authenticated user (validates session cookie OR `Authorization: Bearer` API token).
pub struct AuthUser {
    pub user: User,
    pub store: UserStore,
    pub token_hash: String,
    pub via_api_token: bool,
    pub api_allow_writes: bool,
}

/// Axum extractor requiring an authenticated admin user.
pub struct AdminUser {
    pub user: User,
    #[allow(dead_code)]
    pub store: UserStore,
}

/// Axum extractor for read-only `/share/:token` and `/api/share/:token/*` routes.
pub struct ShareAccess {
    pub share: ShareLink,
    pub owner: User,
    #[allow(dead_code)]
    pub owner_store: UserStore,
}

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub message: String,
    pub code: Option<&'static str>,
}

impl ApiError {
    pub fn unauthorized(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            message: msg.into(),
            code: Some("auth_required"),
        }
    }

    pub fn forbidden(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            message: msg.into(),
            code: Some("forbidden"),
        }
    }

    pub fn bad_request(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: msg.into(),
            code: None,
        }
    }

    pub fn not_found(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            message: msg.into(),
            code: None,
        }
    }

    pub fn conflict(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            message: msg.into(),
            code: None,
        }
    }

    pub fn too_many_requests(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::TOO_MANY_REQUESTS,
            message: msg.into(),
            code: Some("rate_limited"),
        }
    }

    pub fn internal(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: msg.into(),
            code: None,
        }
    }
}

impl From<crate::db::DbError> for ApiError {
    fn from(e: crate::db::DbError) -> Self {
        match e {
            crate::db::DbError::AlreadyBootstrapped => Self::conflict("Server already initialized"),
            crate::db::DbError::DuplicateUsername => Self::conflict("Username already exists"),
            crate::db::DbError::NotFound => Self::not_found("Not found"),
            crate::db::DbError::Conflict(m) => Self::conflict(m),
            crate::db::DbError::Forbidden(m) => Self::forbidden(m),
            crate::db::DbError::BadRequest(m) => Self::bad_request(m),
            crate::db::DbError::Sql(err) if crate::collection_db::is_trade_held_violation(&err) => {
                Self::conflict(crate::collection_db::TRADE_HELD_MESSAGE)
            }
            crate::db::DbError::Sql(err) => Self::internal(err.to_string()),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        // "message" too: the Android app and the stations read a refusal's text from it
        let mut body = json!({ "success": false, "error": self.message, "message": self.message });
        if let Some(code) = self.code {
            body["code"] = json!(code);
        }
        (self.status, Json(body)).into_response()
    }
}

impl<S> FromRequestParts<S> for AuthUser
where
    AppState: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let app_state = AppState::from_ref(state);
        if let Some(raw_token) = extract_session_cookie(&parts.headers) {
            let token_hash = hash_token(&raw_token);
            let user = app_state
                .db
                .validate_session(&token_hash)
                .map_err(|e| ApiError::internal(e.to_string()))?
                .ok_or_else(|| ApiError::unauthorized("Invalid or expired session"))?;
            let store = app_state
                .user_store(&user.id)
                .map_err(ApiError::internal)?;
            return Ok(AuthUser {
                user,
                store,
                token_hash,
                via_api_token: false,
                api_allow_writes: true,
            });
        }
        if let Some(raw_bearer) = extract_bearer_token(&parts.headers) {
            let token_hash = hash_token(&raw_bearer);
            let (user, allow_writes) = app_state
                .db
                .resolve_api_token(&token_hash)
                .map_err(|e| ApiError::internal(e.to_string()))?
                .ok_or_else(|| ApiError::unauthorized("Invalid or revoked API token"))?;
            let is_read_method = matches!(
                parts.method,
                axum::http::Method::GET | axum::http::Method::HEAD | axum::http::Method::OPTIONS
            );
            // Starting or stopping the "What can I build?" commanders search writes nothing of
            // the user's: a read-only token (an assistant's, card-mcp's what_can_i_build) may run it
            let searches_only = parts.method == axum::http::Method::POST && parts.uri.path() == "/api/decks/ideas/commanders";
            if !is_read_method && !allow_writes && !searches_only {
                return Err(ApiError::forbidden(
                    "Read-only API token cannot modify data — create a token with deck edits enabled",
                ));
            }
            // "Read + Deck Edits" is that: decks (and the Arena import, which card-mcp offers only
            // when started with --allow-arena-import). The collection, trades, shares, backups,
            // stations stay as the user's own session leaves them: read-only to a token
            let path = parts.uri.path();
            let deck_write = path == "/api/decks" || path.starts_with("/api/decks/") || path == "/api/arena/import";
            if !is_read_method && allow_writes && !searches_only && !deck_write {
                return Err(ApiError::forbidden(
                    "This API token may change decks only — the collection and everything else stay read-only to it",
                ));
            }
            let store = app_state
                .user_store(&user.id)
                .map_err(ApiError::internal)?;
            return Ok(AuthUser {
                user,
                store,
                token_hash,
                via_api_token: true,
                api_allow_writes: allow_writes,
            });
        }
        Err(ApiError::unauthorized("Sign in required"))
    }
}

impl<S> FromRequestParts<S> for AdminUser
where
    AppState: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let auth = AuthUser::from_request_parts(parts, state).await?;
        if auth.via_api_token {
            return Err(ApiError::forbidden("Admin actions require a browser session"));
        }
        if auth.user.role != Role::Admin {
            return Err(ApiError::forbidden("Admin privileges required"));
        }
        Ok(AdminUser {
            user: auth.user,
            store: auth.store,
        })
    }
}

impl<S> FromRequestParts<S> for ShareAccess
where
    AppState: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let app_state = AppState::from_ref(state);
        let AxumPath(params) = AxumPath::<std::collections::HashMap<String, String>>::from_request_parts(parts, state)
            .await
            .map_err(|_| ApiError::not_found("Share link not found"))?;
        let token = params
            .get("token")
            .ok_or_else(|| ApiError::not_found("Share link not found"))?;
        let (share, owner) = app_state
            .db
            .resolve_active_share(token)
            .map_err(|e| ApiError::internal(e.to_string()))?
            .ok_or_else(|| ApiError::not_found("Share link not found or expired"))?;
        let owner_store = app_state
            .user_store(&owner.id)
            .map_err(ApiError::internal)?;
        Ok(ShareAccess {
            share,
            owner,
            owner_store,
        })
    }
}
