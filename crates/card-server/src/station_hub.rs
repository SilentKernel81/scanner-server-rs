use crate::auth::hash_token;
use crate::state::AppState;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::response::IntoResponse;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc, oneshot, watch};

const NAMESPACE: &str = "/station";
const PREVIEW_WATCH_WINDOW: Duration = Duration::from_secs(2);

#[derive(Debug, Clone)]
pub struct UserEvent {
    pub event: String,
    pub data: Value,
}

/// Per-user isolated broadcast channels (used by SSE `/api/events`).
#[derive(Default)]
pub struct EventHub {
    channels: Mutex<HashMap<String, broadcast::Sender<UserEvent>>>,
}

impl EventHub {
    pub fn subscribe(&self, user_id: &str) -> broadcast::Receiver<UserEvent> {
        let mut map = self.channels.lock().unwrap();
        let tx = map
            .entry(user_id.to_string())
            .or_insert_with(|| broadcast::channel(64).0);
        tx.subscribe()
    }

    pub fn emit_to_user(&self, user_id: &str, event: &str, data: Value) {
        let map = self.channels.lock().unwrap();
        if let Some(tx) = map.get(user_id) {
            let _ = tx.send(UserEvent {
                event: event.to_string(),
                data,
            });
        }
    }
}

struct LiveStation {
    tx: mpsc::UnboundedSender<String>,
    pending_acks: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>,
    next_ack: Arc<AtomicU64>,
    state: Value,
    detection: Value,
    setup_port: u16,
    /// Where the station connected from: its setup page is on that machine
    peer_ip: Option<std::net::IpAddr>,
    last_watched: Option<Instant>,
    preview_tx: watch::Sender<Option<(u64, Vec<u8>)>>,
    preview_rx: watch::Receiver<Option<(u64, Vec<u8>)>>,
    preview_seq: u64,
    auto_capture_enabled: bool,
    revision: i64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct StationLiveSnapshot {
    pub connected: bool,
    pub setup_port: Option<u16>,
    /// The machine of the station's setup page: None when it is the server's own machine (or
    /// not known), the browser then uses the address it reaches the server at
    pub setup_host: Option<String>,
    pub state: Value,
    pub detection: Value,
}

pub struct StationHub {
    server_start: String,
    stations: Mutex<HashMap<String, LiveStation>>,
}

impl Default for StationHub {
    fn default() -> Self {
        Self {
            server_start: uuid::Uuid::new_v4().simple().to_string(),
            stations: Mutex::new(HashMap::new()),
        }
    }
}

impl StationHub {
    pub fn snapshot(&self, station_id: &str) -> StationLiveSnapshot {
        let map = self.stations.lock().unwrap();
        if let Some(st) = map.get(station_id) {
            // Reflect the hub's authoritative auto_capture_enabled immediately so a page
            // refreshing on capture_stop / dropper_stop / card_back_stop never reads a stale
            // `true` from the station's previous status packet.
            let mut state = st.state.clone();
            if let Some(obj) = state.as_object_mut() {
                obj.insert("auto_capture_enabled".into(), json!(st.auto_capture_enabled));
            }
            StationLiveSnapshot {
                connected: true,
                setup_port: (st.setup_port > 0).then_some(st.setup_port),
                setup_host: st
                    .peer_ip
                    .map(|ip| ip.to_canonical())
                    .filter(|ip| !ip.is_loopback())
                    .map(|ip| ip.to_string()),
                state,
                detection: st.detection.clone(),
            }
        } else {
            StationLiveSnapshot {
                connected: false,
                setup_port: None,
                setup_host: None,
                state: Value::Null,
                detection: Value::Null,
            }
        }
    }

    pub fn mark_preview_watched(&self, station_id: &str) -> Option<watch::Receiver<Option<(u64, Vec<u8>)>>> {
        let mut map = self.stations.lock().unwrap();
        let st = map.get_mut(station_id)?;
        st.last_watched = Some(Instant::now());
        Some(st.preview_rx.clone())
    }

    pub fn touch_preview_watched(&self, station_id: &str) {
        if let Some(st) = self.stations.lock().unwrap().get_mut(station_id) {
            st.last_watched = Some(Instant::now());
        }
    }

    pub fn set_auto_capture(&self, station_id: &str, enabled: bool) -> Result<(), String> {
        let mut map = self.stations.lock().unwrap();
        let Some(st) = map.get_mut(station_id) else {
            return Err("Station is not connected".into());
        };
        st.auto_capture_enabled = enabled;
        if let Some(obj) = st.state.as_object_mut() {
            obj.insert("auto_capture_enabled".into(), json!(enabled));
        }
        st.revision += 1;
        let payload = json!({
            "auto_capture_enabled": enabled,
            "_revision": [self.server_start, st.revision],
        });
        let pkt = format!("42{NAMESPACE},{}", json!(["set", payload]));
        st.tx
            .send(pkt)
            .map_err(|_| "Station channel closed".to_string())?;
        Ok(())
    }

