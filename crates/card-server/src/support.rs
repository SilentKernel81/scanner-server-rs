//! The support file (legacy `core/support.py`): one zip of plain text an admin can read and
//! then send to whoever helps them. Nothing here sends anything anywhere.
//!
//! The legacy rules, kept:
//! 1. What goes in is ALLOWED by name, never "everything except": a new log, setting or table
//!    is not in the file until it is named here.
//! 2. Secrets are removed three ways: their exact values, read from where the server keeps
//!    them ([`secret_values`]); the shapes of keys and credentials ([`Scrubber::clean`]); and the
//!    finished zip is searched again for every exact value: if one survived, there is no file.
//! 3. Databases are only ever opened read-only, and never their rows: counts.
//!
//! New with workspaces: people appear as `person-1`, `person-2` (their usernames and display
//! names are replaced wherever they occur), with their row counts; the tokens and hashes of
//! logins, sessions, share links, stations and API clients are only counted.
//!
//! What it cannot hide, and the page says so: card names, station names and what was read
//! from the cards remain, so a support file shows part of a collection.

use regex::{Captures, Regex};
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// The logs that may go in, by name, from `data/logs/` (each with its older part `<name>.1`).
pub const LOG_FILES: &[&str] = &[
    "errors.log",
    "crash-server.log",
    "crash-station.log",
    "app.log",
    "station.log",
    "reading.jsonl",
];
/// Of each log, the newest part.
pub const LOG_TAIL_BYTES: u64 = 2 * 1024 * 1024;
/// A shorter "secret" would be replaced everywhere it happens to occur.
const MIN_SECRET_LENGTH: usize = 8;
/// The server's settings shown, by name, and of each the fields shown.
const VISION_FIELDS: &[&str] = &["enabled", "provider", "model"];
const SETTINGS_SHOWN: &[&str] = &["auto_schedules", "reading_pipeline"];
/// Of a station: its settings by name.
/// The environment variables the server reads: shown as set or not.
const ENVIRONMENT_SHOWN: &[&str] = &["OCR_PROVIDER", "ORT_DYLIB_PATH", "CARD_OCR_BUNDLE", "FOIL_NET_PATH", "RUST_LOG"];
const STATION_SETTINGS: &[&str] = &["focus_value", "camera_rotation", "refocus_every", "refocus_on_drop", "fixed_area_enabled", "debug_trace", "renamed"];
const DROPPER_FIELDS: &[&str] = &["enabled", "transport"];
/// The databases counted: the server's, and each person's.
const SERVER_DATABASES: &[&str] = &["server.db", "cards_database.db", "web_cache.db"];
const USER_DATABASES: &[&str] = &["collection.db", "arena_inventory.db"];
/// A field of a JSON value whose text is a secret (`api_key`, `token`, ...).
static SECRET_FIELD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)key|token|secret|password|hash|salt").unwrap());
/// An environment variable whose value is a secret (`API_KEY`, `STATION_TOKEN`; not `KEYBOARD`).
static SECRET_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(?:^|_)(?:KEY|TOKEN|SECRET|PASSWORD)$").unwrap());

pub const README: &str = "Card Scanner support file

Everything in this zip is plain text: open any file to see what you would be sending.

manifest.json   which build this is, the operating system, the machine's size
server.json     the card catalog, the picture index and price data: counts and health
settings.json   the server's choices (no keys: only whether each one is set), which of its
                environment variables are set, how many
                people, sessions, share links and tokens there are (counts only)
stations.json   the cameras and their settings
databases.json  sizes and row counts of the databases, not their contents
logs/           the newest part of each log

Removed: API keys, passwords and their hashes, tokens, share links, people's names (shown
as person-1, person-2), your home folder, network addresses and this computer's name
(shown as aliases such as private-ip-1 and host-1).
Still there: card names, camera names, and what was read from your cards, so this file
shows part of your collection.

Nothing was sent anywhere. You decide whether and to whom to send this file.
";

// ---------------------------------------------------------------------------------------------
// What must not leave
// ---------------------------------------------------------------------------------------------

