use crate::auth::{AdminUser, ApiError, AuthUser};
use crate::backups;
use crate::reading::index_archive;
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
    pub number: Option<String>,
    pub treatment: Option<String>,
    pub limit: Option<usize>,
}

pub async fn search_cards(
    State(st): State<AppState>,
    _auth: AuthUser,
    Query(query): Query<CardSearchQuery>,
) -> impl IntoResponse {
    let q = query.q.as_deref().unwrap_or("");
    let limit = query.limit.unwrap_or(25);
    match st.cards_db.search_filtered(
        q,
        query.set.as_deref(),
        query.number.as_deref(),
        query.treatment.as_deref(),
        limit,
    ) {
        Ok(cards) => Json(json!({
            "success": true,
            "count": cards.len(),
            "cards": cards,
        }))
        .into_response(),
        Err(message) => ApiError::bad_request(message).into_response(),
    }
}

/// `GET /api/cards/deck-search`: the deck builder's card search (legacy `GET /api/cards/search`),
/// one card per name with the copies the caller owns. Its inputs (all optional):
///   q / text / type        part of the name / of the rules text / words of the type line
///   identity / colors      colour identity within these letters / including these ('C' colourless)
///   cmc / rarity / format  mana value (7: seven or more) / the card's rarity / legal in a format
///   owned=1                only cards the caller owns
///   kind=arena             the Arena collection's copies, and only cards on Arena (else on paper)
///   free=1 (+ deck_id)     leave out the cards the caller's other decks use
///   commander=1            only cards that can be a commander
///   produces / sort        mana letters it makes / 'popularity' (EDHREC's rank)
///   offset / limit         the page (60 cards; 'more' says another page is there)
#[derive(Debug, Default, Deserialize)]
pub struct DeckSearchQuery {
    pub q: Option<String>,
    pub text: Option<String>,
    #[serde(rename = "type")]
    pub type_text: Option<String>,
    pub identity: Option<String>,
    pub colors: Option<String>,
    pub cmc: Option<String>,
    pub rarity: Option<String>,
    pub format: Option<String>,
    pub owned: Option<String>,
    pub kind: Option<String>,
    pub free: Option<String>,
    pub deck_id: Option<String>,
    pub commander: Option<String>,
    pub produces: Option<String>,
    pub sort: Option<String>,
    pub offset: Option<String>,
    pub limit: Option<String>,
}

fn flag(v: &Option<String>) -> bool {
    matches!(v.as_deref().map(str::trim), Some(s) if !s.is_empty() && s != "0" && !s.eq_ignore_ascii_case("false"))
}

/// The copies the user owns of each card (by its name key), and the printing they have most of:
/// the paper collection, or the Arena one
fn owned_cards(auth: &AuthUser, arena: bool) -> Result<std::collections::HashMap<String, (i64, Option<String>)>, ApiError> {
    let rows: Vec<(String, Option<String>, i64)> = if arena {
        let path = auth.store.arena_inventory_db();
        if !path.is_file() {
            return Ok(Default::default());
        }
        let conn = crate::arena::open_arena_db(&path).map_err(|e| ApiError::internal(e.to_string()))?;
        // An older Arena file has no printing column: the copies alone
        let mut st = conn
            .prepare("SELECT card_name, card_id, SUM(quantity) FROM inventory GROUP BY card_name, card_id")
            .or_else(|_| conn.prepare("SELECT card_name, NULL, SUM(quantity) FROM inventory GROUP BY card_name"))
            .map_err(|e| ApiError::internal(e.to_string()))?;
        let found = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(|e| ApiError::internal(e.to_string()))?
            .flatten()
            .collect();
        found
    } else {
        let cdb = CollectionDb::open(&auth.store.collection_db())?;
        let mut st = cdb
            .conn()
            .prepare("SELECT card_name, card_id, SUM(quantity) FROM inventory GROUP BY card_name, card_id")
            .map_err(crate::db::DbError::from)?;
        let found = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(crate::db::DbError::from)?
            .flatten()
            .collect();
        found
    };
    let mut owned: std::collections::HashMap<String, (i64, Option<String>, i64)> = Default::default();
    for (name, card_id, quantity) in rows {
        let e = owned.entry(crate::cards_db::name_key(&name)).or_insert((0, None, 0));
        e.0 += quantity;
        if quantity > e.2 && card_id.as_deref().is_some_and(|c| !c.is_empty()) {
            e.1 = card_id;
            e.2 = quantity;
        }
    }
    Ok(owned.into_iter().map(|(k, (n, id, _))| (k, (n, id))).collect())
}

