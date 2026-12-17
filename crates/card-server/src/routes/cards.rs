use crate::auth::{AdminUser, ApiError, AuthUser};
use crate::collection_db::CollectionDb;
use crate::prices::{self, AutoScheduleConfig};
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

pub async fn get_price_source(
    State(st): State<AppState>,
    _auth: AuthUser,
) -> impl IntoResponse {
    let active = prices::active_price_source(&st.db);
    Json(json!({
        "success": true,
        "source": active,
        "choices": prices::PRICE_SOURCES,
        "shops": st.shop_prices.stats(),
        "sync": st.price_updater.status(),
    }))
}

#[derive(Debug, Deserialize)]
pub struct SetPriceSourceReq {
    pub source: String,
}

pub async fn admin_set_price_source(
    State(st): State<AppState>,
    _admin: AdminUser,
    Json(req): Json<SetPriceSourceReq>,
) -> Result<impl IntoResponse, ApiError> {
    let active = prices::save_price_source(&st.db, &req.source).map_err(ApiError::bad_request)?;
    // Reprice every user's collection immediately using the new active source
    let mut updated_total = 0usize;
    if let Ok(users) = st.db.list_users() {
        for u in users {
            if let Ok(store) = st.user_store(&u.id) {
                if let Ok(cdb) = CollectionDb::open(&store.collection_db()) {
                    if let Ok(n) = cdb.reprice_all(&st.cards_db, &st.shop_prices, active.id) {
                        updated_total += n;
                    }
                }
            }
        }
    }
    Ok(Json(json!({
        "success": true,
        "source": active,
        "repriced_entries": updated_total,
    })))
}

pub async fn admin_update_prices(
    State(st): State<AppState>,
    _admin: AdminUser,
) -> Result<impl IntoResponse, ApiError> {
    let started = st
        .price_updater
        .trigger(st.shop_prices.clone(), st.cards_db.clone())
        .map_err(ApiError::internal)?;
    Ok(Json(json!({
        "success": true,
        "started": started,
        "sync": st.price_updater.status(),
    })))
}

pub async fn admin_get_schedules(
    State(st): State<AppState>,
    _admin: AdminUser,
) -> impl IntoResponse {
    let schedules = AutoScheduleConfig::load(&st.db);
    Json(json!({
        "success": true,
        "schedules": schedules,
    }))
}

pub async fn admin_update_schedules(
    State(st): State<AppState>,
    _admin: AdminUser,
    Json(cfg): Json<AutoScheduleConfig>,
) -> Result<impl IntoResponse, ApiError> {
    cfg.save(&st.db).map_err(ApiError::internal)?;
    Ok(Json(json!({
        "success": true,
        "schedules": cfg,
    })))
}