static IPV4: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d{1,3}(?:\.\d{1,3}){3}").unwrap());
static MAC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[0-9A-Fa-f]{2}(?::[0-9A-Fa-f]{2}){5}").unwrap());
static EMAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}").unwrap());
static URL_LOGIN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)(\b[a-z][a-z0-9+.-]*://)[^/\s'"@]+@"#).unwrap());
static URL_QUERY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)(\bhttps?://[^\s'"?<>]+)\?[^\s'"<>]*"#).unwrap());
static AUTH_HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\b(authorization|x-api-key|x-goog-api-key|x-station-token|cookie)(["']?\s*[:=]\s*["']?)(?:(?:bearer|basic)\s+)?[^\s"',}]+"#).unwrap()
});
static KEY_SHAPES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bsk-[A-Za-z0-9_-]{16,}|\bAIza[0-9A-Za-z_-]{20,}").unwrap());
/// This server's own tokens (sessions, share links, stations, API clients) and their hashes are
/// 64 hex digits: the database keeps only the hashes, so a raw token in a log line can only be
/// known by its shape; an API token has a `csapi_` in front. (Ids are 32: they stay.)
static TOKEN_SHAPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:[a-z]+_)?[0-9a-f]{64,}\b").unwrap());
static HOME_UNIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"/(?:home|Users)/[^/\s'":]+"#).unwrap());
static HOME_WINDOWS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"[A-Za-z]:\\Users\\[^\\\s'"]+"#).unwrap());
static URL_HOST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)(\bhttps?://(?:<credentials>@)?)([^/:\s'"<>?]+)"#).unwrap());
static POOL_HOST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(\bhost=['"])([^'"]+)"#).unwrap());
/// What a station removes or syncs a copy by: of no use to read, and not to be handed around.
static CAPTURE_KEYS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""(capture_key|sync_key)":\s*"[^"]*""#).unwrap());
/// A share link's address carries its token.
static SHARE_PATH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"/(share|api/share)/[A-Za-z0-9_-]{8,}").unwrap());
const LOCAL_DOMAINS: &[&str] = &[".local", ".lan", ".home", ".internal", ".localdomain", ".home.arpa"];

/// `re`'s matches in `text` whose neighbours pass `edge` (Rust's regex has no look-around),
/// each replaced by `with`.
fn replace_bounded(text: &str, re: &Regex, edge: impl Fn(char) -> bool, with: impl FnMut(&str) -> String) -> String {
    replace_between(text, re, &edge, &edge, with)
}

/// [`replace_bounded`] with a different rule for the character before and after.
fn replace_between(text: &str, re: &Regex, before_edge: &dyn Fn(char) -> bool, after_edge: &dyn Fn(char) -> bool, mut with: impl FnMut(&str) -> String) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for m in re.find_iter(text) {
        let before = text[..m.start()].chars().next_back();
        let after = text[m.end()..].chars().next();
        if before.is_some_and(before_edge) || after.is_some_and(after_edge) {
            continue;
        }
        out.push_str(&text[last..m.start()]);
        out.push_str(&with(m.as_str()));
        last = m.end();
    }
    out.push_str(&text[last..]);
    out
}

/// A pattern for any of `words`, longest first (so a longer name is not cut by a shorter one).
fn words_pattern(words: &[String]) -> Option<Regex> {
    let mut words: Vec<&String> = words.iter().collect();
    words.sort_by_key(|w| std::cmp::Reverse(w.len()));
    words.dedup();
    if words.is_empty() {
        return None;
    }
    Regex::new(&words.iter().map(|w| regex::escape(w)).collect::<Vec<_>>().join("|")).ok()
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

/// What one bundle knows to remove. The same address, device, computer or person gets the same
/// alias in every file of one bundle (`private-ip-1`, `mac-1`, `host-1`, `person-1`), so a
/// problem between two machines can still be followed; the aliases mean nothing outside it.
pub struct Scrubber {
    pub secrets: Vec<String>,
    aliases: HashMap<(&'static str, String), String>,
    counts: HashMap<&'static str, usize>,
    folders: Vec<(Regex, &'static str)>,
    hosts: Option<Regex>,
    os_user: Option<Regex>,
    people: Option<Regex>,
    person_alias: HashMap<String, String>,
}

impl Scrubber {
    /// `secrets`: exact values to remove; `data_dir`: shown as `<data folder>`; `people`:
    /// (username, display name) pairs, in the order they are aliased.
    pub fn new(secrets: Vec<String>, data_dir: &Path, people: &[(String, String)]) -> Self {
        let mut secrets: Vec<String> = secrets.into_iter().filter(|s| s.chars().count() >= MIN_SECRET_LENGTH).collect();
        secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
        secrets.dedup();
        let home = std::env::var("HOME").unwrap_or_default();
        let data = data_dir.canonicalize().unwrap_or_else(|_| data_dir.to_path_buf()).display().to_string();
        let given = data_dir.display().to_string();
        // Whole paths only: a data folder at /app must not change /application or /usr/app
        let mut folders: Vec<(String, &'static str)> = vec![(data, "<data folder>"), (given, "<data folder>"), (home, "~")];
        folders.retain(|(f, _)| f.len() > 1);
        folders.sort_by_key(|(f, _)| std::cmp::Reverse(f.len()));
        folders.dedup_by(|a, b| a.0 == b.0);
        let folders = folders.into_iter().filter_map(|(f, shown)| Regex::new(&regex::escape(&f)).ok().map(|r| (r, shown))).collect();
        let mut names = Vec::new();
        for source in ["/proc/sys/kernel/hostname", "/etc/hostname", "/etc/host_hostname"] {
            if let Ok(n) = std::fs::read_to_string(source) {
                let n = n.trim().to_string();
                names.push(n.split('.').next().unwrap_or("").to_string());
                names.push(n);
            }
        }
        if let Ok(n) = std::env::var("HOSTNAME") {
            names.push(n);
        }
        names.retain(|n| n.len() >= 3 && !n.eq_ignore_ascii_case("localhost"));
        let user = std::env::var("USER").or_else(|_| std::env::var("LOGNAME")).unwrap_or_default();
        let os_user = (user.len() >= 3 && !["root", "user", "app"].contains(&user.as_str()))
            .then(|| words_pattern(&[user]))
            .flatten();
        let mut person_alias = HashMap::new();
        let mut words = Vec::new();
        for (i, (username, display)) in people.iter().enumerate() {
            for name in [username, display] {
                if name.chars().count() >= 3 {
                    person_alias.entry(name.to_lowercase()).or_insert_with(|| format!("person-{}", i + 1));
                    words.push(name.clone());
                }
            }
        }
        let people_re = words_pattern(&words).map(|r| Regex::new(&format!("(?i){}", r.as_str())).unwrap());
        Scrubber {
            secrets,
            aliases: HashMap::new(),
            counts: HashMap::new(),
            folders,
            hosts: words_pattern(&names),
            os_user,
            people: people_re,
            person_alias,
        }
    }

    fn alias(&mut self, kind: &'static str, value: &str) -> String {
        if let Some(a) = self.aliases.get(&(kind, value.to_string())) {
            return a.clone();
        }
        let n = self.counts.entry(kind).or_insert(0);
        *n += 1;
        let a = format!("{kind}-{n}");
        self.aliases.insert((kind, value.to_string()), a.clone());
        a
    }

    fn ip(&mut self, text: &str) -> String {
        let Ok(address) = text.parse::<std::net::Ipv4Addr>() else {
            return text.to_string(); // 999.1.2.3: not an address
        };
        if address.is_loopback() || address.is_unspecified() {
            return text.to_string(); // says something, reveals nothing
        }
        let kind = if address.is_private() || address.is_link_local() { "private-ip" } else { "ip" };
        self.alias(kind, &address.to_string())
    }

    /// A machine named in a URL or a connection error: one of the person's own (no dot, .local,
    /// .lan, ...) gets an alias; a public service's name is useful and stays.
    fn named_host(&mut self, caps: &Captures) -> String {
        let host = &caps[2];
        let low = host.to_ascii_lowercase();
        let own = !host.contains('.') || LOCAL_DOMAINS.iter().any(|d| low.ends_with(d));
        if !own || low == "localhost" || host.parse::<std::net::Ipv4Addr>().is_ok() || host.starts_with('<') {
            return caps[0].to_string();
        }
        format!("{}{}", &caps[1], self.alias("host", host))
    }

    /// The text with what must not leave replaced. `addresses: false` for what holds no address
    /// but version numbers with four parts, which look like one.
    pub fn clean(&mut self, text: &str, addresses: bool) -> String {
        let mut text = text.to_string();
        for secret in &self.secrets {
            if text.contains(secret.as_str()) {
                text = text.replace(secret.as_str(), "<secret>");
            }
        }
        // First: a URL's end is found by '<', which the next rules write into it
        text = URL_QUERY.replace_all(&text, "$1?<removed>").into_owned();
        text = URL_LOGIN.replace_all(&text, "$1<credentials>@").into_owned(); // before e-mail: user:pass@host looks like one
        text = AUTH_HEADER.replace_all(&text, "$1$2<secret>").into_owned();
        text = KEY_SHAPES.replace_all(&text, "<secret>").into_owned();
        text = TOKEN_SHAPE.replace_all(&text, "<secret>").into_owned();
        text = CAPTURE_KEYS.replace_all(&text, "\"$1\": \"<removed>\"").into_owned();
        text = SHARE_PATH.replace_all(&text, "/$1/<removed>").into_owned();
        text = EMAIL.replace_all(&text, "<email>").into_owned();
        for (folder, shown) in &self.folders {
            text = replace_between(&text, folder, &|c| is_word(c) || c == '.' || c == '/', &|c| is_word(c) || c == '.', |_| shown.to_string());
        }
        text = HOME_UNIX.replace_all(&text, "/home/<user>").into_owned(); // another machine's home, in a line a station sent
        text = HOME_WINDOWS.replace_all(&text, r"C:\Users\<user>").into_owned();
        text = URL_HOST.replace_all(&text.clone(), |c: &Captures| self.named_host(c)).into_owned();
        text = POOL_HOST.replace_all(&text.clone(), |c: &Captures| self.named_host(c)).into_owned();
        if addresses {
            text = replace_bounded(&text, &IPV4.clone(), |c| c.is_ascii_digit() || c == '.', |m| self.ip(m));
        }
        text = replace_bounded(&text, &MAC.clone(), |c| c.is_ascii_hexdigit() || c == ':', |m| {
            let m = m.to_ascii_lowercase();
            self.alias("mac", &m)
        });
        if let Some(hosts) = self.hosts.clone() {
            text = replace_bounded(&text, &hosts, is_word, |m| self.alias("host", m));
        }
        if let Some(people) = &self.people {
            let aliases = &self.person_alias;
            text = replace_bounded(&text, people, is_word, |m| aliases.get(&m.to_lowercase()).cloned().unwrap_or_else(|| "<person>".into()));
        }
        if let Some(user) = &self.os_user {
            text = replace_bounded(&text, user, is_word, |_| "<user>".into());
        }
        text
    }
}

/// Every string in a JSON value under a field that names a secret (`everything`: all of them).
fn json_secrets(value: &Value, field: &str, everything: bool, out: &mut Vec<String>) {
    let secret = everything || SECRET_FIELD.is_match(field);
    match value {
        Value::String(s) if secret && !s.trim().is_empty() => out.push(s.trim().to_string()),
        Value::Object(map) => map.iter().for_each(|(k, v)| json_secrets(v, k, secret, out)),
        Value::Array(items) => items.iter().for_each(|v| json_secrets(v, field, secret, out)),
        _ => {}
    }
}

fn open_ro(path: &Path) -> rusqlite::Result<Connection> {
    let c = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    c.busy_timeout(std::time::Duration::from_secs(1))?;
    Ok(c)
}

fn column(c: &Connection, sql: &str) -> Vec<String> {
    let Ok(mut stmt) = c.prepare(sql) else { return Vec::new() };
    stmt.query_map([], |r| r.get::<_, Option<String>>(0))
        .map(|rows| rows.flatten().flatten().collect())
        .unwrap_or_default()
}

/// The exact values that must never leave, read from where the server keeps them: the hashes
/// and tokens of `server.db`, the keys in its settings, and the environment's secrets.
pub fn secret_values(data_dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(c) = open_ro(&data_dir.join("server.db")) {
        for sql in [
            "SELECT password_hash FROM users",
            "SELECT token_hash FROM sessions",
            "SELECT token FROM share_links",
            "SELECT token_hash FROM station_tokens",
            "SELECT token_hash FROM api_tokens",
            "SELECT sync_key FROM station_captures",
        ] {
            out.extend(column(&c, sql));
        }
        for v in column(&c, "SELECT value_json FROM server_settings") {
            if let Ok(v) = serde_json::from_str::<Value>(&v) {
                json_secrets(&v, "", false, &mut out);
            }
        }
        for v in column(&c, "SELECT settings_json FROM stations") {
            if let Ok(v) = serde_json::from_str::<Value>(&v) {
                json_secrets(&v, "", false, &mut out);
            }
        }
    }
    for (name, value) in std::env::vars() {
        if SECRET_NAME.is_match(&name) && !value.trim().is_empty() {
            out.push(value.trim().to_string());
        }
    }
    out
}

/// (username, display name) of each person, oldest account first: `person-1` is the first.
fn people(data_dir: &Path) -> Vec<(String, String, String)> {
    let Ok(c) = open_ro(&data_dir.join("server.db")) else { return Vec::new() };
    let Ok(mut stmt) = c.prepare("SELECT id, username, display_name FROM users ORDER BY created_at, rowid") else { return Vec::new() };
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map(|rows| rows.flatten().collect()).unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------
// What goes in
// ---------------------------------------------------------------------------------------------

/// The newest `limit` bytes of a log, whole lines only: from the file, then from its older part
/// (`<name>.1`) when the file is shorter than that.
pub fn tail(path: &Path, limit: u64) -> String {
    let mut parts: Vec<Vec<u8>> = Vec::new();
    let mut left = limit;
    let older = PathBuf::from(format!("{}.1", path.display()));
    for candidate in [path.to_path_buf(), older] {
        if left == 0 {
            break;
        }
        let Ok(mut f) = std::fs::File::open(&candidate) else { continue };
        let Ok(size) = f.seek(SeekFrom::End(0)) else { continue };
        let start = size.saturating_sub(left);
        if f.seek(SeekFrom::Start(start)).is_err() {
            continue;
        }
        let mut data = Vec::new();
        if f.take(left).read_to_end(&mut data).is_err() {
            continue;
        }
        if start > 0 {
            // began inside a line
            let cut = data.iter().position(|&b| b == b'\n').map(|p| p + 1).unwrap_or(data.len());
            data.drain(..cut);
        }
        left = left.saturating_sub(data.len() as u64);
        parts.insert(0, data);
    }
    String::from_utf8_lossy(&parts.concat()).into_owned()
}

fn tail_size(path: &Path) -> u64 {
    let size = |p: &Path| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    (size(path) + size(Path::new(&format!("{}.1", path.display())))).min(LOG_TAIL_BYTES)
}

pub fn logs_present(data_dir: &Path) -> Vec<&'static str> {
    LOG_FILES.iter().copied().filter(|n| tail_size(&data_dir.join("logs").join(n)) > 0).collect()
}

fn read_first(path: &str) -> Option<String> {
    std::fs::read_to_string(path).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Which build, on what. Nothing here names the machine.
fn manifest(data_dir: &Path) -> Value {
    let os_name = read_first("/etc/os-release").and_then(|t| {
        t.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=").map(|v| v.trim_matches('"').to_string()))
    });
    let memory_gb = read_first("/proc/meminfo").and_then(|t| {
        t.lines()
            .find_map(|l| l.strip_prefix("MemTotal:"))
            .and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<f64>().ok())
            .map(|kb| (kb / 1024.0 / 1024.0 * 10.0).round() / 10.0)
    });
    let run_mode = if std::env::var_os("APPIMAGE").is_some() {
        "appimage"
    } else if Path::new("/.dockerenv").exists() {
        "docker"
    } else {
        "native"
    };
    json!({
        "created": chrono::Local::now().format("%Y-%m-%d %H:%M:%S %z").to_string(),
        "program": "card-server",
        "version": env!("CARGO_PKG_VERSION"),
        "build": card_log::BUILD,
        "profile": if cfg!(debug_assertions) { "debug" } else { "release" },
        "run_mode": run_mode,
        "os": {
            "system": std::env::consts::OS,
            "machine": std::env::consts::ARCH,
            "name": os_name,
            "kernel": read_first("/proc/sys/kernel/osrelease"),
        },
        "cpus": std::thread::available_parallelism().map(|n| n.get()).ok(),
        "memory_gb": memory_gb,
        "ocr_provider": std::env::var("OCR_PROVIDER").ok(),
        "data_folder_present": data_dir.is_dir(),
    })
}

/// The server's choices by name, each key only as "set or not", and how many of each secret
/// thing there are.
fn settings_summary(data_dir: &Path) -> Value {
    let c = open_ro(&data_dir.join("server.db"));
    let Ok(c) = c else { return json!({"could_not_be_read": "server.db"}) };
    let setting = |key: &str| -> Option<Value> {
        c.query_row("SELECT value_json FROM server_settings WHERE key = ?1", [key], |r| r.get::<_, String>(0))
            .ok()
            .and_then(|v| serde_json::from_str(&v).ok())
    };
    let mut settings = Map::new();
    if let Some(Value::Object(v)) = setting("vision_ai") {
        let mut shown: Map<String, Value> = VISION_FIELDS.iter().filter_map(|f| v.get(*f).map(|x| (f.to_string(), x.clone()))).collect();
        let set = |f: &str| v.get(f).and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty());
        shown.insert("api_key_set".into(), json!(set("api_key")));
        shown.insert("base_url_set".into(), json!(set("base_url")));
        settings.insert("search_with_ai".into(), Value::Object(shown));
    }
    for name in SETTINGS_SHOWN {
        if let Some(v) = setting(name) {
            settings.insert(name.to_string(), v);
        }
    }
    let count = |sql: &str| c.query_row(sql, [], |r| r.get::<_, i64>(0)).ok();
    // Only the variables this server reads, and only whether each is set (rule 1: by name; a
    // list of every key-like variable would say what else runs on the machine)
    let environment: Map<String, Value> = ENVIRONMENT_SHOWN
        .iter()
        .map(|n| (n.to_string(), json!(std::env::var_os(n).is_some_and(|v| !v.is_empty()))))
        .collect();
    json!({
        "settings": settings,
        "environment_set": environment,
        "counts": {
            "people": count("SELECT COUNT(*) FROM users"),
            "admins": count("SELECT COUNT(*) FROM users WHERE role = 'admin'"),
            "people_disabled": count("SELECT COUNT(*) FROM users WHERE disabled = 1"),
            "sessions": count("SELECT COUNT(*) FROM sessions"),
            "share_links": count("SELECT COUNT(*) FROM share_links WHERE revoked_at IS NULL"),
            "station_tokens": count("SELECT COUNT(*) FROM station_tokens WHERE revoked_at IS NULL"),
            "api_tokens": count("SELECT COUNT(*) FROM api_tokens WHERE revoked_at IS NULL"),
            "pending_captures": count("SELECT COUNT(*) FROM pending_captures"),
        },
    })
}

/// The cameras: fields and settings by name; whose they are as a person alias.
fn stations_summary(data_dir: &Path, alias_of: &HashMap<String, String>) -> Value {
    let Ok(c) = open_ro(&data_dir.join("server.db")) else { return json!({}) };
    let Ok(mut stmt) = c.prepare("SELECT id, name, owner_user_id, active_user_id, settings_json, created_at, last_seen FROM stations ORDER BY id") else {
        return json!({});
    };
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, i64>(6)?,
            ))
        })
        .map(|rows| rows.flatten().collect::<Vec<_>>())
        .unwrap_or_default();
    let who = |id: &Option<String>| id.as_ref().map(|i| alias_of.get(i).cloned().unwrap_or_else(|| "<person>".into()));
    let mut out = Map::new();
    for (id, name, owner, active, settings_json, created, last_seen) in rows {
        let values: Map<String, Value> = serde_json::from_str(&settings_json).unwrap_or_default();
        let mut settings: Map<String, Value> = STATION_SETTINGS.iter().filter_map(|f| values.get(*f).map(|v| (f.to_string(), v.clone()))).collect();
        if let Some(Value::Object(d)) = values.get("dropper") {
            settings.insert("dropper".into(), Value::Object(DROPPER_FIELDS.iter().filter_map(|f| d.get(*f).map(|v| (f.to_string(), v.clone()))).collect()));
        }
        let captures = c.query_row("SELECT COUNT(*) FROM station_captures WHERE station_id = ?1", [&id], |r| r.get::<_, i64>(0)).ok();
        out.insert(
            id,
            json!({
                "name": name,
                "kind": if owner.is_some() { "personal" } else { "shared" },
                "owner": who(&owner),
                "in_use_by": who(&active),
                "created": created,
                "last_seen": last_seen,
                "captures": captures,
                "settings": settings,
            }),
        );
    }
    Value::Object(out)
}

