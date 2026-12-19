//! The desktop program's own controls (Admin > Program): Quit, Restart, Network access. Only in
//! `--app` mode; on a server these routes answer 404, as if they weren't there.

use crate::auth::{AdminUser, ApiError};
use crate::program::{Action, Program, NETWORK_ACCESS_KEY};
use crate::state::AppState;
use axum::extract::State;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

fn program(st: &AppState) -> Result<&Program, ApiError> {
    st.program.get().ok_or_else(|| ApiError::not_found("Not found"))
}

pub async fn status(State(st): State<AppState>, _admin: AdminUser) -> Result<Json<Value>, ApiError> {
    let p = program(&st)?;
    Ok(Json(json!({"success": true, "program": p.describe(&st.db)})))
}

/// The answer goes out first; the program stops a moment later.
fn later(p: &Program, action: Action) {
    let tx = p.sender();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let _ = tx.send(action);
    });
}

pub async fn quit(State(st): State<AppState>, admin: AdminUser) -> Result<Json<Value>, ApiError> {
    let p = program(&st)?;
    tracing::info!("Quit asked from the page by {}", admin.user.username);
    later(p, Action::Quit);
    Ok(Json(json!({"success": true})))
}

pub async fn restart(State(st): State<AppState>, admin: AdminUser) -> Result<Json<Value>, ApiError> {
    let p = program(&st)?;
    tracing::info!("Restart asked from the page by {}", admin.user.username);
    later(p, Action::Restart);
    Ok(Json(json!({"success": true})))
}

#[derive(Deserialize)]
pub struct NetworkAccessReq {
    enabled: bool,
}

pub async fn network_access(
    State(st): State<AppState>,
    admin: AdminUser,
    Json(req): Json<NetworkAccessReq>,
) -> Result<Json<Value>, ApiError> {
    let p = program(&st)?;
    st.db.set_server_setting(NETWORK_ACCESS_KEY, &json!(req.enabled))?;
    tracing::info!("Network access {} by {} (from the next start)", if req.enabled { "turned on" } else { "turned off" }, admin.user.username);
    Ok(Json(json!({
        "success": true,
        "program": p.describe(&st.db),
        "restart_needed": req.enabled != p.on_network,
    })))
}
