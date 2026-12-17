//! Durable async pending-capture worker.
//! When `card-station` uploads a capture with `wait=0`, the server saves the files to disk,
//! inserts a row into `pending_captures` in `server.db`, and immediately returns `202 Accepted`
//! so the station never stalls waiting on OCR/AI. This background worker drains pending rows
//! sequentially across restarts.

use crate::routes::scan::process_saved_capture_for_user;
use crate::state::AppState;
use std::time::Duration;

/// Spawn the background worker that drains `pending_captures` until cancelled.
pub fn spawn_pending_worker(state: AppState) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            match state.db.next_pending_capture() {
                Ok(Some(job)) => {
                    match state.user_store(&job.user_id) {
                        Ok(user_store) => {
                            let img_path = user_store.captures_dir().join(&job.file);
                            let foil_bytes = if job.foil_file.is_empty() {
                                None
                            } else {
                                std::fs::read(user_store.captures_dir().join(&job.foil_file)).ok()
                            };
                            match std::fs::read(&img_path) {
                                Ok(bytes) => {
                                    if let Err(e) = process_saved_capture_for_user(
                                        &state,
                                        &job.user_id,
                                        &user_store,
                                        &job.station_id,
                                        job.capture_id.clone(),
                                        job.file.clone(),
                                        &job.mode,
                                        bytes,
                                        foil_bytes,
                                    )
                                    .await
                                    {
                                        tracing::warn!(
                                            "Pending capture {} ({}) failed: {:?}",
                                            job.id,
                                            job.capture_id,
                                            e
                                        );
                                    }
                                }
                                Err(e) => {
                                    tracing::warn!(
                                        "Pending capture {} image {} missing: {e}",
                                        job.id,
                                        img_path.display()
                                    );
                                }
                            }
                            // Clean up temporary foil crop once processed
                            if !job.foil_file.is_empty() {
                                let _ = std::fs::remove_file(
                                    user_store.captures_dir().join(&job.foil_file),
                                );
                            }
                        }
                        Err(e) => {
                            tracing::warn!(
                                "Pending capture {} user_store error: {e}",
                                job.id
                            );
                        }
                    }
                    let _ = state.db.delete_pending_capture(job.id);
                    continue;
                }
                Ok(None) => {}
                Err(e) => {
                    tracing::warn!("Pending capture query error: {e}");
                }
            }
            tokio::select! {
                _ = state.pending_notify.notified() => {},
                _ = tokio::time::sleep(Duration::from_secs(2)) => {},
            }
        }
    })
}
