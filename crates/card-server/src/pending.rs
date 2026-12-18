//! Durable async pending-capture worker.
//! When `card-station` uploads a capture with `wait=0`, the server saves the files to disk,
//! inserts a row into `pending_captures` in `server.db`, and immediately returns `202 Accepted`
//! so the station never stalls waiting on OCR/AI. This background worker drains pending rows
//! sequentially across restarts.

use crate::backups;
use crate::collection_db::CollectionDb;
use crate::prices::AutoScheduleConfig;
use crate::routes::scan::{process_saved_capture_for_user, prune_old_captures};
use crate::capture_answer;
use crate::db::PendingCapture;
use crate::state::AppState;
use crate::user_store::UserStore;
use serde_json::json;
use std::path::Path;
use std::time::{Duration, Instant};

/// Read one queued capture and put its answer on record (`station_captures`).
/// A capture that was already read before a restart (its staged or review row exists, found by
/// its capture_id) is not read again: those rows are its answer. A capture queued before the
/// registry existed has no record and is just read.
async fn run_capture_job(
    state: &AppState,
    job: &PendingCapture,
    user_store: &UserStore,
    img_path: &Path,
    foil_bytes: Option<Vec<u8>>,
) {
    let record = state
        .db
        .find_station_capture(&job.station_id, &job.capture_id)
        .ok()
        .flatten();
    let settle = |st: &str, answer: serde_json::Value| {
        if record.is_some() {
            if let Err(e) = state.db.settle_capture(&job.station_id, &job.capture_id, st, &answer) {
                tracing::warn!("Capture {} ({}): answer not kept ({e})", job.id, job.capture_id);
            }
        }
    };
    let (number, sync_key) = record
        .as_ref()
        .map(|r| (r.number, r.sync_key.clone()))
        .unwrap_or((0, String::new()));

    if let Ok(cdb) = CollectionDb::open(&user_store.collection_db()) {
        if let Ok((tray_id, review_id)) = cdb.capture_rows(&job.station_id, &job.capture_id) {
            let tray = tray_id.and_then(|id| cdb.get_tray_item(id, &state.cards_db).ok().flatten());
            let review = review_id.and_then(|id| cdb.get_review_item(id).ok().flatten());
            if let Some(answer) = capture_answer::from_rows(tray.as_ref(), review.as_ref(), number, &sync_key) {
                tracing::info!("Capture {} ({}) was already read: not read again", job.id, job.capture_id);
                settle("settled", answer);
                return;
            }
        }
    }

    let bytes = match std::fs::read(img_path) {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!("Pending capture {} image {} missing: {e}", job.id, img_path.display());
            settle("error", capture_answer::error(number, &sync_key, "The capture's picture is missing on the server - send it again"));
            return;
        }
    };
    match process_saved_capture_for_user(
        state,
        &job.user_id,
        user_store,
        &job.station_id,
        job.capture_id.clone(),
        job.file.clone(),
        &job.mode,
        job.captured_at_ms,
        bytes,
        foil_bytes,
    )
    .await
    {
        Ok(out) => settle("settled", capture_answer::from_outcome(&out, number, &sync_key)),
        Err(e) => {
            tracing::warn!("Pending capture {} ({}) failed: {}", job.id, job.capture_id, e.message);
            settle("error", capture_answer::error(number, &sync_key, &e.message));
        }
    }
}

fn due_for_schedule(state: &AppState, key: &str, every_hours: u64, now_ts: i64) -> bool {
    if every_hours == 0 {
        return false;
    }
    let last_ts: i64 = state
        .db
        .get_server_setting(key)
        .ok()
        .flatten()
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    now_ts.saturating_sub(last_ts) >= (every_hours as i64) * 3600
}

