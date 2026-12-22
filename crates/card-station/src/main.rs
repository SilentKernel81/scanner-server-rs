mod camera;
mod config;
mod debug_trace;
mod dropper;
mod focus;
mod login;
mod scanner;
mod server_link;
mod setup_web;
mod tray;
mod uploader;

pub use card_cv::{corner_net, detector};

use clap::Parser;
use config::{
    detect_top_dir, detect_user_dir, load_runtime_config, load_saved, machine_name, resolve,
    DEFAULT_SETUP_PORT,
};
use dropper::Dropper;
use login::Login;
use scanner::SharedScanner;
use serde_json::json;
use server_link::ServerLink;
use setup_web::SetupAppState;
use std::fs::File;
use std::os::unix::io::AsRawFd;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::watch;
use uploader::Uploader;

#[derive(Parser, Debug)]
#[command(
    name = "card-station",
    about = "Native Rust USB camera station for Card Scanner (drop-in replacement for station.py)"
)]
struct Cli {
    /// Scanner server address (e.g. http://192.168.1.20:5000)
    #[arg(long)]
    server: Option<String>,

    /// Station ID (1-40 letters, digits, - or _)
    #[arg(long)]
    id: Option<String>,

    /// Display name shown on the server
    #[arg(long)]
    name: Option<String>,

    /// Server station token, if required
    #[arg(long)]
    token: Option<String>,

    /// Setup page HTTP port (0 disables setup page)
    #[arg(long, env = "SCANNER_SETUP_PORT", default_value_t = DEFAULT_SETUP_PORT)]
    setup_port: u16,

    /// Disable the Linux system tray icon
    #[arg(long)]
    no_tray: bool,

    /// Do not automatically open the setup page in a browser
    #[arg(long)]
    no_browser: bool,

    /// Stop an already-running station for this data directory and exit
    #[arg(long)]
    quit: bool,
}

/// Before the dropper releases the next card: let a focus check or sweep end first (a card
/// dropped meanwhile spoils it), then only if the same scanning run still wants it.
pub(crate) async fn release_after_focus(sc: &scanner::SharedScanner, link: &server_link::ServerLink, session: u64) -> bool {
    if !sc.wait_focus_quiet(scanner::DROP_WAIT_FOR_FOCUS).await {
        link.send_log("Card dropper: the focus is still being adjusted - drop the next card by hand", "warning");
        return false;
    }
    if session != link.current_session() || !sc.state.lock().unwrap().auto_capture_enabled {
        tracing::info!("Card dropper: scanning stopped while the focus was adjusted - no card released");
        return false;
    }
    true
}

