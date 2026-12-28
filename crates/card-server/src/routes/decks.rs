use crate::arena;
use crate::auth::{ApiError, AuthUser};
use crate::collection_db::{
    CollectionDb, CreateDeckInput, UpdateDeckInput, UpsertDeckCardInput,
};
use crate::deck_ideas;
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

#[derive(Debug, Deserialize)]
pub struct CreateDeckReq {
    #[serde(default)]
    pub name: String,
    pub game: Option<String>,
    pub format: Option<String>,
    pub notes: Option<String>,
    pub kind: Option<String>,
    pub exact_set: Option<bool>,
    pub location: Option<String>,
    /// A Moxfield or Archidekt deck to start from (its name and format when none is given)
    pub url: Option<String>,
    /// EDHREC average deck commander name(s) (1 commander or 2 partners)
    pub average: Option<Vec<String>>,
}

/// A new deck, empty, from another site's deck (`url`), or from EDHREC's average deck (`average`).
/// External sites are asked before anything is written and outside the maintenance gate.
pub async fn create_deck(
    State(st): State<AppState>,
    auth: AuthUser,
    Json(req): Json<CreateDeckReq>,
) -> Result<impl IntoResponse, ApiError> {
    let avg_cmds: Vec<String> = req
        .average
        .clone()
        .unwrap_or_default()
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let site = if !avg_cmds.is_empty() {
        let entries = st
            .recommend
            .average_deck(&avg_cmds)
            .await?
            .ok_or_else(|| {
                ApiError::not_found(format!(
                    "EDHREC has no average deck for {}",
                    avg_cmds.join(" // ")
                ))
            })?;
        Some(crate::recommendations::SiteDeck {
            name: format!("{} (EDHREC Average)", avg_cmds.join(" / ")),
            format: Some("commander".into()),
            entries,
        })
    } else {
        match req.url.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
            Some(url) => Some(st.recommend.deck_from_url(url).await?),
            None => None,
        }
    };
    let format = match (&site, req.format.as_deref().map(str::trim).filter(|f| !f.is_empty())) {
        (_, Some(f)) => f.to_ascii_lowercase(),
        (Some(site), None) => deck_ideas::deck_format_for(site.format.as_deref(), &site.entries),
        (None, None) => "commander".into(),
    };
    let name = match (req.name.trim(), &site) {
        ("", Some(site)) => {
            // The site's name, cut to 80 bytes on a character boundary
            let mut n = site.name.trim().to_string();
            while n.len() > 80 {
                n.pop();
            }
            if n.trim().is_empty() { "New deck".to_string() } else { n.trim().to_string() }
        }
        (name, _) => name.to_string(),
    };
    let (entries, unknown) = match &site {
        Some(site) => deck_ideas::resolve_entries(&st.cards_db, &site.entries, &format),
        None => (Vec::new(), Vec::new()),
    };
    if site.is_some() && entries.is_empty() {
        return Err(ApiError::bad_request("That deck has no cards"));
    }
    let _writing = crate::maintenance::writing(&st).await;
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let tx = cdb.conn().unchecked_transaction().map_err(crate::db::DbError::from)?;
    let deck = cdb.create_deck(&CreateDeckInput {
        game: req.game.clone(),
        name,
        format: Some(format),
        notes: req.notes.clone(),
        kind: req.kind.clone(),
        exact_set: req.exact_set,
        location: req.location.clone(),
    })?;
    let added = if entries.is_empty() { 0 } else { cdb.import_deck_entries(deck.id, &entries, false)? };
    tx.commit().map_err(crate::db::DbError::from)?;
    let deck = cdb.get_deck_summary(deck.id)?.unwrap_or(deck);
    Ok((
        StatusCode::CREATED,
        Json(json!({ "success": true, "deck": deck, "added": added, "unknown": unknown })),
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

#[derive(Debug, Default, Deserialize)]
pub struct DeleteDeckQuery {
    pub remove_cards: Option<bool>,
}

pub async fn delete_deck(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(deck_id): Path<i64>,
    Query(query): Query<DeleteDeckQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let _writing = crate::maintenance::writing(&st).await;
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let cards_removed = cdb.delete_deck_with_options(deck_id, query.remove_cards)?;
    Ok(Json(json!({ "success": true, "cards_removed": cards_removed })))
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
    #[serde(default)]
    pub text: String,
    /// A Moxfield or Archidekt deck instead of a pasted list
    pub url: Option<String>,
    /// Empty the deck first (from a URL only)
    #[serde(default)]
    pub replace: bool,
}

/// Cards for a deck from a pasted list, or from another site's deck (`url`: asked before
/// anything is written, outside the maintenance gate, which only the write takes).
pub async fn import_deck_cards(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(deck_id): Path<i64>,
    Json(req): Json<ImportDeckReq>,
) -> Result<impl IntoResponse, ApiError> {
    if let Some(url) = req.url.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
        let format = {
            let cdb = CollectionDb::open(&auth.store.collection_db())?;
            cdb.get_deck_summary(deck_id)?.ok_or_else(|| ApiError::not_found("Deck not found"))?.format
        };
        let site = st.recommend.deck_from_url(url).await?;
        let (entries, unknown) = deck_ideas::resolve_entries(&st.cards_db, &site.entries, &format);
        let _writing = crate::maintenance::writing(&st).await;
        let cdb = CollectionDb::open(&auth.store.collection_db())?;
        let added = cdb.import_deck_entries(deck_id, &entries, req.replace)?;
        let arena_path = auth.store.arena_inventory_db();
        let detail = cdb.get_deck_detail_with_arena(deck_id, &st.cards_db, Some(&arena_path), true)?;
        return Ok(Json(json!({ "success": true, "added": added, "unknown": unknown, "name": site.name, "detail": detail })));
    }
    let _writing = crate::maintenance::writing(&st).await;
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
    let (filename, text) = if kind.eq_ignore_ascii_case("arena") {
        // As Arena's Import button takes it: names only, cards not on Arena left out
        let detail = cdb.get_deck_detail(deck_id, &st.cards_db, false)?.ok_or_else(|| ApiError::not_found("Deck not found"))?;
        let arena_path = auth.store.arena_inventory_db();
        let check = deck_ideas::arena_check(
            &detail,
            &st.cards_db,
            &arena::owned_by_name_arena(&arena_path),
            &arena::read_arena_summary(&arena_path),
        );
        let (name, _) = cdb.export_deck_text(deck_id, "text", &st.cards_db)?;
        (name.replace(".txt", "-arena.txt"), check["text"].as_str().unwrap_or("").to_string())
    } else {
        cdb.export_deck_text(deck_id, kind, &st.cards_db)?
    };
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
        location: None,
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

/// Copies owned per lower-case name, in the collection a deck kind is of.
fn owned_of(auth: &AuthUser, kind: &str) -> Result<std::collections::HashMap<String, i64>, ApiError> {
    if kind == "arena" {
        return Ok(arena::owned_by_name_arena(&auth.store.arena_inventory_db()));
    }
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let mut st = cdb
        .conn()
        .prepare("SELECT LOWER(card_name), SUM(quantity) FROM inventory GROUP BY LOWER(card_name)")
        .map_err(crate::db::DbError::from)?;
    let rows = st
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
        .map_err(crate::db::DbError::from)?;
    Ok(rows.flatten().collect())
}

/// `GET /api/decks/{id}/suggestions`: EDHREC's cards for the deck's commander, with the copies
/// owned and the other decks playing them; the deck's own cards left out.
pub async fn deck_suggestions(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(deck_id): Path<i64>,
) -> Result<impl IntoResponse, ApiError> {
    let (detail, needed) = {
        let cdb = CollectionDb::open(&auth.store.collection_db())?;
        let arena_path = auth.store.arena_inventory_db();
        let detail = cdb
            .get_deck_detail_with_arena(deck_id, &st.cards_db, Some(&arena_path), true)?
            .ok_or_else(|| ApiError::not_found("Deck not found"))?;
        let needed = cdb.needed_by_name(&detail.deck.kind)?;
        (detail, needed)
    };
    let owned = owned_of(&auth, &detail.deck.kind)?;
    Ok(Json(deck_ideas::suggestions(&st.recommend, &st.cards_db, &detail, &owned, &needed).await?))
}

/// `GET /api/decks/{id}/arena`: the deck as text for Arena's Import button (names only; cards
/// not on Arena left out), and what building it in Arena takes: the copies held, the cards to
/// craft and their wildcards, beside the wildcards of the last Arena import.
pub async fn deck_arena(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(deck_id): Path<i64>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let detail = cdb
        .get_deck_detail(deck_id, &st.cards_db, false)?
        .ok_or_else(|| ApiError::not_found("Deck not found"))?;
    let arena_path = auth.store.arena_inventory_db();
    let owned = arena::owned_by_name_arena(&arena_path);
    let summary = arena::read_arena_summary(&arena_path);
    Ok(Json(deck_ideas::arena_check(&detail, &st.cards_db, &owned, &summary)))
}

#[derive(Debug, Deserialize)]
pub struct PopularQuery {
    pub deck_id: Option<i64>,
    pub format: Option<String>,
}

/// `GET /api/decks/popular`: public decks on Archidekt / Moxfield with a deck's commander
/// (`deck_id`), or of a format.
pub async fn popular_decks(
    State(st): State<AppState>,
    auth: AuthUser,
    Query(q): Query<PopularQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let (format, commander) = match q.deck_id {
        Some(id) => {
            let cdb = CollectionDb::open(&auth.store.collection_db())?;
            let detail = cdb.get_deck_detail(id, &st.cards_db, false)?.ok_or_else(|| ApiError::not_found("Deck not found"))?;
            let commander = detail.cards.iter().find(|c| c.board == "commander").map(|c| c.card_name.clone());
            (detail.deck.format, commander)
        }
        None => (q.format.unwrap_or_default().trim().to_ascii_lowercase(), None),
    };
    if format.is_empty() {
        return Err(ApiError::bad_request("Unknown format"));
    }
    let (decks, problems) = st.recommend.popular_decks(commander.as_deref(), &format, 12, None).await;
    Ok(Json(json!({ "success": true, "decks": decks, "problems": problems, "commander": commander })))
}

#[derive(Debug, Deserialize, Default)]
pub struct IdeasRunReq {
    #[serde(default)]
    pub stop: bool,
    pub card: Option<String>,
    pub format: Option<String>,
    /// "arena": owned is counted in the Arena collection
    pub collection: Option<String>,
}

/// `GET /api/decks/ideas/{kind}`: the user's "What can I build?" run of a kind.
pub async fn ideas_run_state(auth: AuthUser, State(st): State<AppState>, Path(kind): Path<String>) -> Result<impl IntoResponse, ApiError> {
    if !matches!(kind.as_str(), "commanders" | "card") {
        return Err(ApiError::not_found("Unknown search"));
    }
    Ok(Json(match st.deck_ideas.get(&auth.user.id, &kind) {
        Some(run) => deck_ideas::run_view(&run.lock().unwrap_or_else(|p| p.into_inner()), &kind),
        None => json!({"success": true, "started": false, "running": false, "items": []}),
    }))
}

/// `POST /api/decks/ideas/{kind}`: start a run (replacing the user's run of that kind; answers
/// are cached, so a second run is quick), or `{"stop": true}` to end it, keeping what was found.
///   commanders  owned legendary creatures, by the share of their EDHREC cards that is owned
///   card        public decks playing a card in a format (Archidekt), by the share owned
pub async fn ideas_run_start(
    auth: AuthUser,
    State(st): State<AppState>,
    Path(kind): Path<String>,
    Json(req): Json<IdeasRunReq>,
) -> Result<impl IntoResponse, ApiError> {
    if !matches!(kind.as_str(), "commanders" | "card") {
        return Err(ApiError::not_found("Unknown search"));
    }
    if req.stop {
        if let Some(run) = st.deck_ideas.get(&auth.user.id, &kind) {
            run.lock().unwrap_or_else(|p| p.into_inner()).stopped = true;
        }
        return ideas_run_state(auth, State(st), Path(kind)).await.map(IntoResponse::into_response);
    }
    let collection = if req.collection.as_deref() == Some("arena") { "arena" } else { "paper" };
    let card = req.card.as_deref().map(str::trim).filter(|c| !c.is_empty()).map(str::to_string);
    let format = req.format.as_deref().map(str::trim).filter(|f| !f.is_empty()).map(str::to_ascii_lowercase);
    if kind == "card" && (card.is_none() || format.is_none()) {
        return Err(ApiError::bad_request("Choose a format and a card"));
    }
    let owned = owned_of(&auth, collection)?;
    let run = deck_ideas::Run {
        running: true,
        card: card.clone(),
        format: format.clone(),
        collection: collection.into(),
        ..Default::default()
    };
    let run = st.deck_ideas.start(&auth.user.id, &kind, run);
    let rec = st.recommend.clone();
    if kind == "commanders" {
        // The candidates: owned cards that can lead a deck (read now; nothing held while it runs)
        let names: Vec<String> = owned.keys().cloned().collect();
        let mut legends: Vec<_> = deck_ideas::cards_by_names(&st.cards_db, &names)
            .into_values()
            .filter(deck_ideas::can_be_commander)
            .collect();
        legends.sort_by(|a, b| a.name.cmp(&b.name));
        tokio::spawn(deck_ideas::run_commanders(rec, run.clone(), legends, owned));
    } else {
        tokio::spawn(deck_ideas::run_card(rec, run.clone(), card.unwrap_or_default(), format.unwrap_or_default(), owned));
    }
    let view = deck_ideas::run_view(&run.lock().unwrap_or_else(|p| p.into_inner()), &kind);
    Ok(Json(view).into_response())
}

// ---- Printed precons (MTGJSON) ----

#[derive(Debug, Deserialize)]
pub struct PreconsQuery {
    pub q: Option<String>,
    pub format: Option<String>,
    pub limit: Option<usize>,
}

/// `GET /api/precons`: MTGJSON's printed precons, newest first, narrowed by a text (name, set,
/// kind) and a format.
pub async fn precons_list(
    State(st): State<AppState>,
    _auth: AuthUser,
    Query(q): Query<PreconsQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let all = st.recommend.precon_list().await?;
    let text = q.q.as_deref().map(str::trim).unwrap_or("").to_lowercase();
    let format = q.format.as_deref().map(str::trim).filter(|f| !f.is_empty() && *f != "all");
    let found: Vec<_> = all
        .into_iter()
        .filter(|p| format.is_none_or(|f| p.format.eq_ignore_ascii_case(f)))
        .filter(|p| {
            text.is_empty()
                || format!("{} {} {}", p.name, p.set, p.kind).to_lowercase().contains(&text)
        })
        .collect();
    let total = found.len();
    let limit = q.limit.unwrap_or(60).clamp(1, 500);
    let precons: Vec<_> = found.into_iter().take(limit).collect();
    Ok(Json(json!({ "success": true, "total": total, "precons": precons })))
}

async fn precon_by_file(
    st: &AppState,
    file: &str,
) -> Result<(crate::recommendations::PreconListing, Vec<crate::recommendations::PreconEntry>), ApiError> {
    if !crate::recommendations::valid_precon_file(file) {
        return Err(ApiError::not_found("No such precon"));
    }
    let listing = st
        .recommend
        .precon_list()
        .await?
        .into_iter()
        .find(|p| p.file == file)
        .ok_or_else(|| ApiError::not_found("No such precon"))?;
    let entries = st
        .recommend
        .precon(file)
        .await?
        .filter(|e| !e.is_empty())
        .ok_or_else(|| ApiError::not_found("MTGJSON does not have this deck"))?;
    Ok((listing, entries))
}

#[derive(Debug, Deserialize, Default)]
pub struct PreconViewQuery {
    pub kind: Option<String>,
}

/// `GET /api/precons/{file}`: a printed precon's cards (the printings in the box) and the
/// copies of each owned (`kind=paper` default, or `kind=arena`).
pub async fn precon_view(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(file): Path<String>,
    Query(q): Query<PreconViewQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let (listing, entries) = precon_by_file(&st, &file).await?;
    let (found, unknown) = deck_ideas::resolve_precon(&st.cards_db, &entries);
    let is_arena = q.kind.as_deref().is_some_and(|k| k.eq_ignore_ascii_case("arena"));
    let owned = owned_of(&auth, if is_arena { "arena" } else { "paper" })?;
    let mut total = 0i64;
    let mut have = 0i64;
    let mut missing_val = 0.0f64;
    let mut missing_wc: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    let cards: Vec<_> = found
        .iter()
        .map(|(e, c)| {
            let mut o = owned.get(&c.name.to_lowercase()).copied().unwrap_or(0);
            let is_basic = crate::legality::is_basic_land(&c.type_line, &c.name);
            if is_arena && is_basic {
                o = o.max(e.quantity);
            }
            let h = o.min(e.quantity);
            let miss = (e.quantity - h).max(0);
            total += e.quantity;
            have += h;
            if miss > 0 {
                if is_arena {
                    if !is_basic && !c.rarity.is_empty() {
                        *missing_wc.entry(c.rarity.to_ascii_lowercase()).or_insert(0) += miss;
                    }
                } else if let Some(p) = c.price_usd {
                    missing_val += p * miss as f64;
                }
            }
            json!({
                "name": c.name, "card_id": c.id, "quantity": e.quantity, "board": e.board,
                "set": c.set_code, "number": c.collector_number, "finish": e.finish,
                "rarity": c.rarity, "image_uri": c.image_uri, "type_line": c.type_line, "owned": o,
            })
        })
        .collect();
    let missing = (total - have).max(0);
    let owned_percent = if total > 0 {
        ((have as f64 / total as f64) * 1000.0).round() / 10.0
    } else {
        0.0
    };
    Ok(Json(json!({
        "success": true,
        "precon": listing,
        "kind": if is_arena { "arena" } else { "paper" },
        "cards": cards,
        "unknown": unknown,
        "total": total,
        "owned": have,
        "missing": missing,
        "owned_percent": owned_percent,
        "missing_value_usd": (!is_arena).then(|| (missing_val * 100.0).round() / 100.0),
        "missing_wildcards": missing_wc,
    })))
}

#[derive(Debug, Deserialize, Default)]
pub struct OwnPreconReq {
    pub name: Option<String>,
    pub location: Option<String>,
}

/// The finish a precon's card is added with: the box's, when the printing has it; else the
/// nearest it has (an etched card that isn't: foil before plain).
fn precon_finish(card: &crate::cards_db::CardInfo, finish: &str) -> String {
    if card.finishes.is_empty() {
        return finish.to_string();
    }
    let wanted: &[&str] = match finish {
        "etched" => &["etched", "foil", "regular"],
        "foil" => &["foil", "etched", "regular"],
        _ => &["regular", "foil", "etched"],
    };
    let has = |f: &str| {
        let scryfall = if f == "regular" { "nonfoil" } else { f };
        card.finishes.iter().any(|x| x == scryfall)
    };
    let picked = *wanted.iter().find(|f| has(f)).unwrap_or(&"regular");
    if picked == "foil" && card.treatments.iter().any(|t| t == "Surge Foil") {
        "surge".to_string()
    } else {
        picked.to_string()
    }
}

/// `POST /api/precons/{file}/own`: "I own this precon": its cards go into the collection (the
/// printings and finishes in the box, Near Mint, at `location`, as one batch, so the batch's
/// undo takes them back) and it becomes a paper deck. MTGJSON is asked first, outside the
/// write gate; the collection and the deck are written together, under it.
pub async fn precon_own(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(file): Path<String>,
    body: Option<Json<OwnPreconReq>>,
) -> Result<impl IntoResponse, ApiError> {
    let req = body.map(|b| b.0).unwrap_or_default();
    let (listing, entries) = precon_by_file(&st, &file).await?;
    let (found, unknown) = deck_ideas::resolve_precon(&st.cards_db, &entries);
    if found.is_empty() {
        return Err(ApiError::bad_request("None of this precon's cards are in the card data"));
    }
    let name = req
        .name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .unwrap_or(&listing.name)
        .chars()
        .take(80)
        .collect::<String>();
    let location: String = req
        .location
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .unwrap_or(&name)
        .chars()
        .take(60)
        .collect();
    let batch = format!("precon-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);

    let _writing = crate::maintenance::writing(&st).await;
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let tx = cdb.conn().unchecked_transaction().map_err(crate::db::DbError::from)?;
    let mut added = 0i64;
    let mut deck_entries = Vec::new();
    for (e, card) in &found {
        let item = cdb.add_inventory(
            &crate::collection_db::AddInventoryInput {
                game: Some("mtg".into()),
                card_id: Some(card.id.clone()),
                card_name: Some(card.name.clone()),
                set_name: Some(card.set_name.clone()),
                set_code: Some(card.set_code.clone()),
                card_number: Some(card.collector_number.clone()),
                rarity: Some(card.rarity.clone()),
                type_line: Some(card.type_line.clone()),
                mana_cost: Some(card.mana_cost.clone()),
                colors: Some(card.colors.clone()),
                color_identity: Some(card.color_identity.clone()),
                price_usd: None,
                quantity: Some(e.quantity),
                condition: Some("Near Mint".into()),
                finish: Some(precon_finish(card, &e.finish)),
                location: Some(location.clone()),
                tags: None,
            },
            &st.cards_db,
        )?;
        cdb.record_batch(&batch, item.id, e.quantity);
        added += e.quantity;
        deck_entries.push(crate::collection_db::DeckEntry {
            name: card.name.clone(),
            card_id: Some(card.id.clone()),
            quantity: e.quantity,
            board: e.board.clone(),
        });
    }
    let deck_format = if matches!(listing.kind.as_str(), "Welcome Deck" | "Jumpstart") {
        "casual".to_string()
    } else {
        listing.format.clone()
    };
    let deck = cdb.create_deck(&CreateDeckInput {
        game: Some("mtg".into()),
        name,
        format: Some(deck_format),
        notes: Some(format!("{} ({}, {})", listing.name, listing.set, listing.kind)),
        kind: Some("paper".into()),
        exact_set: Some(true),
        location: Some(location.clone()),
    })?;
    cdb.set_deck_batch(deck.id, &batch)?;
    cdb.import_deck_entries(deck.id, &deck_entries, false)?;
    tx.commit().map_err(crate::db::DbError::from)?;
    let deck = cdb.get_deck_summary(deck.id)?.unwrap_or(deck);
    Ok((
        StatusCode::CREATED,
        Json(json!({ "success": true, "deck": deck, "added": added, "unknown": unknown, "batch": batch })),
    ))
}
