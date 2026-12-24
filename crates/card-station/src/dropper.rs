use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const FEEDER_WAIT_S: f64 = 10.0;
pub const FEEDER_HTTP_S: u64 = 2;
pub const FEEDER_TRIES: usize = 2;
pub const DISCOVERY_PORT: u16 = 50505;
pub const DISCOVERY_ASK: &[u8] = b"card-dropper?";
pub const DISCOVERY_S: f64 = 1.5;
pub const REDISCOVER_COOLDOWN_S: f64 = 15.0;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FeederInfo {
    pub ip: String,
    pub name: Option<String>,
    pub mac: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct DropperConfig {
    #[serde(default)]
    pub enabled: bool,
    pub feeder: Option<FeederInfo>,
    pub pair_key: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FoundFeeder {
    pub ip: String,
    pub name: String,
    pub mac: Option<String>,
    pub paired: bool,
    pub station: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SensorState {
    #[serde(rename = "type")]
    pub kind: String,
    pub present: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct DropperState {
    pub enabled: bool,
    pub pulses: u64,
    pub error: Option<String>,
    pub last_pulse: Option<f64>,
    pub busy: bool,
    pub last_drop: Option<String>,
    /// Always "wifi". Kept because the legacy server's page reads it
    /// (`scanner.js`: `dropper.transport === 'wifi'`) to show the feeder as online.
    pub transport: &'static str,
    pub feeder: Option<Value>,
    pub online: Option<bool>,
    pub sensor: Option<SensorState>,
}

/// The dropper settings this station uses: a Wi-Fi feeder only.
const DROPPER_KEYS: [&str; 3] = ["enabled", "feeder", "pair_key"];

/// Keys the legacy Python server still sends from its GPIO-dropper days (Raspberry Pi support
/// was dropped). Accepted and ignored, so a config saved there still loads here.
const LEGACY_GPIO_KEYS: [&str; 5] = ["transport", "chip", "pin", "pulse_ms", "active_low"];

pub fn checked_dropper(raw: Option<&Value>) -> Result<DropperConfig, String> {
    let Some(val) = raw else {
        return Ok(DropperConfig::default());
    };
    if val.is_null() {
        return Ok(DropperConfig::default());
    }
    let Some(obj) = val.as_object() else {
        return Err("The card dropper's settings are not a set of values".to_string());
    };
    for k in obj.keys() {
        if !DROPPER_KEYS.contains(&k.as_str()) && !LEGACY_GPIO_KEYS.contains(&k.as_str()) {
            return Err(format!("Unknown card dropper setting: {k}"));
        }
    }
    // A legacy server may still hold a GPIO dropper (Raspberry Pi pin). That transport is not
    // supported any more: the dropper is off rather than refused, so the station's other
    // settings and an earlier Wi-Fi pairing are not stuck behind an error every time.
    if let Some(t) = obj.get("transport").and_then(Value::as_str) {
        if t != "wifi" {
            tracing::warn!(
                "Card dropper: the '{t}' transport (Raspberry Pi GPIO) is not supported - dropper off; pair a Wi-Fi feeder instead"
            );
            return Ok(DropperConfig::default());
        }
    }
    let enabled = match obj.get("enabled") {
        None => false,
        Some(v) => v.as_bool().ok_or_else(|| "The card dropper's enabled is on or off (true / false)".to_string())?,
    };
    let feeder = match obj.get("feeder") {
        None | Some(Value::Null) => None,
        Some(Value::Object(f)) => {
            let ip = f
                .get("ip")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "The paired feeder's address is not an IPv4 address".to_string())?;
            ip.parse::<Ipv4Addr>()
                .map_err(|_| "The paired feeder's address is not an IPv4 address".to_string())?;
            let name = f.get("name").and_then(|v| v.as_str()).map(|s| s.to_string());
            let mac = f.get("mac").and_then(|v| v.as_str()).map(|s| s.to_string());
            Some(FeederInfo {
                ip: ip.to_string(),
                name,
                mac,
            })
        }
        _ => return Err("The paired feeder is not a feeder".to_string()),
    };
    let pair_key = match obj.get("pair_key") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            if s.len() < 16 || s.len() > 64 || !s.bytes().all(|b| (33..=126).contains(&b)) {
                return Err("The feeder's pair key is not one a feeder gives".to_string());
            }
            Some(s.clone())
        }
        _ => return Err("The feeder's pair key is not one a feeder gives".to_string()),
    };
    if enabled && (feeder.is_none() || pair_key.is_none()) {
        return Err("Pair a feeder before switching the card dropper on".to_string());
    }
    Ok(DropperConfig {
        enabled,
        feeder,
        pair_key,
    })
}

fn way_out_ip() -> Option<Ipv4Addr> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("192.0.2.1:9").ok()?;
    match sock.local_addr().ok()? {
        std::net::SocketAddr::V4(v4) if !v4.ip().is_loopback() => Some(*v4.ip()),
        _ => None,
    }
}

