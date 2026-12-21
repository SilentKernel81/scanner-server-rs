use crate::arena;
use crate::auth::{ApiError, AuthUser};
use crate::collection_db::{
    AddInventoryInput, BulkInventoryInput, CollectionDb, InventoryFilter, UpdateInventoryInput,
};
use crate::prices;
use crate::state::AppState;
use axum::extract::{Multipart, Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;
use serde_json::json;

#[derive(Debug, Deserialize)]
pub struct CollectionQuery {
    pub area: Option<String>,
    pub search: Option<String>,
    pub set: Option<String>,
    pub finish: Option<String>,
    pub location: Option<String>,
    pub game: Option<String>,
    pub batch: Option<String>,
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
            batch: q.batch,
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
    let area = query.area.clone().unwrap_or_else(|| "paper".to_string());
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let filter: InventoryFilter = query.into();
    if area.eq_ignore_ascii_case("arena") {
        let arena_path = auth.store.arena_inventory_db();
        let (items, total) = arena::list_arena_inventory(&arena_path, &cdb, &st.cards_db, &filter)?;
        let summary = arena::read_arena_summary(&arena_path);
        return Ok(Json(json!({
            "success": true,
            "area": "arena",
            "total": total,
            "items": items,
            "arena": summary,
        })));
    }
    let (mut items, total) = cdb.list_inventory(&filter, &st.cards_db, true, true)?;
    let card_ids: Vec<String> = items.iter().filter_map(|i| i.card_id.clone()).collect();
    if !card_ids.is_empty() {
        let shop_map = st.shop_prices.lookup_many(&card_ids);
        for item in &mut items {
            if let Some(ref cid) = item.card_id {
                if let Some(sr) = shop_map.get(cid) {
                    item.buylist_usd = sr.buylist_for(&item.finish);
                }
            }
        }
    }
    let stats = cdb.inventory_stats(true, true)?;
    let arena_summary = arena::read_arena_summary(&auth.store.arena_inventory_db());
    let price_source = prices::active_price_source(&st.db);
    let shop_stats = st.shop_prices.stats();
    Ok(Json(json!({
        "success": true,
        "area": "paper",
        "total": total,
        "items": items,
        "stats": stats,
        "arena": arena_summary,
        "price_source": price_source,
        "buylist_date": shop_stats.get("buylist_date").cloned().unwrap_or(serde_json::Value::Null),
    })))
}

pub async fn arena_status(auth: AuthUser) -> impl IntoResponse {
    let summary = arena::read_arena_summary(&auth.store.arena_inventory_db());
    Json(json!({ "success": true, "arena": summary }))
}

pub async fn arena_import(
    State(st): State<AppState>,
    auth: AuthUser,
    mut multipart: Multipart,
) -> Result<impl IntoResponse, ApiError> {
    let mut file_texts = Vec::new();
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(format!("Invalid upload: {e}")))?
    {
        let bytes = field
            .bytes()
            .await
            .map_err(|e| ApiError::bad_request(format!("Read upload failed: {e}")))?;
        if bytes.len() > 20 * 1024 * 1024 {
            return Err(ApiError::bad_request("Arena export file exceeds 20 MB limit"));
        }
        let text = String::from_utf8_lossy(&bytes).to_string();
        if !text.trim().is_empty() {
            file_texts.push(text);
        }
    }
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let res = arena::import_arena_files(
        &auth.store.arena_inventory_db(),
        &cdb,
        &st.cards_db,
        &file_texts,
    )?;
    Ok(Json(json!({
        "success": true,
        "result": res,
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

#[derive(Debug, Deserialize, Default)]
pub struct ToReviewReq {
    /// The scan the page showed (its file name): only that copy is sent back
    pub capture: Option<String>,
}

/// An entry's scans that are still on disk, newest first (the edit window shows the newest
/// and offers to send that copy back to review).
pub async fn entry_scans(auth: AuthUser, Path(id): Path<i64>) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let scans: Vec<String> = cdb
        .entry_captures(id)
        .into_iter()
        .filter(|f| auth.store.safe_capture_path(f).is_some())
        .collect();
    Ok(Json(json!({ "success": true, "scans": scans })))
}

/// Send one copy of a collection entry back to the review queue (`CollectionDb::send_entry_to_review`).
pub async fn entry_to_review(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(id): Path<i64>,
    body: Option<Json<ToReviewReq>>,
) -> Result<impl IntoResponse, ApiError> {
    let capture = body
        .and_then(|b| b.0.capture)
        .map(|c| c.rsplit('/').next().unwrap_or("").to_string())
        .filter(|c| !c.is_empty());
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let store = auth.store.clone();
    let review = cdb.send_entry_to_review(id, capture.as_deref(), &|f| store.safe_capture_path(f).is_some())?;
    let (tray_count, review_count) = cdb.tray_and_review_counts();
    st.event_hub
        .emit_to_user(&auth.user.id, "review_changed", json!({ "added": review.id }));
    Ok(Json(json!({
        "success": true,
        "message": format!("{} is waiting in the review queue", review.ocr_name),
        "review": review,
        "tray_count": tray_count,
        "review_count": review_count,
    })))
}

pub async fn delete_item(
    auth: AuthUser,
    Path(id): Path<i64>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    cdb.delete_inventory(id)?;
    Ok(Json(json!({ "success": true })))
}

pub async fn bulk_collection(
    State(st): State<AppState>,
    auth: AuthUser,
    Json(input): Json<BulkInventoryInput>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let affected = cdb.bulk_inventory(&input, &st.cards_db)?;
    Ok(Json(json!({ "success": true, "affected": affected })))
}

#[derive(Debug, Deserialize)]
pub struct ExportQuery {
    pub format: Option<String>,
    pub ids: Option<String>,
}

pub async fn export_collection(
    State(st): State<AppState>,
    auth: AuthUser,
    Query(query): Query<ExportQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let fmt = query.format.as_deref().unwrap_or("standard");
    let parsed_ids: Option<Vec<i64>> = query.ids.as_deref().and_then(|s| {
        let v: Vec<i64> = s
            .split(',')
            .filter_map(|p| p.trim().parse::<i64>().ok())
            .collect();
        if v.is_empty() { None } else { Some(v) }
    });
    let csv = cdb.export_csv(fmt, parsed_ids.as_deref(), &st.cards_db)?;
    let filename = format!("collection-{fmt}.csv");
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{filename}\""),
            ),
        ],
        csv,
    ))
}

