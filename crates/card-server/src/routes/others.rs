//! Other people's collections and the buy list (Trades tab). Nothing here changes the user's
//! collection: the ids are rows of `others.db`, and a trade only records what it receives.

use crate::auth::{ApiError, AuthUser};
use crate::card_csv;
use crate::collection_db::CollectionDb;
use crate::others::{self, OthersDb};
use crate::prices;
use crate::state::AppState;
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;
use serde_json::json;

fn open(auth: &AuthUser) -> Result<OthersDb, ApiError> {
    Ok(OthersDb::open(&auth.store.others_db())?)
}

pub async fn list(auth: AuthUser) -> Result<impl IntoResponse, ApiError> {
    let db = open(&auth)?;
    Ok(Json(json!({ "success": true, "collections": db.collections()?, "formats": card_csv::FORMATS })))
}

#[derive(Debug, Deserialize)]
pub struct ImportReq {
    pub name: String,
    pub csv: String,
    #[serde(default)]
    pub filename: String,
    #[serde(default)]
    pub replace: bool,
}

/// Import a collection file under a name (the person's). A name that is there already is refused
/// unless `replace` (then its cards are swapped for the file's), and a replacement with rows of
/// the file left out is refused whole: the collection would lose the cards they stand for.
pub async fn import(
    State(st): State<AppState>,
    auth: AuthUser,
    Json(mut req): Json<ImportReq>,
) -> Result<impl IntoResponse, ApiError> {
    let filename = req.filename.trim().to_string();
    let filename = filename.as_str();
    if !filename.is_empty() && !filename.to_ascii_lowercase().ends_with(".csv") {
        return Err(ApiError::bad_request("Only CSV files are supported"));
    }
    // Read (a pass over the card data) on a blocking thread and without the maintenance gate:
    // a backup waiting for the gate is not held up by a big file; only the write takes it
    let source = prices::active_price_source(&st.db).id;
    let (cards_db, shops) = (st.cards_db.clone(), st.shop_prices.clone());
    let csv = std::mem::take(&mut req.csv);
    let read = tokio::task::spawn_blocking(move || others::read_collection_file(&csv, &cards_db, &shops, source))
        .await
        .map_err(|e| ApiError::bad_request(format!("The file could not be read: {e}")))??;
    if req.replace && read.rejected > 0 {
        let shown: Vec<&str> = read.left_out.iter().take(5).map(String::as_str).collect();
        return Err(ApiError::bad_request(format!(
            "{} row{} of the file cannot be used ({}{}) - the collection was not replaced. \
             Correct the file, or import it under another name.",
            read.rejected,
            if read.rejected == 1 { "" } else { "s" },
            shown.join(", "),
            if read.left_out.len() > 5 { " ..." } else { "" }
        )));
    }
    if read.cards.is_empty() {
        let shown: Vec<&str> = read.left_out.iter().take(5).map(String::as_str).collect();
        return Err(ApiError::bad_request(format!(
            "No card of this {} file could be used{}",
            read.format,
            if shown.is_empty() { String::new() } else { format!(" (not found in the card data: {})", shown.join(", ")) }
        )));
    }
    let _writing = crate::maintenance::writing(&st).await;
    let db = open(&auth)?;
    let done = db.import_collection(&req.name, read.cards, read.format, filename, req.replace)?;
    if !read.left_out.is_empty() {
        tracing::warn!(
            "Other collection {}: {} left out: {}",
            done.name,
            read.rejected,
            read.left_out.iter().take(50).cloned().collect::<Vec<_>>().join(", ")
        );
    }
    Ok(Json(json!({
        "success": true,
        "id": done.id,
        "name": done.name,
        "entries": done.entries,
        "cards": done.cards,
        "value": done.value,
        "replaced": done.replaced,
        "format": read.format,
        "not_found": read.left_out.iter().take(10).collect::<Vec<_>>(),
        "not_found_count": read.rejected,
    })))
}

