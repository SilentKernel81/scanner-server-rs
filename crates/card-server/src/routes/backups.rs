use crate::auth::{ApiError, AuthUser};
use crate::backups;
use crate::maintenance;
use crate::routes::files::{file_download, temp_upload, upload_to_file};
use crate::state::AppState;
use axum::extract::{Multipart, Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;
use serde_json::json;

#[derive(Debug, Deserialize, Default)]
pub struct CreateBackupReq {
    pub note: Option<String>,
}

fn blocking_err(e: tokio::task::JoinError) -> ApiError {
    ApiError::internal(e.to_string())
}

pub async fn list_backups(auth: AuthUser) -> Result<impl IntoResponse, ApiError> {
    let store = auth.store.clone();
    let list = tokio::task::spawn_blocking(move || backups::list_backups(&store))
        .await
        .map_err(blocking_err)??;
    Ok(Json(json!({ "success": true, "backups": list })))
}

pub async fn create_backup(
    auth: AuthUser,
    body: Option<Json<CreateBackupReq>>,
) -> Result<impl IntoResponse, ApiError> {
    let note = body.and_then(|b| b.0.note).unwrap_or_default();
    let store = auth.store.clone();
    let info = tokio::task::spawn_blocking(move || backups::create_backup(&store, &note))
        .await
        .map_err(blocking_err)??;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "success": true, "backup": info })),
    ))
}

/// `POST /api/backups/{id}/restore`: the maintenance gate is held alone while the user's data
/// is replaced (the gate's middleware leaves this route to take it itself).
pub async fn restore_backup(
    State(st): State<AppState>,
    auth: AuthUser,
    Path(backup_id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let hold = maintenance::exclusive(&st).await.ok_or_else(maintenance::busy)?;
    let store = auth.store.clone();
    let done = tokio::task::spawn_blocking(move || backups::restore_backup(&store, &backup_id))
        .await
        .map_err(blocking_err)??;
    drop(hold);
    st.event_hub.emit_to_user(&auth.user.id, "tray_changed", json!({}));
    st.event_hub.emit_to_user(&auth.user.id, "review_changed", json!({}));
    Ok(Json(json!({ "success": true, "restored": done.restored, "previous": done.previous })))
}

pub async fn delete_backup(
    auth: AuthUser,
    Path(backup_id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let store = auth.store.clone();
    tokio::task::spawn_blocking(move || backups::delete_backup(&store, &backup_id))
        .await
        .map_err(blocking_err)??;
    Ok(Json(json!({ "success": true })))
}

/// A folder backup as a zip (with its photos), an older one as its `.db`.
pub async fn download_backup(
    auth: AuthUser,
    Path(backup_id): Path<String>,
) -> Result<axum::response::Response, ApiError> {
    let store = auth.store.clone();
    let (path, name, temporary) =
        tokio::task::spawn_blocking(move || backups::backup_download(&store, &backup_id))
            .await
            .map_err(blocking_err)??;
    let ctype = if temporary { "application/zip" } else { "application/vnd.sqlite3" };
    file_download(&path, &name, ctype, temporary)
}

/// `POST /api/backups/upload` (multipart, the file): added to the list, then restored.
pub async fn upload_backup(
    State(st): State<AppState>,
    auth: AuthUser,
    mut multipart: Multipart,
) -> Result<impl IntoResponse, ApiError> {
    auth.store
        .ensure_dirs()
        .map_err(|e| ApiError::internal(format!("cannot create user dirs: {e}")))?;
    let (tmp, _cleanup) = temp_upload(&auth.store.root.join("backups"), "backup");
    let file_name = upload_to_file(&mut multipart, None, &tmp, backups::UPLOAD_MAX_BYTES)
        .await?
        .ok_or_else(|| ApiError::bad_request("No backup file uploaded"))?;
    let store = auth.store.clone();
    let id = tokio::task::spawn_blocking(move || backups::add_uploaded_backup(&store, &tmp, &file_name))
        .await
        .map_err(blocking_err)??;

    let hold = maintenance::exclusive(&st).await.ok_or_else(maintenance::busy)?;
    let store = auth.store.clone();
    let done = tokio::task::spawn_blocking(move || backups::restore_backup(&store, &id))
        .await
        .map_err(blocking_err)??;
    drop(hold);
    st.event_hub.emit_to_user(&auth.user.id, "tray_changed", json!({}));
    st.event_hub.emit_to_user(&auth.user.id, "review_changed", json!({}));
    Ok(Json(json!({
        "success": true,
        "cards": done.restored.cards,
        "decks": done.restored.decks,
        "arena": done.restored.arena,
        "photos": done.restored.photos,
        "restored": done.restored,
        "previous": done.previous,
    })))
}