/// Discover Wi-Fi feeders on the local /24 via UDP broadcast + direct probe (port 50505).
pub fn find_feeders() -> Result<Vec<FoundFeeder>, String> {
    let sock = UdpSocket::bind("0.0.0.0:0")
        .map_err(|e| format!("The station cannot look for feeders ({e})"))?;
    let _ = sock.set_broadcast(true);
    let _ = sock.set_read_timeout(Some(Duration::from_millis(100)));

    let _ = sock.send_to(DISCOVERY_ASK, SocketAddrV4::new(Ipv4Addr::BROADCAST, DISCOVERY_PORT));
    if let Some(ip) = way_out_ip() {
        let [a, b, c, _] = ip.octets();
        let bcast = Ipv4Addr::new(a, b, c, 255);
        let _ = sock.send_to(DISCOVERY_ASK, SocketAddrV4::new(bcast, DISCOVERY_PORT));
        for host in 1u8..=254 {
            let target = Ipv4Addr::new(a, b, c, host);
            if target != ip {
                let _ = sock.send_to(DISCOVERY_ASK, SocketAddrV4::new(target, DISCOVERY_PORT));
            }
        }
    }

    let deadline = Instant::now() + Duration::from_secs_f64(DISCOVERY_S);
    let mut found: HashMap<String, FoundFeeder> = HashMap::new();
    let mut buf = [0u8; 1024];
    while Instant::now() < deadline {
        match sock.recv_from(&mut buf) {
            Ok((n, addr)) => {
                if let Ok(v) = serde_json::from_slice::<Value>(&buf[..n]) {
                    if v.get("feeder").is_some() || v.get("name").is_some() {
                        let ip = v
                            .get("ip")
                            .and_then(|x| x.as_str())
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| addr.ip().to_string());
                        let name = v
                            .get("feeder")
                            .or_else(|| v.get("name"))
                            .and_then(|x| x.as_str())
                            .unwrap_or("feeder")
                            .chars()
                            .take(40)
                            .collect();
                        found.insert(
                            ip.clone(),
                            FoundFeeder {
                                ip,
                                name,
                                mac: v.get("mac").and_then(|x| x.as_str()).map(|s| s.to_string()),
                                paired: v.get("paired").and_then(|x| x.as_bool()).unwrap_or(false),
                                station: v.get("station").and_then(|x| x.as_str()).map(|s| s.to_string()),
                            },
                        );
                    }
                }
            }
            Err(_) => {}
        }
    }
    let mut list: Vec<FoundFeeder> = found.into_values().collect();
    list.sort_by(|a, b| a.ip.cmp(&b.ip));
    Ok(list)
}

