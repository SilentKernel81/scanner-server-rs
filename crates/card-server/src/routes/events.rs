use crate::auth::AuthUser;
use crate::state::AppState;
use axum::extract::State;
use axum::response::sse::{Event, KeepAlive, Sse};
use futures_util::stream::{self, Stream};
use std::convert::Infallible;
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;

/// Per-user Server-Sent Events stream (`/api/events`).
/// Emits only events belonging to `auth.user.id` (zero polling; strictly isolated per user).
pub async fn user_events_sse(
    State(st): State<AppState>,
    auth: AuthUser,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let rx = st.event_hub.subscribe(&auth.user.id);
    let stream = stream::unfold(rx, |mut rx| async move {
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    let sse = Event::default().event(ev.event).data(ev.data.to_string());
                    return Some((Ok::<_, Infallible>(sse), rx));
                }
                // The page was too slow and events were dropped: it is told to load its state
                // again (the tray, the review queue, the stations) instead of missing them silently
                Err(RecvError::Lagged(n)) => {
                    tracing::warn!("A page missed {n} events: asking it to resync");
                    let sse = Event::default().event("resync").data(format!("{{\"missed\":{n}}}"));
                    return Some((Ok::<_, Infallible>(sse), rx));
                }
                Err(RecvError::Closed) => return None,
            }
        }
    });
    Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("ping"),
    )
}