pub async fn deck_search(
    State(st): State<AppState>,
    auth: AuthUser,
    Query(query): Query<DeckSearchQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let arena = query.kind.as_deref() == Some("arena");
    let kind = if arena { "arena" } else { "paper" };
    let cmc = match query.cmc.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(v) => Some(v.parse::<f64>().map_err(|_| ApiError::bad_request(format!("Not a mana value: {v}")))?),
        None => None,
    };
    let number = |v: &Option<String>, default: usize| -> usize {
        v.as_deref().and_then(|s| s.trim().parse::<usize>().ok()).unwrap_or(default)
    };
    let owned = owned_cards(&auth, arena)?;
    // free=1: leave out the cards other decks of this kind use (deck_id: the deck being built)
    let exclude: Vec<String> = if flag(&query.free) {
        let current = query.deck_id.as_deref().and_then(|d| d.trim().parse::<i64>().ok());
        let cdb = CollectionDb::open(&auth.store.collection_db())?;
        cdb.needed_by_name(kind)?
            .into_iter()
            .filter(|(_, uses)| uses.iter().any(|u| Some(u.deck_id) != current))
            .map(|(name, _)| crate::cards_db::name_key(&name))
            .collect()
    } else {
        Vec::new()
    };
    let search = crate::card_search::CardQuery {
        name: query.q.clone().unwrap_or_default(),
        type_text: query.type_text.clone().unwrap_or_default(),
        oracle_text: query.text.clone().unwrap_or_default(),
        identity: query.identity.clone(),
        colors: query.colors.clone().unwrap_or_default(),
        cmc,
        rarity: query.rarity.clone().unwrap_or_default(),
        legal_in: query.format.clone().unwrap_or_default(),
        only: flag(&query.owned).then(|| owned.iter().filter(|(_, (n, _))| *n > 0).map(|(k, _)| k.clone()).collect()),
        exclude,
        commander: flag(&query.commander),
        playable_in: Some(kind.to_string()),
        produces: query.produces.clone().unwrap_or_default(),
        sort: query.sort.clone().unwrap_or_default().to_ascii_lowercase(),
        limit: number(&query.limit, 60),
        offset: number(&query.offset, 0),
        price_source: crate::prices::active_price_source(&st.db).id.to_string(),
        shop_prices: Some(st.shop_prices.path().to_path_buf()),
    };
    let path = st.cards_db.path().to_path_buf();
    let (cards, more) = tokio::task::spawn_blocking(move || crate::card_search::search(&path, &search))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .map_err(ApiError::bad_request)?;
    // A card owned is shown in the printing owned (the search picks one per name, which for a
    // card from a preconstructed deck is usually another art)
    let printing_ids: Vec<String> = cards.iter().filter_map(|c| owned.get(&c.key).and_then(|(_, id)| id.clone())).collect();
    let printings = st.cards_db.lookup_many(&printing_ids);
    let results: Vec<serde_json::Value> = cards
        .into_iter()
        .map(|c| {
            let (copies, printing) = owned.get(&c.key).cloned().unwrap_or((0, None));
            let mut v = serde_json::to_value(&c).unwrap_or_default();
            v["owned"] = json!(copies);
            if let Some(mine) = printing.as_ref().and_then(|id| printings.get(id)).filter(|p| !p.image_uri.is_empty()) {
                v["id"] = json!(mine.id);
                v["image_uri"] = json!(mine.image_uri);
            }
            v
        })
        .collect();
    Ok(Json(json!({ "success": true, "more": more, "cards": results })))
}