    pub fn send_set(
        &self,
        station_id: &str,
        mut updates: serde_json::Map<String, Value>,
    ) -> Result<(), String> {
        let mut map = self.stations.lock().unwrap();
        let Some(st) = map.get_mut(station_id) else {
            return Err("Station is not connected".into());
        };
        if let Some(en) = updates.get("auto_capture_enabled").and_then(Value::as_bool) {
            st.auto_capture_enabled = en;
            if let Some(obj) = st.state.as_object_mut() {
                obj.insert("auto_capture_enabled".into(), json!(en));
            }
        }
        st.revision += 1;
        updates.insert("_revision".into(), json!([self.server_start, st.revision]));
        let pkt = format!("42{NAMESPACE},{}", json!(["set", Value::Object(updates)]));
        st.tx
            .send(pkt)
            .map_err(|_| "Station channel closed".to_string())?;
        Ok(())
    }

    /// Notify a connected station that review finished for `capture_id` (advances card dropper).
    pub fn send_review_done(&self, station_id: &str, capture_id: &str) {
        if station_id.is_empty() || capture_id.is_empty() {
            return;
        }
        let map = self.stations.lock().unwrap();
        if let Some(st) = map.get(station_id) {
            let pkt = format!(
                "42{NAMESPACE},{}",
                json!(["review_done", { "capture_id": capture_id }])
            );
            let _ = st.tx.send(pkt);
        }
    }

    pub async fn send_command(
        &self,
        station_id: &str,
        method: &str,
        args: Vec<Value>,
        kwargs: serde_json::Map<String, Value>,
        timeout: Duration,
    ) -> Result<Value, String> {
        let (rx, pending, ack_id) = {
            let map = self.stations.lock().unwrap();
            let Some(st) = map.get(station_id) else {
                return Err("Station is not connected".into());
            };
            let ack_id = st.next_ack.fetch_add(1, Ordering::Relaxed);
            let (otx, orx) = oneshot::channel();
            st.pending_acks.lock().unwrap().insert(ack_id, otx);
            let payload = json!({
                "method": method,
                "args": args,
                "kwargs": kwargs,
            });
            let pkt = format!("42{NAMESPACE},{ack_id}{}", json!(["command", payload]));
            if st.tx.send(pkt).is_err() {
                st.pending_acks.lock().unwrap().remove(&ack_id);
                return Err("Station disconnected".into());
            }
            (orx, st.pending_acks.clone(), ack_id)
        };

        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(val)) => Ok(val),
            _ => {
                pending.lock().unwrap().remove(&ack_id);
                Err("Station command timed out".into())
            }
        }
    }

    fn register(
        &self,
        station_id: String,
        setup_port: u16,
        peer_ip: Option<std::net::IpAddr>,
        tx: mpsc::UnboundedSender<String>,
        pending_acks: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>,
    ) {
        let (ptx, prx) = watch::channel(None);
        let mut map = self.stations.lock().unwrap();
        map.insert(
            station_id,
            LiveStation {
                tx,
                pending_acks,
                next_ack: Arc::new(AtomicU64::new(1)),
                state: Value::Null,
                detection: Value::Null,
                setup_port,
                peer_ip,
                last_watched: None,
                preview_tx: ptx,
                preview_rx: prx,
                preview_seq: 0,
                auto_capture_enabled: false,
                revision: 1,
            },
        );
    }

    /// The station's registration ends with its own connection only: a station that reconnected
    /// before its old socket closed (Wi-Fi gone, the old one only noticed later) stays registered.
    /// True when this connection was the station's.
    fn unregister(&self, station_id: &str, tx: &mpsc::UnboundedSender<String>) -> bool {
        let mut map = self.stations.lock().unwrap();
        if map.get(station_id).is_some_and(|s| s.tx.same_channel(tx)) {
            map.remove(station_id);
            return true;
        }
        false
    }

    fn update_status(&self, station_id: &str, state: Value, detection: Value) -> bool {
        let mut map = self.stations.lock().unwrap();
        let Some(st) = map.get_mut(station_id) else {
            return false;
        };
        st.state = state;
        st.detection = detection;
        st.last_watched
            .is_some_and(|t| t.elapsed() < PREVIEW_WATCH_WINDOW)
    }

    fn push_preview(&self, station_id: &str, jpeg: Vec<u8>) {
        let mut map = self.stations.lock().unwrap();
        if let Some(st) = map.get_mut(station_id) {
            st.preview_seq += 1;
            let _ = st.preview_tx.send(Some((st.preview_seq, jpeg)));
        }
    }

    fn hello_set_payload(&self, station_id: &str) -> Value {
        let map = self.stations.lock().unwrap();
        let (auto_cap, rev) = map
            .get(station_id)
            .map(|s| (s.auto_capture_enabled, s.revision))
            .unwrap_or((false, 1));
        json!({
            "auto_capture_enabled": auto_cap,
            "_revision": [self.server_start, rev],
        })
    }
}

