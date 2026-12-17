use crate::arena;
use crate::auth::{ApiError, AuthUser};
use crate::collection_db::{
    CollectionDb, CreateDeckInput, UpdateDeckInput, UpsertDeckCardInput,
};
use crate::precons;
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

#[derive(Debug, Deserialize, Default)]
pub struct DeckIdeasQuery {
    pub kind: Option<String>,
    pub format: Option<String>,
    pub q: Option<String>,
}

pub async fn deck_ideas(
    State(st): State<AppState>,
    auth: AuthUser,
    Query(query): Query<DeckIdeasQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let kind = query.kind.as_deref().unwrap_or("paper");
    let is_arena = kind.eq_ignore_ascii_case("arena");
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let owned_map = if is_arena {
        arena::arena_owned_by_name(&auth.store.arena_inventory_db())
    } else {
        let mut map = std::collections::HashMap::new();
        if let Ok(mut stmt) = cdb.conn().prepare(
            "SELECT LOWER(card_name), SUM(quantity) FROM inventory GROUP BY LOWER(card_name)",
        ) {
            if let Ok(rows) =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            {
                for (name, qty) in rows.flatten() {
                    map.insert(name, qty);
                }
            }
        }
        map
    };
    let catalog = precons::load_precon_catalog(&st.data_dir);
    let scored = precons::score_precons(
        &catalog,
        &owned_map,
        &st.cards_db,
        is_arena,
        query.format.as_deref(),
        query.q.as_deref(),
    );
    Ok(Json(json!({
        "success": true,
        "kind": if is_arena { "arena" } else { "paper" },
        "count": scored.len(),
        "ideas": scored,
    })))
}

#[derive(Debug, Deserialize)]
pub struct FromPreconReq {
    pub precon_id: String,
    pub kind: Option<String>,
    pub name: Option<String>,
}

pub async fn create_deck_from_precon(
    State(st): State<AppState>,
    auth: AuthUser,
    Json(req): Json<FromPreconReq>,
) -> Result<impl IntoResponse, ApiError> {
    let catalog = precons::load_precon_catalog(&st.data_dir);
    let precon = catalog
        .into_iter()
        .find(|p| p.id == req.precon_id)
        .ok_or_else(|| ApiError::not_found("Precon deck not found"))?;
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let deck_name = req
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&precon.name)
        .to_string();
    let deck = cdb.create_deck(&CreateDeckInput {
        game: Some("mtg".into()),
        name: deck_name,
        format: Some(precon.format.clone()),
        notes: Some(precon.description.clone()),
        kind: req.kind.clone(),
        exact_set: Some(false),
    })?;
    for c in &precon.cards {
        let _ = cdb.upsert_deck_card(
            deck.id,
            &UpsertDeckCardInput {
                card_id: None,
                card_name: c.name.clone(),
                quantity: Some(c.quantity),
                board: Some(c.board.clone()),
            },
            &st.cards_db,
        );
    }
    let arena_path = auth.store.arena_inventory_db();
    let detail = cdb
        .get_deck_detail_with_arena(deck.id, &st.cards_db, Some(&arena_path), true)?
        .ok_or_else(|| ApiError::not_found("Deck not found"))?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "success": true, "deck": deck, "detail": detail })),
    ))
}
