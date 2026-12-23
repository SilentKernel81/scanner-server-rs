pub mod arena;
pub mod auth;
pub mod backups;
pub mod capture_answer;
pub mod card_csv;
pub mod card_search;
pub mod cards_db;
pub mod collection_db;
pub mod db;
pub mod files;
pub mod identify;
pub mod instance;
pub mod legality;
pub mod maintenance;
pub mod others;
pub mod pending;
pub mod precons;
pub mod program;
pub mod origin;
pub mod recommendations;
pub mod support;
pub mod deck_ideas;
pub mod prices;
pub mod reading;
pub mod routes;
pub mod scryfall;
pub mod server_backup;
pub mod state;
pub mod station_hub;
pub mod trades;
pub mod user_store;
pub mod vision_ai;
pub mod web;

use axum::extract::State;
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use serde_json::json;
use state::AppState;

async fn health(State(st): State<AppState>) -> Json<serde_json::Value> {
    let ort_found = card_cv::ort_loader::find_ort_dylib().is_some();
    let ocr_bundle = card_ocr::find_bundle(None).is_some();
    let rh = st.reading.health();
    Json(json!({
        "status": "ok",
        "server": "card-server-rs",
        "ort_available": ort_found,
        "ocr_bundle_available": ocr_bundle,
        "image_index_count": rh.image_index_count,
        "image_index_backs": rh.image_index_backs,
        "missing_from_index": rh.missing_from_index,
        "index_covers_catalog": rh.index_covers_catalog,
        "shield_index_count": rh.shield_index_count,
        "foil_net_available": rh.foil_net_available,
        "ft_index_count": rh.ft_index_count,
        "ft_net_available": rh.ft_net_available,
        "pending_captures": st.db.pending_capture_count(),
    }))
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/", get(web::app_page::index_page))
        .route("/scan/{id}", get(web::app_page::legacy_scan_redirect))
        .route("/assets/app.css", get(web::app_page::app_css))
        .route("/assets/favicon.svg", get(web::app_page::favicon_svg))
        .route("/favicon.ico", get(web::app_page::favicon_ico))
        .route("/assets/app.js", get(web::app_page::app_js))
        .route("/assets/share.js", get(web::app_page::share_js))
        .route("/api/health", get(health))
        // Engine.IO / Socket.IO WebSocket for camera stations (/station namespace)
        .route("/socket.io/", get(station_hub::socketio_ws))
        .route("/socket.io", get(station_hub::socketio_ws))
        // Per-user live events (SSE)
        .route("/api/events", get(routes::events::user_events_sse))
        // Auth & login UI
        .route("/login", get(web::auth_pages::login_page))
        .route("/api/auth/status", get(routes::auth::status))
        .route("/api/auth/bootstrap", post(routes::auth::bootstrap))
        .route("/api/auth/login", post(routes::auth::login))
        .route("/api/auth/logout", post(routes::auth::logout))
        .route("/api/auth/password", post(routes::auth::change_password))
        .route(
            "/api/api-tokens",
            get(routes::auth::list_api_tokens).post(routes::auth::create_api_token),
        )
        .route(
            "/api/api-tokens/{id}",
            delete(routes::auth::revoke_api_token),
        )
        // Admin user management & Scryfall catalog sync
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
        .route(
            "/api/admin/catalog/status",
            get(routes::cards::admin_catalog_status),
        )
        .route(
            "/api/admin/catalog/update",
            post(routes::cards::admin_catalog_update),
        )
        .route(
            "/api/admin/index/status",
            get(routes::cards::admin_index_status),
        )
        .route(
            "/api/admin/index/update",
            post(routes::cards::admin_index_update),
        )
        .route(
            "/api/admin/index/export",
            get(routes::cards::admin_index_export),
        )
        .route(
            "/api/admin/index/backup",
            get(routes::cards::admin_index_backup),
        )
        .route(
            "/api/admin/index/import",
            post(routes::cards::admin_index_import).layer(axum::extract::DefaultBodyLimit::max(
                routes::cards::MAX_INDEX_UPLOAD_BYTES,
            )),
        )
        // Price sources, MTGJSON shop/buylist prices, and Auto-Schedules
        .route("/api/prices/source", get(routes::cards::get_price_source))
        .route(
            "/api/admin/prices/source",
            post(routes::cards::admin_set_price_source),
        )
        .route(
            "/api/admin/prices/update",
            post(routes::cards::admin_update_prices),
        )
        .route(
            "/api/admin/schedules",
            get(routes::cards::admin_get_schedules).patch(routes::cards::admin_update_schedules),
        )
        .route(
            "/api/admin/reading-config",
            get(routes::cards::admin_get_reading_config)
                .patch(routes::cards::admin_update_reading_config),
        )
        .route(
            "/api/admin/storage",
            get(routes::cards::admin_storage_stats),
        )
        .route(
            "/api/admin/storage/cleanup",
            post(routes::cards::admin_storage_cleanup),
        )
        .route(
            "/api/admin/server-backup",
            get(routes::cards::admin_server_backup),
        )
        .route("/api/program", get(routes::program::status))
        .route("/api/program/quit", post(routes::program::quit))
        .route("/api/program/restart", post(routes::program::restart))
        .route("/api/program/network-access", post(routes::program::network_access))
        .route("/api/admin/support", get(routes::cards::admin_support_preview))
        .route("/api/admin/support/bundle", get(routes::cards::admin_support_bundle))
        .route(
            "/api/admin/backups/all",
            post(routes::cards::admin_backup_all),
        )
        .route(
            "/api/admin/diagnostics",
            get(routes::cards::admin_diagnostics),
        )
        // Shared Scryfall card catalog
        .route("/api/cards/search", get(routes::cards::search_cards))
        .route("/api/cards/deck-search", get(routes::cards::deck_search))
        .route("/api/cards/treatments", get(routes::cards::card_treatments))
        .route("/api/cards/printings", get(routes::cards::card_printings))
        .route("/api/cards/stats", get(routes::cards::catalog_stats))
        .route("/api/cards/{id}", get(routes::cards::get_card))
        // Per-user Collection & Backups (strictly isolated via AuthUser)
        .route(
            "/api/collection",
            get(routes::collection::list_collection).post(routes::collection::add_item),
        )
        .route(
            "/api/collection/stats",
            get(routes::collection::collection_stats),
        )
        .route(
            "/api/collection/bulk",
            post(routes::collection::bulk_collection),
        )
        .route(
            "/api/collection/export",
            get(routes::collection::export_collection),
        )
        .route(
            "/api/collection/import",
            post(routes::collection::import_collection),
        )
        .route("/api/arena", get(routes::collection::arena_status))
        .route(
            "/api/arena/import",
            // two files of up to 20 MB each (axum's default limit is 2 MB)
            post(routes::collection::arena_import).layer(axum::extract::DefaultBodyLimit::max(48 * 1024 * 1024)),
        )
        .route(
            "/api/collection/{id}",
            patch(routes::collection::update_item).delete(routes::collection::delete_item),
        )
        .route(
            "/api/collection/{id}/scans",
            get(routes::collection::entry_scans),
        )
        .route(
            "/api/collection/{id}/to-review",
            post(routes::collection::entry_to_review),
        )
        .route(
            "/api/collection/batches",
            get(routes::collection::list_batches),
        )
        .route(
            "/api/collection/batches/{batch}",
            delete(routes::collection::remove_batch),
        )
        .route(
            "/api/collection/captures/{file}",
            get(routes::collection::get_capture_image),
        )
        .route(
            "/api/backups",
            get(routes::backups::list_backups).post(routes::backups::create_backup),
        )
        .route(
            "/api/backups/upload",
            post(routes::backups::upload_backup).layer(axum::extract::DefaultBodyLimit::max(
                backups::UPLOAD_MAX_BYTES as usize,
            )),
        )
        .route(
            "/api/backups/{id}/download",
            get(routes::backups::download_backup),
        )
        .route(
            "/api/backups/{id}/restore",
            post(routes::backups::restore_backup),
        )
        .route("/api/backups/{id}", delete(routes::backups::delete_backup))
        // Per-user Trades & Spare-Card Finder
        .route(
            "/api/trades",
            get(routes::trades::list_trades).post(routes::trades::add_to_trade),
        )
        .route("/api/trades/spares", get(routes::trades::find_spares))
        .route(
            "/api/trades/{id}",
            put(routes::trades::rename_trade).delete(routes::trades::delete_trade),
        )
        .route(
            "/api/trades/{id}/cards/{inventory_id}",
            put(routes::trades::set_trade_card_qty),
        )
        .route(
            "/api/trades/{id}/confirm",
            post(routes::trades::confirm_trade),
        )
        .route(
            "/api/trades/{id}/export",
            get(routes::trades::export_trade_csv),
        )
        .route(
            "/api/trades/{id}/export/{fmt}",
            get(routes::others::export_trade),
        )
        .route(
            "/api/trades/{id}/receives/{row}",
            put(routes::others::set_receive_quantity),
        )
        // Other people's collections and the buy list (others.db; never the collection)
        .route("/api/others", get(routes::others::list))
        .route(
            "/api/others/import",
            post(routes::others::import).layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024)),
        )
        .route("/api/others/{id}", delete(routes::others::delete))
        .route("/api/others/{id}/cards", get(routes::others::cards))
        .route("/api/others/{id}/receive", post(routes::others::receive))
        .route("/api/others/{id}/buy", post(routes::others::buy))
        .route(
            "/api/buy_list",
            get(routes::others::buy_list).delete(routes::others::clear_buy_list),
        )
        .route("/api/buy_list/{row}", put(routes::others::set_buy_quantity))
        .route("/api/buy_list/export/{fmt}", get(routes::others::export_buy_list))
        // Per-user Decks (strictly isolated via AuthUser)
        .route(
            "/api/decks",
            get(routes::decks::list_decks).post(routes::decks::create_deck),
        )
        .route("/api/decks/ideas", get(routes::decks::deck_ideas))
        .route(
            "/api/decks/ideas/{kind}",
            get(routes::decks::ideas_run_state).post(routes::decks::ideas_run_start),
        )
        .route("/api/decks/popular", get(routes::decks::popular_decks))
        .route("/api/decks/{id}/suggestions", get(routes::decks::deck_suggestions))
        .route("/api/decks/{id}/arena", get(routes::decks::deck_arena))
        .route("/api/precons", get(routes::decks::precons_list))
        .route("/api/precons/{file}", get(routes::decks::precon_view))
        .route("/api/precons/{file}/own", post(routes::decks::precon_own))
        .route(
            "/api/decks/from-precon",
            post(routes::decks::create_deck_from_precon),
        )
        .route(
            "/api/decks/{id}",
            get(routes::decks::get_deck)
                .patch(routes::decks::update_deck)
                .delete(routes::decks::delete_deck),
        )
        .route(
            "/api/decks/{id}/cards",
            post(routes::decks::upsert_deck_card),
        )
        .route(
            "/api/decks/{id}/cards/{entry_id}",
            delete(routes::decks::remove_deck_card),
        )
        .route(
            "/api/decks/{id}/duplicate",
            post(routes::decks::duplicate_deck),
        )
        .route(
            "/api/decks/{id}/import",
            post(routes::decks::import_deck_cards),
        )
        .route("/api/decks/{id}/export", get(routes::decks::export_deck))
        // Share links (owner CRUD + public read-only GET routes)
        .route(
            "/api/shares",
            get(routes::shares::list_shares).post(routes::shares::create_share),
        )
        .route("/api/shares/{token}", delete(routes::shares::revoke_share))
        .route("/share/{token}", get(routes::shares::share_page))
        .route("/api/share/{token}/info", get(routes::shares::share_info))
        .route(
            "/api/share/{token}/collection",
            get(routes::shares::share_collection),
        )
        .route(
            "/api/share/{token}/captures/{file}",
            get(routes::shares::share_capture),
        )
        .route(
            "/api/share/{token}/decks",
            get(routes::shares::share_decks),
        )
        .route(
            "/api/share/{token}/decks/{deck_id}",
            get(routes::shares::share_deck_detail),
        )
        // Personal & shared stations + tokens + live MJPEG + capture uploads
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
            "/api/stations/{id}/status",
            get(routes::stations::station_status),
        )
        .route(
            "/api/stations/{id}",
            patch(routes::stations::rename_station).delete(routes::stations::forget_station),
        )
        .route(
            "/api/stations/{id}/claim",
            post(routes::stations::claim_station),
        )
        .route(
            "/api/stations/{id}/release",
            post(routes::stations::release_station),
        )
        .route(
            "/api/stations/{id}/command",
            post(routes::stations::station_command),
        )
        .route(
            "/api/stations/{id}/set",
            post(routes::stations::station_set),
        )
        .route(
            "/api/stations/{id}/auto-capture",
            post(routes::stations::set_auto_capture),
        )
        // Per-user Scanning: Staging Tray, Undo, Manual Upload, Review Queue & Vision AI
        .route("/api/scan/state", get(routes::scan::get_scan_state))
        .route("/api/scan/telemetry", get(routes::scan::get_scan_telemetry))
        .route("/api/scan/prefs", patch(routes::scan::update_scan_prefs))
        .route("/api/scan/upload", post(routes::scan::upload_manual_scan))
        .route("/api/scan/webcam", post(routes::scan::upload_webcam_scan))
        .route(
            "/api/scan/tray/to-collection",
            get(routes::scan::tray_to_collection_info),
        )
        .route("/api/scan/tray/commit", post(routes::scan::commit_tray))
        .route("/api/scan/tray/undo", post(routes::scan::undo_last_scan))
        .route("/api/scan/tray/clear", post(routes::scan::clear_tray))
        .route(
            "/api/scan/tray/{id}",
            patch(routes::scan::update_tray_item).delete(routes::scan::delete_tray_item),
        )
        .route(
            "/api/scan/tray/{id}/to-review",
            post(routes::scan::tray_item_to_review),
        )
        .route(
            "/api/review/{id}/approve",
            post(routes::scan::approve_review),
        )
        .route("/api/review/undo", post(routes::scan::undo_review_approval))
        .route("/api/review/{id}/ai", post(routes::scan::review_ai))
        .route(
            "/api/review/{id}/candidates",
            get(routes::scan::review_candidates),
        )
        .route("/api/review/{id}", delete(routes::scan::discard_review))
        .route(
            "/api/admin/vision-ai",
            get(routes::scan::admin_get_vision_ai).patch(routes::scan::admin_update_vision_ai),
        )
        .route(
            "/api/admin/vision-ai/models",
            get(routes::scan::admin_list_vision_ai_models),
        )
        .route(
            "/api/admin/vision-ai/test",
            post(routes::scan::admin_test_vision_ai),
        )
        .route(
            "/api/admin/reading/report",
            get(routes::scan::admin_reading_report),
        )
        .route(
            "/api/stations/{id}/video_feed",
            get(routes::stations::video_feed),
        )
        .route(
            "/api/stations/{id}/captures",
            // A capture can carry the card (quality 95), the foil marker's crop and, with debug frames
            // on, the whole camera frame: well over the 2 MB default, which refused it for good
            post(routes::stations::upload_capture).layer(axum::extract::DefaultBodyLimit::max(32 * 1024 * 1024)),
        )
        .route(
            "/api/stations/{id}/captures/{number}",
            get(routes::stations::probe_capture),
        )
        .route(
            "/api/stations/{id}/captures/{number}/sync",
            get(routes::stations::sync_capture).delete(routes::stations::sync_capture),
        )
        .route(
            "/api/stations/{id}/undo",
            post(routes::stations::undo_station_capture),
        )
        // Android standalone picture index download (station-token authenticated, resumable)
        .route(
            "/api/image_index/download",
            get(routes::cards::image_index_download),
        )
        .route(
            "/api/image_index/download/{kind}",
            get(routes::cards::image_index_download_file),
        )
        .route(
            "/api/admin/stations/{id}/owner",
            patch(routes::stations::set_station_owner),
        )
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            maintenance::write_gate,
        ))
        // Outermost: a page of another origin is refused before anything else runs
        .layer(axum::middleware::from_fn(auth::secure_cookie_over_https))
        .layer(axum::middleware::from_fn(origin::reject_other_sites))
        .with_state(state)
}
