use chrono::Local;
use reqwest::multipart::{Form, Part};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Notify;

const NOTE_SUFFIX: &str = ".upload.json";
const PARK_AFTER_ANSWERS: u32 = 20;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CaptureNote {
    capture_id: String,
    mode: String,
    #[serde(default)]
    foil_is_image: bool,
    image: String,
    foil: Option<String>,
    frame: Option<String>,
    frame_meta: Option<Value>,
    server: String,
    station: String,
    taken: String,
    /// When the picture was taken (epoch ms), sent as `captured_at_ms` so the server can tell a
    /// card photographed twice from the next copy of it. Absent in notes from older versions.
    #[serde(default)]
    taken_ms: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct UploadItem {
    pub image: PathBuf,
    pub foil: Option<PathBuf>,
    pub frame: Option<PathBuf>,
    pub frame_meta: Option<Value>,
    pub mode: String,
    pub foil_is_image: bool,
    pub capture_id: String,
    pub server: String,
    pub station: String,
    pub taken: String,
    pub taken_ms: Option<i64>,
    pub release_session: Option<u64>,
    pub odd_answers: u32,
    pub parked: bool,
}

struct UploaderInner {
    queue: VecDeque<UploadItem>,
    held: Vec<UploadItem>,
    in_flight: bool,
}

#[derive(Clone)]
pub struct Uploader {
    captures_dir: PathBuf,
    server: String,
    station_id: String,
    station_name: String,
    token: String,
    http: reqwest::Client,
    inner: Arc<Mutex<UploaderInner>>,
    notify: Arc<Notify>,
}

fn note_path_for(image: &Path) -> PathBuf {
    let stem = image.file_stem().and_then(|s| s.to_str()).unwrap_or("card");
    image.with_file_name(format!("{stem}{NOTE_SUFFIX}"))
}

impl Uploader {
    pub fn new(
        captures_dir: PathBuf,
        server: String,
        station_id: String,
        station_name: String,
        token: String,
        http: reqwest::Client,
    ) -> Self {
        let _ = fs::create_dir_all(&captures_dir);
        Self {
            captures_dir,
            server,
            station_id,
            station_name,
            token,
            http,
            inner: Arc::new(Mutex::new(UploaderInner {
                queue: VecDeque::new(),
                held: Vec::new(),
                in_flight: false,
            })),
            notify: Arc::new(Notify::new()),
        }
    }

    fn write_note(&self, item: &UploadItem) {
        let note = CaptureNote {
            capture_id: item.capture_id.clone(),
            mode: item.mode.clone(),
            foil_is_image: item.foil_is_image,
            image: item.image.file_name().unwrap_or_default().to_string_lossy().to_string(),
            foil: item.foil.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()),
            frame: item.frame.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()),
            frame_meta: item.frame_meta.clone(),
            server: self.server.clone(),
            station: self.station_id.clone(),
            taken: item.taken.clone(),
            taken_ms: item.taken_ms,
        };
        let path = note_path_for(&item.image);
        let tmp = path.with_extension("tmp");
        if let Ok(text) = serde_json::to_string_pretty(&note) {
            if fs::write(&tmp, text).is_ok() {
                let _ = fs::rename(&tmp, &path);
            }
        }
    }

    fn remove_capture(item: &UploadItem, keep_pictures: bool) {
        let _ = fs::remove_file(note_path_for(&item.image));
        if !keep_pictures {
            let _ = fs::remove_file(&item.image);
            if let Some(ref f) = item.foil {
                let _ = fs::remove_file(f);
            }
            if let Some(ref fr) = item.frame {
                let _ = fs::remove_file(fr);
            }
        }
    }

    pub fn load_pending(&self) {
        let Ok(entries) = fs::read_dir(&self.captures_dir) else { return };
        let mut notes: Vec<(std::time::SystemTime, PathBuf)> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(NOTE_SUFFIX)))
            .map(|p| {
                let mt = p.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
                (mt, p)
            })
            .collect();
        notes.sort_by_key(|(t, _)| *t);

        let mut queued = 0usize;
        let mut inner = self.inner.lock().unwrap();
        for (_, path) in notes {
            let Ok(text) = fs::read_to_string(&path) else { continue };
            let Ok(note) = serde_json::from_str::<CaptureNote>(&text) else { continue };
            let img_path = path.with_file_name(&note.image);
            if !img_path.is_file() {
                let _ = fs::remove_file(&path);
                continue;
            }
            let item = UploadItem {
                image: img_path,
                foil: note.foil.map(|n| path.with_file_name(n)),
                frame: note.frame.map(|n| path.with_file_name(n)),
                frame_meta: note.frame_meta,
                mode: note.mode,
                foil_is_image: note.foil_is_image,
                capture_id: note.capture_id,
                server: note.server.clone(),
                station: note.station.clone(),
                taken: note.taken,
                taken_ms: note.taken_ms,
                release_session: None,
                odd_answers: 0,
                parked: false,
            };
            if note.server == self.server && note.station == self.station_id {
                inner.queue.push_back(item);
                queued += 1;
            } else {
                inner.held.push(item);
            }
        }
        let held_count = inner.held.len();
        drop(inner);
        if queued > 0 {
            tracing::info!("{queued} pending capture(s) from before restart queued for upload");
            self.notify.notify_one();
        }
        if held_count > 0 {
            tracing::warn!("{held_count} capture(s) taken for another server/station held for setup page");
        }
    }

    pub fn enqueue(
        &self,
        image: PathBuf,
        mode: &str,
        foil_is_image: bool,
        capture_id: String,
        release_session: Option<u64>,
        // With debug trace on: the frame the card was cut from, and its metadata
        frame: Option<(PathBuf, Value)>,
    ) {
        let (frame, frame_meta) = match frame {
            Some((path, meta)) => (Some(path), Some(meta)),
            None => (None, None),
        };
        let item = UploadItem {
            image,
            foil: None,
            frame,
            frame_meta,
            mode: mode.to_string(),
            foil_is_image,
            capture_id,
            server: self.server.clone(),
            station: self.station_id.clone(),
            taken: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            taken_ms: Some(Local::now().timestamp_millis()),
            release_session,
            odd_answers: 0,
            parked: false,
        };
        self.write_note(&item);
        self.inner.lock().unwrap().queue.push_back(item);
        self.notify.notify_one();
    }

    pub fn pending_count(&self) -> usize {
        let inner = self.inner.lock().unwrap();
        inner.queue.len() + usize::from(inner.in_flight)
    }

    pub fn held_summary(&self) -> Option<Value> {
        let inner = self.inner.lock().unwrap();
        let first = inner.held.first()?;
        let parked = inner.held.iter().filter(|i| i.parked).count();
        Some(json!({
            "count": inner.held.len(),
            "server": first.server,
            "station": first.station,
            "oldest": first.taken,
            "parked": parked,
        }))
    }

    pub fn send_held(&self) -> usize {
        let held = {
            let mut inner = self.inner.lock().unwrap();
            std::mem::take(&mut inner.held)
        };
        let n = held.len();
        for mut item in held {
            item.server = self.server.clone();
            item.station = self.station_id.clone();
            item.parked = false;
            item.odd_answers = 0;
            self.write_note(&item);
            self.inner.lock().unwrap().queue.push_back(item);
        }
        if n > 0 {
            self.notify.notify_one();
        }
        n
    }

    pub fn delete_held(&self) -> usize {
        let held = {
            let mut inner = self.inner.lock().unwrap();
            std::mem::take(&mut inner.held)
        };
        let n = held.len();
        for item in &held {
            Self::remove_capture(item, false);
        }
        n
    }

    /// Sends the queue; `on_answer` hears of each capture the server took (with the status it
    /// gave) or refused for good (with why)
    pub async fn run_loop<F>(self, mut shutdown: tokio::sync::watch::Receiver<bool>, on_answer: F)
    where
        F: Fn(&UploadItem, UploadAnswer<'_>) + Send + Sync + 'static,
    {
        loop {
            if *shutdown.borrow() {
                break;
            }
            let next_item = {
                let mut inner = self.inner.lock().unwrap();
                if let Some(it) = inner.queue.pop_front() {
                    inner.in_flight = true;
                    Some(it)
                } else {
                    inner.in_flight = false;
                    None
                }
            };
            let Some(mut item) = next_item else {
                tokio::select! {
                    _ = self.notify.notified() => {},
                    _ = shutdown.changed() => break,
                    _ = tokio::time::sleep(Duration::from_millis(500)) => {},
                }
                continue;
            };

            let mut delay = 1.0f64;
            while !*shutdown.borrow() {
                match self.send_once(&item).await {
                    UploadVerdict::Accepted(status) => {
                        Self::remove_capture(&item, false);
                        on_answer(&item, UploadAnswer::Accepted(status.as_deref()));
                        break;
                    }
                    UploadVerdict::Refused(why) => {
                        Self::remove_capture(&item, true);
                        on_answer(&item, UploadAnswer::Refused(&why));
                        break;
                    }
                    UploadVerdict::Retry(odd) => {
                        if odd {
                            item.odd_answers += 1;
                            if item.odd_answers >= PARK_AFTER_ANSWERS {
                                item.parked = true;
                                item.odd_answers = 0;
                                tracing::error!("{} parked after {PARK_AFTER_ANSWERS} odd answers", item.image.display());
                                self.inner.lock().unwrap().held.push(item);
                                break;
                            }
                        }
                        tokio::select! {
                            _ = tokio::time::sleep(Duration::from_secs_f64(delay)) => {},
                            _ = shutdown.changed() => break,
                        }
                        delay = (delay * 2.0).min(15.0);
                    }
                }
            }
            self.inner.lock().unwrap().in_flight = false;
        }
    }

    async fn send_once(&self, item: &UploadItem) -> UploadVerdict {
        let bytes = match fs::read(&item.image) {
            Ok(b) => b,
            Err(_) => {
                tracing::error!("{} is gone - nothing to send", item.image.display());
                return UploadVerdict::Refused("its picture is gone from the station".into());
            }
        };
        let fname = item.image.file_name().unwrap_or_default().to_string_lossy().to_string();
        let mut form = Form::new()
            .part("image", Part::bytes(bytes).file_name(fname.clone()).mime_str("image/jpeg").unwrap())
            .text("name", self.station_name.clone())
            .text("camera", "1")
            .text("mode", item.mode.clone())
            .text("wait", "0")
            .text("capture_id", item.capture_id.clone())
            .text("foil_is_image", if item.foil_is_image { "1" } else { "0" });
        if let Some(ms) = item.taken_ms {
            form = form.text("captured_at_ms", ms.to_string());
        }

        if let Some(ref foil) = item.foil {
            if let Ok(fb) = fs::read(foil) {
                let fn_ = foil.file_name().unwrap_or_default().to_string_lossy().to_string();
                form = form.part("foil_image", Part::bytes(fb).file_name(fn_).mime_str("image/jpeg").unwrap());
            }
        }
        if let Some(ref frame) = item.frame {
            if let Ok(frb) = fs::read(frame) {
                let fn_ = frame.file_name().unwrap_or_default().to_string_lossy().to_string();
                form = form.part("frame", Part::bytes(frb).file_name(fn_).mime_str("image/jpeg").unwrap());
            }
        }
        if let Some(ref meta) = item.frame_meta {
            form = form.text("frame_meta", meta.to_string());
        }

        let url = format!("{}/api/stations/{}/captures", self.server, self.station_id);
        let mut req = self.http.post(&url).timeout(Duration::from_secs(90)).multipart(form);
        if !self.token.is_empty() {
            req = req.header("X-Station-Token", &self.token);
        }
        let resp = match req.send().await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("Could not send {fname} ({e}) - retrying");
                return UploadVerdict::Retry(false);
            }
        };
        let status_code = resp.status().as_u16();
        let body: Option<Value> = resp.json().await.ok();
        if (status_code == 200 || status_code == 202)
            && body.as_ref().and_then(|b| b.get("capture")).and_then(|c| c.as_i64()).is_some()
        {
            let answer_status = body
                .as_ref()
                .and_then(|b| b.get("status"))
                .and_then(|s| s.as_str())
                .map(|s| s.to_string());
            return UploadVerdict::Accepted(answer_status);
        }
        if status_code == 413
            || (status_code == 400
                && body.as_ref().and_then(|b| b.get("success")).and_then(|s| s.as_bool()) == Some(false))
        {
            tracing::error!("Server refused {fname} ({status_code}): {:?}", body);
            let why = body
                .as_ref()
                .and_then(|b| b.get("error").or_else(|| b.get("message")))
                .and_then(|v| v.as_str())
                .unwrap_or(if status_code == 413 { "the picture is too large" } else { "no reason given" })
                .chars()
                .take(160)
                .collect::<String>();
            return UploadVerdict::Refused(format!("the server refused the picture ({why})"));
        }
        tracing::warn!("Unexpected answer {status_code} for {fname} - retrying");
        UploadVerdict::Retry(true)
    }
}

