use crate::auth::{ApiError, AuthUser};
use crate::collection_db::{
    AddInventoryInput, CollectionDb, InventoryFilter, UpdateInventoryInput,
};
use crate::state::AppState;
use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;
use serde_json::json;

#[derive(Debug, Deserialize)]
pub struct CollectionQuery {
    pub search: Option<String>,
    pub set: Option<String>,
    pub finish: Option<String>,
    pub location: Option<String>,
    pub game: Option<String>,
    pub limit: Option<usize>,
    pub offset: Option<usize>,
}

impl From<CollectionQuery> for InventoryFilter {
    fn from(q: CollectionQuery) -> Self {
        Self {
            search: q.search,
            set_code: q.set,
            finish: q.finish,
            location: q.location,
            game: q.game,
            limit: q.limit.unwrap_or(100),
            offset: q.offset.unwrap_or(0),
        }
    }
}

pub async fn list_collection(
    State(st): State<AppState>,
    auth: AuthUser,
    Query(query): Query<CollectionQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let filter: InventoryFilter = query.into();
    let (items, total) = cdb.list_inventory(&filter, &st.cards_db, true, true)?;
    let stats = cdb.inventory_stats(true, true)?;
    Ok(Json(json!({
        "success": true,
        "total": total,
        "items": items,
        "stats": stats,
    })))
}

pub async fn collection_stats(
    auth: AuthUser,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let stats = cdb.inventory_stats(true, true)?;
    Ok(Json(json!({ "success": true, "stats": stats })))
}

pub async fn add_item(
    State(st): State<AppState>,
    auth: AuthUser,
    Json(input): Json<AddInventoryInput>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let item = cdb.add_inventory(&input, &st.cards_db)?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "success": true, "item": item })),
    ))
}

pub async fn update_item(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(id): Path<i64>,
    Json(input): Json<UpdateInventoryInput>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let item = cdb.update_inventory(id, &input, &st.cards_db)?;
    Ok(Json(json!({ "success": true, "item": item })))
}

pub async fn delete_item(
    auth: AuthUser,
    Path(id): Path<i64>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    cdb.delete_inventory(id)?;
    Ok(Json(json!({ "success": true })))
}

pub async fn get_capture_image(
    auth: AuthUser,
    Path(filename): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let path = auth
        .store
        .safe_capture_path(&filename)
        .ok_or_else(|| ApiError::not_found("Capture image not found"))?;
    let bytes = std::fs::read(&path)
        .map_err(|_| ApiError::not_found("Capture image not found"))?;
    let mime = if filename.to_ascii_lowercase().ends_with(".png") {
        "image/png"
    } else {
        "image/jpeg"
    };
    Ok(([(header::CONTENT_TYPE, mime)], bytes))
}
