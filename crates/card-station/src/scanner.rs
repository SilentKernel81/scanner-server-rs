use crate::camera::{decode_frame, encode_jpeg, UsbCamera};
use crate::config::{camera_index_from, StationRuntimeConfig};
use crate::corner_net::CornerNet;
use crate::debug_trace::DebugTrace;
use crate::detector::{bbox_from_corners, warp_card, Detection, ObjectDetector};
use crate::focus::{self, FocusContext, FocusJob, FocusRuns, Lens};
use card_cv::geom::Point;
use card_cv::img::{laplacian_variance, laplacian_variance_rgb_roi, resize_area_rgb, ImgRgb};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub struct CapturedCard {
    pub image_path: PathBuf,
    pub foil_is_image: bool,
    /// With debug trace on: the frame the card was cut from, and what was decided on it.
    pub frame: Option<(PathBuf, Value)>,
}

#[derive(Clone)]
pub struct SharedScanner {
    pub state: Arc<Mutex<ScannerState>>,
    pub cfg: Arc<StationRuntimeConfig>,
    pub camera_source: Arc<Mutex<String>>,
    /// The capture loop's detector, shared with a capture for its full-resolution corners
    pub detector: Arc<std::sync::OnceLock<Arc<ObjectDetector>>>,
}

pub struct ScannerState {
    pub camera_open: bool,
    pub camera_error: Option<String>,
    pub frame_rate: f64,
    pub frame_id: u64,
    pub preview_wanted: bool,
    pub wake_until: Instant,

    // Controls / settings mirrored with server
    pub auto_capture_enabled: bool,
    pub fast_scan_mode: bool,
    pub card_under_review: bool,
    /// The capture `card_under_review` waits for (its id)
    pub review_capture: Option<String>,
    pub capture_pending: bool,
    /// A Capture clicked on the server's page is being taken (another click meanwhile is refused)
    pub manual_capture_running: bool,
    /// The last frame's card search ran on it (false: the one before's was reused, preview only)
    pub detection_fresh: bool,
    pub require_drop_signal: bool,
    pub enable_detection: bool,
    pub debug_trace_enabled: bool,
    pub rotation: i32,
    pub refocus_every: i32,
    pub refocus_on_drop: f64,
    pub fixed_area_enabled: bool,
    pub fixed_area: Option<[f64; 4]>,
    pub required_stable_frames: usize,
    pub auto_capture_delay: f64,
    pub focus_locked_value: Option<i64>,
    pub focus_range: Option<(i64, i64)>,
    pub focus_sweep_running: bool,
    pub focus_probe_running: bool,

    // Detection & settling
    pub card_detected: bool,
    pub card_clipped: bool,
    pub clipped_since: Option<Instant>,
    pub stable_frames: usize,
    pub awaiting_new_card: bool,
    pub card_in_focus: bool,
    pub missing_frames: usize,
    pub last_auto_capture: Option<Instant>,
    pub settled_corners: Option<[Point; 4]>,
    /// Recent settled frames' corners for median consensus at capture time (reduces single-frame jitter)
    pub settled_history: Vec<[Point; 4]>,
    /// Consecutive jitter/blur misses during settling (1-frame grace before resetting stable_frames)
    pub jitter_misses: usize,
    /// Previous card-ROI mean luminance (guards against capturing mid-auto-exposure ramp)
    pub last_roi_luma: Option<f32>,
    /// 8x8 grayscale thumbnail of the card ROI at capture (suppresses stationary glare flickers)
    pub captured_thumb: Option<((usize, usize, usize, usize), [u8; 64])>,
    pub last_detection: Option<Detection>,
    pub current_frame: Option<ImgRgb>,
    pub whole_frame: Option<ImgRgb>,
    pub latest_raw_mjpg: Option<Vec<u8>>,
    pub half_res: bool,
    pub latest_preview_jpeg: Option<(u64, Vec<u8>)>,

    // Pending commands for the capture thread
    pub pending_autofocus: Option<bool>,
    pub pending_focus_pos: Option<i64>,
    pub pending_reset_focus: bool,
    pub capture_number: u64,

    // Keeping the locked focus sharp (focus.rs)
    pub focus: FocusRuns,
    pub pending_focus_job: Option<FocusJob>,
    pub previous_capture_at: Option<Instant>,
}

impl ScannerState {
    pub fn focus_context(&self) -> FocusContext {
        FocusContext {
            locked: self.focus_locked_value,
            range: self.focus_range,
            busy: self.focus_sweep_running || self.focus_probe_running || self.pending_focus_job.is_some(),
            refocus_every: self.refocus_every,
            refocus_on_drop: self.refocus_on_drop,
        }
    }
}

/// How long a card release waits for a focus check or a sweep to end (legacy `DROP_WAIT_FOR_FOCUS`;
/// a sweep takes ~13 s here). A card dropped meanwhile spoils the check.
pub const DROP_WAIT_FOR_FOCUS: Duration = Duration::from_secs(20);
/// How long the capture beep (the signal to drop the next card by hand) waits for a check that
/// capture started (legacy: 2.5 s).
pub const BEEP_WAIT_FOR_FOCUS: Duration = Duration::from_millis(2500);

impl SharedScanner {
    /// A focus check or sweep is running, or asked for and about to run.
    pub fn focus_busy(&self) -> bool {
        let st = self.state.lock().unwrap();
        st.focus_sweep_running || st.focus_probe_running || st.pending_focus_job.is_some()
    }

