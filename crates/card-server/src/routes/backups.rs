use crate::auth::{ApiError, AuthUser};
use crate::backups;
use axum::extract::{Multipart, Path};
use axum::http::{header, StatusCode};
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

pub async fn download_backup(
    auth: AuthUser,
    Path(backup_id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let path = backups::backup_file_path(&auth.store, &backup_id)?;
    let bytes = std::fs::read(&path)
        .map_err(|e| ApiError::internal(format!("read backup failed: {e}")))?;
    Ok((
        [
            (
                header::CONTENT_TYPE,
                "application/vnd.sqlite3".to_string(),
            ),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"collection-{backup_id}.db\""),
            ),
        ],
        bytes,
    ))
}

pub async fn upload_backup(
    auth: AuthUser,
    mut multipart: Multipart,
) -> Result<impl IntoResponse, ApiError> {
    let mut file_bytes: Option<Vec<u8>> = None;
    let mut file_name = String::new();
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(format!("Invalid upload: {e}")))?
    {
        let fname = field.file_name().unwrap_or("").to_string();
        let bytes = field
            .bytes()
            .await
            .map_err(|e| ApiError::bad_request(format!("Read upload failed: {e}")))?;
        if bytes.len() > 200 * 1024 * 1024 {
            return Err(ApiError::bad_request("Backup file exceeds 200 MB limit"));
        }
        if !bytes.is_empty() {
            file_bytes = Some(bytes.to_vec());
            file_name = fname;
            break;
        }
    }
    let bytes = file_bytes.ok_or_else(|| ApiError::bad_request("No backup file uploaded"))?;
    let (cards, decks) = backups::restore_uploaded_backup(&auth.store, &bytes, &file_name)?;
    Ok(Json(json!({
        "success": true,
        "cards": cards,
        "decks": decks,
    })))
}
