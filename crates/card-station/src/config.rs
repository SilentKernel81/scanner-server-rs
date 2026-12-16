use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use url::Url;

pub const DEFAULT_SETUP_PORT: u16 = 8080;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StationSaved {
    #[serde(default)]
    pub server: String,
    pub id: Option<String>,
    pub name: Option<String>,
    #[serde(default)]
    pub token: String,
    pub camera: Option<String>,
    pub camera_index: Option<String>,
    pub crop: Option<[f64; 4]>,
}

impl Default for StationSaved {
    fn default() -> Self {
        Self {
            server: String::new(),
            id: None,
            name: None,
            token: String::new(),
            camera: None,
            camera_index: None,
            crop: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedStation {
    pub server: String,
    pub id: String,
    pub name: String,
    pub token: String,
    pub camera: String,
    pub camera_index: Option<String>,
    pub crop: Option<[f64; 4]>,
    pub fixed: HashMap<String, String>,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct StationRuntimeConfig {
    pub top_dir: PathBuf,
    pub user_dir: PathBuf,
    pub data_dir: PathBuf,
    pub captures_dir: PathBuf,
    pub resolution: (u32, u32),
    pub fps: u32,
    pub rotate: i32,
    pub crop: Option<[f64; 4]>,
    pub allow_landscape: bool,
    pub neural: String,
    pub auto_capture_delay: f64,
    pub stability_frames: usize,
    pub fast_scan_stability_frames: usize,
    pub min_sharpness: f64,
    pub max_movement: f64,
    pub refocus_every: i32,
    pub refocus_on_drop: f64,
}

#[derive(Debug, Deserialize, Default)]
struct YamlRoot {
    camera: Option<YamlCamera>,
    detection: Option<YamlDetection>,
    auto_capture: Option<YamlAutoCapture>,
    fast_scan: Option<YamlFastScan>,
}

#[derive(Debug, Deserialize, Default)]
struct YamlCamera {
    #[serde(rename = "type")]
    cam_type: Option<String>,
    usb_index: Option<serde_yaml::Value>,
    resolution: Option<[u32; 2]>,
    fps: Option<u32>,
    rotate: Option<i32>,
    crop: Option<[f64; 4]>,
}

#[derive(Debug, Deserialize, Default)]
struct YamlDetection {
    allow_landscape: Option<bool>,
    neural: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct YamlAutoCapture {
    delay: Option<f64>,
    stability_frames: Option<usize>,
    min_sharpness: Option<f64>,
    max_movement: Option<f64>,
    refocus_every: Option<i32>,
    refocus_on_drop: Option<f64>,
}

#[derive(Debug, Deserialize, Default)]
struct YamlFastScan {
    stability_frames: Option<usize>,
}

pub fn detect_top_dir() -> PathBuf {
    if let Ok(appdir) = std::env::var("APPDIR") {
        let cand = PathBuf::from(&appdir).join("usr/app");
        if cand.join("config.yaml").is_file() {
            return cand;
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        for anc in exe.ancestors() {
            if anc.join("config.yaml").is_file() {
                return anc.to_path_buf();
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        for anc in cwd.ancestors() {
            if anc.join("config.yaml").is_file() {
                return anc.to_path_buf();
            }
        }
        return cwd;
    }
    PathBuf::from(".")
}

pub fn detect_user_dir(top_dir: &Path) -> PathBuf {
    if let Ok(home) = std::env::var("MTG_SCANNER_HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home);
        }
    }
    if std::env::var("APPDIR").is_ok_and(|s| !s.is_empty()) {
        if let Ok(home) = std::env::var("HOME") {
            if !home.is_empty() {
                return PathBuf::from(home).join(".mtg-scanner-station");
            }
        }
    }
    top_dir.to_path_buf()
}

pub fn load_runtime_config(top_dir: &Path, user_dir: &Path) -> StationRuntimeConfig {
    let mut cfg = StationRuntimeConfig {
        top_dir: top_dir.to_path_buf(),
        user_dir: user_dir.to_path_buf(),
        data_dir: user_dir.join("data"),
        captures_dir: user_dir.join("station_captures"),
        resolution: (2560, 1440),
        fps: 20,
        rotate: 0,
        crop: None,
        allow_landscape: false,
        neural: "auto".to_string(),
        auto_capture_delay: 1.0,
        stability_frames: 5,
        fast_scan_stability_frames: 6,
        min_sharpness: 250.0,
        max_movement: 0.015,
        refocus_every: 10,
        refocus_on_drop: 0.35,
    };

    for path in [top_dir.join("config.yaml"), user_dir.join("config.yaml")] {
        if let Ok(text) = fs::read_to_string(&path) {
            if let Ok(parsed) = serde_yaml::from_str::<YamlRoot>(&text) {
                if let Some(c) = parsed.camera {
                    if let Some(res) = c.resolution {
                        cfg.resolution = (res[0], res[1]);
                    }
                    if let Some(fps) = c.fps {
                        cfg.fps = fps.max(1);
                    }
                    if let Some(rot) = c.rotate {
                        cfg.rotate = rot;
                    }
                    if let Some(crop) = c.crop {
                        cfg.crop = Some(crop);
                    }
                    let _ = (c.cam_type, c.usb_index);
                }
                if let Some(d) = parsed.detection {
                    if let Some(v) = d.allow_landscape {
                        cfg.allow_landscape = v;
                    }
                    if let Some(v) = d.neural {
                        cfg.neural = v;
                    }
                }
                if let Some(a) = parsed.auto_capture {
                    if let Some(v) = a.delay { cfg.auto_capture_delay = v; }
                    if let Some(v) = a.stability_frames { cfg.stability_frames = v; }
                    if let Some(v) = a.min_sharpness { cfg.min_sharpness = v; }
                    if let Some(v) = a.max_movement { cfg.max_movement = v; }
                    if let Some(v) = a.refocus_every { cfg.refocus_every = v; }
                    if let Some(v) = a.refocus_on_drop { cfg.refocus_on_drop = v; }
                }
                if let Some(f) = parsed.fast_scan {
                    if let Some(v) = f.stability_frames { cfg.fast_scan_stability_frames = v; }
                }
            }
        }
    }
    if let Ok(neural) = std::env::var("SCANNER_NEURAL_DETECTOR") {
        if !neural.trim().is_empty() {
            cfg.neural = neural;
        }
    }
    cfg
}

pub fn machine_name() -> String {
    let raw = fs::read_to_string("/etc/host_hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            hostname::get()
                .ok()
                .and_then(|s| s.into_string().ok())
                .unwrap_or_else(|| "station".to_string())
        });
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '-' })
        .take(40)
        .collect();
    if cleaned.is_empty() {
        "station".to_string()
    } else {
        cleaned
    }
}

pub fn settings_file(data_dir: &Path) -> PathBuf {
    data_dir.join("station.json")
}

pub fn load_saved(data_dir: &Path) -> StationSaved {
    let path = settings_file(data_dir);
    match fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
        Err(_) => StationSaved::default(),
    }
}

pub fn save_settings(data_dir: &Path, saved: &StationSaved) -> std::io::Result<()> {
    fs::create_dir_all(data_dir)?;
    let path = settings_file(data_dir);
    let tmp = path.with_extension("json.tmp");
    let payload = serde_json::to_string_pretty(saved)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        use std::io::Write;
        f.write_all(payload.as_bytes())?;
        f.sync_all()?;
    }
    fs::rename(&tmp, &path)?;
    Ok(())
}

pub fn resolve(
    cli_server: Option<&str>,
    cli_id: Option<&str>,
    cli_name: Option<&str>,
    cli_token: Option<&str>,
    saved: &StationSaved,
    host: &str,
) -> ResolvedStation {
    let mut fixed = HashMap::new();
    let pick = |key: &str,
                cli: Option<&str>,
                env_var: &str,
                saved_val: Option<&str>,
                fixed: &mut HashMap<String, String>|
     -> Option<String> {
        if let Some(v) = cli.filter(|s| !s.is_empty()) {
            fixed.insert(key.to_string(), "the command line".to_string());
            return Some(v.to_string());
        }
        if let Ok(v) = std::env::var(env_var) {
            if !v.is_empty() {
                fixed.insert(key.to_string(), format!("{env_var} in the environment"));
                return Some(v);
            }
        }
        saved_val.filter(|s| !s.is_empty()).map(|s| s.to_string())
    };

    let server = pick("server", cli_server, "SCANNER_SERVER", Some(&saved.server), &mut fixed)
        .unwrap_or_default()
        .trim_end_matches('/')
        .to_string();
    let id = pick("id", cli_id, "SCANNER_STATION_ID", saved.id.as_deref(), &mut fixed)
        .unwrap_or_else(|| host.to_string());
    let name = pick("name", cli_name, "SCANNER_STATION_NAME", saved.name.as_deref(), &mut fixed)
        .unwrap_or_else(|| id.clone());
    let token = pick("token", cli_token, "SCANNER_STATION_TOKEN", Some(&saved.token), &mut fixed)
        .unwrap_or_default();
    let camera = pick("camera", None, "SCANNER_CAMERA", saved.camera.as_deref(), &mut fixed)
        .filter(|c| c == "auto" || c == "usb")
        .unwrap_or_else(|| "auto".to_string());
    let camera_index = pick(
        "camera_index",
        None,
        "SCANNER_CAMERA_INDEX",
        saved.camera_index.as_deref(),
        &mut fixed,
    );

    ResolvedStation {
        server,
        id,
        name,
        token,
        camera,
        camera_index,
        crop: saved.crop,
        fixed,
    }
}

pub fn valid_station_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 40
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub fn checked_crop(raw: Option<Vec<f64>>) -> Result<Option<[f64; 4]>, String> {
    let Some(vals) = raw else { return Ok(None); };
    if vals.is_empty() {
        return Ok(None);
    }
    if vals.len() != 4 {
        return Err("The crop must be four numbers".to_string());
    }
    let c: Vec<f64> = vals.into_iter().map(|v| v.clamp(0.0, 1.0)).collect();
    let (x1, x2) = if c[0] <= c[2] { (c[0], c[2]) } else { (c[2], c[0]) };
    let (y1, y2) = if c[1] <= c[3] { (c[1], c[3]) } else { (c[3], c[1]) };
    if x2 - x1 < 0.05 || y2 - y1 < 0.05 {
        return Err("The crop is too small - drag a larger area".to_string());
    }
    if (x1, y1, x2, y2) == (0.0, 0.0, 1.0, 1.0) {
        return Ok(None);
    }
    let r = |v: f64| (v * 10000.0).round() / 10000.0;
    Ok(Some([r(x1), r(y1), r(x2), r(y2)]))
}

pub fn tidy_server_url(raw: &str) -> Result<String, String> {
    let mut s = raw.trim().trim_end_matches('/').to_string();
    if s.is_empty() {
        return Ok(String::new());
    }
    if !s.starts_with("http://") && !s.starts_with("https://") {
        s = format!("http://{s}");
    }
    match Url::parse(&s) {
        Ok(u) if u.host_str().is_some() => Ok(s),
        _ => Err("The server address is not an address, e.g. http://192.168.1.20:5000".to_string()),
    }
}

pub fn checked_form(data: &serde_json::Value, current: &StationSaved) -> Result<StationSaved, String> {
    let mut values = current.clone();
    let Some(obj) = data.as_object() else {
        return Err("Invalid settings payload".to_string());
    };
    if let Some(v) = obj.get("server") {
        values.server = tidy_server_url(v.as_str().unwrap_or(""))?;
    }
    if let Some(v) = obj.get("id") {
        let s = v.as_str().unwrap_or("").trim();
        if !s.is_empty() && !valid_station_id(s) {
            return Err("The id must be 1-40 letters, digits, - or _".to_string());
        }
        values.id = if s.is_empty() { None } else { Some(s.to_string()) };
    }
    if let Some(v) = obj.get("name") {
        let s: String = v.as_str().unwrap_or("").trim().chars().take(60).collect();
        values.name = if s.is_empty() { None } else { Some(s) };
    }
    if obj.get("remove_token").and_then(|v| v.as_bool()).unwrap_or(false) {
        values.token.clear();
    } else if let Some(t) = obj.get("token").and_then(|v| v.as_str()) {
        if !t.trim().is_empty() {
            values.token = t.trim().to_string();
        }
    }
    if let Some(cam) = obj.get("camera").and_then(|v| v.as_str()) {
        if cam != "auto" && cam != "usb" {
            return Err("Unknown kind of camera".to_string());
        }
        values.camera = Some(cam.to_string());
        let idx = obj
            .get("camera_index")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        values.camera_index = if idx.is_empty() { None } else { Some(idx.clone()) };
        if cam == "usb" && !idx.is_empty() {
            camera_index_from(&idx)?;
        }
    }
    if let Some(crop_val) = obj.get("crop") {
        if crop_val.is_null() {
            values.crop = None;
        } else if let Some(arr) = crop_val.as_array() {
            let nums: Result<Vec<f64>, _> = arr
                .iter()
                .map(|x| x.as_f64().ok_or_else(|| "The crop must be four numbers".to_string()))
                .collect();
            values.crop = checked_crop(Some(nums?))?;
        } else {
            return Err("The crop must be four numbers".to_string());
        }
    }
    Ok(values)
}

#[derive(Debug, Clone, Serialize)]
pub struct CameraInfo {
    pub kind: String,
    pub index: String,
    pub label: String,
}

fn is_laptop_camera(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.contains("integrated")
        || lower.contains("built-in")
        || lower.contains("builtin")
        || lower.contains("facetime")
        || lower.split(|c: char| !c.is_alphanumeric()).any(|w| w == "ir")
}

pub fn stable_v4l_path(device: &str) -> Option<String> {
    let mut entries: Vec<PathBuf> = fs::read_dir("/dev/v4l/by-id")
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    entries.sort();
    for link in entries {
        if let Ok(target) = fs::canonicalize(&link) {
            if target == Path::new(device) {
                return Some(link.display().to_string());
            }
        }
    }
    None
}

pub fn list_usb_cameras() -> Vec<CameraInfo> {
    let mut nodes: Vec<(u32, PathBuf)> = fs::read_dir("/sys/class/video4linux")
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter_map(|p| {
            let name = p.file_name()?.to_str()?;
            let n = name.strip_prefix("video")?.parse::<u32>().ok()?;
            Some((n, p))
        })
        .collect();
    nodes.sort_by_key(|(n, _)| *n);

    let mut out = Vec::new();
    for (n, node) in nodes {
        let Ok(dev_real) = fs::canonicalize(node.join("device")) else { continue };
        if !dev_real.display().to_string().contains("/usb") {
            continue;
        }
        let Ok(idx_str) = fs::read_to_string(node.join("index")) else { continue };
        if idx_str.trim() != "0" {
            continue;
        }
        let Ok(name) = fs::read_to_string(node.join("name")) else { continue };
        let name = name.trim();
        let dev = format!("/dev/video{n}");
        let index = stable_v4l_path(&dev).unwrap_or_else(|| n.to_string());
        out.push(CameraInfo {
            kind: "usb".to_string(),
            index,
            label: format!("{name}  ({dev})"),
        });
    }
    out
}

pub fn auto_camera_index() -> Option<u32> {
    let mut cams: Vec<(u32, String)> = Vec::new();
    let mut nodes: Vec<(u32, PathBuf)> = fs::read_dir("/sys/class/video4linux")
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter_map(|p| {
            let name = p.file_name()?.to_str()?;
            let n = name.strip_prefix("video")?.parse::<u32>().ok()?;
            Some((n, p))
        })
        .collect();
    nodes.sort_by_key(|(n, _)| *n);
    for (n, node) in nodes {
        let Ok(dev_real) = fs::canonicalize(node.join("device")) else { continue };
        if !dev_real.display().to_string().contains("/usb") {
            continue;
        }
        let Ok(idx_str) = fs::read_to_string(node.join("index")) else { continue };
        if idx_str.trim() != "0" {
            continue;
        }
        let Ok(name) = fs::read_to_string(node.join("name")) else { continue };
        cams.push((n, name.trim().to_string()));
    }
    cams.iter()
        .find(|(_, name)| !is_laptop_camera(name))
        .or_else(|| cams.first())
        .map(|(n, _)| *n)
}

pub fn camera_index_from(value: &str) -> Result<u32, String> {
    let v = value.trim();
    if v.eq_ignore_ascii_case("auto") || v.is_empty() {
        return auto_camera_index().ok_or_else(|| "auto: no USB camera found".to_string());
    }
    if let Ok(n) = v.parse::<u32>() {
        return Ok(n);
    }
    let resolved = fs::canonicalize(v).unwrap_or_else(|_| PathBuf::from(v));
    let s = resolved.display().to_string();
    if let Some(digits) = s.strip_prefix("/dev/video") {
        if let Ok(n) = digits.parse::<u32>() {
            return Ok(n);
        }
    }
    Err(format!("{value}: not a number or a /dev/videoN device ({s})"))
}

pub fn machine_temperature() -> Option<f64> {
    let text = fs::read_to_string("/sys/class/thermal/thermal_zone0/temp").ok()?;
    let milli: f64 = text.trim().parse().ok()?;
    Some((milli / 100.0).round() / 10.0)
}