fn run_due_schedules(state: &AppState) {
    let cfg = AutoScheduleConfig::load(&state.db);
    if cfg.catalog_every_hours == 0 && cfg.prices_every_hours == 0 && cfg.backup_every_hours == 0 {
        return;
    }
    let now_ts = chrono::Utc::now().timestamp();
    if due_for_schedule(state, "schedule_last_catalog_ts", cfg.catalog_every_hours, now_ts) {
        if let Ok(true) = state.catalog_updater.trigger_with_index(
            state.cards_db.path().to_path_buf(),
            Some((
                state.data_dir.clone(),
                state.cards_db.clone(),
                state.reading.clone(),
                state.index_updater.clone(),
            )),
        ) {
            let _ = state.db.set_server_setting("schedule_last_catalog_ts", &json!(now_ts));
            tracing::info!("Auto-schedule triggered Scryfall catalog + index sync");
        }
    }
    if due_for_schedule(state, "schedule_last_prices_ts", cfg.prices_every_hours, now_ts) {
        if let Ok(true) = state
            .price_updater
            .trigger(state.shop_prices.clone(), state.cards_db.clone())
        {
            let _ = state.db.set_server_setting("schedule_last_prices_ts", &json!(now_ts));
            tracing::info!("Auto-schedule triggered MTGJSON shop/buylist price sync");
        }
    }
    if due_for_schedule(state, "schedule_last_backup_ts", cfg.backup_every_hours, now_ts) {
        let _ = state.db.set_server_setting("schedule_last_backup_ts", &json!(now_ts));
        let st_bak = state.clone();
        tokio::task::spawn_blocking(move || {
            // Not inside a request: the shared side of the gate is taken here, for the run
            let gate = st_bak.maintenance.clone();
            let _writing = gate.blocking_read();
            if let Ok(users) = st_bak.db.list_users() {
                let mut count = 0usize;
                for u in users {
                    if let Ok(store) = st_bak.user_store(&u.id) {
                        if backups::create_backup_kind(&store, "Scheduled", backups::Kind::Scheduled, None).is_ok() {
                            count += 1;
                        }
                    }
                }
                if count > 0 {
                    tracing::info!("Auto-schedule created backups for {count} user(s)");
                }
            }
        });
    }
}

/// How long a settled capture's answer is kept on record.
pub const STATION_CAPTURE_KEEP_SECS: i64 = 30 * 24 * 3600;

/// Spawn the background worker that drains `pending_captures` until cancelled,
/// periodically enforces per-user capture retention cleanup (every 6 hours),
/// and checks configured Auto-Schedules every 5 minutes.
pub fn spawn_pending_worker(state: AppState) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut last_prune = Instant::now() - Duration::from_secs(6 * 3600);
        let mut last_sched_check = Instant::now() - Duration::from_secs(240);
        loop {
            if last_sched_check.elapsed() >= Duration::from_secs(300) {
                last_sched_check = Instant::now();
                run_due_schedules(&state);
            }
            if last_prune.elapsed() >= Duration::from_secs(6 * 3600) {
                last_prune = Instant::now();
                let st_prune = state.clone();
                let writing = crate::maintenance::writing(&state).await;
                let _ = tokio::task::spawn_blocking(move || {
                    let _writing = writing;
                    if let Ok(users) = st_prune.db.list_users() {
                        let mut total_pruned = 0usize;
                        for u in users {
                            if let Ok(store) = st_prune.user_store(&u.id) {
                                if let Ok(cdb) = CollectionDb::open(&store.collection_db()) {
                                    let prefs = cdb.get_scan_prefs();
                                    total_pruned +=
                                        prune_old_captures(&store, &cdb, prefs.capture_retention_days);
                                }
                            }
                        }
                        if total_pruned > 0 {
                            tracing::info!("Pruned {total_pruned} expired capture image(s)");
                        }
                    }
                    // Answers about captures are kept 30 days: long enough for a phone that was
                    // away to ask what became of its cards (legacy kept them for days, too)
                    match st_prune.db.prune_station_captures(STATION_CAPTURE_KEEP_SECS) {
                        Ok(n) if n > 0 => tracing::info!("Forgot {n} settled station capture(s) older than 30 days"),
                        Ok(_) => {}
                        Err(e) => tracing::warn!("Pruning station captures failed: {e}"),
                    }
                })
                .await;
            }
            match state.db.next_pending_capture() {
                Ok(Some(job)) => {
                    // A capture is read and filed whole between two backups, never across one
                    let writing = crate::maintenance::writing(&state).await;
                    match state.user_store(&job.user_id) {
                        Ok(user_store) => {
                            let img_path = user_store.captures_dir().join(&job.file);
                            let foil_bytes = if job.foil_file.is_empty() {
                                None
                            } else {
                                std::fs::read(user_store.captures_dir().join(&job.foil_file)).ok()
                            };
                            run_capture_job(&state, &job, &user_store, &img_path, foil_bytes).await;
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
                            // On record as failed, so the station's next try is read again
                            if let Ok(Some(rec)) =
                                state.db.find_station_capture(&job.station_id, &job.capture_id)
                            {
                                let _ = state.db.settle_capture(
                                    &job.station_id,
                                    &job.capture_id,
                                    "error",
                                    &capture_answer::error(rec.number, &rec.sync_key, &e),
                                );
                            }
                        }
                    }
                    let _ = state.db.delete_pending_capture(job.id);
                    drop(writing);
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