/// `GET /api/cards/treatments`: the search's Treatment filter choices.
pub async fn card_treatments(_auth: AuthUser) -> impl IntoResponse {
    let list: Vec<_> = crate::cards_db::TREATMENTS
        .iter()
        .map(|(key, label, _, _)| json!({ "key": key, "label": label }))
        .collect();
    Json(json!({ "success": true, "treatments": list }))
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

/// Every person's collection priced again from the card data and the chosen source (legacy:
/// prices follow the card data; `reprice_all` says what `clear_unpriced` does). Returns the
/// entries whose price changed.
pub fn reprice_everyone(st: &AppState, source: &str, clear_unpriced: bool) -> usize {
    let mut updated_total = 0usize;
    if let Ok(users) = st.db.list_users() {
        for u in users {
            if let Ok(store) = st.user_store(&u.id) {
                if let Ok(cdb) = CollectionDb::open(&store.collection_db()) {
                    match cdb.reprice_all(&st.cards_db, &st.shop_prices, source, clear_unpriced) {
                        Ok(n) => updated_total += n,
                        Err(e) => tracing::warn!("Repricing a collection failed: {e}"),
                    }
                }
            }
        }
    }
    updated_total
}

/// Download the card data again (the button, or the schedule). When it succeeded: the picture
/// index fetches the new printings, and every collection takes the new data's prices (under
/// the write gate).
pub fn start_catalog_update(st: &AppState) -> Result<bool, String> {
    st.catalog_updater.trigger_with_index(
        st.cards_db.path().to_path_buf(),
        Some((
            st.data_dir.clone(),
            st.cards_db.clone(),
            st.reading.clone(),
            st.index_updater.clone(),
        )),
        Some(reprice_after_update(st, "card data")),
    )
}

/// After new prices (card data or shops): every collection takes them, under the write gate.
fn reprice_after_update(
    st: &AppState,
    what: &'static str,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
    let after = st.clone();
    Box::pin(async move {
        let _writing = crate::maintenance::writing(&after).await;
        let source = prices::active_price_source(&after.db).id;
        let st = after.clone();
        match tokio::task::spawn_blocking(move || reprice_everyone(&st, source, false)).await {
            Ok(n) => tracing::info!("After the {what} update {n} collection entries took a new price"),
            Err(e) => tracing::warn!("Repricing after the {what} update failed: {e}"),
        }
    })
}

/// Download the shops' prices again (the button, or the schedule), then reprice every collection.
pub fn start_price_update(st: &AppState) -> Result<bool, String> {
    st.price_updater.trigger(
        st.shop_prices.clone(),
        st.cards_db.clone(),
        Some(reprice_after_update(st, "shop price")),
    )
}

pub async fn admin_catalog_update(
    State(st): State<AppState>,
    _admin: AdminUser,
) -> Result<impl IntoResponse, ApiError> {
    let started = start_catalog_update(&st).map_err(ApiError::internal)?;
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
    let updated_total = reprice_everyone(&st, active.id, true);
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
    let started = start_price_update(&st).map_err(ApiError::internal)?;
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

fn dir_stats_with_seen(
    path: &std::path::Path,
    seen: &mut std::collections::HashSet<(u64, u64)>,
) -> (usize, u64) {
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    let mut files = 0usize;
    let mut bytes = 0u64;
    if let Ok(rd) = std::fs::read_dir(path) {
        for e in rd.flatten() {
            if let Ok(m) = e.metadata() {
                if m.is_file() {
                    files += 1;
                    #[cfg(unix)]
                    let unique = seen.insert((m.dev(), m.ino()));
                    #[cfg(not(unix))]
                    let unique = true;
                    if unique {
                        bytes += m.len();
                    }
                } else if m.is_dir() {
                    let (f, b) = dir_stats_with_seen(&e.path(), seen);
                    files += f;
                    bytes += b;
                }
            }
        }
    }
    (files, bytes)
}

fn dir_stats(path: &std::path::Path) -> (usize, u64) {
    let mut seen = std::collections::HashSet::new();
    dir_stats_with_seen(path, &mut seen)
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
        let mut backup_snapshots = 0usize;
        let mut backup_bytes = 0u64;
        let mut combined_user_bytes = 0u64;
        let mut seen_all = std::collections::HashSet::new();
        for u in &users {
            let root = data_dir.join("users").join(&u.id);
            let (cf, cb) = dir_stats(&root.join("captures"));
            capture_files += cf;
            capture_bytes += cb;
            let (_, bb) = dir_stats(&root.join("backups"));
            backup_bytes += bb;
            if let Ok(store) = crate::user_store::UserStore::for_user(&data_dir, &u.id) {
                backup_snapshots += crate::backups::list_backups(&store).map(|v| v.len()).unwrap_or(0);
            }
            // Deduplicate hardlinks shared between captures/ and backups/ for real total disk usage
            combined_user_bytes += dir_stats_with_seen(&root.join("captures"), &mut seen_all).1;
            combined_user_bytes += dir_stats_with_seen(&root.join("backups"), &mut seen_all).1;
        }
        let total_bytes =
            cards_db_bytes + shop_prices_bytes + index_bytes + shield_bytes + combined_user_bytes;
        json!({
            "cards_db_bytes": cards_db_bytes,
            "shop_prices_bytes": shop_prices_bytes,
            "index_bytes": index_bytes + shield_bytes,
            "capture_files": capture_files,
            "capture_bytes": capture_bytes,
            "backup_files": backup_snapshots,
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
    let diag = diagnostics(&st, &admin.user.id);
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

/// The server's health as it runs (also `server.json` in the support file).
fn diagnostics(st: &AppState, admin_id: &str) -> serde_json::Value {
    let users_count = st.db.list_users().map(|u| u.len()).unwrap_or(0);
    let stations_count = st
        .db
        .list_visible_stations(admin_id, true)
        .map(|s| s.len())
        .unwrap_or(0);
    json!({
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
    })
}

// ---------------------------------------------------------------------------------------------
// The picture index as one file (reading/index_archive.rs): exported from this server, imported
// into another (the standalone desktop program takes the house server's instead of building its
// own for hours), and the one backup an import leaves.
// ---------------------------------------------------------------------------------------------

/// The largest index file accepted (today's whole index is about 45 MB).
pub const MAX_INDEX_UPLOAD_BYTES: usize = 512 * 1024 * 1024;

fn zip_download(bytes: Vec<u8>, name: String) -> axum::response::Response {
    (
        [
            (header::CONTENT_TYPE, "application/zip".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\"")),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        bytes,
    )
        .into_response()
}

fn day_of(built: &Option<String>) -> String {
    built.as_deref().unwrap_or("unknown").chars().take(10).collect()
}

/// `GET /api/admin/index/export`: the current picture index as one zip.
pub async fn admin_index_export(
    State(st): State<AppState>,
    _admin: AdminUser,
) -> Result<axum::response::Response, ApiError> {
    let index_dir = st.data_dir.join("image_index");
    let packed = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, String), ApiError> {
        let files = index_archive::read_current(&index_dir)
            .map_err(|e| ApiError::conflict(e.0))?
            .ok_or_else(|| ApiError::not_found("This server has no picture index to download"))?;
        let mut out = std::io::Cursor::new(Vec::new());
        index_archive::write_archive(&files, &mut out).map_err(ApiError::internal)?;
        let name = format!("picture-index-{}-{}.zip", files.count(), day_of(&files.built));
        Ok((out.into_inner(), name))
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(zip_download(packed.0, packed.1))
}

/// `GET /api/admin/index/backup`: the index the last import replaced, to import again to go back.
pub async fn admin_index_backup(
    State(st): State<AppState>,
    _admin: AdminUser,
) -> Result<axum::response::Response, ApiError> {
    let data_dir = st.data_dir.clone();
    let found = tokio::task::spawn_blocking(move || {
        let info = index_archive::backup_info(&data_dir)?;
        let bytes = std::fs::read(index_archive::backup_path(&data_dir)).ok()?;
        Some((info, bytes))
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))?;
    let ((count, built), bytes) =
        found.ok_or_else(|| ApiError::not_found("There is no backup of the picture index yet"))?;
    Ok(zip_download(bytes, format!("picture-index-backup-{count}-{}.zip", day_of(&built))))
}

/// `POST /api/admin/index/import` (multipart `file`): replace the picture index with an uploaded
/// one - legacy's export too. Checked whole first; refused while the index is being built; the
/// index in use is saved as the one backup; then published and loaded by the reader at once.
pub async fn admin_index_import(
    State(st): State<AppState>,
    _admin: AdminUser,
    mut multipart: axum::extract::Multipart,
) -> Result<impl IntoResponse, ApiError> {
    use std::io::Write;
    // To a temporary file beside the index: it is too big to hold twice in memory
    let tmp = st
        .data_dir
        .join(format!("image_index_upload-{}.zip.tmp", uuid::Uuid::new_v4().simple()));
    struct RemoveOnDrop(std::path::PathBuf);
    impl Drop for RemoveOnDrop {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let _cleanup = RemoveOnDrop(tmp.clone());
    let mut got = false;
    while let Some(mut field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(format!("Invalid upload: {e}")))?
    {
        if field.name() != Some("file") {
            continue;
        }
        let mut out = std::fs::File::create(&tmp)
            .map_err(|e| ApiError::internal(format!("could not keep the upload: {e}")))?;
        while let Some(chunk) = field
            .chunk()
            .await
            .map_err(|e| ApiError::bad_request(format!("The upload was cut off: {e}")))?
        {
            out.write_all(&chunk)
                .map_err(|e| ApiError::internal(format!("could not keep the upload: {e}")))?;
        }
        got = true;
        break;
    }
    if !got {
        return Err(ApiError::bad_request("No file uploaded"));
    }

    // Checked whole before the index is touched: a bad file disturbs nothing
    let path = tmp.clone();
    let files = tokio::task::spawn_blocking(move || {
        let f = std::fs::File::open(&path).map_err(|e| e.to_string())?;
        index_archive::read_archive(std::io::BufReader::new(f)).map_err(|e| e.0)
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))?
    .map_err(ApiError::bad_request)?;

    let Some(hold) = st.index_updater.exclusive("Importing a picture index...") else {
        return Err(ApiError::conflict(
            "The picture index is being built: wait for it to finish, then upload again",
        ));
    };
    let (data_dir, cards_db, reading) = (st.data_dir.clone(), st.cards_db.clone(), st.reading.clone());
    let imported = tokio::task::spawn_blocking(move || {
        let index_dir = data_dir.join("image_index");
        let done = index_archive::import(&data_dir, &index_dir, &files)?;
        if !done.unchanged {
            reading.reload(&data_dir, &cards_db);
        }
        Ok::<_, String>(done)
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))?
    .map_err(|e| ApiError::internal(format!("The picture index was not replaced: {e}")))?;
    drop(hold);
    tracing::info!(
        "Picture index imported: {} printings ({} backs, shields {:?}), built {:?}, unchanged {}, backup {}",
        imported.count,
        imported.backs,
        imported.shields,
        imported.built,
        imported.unchanged,
        imported.backup
    );
    Ok(Json(json!({
        "success": true,
        "imported": imported,
        "index": st.reading.health(),
        "sync": st.index_updater.status(),
    })))
}

/// `GET /api/admin/server-backup`: the whole server as one zip (see `server_backup`). The
/// databases and photos are taken with every write held back (seconds); the zip is then
/// written, and sent as it is read.
pub async fn admin_server_backup(
    State(st): State<AppState>,
    _admin: AdminUser,
) -> Result<axum::response::Response, ApiError> {
    use crate::{maintenance, server_backup};
    let staging = st
        .data_dir
        .join(format!(".server-backup-{}.tmp", uuid::Uuid::new_v4().simple()));
    let cleanup = crate::files::RemoveOnDrop(staging.clone());
    let hold = maintenance::exclusive(&st).await.ok_or_else(maintenance::busy)?;
    let (data_dir, stage) = (st.data_dir.clone(), staging.clone());
    let info = tokio::task::spawn_blocking(move || server_backup::snapshot(&data_dir, &stage))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .map_err(|e| ApiError::internal(format!("The backup failed: {e}")))?;
    drop(hold);

    let out = st
        .data_dir
        .join(format!(".server-backup-{}.zip.tmp", uuid::Uuid::new_v4().simple()));
    let out_cleanup = crate::files::RemoveOnDrop(out.clone());
    let (data_dir, stage, zip_path) = (st.data_dir.clone(), staging.clone(), out.clone());
    let info = tokio::task::spawn_blocking(move || server_backup::pack(&data_dir, &stage, info, &zip_path))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .map_err(|e| ApiError::internal(format!("The backup failed: {e}")))?;
    drop(cleanup);
    tracing::info!(
        "Server backup: {} user(s), {} photo(s), picture index {:?}",
        info.users.len(),
        info.users.iter().map(|u| u.photos).sum::<u64>(),
        info.index_printings
    );
    let name = format!(
        "scanner-server-backup-{}.zip",
        chrono::Utc::now().format("%Y-%m-%d_%H-%M")
    );
    let resp = crate::routes::files::file_download(&out, &name, "application/zip", true)?;
    out_cleanup.disarm();
    Ok(resp)
}

/// `GET /api/admin/support`: what the support file would hold (names and log sizes), before it
/// is made.
pub async fn admin_support_preview(
    State(st): State<AppState>,
    _admin: AdminUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    let dir = st.data_dir.clone();
    let files = tokio::task::spawn_blocking(move || crate::support::preview(&dir))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(serde_json::json!({ "files": files, "readme": crate::support::README })))
}

/// `GET /api/admin/support/bundle`: the support file (plain text in a zip, secrets removed; see
/// `support`). Made on request, kept nowhere.
pub async fn admin_support_bundle(
    State(st): State<AppState>,
    admin: AdminUser,
) -> Result<axum::response::Response, ApiError> {
    let dir = st.data_dir.clone();
    let server = diagnostics(&st, &admin.user.id);
    let bytes = tokio::task::spawn_blocking(move || {
        let (entries, secrets) = crate::support::collect(&dir, &server);
        crate::support::write_bundle(&entries, &secrets)
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))?
    .map_err(|e| ApiError::internal(e.to_string()))?;
    tracing::info!("Support file made ({} bytes)", bytes.len());
    Ok((
        [
            (header::CONTENT_TYPE, "application/zip".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{}\"", crate::support::bundle_name())),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        bytes,
    )
        .into_response())
}

/* ---- Android Standalone Picture Index Download ---- */

#[derive(Debug, Deserialize)]
struct DownloadBackManifest {
    count: usize,
    hashes: String,
    ids: String,
    #[serde(default)]
    hashes_sha256: String,
    #[serde(default)]
    ids_sha256: String,
}

#[derive(Debug, Deserialize)]
struct DownloadManifest {
    descriptor: String,
    generation: String,
    count: usize,
    hash_bytes: usize,
    #[serde(default)]
    built: String,
    hashes: String,
    ids: String,
    #[serde(default)]
    hashes_sha256: String,
    #[serde(default)]
    ids_sha256: String,
    #[serde(default)]
    backs: Option<DownloadBackManifest>,
}

#[derive(Debug, Deserialize)]
struct DownloadShieldsManifest {
    descriptor: String,
    #[serde(default)]
    generation: String,
    count: usize,
    width: usize,
    height: usize,
    #[serde(default)]
    built: String,
    patches: String,
    ids: String,
    #[serde(default)]
    patches_sha256: String,
    #[serde(default)]
    ids_sha256: String,
}

#[derive(Debug, Deserialize)]
struct DownloadFtManifest {
    descriptor: String,
    #[serde(default)]
    generation: String,
    count: usize,
    dim: usize,
    scale: f32,
    #[serde(default)]
    built: String,
    vectors: String,
    ids: String,
    #[serde(default)]
    vectors_sha256: String,
    #[serde(default)]
    ids_sha256: String,
}

fn load_shields_download_manifest(dir: &std::path::Path) -> Option<DownloadShieldsManifest> {
    let raw = std::fs::read_to_string(dir.join(crate::reading::set_symbol::MANIFEST_NAME)).ok()?;
    let m: DownloadShieldsManifest = serde_json::from_str(&raw).ok()?;
    if m.descriptor != crate::reading::set_symbol::DESCRIPTOR
        || !safe_single_filename(&m.patches)
        || !safe_single_filename(&m.ids)
    {
        return None;
    }
    Some(m)
}

fn load_ft_download_manifest(dir: &std::path::Path) -> Option<DownloadFtManifest> {
    let raw = std::fs::read_to_string(dir.join(crate::reading::ft_index::MANIFEST_NAME)).ok()?;
    let m: DownloadFtManifest = serde_json::from_str(&raw).ok()?;
    if m.descriptor != crate::reading::ft_index::DESCRIPTOR
        || !safe_single_filename(&m.vectors)
        || !safe_single_filename(&m.ids)
    {
        return None;
    }
    Some(m)
}

fn ft_model_info() -> Option<(std::path::PathBuf, u64, String)> {
    let path = crate::reading::ft_index::find_ft_model()?;
    let bytes = std::fs::read(&path).ok()?;
    let len = bytes.len() as u64;
    let sha = sha256_hex_bytes(&bytes);
    Some((path, len, sha))
}

#[derive(Debug, Deserialize, Default)]
pub struct IndexDownloadFileQuery {
    pub generation: Option<String>,
    pub version: Option<String>,
}

struct CachedPrintingsTable {
    key: (String, String),
    bytes: Vec<u8>,
    sha256: String,
}

static PRINTINGS_TABLE_CACHE: std::sync::OnceLock<std::sync::Mutex<Option<CachedPrintingsTable>>> =
    std::sync::OnceLock::new();

fn sha256_hex_bytes(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(data);
    format!("{:x}", h.finalize())
}

fn verify_station_token(st: &AppState, headers: &axum::http::HeaderMap) -> bool {
    let raw = headers
        .get("X-Station-Token")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    if raw.is_empty() {
        return false;
    }
    let hashed = crate::auth::hash_token(raw);
    matches!(st.db.resolve_station_token(&hashed), Ok(Some(_)))
}

fn load_download_manifest(st: &AppState) -> Option<(DownloadManifest, std::path::PathBuf)> {
    if st.reading.health().image_index_count == 0 {
        return None;
    }
    let dir = st.data_dir.join("image_index");
    let raw = std::fs::read_to_string(dir.join("manifest.json")).ok()?;
    let manifest: DownloadManifest = serde_json::from_str(&raw).ok()?;
    Some((manifest, dir))
}

fn safe_single_filename(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && std::path::Path::new(name)
            .file_name()
            .and_then(|f| f.to_str())
            == Some(name)
}

fn clean_tsv_field(s: &str) -> String {
    s.replace(['\t', '\n', '\r'], " ")
}

/// Build (or return cached) deterministic gzipped `printings.tsv.gz` (`mtime = 0`), matching
/// legacy `image_index.printings_table` and `mtg-scanner-android/IndexDownload.kt`.
fn build_or_cached_printings_table(
    st: &AppState,
    manifest: &DownloadManifest,
    index_dir: &std::path::Path,
) -> Result<(Vec<u8>, String), String> {
    let db_path = st.data_dir.join("cards_database.db");
    let db_stamp = std::fs::metadata(&db_path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| format!("{}:{}", d.as_secs(), d.subsec_nanos()))
        .unwrap_or_default();
    let cache_key = (manifest.generation.clone(), db_stamp);
    let cache = PRINTINGS_TABLE_CACHE.get_or_init(|| std::sync::Mutex::new(None));
    {
        let guard = cache.lock().unwrap();
        if let Some(ref c) = *guard {
            if c.key == cache_key {
                return Ok((c.bytes.clone(), c.sha256.clone()));
            }
        }
    }

    if !safe_single_filename(&manifest.ids) {
        return Err("invalid ids filename in manifest".into());
    }
    let ids_raw = std::fs::read_to_string(index_dir.join(&manifest.ids))
        .map_err(|e| format!("read ids: {e}"))?;
    let facts = st.cards_db.printing_facts();

    let mut tsv = String::with_capacity(manifest.count * 90);
    tsv.push_str("id\tset\tnumber\toracle_id\tfinishes\tname\treleased_at\tframe\tborder_color\n");
    for printing_id in ids_raw.split_whitespace() {
        if let Some(f) = facts.get(printing_id) {
            tsv.push_str(&clean_tsv_field(printing_id));
            tsv.push('\t');
            tsv.push_str(&clean_tsv_field(&f.set_code.to_ascii_lowercase()));
            tsv.push('\t');
            tsv.push_str(&clean_tsv_field(&f.collector_number));
            tsv.push('\t');
            tsv.push_str(&clean_tsv_field(&f.oracle_id));
            tsv.push('\t');
            tsv.push_str(&clean_tsv_field(&f.finishes));
            tsv.push('\t');
            tsv.push_str(&clean_tsv_field(&f.name));
            tsv.push('\t');
            tsv.push_str(&clean_tsv_field(&f.released_at));
            tsv.push('\t');
            tsv.push_str(&clean_tsv_field(&f.frame));
            tsv.push('\t');
            tsv.push_str(&clean_tsv_field(&f.border_color));
            tsv.push('\n');
        }
    }

    use flate2::{Compression, GzBuilder};
    use std::io::Write;
    let mut enc = GzBuilder::new()
        .mtime(0)
        .write(Vec::new(), Compression::default());
    enc.write_all(tsv.as_bytes())
        .map_err(|e| format!("gzip write: {e}"))?;
    let gz_bytes = enc.finish().map_err(|e| format!("gzip finish: {e}"))?;
    let sha = sha256_hex_bytes(&gz_bytes);

    {
        let mut guard = cache.lock().unwrap();
        *guard = Some(CachedPrintingsTable {
            key: cache_key,
            bytes: gz_bytes.clone(),
            sha256: sha.clone(),
        });
    }
    Ok((gz_bytes, sha))
}

fn serve_resumable_bytes(
    bytes: Vec<u8>,
    content_type: &str,
    download_name: &str,
    etag: &str,
    req_headers: &axum::http::HeaderMap,
) -> axum::response::Response {
    use axum::http::StatusCode;
    let quoted_etag = format!("\"{etag}\"");
    if let Some(inm) = req_headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()) {
        if inm.trim() == quoted_etag || inm.trim() == etag {
            return (
                StatusCode::NOT_MODIFIED,
                [
                    (header::ETAG, quoted_etag),
                    (header::CACHE_CONTROL, "no-cache".to_string()),
                ],
            )
                .into_response();
        }
    }
    let total = bytes.len();
    if let Some(range_hdr) = req_headers.get(header::RANGE).and_then(|v| v.to_str().ok()) {
        if let Some(spec) = range_hdr.trim().strip_prefix("bytes=") {
            let first = spec.split(',').next().unwrap_or("").trim();
            if let Some((start_s, end_s)) = first.split_once('-') {
                let parsed = if start_s.is_empty() {
                    end_s.parse::<usize>().ok().filter(|&n| n > 0).map(|suffix| {
                        let start = total.saturating_sub(suffix);
                        (start, total.saturating_sub(1))
                    })
                } else {
                    start_s.parse::<usize>().ok().and_then(|start| {
                        let end = if end_s.is_empty() {
                            total.saturating_sub(1)
                        } else {
                            end_s.parse::<usize>().ok()?.min(total.saturating_sub(1))
                        };
                        (start < total && start <= end).then_some((start, end))
                    })
                };
                match parsed {
                    Some((start, end)) => {
                        let slice = bytes[start..=end].to_vec();
                        return (
                            StatusCode::PARTIAL_CONTENT,
                            [
                                (header::CONTENT_TYPE, content_type.to_string()),
                                (
                                    header::CONTENT_DISPOSITION,
                                    format!("attachment; filename=\"{download_name}\""),
                                ),
                                (header::ETAG, quoted_etag),
                                (header::CACHE_CONTROL, "no-cache".to_string()),
                                (header::ACCEPT_RANGES, "bytes".to_string()),
                                (
                                    header::CONTENT_RANGE,
                                    format!("bytes {start}-{end}/{total}"),
                                ),
                                (header::CONTENT_LENGTH, slice.len().to_string()),
                            ],
                            slice,
                        )
                            .into_response();
                    }
                    None => {
                        return (
                            StatusCode::RANGE_NOT_SATISFIABLE,
                            [(header::CONTENT_RANGE, format!("bytes */{total}"))],
                        )
                            .into_response();
                    }
                }
            }
        }
    }
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, content_type.to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{download_name}\""),
            ),
            (header::ETAG, quoted_etag),
            (header::CACHE_CONTROL, "no-cache".to_string()),
            (header::ACCEPT_RANGES, "bytes".to_string()),
            (header::CONTENT_LENGTH, total.to_string()),
        ],
        bytes,
    )
        .into_response()
}

