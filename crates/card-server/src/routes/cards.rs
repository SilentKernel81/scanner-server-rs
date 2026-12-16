use crate::auth::{ApiError, AuthUser};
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