/// Axum WebSocket handler for Engine.IO v4 / Socket.IO `/station` namespace.
pub async fn socketio_ws(
    ws: WebSocketUpgrade,
    State(st): State<AppState>,
    peer: Option<axum::Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
) -> impl IntoResponse {
    let peer_ip = peer.map(|p| p.0 .0.ip());
    ws.on_upgrade(move |socket| handle_station_socket(socket, st, peer_ip))
}

async fn handle_station_socket(socket: WebSocket, st: AppState, peer_ip: Option<std::net::IpAddr>) {
    let (mut ws_tx, mut ws_rx) = socket.split();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();

    let sid = uuid::Uuid::new_v4().simple().to_string();
    let open_pkt = format!(
        "0{}",
        json!({
            "sid": sid,
            "upgrades": [],
            "pingInterval": 25000,
            "pingTimeout": 20000,
            "maxPayload": 10_000_000
        })
    );
    if out_tx.send(open_pkt).is_err() {
        return;
    }

    let writer = tokio::spawn(async move {
        while let Some(txt) = out_rx.recv().await {
            if ws_tx.send(Message::Text(txt.into())).await.is_err() {
                break;
            }
        }
    });

    let pending_acks: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let mut authed_station: Option<String> = None;
    let mut awaiting_preview_bin = false;
    let mut ping_interval = tokio::time::interval(Duration::from_secs(25));
    ping_interval.tick().await; // skip immediate first tick
    // A station that stopped answering (gone without closing: Wi-Fi, a sleeping laptop) is let go
    // after the ping interval and timeout it was told (25 + 20 s); it sends a status every 200 ms
    let mut last_heard = std::time::Instant::now();

    loop {
        tokio::select! {
            _ = ping_interval.tick() => {
                if last_heard.elapsed() > Duration::from_secs(45) {
                    tracing::info!("Station socket silent for 45 s: closing it");
                    break;
                }
                if out_tx.send("2".to_string()).is_err() {
                    break;
                }
            }
            msg = ws_rx.next() => {
                let Some(Ok(msg)) = msg else { break };
                last_heard = std::time::Instant::now();
                match msg {
                    Message::Close(_) => break,
                    Message::Binary(bin) => {
                        if awaiting_preview_bin {
                            awaiting_preview_bin = false;
                            if let Some(ref sid_str) = authed_station {
                                st.station_hub.push_preview(sid_str, bin.to_vec());
                            }
                        }
                    }
                    Message::Text(txt) => {
                        let s = txt.as_str();
                        if s == "3" {
                            // Engine.IO pong
                            continue;
                        }
                        if s == "2" {
                            let _ = out_tx.send("3".to_string());
                            continue;
                        }
                        // Namespace connect: 40/station,{...}
                        if let Some(rest) = s.strip_prefix(&format!("40{NAMESPACE}")) {
                            let auth_val: Value = rest
                                .strip_prefix(',')
                                .and_then(|j| serde_json::from_str(j).ok())
                                .unwrap_or(Value::Null);
                            let station_id = auth_val
                                .get("id")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .trim()
                                .to_string();
                            let station_name = auth_val
                                .get("name")
                                .and_then(|v| v.as_str())
                                .map(str::trim)
                                .filter(|v| !v.is_empty())
                                .unwrap_or(&station_id)
                                .to_string();
                            let raw_token = auth_val
                                .get("token")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .trim();
                            let setup_port = auth_val
                                .get("setup_port")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0) as u16;

                            if station_id.is_empty() || station_id.len() > 40 {
                                let _ = out_tx.send(format!("44{NAMESPACE},{}", json!({"message": "invalid station id"})));
                                break;
                            }
                            let token_owner = match st.db.resolve_station_token(&hash_token(raw_token)) {
                                Ok(Some(owner)) => owner,
                                _ => {
                                    let _ = out_tx.send(format!("44{NAMESPACE},{}", json!({"message": "invalid station token"})));
                                    break;
                                }
                            };
                            // A personal token is for its owner's stations only (as an upload's,
                            // routes/stations.rs): never another's station id, which is guessable
                            // (a computer's name) - it would take its place, its commands and settings
                            if let Ok(Some(existing)) = st.db.get_station(&station_id) {
                                if !crate::routes::stations::token_entitled(&token_owner, &existing) {
                                    tracing::warn!("Station '{station_id}': refused a token that is not for it");
                                    let _ = out_tx.send(format!(
                                        "44{NAMESPACE},{}",
                                        json!({"message": "This station token is not for this station"})
                                    ));
                                    break;
                                }
                            }
                            if let Err(e) = st.db.upsert_station(&station_id, &station_name, token_owner.as_deref()) {
                                tracing::error!("Station upsert failed for {station_id}: {e}");
                                let _ = out_tx.send(format!("44{NAMESPACE},{}", json!({"message": "server error"})));
                                break;
                            }
                            st.station_hub.register(
                                station_id.clone(),
                                setup_port,
                                peer_ip,
                                out_tx.clone(),
                                pending_acks.clone(),
                            );
                            authed_station = Some(station_id.clone());
                            let ns_sid = uuid::Uuid::new_v4().simple().to_string();
                            let _ = out_tx.send(format!("40{NAMESPACE},{}", json!({"sid": ns_sid})));
                            tracing::info!(
                                "Station '{station_id}' connected (owner={:?}, setup_port={setup_port})",
                                token_owner
                            );
                            tell_station_user(&st, &station_id, "station_online", json!({ "station": station_id }));
                            continue;
                        }

                        let Some(ref station_id) = authed_station else {
                            continue;
                        };

                        // Binary event header: 451-/station,["preview",...]
                        if s.starts_with(&format!("451-{NAMESPACE},")) {
                            awaiting_preview_bin = true;
                            continue;
                        }

                        // Ack from station for server command: 43/station,<id>[reply]
                        if let Some(rest) = s.strip_prefix(&format!("43{NAMESPACE},")) {
                            if let Some(idx) = rest.find('[') {
                                if let Ok(ack_id) = rest[..idx].parse::<u64>() {
                                    if let Ok(arr) = serde_json::from_str::<Vec<Value>>(&rest[idx..]) {
                                        let val = arr.into_iter().next().unwrap_or(Value::Null);
                                        if let Some(waiter) = pending_acks.lock().unwrap().remove(&ack_id) {
                                            let _ = waiter.send(val);
                                        }
                                    }
                                }
                            }
                            continue;
                        }

                        // Regular station event: 42/station,[ack_id]["event", payload]
                        if let Some(rest) = s.strip_prefix(&format!("42{NAMESPACE},")) {
                            let Some(idx) = rest.find('[') else { continue };
                            let ack_id = rest[..idx].parse::<u64>().ok();
                            let Ok(arr) = serde_json::from_str::<Vec<Value>>(&rest[idx..]) else { continue };
                            let Some(ev_name) = arr.first().and_then(|v| v.as_str()) else { continue };
                            let payload = arr.get(1).cloned().unwrap_or(Value::Null);

                            match ev_name {
                                "hello" => {
                                    let settings = st
                                        .db
                                        .get_station(station_id)
                                        .ok()
                                        .flatten()
                                        .map(|rec| rec.settings)
                                        .unwrap_or_else(|| json!({}));
                                    // What station_set kept for it goes back to it with the
                                    // live state (a restarted station had lost its dropper)
                                    let mut set = st.station_hub.hello_set_payload(station_id);
                                    for key in crate::routes::stations::PERSISTED_SET_KEYS {
                                        if let Some(v) = settings.get(key) {
                                            set[key] = v.clone();
                                        }
                                    }
                                    let reply = json!({
                                        "settings": settings,
                                        "set": set,
                                        "review_done": Value::Null,
                                    });
                                    if let Some(aid) = ack_id {
                                        let _ = out_tx.send(format!("43{NAMESPACE},{aid}{}", json!([reply])));
                                    }
                                }
                                "status" => {
                                    let state_v = payload.get("state").cloned().unwrap_or(Value::Null);
                                    let det_v = payload.get("detection").cloned().unwrap_or(Value::Null);
                                    let want_preview = st.station_hub.update_status(station_id, state_v, det_v);
                                    if let Some(aid) = ack_id {
                                        let _ = out_tx.send(format!(
                                            "43{NAMESPACE},{aid}{}",
                                            json!([{"preview": want_preview}])
                                        ));
                                    }
                                }
                                "setting" => {
                                    if let Some(key) = payload.get("key").and_then(|v| v.as_str()) {
                                        let val = payload.get("value").cloned().unwrap_or(Value::Null);
                                        let _ = st.db.update_station_setting(station_id, key, &val);
                                    }
                                }
                                // The dropper could not release the next card (empty, a card
                                // stuck): auto-capture off, the page told why
                                "dropper_failed" => {
                                    let why = payload
                                        .get("error")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("the feeder did not release a card")
                                        .chars()
                                        .take(200)
                                        .collect::<String>();
                                    let _ = st.station_hub.set_auto_capture(station_id, false);
                                    tracing::info!("Station '{station_id}': the dropper released no card: {why} - auto-capture off");
                                    if let Ok(Some(rec)) = st.db.get_station(station_id) {
                                        if let Some(uid) = rec.active_user_id.or(rec.owner_user_id) {
                                            st.event_hub.emit_to_user(
                                                &uid,
                                                "dropper_stop",
                                                json!({
                                                    "station": station_id,
                                                    "error": why,
                                                    "message": format!("The card dropper released no card: {why}. Auto-capture is off: refill the dropper or clear the ramp, then turn Auto-Capture on again"),
                                                }),
                                            );
                                        }
                                    }
                                }
                                "capture_failed" => {
                                    let why = payload
                                        .get("error")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("the picture could not be taken")
                                        .chars()
                                        .take(200)
                                        .collect::<String>();
                                    let _ = st.station_hub.set_auto_capture(station_id, false);
                                    tracing::warn!("Station '{station_id}': a capture failed: {why} - auto-capture off");
                                    tell_station_user(&st, station_id, "capture_stop", json!({ "station": station_id, "error": why }));
                                }
                                "captured" | "log" => {
                                    if let Ok(Some(rec)) = st.db.get_station(station_id) {
                                        if let Some(uid) = rec.active_user_id.or(rec.owner_user_id) {
                                            st.event_hub.emit_to_user(
                                                &uid,
                                                &format!("station_{ev_name}"),
                                                json!({ "station": station_id, "data": payload }),
                                            );
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    if let Some(station_id) = authed_station {
        if st.station_hub.unregister(&station_id, &out_tx) {
            tracing::info!("Station '{station_id}' disconnected");
            tell_station_user(&st, &station_id, "station_offline", json!({ "station": station_id }));
        } else {
            tracing::info!("Station '{station_id}': an old connection closed (it is connected again)");
        }
    }
    // Drop out_tx so the writer task flushes any final message (e.g. 44/station auth error) cleanly
    drop(out_tx);
    let _ = tokio::time::timeout(Duration::from_secs(1), writer).await;
}

/// An event for the page of the station's user: its active user (a shared station), else its owner.
fn tell_station_user(st: &AppState, station_id: &str, event: &str, data: Value) {
    if let Ok(Some(rec)) = st.db.get_station(station_id) {
        if let Some(uid) = rec.active_user_id.or(rec.owner_user_id) {
            st.event_hub.emit_to_user(&uid, event, data);
        }
    }
}

#[cfg(test)]
mod setup_page_tests {
    use super::*;

    fn connect(hub: &StationHub, id: &str, port: u16, peer: Option<&str>) {
        let (tx, _rx) = mpsc::unbounded_channel();
        hub.register(id.into(), port, peer.map(|p| p.parse().unwrap()), tx, Default::default());
    }

    #[test]
    fn a_station_setup_page_is_on_the_machine_it_connected_from() {
        let hub = StationHub::default();
        connect(&hub, "lan", 8080, Some("192.168.51.40"));
        connect(&hub, "here", 8080, Some("127.0.0.1"));
        connect(&hub, "here6", 8080, Some("::ffff:127.0.0.1"));
        connect(&hub, "mapped", 8081, Some("::ffff:192.168.51.41"));
        connect(&hub, "unknown", 8080, None);
        connect(&hub, "no-page", 0, Some("192.168.51.42"));
        assert_eq!(hub.snapshot("lan").setup_host.as_deref(), Some("192.168.51.40"));
        assert_eq!(hub.snapshot("lan").setup_port, Some(8080));
        assert_eq!(hub.snapshot("here").setup_host, None);
        assert_eq!(hub.snapshot("here6").setup_host, None);
        assert_eq!(hub.snapshot("mapped").setup_host.as_deref(), Some("192.168.51.41"));
        assert_eq!(hub.snapshot("unknown").setup_host, None);
        assert_eq!(hub.snapshot("no-page").setup_port, None);
        let gone = hub.snapshot("never-connected");
        assert!(!gone.connected && gone.setup_port.is_none() && gone.setup_host.is_none());
    }
}
