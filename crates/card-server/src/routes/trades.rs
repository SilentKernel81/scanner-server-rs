use crate::auth::{ApiError, AuthUser};
use crate::collection_db::CollectionDb;
use crate::prices;
use crate::state::AppState;
use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;

pub async fn list_trades(
    State(st): State<AppState>,
    auth: AuthUser,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let mut trades = cdb.list_trades(&st.cards_db)?;
    // Only the scans still on disk (many linked by the old server were never moved here or were
    // pruned): a card without one shows its printing's picture instead
    let dir = auth.store.captures_dir();
    for t in &mut trades {
        for c in &mut t.cards {
            c.captures.retain(|f| dir.join(f).is_file());
        }
    }
    let open: Vec<_> = trades.iter().filter(|t| t.status == "open").cloned().collect();
    let history: Vec<_> = trades.iter().filter(|t| t.status != "open").cloned().collect();
    let src = prices::active_price_source(&st.db);
    Ok(Json(json!({
        "success": true,
        "trades": trades,
        "open": open,
        "history": history,
        "price_source": src,
    })))
}

#[derive(Debug, Deserialize)]
pub struct AddToTradeReq {
    pub name: String,
    pub ids: Vec<i64>,
    #[serde(default)]
    pub quantities: HashMap<i64, i64>,
}

pub async fn add_to_trade(
    State(st): State<AppState>,
    auth: AuthUser,
    Json(req): Json<AddToTradeReq>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let entries: Vec<(i64, Option<i64>)> = req
        .ids
        .iter()
        .map(|&id| (id, req.quantities.get(&id).copied()))
        .collect();
    let (trade, added) = cdb.add_to_trade(&req.name, &entries, &st.cards_db)?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "success": true,
            "added": added,
            "trade": trade,
        })),
    ))
}

#[derive(Debug, Deserialize)]
pub struct RenameTradeReq {
    pub name: String,
}

pub async fn rename_trade(
    auth: AuthUser,
    Path(trade_id): Path<i64>,
    Json(req): Json<RenameTradeReq>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    cdb.rename_trade(trade_id, &req.name)?;
    Ok(Json(json!({ "success": true })))
}

#[derive(Debug, Deserialize, Default)]
pub struct DeleteTradeQuery {
    pub action: Option<String>,
}

pub async fn delete_trade(
    auth: AuthUser,
    Path(trade_id): Path<i64>,
    Query(query): Query<DeleteTradeQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let action = query.action.as_deref().unwrap_or("cancel");
    cdb.cancel_or_forget_trade(trade_id, action)?;
    Ok(Json(json!({ "success": true })))
}

#[derive(Debug, Deserialize)]
pub struct SetTradeQtyReq {
    pub quantity: i64,
}

pub async fn set_trade_card_qty(
    State(st): State<AppState>,
    auth: AuthUser,
    Path((trade_id, inventory_id)): Path<(i64, i64)>,
    Json(req): Json<SetTradeQtyReq>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    cdb.set_trade_card_qty(trade_id, inventory_id, req.quantity)?;
    let trade = cdb
        .list_trades(&st.cards_db)?
        .into_iter()
        .find(|t| t.id == trade_id);
    Ok(Json(json!({ "success": true, "trade": trade })))
}

#[derive(Debug, Deserialize)]
pub struct ConfirmTradeReq {
    pub fingerprint: String,
}

pub async fn confirm_trade(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(trade_id): Path<i64>,
    Json(req): Json<ConfirmTradeReq>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let trade = cdb.confirm_trade(trade_id, &req.fingerprint, &st.cards_db)?;
    Ok(Json(json!({ "success": true, "trade": trade })))
}

pub async fn export_trade_csv(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(trade_id): Path<i64>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let trade = cdb
        .list_trades(&st.cards_db)?
        .into_iter()
        .find(|t| t.id == trade_id)
        .ok_or_else(|| ApiError::not_found("Trade not found"))?;
    let mut csv = String::from("Quantity,Name,Set Code,Set Name,Card Number,Condition,Finish,Unit Price,Total\n");
    for c in &trade.cards {
        let unit = c.price_usd.unwrap_or(0.0);
        let tot = unit * c.quantity as f64;
        let esc = |s: &str| {
            if s.contains(',') || s.contains('"') || s.contains('\n') {
                format!("\"{}\"", s.replace('"', "\"\""))
            } else {
                s.to_string()
            }
        };
        csv.push_str(&format!(
            "{},{},{},{},{},{},{},{:.2},{:.2}\n",
            c.quantity,
            esc(&c.card_name),
            esc(&c.set_code),
            esc(&c.set_name),
            esc(&c.card_number),
            esc(&c.condition),
            esc(&c.finish),
            unit,
            tot
        ));
    }
    let slug: String = trade
        .name
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch.to_ascii_lowercase() } else { '-' })
        .collect();
    let filename = format!("trade-{}.csv", slug.trim_matches('-'));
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

#[derive(Debug, Deserialize, Default)]
pub struct SparesQuery {
    pub preset: Option<String>,
    pub q: Option<String>,
    pub min_price: Option<f64>,
    pub location: Option<String>,
    pub sort: Option<String>,
}

pub async fn find_spares(
    State(st): State<AppState>,
    auth: AuthUser,
    Query(query): Query<SparesQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let cdb = CollectionDb::open(&auth.store.collection_db())?;
    let src = prices::active_price_source(&st.db);
    let items = cdb.find_spare_cards(
        &st.cards_db,
        &st.shop_prices,
        src.id,
        query.preset.as_deref().unwrap_or("free"),
        query.q.as_deref().unwrap_or(""),
        query.min_price,
        query.location.as_deref(),
        query.sort.as_deref().unwrap_or("value"),
    )?;
    let total_value: f64 = items.iter().map(|i| i.total_value).sum();
    let total_copies: i64 = items.iter().map(|i| i.spare_quantity).sum();
    let shop_stats = st.shop_prices.stats();
    Ok(Json(json!({
        "success": true,
        "count": items.len(),
        "total_copies": total_copies,
        "total_value": (total_value * 100.0).round() / 100.0,
        "price_source": src,
        "buylist_date": shop_stats.get("buylist_date").cloned().unwrap_or(serde_json::Value::Null),
        "items": items,
    })))
}