/// Forget an imported collection (the cards a trade or the buy list took from it stay there).
pub async fn delete(auth: AuthUser, Path(id): Path<i64>) -> Result<impl IntoResponse, ApiError> {
    open(&auth)?.delete(id)?;
    Ok(Json(json!({ "success": true })))
}

#[derive(Debug, Deserialize, Default)]
pub struct CardsQuery {
    #[serde(default)]
    pub q: String,
    pub sort: Option<String>,
    pub page: Option<i64>,
    pub size: Option<i64>,
}

/// A page of an imported collection: `?q=` words, `?sort=` (name, price, price_each, set,
/// quantity), `?page=` (from 0), `?size=`.
pub async fn cards(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(id): Path<i64>,
    Query(q): Query<CardsQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let db = open(&auth)?;
    let size = q.size.unwrap_or(50).clamp(1, 200);
    let page = q.page.unwrap_or(0).max(0);
    let (mut cards, total) = db.cards(id, &q.q, q.sort.as_deref().unwrap_or("name"), page * size, size)?;
    others::fill_images(&mut cards, &st.cards_db);
    Ok(Json(json!({
        "success": true,
        "cards": cards,
        "total": total,
        "page": page,
        "size": size,
        "collection": db.collection(id)?,
    })))
}

#[derive(Debug, Deserialize)]
pub struct Item {
    pub row: i64,
    #[serde(default = "one")]
    pub quantity: i64,
}

fn one() -> i64 {
    1
}

#[derive(Debug, Deserialize)]
pub struct ItemsReq {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub items: Vec<Item>,
}

fn pairs(items: &[Item]) -> Vec<(i64, i64)> {
    items.iter().map(|i| (i.row, i.quantity.max(1))).collect()
}

/// The open trade with this name (made when there is none) receives these cards of the
/// collection; copies the other person doesn't have are cut. Their copies are kept as they are
/// now; nothing of the user's collection is touched.
pub async fn receive(
    auth: AuthUser,
    Path(id): Path<i64>,
    Json(req): Json<ItemsReq>,
) -> Result<impl IntoResponse, ApiError> {
    let db = open(&auth)?;
    if db.collection_game(id)? != others::GAME {
        return Err(ApiError::bad_request("This collection is of another game than the one being used"));
    }
    let chosen = db.chosen(id, &pairs(&req.items))?;
    let seller = chosen[0].0.seller.clone().unwrap_or_default();
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let (trade, name, cards) = cdb.receive(&req.name, &seller, &chosen)?;
    Ok(Json(json!({ "success": true, "trade": trade, "name": name, "cards": cards, "seller": seller })))
}

/// Put these cards of the collection on the buy list.
pub async fn buy(
    auth: AuthUser,
    Path(id): Path<i64>,
    Json(req): Json<ItemsReq>,
) -> Result<impl IntoResponse, ApiError> {
    let (seller, cards) = open(&auth)?.buy(id, &pairs(&req.items))?;
    Ok(Json(json!({ "success": true, "seller": seller, "cards": cards })))
}

#[derive(Debug, Deserialize, Default)]
pub struct SellerQuery {
    pub seller: Option<String>,
}

pub async fn buy_list(State(st): State<AppState>, auth: AuthUser) -> Result<impl IntoResponse, ApiError> {
    let mut cards = open(&auth)?.buy_list()?;
    others::fill_images(&mut cards, &st.cards_db);
    Ok(Json(json!({ "success": true, "cards": cards, "formats": card_csv::FORMATS })))
}

/// Empty the buy list, or `?seller=` only that seller's part.
pub async fn clear_buy_list(auth: AuthUser, Query(q): Query<SellerQuery>) -> Result<impl IntoResponse, ApiError> {
    let removed = open(&auth)?.clear_buy_list(q.seller.as_deref())?;
    Ok(Json(json!({ "success": true, "removed": removed })))
}

