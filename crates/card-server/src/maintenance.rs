//! The maintenance gate: everything that changes a user's data holds `AppState::maintenance`
//! shared, and a backup snapshot or a restore holds it alone - so a snapshot never catches a
//! card half added, and a restore never has a request writing into what it replaces.
//!
//! Requests that change something (any method but GET/HEAD/OPTIONS) go through [`write_gate`].
//! The capture worker takes it per job, and the scheduled backups and photo pruning take it
//! for their run. Tokio's lock lets a waiting exclusive holder in before new shared ones, so
//! nothing may hold the shared side for long: the station upload route (which waits for the
//! answer up to two minutes) holds it only while it saves and queues its capture.

use crate::state::AppState;
use axum::extract::{Request, State};
use axum::http::Method;
use axum::middleware::Next;
use axum::response::Response;
use std::time::Duration;
use tokio::sync::{OwnedRwLockReadGuard, OwnedRwLockWriteGuard};

/// How long a backup or a restore waits for the writes under way to finish.
pub const EXCLUSIVE_WAIT: Duration = Duration::from_secs(60);

/// Routes the gate leaves alone: those that take the lock themselves (the restores, the
/// station upload, the import of someone's collection file, a deck from a URL and a printed precon owned: read without
/// it, written with it),
/// and the picture index import (it never touches a user's data; its own
/// guard keeps index builds out).
fn exempt(method: &Method, path: &str) -> bool {
    if *method != Method::POST {
        return false;
    }
    let parts: Vec<&str> = path.trim_end_matches('/').split('/').collect();
    match parts.as_slice() {
        ["", "api", "backups", "upload"] => true,
        ["", "api", "backups", _, "restore"] => true,
        ["", "api", "stations", _, "captures"] => true,
        ["", "api", "admin", "index", "import"] => true,
        ["", "api", "others", "import"] => true,
        // A deck from another site's: the site is asked first, the write takes the gate
        ["", "api", "decks"] => true,
        ["", "api", "decks", _, "import"] => true,
        // A printed precon owned: MTGJSON is asked first, the write takes the gate
        ["", "api", "precons", _, "own"] => true,
        // Search with AI writes nothing (and a provider can take seconds)
        ["", "api", "review", _, "ai"] => true,
        _ => false,
    }
}

pub async fn write_gate(State(st): State<AppState>, req: Request, next: Next) -> Response {
    let method = req.method().clone();
    if matches!(method, Method::GET | Method::HEAD | Method::OPTIONS)
        || exempt(&method, req.uri().path())
    {
        return next.run(req).await;
    }
    let _writing = st.maintenance.clone().read_owned().await;
    next.run(req).await
}

/// The shared side, for a writer outside a request (the capture worker, a scheduled task).
pub async fn writing(st: &AppState) -> OwnedRwLockReadGuard<()> {
    st.maintenance.clone().read_owned().await
}

/// The exclusive side, or `None` when the writes under way didn't finish in time.
pub async fn exclusive(st: &AppState) -> Option<OwnedRwLockWriteGuard<()>> {
    tokio::time::timeout(EXCLUSIVE_WAIT, st.maintenance.clone().write_owned())
        .await
        .ok()
}

/// The answer when [`exclusive`] gave up.
pub fn busy() -> crate::auth::ApiError {
    crate::auth::ApiError {
        status: axum::http::StatusCode::SERVICE_UNAVAILABLE,
        message: "The server is busy writing; try again in a minute".into(),
        code: None,
    }
}