/// Size and row counts of one database, read-only; a database in use or damaged says so.
fn database_summary(path: &Path) -> Option<Value> {
    let bytes = std::fs::metadata(path).ok().filter(|m| m.is_file())?.len();
    let mut entry = json!({ "bytes": bytes });
    let counted = (|| -> rusqlite::Result<Map<String, Value>> {
        let c = open_ro(path)?;
        let tables: Vec<String> = {
            let mut s = c.prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name")?;
            let rows = s.query_map([], |r| r.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let mut rows = Map::new();
        for t in tables {
            // (names come from the file itself: quoted as identifiers)
            let n: i64 = c.query_row(&format!("SELECT COUNT(*) FROM \"{}\"", t.replace('"', "\"\"")), [], |r| r.get(0))?;
            rows.insert(t, json!(n));
        }
        Ok(rows)
    })();
    match counted {
        Ok(rows) => entry["rows"] = Value::Object(rows),
        Err(e) => entry["error"] = json!(e.to_string()),
    }
    Some(entry)
}

fn files_in(dir: &Path) -> u64 {
    std::fs::read_dir(dir).map(|d| d.flatten().filter(|e| e.path().is_file()).count() as u64).unwrap_or(0)
}

fn databases_summary(data_dir: &Path, people: &[(String, String, String)]) -> Value {
    let mut server = Map::new();
    for name in SERVER_DATABASES {
        if let Some(v) = database_summary(&data_dir.join(name)) {
            server.insert(name.to_string(), v);
        }
    }
    let mut workspaces = Map::new();
    for (i, (id, _, _)) in people.iter().enumerate() {
        let dir = data_dir.join("users").join(id);
        let mut entry = Map::new();
        for name in USER_DATABASES {
            if let Some(v) = database_summary(&dir.join(name)) {
                entry.insert(name.to_string(), v);
            }
        }
        entry.insert("photos".into(), json!(files_in(&dir.join("captures"))));
        entry.insert("review_photos".into(), json!(files_in(&dir.join("review"))));
        workspaces.insert(format!("person-{}", i + 1), Value::Object(entry));
    }
    json!({ "server": server, "workspaces": workspaces })
}

/// One part of the file as JSON text.
fn section(v: Value) -> String {
    serde_json::to_string_pretty(&v).unwrap_or_default() + "\n"
}

/// What the file would hold, for the page to show before it is made (nothing read but sizes).
pub fn preview(data_dir: &Path) -> Vec<Value> {
    let mut out: Vec<Value> = ["README.txt", "manifest.json", "server.json", "settings.json", "stations.json", "databases.json"]
        .iter()
        .map(|n| json!({ "name": n, "bytes": null }))
        .collect();
    for n in logs_present(data_dir) {
        out.push(json!({ "name": format!("logs/{n}"), "bytes": tail_size(&data_dir.join("logs").join(n)) }));
    }
    out
}

/// Every file of the bundle as (name in the zip, cleaned text), and the secrets it was cleaned
/// of. Only the README is not cleaned: it is this file's own text.
/// `server`: the running server's health (catalog, picture index, prices), as `server.json`.
pub fn collect(data_dir: &Path, server: &Value) -> (Vec<(String, String)>, Vec<String>) {
    let people = people(data_dir);
    let pairs: Vec<(String, String)> = people.iter().map(|(_, u, d)| (u.clone(), d.clone())).collect();
    let alias_of: HashMap<String, String> = people.iter().enumerate().map(|(i, (id, _, _))| (id.clone(), format!("person-{}", i + 1))).collect();
    let mut secrets = secret_values(data_dir);
    // A person's id is no secret but ties a log line to them: aliased like their name
    let mut scrub = Scrubber::new(secrets.clone(), data_dir, &pairs);
    let mut entries = vec![("README.txt".to_string(), README.to_string())];
    // (the manifest is built from named fields and holds no address, but a version may have four parts)
    entries.push(("manifest.json".into(), scrub.clean(&section(manifest(data_dir)), false)));
    entries.push(("server.json".into(), scrub.clean(&section(server.clone()), false)));
    entries.push(("settings.json".into(), scrub.clean(&section(settings_summary(data_dir)), true)));
    entries.push(("stations.json".into(), scrub.clean(&section(stations_summary(data_dir, &alias_of)), true)));
    entries.push(("databases.json".into(), scrub.clean(&section(databases_summary(data_dir, &people)), true)));
    for n in logs_present(data_dir) {
        let mut text = tail(&data_dir.join("logs").join(n), LOG_TAIL_BYTES);
        for (id, alias) in &alias_of {
            text = text.replace(id.as_str(), alias);
        }
        entries.push((format!("logs/{n}"), scrub.clean(&text, true)));
    }
    secrets.retain(|s| s.chars().count() >= MIN_SECRET_LENGTH);
    (entries, secrets)
}

#[derive(Debug)]
pub struct SupportError(pub String);

impl std::fmt::Display for SupportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// The zip, written and then read back and searched for every secret: if one is found, no file.
pub fn write_bundle(entries: &[(String, String)], secrets: &[String]) -> Result<Vec<u8>, SupportError> {
    let fail = |e: &dyn std::fmt::Display| SupportError(format!("The support file could not be made: {e}"));
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, text) in entries {
        zip.start_file(name.as_str(), options).map_err(|e| fail(&e))?;
        zip.write_all(text.as_bytes()).map_err(|e| fail(&e))?;
    }
    let bytes = zip.finish().map_err(|e| fail(&e))?.into_inner();
    let mut archive = zip::ZipArchive::new(Cursor::new(&bytes)).map_err(|e| fail(&e))?;
    for i in 0..archive.len() {
        let mut text = String::new();
        let mut file = archive.by_index(i).map_err(|e| fail(&e))?;
        let mut raw = Vec::new();
        file.read_to_end(&mut raw).map_err(|e| fail(&e))?;
        text.push_str(&String::from_utf8_lossy(&raw));
        if secrets.iter().any(|s| text.contains(s.as_str())) {
            return Err(SupportError("The support file was not made: a secret could not be removed from it".into()));
        }
    }
    Ok(bytes)
}

pub fn bundle_name() -> String {
    format!("card-scanner-support-{}.zip", chrono::Local::now().format("%Y-%m-%d_%H-%M-%S"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scrub() -> Scrubber {
        Scrubber::new(
            vec!["sk-live-secret-value-123".into(), "abc".into()],
            Path::new("/srv/cards/data"),
            &[("bobthebuilder".into(), "Bob Builder".into()), ("al".into(), "Alice Wonder".into())],
        )
    }

    #[test]
    fn secrets_by_value_and_by_shape() {
        let mut s = scrub();
        let out = s.clean("key sk-live-secret-value-123 and AIzaSyA1234567890abcdefghijk and sk-abcdefghijklmnopqrstu", true);
        assert_eq!(out, "key <secret> and <secret> and <secret>");
        // A token of this server (64 hex digits) goes; an id (32) stays
        let token = "0123456789abcdef".repeat(4);
        let id = "0123456789abcdef".repeat(2);
        assert_eq!(s.clean(&format!("session {token} for {id}, api csapi_{token}"), true), format!("session <secret> for {id}, api <secret>"));
        // A value too short to be a secret is never one
        assert_eq!(s.clean("abc abcdef", true), "abc abcdef");
    }

    #[test]
    fn card_names_survive_a_header_does_not() {
        let mut s = scrub();
        for line in ["Standard Bearer", "Lightning Bolt (sta #42)", "Key to the City", "Token of Aid"] {
            assert_eq!(s.clean(line, true), line);
        }
        let out = s.clean("Authorization: Bearer abc123def456 for Standard Bearer; x-station-token=tok987654321", true);
        assert!(!out.contains("abc123def456") && !out.contains("tok987654321"), "{out}");
        assert!(out.contains("Standard Bearer"));
    }

    #[test]
    fn urls_addresses_and_machines() {
        let mut s = scrub();
        let out = s.clean("http://user:pw@ollama.example:11434/api/chat?key=AAAAsecret", true);
        assert_eq!(out, "http://<credentials>@ollama.example:11434/api/chat?<removed>");
        assert_eq!(s.clean("from 192.168.51.23 to 10.0.0.2, again 192.168.51.23, public 8.8.8.8", true), "from private-ip-1 to private-ip-2, again private-ip-1, public ip-1");
        assert_eq!(s.clean("127.0.0.1 0.0.0.0 999.1.2.3 v1.2.3 driver 615.78.08 1.2.3.4.5", true), "127.0.0.1 0.0.0.0 999.1.2.3 v1.2.3 driver 615.78.08 1.2.3.4.5");
        assert_eq!(s.clean("ort 1.22.0.4", false), "ort 1.22.0.4");
        assert_eq!(s.clean("aa:bb:cc:dd:ee:ff mail me@example.com", true), "mac-1 mail <email>");
        assert_eq!(
            s.clean("http://scanner:11434/api and host='nas.lan' and https://api.scryfall.com/x and http://localhost:5000/", true),
            "http://host-1:11434/api and host='host-2' and https://api.scryfall.com/x and http://localhost:5000/"
        );
    }

    #[test]
    fn folders_people_and_station_keys() {
        let mut s = scrub();
        assert_eq!(s.clean("/srv/cards/data/logs/app.log and /srv/cards/database", true), "<data folder>/logs/app.log and /srv/cards/database");
        assert_eq!(s.clean("File \"/home/otherperson/app/x.rs\"", true), "File \"/home/<user>/app/x.rs\"");
        assert_eq!(s.clean(r"C:\Users\otherperson\x", true), r"C:\Users\<user>\x");
        // People: usernames and display names, whole words, any case; a name under 3 letters stays
        assert_eq!(s.clean("login bobthebuilder ok; Bob Builder's deck; alice wonder; al; bobthebuilders", true), "login person-1 ok; person-1's deck; person-2; al; bobthebuilders");
        assert_eq!(s.clean(r#"{"sync_key": "abcd1234", "capture_key":"zz", "name": "Forest"}"#, true), r#"{"sync_key": "<removed>", "capture_key": "<removed>", "name": "Forest"}"#);
        assert_eq!(s.clean("GET /share/AbCdEf123456789xyz and /api/share/AbCdEf123456789xyz/collection", true), "GET /share/<removed> and /api/share/<removed>/collection");
    }

    #[test]
    fn a_secret_that_survives_means_no_file() {
        let entries = vec![("a.txt".to_string(), "the key is hunter2hunter2".to_string())];
        assert!(write_bundle(&entries, &["hunter2hunter2".into()]).is_err());
        assert!(write_bundle(&entries, &["something-else".into()]).is_ok());
    }

    #[test]
    fn the_newest_part_in_whole_lines_also_from_the_older_file() {
        let d = std::env::temp_dir().join(format!("support-tail-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("app.log.1"), "older line\n").unwrap();
        std::fs::write(d.join("app.log"), "newer line\n").unwrap();
        assert_eq!(tail(&d.join("app.log"), 1000), "older line\nnewer line\n");
        std::fs::write(d.join("app.log"), "first line is long\nlast line\n").unwrap();
        assert_eq!(tail(&d.join("app.log"), 12), "last line\n");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