fn quit_running(data_dir: &Path) -> bool {
    let lock_path = data_dir.join("station.lock");
    let Ok(text) = std::fs::read_to_string(&lock_path) else {
        tracing::info!("No running station found ({})", lock_path.display());
        return false;
    };
    let Ok(pid) = text.trim().parse::<i32>() else {
        return false;
    };
    if pid <= 1 || unsafe { libc::kill(pid, 0) } != 0 {
        tracing::info!("Station PID {pid} is not running");
        return false;
    }
    tracing::info!("Stopping running station (PID {pid})...");
    unsafe {
        libc::kill(pid, libc::SIGTERM);
    }
    for _ in 0..100 {
        if unsafe { libc::kill(pid, 0) } != 0 {
            tracing::info!("Station stopped");
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    tracing::warn!("Station PID {pid} did not stop in time");
    false
}

fn lock_instance(data_dir: &Path) -> Result<File, String> {
    use std::io::Write;
    std::fs::create_dir_all(data_dir).map_err(|e| format!("cannot create {}: {e}", data_dir.display()))?;
    let lock_path = data_dir.join("station.lock");
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| format!("cannot open {}: {e}", lock_path.display()))?;
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc != 0 {
        return Err(format!("Another card-station is already running on {}", data_dir.display()));
    }
    let _ = file.set_len(0);
    let _ = write!(file, "{}\n", std::process::id());
    let _ = file.flush();
    Ok(file)
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let top_dir = detect_top_dir();
    let user_dir = detect_user_dir(&top_dir);
    let data_dir = user_dir.join("data");

    if cli.quit {
        card_log::init_stdout();
        quit_running(&data_dir);
        return;
    }

    let _instance_lock = match lock_instance(&data_dir) {
        Ok(f) => {
            // Logs beside the station's data from here on (only the running station writes them)
            card_log::init(
                &data_dir.join("logs"),
                "station",
                &[("station.log", tracing::level_filters::LevelFilter::INFO)],
            );
            f
        }
        Err(e) => {
            card_log::init_stdout();
            tracing::info!("{e}");
            if !cli.no_browser && cli.setup_port > 0 {
                tray::open_url(&format!("http://127.0.0.1:{}", cli.setup_port));
            }
            return;
        }
    };

    let (quit_tx, mut quit_rx) = watch::channel(false);
    {
        let q = quit_tx.clone();
        tokio::spawn(async move {
            let ctrl_c = tokio::signal::ctrl_c();
            #[cfg(unix)]
            {
                let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                    .expect("install SIGTERM handler");
                tokio::select! {
                    _ = ctrl_c => {},
                    _ = term.recv() => {},
                }
            }
            #[cfg(not(unix))]
            {
                let _ = ctrl_c.await;
            }
            tracing::info!("Shutdown signal received");
            let _ = q.send(true);
        });
    }

    let host = machine_name();

    loop {
        if *quit_rx.borrow() {
            break;
        }
        let (restart_tx, mut restart_rx) = watch::channel(false);
        let (run_stop_tx, run_stop_rx) = watch::channel(false);

        let mut rt_cfg = load_runtime_config(&top_dir, &user_dir);
        let saved = load_saved(&data_dir);
        let resolved = resolve(
            cli.server.as_deref(),
            cli.id.as_deref(),
            cli.name.as_deref(),
            cli.token.as_deref(),
            &saved,
            &host,
        );
        if let Some(crop) = resolved.crop {
            rt_cfg.crop = Some(crop);
        }

        let http = reqwest::Client::builder()
            .user_agent("mtg-card-scanner-station/rust")
            .build()
            .expect("build HTTP client");
        let login = Arc::new(Login::new(&data_dir));

        let tray_guard = if cli.no_tray {
            None
        } else {
            tray::start_tray(
                cli.setup_port,
                resolved.server.clone(),
                restart_tx.clone(),
                quit_tx.clone(),
            )
            .await
        };

        let mut tasks = Vec::new();
        let cam_shutdown = Arc::new(AtomicBool::new(false));
        let mut cam_thread: Option<std::thread::JoinHandle<()>> = None;

        let (scanner_opt, link_opt, uploader_opt) = if resolved.server.is_empty() {
            tracing::info!(
                "No server configured yet - open http://localhost:{} to configure this station",
                cli.setup_port
            );
            if !cli.no_browser && cli.setup_port > 0 {
                let url = format!("http://127.0.0.1:{}", cli.setup_port);
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                    tray::open_url(&url);
                });
            }
            (None, None, None)
        } else {
            let cam_src = resolved
                .camera_index
                .clone()
                .unwrap_or_else(|| "auto".to_string());
            let scanner = SharedScanner::new(rt_cfg.clone(), cam_src);
            let dropper = Dropper::new(http.clone());
            let link = ServerLink::new();
            let uploader = Uploader::new(
                rt_cfg.captures_dir.clone(),
                resolved.server.clone(),
                resolved.id.clone(),
                resolved.name.clone(),
                resolved.token.clone(),
                http.clone(),
            );
            uploader.load_pending();

            // Upload worker
            {
                let up = uploader.clone();
                let dr = dropper.clone();
                let sc = scanner.clone();
                let lnk = link.clone();
                let rx = run_stop_rx.clone();
                let handle = tokio::runtime::Handle::current();
                tasks.push(tokio::spawn(async move {
                    up.run_loop(rx, move |item, answer| {
                        let status = match answer {
                            uploader::UploadAnswer::Accepted(status) => status,
                            uploader::UploadAnswer::Refused(why) => {
                                lnk.capture_refused(&sc, &item.capture_id, item.release_session, why);
                                return;
                            }
                        };
                        let Some(sess) = item.release_session else { return };
                        if status == Some("card_back") {
                            tracing::info!("Card back seen - stopping dropper feed");
                            return;
                        }
                        if sess == lnk.current_session() && dr.enabled() {
                            let d = dr.clone();
                            let s = sc.clone();
                            let l = lnk.clone();
                            handle.spawn(async move {
                                if !release_after_focus(&s, &l, sess).await {
                                    return;
                                }
                                l.release_next(&d, &s, sess, "after capture").await;
                            });
                        }
                    })
                    .await;
                }));
            }

            // Camera capture thread
            {
                let sc = scanner.clone();
                let sc_cb = scanner.clone();
                let up_cb = uploader.clone();
                let lnk_cb = link.clone();
                let lnk_focus = link.clone();
                let lnk_clip = link.clone();
                let sc_clip = scanner.clone();
                let dr_cb = dropper.clone();
                let stop_flag = cam_shutdown.clone();
                cam_thread = Some(std::thread::spawn(move || {
                    sc.run_capture_thread(
                        stop_flag,
                        move || {
                            let session = lnk_cb.current_session();
                            let fast = sc_cb.state.lock().unwrap().fast_scan_mode;
                            let cid = uuid::Uuid::new_v4().simple().to_string();
                            if !fast {
                                sc_cb.state.lock().unwrap().review_capture = Some(cid.clone());
                                lnk_cb.owe_drop(cid.clone(), session, dr_cb.enabled());
                            }
                            if let Some((num, cap)) = sc_cb.capture_now() {
                                if sc_cb.focus_busy() {
                                    // The beep is the signal to drop the next card by hand: not in
                                    // the middle of the focus check this capture started (it runs
                                    // on this thread once this returns)
                                    let (l, s) = (lnk_cb.clone(), sc_cb.clone());
                                    std::thread::spawn(move || {
                                        let until = std::time::Instant::now() + scanner::BEEP_WAIT_FOR_FOCUS;
                                        while s.focus_busy() && std::time::Instant::now() < until {
                                            std::thread::sleep(std::time::Duration::from_millis(50));
                                        }
                                        l.emit("captured", json!({"number": num}));
                                    });
                                } else {
                                    lnk_cb.emit("captured", json!({"number": num}));
                                }
                                up_cb.enqueue(
                                    cap.image_path,
                                    if fast { "auto" } else { "review" },
                                    cap.foil_is_image,
                                    cid,
                                    if fast { Some(session) } else { None },
                                    cap.frame,
                                );
                            } else {
                                lnk_cb.capture_failed(&sc_cb, "the picture could not be taken or saved (is the disk full?)");
                                return;
                            }
                            let mut st = sc_cb.state.lock().unwrap();
                            st.capture_pending = false;
                            if fast {
                                st.card_under_review = false;
                            }
                        },
                        move |pos| {
                            lnk_focus.emit("setting", json!({"key": "focus_value", "value": pos}));
                        },
                        move || {
                            let session = lnk_clip.current_session();
                            lnk_clip.dropper_failed(
                                &sc_clip,
                                session,
                                "card did not drop completely into the tray (clipped at frame edge)",
                            );
                        },
                    );
                }));
            }

            // Socket.IO /station link
            {
                let lnk = link.clone();
                let server = resolved.server.clone();
                let sid = resolved.id.clone();
                let sname = resolved.name.clone();
                let tok = resolved.token.clone();
                let port = cli.setup_port;
                let sc = scanner.clone();
                let dr = dropper.clone();
                let up = uploader.clone();
                let http_c = http.clone();
                let rx = run_stop_rx.clone();
                tasks.push(tokio::spawn(async move {
                    lnk.run_forever(server, sid, sname, tok, port, sc, dr, up, http_c, rx)
                        .await;
                }));
            }

            (Some(scanner), Some(link), Some(uploader))
        };

        if cli.setup_port > 0 {
            let setup_state = SetupAppState {
                data_dir: data_dir.clone(),
                resolved,
                login,
                scanner: scanner_opt,
                link: link_opt,
                uploader: uploader_opt,
                http,
                restart_tx: restart_tx.clone(),
            };
            let rx = run_stop_rx.clone();
            let port = cli.setup_port;
            tasks.push(tokio::spawn(async move {
                setup_web::serve(port, setup_state, rx).await;
            }));
        }

        // Wait for either Quit or Restart
        let should_restart = tokio::select! {
            _ = quit_rx.changed() => false,
            _ = restart_rx.changed() => true,
        };

        cam_shutdown.store(true, Ordering::Relaxed);
        let _ = run_stop_tx.send(true);
        for t in tasks {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(3), t).await;
        }
        if let Some(tg) = tray_guard {
            tg.shutdown().await;
        }
        if let Some(th) = cam_thread {
            let _ = th.join();
        }
        if !should_restart {
            break;
        }
        tracing::info!("Restarting card-station with updated settings...");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A capture that failed ends the run: nothing is left waiting for an answer that will not
    /// come (the card "under review", a capture pending, a drop owed for it)
    #[test]
    fn a_failed_capture_leaves_no_run_waiting() {
        let dir = std::env::temp_dir().join(format!("card-station-capfail-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = config::load_runtime_config(&dir, &dir);
        let sc = scanner::SharedScanner::new(cfg, "none".into());
        {
            let mut st = sc.state.lock().unwrap();
            st.auto_capture_enabled = true;
            st.fast_scan_mode = false;
            st.card_under_review = true;
            st.capture_pending = true;
        }
        let link = server_link::ServerLink::new();
        let session = link.current_session();
        link.owe_drop("cap-1".into(), session, true);
        link.capture_failed(&sc, "the disk is full");
        {
            let st = sc.state.lock().unwrap();
            assert!(!st.auto_capture_enabled && !st.card_under_review && !st.capture_pending);
        }
        assert_ne!(link.current_session(), session, "the run's session ended");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A capture the server refused ends the run it belongs to, and no other: one left from
    /// before (sent again after a restart) or taken by hand leaves the run going
    #[test]
    fn a_refused_capture_ends_only_its_own_run() {
        let dir = std::env::temp_dir().join(format!("card-station-refusedrun-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sc = scanner::SharedScanner::new(config::load_runtime_config(&dir, &dir), "none".into());
        let link = server_link::ServerLink::new();
        let start = |review: Option<&str>| {
            let mut st = sc.state.lock().unwrap();
            st.auto_capture_enabled = true;
            st.card_under_review = review.is_some();
            st.review_capture = review.map(str::to_string);
        };
        let running = || sc.state.lock().unwrap().auto_capture_enabled;

        start(Some("this-card"));
        link.capture_refused(&sc, "an-old-card", None, "no");
        assert!(running(), "another capture's refusal stopped the run");
        link.capture_refused(&sc, "this-card", None, "no");
        assert!(!running() && !sc.state.lock().unwrap().card_under_review);

        start(None);
        let session = link.current_session();
        link.capture_refused(&sc, "fast-old", Some(session.wrapping_sub(1)), "no");
        assert!(running(), "a capture of an earlier run stopped this one");
        link.capture_refused(&sc, "fast", Some(session), "no");
        assert!(!running());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_resolve_precedence_and_crop() {
        let saved = config::StationSaved {
            server: "http://10.0.0.5:5000/".into(),
            id: Some("saved-id".into()),
            name: Some("Desk".into()),
            token: "tok".into(),
            camera: Some("usb".into()),
            camera_index: Some("2".into()),
            crop: Some([0.1, 0.2, 0.8, 0.9]),
        };
        let r = config::resolve(Some("http://cli:5000/"), None, None, None, &saved, "host-pc");
        assert_eq!(r.server, "http://cli:5000");
        assert_eq!(r.fixed.get("server").map(String::as_str), Some("the command line"));
        assert_eq!(r.id, "saved-id");
        assert_eq!(r.name, "Desk");
        assert_eq!(config::checked_crop(Some(vec![0.7, 0.9, 0.3, 0.1])).unwrap(), Some([0.3, 0.1, 0.7, 0.9]));
        assert_eq!(config::checked_crop(Some(vec![0.0, 0.0, 1.0, 1.0])).unwrap(), None);
        assert!(config::checked_crop(Some(vec![0.1, 0.1, 0.12, 0.9])).is_err());
    }

    #[test]
    fn login_scrypt_and_cookie_roundtrip() {
        let dir = std::env::temp_dir().join(format!("card-station-login-{}", uuid::Uuid::new_v4()));
        let login = login::Login::new(&dir);
        assert!(!login.has_password());
        assert!(login.set_password("short").is_err());
        login.set_password("correct-horse-battery").unwrap();
        assert!(login.has_password());
        assert!(login.check("correct-horse-battery").unwrap());
        assert!(!login.check("wrong-pass").unwrap());
        let tok = login.new_session().unwrap();
        assert!(login.valid_session(Some(&tok)));
        assert!(!login.valid_session(Some("9999999999.badsignature")));
        // Reload from disk to verify persistence
        let login2 = login::Login::new(&dir);
        assert!(login2.valid_session(Some(&tok)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dropper_validation_rules() {
        assert!(!dropper::checked_dropper(None).unwrap().enabled);
        assert!(dropper::checked_dropper(Some(&json!({"enabled": true}))).is_err());
        assert!(dropper::checked_dropper(Some(&json!({"unknown": 1}))).is_err());
        let ok = dropper::checked_dropper(Some(&json!({
            "enabled": true,
            "feeder": {"ip": "192.168.1.50", "name": "feeder", "mac": "aa:bb:cc:dd:ee:ff"},
            "pair_key": "kkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkk"
        })))
        .unwrap();
        assert!(ok.enabled);
        assert_eq!(ok.feeder.unwrap().ip, "192.168.1.50");
    }

    #[test]
    fn dropper_legacy_gpio_keys() {
        // A Wi-Fi config saved by the legacy server carries its old GPIO keys: accepted, ignored
        let wifi = dropper::checked_dropper(Some(&json!({
            "enabled": true,
            "transport": "wifi",
            "chip": "gpiochip0", "pin": 17, "pulse_ms": 40, "active_low": false,
            "feeder": {"ip": "192.168.1.50"},
            "pair_key": "kkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkk"
        })))
        .unwrap();
        assert!(wifi.enabled);
        assert_eq!(wifi.feeder.unwrap().ip, "192.168.1.50");

        // A GPIO dropper (Raspberry Pi, no longer supported) loads as off, not as an error
        let gpio = dropper::checked_dropper(Some(&json!({
            "enabled": true, "transport": "gpio", "chip": "gpiochip0", "pin": 17, "pulse_ms": 40
        })))
        .unwrap();
        assert!(!gpio.enabled);
        assert!(gpio.feeder.is_none());
    }

    #[test]
    fn corner_net_runs_on_real_frame_if_present() {
        let top = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let Some(net) = corner_net::CornerNet::load("auto", &top) else {
            return; // skip if model or ORT not present
        };
        let frame_path = top.join("data/debug_frames/20261006_193428_new_card_soon_after_capture/1791333265.600_s0.jpg");
        if !frame_path.is_file() {
            return;
        }
        let img = image::open(&frame_path).unwrap().to_rgb8();
        let rgb = card_cv::img::ImgRgb::from_raw(img.width() as usize, img.height() as usize, img.into_raw());
        let (corners, score) = net.find(&rgb, None).expect("CornerNet inference succeeded");
        assert!(score.is_finite() && (0.0..=1.0).contains(&score));
        assert!(corners.iter().all(|p| p.x.is_finite() && p.y.is_finite()));
    }
}