pub async fn pair_feeder(
    client: &reqwest::Client,
    ip: &str,
    config_key: &str,
    station_name: &str,
) -> Result<Value, String> {
    ip.parse::<Ipv4Addr>()
        .map_err(|_| "Not a feeder's address".to_string())?;
    if config_key.is_empty() {
        return Err("Type the feeder's key (the one set on its Wi-Fi page)".to_string());
    }
    let mut raw = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut raw);
    use base64::Engine as _;
    let pair_key = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw);
    let station_short: String = if station_name.is_empty() {
        "station".to_string()
    } else {
        station_name.chars().take(40).collect()
    };

    let resp = client
        .post(format!("http://{ip}/pair"))
        .timeout(Duration::from_secs(FEEDER_HTTP_S))
        .form(&[
            ("config_key", config_key),
            ("pair_key", pair_key.as_str()),
            ("station", station_short.as_str()),
        ])
        .send()
        .await
        .map_err(|e| format!("The feeder at {ip} does not answer ({e})"))?;
    let code = resp.status().as_u16();
    let answer: Value = resp.json().await.unwrap_or_else(|_| json!({}));
    if code != 200 || !answer.get("paired").and_then(|v| v.as_bool()).unwrap_or(false) {
        let msg = answer
            .get("error")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("The feeder did not pair ({code})"));
        return Err(msg);
    }
    let name: String = answer
        .get("feeder")
        .and_then(|v| v.as_str())
        .unwrap_or("feeder")
        .chars()
        .take(40)
        .collect();
    Ok(json!({
        "feeder": {
            "ip": ip,
            "name": name,
            "mac": answer.get("mac").cloned().unwrap_or(Value::Null),
        },
        "pair_key": pair_key,
    }))
}

struct DropperInner {
    config: DropperConfig,
    boot: Option<String>,
    last_number: u64,
    pulses: u64,
    error: Option<String>,
    error_is_offline: bool,
    last_drop: Option<String>,
    last_pulse: Option<f64>,
    busy: bool,
    online: Option<bool>,
    sensor: Option<SensorState>,
    last_rediscover: Option<Instant>,
}

#[derive(Clone)]
pub struct Dropper {
    inner: Arc<Mutex<DropperInner>>,
    http: reqwest::Client,
}