/// What became of a capture sent to the server
pub enum UploadAnswer<'a> {
    /// Taken, with the status the server gave it (card_back, ...)
    Accepted(Option<&'a str>),
    /// Refused for good, with why: it is not sent again (its pictures are kept on the station)
    Refused(&'a str),
}

enum UploadVerdict {
    Accepted(Option<String>),
    Refused(String),
    Retry(bool),
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// A capture the server refuses for good is reported with the server's reason (the run it
    /// belongs to ends on it), not dropped in silence; its pictures stay on the station
    #[tokio::test]
    async fn a_refused_capture_is_reported_with_the_reason() {
        let app = axum::Router::new().route(
            "/api/stations/{id}/captures",
            axum::routing::post(|| async {
                (
                    axum::http::StatusCode::BAD_REQUEST,
                    axum::Json(json!({"success": false, "error": "not a picture"})),
                )
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let dir = std::env::temp_dir().join(format!("card-station-refused-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let image = dir.join("card_1_1.jpg");
        fs::write(&image, b"\xff\xd8 not really a picture").unwrap();
        let up = Uploader::new(dir.clone(), format!("http://{addr}"), "desk".into(), "Desk".into(), String::new(), reqwest::Client::new());
        up.enqueue(image.clone(), "review", true, "cap-1".into(), Some(7), None);

        let heard: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let h = heard.clone();
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let run = tokio::spawn(up.clone().run_loop(stop_rx, move |item, answer| {
            let what = match answer {
                UploadAnswer::Accepted(_) => "accepted".to_string(),
                UploadAnswer::Refused(why) => format!("refused {} {why}", item.capture_id),
            };
            h.lock().unwrap().push(what);
        }));
        let until = std::time::Instant::now() + Duration::from_secs(10);
        while heard.lock().unwrap().is_empty() && std::time::Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let _ = stop_tx.send(true);
        let _ = tokio::time::timeout(Duration::from_secs(5), run).await;
        srv.abort();
        assert_eq!(
            heard.lock().unwrap().as_slice(),
            ["refused cap-1 the server refused the picture (not a picture)".to_string()]
        );
        assert!(image.exists(), "the picture is kept");
        assert!(!note_path_for(&image).exists(), "it is not sent again");
        let _ = fs::remove_dir_all(&dir);
    }

    /// A plain-text 413 (Axum's body limit, a reverse proxy) is reported as refused immediately,
    /// not retried 20 times and parked silently
    #[tokio::test]
    async fn a_plain_text_413_is_reported_as_refused() {
        let app = axum::Router::new().route(
            "/api/stations/{id}/captures",
            axum::routing::post(|| async {
                (axum::http::StatusCode::PAYLOAD_TOO_LARGE, "length limit exceeded")
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let dir = std::env::temp_dir().join(format!("card-station-413-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let image = dir.join("card_1_1.jpg");
        fs::write(&image, b"\xff\xd8 big").unwrap();
        let up = Uploader::new(dir.clone(), format!("http://{addr}"), "desk".into(), "Desk".into(), String::new(), reqwest::Client::new());
        up.enqueue(image.clone(), "review", true, "cap-413".into(), None, None);

        let heard: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let h = heard.clone();
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let run = tokio::spawn(up.clone().run_loop(stop_rx, move |item, answer| {
            let what = match answer {
                UploadAnswer::Accepted(_) => "accepted".to_string(),
                UploadAnswer::Refused(why) => format!("refused {} {why}", item.capture_id),
            };
            h.lock().unwrap().push(what);
        }));
        let until = std::time::Instant::now() + Duration::from_secs(10);
        while heard.lock().unwrap().is_empty() && std::time::Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let _ = stop_tx.send(true);
        let _ = tokio::time::timeout(Duration::from_secs(5), run).await;
        srv.abort();
        assert_eq!(
            heard.lock().unwrap().as_slice(),
            ["refused cap-413 the server refused the picture (the picture is too large)".to_string()]
        );
        assert!(image.exists(), "the picture is kept");
        assert!(!note_path_for(&image).exists(), "it is not sent again");
        let _ = fs::remove_dir_all(&dir);
    }
}