    /// Wait (at most `max`) until no focus job is running or queued; `false` if one still is.
    pub async fn wait_focus_quiet(&self, max: Duration) -> bool {
        let until = Instant::now() + max;
        while self.focus_busy() {
            if Instant::now() >= until {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        true
    }

    pub fn new(cfg: StationRuntimeConfig, camera_source: String) -> Self {
        let state = ScannerState {
            camera_open: false,
            camera_error: Some("Initializing camera...".to_string()),
            frame_rate: cfg.fps as f64,
            frame_id: 0,
            preview_wanted: false,
            wake_until: Instant::now(),
            auto_capture_enabled: false,
            fast_scan_mode: true,
            card_under_review: false,
            review_capture: None,
            capture_pending: false,
            manual_capture_running: false,
            detection_fresh: true,
            require_drop_signal: false,
            enable_detection: true,
            debug_trace_enabled: false,
            rotation: cfg.rotate,
            refocus_every: cfg.refocus_every,
            refocus_on_drop: cfg.refocus_on_drop,
            fixed_area_enabled: false,
            fixed_area: None,
            required_stable_frames: cfg.fast_scan_stability_frames,
            auto_capture_delay: cfg.auto_capture_delay,
            focus_locked_value: None,
            focus_range: None,
            focus_sweep_running: false,
            focus_probe_running: false,
            card_detected: false,
            card_clipped: false,
            clipped_since: None,
            stable_frames: 0,
            awaiting_new_card: false,
            card_in_focus: false,
            missing_frames: 0,
            last_auto_capture: None,
            settled_corners: None,
            settled_history: Vec::new(),
            jitter_misses: 0,
            last_roi_luma: None,
            captured_thumb: None,
            last_detection: None,
            current_frame: None,
            whole_frame: None,
            latest_raw_mjpg: None,
            half_res: false,
            latest_preview_jpeg: None,
            pending_autofocus: None,
            pending_focus_pos: None,
            pending_reset_focus: false,
            capture_number: 0,
            focus: FocusRuns::default(),
            pending_focus_job: None,
            previous_capture_at: None,
        };
        Self {
            state: Arc::new(Mutex::new(state)),
            cfg: Arc::new(cfg),
            camera_source: Arc::new(Mutex::new(camera_source)),
            detector: Arc::new(std::sync::OnceLock::new()),
        }
    }

    /// Wake the capture loop and wait briefly for one fresh decoded frame if currently idle.
    pub fn wake_for_frame(&self, timeout_ms: u64, wake_secs: f64) {
        let (was_idle, start_id) = {
            let mut st = self.state.lock().unwrap();
            let idle = !st.preview_wanted
                && !st.auto_capture_enabled
                && !st.focus_sweep_running
                && !st.focus_probe_running
                && !st.capture_pending
                && st.current_frame.is_some()
                && Instant::now() >= st.wake_until;
            let target = Instant::now() + Duration::from_secs_f64(wake_secs);
            if target > st.wake_until {
                st.wake_until = target;
            }
            (idle, st.frame_id)
        };
        if !was_idle {
            return;
        }
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        while Instant::now() < deadline {
            {
                let st = self.state.lock().unwrap();
                if st.frame_id != start_id || !st.camera_open {
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn get_detection_status(&self) -> Value {
        let st = self.state.lock().unwrap();
        json!({
            "detected": st.card_detected,
            "clipped": st.card_clipped,
            "stable_frames": st.stable_frames,
            "required_frames": st.required_stable_frames,
            "is_stable": st.stable_frames >= st.required_stable_frames,
            "awaiting_new_card": st.awaiting_new_card && st.auto_capture_enabled,
            "in_focus": st.card_in_focus,
            "focusing": st.focus_sweep_running,
            "capturing": st.capture_pending,
            "camera_error": st.camera_error,
        })
    }

    pub fn state_payload(&self, dropper_state: Value, auto_capture_revision: Option<Value>) -> Value {
        let st = self.state.lock().unwrap();
        let mut obj = json!({
            "camera_type": if st.camera_open { Value::String("usb".into()) } else { Value::Null },
            "camera_error": st.camera_error,
            "rotation": st.rotation,
            "refocus_every": st.refocus_every,
            "fast_scan_mode": st.fast_scan_mode,
            "debug_trace_enabled": st.debug_trace_enabled,
            "refocus_on_drop": st.refocus_on_drop,
            "fixed_area_enabled": st.fixed_area_enabled,
            "fixed_area": st.fixed_area,
            "focus_locked_value": st.focus_locked_value,
            "focus_sweep_running": st.focus_sweep_running,
            "focus_probe_running": st.focus_probe_running,
            "enable_detection": st.enable_detection,
            "auto_capture_enabled": st.auto_capture_enabled,
            "card_under_review": st.card_under_review,
            "capture_pending": st.capture_pending,
            "stable_frames": st.stable_frames,
            "dropper_state": dropper_state,
        });
        if let Some(rev) = auto_capture_revision {
            obj["auto_capture_revision"] = rev;
        }
        obj
    }

    pub fn get_whole_picture_jpeg(&self) -> Option<Vec<u8>> {
        self.wake_for_frame(500, 2.0);
        let (raw_opt, frame_opt) = {
            let st = self.state.lock().unwrap();
            (st.latest_raw_mjpg.clone(), st.whole_frame.clone())
        };
        if let Some(raw) = raw_opt {
            return Some(raw);
        }
        encode_jpeg(&frame_opt?, 80)
    }

    pub fn capture_now(&self) -> Option<(u64, CapturedCard)> {
        self.wake_for_frame(500, 2.0);
        // The card's corners from a frame searched for it: after a preview-only frame that reused
        // the one before's, the next (searched: a capture is running) is waited for, 300 ms at most
        let waited_from = {
            let st = self.state.lock().unwrap();
            (!st.detection_fresh).then_some(st.frame_id)
        };
        if let Some(from) = waited_from {
            let until = Instant::now() + Duration::from_millis(300);
            while Instant::now() < until {
                let st = self.state.lock().unwrap();
                if st.frame_id > from && st.detection_fresh {
                    break;
                }
                drop(st);
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        let (num, frame_opt, raw_mjpg, half_res, rotation, det_opt, fixed_active, fixed_area, trace) = {
            let mut st = self.state.lock().unwrap();
            st.capture_number += 1;
            st.awaiting_new_card = true;
            let trace = st.debug_trace_enabled.then(|| {
                json!({
                    "stable_frames": st.stable_frames,
                    "required_stable_frames": st.required_stable_frames,
                    "seconds_since_previous_capture":
                        st.previous_capture_at.map(|t| (t.elapsed().as_secs_f64() * 100.0).round() / 100.0),
                    "focus_value": st.focus_locked_value,
                })
            });
            let mut det_out = st.last_detection.clone();
            if let Some(ref mut d) = det_out {
                if st.settled_history.len() >= 3 {
                    d.corners = median_corners(&st.settled_history);
                }
            }
            if let (Some(ref cur_f), Some(ref d)) = (&st.current_frame, &det_out) {
                st.captured_thumb = Some((d.bbox, roi_thumb_8x8(cur_f, d.bbox)));
            } else {
                st.captured_thumb = None;
            }
            st.settled_history.clear();
            st.jitter_misses = 0;
            st.previous_capture_at = Some(Instant::now());
            st.stable_frames = 0;
            (
                st.capture_number,
                st.current_frame.clone(),
                st.latest_raw_mjpg.clone(),
                st.half_res,
                st.rotation,
                det_out,
                st.fixed_area_enabled && st.fixed_area.is_some() && st.enable_detection,
                st.fixed_area,
                trace,
            )
        };
        let mut frame = frame_opt?;
        let mut det_opt = det_opt;
        // Re-decode the full-resolution MJPEG for capture when live tracking ran at half resolution.
        if half_res {
            if let Some(raw) = raw_mjpg {
                if let Some(full_whole) = decode_frame(&raw, 0, 0, true) {
                    let full_cropped = apply_crop(&full_whole, self.cfg.crop);
                    let full_frame = if rotation != 0 {
                        full_cropped.rotate_cw(rotation)
                    } else {
                        full_cropped
                    };
                    let sx = full_frame.w as f32 / frame.w.max(1) as f32;
                    let sy = full_frame.h as f32 / frame.h.max(1) as f32;
                    if let Some(ref mut d) = det_opt {
                        for p in &mut d.corners {
                            p.x *= sx;
                            p.y *= sy;
                        }
                        // Measured again at full resolution (the tracked ones are half-resolution's)
                        if let Some(detector) = self.detector.get() {
                            d.corners = detector.refine_for_capture(&full_frame, d.corners);
                        }
                        d.bbox = bbox_from_corners(&d.corners, full_frame.w, full_frame.h);
                    }
                    frame = full_frame;
                }
            }
        }
        // The card's sharpness as the focus sweep measures it: the drop check compares captures
        let capture_sharpness = det_opt.as_ref().map(|d| {
            let (x1, y1, x2, y2) = d.bbox;
            measure_roi(&frame, (x1, y1, x2, y2)).0
        });
        let trace_frame = trace.map(|mut meta| {
            meta["frame_width"] = json!(frame.w);
            meta["frame_height"] = json!(frame.h);
            meta["corners"] = det_opt
                .as_ref()
                .map(|d| json!(d.corners.iter().map(|p| [p.x.round(), p.y.round()]).collect::<Vec<_>>()))
                .unwrap_or(Value::Null);
            meta["rotation"] = json!(rotation);
            meta["fixed_area"] = json!(fixed_active);
            meta["sharpness"] = json!(capture_sharpness.map(|s| s.round()));
            meta["taken"] = json!(chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string());
            (encode_jpeg(&frame, 90), meta)
        });
        let (card_img, foil_is_image) = if fixed_active {
            if let Some(area) = fixed_area {
                let x1 = (area[0] * frame.w as f64).round() as usize;
                let y1 = (area[1] * frame.h as f64).round() as usize;
                let x2 = (area[2] * frame.w as f64).round() as usize;
                let y2 = (area[3] * frame.h as f64).round() as usize;
                if x2 > x1 + 16 && y2 > y1 + 16 {
                    (frame.crop(x1, y1, x2 - x1, y2 - y1), false)
                } else {
                    (frame, false)
                }
            } else {
                (frame, false)
            }
        } else if let Some(det) = det_opt {
            if let Some(warped) = warp_card(&frame, det.corners) {
                (warped, true)
            } else {
                let (x1, y1, x2, y2) = det.bbox;
                (frame.crop(x1, y1, x2.saturating_sub(x1), y2.saturating_sub(y1)), false)
            }
        } else {
            (frame, false)
        };

        let _ = std::fs::create_dir_all(&self.cfg.captures_dir);
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let path = self.cfg.captures_dir.join(format!("card_{num}_{ts}.jpg"));
        let jpeg = encode_jpeg(&card_img, 95)?;
        if std::fs::write(&path, jpeg).is_err() {
            return None;
        }
        let mut frame_file = None;
        if let Some((Some(jpg), mut meta)) = trace_frame {
            let fpath = self.cfg.captures_dir.join(format!("card_{num}_{ts}_frame.jpg"));
            if std::fs::write(&fpath, jpg).is_ok() {
                meta["card_size"] = json!([card_img.w, card_img.h]);
                frame_file = Some((fpath, meta));
            }
        }
        // A capture of a card counts towards the focus probe and the sharpness drop
        if capture_sharpness.is_some() {
            let mut st = self.state.lock().unwrap();
            let ctx = st.focus_context();
            if let Some(job) = st.focus.captured(capture_sharpness, &ctx, Instant::now()) {
                tracing::info!("Focus: {job:?} after capture #{num}");
                st.pending_focus_job = Some(job);
            }
        }
        Some((
            num,
            CapturedCard {
                image_path: path,
                foil_is_image,
                frame: frame_file,
            },
        ))
    }

    /// Blocking capture loop thread. Calls `on_auto_capture()` whenever a card settles and is ready,
    /// and `on_focus_locked(pos)` whenever a focus sweep locks onto a focus position.
    pub fn run_capture_thread<F, G, H>(
        self,
        shutdown: Arc<std::sync::atomic::AtomicBool>,
        on_auto_capture: F,
        on_focus_locked: G,
        on_card_clipped: H,
    ) where
        F: Fn() + Send + 'static,
        G: Fn(i64) + Send + 'static,
        H: Fn() + Send + 'static,
    {
        let neural = CornerNet::load(&self.cfg.neural, &self.cfg.top_dir);
        let detector = Arc::new(ObjectDetector::new(self.cfg.allow_landscape, neural));
        let _ = self.detector.set(detector.clone());

        let mut camera: Option<UsbCamera> = None;
        let mut last_frame_at: Option<Instant> = None;
        let mut next_process_at: Option<Instant> = None;
        let mut last_preview_encoded: Option<Instant> = None;
        let mut was_idle = false;
        let mut prev_corners: Option<[Point; 4]> = None;
        // Only the preview (no scanning, no capture asked): the card is searched every other frame
        // and the last result reused between (the search is half of a frame's cost)
        let mut last_det: Option<crate::detector::Detection> = None;
        let mut search_skipped = false;
        let mut prev_auto = false;
        let mut last_why: Option<Instant> = None;
        let mut trace = DebugTrace::new(&self.cfg.data_dir);
        let mut trace_on = false;
        let active_interval = Duration::from_secs_f64(1.0 / (self.cfg.fps.max(1) as f64));
        let preview_only_interval = Duration::from_secs_f64(1.0 / (self.cfg.fps.clamp(1, 10) as f64));
        let pacing_slack = Duration::from_millis(3);

        while !shutdown.load(std::sync::atomic::Ordering::Relaxed) {
            // Open camera if not open
            if camera.is_none() {
                let source = self.camera_source.lock().unwrap().clone();
                match camera_index_from(&source).and_then(|idx| {
                    UsbCamera::open(idx, self.cfg.resolution.0, self.cfg.resolution.1, self.cfg.fps)
                }) {
                    Ok(cam) => {
                        let mut st = self.state.lock().unwrap();
                        st.camera_open = true;
                        st.camera_error = None;
                        st.focus_range = cam.focus_range;
                        if let Some(pos) = st.focus_locked_value {
                            if cam.focus_range.is_some() {
                                cam.set_autofocus(false);
                                cam.set_focus_absolute(pos);
                            } else {
                                st.focus_locked_value = None;
                            }
                        }
                        tracing::info!(
                            "USB camera opened ({}x{}, mjpg={}, focus_range={:?})",
                            cam.width,
                            cam.height,
                            cam.is_mjpg,
                            cam.focus_range
                        );
                        camera = Some(cam);
                    }
                    Err(e) => {
                        let mut st = self.state.lock().unwrap();
                        st.camera_open = false;
                        if st.camera_error.as_deref() != Some(e.as_str()) {
                            tracing::warn!("No camera: {e} - waiting");
                        }
                        st.camera_error = Some(e);
                        drop(st);
                        std::thread::sleep(Duration::from_secs(2));
                        continue;
                    }
                }
            }

            let cam = camera.as_mut().unwrap();

            // Apply pending focus control commands
            let mut run_sweep_range: Option<(i64, i64)> = None;
            {
                let mut st = self.state.lock().unwrap();
                if let Some(af) = st.pending_autofocus.take() {
                    if af {
                        cam.set_autofocus(true);
                        st.focus_locked_value = None;
                    } else if let Some(range) = cam.focus_range {
                        if st.focus_locked_value.is_none() {
                            st.focus_sweep_running = true;
                            run_sweep_range = Some(range);
                        } else {
                            cam.set_autofocus(false);
                        }
                    } else {
                        cam.set_autofocus(false);
                    }
                }
                if let Some(pos) = st.pending_focus_pos.take() {
                    run_sweep_range = None;
                    st.focus_sweep_running = false;
                    cam.set_autofocus(false);
                    cam.set_focus_absolute(pos);
                    st.focus_locked_value = Some(pos);
                }
                if st.pending_reset_focus {
                    st.pending_reset_focus = false;
                    run_sweep_range = None;
                    st.focus_sweep_running = false;
                    cam.set_autofocus(true);
                    st.focus_locked_value = None;
                }
            }

            // A focus job asked for by the scanning (focus.rs): run here, where the camera is
            let (job, roi, rotation, locked_at, range, direction) = {
                let mut st = self.state.lock().unwrap();
                let job = if run_sweep_range.is_none() && cam.focus_range.is_some() {
                    st.pending_focus_job.take()
                } else {
                    None
                };
                match job {
                    Some(FocusJob::Sweep(_)) => st.focus_sweep_running = true,
                    Some(_) => st.focus_probe_running = true,
                    None => {}
                }
                (job, card_roi_fraction(&st), st.rotation, st.focus_locked_value, cam.focus_range, st.focus.probe_direction)
            };
            if let (Some(job), Some(range)) = (job.clone(), range) {
                let t0 = Instant::now();
                let mut moved_to = None;
                match job {
                    FocusJob::Sweep(reason) => {
                        tracing::info!("Focusing ({reason}) - finding the sharpest image...");
                        moved_to = run_focus_sweep(cam, range.0, range.1, self.cfg.crop, rotation, &shutdown, roi);
                        match moved_to {
                            Some(pos) => tracing::info!("Focus sweep ({reason}) locked at {pos}"),
                            None => tracing::warn!("Focus sweep ({reason}) found nothing"),
                        }
                        let mut st = self.state.lock().unwrap();
                        st.focus.swept(Instant::now());
                        if let Some(pos) = moved_to {
                            st.focus_locked_value = Some(pos);
                        }
                    }
                    FocusJob::Probe | FocusJob::Check => {
                        let start = locked_at.unwrap_or((range.0 + range.1) / 2);
                        let mut lens = CamLens { cam, crop: self.cfg.crop, rotation, roi, shutdown: &shutdown, range, cam_pos: Some(start) };
                        // The picture may still be settling from the capture or a sweep just before
                        lens.settle(300);
                        let (m, next) = if job == FocusJob::Probe {
                            let (m, dir) = focus::probe(&mut lens, start, range, direction);
                            (m, Some(dir))
                        } else {
                            let (m, found) = focus::check(&mut lens, start, range, direction);
                            (m, found)
                        };
                        let what = if job == FocusJob::Probe { "probe" } else { "check before the first card" };
                        if m.to != m.from {
                            tracing::info!("Focus {what}: {} -> {} ({:.2}x sharper)", m.from, m.to, m.best / m.here.max(1e-6));
                            moved_to = Some(m.to);
                        } else {
                            tracing::info!(
                                "Focus {what}: {} kept ({:.2}x{})",
                                m.from,
                                m.best / m.here.max(1e-6),
                                if m.disturbed { ", the card moved meanwhile" } else { "" }
                            );
                        }
                        let mut st = self.state.lock().unwrap();
                        if let Some(d) = next {
                            st.focus.probe_direction = d;
                        }
                        if let Some(pos) = moved_to {
                            st.focus_locked_value = Some(pos);
                        }
                    }
                }
                {
                    // Frames counted while the lens moved say nothing: the card settles again
                    let mut st = self.state.lock().unwrap();
                    st.focus_sweep_running = false;
                    st.focus_probe_running = false;
                    st.stable_frames = 0;
                    st.settled_corners = None;
                }
                tracing::debug!("Focus job {job:?} took {:?}", t0.elapsed());
                if let Some(pos) = moved_to {
                    on_focus_locked(pos);
                }
                next_process_at = None;
                prev_corners = None;
                continue;
            }

            if let Some((fmin, fmax)) = run_sweep_range {
                // On the card when one is in view (the centre can be the floor of a hopper, at
                // another depth: a lock there blurred the card), else the centre
                let (rotation, roi) = {
                    let st = self.state.lock().unwrap();
                    (st.rotation, card_roi_fraction(&st))
                };
                let locked = run_focus_sweep(cam, fmin, fmax, self.cfg.crop, rotation, &shutdown, roi);
                {
                    let mut st = self.state.lock().unwrap();
                    st.focus_sweep_running = false;
                    st.focus.swept(Instant::now());
                    if let Some(pos) = locked {
                        st.focus_locked_value = Some(pos);
                    }
                }
                if let Some(pos) = locked {
                    tracing::info!("Focus sweep locked at {pos} (range {fmin}..={fmax})");
                    on_focus_locked(pos);
                }
                next_process_at = None;
                continue;
            }

            // Idle drain when nobody watches preview and scanning is off
            let (is_idle, auto_cap_on) = {
                let st = self.state.lock().unwrap();
                let idle = !st.preview_wanted
                    && !st.auto_capture_enabled
                    && !st.focus_sweep_running
                    && !st.focus_probe_running
                    && !st.capture_pending
                    && st.current_frame.is_some()
                    && Instant::now() >= st.wake_until;
                (idle, st.auto_capture_enabled)
            };
            if is_idle {
                if !was_idle {
                    tracing::info!("Camera entering idle mode (preview off, scanning off)");
                    was_idle = true;
                }
                last_frame_at = None;
                next_process_at = None;
                if cam.drain_one().is_err() {
                    camera = None;
                    let mut st = self.state.lock().unwrap();
                    st.camera_open = false;
                    st.camera_error = Some("Camera read failed".to_string());
                } else {
                    std::thread::sleep(Duration::from_millis(50));
                }
                continue;
            }
            if was_idle {
                tracing::info!("Camera waking up (auto_capture={auto_cap_on})");
                was_idle = false;
                // Nothing kept from before: the first frame is searched
                last_det = None;
                search_skipped = true;
            }

            let mut now = Instant::now();
            let raw = match cam.next_raw_if(|| {
                now = Instant::now();
                !next_process_at.is_some_and(|next_at| now + pacing_slack < next_at)
            }) {
                Ok(Some(b)) => b,
                Ok(None) => continue,
                Err(e) => {
                    tracing::warn!("Camera read error ({e}) - reopening");
                    camera = None;
                    let mut st = self.state.lock().unwrap();
                    st.camera_open = false;
                    st.camera_error = Some(e);
                    continue;
                }
            };

            let target_interval = if auto_cap_on {
                active_interval
            } else {
                preview_only_interval
            };
            next_process_at = Some(now + target_interval);

            let Some(decoded) = decode_frame(&raw, cam.width, cam.height, cam.is_mjpg) else {
                continue;
            };
            let use_half = cam.is_mjpg && decoded.w >= 1920;
            // At half resolution only the cropped part is halved (the rest was halved, then
            // thrown away by the crop's copy); the whole picture is kept only for a camera without
            // MJPEG (with MJPEG, the whole picture asked for is the camera's own JPEG)
            let (whole, cropped) = if use_half {
                let (hw, hh) = ((decoded.w / 2).max(1), (decoded.h / 2).max(1));
                let (l, t, w, h) = crop_rect(hw, hh, self.cfg.crop);
                (None, decoded.downsample_2x_region(l, t, w, h))
            } else {
                let cropped = apply_crop(&decoded, self.cfg.crop);
                (Some(decoded), cropped)
            };

            let (rotation, enable_det, preview_wanted, debug_on, stable_now, capture_asked) = {
                let st = self.state.lock().unwrap();
                (st.rotation, st.enable_detection, st.preview_wanted, st.debug_trace_enabled, st.stable_frames, st.capture_pending || st.manual_capture_running)
            };

            let frame = if rotation != 0 {
                cropped.rotate_cw(rotation)
            } else {
                cropped
            };

            if let Some(prev_t) = last_frame_at {
                let dt = now.duration_since(prev_t).as_secs_f64();
                if dt > 0.0 && dt < 0.5 {
                    let mut st = self.state.lock().unwrap();
                    st.frame_rate += 0.1 * (1.0 / dt - st.frame_rate);
                }
            }
            last_frame_at = Some(now);

            if debug_on {
                trace.record(&frame, stable_now);
                trace_on = true;
            } else if trace_on {
                trace.clear();
                trace_on = false;
            }

            let preview_only = !auto_cap_on && !capture_asked && !debug_on;
            let mut reused = false;
            let det = if !enable_det {
                None
            } else if preview_only && !search_skipped {
                search_skipped = true;
                reused = true;
                last_det.clone()
            } else {
                search_skipped = false;
                detector.detect_with(&frame, prev_corners, !preview_only)
            };
            last_det = det.clone();
            // Deadband anchor for CornerNet's Stage-2 refine window: feeding raw sub-pixel
            // jitter straight back into the crop window creates a 3-frame limit-cycle wobble
            // (~0.008–0.010 normalized move/frame) on deep stacks. Hold the anchor fixed while
            // the card moves <= 1.5% of its height; update immediately when a card actually moves.
            prev_corners = match (&det, prev_corners) {
                (None, _) => None,
                (Some(d), None) => Some(d.corners),
                (Some(d), Some(anchor)) => {
                    let size = d.corners[0].dist(d.corners[3]).max(1.0);
                    let drift = d
                        .corners
                        .iter()
                        .zip(anchor.iter())
                        .map(|(a, b)| a.dist(*b) / size)
                        .fold(0.0f32, f32::max);
                    if drift > 0.015 {
                        Some(d.corners)
                    } else {
                        Some(anchor)
                    }
                }
            };

            // Compute sharpness on card ROI only (avoids whole-frame grayscale conversion)
            let mut trigger_capture = false;
            let mut trigger_clipped_stop = false;
            let mut dump_reason: Option<&str> = None;
            let mut trace_info: Option<(bool, Value)> = None;
            let (sharpness, roi_luma) = match &det {
                Some(d) => {
                    let (x1, y1, x2, y2) = d.bbox;
                    let mx = (x2.saturating_sub(x1)) / 8;
                    let my = (y2.saturating_sub(y1)) / 8;
                    let roi = (x1 + mx, y1 + my, x2.saturating_sub(mx), y2.saturating_sub(my));
                    (laplacian_variance_rgb_roi(&frame, roi), mean_luma_roi(&frame, roi))
                }
                None => (0.0, 0.0),
            };

            let should_encode_preview = preview_wanted
                && last_preview_encoded.is_none_or(|t| t.elapsed() >= Duration::from_millis(95));
            let preview_jpeg = if should_encode_preview {
                last_preview_encoded = Some(Instant::now());
                // The page shows the preview at most 440 px tall: 400 is plenty (540 cost ~3 ms more a frame)
                let max_h = 400usize;
                let mut prev = if frame.h > max_h {
                    let nw = (frame.w * max_h / frame.h).max(16);
                    resize_area_rgb(&frame, nw, max_h)
                } else {
                    frame.clone()
                };
                if let Some(ref d) = det {
                    let sx = prev.w as f32 / frame.w as f32;
                    let sy = prev.h as f32 / frame.h as f32;
                    let color = if d.clipped { [255, 165, 0] } else { [0, 230, 118] };
                    draw_quad_outline(&mut prev, &d.corners, sx, sy, color);
                }
                encode_jpeg(&prev, 70)
            } else {
                None
            };

            {
                let mut st = self.state.lock().unwrap();
                st.frame_id += 1;
                // Fresh: searched in full on this frame (a preview-only search that found nothing
                // left the outline out: a capture waits for a full one)
                st.detection_fresh = !reused && (!preview_only || det.is_some());
                let fid = st.frame_id;
                st.half_res = use_half;
                st.latest_raw_mjpg = if cam.is_mjpg { Some(raw) } else { None };
                st.whole_frame = whole;
                st.current_frame = Some(frame);
                if let Some(jpg) = preview_jpeg {
                    st.latest_preview_jpeg = Some((fid, jpg));
                }
                // A scanning run starts its count of captures, and asks for the check on its first card
                if st.auto_capture_enabled != prev_auto {
                    prev_auto = st.auto_capture_enabled;
                    st.focus.scanning(prev_auto);
                }

                let mut debug_max_move = 0.0f32;
                let mut debug_luma_delta = 0.0f32;
                let debug_score = det.as_ref().map(|d| d.score).unwrap_or(0.0);
                if let Some(d) = det {
                    if d.clipped {
                        // Half-dropped / hanging card extending outside the camera frame: never
                        // count stability or auto-capture it. If it stays jammed for > 4 s during
                        // auto-capture, stop cleanly and alert the user.
                        st.missing_frames = 0;
                        st.card_detected = false;
                        st.card_clipped = true;
                        st.stable_frames = 0;
                        st.jitter_misses = 0;
                        st.settled_history.clear();
                        st.settled_corners = None;
                        st.card_in_focus = false;
                        st.last_roi_luma = None;
                        st.last_detection = Some(d);
                        let can_stop = st.auto_capture_enabled
                            && !st.awaiting_new_card
                            && !st.card_under_review
                            && !st.capture_pending
                            && !st.focus_sweep_running
                            && !st.focus_probe_running;
                        if can_stop {
                            let since = *st.clipped_since.get_or_insert(now);
                            if now.duration_since(since) >= Duration::from_secs(4) {
                                st.clipped_since = None;
                                trigger_clipped_stop = true;
                                if debug_on {
                                    dump_reason = Some("card_clipped");
                                }
                            }
                        } else {
                            st.clipped_since = None;
                        }
                    } else {
                    st.missing_frames = 0;
                    st.card_detected = true;
                    st.card_clipped = false;
                    st.clipped_since = None;
                    st.card_in_focus = sharpness >= self.cfg.min_sharpness;

                    let still = if let Some(prev_c) = st.settled_corners {
                        let size = d.corners[0].dist(d.corners[3]).max(1.0);
                        let max_move = d
                            .corners
                            .iter()
                            .zip(prev_c.iter())
                            .map(|(a, b)| a.dist(*b) / size)
                            .fold(0.0f32, f32::max);
                        debug_max_move = max_move;
                        (max_move as f64) < self.cfg.max_movement
                    } else {
                        true
                    };

                    // Brightness stability gate: avoid capturing while camera auto-exposure is still hunting
                    let exposure_settled = st.last_roi_luma.is_none_or(|prev_l| {
                        debug_luma_delta = (roi_luma - prev_l).abs();
                        debug_luma_delta < 6.0
                    });
                    st.last_roi_luma = Some(roi_luma);

                    if !reused {
                        if st.card_in_focus && still && exposure_settled {
                            st.stable_frames += 1;
                            st.jitter_misses = 0;
                            st.settled_history.push(d.corners);
                            if st.settled_history.len() > 6 {
                                st.settled_history.remove(0);
                            }
                        } else if st.stable_frames > 0 && st.jitter_misses == 0 && (debug_max_move as f64) < self.cfg.max_movement * 2.5 {
                            // 1-frame grace on minor blur/jitter/AE dip so progress doesn't wipe 5 -> 0
                            st.jitter_misses = 1;
                        } else {
                            st.stable_frames = 0;
                            st.jitter_misses = 0;
                            st.settled_history.clear();
                        }
                    }
                    // A still card that stays blurry while scanning: the lens has drifted
                    if st.auto_capture_enabled {
                        let ctx = st.focus_context();
                        let in_focus = st.card_in_focus;
                        if let Some(job) = st.focus.drift(&ctx, in_focus, still, now) {
                            tracing::warn!("A still card stayed blurry for 3 s: refocusing");
                            st.pending_focus_job = Some(job);
                        }
                    }
                    st.settled_corners = Some(d.corners);
                    st.last_detection = Some(d);

                    let delay_ok = st
                        .last_auto_capture
                        .is_none_or(|t| t.elapsed().as_secs_f64() >= st.auto_capture_delay);
                    if st.auto_capture_enabled && last_why.is_none_or(|t: Instant| t.elapsed().as_secs() >= 1) {
                        last_why = Some(now);
                        tracing::debug!(
                            "Auto-capture: stable {}/{} in_focus {} (sharpness {:.0}) review {} pending {} awaiting {} focus {}/{} delay_ok {}",
                            st.stable_frames, st.required_stable_frames, st.card_in_focus, sharpness, st.card_under_review,
                            st.capture_pending, st.awaiting_new_card, st.focus_sweep_running, st.focus_probe_running, delay_ok
                        );
                    }
                    if !reused
                        && st.auto_capture_enabled
                        && !st.card_under_review
                        && !st.capture_pending
                        && !st.awaiting_new_card
                        && !st.focus_sweep_running
                        && !st.focus_probe_running
                        && st.stable_frames >= st.required_stable_frames
                        && delay_ok
                    {
                        let ctx = st.focus_context();
                        if let Some(job) = st.focus.first_card_check(&ctx, now) {
                            // The first card of a run: the lens is checked (or, with no focus
                            // locked, found and locked) first; nothing is marked captured, so the
                            // card settles again after it and is captured sharp
                            st.pending_focus_job = Some(job);
                            st.stable_frames = 0;
                        } else {
                            st.capture_pending = true;
                            st.card_under_review = true;
                            st.last_auto_capture = Some(now);
                            trigger_capture = true;
                        }
                    }
                    }
                } else {
                    st.card_detected = false;
                    st.card_clipped = false;
                    st.clipped_since = None;
                    st.stable_frames = 0;
                    st.jitter_misses = 0;
                    st.settled_history.clear();
                    st.last_roi_luma = None;
                    st.card_in_focus = false;
                    st.settled_corners = None;
                    st.last_detection = None;
                    st.missing_frames += 1;
                    if st.awaiting_new_card && !st.require_drop_signal && st.missing_frames >= 6 {
                        // Verify the card ROI actually changed (suppresses brief glare/detection
                        // flickers on a stationary card; unconditional safety valve at 30 frames)
                        let moved = st.missing_frames >= 30
                            || st.captured_thumb.as_ref().is_none_or(|(bbox, thumb)| {
                                st.current_frame
                                    .as_ref()
                                    .is_none_or(|f| thumb_mad(&roi_thumb_8x8(f, *bbox), thumb) >= 8.0)
                            });
                        if moved {
                            st.awaiting_new_card = false;
                            st.captured_thumb = None;
                            // A card that vanished right after its capture often comes back as "new"
                            if debug_on && st.last_auto_capture.is_some_and(|t| t.elapsed().as_secs_f64() < 2.0) {
                                dump_reason = Some("card_gone_soon_after_capture");
                            }
                        }
                    }
                }
                if debug_on {
                    let waiting = st.auto_capture_enabled
                        && !st.awaiting_new_card
                        && !st.card_under_review
                        && !st.capture_pending
                        && !st.focus_sweep_running
                        && !st.focus_probe_running
                        && st.pending_focus_job.is_none()
                        && st.stable_frames < st.required_stable_frames;
                    trace_info = Some((waiting, json!({
                        "card_detected": st.card_detected,
                        "card_clipped": st.card_clipped,
                        "in_focus": st.card_in_focus,
                        "stable_frames": st.stable_frames,
                        "required_stable_frames": st.required_stable_frames,
                        "sharpness": sharpness.round(),
                        "min_sharpness": self.cfg.min_sharpness,
                        "focus_value": st.focus_locked_value,
                        "neural_score": (debug_score * 1000.0).round() / 1000.0,
                        "roi_luma": roi_luma.round(),
                        "luma_delta": (debug_luma_delta * 10.0).round() / 10.0,
                        "max_move": (debug_max_move * 10000.0).round() / 10000.0,
                        "reused": reused,
                    })));
                }
            }
            if let Some(reason) = dump_reason {
                trace.start_dump(reason, trace_info.as_ref().map(|(_, i)| i.clone()).unwrap_or(Value::Null));
            }
            if let Some((waiting, info)) = trace_info {
                trace.waiting(waiting, info);
            }

            if trigger_clipped_stop {
                on_card_clipped();
            } else if trigger_capture {
                on_auto_capture();
            }
        }
    }
}

/// How long the lens is given after each move before a frame is measured. Measured on an Anker
/// C200: at 220-300 ms a frame still showed the position before (the lock landed a step off the
/// best, and the probe then disagreed with the sweep); at 600 ms the sweep and the probe agree.
pub const FOCUS_SETTLE_MS: u64 = 600;

fn run_focus_sweep(
    cam: &mut UsbCamera,
    fmin: i64,
    fmax: i64,
    crop: Option<[f64; 4]>,
    rotation: i32,
    shutdown: &std::sync::atomic::AtomicBool,
    roi: Option<[f64; 4]>,
) -> Option<i64> {
    if fmax <= fmin {
        return None;
    }
    cam.set_autofocus(false);

    let measure = |cam: &mut UsbCamera, pos: i64| -> Option<f64> {
        cam.set_focus_absolute(pos);
        // Frames are taken as fast as they come while the lens settles, so the driver's queue is
        // empty and the frame measured is a fresh one
        let settle_until = Instant::now() + Duration::from_millis(FOCUS_SETTLE_MS);
        while Instant::now() < settle_until {
            if shutdown.load(std::sync::atomic::Ordering::Relaxed) {
                return None;
            }
            if cam.drain_one().is_err() {
                return None;
            }
        }
        let raw = cam.next_raw().ok()?;
        let whole = decode_frame(&raw, cam.width, cam.height, cam.is_mjpg)?;
        let cropped = apply_crop(&whole, crop);
        let frame = if rotation != 0 {
            cropped.rotate_cw(rotation)
        } else {
            cropped
        };
        // The card when there is one (the sweep sharpens what will be captured), else the centre
        if let Some(r) = roi {
            return Some(measure_roi(&frame, roi_pixels(&frame, r)).0);
        }
        let gray = frame.to_gray();
        let x1 = frame.w / 4;
        let y1 = frame.h / 4;
        let x2 = (frame.w * 3) / 4;
        let y2 = (frame.h * 3) / 4;
        Some(laplacian_variance(&gray, Some((x1, y1, x2, y2))))
    };

    // From wherever autofocus left it the lens has a long way to go: wait for it at the start of
    // the range before the first reading (a frame still showing the old, sharp position won the
    // whole sweep and locked the lens at the end of the range, the card a blur)
    cam.set_focus_absolute(fmin);
    let parked = Instant::now() + Duration::from_millis(900);
    while Instant::now() < parked {
        if shutdown.load(std::sync::atomic::Ordering::Relaxed) || cam.drain_one().is_err() {
            return None;
        }
    }

    let coarse_steps = 10i64;
    let span = fmax - fmin;
    let mut best_pos = fmin + span / 2;
    let mut best_score = -1.0f64;

    for i in 0..=coarse_steps {
        if shutdown.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        let pos = fmin + (span * i) / coarse_steps;
        if let Some(score) = measure(cam, pos) {
            tracing::debug!("Focus sweep: {pos} -> {score:.0}");
            if score > best_score {
                best_score = score;
                best_pos = pos;
            }
        }
    }

    let coarse_step = (span / coarse_steps).max(1);
    let fine_lo = (best_pos - coarse_step).max(fmin);
    let fine_hi = (best_pos + coarse_step).min(fmax);
    let fine_steps = 6i64;
    for i in 0..=fine_steps {
        if shutdown.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        let pos = fine_lo + ((fine_hi - fine_lo) * i) / fine_steps;
        if let Some(score) = measure(cam, pos) {
            tracing::debug!("Focus sweep (fine): {pos} -> {score:.0}");
            if score > best_score {
                best_score = score;
                best_pos = pos;
            }
        }
    }

    // Approach best position from below to reduce lens gear backlash
    let approach = (best_pos - (coarse_step / 2).max(1)).max(fmin);
    if approach < best_pos {
        cam.set_focus_absolute(approach);
        std::thread::sleep(Duration::from_millis(120));
    }
    cam.set_focus_absolute(best_pos);
    Some(best_pos)
}

/// The card's box as fractions of the processed frame (the focus jobs measure on full-size frames).
fn card_roi_fraction(st: &ScannerState) -> Option<[f64; 4]> {
    let det = st.last_detection.as_ref()?;
    let frame = st.current_frame.as_ref()?;
    let (x1, y1, x2, y2) = det.bbox;
    let (w, h) = (frame.w.max(1) as f64, frame.h.max(1) as f64);
    Some([x1 as f64 / w, y1 as f64 / h, x2 as f64 / w, y2 as f64 / h])
}

fn roi_pixels(frame: &ImgRgb, r: [f64; 4]) -> (usize, usize, usize, usize) {
    let px = |v: f64, n: usize| ((v.clamp(0.0, 1.0) * n as f64).round() as usize).min(n);
    (px(r[0], frame.w), px(r[1], frame.h), px(r[2], frame.w), px(r[3], frame.h))
}

/// Sharpness of a region as legacy measured it (scaled to 320 px wide, variance of the Laplacian:
/// comparable across camera resolutions), and a 16x16 grey thumbnail of it (to tell another card).
pub fn measure_roi(frame: &ImgRgb, (x1, y1, x2, y2): (usize, usize, usize, usize)) -> (f64, [u8; 256]) {
    let (w, h) = (x2.saturating_sub(x1), y2.saturating_sub(y1));
    let region = if w >= 16 && h >= 16 {
        frame.crop(x1, y1, w, h)
    } else {
        frame.crop(frame.w / 4, frame.h / 4, frame.w / 2, frame.h / 2)
    };
    let nh = (320 * region.h / region.w.max(1)).max(1);
    let small = resize_area_rgb(&region, 320, nh);
    let sharp = laplacian_variance(&small.to_gray(), None);
    let tiny = resize_area_rgb(&small, 16, 16).to_gray();
    let mut thumb = [0u8; 256];
    thumb.copy_from_slice(&tiny.data[..256]);
    (sharp, thumb)
}

/// The camera as the focus probe and check see it.
struct CamLens<'a> {
    cam: &'a mut UsbCamera,
    crop: Option<[f64; 4]>,
    rotation: i32,
    roi: Option<[f64; 4]>,
    shutdown: &'a std::sync::atomic::AtomicBool,
    range: (i64, i64),
    cam_pos: Option<i64>,
}

impl CamLens<'_> {
    /// Frames for `ms`, so the next one shows the lens where it is now.
    fn settle(&mut self, ms: u64) {
        let until = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < until && !self.shutdown.load(std::sync::atomic::Ordering::Relaxed) {
            if self.cam.drain_one().is_err() {
                return;
            }
        }
    }

    fn frame(&mut self) -> Option<ImgRgb> {
        let raw = self.cam.next_raw().ok()?;
        let whole = decode_frame(&raw, self.cam.width, self.cam.height, self.cam.is_mjpg)?;
        let cropped = apply_crop(&whole, self.crop);
        Some(if self.rotation != 0 { cropped.rotate_cw(self.rotation) } else { cropped })
    }
}

impl Lens for CamLens<'_> {
    fn move_to(&mut self, pos: i64) {
        // Always reached from below (lens gear backlash), as the sweep does
        let approach = (pos - 30).max(self.range.0);
        if approach < pos {
            self.cam.set_focus_absolute(approach);
            self.settle(120);
        }
        self.cam.set_focus_absolute(pos);
        self.cam_pos = Some(pos);
        self.settle(FOCUS_SETTLE_MS);
    }

    fn measure(&mut self) -> Option<(f64, [u8; 256])> {
        let mut values = Vec::new();
        let mut thumb = None;
        for _ in 0..3 {
            let frame = self.frame()?;
            let roi = match self.roi {
                Some(r) => roi_pixels(&frame, r),
                None => (frame.w / 4, frame.h / 4, frame.w * 3 / 4, frame.h * 3 / 4),
            };
            let (v, t) = measure_roi(&frame, roi);
            values.push(v);
            thumb = Some(t);
        }
        tracing::debug!("Focus measure at {:?}: {values:.0?} (roi {:?})", self.cam_pos, self.roi);
        values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        Some((values[values.len() / 2], thumb?))
    }
}

fn apply_crop(img: &ImgRgb, crop: Option<[f64; 4]>) -> ImgRgb {
    let (l, t, w, h) = crop_rect(img.w, img.h, crop);
    if (l, t, w, h) == (0, 0, img.w, img.h) {
        return img.clone();
    }
    img.crop(l, t, w, h)
}

/// The crop's rectangle (left, top, width, height) in a w x h picture: all of it with no crop, or
/// one under 32 pixels
fn crop_rect(w: usize, h: usize, crop: Option<[f64; 4]>) -> (usize, usize, usize, usize) {
    let Some([x1, y1, x2, y2]) = crop else {
        return (0, 0, w, h);
    };
    let left = (x1 * w as f64).round() as usize;
    let top = (y1 * h as f64).round() as usize;
    let right = (x2 * w as f64).round() as usize;
    let bottom = (y2 * h as f64).round() as usize;
    if right.saturating_sub(left) < 32 || bottom.saturating_sub(top) < 32 {
        return (0, 0, w, h);
    }
    (left, top, right - left, bottom - top)
}

fn mean_luma_roi(rgb: &ImgRgb, roi: (usize, usize, usize, usize)) -> f32 {
    let x0 = roi.0.min(rgb.w);
    let y0 = roi.1.min(rgb.h);
    let x1 = roi.2.min(rgb.w);
    let y1 = roi.3.min(rgb.h);
    if x1 <= x0 || y1 <= y0 {
        return 0.0;
    }
    let step_x = ((x1 - x0) / 32).max(1);
    let step_y = ((y1 - y0) / 32).max(1);
    let mut sum = 0u64;
    let mut n = 0u64;
    for y in (y0..y1).step_by(step_y) {
        let row = y * rgb.w;
        for x in (x0..x1).step_by(step_x) {
            let i = (row + x) * 3;
            sum += ((rgb.data[i] as u32 * 77 + rgb.data[i + 1] as u32 * 150 + rgb.data[i + 2] as u32 * 29) >> 8) as u64;
            n += 1;
        }
    }
    if n == 0 { 0.0 } else { sum as f32 / n as f32 }
}

fn roi_thumb_8x8(rgb: &ImgRgb, roi: (usize, usize, usize, usize)) -> [u8; 64] {
    let mut out = [0u8; 64];
    let x0 = roi.0.min(rgb.w);
    let y0 = roi.1.min(rgb.h);
    let x1 = roi.2.min(rgb.w);
    let y1 = roi.3.min(rgb.h);
    let rw = x1.saturating_sub(x0);
    let rh = y1.saturating_sub(y0);
    if rw < 8 || rh < 8 {
        return out;
    }
    for gy in 0..8 {
        let sy = y0 + (gy * rh + rh / 2) / 8;
        let row = sy.min(rgb.h - 1) * rgb.w;
        for gx in 0..8 {
            let sx = (x0 + (gx * rw + rw / 2) / 8).min(rgb.w - 1);
            let i = (row + sx) * 3;
            out[gy * 8 + gx] = ((rgb.data[i] as u32 * 77 + rgb.data[i + 1] as u32 * 150 + rgb.data[i + 2] as u32 * 29) >> 8) as u8;
        }
    }
    out
}

fn thumb_mad(a: &[u8; 64], b: &[u8; 64]) -> f32 {
    let sum: u32 = a.iter().zip(b.iter()).map(|(&x, &y)| x.abs_diff(y) as u32).sum();
    sum as f32 / 64.0
}

fn median_corners(history: &[[Point; 4]]) -> [Point; 4] {
    let mut out = [Point::new(0.0, 0.0); 4];
    let mid = history.len() / 2;
    for ci in 0..4 {
        let mut xs: Vec<f32> = history.iter().map(|q| q[ci].x).collect();
        let mut ys: Vec<f32> = history.iter().map(|q| q[ci].y).collect();
        xs.sort_by(|a, b| a.total_cmp(b));
        ys.sort_by(|a, b| a.total_cmp(b));
        out[ci] = Point::new(xs[mid], ys[mid]);
    }
    out
}

fn draw_quad_outline(img: &mut ImgRgb, corners: &[Point; 4], sx: f32, sy: f32, color: [u8; 3]) {
    for i in 0..4 {
        let a = corners[i];
        let b = corners[(i + 1) % 4];
        draw_line(
            img,
            (a.x * sx) as i32,
            (a.y * sy) as i32,
            (b.x * sx) as i32,
            (b.y * sy) as i32,
            color,
        );
    }
}

fn draw_line(img: &mut ImgRgb, x0: i32, y0: i32, x1: i32, y1: i32, color: [u8; 3]) {
    let dx = (x1 - x0).abs();
    let dy = (y1 - y0).abs();
    let steps = dx.max(dy).max(1);
    for s in 0..=steps {
        let t = s as f32 / steps as f32;
        let cx = (x0 as f32 + (x1 - x0) as f32 * t).round() as i32;
        let cy = (y0 as f32 + (y1 - y0) as f32 * t).round() as i32;
        for oy in -1..=1 {
            for ox in -1..=1 {
                let px = cx + ox;
                let py = cy + oy;
                if px >= 0 && py >= 0 && (px as usize) < img.w && (py as usize) < img.h {
                    let i = (py as usize * img.w + px as usize) * 3;
                    img.data[i..i + 3].copy_from_slice(&color);
                }
            }
        }
    }
}
