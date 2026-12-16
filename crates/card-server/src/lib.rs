pub mod auth;
pub mod db;
pub mod routes;
pub mod state;
pub mod user_store;
pub mod web;

use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use serde_json::json;
use state::AppState;

async fn health() -> Json<serde_json::Value> {
    let ort_found = card_cv::ort_loader::find_ort_dylib().is_some();
    let ocr_bundle = card_ocr::find_bundle(None).is_some();
    Json(json!({
        "status": "ok",
        "server": "card-server-rs",
        "ort_available": ort_found,
        "ocr_bundle_available": ocr_bundle,
    }))
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/api/health", get(health))
        // Auth & login UI
        .route("/login", get(web::auth_pages::login_page))
        .route("/api/auth/status", get(routes::auth::status))
        .route("/api/auth/bootstrap", post(routes::auth::bootstrap))
        .route("/api/auth/login", post(routes::auth::login))
        .route("/api/auth/logout", post(routes::auth::logout))
        .route("/api/auth/password", post(routes::auth::change_password))
        // Admin user management
        .route(
            "/api/admin/users",
            get(routes::users::list_users).post(routes::users::create_user),
        )
        .route(
            "/api/admin/users/{id}",
            patch(routes::users::update_user).delete(routes::users::delete_user),
        )
        .route(
            "/api/admin/users/{id}/reset-password",
            post(routes::users::reset_password),
        )
        // Share links (owner CRUD + public read-only GET routes)
        .route(
            "/api/shares",
            get(routes::shares::list_shares).post(routes::shares::create_share),
        )
        .route("/api/shares/{token}", delete(routes::shares::revoke_share))
        .route("/share/{token}", get(routes::shares::share_page))
        .route("/api/share/{token}/info", get(routes::shares::share_info))
        // Personal & shared stations + tokens
        .route(
            "/api/station-tokens",
            get(routes::stations::list_station_tokens).post(routes::stations::create_station_token),
        )
        .route(
            "/api/station-tokens/{id}",
            delete(routes::stations::revoke_station_token),
        )
        .route("/api/stations", get(routes::stations::list_stations))
        .route(
            "/api/stations/{id}/claim",
            post(routes::stations::claim_station),
        )
        .route(
            "/api/stations/{id}/release",
            post(routes::stations::release_station),
        )
        .route(
            "/api/admin/stations/{id}/owner",
            patch(routes::stations::set_station_owner),
        )
        .with_state(state)
}