#[derive(Debug, Deserialize)]
pub struct QuantityReq {
    pub quantity: i64,
}

/// How many of one card to buy; 0 takes it off the list.
pub async fn set_buy_quantity(
    auth: AuthUser,
    Path(row): Path<i64>,
    Json(req): Json<QuantityReq>,
) -> Result<impl IntoResponse, ApiError> {
    open(&auth)?.set_buy_quantity(row, req.quantity)?;
    Ok(Json(json!({ "success": true })))
}

fn csv_download(body: String, filename: String) -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{filename}\"")),
        ],
        body,
    )
}

/// The buy list (or `?seller=` one seller's part) as a file in one of the export formats.
pub async fn export_buy_list(
    auth: AuthUser,
    Path(fmt): Path<String>,
    Query(q): Query<SellerQuery>,
) -> Result<impl IntoResponse, ApiError> {
    if !card_csv::known(&fmt) {
        return Err(ApiError::not_found("Unknown export format"));
    }
    let seller = q.seller.as_deref().filter(|s| !s.is_empty());
    let cards: Vec<_> = open(&auth)?
        .buy_list()?
        .into_iter()
        .filter(|c| seller.is_none_or(|s| c.seller.as_deref().unwrap_or("").eq_ignore_ascii_case(s)))
        .collect();
    let name = card_csv::file_slug(seller.unwrap_or("all"), "all");
    Ok(csv_download(others::buy_list_file(&cards, &fmt), format!("buy_{name}_{}.csv", fmt.to_ascii_lowercase())))
}

/// How many copies of one card an open trade receives; 0 takes it out.
pub async fn set_receive_quantity(
    State(st): State<AppState>,
    auth: AuthUser,
    Path((trade_id, row)): Path<(i64, i64)>,
    Json(req): Json<QuantityReq>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    cdb.set_receive_qty(trade_id, row, req.quantity)?;
    let trade = cdb.list_trades(&st.cards_db)?.into_iter().find(|t| t.id == trade_id);
    Ok(Json(json!({ "success": true, "trade": trade })))
}

#[derive(Debug, Deserialize, Default)]
pub struct SideQuery {
    pub side: Option<String>,
}

/// A trade's cards (open or confirmed) in one of the export formats; `?side=receive`: the cards
/// it receives instead of the ones it gives.
pub async fn export_trade(
    State(st): State<AppState>,
    auth: AuthUser,
    Path((trade_id, fmt)): Path<(i64, String)>,
    Query(q): Query<SideQuery>,
) -> Result<impl IntoResponse, ApiError> {
    if !card_csv::known(&fmt) {
        return Err(ApiError::not_found("Unknown trade or export format"));
    }
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let trade = cdb
        .list_trades(&st.cards_db)?
        .into_iter()
        .find(|t| t.id == trade_id)
        .ok_or_else(|| ApiError::not_found("Unknown trade or export format"))?;
    let receive = q.side.as_deref() == Some("receive");
    let rows: Vec<card_csv::CsvRow> = if receive {
        trade.receives.iter().map(|c| c.csv_row()).collect()
    } else {
        trade
            .cards
            .iter()
            .map(|c| card_csv::CsvRow {
                quantity: c.quantity,
                name: c.card_name.clone(),
                set_code: c.set_code.clone(),
                set_name: c.set_name.clone(),
                number: c.card_number.clone(),
                finish: c.finish.clone(),
                condition: c.condition.clone(),
                location: c.location.clone(),
                price: c.price_usd,
                card_id: c.card_id.clone().unwrap_or_default(),
                ..Default::default()
            })
            .collect()
    };
    let name = card_csv::file_slug(&trade.name, "trade");
    Ok(csv_download(
        card_csv::write(&fmt, &rows),
        format!("trade_{name}{}_{}.csv", if receive { "_receive" } else { "" }, fmt.to_ascii_lowercase()),
    ))
}
