use crate::dropper::{find_feeders, pair_feeder, Dropper};
use crate::scanner::SharedScanner;
use crate::uploader::Uploader;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::Message;

const NAMESPACE: &str = "/station";
const STATUS_INTERVAL_MS: u64 = 200;
const PREVIEW_INTERVAL_MS: u64 = 80;

#[derive(Debug)]
enum OutMsg {
    Text(String),
    BinaryPair(String, Vec<u8>),
}

#[derive(Clone)]
pub struct ServerLink {
    pub connected: Arc<AtomicBool>,
    out_tx: Arc<Mutex<Option<mpsc::UnboundedSender<OutMsg>>>>,
    pending_acks: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>,
    next_ack_id: Arc<AtomicU64>,
    revisions: Arc<Mutex<(Option<String>, HashMap<String, i64>)>>,
    auto_capture_rev: Arc<Mutex<Option<Value>>>,
    scan_session: Arc<AtomicU64>,
    drop_owed: Arc<Mutex<Option<(String, u64)>>>,
    /// Preview pictures queued and not yet written: one at most (on a slow link the newest waits
    /// its turn instead of a queue of old ones growing)
    previews_queued: Arc<AtomicU64>,
}

impl ServerLink {
    pub fn new() -> Self {
        Self {
            connected: Arc::new(AtomicBool::new(false)),
            out_tx: Arc::new(Mutex::new(None)),
            pending_acks: Arc::new(Mutex::new(HashMap::new())),
            next_ack_id: Arc::new(AtomicU64::new(1)),
            revisions: Arc::new(Mutex::new((None, HashMap::new()))),
            auto_capture_rev: Arc::new(Mutex::new(None)),
            scan_session: Arc::new(AtomicU64::new(0)),
            drop_owed: Arc::new(Mutex::new(None)),
            previews_queued: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Relaxed)
    }

    pub fn current_session(&self) -> u64 {
        self.scan_session.load(Ordering::Relaxed)
    }

    pub fn owe_drop(&self, capture_id: String, session: u64, dropper_enabled: bool) {
        if dropper_enabled && session == self.current_session() {
            *self.drop_owed.lock().unwrap() = Some((capture_id, session));
        }
    }

    /// The dropper could not release the next card of a run (empty, a card stuck, the feeder
    /// away): auto-capture goes off, here and on the server (which tells the page why), rather
    /// than waiting for a card that will not come. Only for the run that asked: one started
    /// since is left alone.
    pub fn dropper_failed(&self, scanner: &crate::scanner::SharedScanner, session: u64, why: &str) {
        if session != self.current_session() {
            return;
        }
        {
            let mut st = scanner.state.lock().unwrap();
            if !st.auto_capture_enabled {
                return;
            }
            st.auto_capture_enabled = false;
        }
        self.scan_session.fetch_add(1, Ordering::Relaxed);
        *self.drop_owed.lock().unwrap() = None;
        tracing::warn!("Card dropper: no card released - auto-capture off");
        self.emit("dropper_failed", json!({ "error": why }));
    }

    /// An automatic capture could not be taken or saved (the disk full, the picture gone): the run
    /// stops here - auto-capture off, the card no longer "under review", no drop owed for it -
    /// and the server tells the page why, rather than the run waiting for an answer that will
    /// never come (nothing was sent)
    pub fn capture_failed(&self, scanner: &crate::scanner::SharedScanner, why: &str) {
        {
            let mut st = scanner.state.lock().unwrap();
            st.capture_pending = false;
            st.card_under_review = false;
            st.awaiting_new_card = false;
            st.auto_capture_enabled = false;
        }
        self.scan_session.fetch_add(1, Ordering::Relaxed);
        *self.drop_owed.lock().unwrap() = None;
        tracing::error!("Capture failed: {why} - auto-capture off");
        self.emit("capture_failed", json!({ "error": why }));
    }

    /// The server refused a capture for good: the run it belongs to ends as with a capture that
    /// failed (in review mode it waited for the review of a card the server never took); any other
    /// (taken by hand, or left from an earlier run) is only told
    pub fn capture_refused(
        &self,
        scanner: &crate::scanner::SharedScanner,
        capture_id: &str,
        release_session: Option<u64>,
        why: &str,
    ) {
        let waited_for = {
            let st = scanner.state.lock().unwrap();
            st.card_under_review && st.review_capture.as_deref() == Some(capture_id)
        };
        if waited_for || release_session == Some(self.current_session()) {
            self.capture_failed(scanner, why);
        } else {
            self.send_log(&format!("A card was not saved: {why}"), "error");
        }
    }

