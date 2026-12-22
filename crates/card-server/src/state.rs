use crate::cards_db::CardsDb;
use crate::db::{DbError, ServerDb};
use crate::identify::InProcessOcr;
use crate::prices::{ShopPriceUpdater, ShopPricesDb};
use crate::reading::{IndexUpdater, ReadingEngine};
use crate::scryfall::CatalogUpdater;
use crate::station_hub::{EventHub, StationHub};
use crate::user_store::UserStore;
use card_cv::corner_net::CornerNet;
use card_cv::detector::ObjectDetector;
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
    pub card_detector: Arc<ObjectDetector>,
    pub pending_notify: Arc<Notify>,
    pub catalog_updater: CatalogUpdater,
    pub index_updater: IndexUpdater,
    pub shop_prices: ShopPricesDb,
    pub price_updater: ShopPriceUpdater,
    pub duplicate_guard: Arc<DuplicateGuard>,
    /// Writers hold it shared; a backup snapshot or a restore holds it alone (see `maintenance`).
    pub maintenance: Arc<tokio::sync::RwLock<()>>,
    /// EDHREC / Archidekt / Moxfield, through the web cache (tests point it at a stand-in)
    pub recommend: Arc<crate::recommendations::Recommendations>,
    /// "What can I build?" runs, per user and kind
    pub deck_ideas: Arc<crate::deck_ideas::Runs>,
    /// The desktop program (`--app`), once it runs; unset on a server (its routes answer 404)
    pub program: Arc<std::sync::OnceLock<crate::program::Program>>,
}

impl AppState {
    pub fn open(data_dir: &Path) -> Result<Self, DbError> {
        let _ = std::fs::create_dir_all(data_dir);
        let db = ServerDb::open(&data_dir.join("server.db"))?;
        let cards_db = CardsDb::new(data_dir.join("cards_database.db"));
        let shop_prices = ShopPricesDb::new(data_dir.join("shop_prices.db"));
        let ocr_pref = std::env::var("OCR_PROVIDER").unwrap_or_else(|_| "auto".to_string());
        let reading = Arc::new(ReadingEngine::load(data_dir, &cards_db));
        let card_detector = Arc::new(ObjectDetector::new(false, CornerNet::load("auto", data_dir)));
        Ok(Self {
            data_dir: data_dir.to_path_buf(),
            db: Arc::new(db),
            cards_db,
            throttle: Arc::new(AuthThrottle::default()),
            station_hub: Arc::new(StationHub::default()),
            event_hub: Arc::new(EventHub::default()),
            ocr: Arc::new(InProcessOcr::new(ocr_pref)),
            reading,
            card_detector,
            pending_notify: Arc::new(Notify::new()),
            catalog_updater: CatalogUpdater::default(),
            index_updater: IndexUpdater::default(),
            shop_prices,
            price_updater: ShopPriceUpdater::default(),
            duplicate_guard: Arc::new(DuplicateGuard::default()),
            maintenance: Arc::new(tokio::sync::RwLock::new(())),
            recommend: Arc::new(crate::recommendations::Recommendations::new(data_dir)),
            deck_ideas: Arc::default(),
            program: Arc::default(),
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

#[derive(Clone)]
struct LastScan {
    card_id: String,
    finish: String,
    /// When the station took the picture (epoch ms, the station's clock)
    at_ms: i64,
}

/// Double-scan detector: the same printing and finish taken twice by one station faster than a
/// card can be dropped is one card photographed twice. It measures between the times the
/// station took the pictures, not when they were read (reading takes its own, varying time, and
/// captures can wait in the queue), and only within a station (each has its own clock, and two
/// stations scanning at once are two cards).
#[derive(Default)]
pub struct DuplicateGuard {
    last_by_station: Mutex<HashMap<(String, String), LastScan>>,
}

impl DuplicateGuard {
    /// `Some(elapsed_ms)` when this station's previous capture for `user_id` was the same
    /// `(card_id, finish)`, taken less than `window_ms` before or after `at_ms`. Records this
    /// capture either way. `window_ms` 0 = off.
    pub fn check_and_record(
        &self,
        user_id: &str,
        station_id: &str,
        card_id: &str,
        finish: &str,
        at_ms: i64,
        window_ms: u64,
    ) -> Option<i64> {
        let key = (user_id.to_string(), station_id.to_string());
        let mut map = self.last_by_station.lock().unwrap();
        let dup = if window_ms > 0 {
            map.get(&key).and_then(|prev| {
                let dt = (at_ms - prev.at_ms).abs();
                (prev.card_id == card_id && prev.finish == finish && dt < window_ms as i64)
                    .then_some(dt)
            })
        } else {
            None
        };
        map.insert(
            key,
            LastScan {
                card_id: card_id.to_string(),
                finish: finish.to_string(),
                at_ms,
            },
        );
        dup
    }
}
