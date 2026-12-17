use crate::auth::{AdminUser, ApiError, AuthUser};
use crate::state::AppState;
use axum::extract::{Path, Query, State};
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;
use serde_json::json;

#[derive(Debug, Deserialize)]
pub struct CardSearchQuery {
    pub q: Option<String>,
    pub set: Option<String>,
    pub limit: Option<usize>,
}

pub async fn search_cards(
    State(st): State<AppState>,
    _auth: AuthUser,
    Query(query): Query<CardSearchQuery>,
) -> impl IntoResponse {
    let q = query.q.as_deref().unwrap_or("");
    let limit = query.limit.unwrap_or(25);
    let cards = st.cards_db.search(q, query.set.as_deref(), limit);
    Json(json!({
        "success": true,
        "count": cards.len(),
        "cards": cards,
    }))
}

#[derive(Debug, Deserialize)]
pub struct PrintingsQuery {
    pub name: String,
    pub limit: Option<usize>,
}

pub async fn card_printings(
    State(st): State<AppState>,
    _auth: AuthUser,
    Query(query): Query<PrintingsQuery>,
) -> impl IntoResponse {
    let cards = st
        .cards_db
        .get_printings_by_name(&query.name, query.limit.unwrap_or(100));
    Json(json!({
        "success": true,
        "count": cards.len(),
        "cards": cards,
    }))
}

pub async fn catalog_stats(
    State(st): State<AppState>,
    _auth: AuthUser,
) -> impl IntoResponse {
    let stats = st.cards_db.stats();
    Json(json!({ "success": true, "catalog": stats }))
}

pub async fn get_card(
    State(st): State<AppState>,
    _auth: AuthUser,
    Path(card_id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let card = st
        .cards_db
        .get_by_id(&card_id)
        .ok_or_else(|| ApiError::not_found("Card not found"))?;
    Ok(Json(json!({ "success": true, "card": card })))
}

pub async fn admin_catalog_status(
    State(st): State<AppState>,
    _admin: AdminUser,
) -> impl IntoResponse {
    Json(json!({
        "success": true,
        "catalog": st.cards_db.stats(),
        "sync": st.catalog_updater.status(),
        "index": st.reading.health(),
        "index_sync": st.index_updater.status(),
    }))
}

pub async fn admin_catalog_update(
    State(st): State<AppState>,
    _admin: AdminUser,
) -> Result<impl IntoResponse, ApiError> {
    let started = st
        .catalog_updater
        .trigger_with_index(
            st.cards_db.path().to_path_buf(),
            Some((
                st.data_dir.clone(),
                st.cards_db.clone(),
                st.reading.clone(),
                st.index_updater.clone(),
            )),
        )
        .map_err(ApiError::internal)?;
    Ok(Json(json!({
        "success": true,
        "started": started,
        "sync": st.catalog_updater.status(),
    })))
}

pub async fn admin_index_status(
    State(st): State<AppState>,
    _admin: AdminUser,
) -> impl IntoResponse {
    Json(json!({
        "success": true,
        "index": st.reading.health(),
        "sync": st.index_updater.status(),
    }))
}

pub async fn admin_index_update(
    State(st): State<AppState>,
    _admin: AdminUser,
) -> Result<impl IntoResponse, ApiError> {
    let started = st
        .index_updater
        .trigger(st.data_dir.clone(), st.cards_db.clone(), st.reading.clone())
        .map_err(ApiError::internal)?;
    Ok(Json(json!({
        "success": true,
        "started": started,
        "index": st.reading.health(),
        "sync": st.index_updater.status(),
    })))
}