#[derive(Debug, Deserialize)]
pub struct ImportCsvReq {
    pub csv: String,
}

pub async fn import_collection(
    State(st): State<AppState>,
    auth: AuthUser,
    Json(req): Json<ImportCsvReq>,
) -> Result<impl IntoResponse, ApiError> {
    // Thousands of card lookups and writes: on a blocking thread, not the one serving requests
    let path = auth.store.collection_db();
    let cards = st.cards_db.clone();
    let imported = tokio::task::spawn_blocking(move || -> Result<usize, ApiError> {
        let cdb = CollectionDb::open(&path)?;
        Ok(cdb.import_csv(&req.csv, &cards)?)
    })
    .await
    .map_err(|e| ApiError::internal(format!("The import stopped: {e}")))??;
    Ok(Json(json!({ "success": true, "imported": imported })))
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

pub async fn list_batches(auth: AuthUser) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let batches = cdb.list_batches();
    Ok(Json(json!({ "success": true, "batches": batches })))
}

pub async fn remove_batch(
    auth: AuthUser,
    Path(batch): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let (removed_entries, removed_copies) = cdb.remove_batch(&batch)?;
    Ok(Json(json!({
        "success": true,
        "batch": batch,
        "removed_entries": removed_entries,
        "removed_copies": removed_copies,
    })))
}
