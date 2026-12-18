use crate::auth::{generate_token, ApiError, AuthUser, ShareAccess};
use crate::collection_db::{CollectionDb, InventoryFilter};
use crate::db::{now_unix, Role, ShareScope};
use crate::routes::collection::CollectionQuery;
use crate::state::AppState;
use crate::web::auth_pages;
use axum::extract::{Path, Query, State};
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
    /// Show the photos of scanned cards (default off)
    pub show_scans: Option<bool>,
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
    let show_scans = req.show_scans.unwrap_or(false);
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
        show_scans,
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

/// Public read-only HTML browser for a shared collection/decks link.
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
        "show_scans": share.share.show_scans && share.share.scope.allows_collection(),
        "expires_at": share.share.expires_at,
    }))
}

/// Public read-only collection endpoint (strictly enforces `allows_collection`, `show_prices`, `show_locations`).
pub async fn share_collection(
    State(st): State<AppState>,
    share: ShareAccess,
    Query(query): Query<CollectionQuery>,
) -> Result<impl IntoResponse, ApiError> {
    if !share.share.scope.allows_collection() {
        return Err(ApiError::forbidden(
            "This share link does not include the collection",
        ));
    }
    let area = query.area.clone().unwrap_or_else(|| "paper".to_string());
    let cdb = CollectionDb::open(&share.owner_store.collection_db())?;
    let filter: InventoryFilter = query.into();
    if area.eq_ignore_ascii_case("arena") {
        let arena_path = share.owner_store.arena_inventory_db();
        let (items, total) =
            crate::arena::list_arena_inventory(&arena_path, &cdb, &st.cards_db, &filter)?;
        let summary = crate::arena::read_arena_summary(&arena_path);
        return Ok(Json(json!({
            "success": true,
            "read_only": true,
            "area": "arena",
            "owner": share.owner.display_name,
            "total": total,
            "items": items,
            "arena": summary,
        })));
    }
    let (items, total) = cdb.list_inventory(
        &filter,
        &st.cards_db,
        share.share.show_prices,
        share.share.show_locations,
    )?;
    let stats = cdb.inventory_stats(share.share.show_prices, share.share.show_locations)?;
    // The newest scan of each scanned entry, when the link shows them
    let items: Vec<serde_json::Value> = if share.share.show_scans {
        let scans = cdb.newest_scans();
        items
            .into_iter()
            .map(|it| {
                let scan = scans.get(&it.id).cloned();
                let mut v = serde_json::to_value(it).unwrap_or_default();
                if let (Some(obj), Some(file)) = (v.as_object_mut(), scan) {
                    obj.insert("scan".into(), json!(file));
                }
                v
            })
            .collect()
    } else {
        items.into_iter().map(|it| serde_json::to_value(it).unwrap_or_default()).collect()
    };
    Ok(Json(json!({
        "success": true,
        "read_only": true,
        "area": "paper",
        "owner": share.owner.display_name,
        "total": total,
        "items": items,
        "stats": stats,
    })))
}

/// A photo of a scanned card in the shared collection: only when the link includes the
/// collection and its owner chose to show scans, and only a file linked to a collection entry
/// (never a review, staged or camera-frame picture). Anything else is "not found".
pub async fn share_capture(
    share: ShareAccess,
    Path((_token, file)): Path<(String, String)>,
) -> Result<impl IntoResponse, ApiError> {
    let not_found = || ApiError::not_found("Picture not found");
    if !share.share.scope.allows_collection() || !share.share.show_scans {
        return Err(not_found());
    }
    let cdb = CollectionDb::open(&share.owner_store.collection_db())?;
    if !cdb.is_collection_scan(&file) {
        return Err(not_found());
    }
    let path = share.owner_store.safe_capture_path(&file).ok_or_else(not_found)?;
    let bytes = std::fs::read(&path).map_err(|_| not_found())?;
    let mime = if file.to_ascii_lowercase().ends_with(".png") { "image/png" } else { "image/jpeg" };
    Ok(([(axum::http::header::CONTENT_TYPE, mime)], bytes))
}

/// Public read-only deck list endpoint.
pub async fn share_decks(
    State(st): State<AppState>,
    share: ShareAccess,
) -> Result<impl IntoResponse, ApiError> {
    if !share.share.scope.allows_decks() {
        return Err(ApiError::forbidden(
            "This share link does not include decks",
        ));
    }
    let cdb = CollectionDb::open(&share.owner_store.collection_db())?;
    let arena_path = share.owner_store.arena_inventory_db();
    let decks = cdb.list_decks_enriched(
        None,
        &st.cards_db,
        Some(&arena_path),
        share.share.show_prices,
    )?;
    Ok(Json(json!({
        "success": true,
        "read_only": true,
        "owner": share.owner.display_name,
        "decks": decks,
    })))
}

/// Public read-only deck detail endpoint.
pub async fn share_deck_detail(
    State(st): State<AppState>,
    share: ShareAccess,
    Path((_token, deck_id)): Path<(String, i64)>,
) -> Result<impl IntoResponse, ApiError> {
    if !share.share.scope.allows_decks() {
        return Err(ApiError::forbidden(
            "This share link does not include decks",
        ));
    }
    let cdb = CollectionDb::open(&share.owner_store.collection_db())?;
    let arena_path = share.owner_store.arena_inventory_db();
    let detail = cdb
        .get_deck_detail_with_arena(
            deck_id,
            &st.cards_db,
            Some(&arena_path),
            share.share.show_prices,
        )?
        .ok_or_else(|| ApiError::not_found("Deck not found"))?;
    Ok(Json(json!({
        "success": true,
        "read_only": true,
        "owner": share.owner.display_name,
        "detail": detail,
    })))
}
