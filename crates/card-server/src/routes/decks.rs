use crate::auth::{ApiError, AuthUser};
use crate::collection_db::{
    CollectionDb, CreateDeckInput, UpdateDeckInput, UpsertDeckCardInput,
};
use crate::state::AppState;
use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;
use serde_json::json;

#[derive(Debug, Deserialize)]
pub struct DecksQuery {
    pub kind: Option<String>,
}

pub async fn list_decks(
    State(st): State<AppState>,
    auth: AuthUser,
    Query(query): Query<DecksQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let arena_path = auth.store.arena_inventory_db();
    let decks = cdb.list_decks_enriched(
        query.kind.as_deref(),
        &st.cards_db,
        Some(&arena_path),
        true,
    )?;
    Ok(Json(json!({ "success": true, "decks": decks })))
}

pub async fn create_deck(
    auth: AuthUser,
    Json(input): Json<CreateDeckInput>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let deck = cdb.create_deck(&input)?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "success": true, "deck": deck })),
    ))
}

pub async fn get_deck(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(deck_id): Path<i64>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let arena_path = auth.store.arena_inventory_db();
    let detail = cdb
        .get_deck_detail_with_arena(deck_id, &st.cards_db, Some(&arena_path), true)?
        .ok_or_else(|| ApiError::not_found("Deck not found"))?;
    Ok(Json(json!({ "success": true, "detail": detail })))
}

pub async fn update_deck(
    auth: AuthUser,
    Path(deck_id): Path<i64>,
    Json(input): Json<UpdateDeckInput>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let deck = cdb.update_deck(deck_id, &input)?;
    Ok(Json(json!({ "success": true, "deck": deck })))
}

pub async fn delete_deck(
    auth: AuthUser,
    Path(deck_id): Path<i64>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    cdb.delete_deck(deck_id)?;
    Ok(Json(json!({ "success": true })))
}

pub async fn upsert_deck_card(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(deck_id): Path<i64>,
    Json(input): Json<UpsertDeckCardInput>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let detail = cdb.upsert_deck_card(deck_id, &input, &st.cards_db)?;
    Ok(Json(json!({ "success": true, "detail": detail })))
}

pub async fn remove_deck_card(
    auth: AuthUser,
    Path((deck_id, entry_id)): Path<(i64, i64)>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    cdb.remove_deck_card(deck_id, entry_id)?;
    Ok(Json(json!({ "success": true })))
}

pub async fn duplicate_deck(
    auth: AuthUser,
    Path(deck_id): Path<i64>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let deck = cdb.duplicate_deck(deck_id)?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "success": true, "deck": deck })),
    ))
}

#[derive(Debug, Deserialize)]
pub struct ImportDeckReq {
    pub text: String,
}

pub async fn import_deck_cards(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(deck_id): Path<i64>,
    Json(req): Json<ImportDeckReq>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let (added, detail) = cdb.import_decklist_text(deck_id, &req.text, &st.cards_db)?;
    Ok(Json(json!({ "success": true, "added": added, "detail": detail })))
}

#[derive(Debug, Deserialize)]
pub struct DeckExportQuery {
    pub kind: Option<String>,
}

pub async fn export_deck(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(deck_id): Path<i64>,
    Query(query): Query<DeckExportQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let kind = query.kind.as_deref().unwrap_or("text");
    let (filename, text) = cdb.export_deck_text(deck_id, kind, &st.cards_db)?;
    Ok((
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{filename}\""),
            ),
        ],
        text,
    ))
}
