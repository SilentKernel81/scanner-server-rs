//! Sending and receiving large files without holding them in memory.

use crate::auth::ApiError;
use axum::body::{Body, Bytes};
use axum::extract::Multipart;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use std::io::Write;
use std::path::{Path, PathBuf};
use tokio::io::AsyncReadExt;

/// A file on disk as a download, read as it is sent. `remove`: the file is a temporary; it is
/// unlinked once open (the open file stays readable until sent, and nothing is left behind if
/// the download is cut off).
pub fn file_download(path: &Path, name: &str, content_type: &str, remove: bool) -> Result<Response, ApiError> {
    let file = std::fs::File::open(path).map_err(|e| ApiError::internal(format!("cannot read {name}: {e}")))?;
    let len = file.metadata().map(|m| m.len()).ok();
    if remove {
        let _ = std::fs::remove_file(path);
    }
    let file = tokio::fs::File::from_std(file);
    let stream = futures_util::stream::unfold(file, |mut file| async move {
        let mut buf = vec![0u8; 256 * 1024];
        match file.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok::<Bytes, std::io::Error>(Bytes::from(buf)), file))
            }
            Err(e) => Some((Err(e), file)),
        }
    });
    let mut resp = (
        [
            (header::CONTENT_TYPE, content_type.to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\"")),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        Body::from_stream(stream),
    )
        .into_response();
    if let Some(len) = len {
        resp.headers_mut().insert(header::CONTENT_LENGTH, len.into());
    }
    Ok(resp)
}

/// The multipart field `field` (or the first file field when `None`) written to `dest`.
/// Returns the file's name as the browser gave it, or `None` when there was no such field.
pub async fn upload_to_file(
    multipart: &mut Multipart,
    field_name: Option<&str>,
    dest: &Path,
    max_bytes: u64,
) -> Result<Option<String>, ApiError> {
    while let Some(mut field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(format!("Invalid upload: {e}")))?
    {
        match field_name {
            Some(n) if field.name() != Some(n) => continue,
            None if field.file_name().is_none() => continue,
            _ => {}
        }
        let fname = field.file_name().unwrap_or("").to_string();
        let mut out = std::fs::File::create(dest)
            .map_err(|e| ApiError::internal(format!("could not keep the upload: {e}")))?;
        let mut total = 0u64;
        while let Some(chunk) = field
            .chunk()
            .await
            .map_err(|e| ApiError::bad_request(format!("The upload was cut off: {e}")))?
        {
            total += chunk.len() as u64;
            if total > max_bytes {
                return Err(ApiError::bad_request("The file is too big"));
            }
            out.write_all(&chunk)
                .map_err(|e| ApiError::internal(format!("could not keep the upload: {e}")))?;
        }
        if total == 0 {
            return Err(ApiError::bad_request("The uploaded file is empty"));
        }
        return Ok(Some(fname));
    }
    Ok(None)
}

/// A temporary upload file's path in `dir`, removed when the guard drops.
pub fn temp_upload(dir: &Path, stem: &str) -> (PathBuf, crate::files::RemoveOnDrop) {
    let path = dir.join(format!(".{stem}-{}.upload.tmp", uuid::Uuid::new_v4().simple()));
    (path.clone(), crate::files::RemoveOnDrop(path))
}