/// `GET /api/image_index/download`: listing of the current picture index generation +
/// `printings.tsv.gz` for standalone clients (`mtg-scanner-android`). Requires `X-Station-Token`.
pub async fn image_index_download(
    State(st): State<AppState>,
    headers: axum::http::HeaderMap,
) -> axum::response::Response {
    use axum::http::StatusCode;
    if !verify_station_token(&st, &headers) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "success": false, "message": "Wrong or missing station token" })),
        )
            .into_response();
    }
    let Some((manifest, folder)) = load_download_manifest(&st) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "success": false, "message": "This server has no picture index (Admin > Card Data & Prices)" })),
        )
            .into_response();
    };
    if !safe_single_filename(&manifest.hashes) || !safe_single_filename(&manifest.ids) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "success": false, "message": "Invalid manifest file names" })),
        )
            .into_response();
    }
    let hashes_size = std::fs::metadata(folder.join(&manifest.hashes))
        .map(|m| m.len())
        .unwrap_or(0);
    let ids_size = std::fs::metadata(folder.join(&manifest.ids))
        .map(|m| m.len())
        .unwrap_or(0);

    let st_clone = st.clone();
    let folder_clone = folder.clone();
    let gen = manifest.generation.clone();
    let table_res = tokio::task::spawn_blocking(move || {
        let Some((m, _)) = load_download_manifest(&st_clone) else {
            return Err("index unavailable".into());
        };
        build_or_cached_printings_table(&st_clone, &m, &folder_clone)
    })
    .await;
    let (table_bytes, table_sha) = match table_res {
        Ok(Ok(pair)) => pair,
        _ => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "success": false, "message": "Failed to build printings table" })),
            )
                .into_response();
        }
    };

    let build = st.index_updater.status();
    let cat = st.catalog_updater.status();

    let backs_json = manifest.backs.as_ref().and_then(|bm| {
        if !safe_single_filename(&bm.hashes) || !safe_single_filename(&bm.ids) {
            return None;
        }
        let bh_size = std::fs::metadata(folder.join(&bm.hashes)).ok()?.len();
        let bi_size = std::fs::metadata(folder.join(&bm.ids)).ok()?.len();
        Some(json!({
            "count": bm.count,
            "generation": manifest.generation,
            "hashes_sha256": bm.hashes_sha256,
            "ids_sha256": bm.ids_sha256,
            "files": [
                {
                    "kind": "back_hashes",
                    "bytes": bh_size,
                    "sha256": bm.hashes_sha256,
                    "url": format!("/api/image_index/download/back_hashes?generation={}", manifest.generation),
                },
                {
                    "kind": "back_ids",
                    "bytes": bi_size,
                    "sha256": bm.ids_sha256,
                    "url": format!("/api/image_index/download/back_ids?generation={}", manifest.generation),
                }
            ]
        }))
    });

    let shields_json = load_shields_download_manifest(&folder).and_then(|sm| {
        let p_size = std::fs::metadata(folder.join(&sm.patches)).ok()?.len();
        let i_size = std::fs::metadata(folder.join(&sm.ids)).ok()?.len();
        let sgen = if sm.generation.is_empty() { sm.patches_sha256.chars().take(16).collect::<String>() } else { sm.generation.clone() };
        Some(json!({
            "descriptor": sm.descriptor,
            "generation": sgen,
            "count": sm.count,
            "width": sm.width,
            "height": sm.height,
            "built": sm.built,
            "patches_sha256": sm.patches_sha256,
            "ids_sha256": sm.ids_sha256,
            "files": [
                {
                    "kind": "shields",
                    "bytes": p_size,
                    "sha256": sm.patches_sha256,
                    "url": format!("/api/image_index/download/shields?generation={sgen}"),
                },
                {
                    "kind": "shields_ids",
                    "bytes": i_size,
                    "sha256": sm.ids_sha256,
                    "url": format!("/api/image_index/download/shields_ids?generation={sgen}"),
                }
            ]
        }))
    });

    let ft_json = load_ft_download_manifest(&folder).and_then(|fm| {
        let v_size = std::fs::metadata(folder.join(&fm.vectors)).ok()?.len();
        let i_size = std::fs::metadata(folder.join(&fm.ids)).ok()?.len();
        let fgen = if fm.generation.is_empty() { fm.vectors_sha256.chars().take(16).collect::<String>() } else { fm.generation.clone() };
        let mut ft_files = vec![
            json!({
                "kind": "ft_vecs",
                "bytes": v_size,
                "sha256": fm.vectors_sha256,
                "url": format!("/api/image_index/download/ft_vecs?generation={fgen}"),
            }),
            json!({
                "kind": "ft_ids",
                "bytes": i_size,
                "sha256": fm.ids_sha256,
                "url": format!("/api/image_index/download/ft_ids?generation={fgen}"),
            }),
        ];
        let mut model_sha = None;
        if let Some((_, m_len, m_sha)) = ft_model_info() {
            ft_files.push(json!({
                "kind": "ft_model",
                "bytes": m_len,
                "sha256": m_sha,
                "url": format!("/api/image_index/download/ft_model?version={m_sha}"),
            }));
            model_sha = Some(m_sha);
        }
        Some(json!({
            "descriptor": fm.descriptor,
            "generation": fgen,
            "count": fm.count,
            "dim": fm.dim,
            "scale": fm.scale,
            "built": fm.built,
            "vectors_sha256": fm.vectors_sha256,
            "ids_sha256": fm.ids_sha256,
            "model_sha256": model_sha,
            "files": ft_files,
        }))
    });

    let mut payload = json!({
        "success": true,
        "descriptor": manifest.descriptor,
        "generation": gen,
        "count": manifest.count,
        "hash_bytes": manifest.hash_bytes,
        "built": manifest.built,
        "building": {
            "running": build.running,
            "done": build.done,
            "total": build.total,
        },
        "card_data_updating": cat.running,
        "files": [
            {
                "kind": "hashes",
                "bytes": hashes_size,
                "sha256": manifest.hashes_sha256,
                "url": format!("/api/image_index/download/hashes?generation={}", manifest.generation),
            },
            {
                "kind": "ids",
                "bytes": ids_size,
                "sha256": manifest.ids_sha256,
                "url": format!("/api/image_index/download/ids?generation={}", manifest.generation),
            },
            {
                "kind": "printings",
                "bytes": table_bytes.len(),
                "sha256": table_sha,
                "url": format!("/api/image_index/download/printings?generation={}&version={}", manifest.generation, table_sha),
            }
        ]
    });
    if let Some(b) = backs_json {
        payload["backs"] = b;
    }
    if let Some(s) = shields_json {
        payload["shields"] = s;
    }
    if let Some(f) = ft_json {
        payload["ft"] = f;
    }
    Json(payload).into_response()
}

