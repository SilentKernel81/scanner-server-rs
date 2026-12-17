use crate::auth::{ApiError, AuthUser};
use crate::backups;
use axum::extract::Path;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;
use serde_json::json;

#[derive(Debug, Deserialize, Default)]
pub struct CreateBackupReq {
    pub note: Option<String>,
}

pub async fn list_backups(auth: AuthUser) -> Result<impl IntoResponse, ApiError> {
    let list = backups::list_backups(&auth.store)?;
    Ok(Json(json!({ "success": true, "backups": list })))
}

pub async fn create_backup(
    auth: AuthUser,
    body: Option<Json<CreateBackupReq>>,
) -> Result<impl IntoResponse, ApiError> {
    let note = body.and_then(|b| b.0.note).unwrap_or_default();
    let info = backups::create_backup(&auth.store, &note)?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "success": true, "backup": info })),
    ))
}

pub async fn restore_backup(
    auth: AuthUser,
    Path(backup_id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let restored = backups::restore_backup(&auth.store, &backup_id)?;
    Ok(Json(json!({ "success": true, "restored": restored })))
}

pub async fn delete_backup(
    auth: AuthUser,
    Path(backup_id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    backups::delete_backup(&auth.store, &backup_id)?;
    Ok(Json(json!({ "success": true })))
}