    /// Releases the next card of a run; a failure turns auto-capture off (dropper_failed)
    pub async fn release_next(
        &self,
        dropper: &crate::dropper::Dropper,
        scanner: &crate::scanner::SharedScanner,
        session: u64,
        reason: &str,
    ) {
        match dropper.release(reason).await {
            Ok(true) => scanner.state.lock().unwrap().awaiting_new_card = false,
            Ok(false) => {}
            Err(why) => self.dropper_failed(scanner, session, &why),
        }
    }

    pub fn emit(&self, event: &str, data: Value) {
        let packet = format!("42{NAMESPACE},{}", json!([event, data]));
        if let Some(tx) = self.out_tx.lock().unwrap().as_ref() {
            let _ = tx.send(OutMsg::Text(packet));
        }
    }

    pub fn emit_preview(&self, jpeg: Vec<u8>) {
        // Socket.IO v4 binary event: 451-/station,["preview",{"jpeg":{"_placeholder":true,"num":0}}] + binary frame
        let header = format!(
            "451-{NAMESPACE},{}",
            json!(["preview", {"jpeg": {"_placeholder": true, "num": 0}}])
        );
        if let Some(tx) = self.out_tx.lock().unwrap().as_ref() {
            if tx.send(OutMsg::BinaryPair(header, jpeg)).is_ok() {
                self.previews_queued.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    pub fn send_log(&self, message: &str, level: &str) {
        self.emit("log", json!({"message": message, "level": level}));
    }

    pub async fn call(&self, event: &str, data: Value, timeout: Duration) -> Option<Value> {
        let id = self.next_ack_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending_acks.lock().unwrap().insert(id, tx);
        let packet = format!("42{NAMESPACE},{id}{}", json!([event, data]));
        let sent = {
            self.out_tx
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|ch| ch.send(OutMsg::Text(packet)).is_ok())
        };
        if !sent {
            self.pending_acks.lock().unwrap().remove(&id);
            return None;
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(val)) => Some(val),
            _ => {
                self.pending_acks.lock().unwrap().remove(&id);
                None
            }
        }
    }

    fn filter_newer(&self, map: &serde_json::Map<String, Value>) -> HashMap<String, Value> {
        let rev = map.get("_revision").and_then(|v| v.as_array()).and_then(|a| {
            if a.len() == 2 {
                Some((a[0].as_str()?.to_string(), a[1].as_i64()?))
            } else {
                None
            }
        });
        let mut guard = self.revisions.lock().unwrap();
        let Some((start, num)) = rev else {
            return map
                .iter()
                .filter(|(k, _)| k.as_str() != "_revision")
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
        };
        if guard.0.as_deref() != Some(start.as_str()) {
            guard.0 = Some(start.clone());
            guard.1.clear();
        }
        let mut kept = HashMap::new();
        for (k, v) in map {
            if k == "_revision" {
                continue;
            }
            let prev = guard.1.get(k).copied().unwrap_or(i64::MIN);
            if num >= prev {
                guard.1.insert(k.clone(), num);
                kept.insert(k.clone(), v.clone());
                if k == "auto_capture_enabled" {
                    *self.auto_capture_rev.lock().unwrap() = Some(json!([start, num]));
                }
            }
        }
        kept
    }

    fn apply_set_map(
        &self,
        raw: &serde_json::Map<String, Value>,
        scanner: &SharedScanner,
        dropper: &Dropper,
        is_hello: bool,
    ) {
        let updates = self.filter_newer(raw);
        let mut started_scanning = false;
        {
            let mut st = scanner.state.lock().unwrap();
            if let Some(v) = updates.get("fast_scan_mode").and_then(|v| v.as_bool()) {
                st.fast_scan_mode = v;
            }
            if let Some(v) = updates.get("required_stable_frames").and_then(|v| v.as_u64()) {
                st.required_stable_frames = (v as usize).max(1);
            }
            if let Some(v) = updates.get("auto_capture_delay").and_then(|v| v.as_f64()) {
                st.auto_capture_delay = v;
            }
            if let Some(v) = updates.get("debug_trace_enabled").and_then(|v| v.as_bool()) {
                st.debug_trace_enabled = v;
            }
            if let Some(v) = updates.get("card_under_review").and_then(|v| v.as_bool()) {
                st.card_under_review = v;
            }
            if let Some(v) = updates.get("capture_pending").and_then(|v| v.as_bool()) {
                st.capture_pending = v;
            }
            if let Some(v) = updates.get("stable_frames").and_then(|v| v.as_u64()) {
                st.stable_frames = v as usize;
            }
            if let Some(v) = updates.get("auto_capture_enabled").and_then(|v| v.as_bool()) {
                let was = st.auto_capture_enabled;
                if v != was {
                    self.scan_session.fetch_add(1, Ordering::Relaxed);
                    *self.drop_owed.lock().unwrap() = None;
                }
                st.auto_capture_enabled = v;
                if v && !was && !is_hello {
                    started_scanning = true;
                }
            }
        }
        if let Some(drop_val) = updates.get("dropper") {
            match dropper.configure(Some(drop_val)) {
                Ok(cfg) => {
                    scanner.state.lock().unwrap().require_drop_signal = cfg.enabled;
                    if !cfg.enabled {
                        self.scan_session.fetch_add(1, Ordering::Relaxed);
                        *self.drop_owed.lock().unwrap() = None;
                    }
                }
                Err(e) => tracing::error!("Dropper settings refused: {e}"),
            }
        }
        if started_scanning && dropper.enabled() {
            let d = dropper.clone();
            let sc = scanner.clone();
            let l = self.clone();
            let sess = self.current_session();
            tokio::spawn(async move {
                l.release_next(&d, &sc, sess, "scanning started").await;
            });
        }
    }

    fn apply_saved_camera_settings(&self, settings: &serde_json::Map<String, Value>, scanner: &SharedScanner) {
        let mut st = scanner.state.lock().unwrap();
        if let Some(v) = settings.get("camera_rotation").and_then(|v| v.as_i64()) {
            st.rotation = (v as i32).rem_euclid(360);
        }
        if let Some(v) = settings.get("refocus_every").and_then(|v| v.as_i64()) {
            st.refocus_every = v as i32;
        }
        if let Some(v) = settings.get("refocus_on_drop").and_then(|v| v.as_f64()) {
            st.refocus_on_drop = v;
        }
        if let Some(v) = settings.get("fixed_area_enabled").and_then(|v| v.as_bool()) {
            st.fixed_area_enabled = v;
        }
        if let Some(arr) = settings.get("fixed_area").and_then(|v| v.as_array()) {
            if arr.len() == 4 {
                if let (Some(a), Some(b), Some(c), Some(d)) = (
                    arr[0].as_f64(),
                    arr[1].as_f64(),
                    arr[2].as_f64(),
                    arr[3].as_f64(),
                ) {
                    st.fixed_area = Some([a, b, c, d]);
                }
            }
        }
        if let Some(v) = settings.get("focus_value").and_then(|v| v.as_i64()) {
            st.focus_locked_value = Some(v);
            st.pending_focus_pos = Some(v);
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn handle_command(
        &self,
        payload: Value,
        scanner: &SharedScanner,
        dropper: &Dropper,
        uploader: &Uploader,
        http: &reqwest::Client,
        station_name: &str,
    ) -> Value {
        let method = payload.get("method").and_then(|v| v.as_str()).unwrap_or("");
        let args = payload
            .get("args")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let kwargs = payload
            .get("kwargs")
            .and_then(|v| v.as_object())
            .cloned()
            .unwrap_or_default();

        let res: Result<Value, String> = match method {
            "set_rotation" => {
                let deg = args.first().and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                let norm = deg.rem_euclid(360);
                if ![0, 90, 180, 270].contains(&norm) {
                    Err("Rotation must be 0, 90, 180 or 270".to_string())
                } else {
                    let mut st = scanner.state.lock().unwrap();
                    st.rotation = norm;
                    let fixed_off = st.fixed_area_enabled;
                    if fixed_off {
                        st.fixed_area_enabled = false;
                    }
                    drop(st);
                    self.emit("setting", json!({"key": "camera_rotation", "value": norm}));
                    Ok(json!(fixed_off))
                }
            }
            "set_refocus_every" => match args.first().and_then(|v| v.as_i64()) {
                Some(n) if (0..=100).contains(&n) => {
                    let mut st = scanner.state.lock().unwrap();
                    st.refocus_every = n as i32;
                    st.focus.captures_since_focus = 0;
                    drop(st);
                    self.emit("setting", json!({"key": "refocus_every", "value": n}));
                    Ok(Value::Null)
                }
                _ => Err("The focus check interval must be 0 (off) to 100 captures".to_string()),
            },
            "set_refocus_on_drop" => match args.first().and_then(|v| v.as_f64()) {
                Some(r) if (0.0..=0.9).contains(&r) => {
                    let mut st = scanner.state.lock().unwrap();
                    st.refocus_on_drop = r;
                    st.focus.capture_sharpness.clear();
                    drop(st);
                    self.emit("setting", json!({"key": "refocus_on_drop", "value": r}));
                    Ok(Value::Null)
                }
                _ => Err("The sharpness drop must be 0 (off) to 0.9".to_string()),
            },
            "set_fixed_area" => {
                let mut st = scanner.state.lock().unwrap();
                if let Some(en) = kwargs.get("enabled").and_then(|v| v.as_bool()) {
                    st.fixed_area_enabled = en;
                    self.emit("setting", json!({"key": "fixed_area_enabled", "value": en}));
                }
                if let Some(arr) = kwargs.get("area").and_then(|v| v.as_array()) {
                    if arr.len() == 4 {
                        if let (Some(a), Some(b), Some(c), Some(d)) = (
                            arr[0].as_f64(),
                            arr[1].as_f64(),
                            arr[2].as_f64(),
                            arr[3].as_f64(),
                        ) {
                            st.fixed_area = Some([a, b, c, d]);
                            self.emit("setting", json!({"key": "fixed_area", "value": [a, b, c, d]}));
                        }
                    }
                }
                Ok(Value::Null)
            }
            "set_detection_enabled" => {
                let en = args.first().and_then(|v| v.as_bool()).unwrap_or(true);
                scanner.state.lock().unwrap().enable_detection = en;
                Ok(Value::Null)
            }
            "set_continuous_autofocus" => {
                let en = args.first().and_then(|v| v.as_bool()).unwrap_or(true);
                let mut st = scanner.state.lock().unwrap();
                st.pending_autofocus = Some(en);
                if en {
                    st.focus_locked_value = None;
                    self.emit("setting", json!({"key": "focus_value", "value": Value::Null}));
                }
                Ok(json!(true))
            }
            "reset_focus" => {
                scanner.state.lock().unwrap().pending_reset_focus = true;
                self.emit("setting", json!({"key": "focus_value", "value": Value::Null}));
                Ok(json!(true))
            }
            "detected_area" => {
                let st = scanner.state.lock().unwrap();
                let area = st.last_detection.as_ref().and_then(|d| {
                    let f = st.current_frame.as_ref()?;
                    let (x1, y1, x2, y2) = d.bbox;
                    Some(json!([
                        x1 as f64 / f.w as f64,
                        y1 as f64 / f.h as f64,
                        x2 as f64 / f.w as f64,
                        y2 as f64 / f.h as f64,
                    ]))
                });
                Ok(area.unwrap_or(Value::Null))
            }
            "capture" => {
                // A capture is now or never: with no camera (none chosen, none found) or one
                // already being taken, the click is refused at once - never kept for later
                let refused = {
                    let mut st = scanner.state.lock().unwrap();
                    if !st.camera_open || st.current_frame.is_none() {
                        Some(match &st.camera_error {
                            Some(e) => format!("No camera on this station ({e}): choose one on its setup page"),
                            None => "No camera on this station yet: choose one on its setup page".to_string(),
                        })
                    } else if st.manual_capture_running {
                        Some("A capture is already being taken".to_string())
                    } else {
                        st.manual_capture_running = true;
                        None
                    }
                };
                if let Some(why) = refused {
                    Err(why)
                } else {
                    let sc = scanner.clone();
                    let up = uploader.clone();
                    let link = self.clone();
                    tokio::spawn(async move {
                        let sc_done = sc.clone();
                        if let Some((num, cap)) = tokio::task::spawn_blocking(move || sc.capture_now())
                            .await
                            .ok()
                            .flatten()
                        {
                            let cid = uuid::Uuid::new_v4().simple().to_string();
                            link.emit("captured", json!({"number": num}));
                            up.enqueue(cap.image_path, "review", cap.foil_is_image, cid, None, cap.frame);
                        } else {
                            link.send_log("Failed to capture image", "error");
                        }
                        sc_done.state.lock().unwrap().manual_capture_running = false;
                    });
                    Ok(Value::Null)
                }
            }
            "drop_card" => {
                if !dropper.enabled() {
                    Err("The card dropper is off".to_string())
                } else if dropper.pulse("a test from the Settings page").await {
                    scanner.state.lock().unwrap().awaiting_new_card = false;
                    Ok(json!(dropper.state().pulses))
                } else {
                    Err(dropper
                        .state()
                        .error
                        .unwrap_or_else(|| "Could not release a card".to_string()))
                }
            }
            "find_feeders" => {
                match tokio::task::spawn_blocking(find_feeders).await {
                    Ok(Ok(list)) => Ok(serde_json::to_value(list).unwrap_or(json!([]))),
                    Ok(Err(e)) => Err(e),
                    Err(e) => Err(e.to_string()),
                }
            }
            "pair_feeder" => {
                let ip = args.first().and_then(|v| v.as_str()).unwrap_or("");
                let key = args.get(1).and_then(|v| v.as_str()).unwrap_or("");
                pair_feeder(http, ip, key, station_name).await
            }
            _ => Err(format!("Unknown method: {method}")),
        };

        let st_payload = scanner.state_payload(
            serde_json::to_value(dropper.state()).unwrap_or(Value::Null),
            self.auto_capture_rev.lock().unwrap().clone(),
        );
        match res {
            Ok(result) => json!({"ok": true, "result": result, "state": st_payload}),
            Err(error) => json!({"ok": false, "error": error, "state": st_payload}),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn run_forever(
        self,
        server_url: String,
        station_id: String,
        station_name: String,
        token: String,
        setup_port: u16,
        scanner: SharedScanner,
        dropper: Dropper,
        uploader: Uploader,
        http: reqwest::Client,
        mut shutdown: watch::Receiver<bool>,
    ) {
        let ws_base = server_url
            .replacen("https://", "wss://", 1)
            .replacen("http://", "ws://", 1);
        let ws_url = format!("{ws_base}/socket.io/?EIO=4&transport=websocket");

        let mut backoff = 1u64;
        while !*shutdown.borrow() {
            tracing::info!("Connecting to server {server_url}...");
            match tokio_tungstenite::connect_async(&ws_url).await {
                Ok((ws_stream, _)) => {
                    backoff = 1;
                    self.run_connection(
                        ws_stream,
                        &station_id,
                        &station_name,
                        &token,
                        setup_port,
                        &scanner,
                        &dropper,
                        &uploader,
                        &http,
                        &mut shutdown,
                    )
                    .await;
                    self.connected.store(false, Ordering::Relaxed);
                    scanner.state.lock().unwrap().preview_wanted = false;
                    *self.out_tx.lock().unwrap() = None;
                    self.pending_acks.lock().unwrap().clear();
                    if !*shutdown.borrow() {
                        tracing::warn!("Disconnected from server - reconnecting");
                    }
                }
                Err(e) => {
                    tracing::warn!("Could not connect to {server_url} ({e}) - retrying in {backoff}s");
                }
            }
            if *shutdown.borrow() {
                break;
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(backoff)) => {},
                _ = shutdown.changed() => break,
            }
            backoff = (backoff * 2).min(15);
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_connection<S>(
        &self,
        ws_stream: tokio_tungstenite::WebSocketStream<S>,
        station_id: &str,
        station_name: &str,
        token: &str,
        setup_port: u16,
        scanner: &SharedScanner,
        dropper: &Dropper,
        uploader: &Uploader,
        http: &reqwest::Client,
        shutdown: &mut watch::Receiver<bool>,
    ) where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let (mut write, mut read) = ws_stream.split();
        let (tx, mut rx) = mpsc::unbounded_channel::<OutMsg>();
        *self.out_tx.lock().unwrap() = Some(tx.clone());
        self.previews_queued.store(0, Ordering::Relaxed);
        let queued = self.previews_queued.clone();

        let writer = tokio::spawn(async move {
            while let Some(msg) = rx.recv().await {
                match msg {
                    OutMsg::Text(s) => {
                        if write.send(Message::Text(s.into())).await.is_err() {
                            break;
                        }
                    }
                    OutMsg::BinaryPair(hdr, bin) => {
                        // Never below 0 (a reconnect set it to 0 while this one was still writing)
                        let _ = queued.try_update(Ordering::Relaxed, Ordering::Relaxed, |v| Some(v.saturating_sub(1)));
                        if write.send(Message::Text(hdr.into())).await.is_err() {
                            break;
                        }
                        if write.send(Message::Binary(bin.into())).await.is_err() {
                            break;
                        }
                    }
                }
            }
        });

        let mut ns_connected = false;
        let mut status_tick = tokio::time::interval(Duration::from_millis(STATUS_INTERVAL_MS));
        let mut preview_tick = tokio::time::interval(Duration::from_millis(PREVIEW_INTERVAL_MS));
        let mut probe_tick = tokio::time::interval(Duration::from_secs(5));
        let mut last_sent_preview_id = 0u64;
        // The server pings every 25 s: nothing heard for 50 s is a server gone without closing
        // (asleep, unplugged): the connection is dropped and made again, not kept for minutes
        let mut last_heard = std::time::Instant::now();
        let mut silence_tick = tokio::time::interval(Duration::from_secs(5));
        // The status: 5 a second while the camera works (the page's live state, a preview asked
        // for), once a second while it rests
        let mut last_status = std::time::Instant::now() - Duration::from_secs(10);

        loop {
            tokio::select! {
                _ = shutdown.changed() => break,
                _ = silence_tick.tick() => {
                    if last_heard.elapsed() > Duration::from_secs(50) {
                        tracing::warn!("Nothing from the server for 50 s: connecting again");
                        break;
                    }
                }
                _ = status_tick.tick(), if ns_connected => {
                    let resting = {
                        let st = scanner.state.lock().unwrap();
                        !st.preview_wanted && !st.auto_capture_enabled && !st.capture_pending && !st.manual_capture_running
                    };
                    if resting && last_status.elapsed() < Duration::from_secs(1) {
                        continue;
                    }
                    last_status = std::time::Instant::now();
                    let link = self.clone();
                    let sc = scanner.clone();
                    let dr = dropper.clone();
                    tokio::spawn(async move {
                        let st = sc.state_payload(
                            serde_json::to_value(dr.state()).unwrap_or(Value::Null),
                            link.auto_capture_rev.lock().unwrap().clone(),
                        );
                        let det = sc.get_detection_status();
                        if let Some(ans) = link.call("status", json!({"state": st, "detection": det}), Duration::from_secs(3)).await {
                            let want = ans.get("preview").and_then(|v| v.as_bool()).unwrap_or(false);
                            sc.state.lock().unwrap().preview_wanted = want;
                        }
                    });
                }
                _ = preview_tick.tick(), if ns_connected => {
                    let to_send = {
                        let st = scanner.state.lock().unwrap();
                        if st.preview_wanted && self.previews_queued.load(Ordering::Relaxed) == 0 {
                            st.latest_preview_jpeg.as_ref().and_then(|(id, jpg)| {
                                if *id != last_sent_preview_id {
                                    Some((*id, jpg.clone()))
                                } else {
                                    None
                                }
                            })
                        } else {
                            None
                        }
                    };
                    if let Some((id, jpg)) = to_send {
                        last_sent_preview_id = id;
                        self.emit_preview(jpg);
                    }
                }
                _ = probe_tick.tick(), if ns_connected => {
                    let dr = dropper.clone();
                    let link = self.clone();
                    tokio::spawn(async move {
                        if let Some(moved) = dr.probe().await {
                            link.emit("feeder_ip", json!({
                                "mac": moved.mac,
                                "ip": moved.ip,
                                "name": moved.name,
                            }));
                        }
                    });
                }
                frame = read.next() => {
                    let Some(Ok(msg)) = frame else { break };
                    last_heard = std::time::Instant::now();
                    let Message::Text(text) = msg else { continue };
                    let s = text.as_str();
                    if s.starts_with('0') {
                        // Engine.IO open -> connect /station namespace with auth
                        let auth = json!({
                            "id": station_id,
                            "name": station_name,
                            "token": token,
                            "setup_port": setup_port,
                        });
                        let _ = tx.send(OutMsg::Text(format!("40{NAMESPACE},{auth}")));
                    } else if s == "2" {
                        // Engine.IO ping -> pong
                        let _ = tx.send(OutMsg::Text("3".to_string()));
                    } else if s.starts_with(&format!("40{NAMESPACE}")) {
                        ns_connected = true;
                        self.connected.store(true, Ordering::Relaxed);
                        tracing::info!("Connected to server namespace {NAMESPACE} as {station_id}");
                        let link = self.clone();
                        let sc = scanner.clone();
                        let dr = dropper.clone();
                        tokio::spawn(async move {
                            for delay in [0u64, 1, 2, 5, 10, 30] {
                                if delay > 0 {
                                    tokio::time::sleep(Duration::from_secs(delay)).await;
                                }
                                if !link.is_connected() {
                                    break;
                                }
                                if let Some(ans) = link.call("hello", json!({}), Duration::from_secs(5)).await {
                                    if let Some(settings) = ans.get("settings").and_then(|v| v.as_object()) {
                                        link.apply_saved_camera_settings(settings, &sc);
                                    }
                                    if let Some(set_map) = ans.get("set").and_then(|v| v.as_object()) {
                                        link.apply_set_map(set_map, &sc, &dr, true);
                                    }
                                    break;
                                }
                            }
                        });
                    } else if s.starts_with(&format!("44{NAMESPACE}")) {
                        tracing::error!("Server rejected station connection: {s}");
                        break;
                    } else if let Some(rest) = s.strip_prefix(&format!("43{NAMESPACE},")) {
                        // Ack response: <id><json array>
                        if let Some(idx) = rest.find('[') {
                            if let Ok(ack_id) = rest[..idx].parse::<u64>() {
                                if let Ok(arr) = serde_json::from_str::<Vec<Value>>(&rest[idx..]) {
                                    let val = arr.into_iter().next().unwrap_or(Value::Null);
                                    if let Some(waiter) = self.pending_acks.lock().unwrap().remove(&ack_id) {
                                        let _ = waiter.send(val);
                                    }
                                }
                            }
                        }
                    } else if let Some(rest) = s.strip_prefix(&format!("42{NAMESPACE},")) {
                        // Incoming server event: optional <ack_id> + ["event", payload]
                        let Some(idx) = rest.find('[') else { continue };
                        let ack_id = rest[..idx].parse::<u64>().ok();
                        let Ok(arr) = serde_json::from_str::<Vec<Value>>(&rest[idx..]) else { continue };
                        let Some(ev_name) = arr.first().and_then(|v| v.as_str()) else { continue };
                        let payload = arr.get(1).cloned().unwrap_or(Value::Null);

                        match ev_name {
                            "set" => {
                                if let Some(map) = payload.as_object() {
                                    self.apply_set_map(map, scanner, dropper, false);
                                }
                            }
                            "review_done" => {
                                if let Some(cid) = payload.get("capture_id").and_then(|v| v.as_str()) {
                                    let owed = {
                                        let mut g = self.drop_owed.lock().unwrap();
                                        if g.as_ref().is_some_and(|(id, _)| id == cid) {
                                            g.take()
                                        } else {
                                            None
                                        }
                                    };
                                    if let Some((_, sess)) = owed {
                                        if sess == self.current_session() && dropper.enabled() {
                                            let d = dropper.clone();
                                            let sc = scanner.clone();
                                            let l = self.clone();
                                            tokio::spawn(async move {
                                                if !crate::release_after_focus(&sc, &l, sess).await {
                                                    return;
                                                }
                                                l.release_next(&d, &sc, sess, "review done").await;
                                            });
                                        }
                                    }
                                }
                            }
                            "command" => {
                                let link = self.clone();
                                let sc = scanner.clone();
                                let dr = dropper.clone();
                                let up = uploader.clone();
                                let http_c = http.clone();
                                let sname = station_name.to_string();
                                let tx_c = tx.clone();
                                tokio::spawn(async move {
                                    let reply = link
                                        .handle_command(payload, &sc, &dr, &up, &http_c, &sname)
                                        .await;
                                    if let Some(aid) = ack_id {
                                        let pkt = format!("43{NAMESPACE},{aid}{}", json!([reply]));
                                        let _ = tx_c.send(OutMsg::Text(pkt));
                                    }
                                });
                            }
                            _ => {}
                        }
                    }
                }
            }
        }

        writer.abort();
    }
}