/// `GET /api/image_index/download/{kind}`: serve `hashes`, `ids`, `printings`, `back_hashes`,
/// `back_ids`, `shields`, `shields_ids`, `ft_vecs`, `ft_ids`, or `ft_model` of the current
/// generation, with Range resume + ETag + 409 stale-generation protection.
pub async fn image_index_download_file(
    State(st): State<AppState>,
    headers: axum::http::HeaderMap,
    Path(kind): Path<String>,
    Query(query): Query<IndexDownloadFileQuery>,
) -> axum::response::Response {
    use axum::http::StatusCode;
    if !verify_station_token(&st, &headers) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "success": false, "message": "Wrong or missing station token" })),
        )
            .into_response();
    }
    if !matches!(
        kind.as_str(),
        "hashes" | "ids" | "printings" | "back_hashes" | "back_ids" | "shields" | "shields_ids" | "ft_vecs" | "ft_ids" | "ft_model"
    ) {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "success": false, "message": "No such file" })),
        )
            .into_response();
    }
    if kind == "ft_model" {
        let Some((path, _, sha)) = ft_model_info() else {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "success": false, "message": "This server has no ft_net.onnx model" })),
            )
                .into_response();
        };
        if let Some(ver) = query.version.as_deref() {
            if ver != sha {
                return (
                    StatusCode::CONFLICT,
                    Json(json!({ "success": false, "message": "The model changed - ask for /api/image_index/download again", "version": sha })),
                )
                    .into_response();
            }
        }
        let Ok(bytes) = std::fs::read(&path) else {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "success": false, "message": "Model file missing" })),
            )
                .into_response();
        };
        return serve_resumable_bytes(bytes, "application/octet-stream", "ft_net.onnx", &sha, &headers);
    }

    let Some((manifest, folder)) = load_download_manifest(&st) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "success": false, "message": "This server has no picture index" })),
        )
            .into_response();
    };

    if matches!(kind.as_str(), "shields" | "shields_ids") {
        let Some(sm) = load_shields_download_manifest(&folder) else {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "success": false, "message": "This server has no shield index" })),
            )
                .into_response();
        };
        let sgen = if sm.generation.is_empty() { sm.patches_sha256.chars().take(16).collect::<String>() } else { sm.generation.clone() };
        if query.generation.as_deref() != Some(sgen.as_str()) {
            return (
                StatusCode::CONFLICT,
                Json(json!({ "success": false, "message": "The shield index changed - ask for /api/image_index/download again", "generation": sgen })),
            )
                .into_response();
        }
        let (name, sha) = if kind == "shields" { (&sm.patches, &sm.patches_sha256) } else { (&sm.ids, &sm.ids_sha256) };
        let Ok(bytes) = std::fs::read(folder.join(name)) else {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "success": false, "message": "Shield index file missing" })),
            )
                .into_response();
        };
        return serve_resumable_bytes(bytes, "application/octet-stream", name, sha, &headers);
    }

    if matches!(kind.as_str(), "ft_vecs" | "ft_ids") {
        let Some(fm) = load_ft_download_manifest(&folder) else {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "success": false, "message": "This server has no ft embedding index" })),
            )
                .into_response();
        };
        let fgen = if fm.generation.is_empty() { fm.vectors_sha256.chars().take(16).collect::<String>() } else { fm.generation.clone() };
        if query.generation.as_deref() != Some(fgen.as_str()) {
            return (
                StatusCode::CONFLICT,
                Json(json!({ "success": false, "message": "The ft index changed - ask for /api/image_index/download again", "generation": fgen })),
            )
                .into_response();
        }
        let (name, sha) = if kind == "ft_vecs" { (&fm.vectors, &fm.vectors_sha256) } else { (&fm.ids, &fm.ids_sha256) };
        let Ok(bytes) = std::fs::read(folder.join(name)) else {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "success": false, "message": "ft index file missing" })),
            )
                .into_response();
        };
        return serve_resumable_bytes(bytes, "application/octet-stream", name, sha, &headers);
    }

    if query.generation.as_deref() != Some(manifest.generation.as_str()) {
        return (
            StatusCode::CONFLICT,
            Json(json!({
                "success": false,
                "message": "The index was rebuilt - ask for /api/image_index/download again",
                "generation": manifest.generation,
            })),
        )
            .into_response();
    }
    if matches!(kind.as_str(), "back_hashes" | "back_ids") {
        let Some(ref bm) = manifest.backs else {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "success": false, "message": "This index has no back-face hashes" })),
            )
                .into_response();
        };
        let (name, sha) = if kind == "back_hashes" { (&bm.hashes, &bm.hashes_sha256) } else { (&bm.ids, &bm.ids_sha256) };
        if !safe_single_filename(name) {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "success": false, "message": "No such file" })),
            )
                .into_response();
        }
        let Ok(bytes) = std::fs::read(folder.join(name)) else {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "success": false, "message": "Back-face index file missing" })),
            )
                .into_response();
        };
        return serve_resumable_bytes(bytes, "application/octet-stream", name, sha, &headers);
    }
    if kind == "printings" {
        let st_clone = st.clone();
        let folder_clone = folder.clone();
        let table_res = tokio::task::spawn_blocking(move || {
            let Some((m, _)) = load_download_manifest(&st_clone) else {
                return Err("index unavailable".into());
            };
            build_or_cached_printings_table(&st_clone, &m, &folder_clone)
        })
        .await;
        let Ok(Ok((bytes, sha))) = table_res else {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "success": false, "message": "Failed to build printings table" })),
            )
                .into_response();
        };
        if query.version.as_deref() != Some(sha.as_str()) {
            return (
                StatusCode::CONFLICT,
                Json(json!({
                    "success": false,
                    "message": "The printings table changed - ask for /api/image_index/download again",
                    "version": sha,
                })),
            )
                .into_response();
        }
        return serve_resumable_bytes(bytes, "application/gzip", "printings.tsv.gz", &sha, &headers);
    }

    let (name, sha) = if kind == "hashes" {
        (&manifest.hashes, &manifest.hashes_sha256)
    } else {
        (&manifest.ids, &manifest.ids_sha256)
    };
    if !safe_single_filename(name) {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "success": false, "message": "No such file" })),
        )
            .into_response();
    }
    let Ok(bytes) = std::fs::read(folder.join(name)) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "success": false, "message": "Index file missing" })),
        )
            .into_response();
    };
    serve_resumable_bytes(bytes, "application/octet-stream", name, sha, &headers)
}
