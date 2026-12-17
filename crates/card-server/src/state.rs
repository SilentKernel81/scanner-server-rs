use crate::cards_db::CardsDb;
use crate::db::{DbError, ServerDb};
use crate::identify::InProcessOcr;
use crate::reading::ReadingEngine;
use crate::scryfall::CatalogUpdater;
use crate::station_hub::{EventHub, StationHub};
use crate::user_store::UserStore;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

#[derive(Clone)]
pub struct AppState {
    pub data_dir: PathBuf,
    pub db: Arc<ServerDb>,
    pub cards_db: CardsDb,
    pub throttle: Arc<AuthThrottle>,
    pub station_hub: Arc<StationHub>,
    pub event_hub: Arc<EventHub>,
    pub ocr: Arc<InProcessOcr>,
    pub reading: Arc<ReadingEngine>,
    pub pending_notify: Arc<Notify>,
    pub catalog_updater: CatalogUpdater,
}

impl AppState {
    pub fn open(data_dir: &Path) -> Result<Self, DbError> {
        let _ = std::fs::create_dir_all(data_dir);
        let db = ServerDb::open(&data_dir.join("server.db"))?;
        let cards_db = CardsDb::new(data_dir.join("cards_database.db"));
        let ocr_pref = std::env::var("OCR_PROVIDER").unwrap_or_else(|_| "auto".to_string());
        let reading = Arc::new(ReadingEngine::load(data_dir, &cards_db));
        Ok(Self {
            data_dir: data_dir.to_path_buf(),
            db: Arc::new(db),
            cards_db,
            throttle: Arc::new(AuthThrottle::default()),
            station_hub: Arc::new(StationHub::default()),
            event_hub: Arc::new(EventHub::default()),
            ocr: Arc::new(InProcessOcr::new(ocr_pref)),
            reading,
            pending_notify: Arc::new(Notify::new()),
            catalog_updater: CatalogUpdater::default(),
        })
    }

    pub fn user_store(&self, user_id: &str) -> Result<UserStore, String> {
        UserStore::for_user(&self.data_dir, user_id)
    }
}

#[derive(Default)]
struct FailEntry {
    failures: u32,
    blocked_until: Option<Instant>,
}

/// Exponential backoff on failed logins (1s, 2s, 4s, ..., 30s) keyed by normalized username.
#[derive(Default)]
pub struct AuthThrottle {
    entries: Mutex<HashMap<String, FailEntry>>,
}

impl AuthThrottle {
    pub fn check_blocked(&self, key: &str) -> Option<u64> {
        let map = self.entries.lock().unwrap();
        let entry = map.get(&key.to_ascii_lowercase())?;
        let until = entry.blocked_until?;
        let now = Instant::now();
        if until > now {
            Some((until - now).as_secs().max(1))
        } else {
            None
        }
    }

    pub fn record_failure(&self, key: &str) {
        let mut map = self.entries.lock().unwrap();
        let e = map.entry(key.to_ascii_lowercase()).or_default();
        e.failures = e.failures.saturating_add(1);
        let wait = (1u64 << (e.failures - 1).min(5)).min(30);
        e.blocked_until = Some(Instant::now() + Duration::from_secs(wait));
    }

    pub fn clear(&self, key: &str) {
        self.entries.lock().unwrap().remove(&key.to_ascii_lowercase());
    }
}
