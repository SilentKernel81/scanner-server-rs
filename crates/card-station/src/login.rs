use hmac::{Hmac, Mac};
use rand::RngCore;
use scrypt::{scrypt, Params};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::fs;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;

type HmacSha256 = Hmac<Sha256>;

pub const COOKIE_NAME: &str = "station_session";
pub const SESSION_SECONDS: u64 = 30 * 24 * 3600;
pub const MINIMUM_LENGTH: usize = 8;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ScryptCost {
    n: u32,
    r: u32,
    p: u32,
}

impl Default for ScryptCost {
    fn default() -> Self {
        Self {
            n: 1 << 14,
            r: 8,
            p: 1,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LoginRecord {
    salt: String,
    #[serde(default)]
    cost: ScryptCost,
    hash: String,
    key: String,
}

struct LoginInner {
    record: Option<LoginRecord>,
    failures: u32,
    locked_until: f64,
}

pub struct Login {
    file: PathBuf,
    pub fixed: bool,
    inner: Mutex<LoginInner>,
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

fn random_hex(nbytes: usize) -> String {
    let mut buf = vec![0u8; nbytes];
    rand::thread_rng().fill_bytes(&mut buf);
    hex::encode(buf)
}

fn hash_password(password: &str, salt_hex: &str, cost: &ScryptCost) -> Option<String> {
    let salt = hex::decode(salt_hex).ok()?;
    let log_n = cost.n.trailing_zeros() as u8;
    if (1u32 << log_n) != cost.n {
        return None;
    }
    let params = Params::new(log_n, cost.r, cost.p, 32).ok()?;
    let mut out = [0u8; 32];
    scrypt(password.as_bytes(), &salt, &params, &mut out).ok()?;
    Some(hex::encode(out))
}

fn ct_eq(a: &str, b: &str) -> bool {
    a.as_bytes().len() == b.as_bytes().len() && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}

impl Login {
    pub fn new(data_dir: &Path) -> Self {
        let file = data_dir.join("station_login.json");
        let env_pw = std::env::var("SCANNER_SETUP_PASSWORD")
            .ok()
            .filter(|s| !s.is_empty());
        let fixed = env_pw.is_some();
        let mut record: Option<LoginRecord> = fs::read_to_string(&file)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok());

        if let Some(pw) = env_pw {
            let matches = record.as_ref().is_some_and(|r| {
                hash_password(&pw, &r.salt, &r.cost)
                    .map(|h| ct_eq(&h, &r.hash))
                    .unwrap_or(false)
            });
            if !matches {
                let rec = Self::make_record(&pw);
                let _ = Self::write_record(&file, &rec);
                record = Some(rec);
            }
        }

        Self {
            file,
            fixed,
            inner: Mutex::new(LoginInner {
                record,
                failures: 0,
                locked_until: 0.0,
            }),
        }
    }

    fn make_record(password: &str) -> LoginRecord {
        let salt = random_hex(16);
        let cost = ScryptCost::default();
        let hash = hash_password(password, &salt, &cost).unwrap_or_default();
        LoginRecord {
            salt,
            cost,
            hash,
            key: random_hex(32),
        }
    }

    fn write_record(file: &Path, rec: &LoginRecord) -> std::io::Result<()> {
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = file.with_extension("json.tmp");
        let text = serde_json::to_string_pretty(rec)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        {
            let mut f = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)?;
            use std::io::Write;
            f.write_all(text.as_bytes())?;
            f.sync_all()?;
        }
        fs::rename(&tmp, file)?;
        Ok(())
    }

    pub fn has_password(&self) -> bool {
        self.inner.lock().unwrap().record.is_some()
    }

    pub fn set_password(&self, password: &str) -> Result<(), String> {
        if self.fixed {
            return Err("The password is set by SCANNER_SETUP_PASSWORD in the environment".to_string());
        }
        if password.len() < MINIMUM_LENGTH {
            return Err(format!("Choose a password of at least {MINIMUM_LENGTH} characters"));
        }
        let rec = Self::make_record(password);
        Self::write_record(&self.file, &rec)
            .map_err(|e| format!("Could not save password: {e}"))?;
        let mut inner = self.inner.lock().unwrap();
        inner.record = Some(rec);
        inner.failures = 0;
        inner.locked_until = 0.0;
        Ok(())
    }

    pub fn check(&self, password: &str) -> Result<bool, String> {
        let mut inner = self.inner.lock().unwrap();
        let now = now_secs();
        if now < inner.locked_until {
            let wait = (inner.locked_until - now).ceil() as u64;
            return Err(format!("Too many wrong passwords - try again in {wait} s"));
        }
        let Some(rec) = inner.record.as_ref() else {
            return Ok(false);
        };
        let ok = hash_password(password, &rec.salt, &rec.cost)
            .map(|h| ct_eq(&h, &rec.hash))
            .unwrap_or(false);
        if ok {
            inner.failures = 0;
            inner.locked_until = 0.0;
            Ok(true)
        } else {
            inner.failures = inner.failures.saturating_add(1);
            let delay = (1u64 << (inner.failures - 1).min(5)).min(30) as f64;
            inner.locked_until = now + delay;
            Ok(false)
        }
    }

    fn sign(key_hex: &str, payload: &str) -> Option<String> {
        let key = hex::decode(key_hex).ok()?;
        let mut mac = HmacSha256::new_from_slice(&key).ok()?;
        mac.update(payload.as_bytes());
        Some(hex::encode(mac.finalize().into_bytes()))
    }

    pub fn new_session(&self) -> Option<String> {
        let inner = self.inner.lock().unwrap();
        let rec = inner.record.as_ref()?;
        let expiry = (now_secs() as u64 + SESSION_SECONDS).to_string();
        let sig = Self::sign(&rec.key, &expiry)?;
        Some(format!("{expiry}.{sig}"))
    }

    pub fn valid_session(&self, token: Option<&str>) -> bool {
        let Some(tok) = token else { return false };
        let Some((expiry_s, sig)) = tok.split_once('.') else { return false };
        let Ok(expiry) = expiry_s.parse::<u64>() else { return false };
        if now_secs() as u64 >= expiry {
            return false;
        }
        let inner = self.inner.lock().unwrap();
        let Some(rec) = inner.record.as_ref() else { return false };
        Self::sign(&rec.key, expiry_s)
            .map(|expected| ct_eq(&expected, sig))
            .unwrap_or(false)
    }

    pub fn cookie_header(value: &str) -> String {
        if value.is_empty() {
            format!("{COOKIE_NAME}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0")
        } else {
            format!("{COOKIE_NAME}={value}; Path=/; HttpOnly; SameSite=Strict; Max-Age={SESSION_SECONDS}")
        }
    }
}

pub fn session_from_cookie(cookie_header: Option<&str>) -> Option<String> {
    let header = cookie_header?;
    for part in header.split(';') {
        let trimmed = part.trim();
        if let Some(val) = trimmed.strip_prefix(&format!("{COOKIE_NAME}=")) {
            return Some(val.to_string());
        }
    }
    None
}