impl Dropper {
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            inner: Arc::new(Mutex::new(DropperInner {
                config: DropperConfig::default(),
                boot: None,
                last_number: 0,
                pulses: 0,
                error: None,
                error_is_offline: false,
                last_drop: None,
                last_pulse: None,
                busy: false,
                online: None,
                sensor: None,
                last_rediscover: None,
            })),
            http,
        }
    }

    pub fn enabled(&self) -> bool {
        self.inner.lock().unwrap().config.enabled
    }

    pub fn configure(&self, raw: Option<&Value>) -> Result<DropperConfig, String> {
        let cfg = checked_dropper(raw)?;
        let mut inner = self.inner.lock().unwrap();
        let same = inner.config.feeder == cfg.feeder && inner.config.pair_key == cfg.pair_key;
        if !same || !cfg.enabled {
            inner.boot = None;
            inner.online = None;
            inner.sensor = None;
            inner.last_drop = None;
            inner.last_rediscover = None;
        }
        inner.config = cfg.clone();
        if !cfg.enabled {
            inner.error = None;
            inner.error_is_offline = false;
        }
        Ok(cfg)
    }

    pub fn state(&self) -> DropperState {
        let inner = self.inner.lock().unwrap();
        DropperState {
            enabled: inner.config.enabled,
            pulses: inner.pulses,
            error: inner.error.clone(),
            last_pulse: inner.last_pulse,
            busy: inner.busy,
            last_drop: inner.last_drop.clone(),
            transport: "wifi",
            feeder: inner.config.feeder.as_ref().map(|f| {
                json!({
                    "ip": f.ip,
                    "name": f.name.as_deref().unwrap_or("feeder"),
                })
            }),
            online: inner.online,
            sensor: inner.sensor.clone(),
        }
    }

    /// Lightweight /status check; returns Some(new_feeder) if MAC rediscovery updated the IP.
    pub async fn probe(&self) -> Option<FeederInfo> {
        let (enabled, feeder) = {
            let inner = self.inner.lock().unwrap();
            if inner.busy {
                return None;
            }
            (inner.config.enabled, inner.config.feeder.clone())
        };
        if !enabled {
            return None;
        }
        let feeder = feeder?;
        if self.query_status(&feeder.ip).await {
            return None;
        }
        // Try MAC rediscovery if cooldown passed
        let can_scan = {
            let mut inner = self.inner.lock().unwrap();
            let ok = inner
                .last_rediscover
                .is_none_or(|t| t.elapsed().as_secs_f64() >= REDISCOVER_COOLDOWN_S);
            if ok {
                inner.last_rediscover = Some(Instant::now());
            }
            ok
        };
        if can_scan {
            if let Some(mac) = feeder.mac.as_deref().filter(|m| !m.is_empty()) {
                let mac_lower = mac.to_lowercase();
                if let Ok(found) = tokio::task::spawn_blocking(find_feeders).await.unwrap_or(Ok(vec![])) {
                    if let Some(m) = found.into_iter().find(|f| {
                        f.mac.as_deref().is_some_and(|fm| fm.to_lowercase() == mac_lower)
                            && f.ip != feeder.ip
                    }) {
                        if self.query_status(&m.ip).await {
                            let updated = FeederInfo {
                                ip: m.ip,
                                name: Some(m.name),
                                mac: feeder.mac.clone(),
                            };
                            let mut inner = self.inner.lock().unwrap();
                            inner.config.feeder = Some(updated.clone());
                            inner.boot = None;
                            return Some(updated);
                        }
                    }
                }
            }
        }
        self.inner.lock().unwrap().online = Some(false);
        None
    }

    async fn query_status(&self, ip: &str) -> bool {
        let Ok(resp) = self
            .http
            .get(format!("http://{ip}/status"))
            .timeout(Duration::from_secs(FEEDER_HTTP_S))
            .send()
            .await
        else {
            return false;
        };
        if resp.status().as_u16() != 200 {
            return false;
        }
        let Ok(v) = resp.json::<Value>().await else {
            return false;
        };
        let Some(st) = v.get("status").and_then(|x| x.as_object()) else {
            return false;
        };
        let sensor = st
            .get("sensor")
            .and_then(|s| s.as_object())
            .and_then(|sn| {
                let kind = sn.get("type")?.as_str()?.to_string();
                let present = sn.get("present").and_then(|p| p.as_bool()).unwrap_or(false);
                Some(SensorState { kind, present })
            });
        let mut inner = self.inner.lock().unwrap();
        inner.online = Some(true);
        inner.sensor = sensor;
        if let Some(b) = st.get("boot").and_then(|b| b.as_str()) {
            inner.boot = Some(b.to_string());
        }
        if inner.error_is_offline {
            inner.error = None;
            inner.error_is_offline = false;
        }
        true
    }

    /// Release one card from the paired Wi-Fi feeder.
    pub async fn pulse(&self, reason: &str) -> bool {
        matches!(self.release(reason).await, Ok(true))
    }

    /// Release one card: Ok(true) released, Ok(false) not asked (off, no feeder, one already
    /// on its way), Err(why) the feeder could not (empty, a card stuck, not answering)
    pub async fn release(&self, reason: &str) -> Result<bool, String> {
        let (ip, key, mut boot, n) = {
            let mut inner = self.inner.lock().unwrap();
            if !inner.config.enabled || inner.busy {
                return Ok(false);
            }
            let Some(ip) = inner.config.feeder.as_ref().map(|f| f.ip.clone()) else {
                return Ok(false);
            };
            let Some(key) = inner.config.pair_key.clone() else {
                return Ok(false);
            };
            inner.busy = true;
            let now_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            inner.last_number = (inner.last_number + 1).max(now_ms);
            (ip, key, inner.boot.clone(), inner.last_number)
        };

        let result = self.do_feed(&ip, &key, &mut boot, n).await;
        let mut inner = self.inner.lock().unwrap();
        inner.busy = false;
        inner.boot = boot;
        match result {
            Ok(drop_verdict) => {
                inner.pulses += 1;
                inner.last_pulse = Some(
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs_f64(),
                );
                inner.last_drop = drop_verdict;
                inner.error = None;
                inner.error_is_offline = false;
                inner.online = Some(true);
                tracing::info!("Card dropper: card released ({reason}) - {} since start", inner.pulses);
                Ok(true)
            }
            Err((msg, offline, drop_verdict)) => {
                inner.last_drop = drop_verdict;
                inner.online = Some(!offline);
                inner.error_is_offline = offline;
                if inner.error.as_deref() != Some(msg.as_str()) {
                    tracing::error!("Card dropper: {msg}");
                }
                inner.error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    async fn do_feed(
        &self,
        ip: &str,
        key: &str,
        boot_opt: &mut Option<String>,
        n: u64,
    ) -> Result<Option<String>, (String, bool, Option<String>)> {
        // Ensure we have boot id
        if boot_opt.is_none() {
            let resp = self
                .http
                .get(format!("http://{ip}/status"))
                .timeout(Duration::from_secs(FEEDER_HTTP_S))
                .send()
                .await
                .map_err(|e| (format!("the feeder at {ip} does not answer ({e})"), true, None))?;
            let ans: Value = resp.json().await.unwrap_or(Value::Null);
            let b = ans
                .pointer("/status/boot")
                .and_then(|v| v.as_str())
                .ok_or_else(|| (format!("the feeder at {ip} did not return a boot id"), true, None))?;
            *boot_opt = Some(b.to_string());
        }
        let mut boot = boot_opt.clone().unwrap();
        let mut boot_retried = false;

        // Ask for one card (idempotent by `n`)
        let mut tries = 0;
        loop {
            tries += 1;
            let res = self
                .http
                .post(format!("http://{ip}/feed"))
                .timeout(Duration::from_secs(FEEDER_HTTP_S))
                .form(&[
                    ("key", key),
                    ("boot", boot.as_str()),
                    ("n", &n.to_string()),
                ])
                .send()
                .await;
            match res {
                Err(e) => {
                    if tries < FEEDER_TRIES {
                        continue;
                    }
                    // Check if the feeder received it anyway
                    if let Ok(check) = self
                        .http
                        .get(format!("http://{ip}/feed?n={n}"))
                        .timeout(Duration::from_secs(FEEDER_HTTP_S))
                        .send()
                        .await
                    {
                        if check.status().as_u16() == 200 {
                            break;
                        }
                    }
                    return Err((
                        format!("the feeder at {ip} did not answer the request ({e})"),
                        true,
                        None,
                    ));
                }
                Ok(resp) => {
                    let code = resp.status().as_u16();
                    let ans: Value = resp.json().await.unwrap_or(Value::Null);
                    if code == 200 || code == 202 {
                        break;
                    }
                    if code == 409
                        && ans.get("refused").and_then(|v| v.as_str()) == Some("boot")
                        && !boot_retried
                    {
                        if let Some(new_boot) = ans.get("boot").and_then(|v| v.as_str()) {
                            boot = new_boot.to_string();
                            *boot_opt = Some(boot.clone());
                            boot_retried = true;
                            continue;
                        }
                    }
                    return Err((feed_refusal_message(code, &ans), false, None));
                }
            }
        }

        // Poll until done / failed / timeout
        let deadline = Instant::now() + Duration::from_secs_f64(FEEDER_WAIT_S);
        loop {
            if let Ok(resp) = self
                .http
                .get(format!("http://{ip}/feed?n={n}"))
                .timeout(Duration::from_secs(FEEDER_HTTP_S))
                .send()
                .await
            {
                let code = resp.status().as_u16();
                let ans: Value = resp.json().await.unwrap_or(Value::Null);
                let resp_boot = ans.get("boot").and_then(|v| v.as_str());
                if code == 404 || resp_boot.is_some_and(|b| b != boot) {
                    return Err((
                        "the feeder restarted while releasing the card - look at the pile before going on".to_string(),
                        false,
                        None,
                    ));
                }
                match ans.get("state").and_then(|v| v.as_str()) {
                    Some("done") => {
                        let drop_v = ans.get("drop").and_then(|v| v.as_str()).map(|s| s.to_string());
                        return Ok(drop_v);
                    }
                    Some("failed") => {
                        let drop_v = ans.get("drop").and_then(|v| v.as_str()).map(|s| s.to_string());
                        let err = ans.get("error").and_then(|v| v.as_str()).unwrap_or("unknown");
                        return Err((
                            format!("the feeder could not release the card ({err})"),
                            false,
                            drop_v,
                        ));
                    }
                    _ => {}
                }
            }
            if Instant::now() >= deadline {
                return Err((
                    format!("the feeder did not finish the card within {FEEDER_WAIT_S:.0} s"),
                    true,
                    None,
                ));
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
}

fn feed_refusal_message(code: u16, ans: &Value) -> String {
    let refused = ans.get("refused").and_then(|v| v.as_str());
    let detail = ans
        .get("error")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if code == 409 && refused == Some("busy") {
        if let Some(err) = detail.filter(|s| s.to_ascii_lowercase().contains("in use by")) {
            return err.to_string();
        }
        return "the feeder is still busy with a card - nothing asked".to_string();
    }
    if code == 409 && refused == Some("mode") {
        return detail
            .unwrap_or("the feeder is not in Wi-Fi mode - nothing fed")
            .to_string();
    }
    if code == 403 {
        return "the feeder refused this station's key - pair it again".to_string();
    }
    match detail {
        Some(err)
            if err.to_ascii_lowercase().starts_with("the dropper ")
                || err.to_ascii_lowercase().starts_with("the feeder ") =>
        {
            err.to_string()
        }
        Some(err) => format!("the feeder refused the card ({err})"),
        None => format!("the feeder refused the card (HTTP {code})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feed_refusal_mode_uses_clean_feeder_error() {
        let ans = json!({
            "boot": "6a887a4c",
            "error": "the dropper is in SOUND mode, not WIFI - nothing fed",
            "refused": "mode"
        });
        assert_eq!(
            feed_refusal_message(409, &ans),
            "the dropper is in SOUND mode, not WIFI - nothing fed"
        );
    }

    #[test]
    fn feed_refusal_mode_without_error_falls_back() {
        let ans = json!({ "boot": "6a887a4c", "refused": "mode" });
        assert_eq!(
            feed_refusal_message(409, &ans),
            "the feeder is not in Wi-Fi mode - nothing fed"
        );
    }

    #[test]
    fn feed_refusal_in_use_preserves_holder() {
        let held = json!({
            "boot": "6a887a4c",
            "error": "the dropper is in use by Kitchen Pi - nothing fed",
            "refused": "in_use"
        });
        assert_eq!(
            feed_refusal_message(409, &held),
            "the dropper is in use by Kitchen Pi - nothing fed"
        );
        let busy_held = json!({
            "boot": "6a887a4c",
            "error": "the dropper is in use by Kitchen Pi - nothing fed",
            "refused": "busy"
        });
        assert_eq!(
            feed_refusal_message(409, &busy_held),
            "the dropper is in use by Kitchen Pi - nothing fed"
        );
    }

    #[test]
    fn feed_refusal_busy_and_key_and_generic() {
        assert_eq!(
            feed_refusal_message(409, &json!({ "refused": "busy" })),
            "the feeder is still busy with a card - nothing asked"
        );
        assert_eq!(
            feed_refusal_message(403, &json!({ "error": "wrong key" })),
            "the feeder refused this station's key - pair it again"
        );
        assert_eq!(
            feed_refusal_message(409, &json!({ "error": "lid is open", "refused": "lid" })),
            "the feeder refused the card (lid is open)"
        );
        assert_eq!(
            feed_refusal_message(500, &Value::Null),
            "the feeder refused the card (HTTP 500)"
        );
    }
}
