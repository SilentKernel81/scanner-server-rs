use crate::auth::{AdminUser, ApiError, AuthUser};
use crate::backups;
use crate::collection_db::CollectionDb;
use crate::prices::{self, AutoScheduleConfig};
use crate::routes::scan::prune_old_captures;
use crate::state::AppState;
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::IntoResponse;
use axum::Json;
use serde::{Deserialize, Serialize};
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReadingPipelineConfig {
    #[serde(default = "default_true")]
    pub use_picture: bool,
    #[serde(default = "default_true")]
    pub picture_alone: bool,
    #[serde(default = "default_true")]
    pub premodern_tiebreak: bool,
    #[serde(default = "default_true")]
    pub use_ocr: bool,
}

fn default_true() -> bool {
    true
}

impl Default for ReadingPipelineConfig {
    fn default() -> Self {
        Self {
            use_picture: true,
            picture_alone: true,
            premodern_tiebreak: true,
            use_ocr: true,
        }
    }
}

impl ReadingPipelineConfig {
    pub fn load(db: &crate::db::ServerDb) -> Self {
        db.get_server_setting("reading_pipeline")
            .ok()
            .flatten()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default()
    }
}

pub async fn admin_get_reading_config(
    State(st): State<AppState>,
    _admin: AdminUser,
) -> impl IntoResponse {
    let cfg = ReadingPipelineConfig::load(&st.db);
    Json(json!({
        "success": true,
        "reading": cfg,
        "ort_available": card_cv::ort_loader::find_ort_dylib().is_some(),
        "ocr_bundle_available": card_ocr::find_bundle(None).is_some(),
        "index": st.reading.health(),
    }))
}

pub async fn admin_update_reading_config(
    State(st): State<AppState>,
    _admin: AdminUser,
    Json(cfg): Json<ReadingPipelineConfig>,
) -> Result<impl IntoResponse, ApiError> {
    let val = serde_json::to_value(&cfg).map_err(|e| ApiError::internal(e.to_string()))?;
    st.db
        .set_server_setting("reading_pipeline", &val)
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(json!({ "success": true, "reading": cfg })))
}

fn dir_stats(path: &std::path::Path) -> (usize, u64) {
    let mut files = 0usize;
    let mut bytes = 0u64;
    if let Ok(rd) = std::fs::read_dir(path) {
        for e in rd.flatten() {
            if let Ok(m) = e.metadata() {
                if m.is_file() {
                    files += 1;
                    bytes += m.len();
                } else if m.is_dir() {
                    let (f, b) = dir_stats(&e.path());
                    files += f;
                    bytes += b;
                }
            }
        }
    }
    (files, bytes)
}

pub async fn admin_storage_stats(
    State(st): State<AppState>,
    _admin: AdminUser,
) -> impl IntoResponse {
    let data_dir = st.data_dir.clone();
    let users = st.db.list_users().unwrap_or_default();
    let stats = tokio::task::spawn_blocking(move || {
        let fsize = |p: std::path::PathBuf| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        let cards_db_bytes = fsize(data_dir.join("cards_database.db"));
        let shop_prices_bytes = fsize(data_dir.join("shop_prices.db"));
        let (_, index_bytes) = dir_stats(&data_dir.join("image_index"));
        let (_, shield_bytes) = dir_stats(&data_dir.join("shield_index"));
        let mut capture_files = 0usize;
        let mut capture_bytes = 0u64;
        let mut backup_files = 0usize;
        let mut backup_bytes = 0u64;
        for u in &users {
            let root = data_dir.join("users").join(&u.id);
            let (cf, cb) = dir_stats(&root.join("captures"));
            capture_files += cf;
            capture_bytes += cb;
            let (bf, bb) = dir_stats(&root.join("backups"));
            backup_files += bf;
            backup_bytes += bb;
        }
        let total_bytes =
            cards_db_bytes + shop_prices_bytes + index_bytes + shield_bytes + capture_bytes + backup_bytes;
        json!({
            "cards_db_bytes": cards_db_bytes,
            "shop_prices_bytes": shop_prices_bytes,
            "index_bytes": index_bytes + shield_bytes,
            "capture_files": capture_files,
            "capture_bytes": capture_bytes,
            "backup_files": backup_files,
            "backup_bytes": backup_bytes,
            "total_bytes": total_bytes,
        })
    })
    .await
    .unwrap_or_else(|_| json!({}));

    Json(json!({ "success": true, "storage": stats }))
}

pub async fn admin_storage_cleanup(
    State(st): State<AppState>,
    _admin: AdminUser,
) -> Result<impl IntoResponse, ApiError> {
    let st_clone = st.clone();
    let pruned = tokio::task::spawn_blocking(move || {
        let mut total_pruned = 0usize;
        if let Ok(users) = st_clone.db.list_users() {
            for u in users {
                if let Ok(store) = st_clone.user_store(&u.id) {
                    if let Ok(cdb) = CollectionDb::open(&store.collection_db()) {
                        let prefs = cdb.get_scan_prefs();
                        total_pruned += prune_old_captures(&store, &cdb, prefs.capture_retention_days);
                    }
                }
            }
        }
        total_pruned
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(json!({ "success": true, "pruned_files": pruned })))
}

pub async fn admin_backup_all(
    State(st): State<AppState>,
    _admin: AdminUser,
) -> Result<impl IntoResponse, ApiError> {
    let st_clone = st.clone();
    let count = tokio::task::spawn_blocking(move || {
        let mut count = 0usize;
        if let Ok(users) = st_clone.db.list_users() {
            for u in users {
                if let Ok(store) = st_clone.user_store(&u.id) {
                    if backups::create_backup(&store, "Admin backup all").is_ok() {
                        count += 1;
                    }
                }
            }
        }
        count
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(json!({ "success": true, "count": count })))
}

pub async fn admin_diagnostics(
    State(st): State<AppState>,
    admin: AdminUser,
) -> impl IntoResponse {
    let users_count = st.db.list_users().map(|u| u.len()).unwrap_or(0);
    let stations_count = st
        .db
        .list_visible_stations(&admin.user.id, true)
        .map(|s| s.len())
        .unwrap_or(0);
    let diag = json!({
        "generated_at": chrono::Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string(),
        "server": "card-server-rs",
        "ort_available": card_cv::ort_loader::find_ort_dylib().is_some(),
        "ocr_bundle_available": card_ocr::find_bundle(None).is_some(),
        "users_count": users_count,
        "stations_count": stations_count,
        "pending_captures": st.db.pending_capture_count(),
        "catalog": st.cards_db.stats(),
        "index": st.reading.health(),
        "price_source": prices::active_price_source(&st.db),
        "shop_prices": st.shop_prices.stats(),
        "schedules": AutoScheduleConfig::load(&st.db),
        "reading_pipeline": ReadingPipelineConfig::load(&st.db),
    });
    let body = serde_json::to_string_pretty(&diag).unwrap_or_else(|_| "{}".to_string());
    (
        [
            (header::CONTENT_TYPE, "application/json; charset=utf-8".to_string()),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"card-scanner-diagnostics.json\"".to_string(),
            ),
        ],
        body,
    )
}
