//! Debug trace (legacy `_record_debug_frame`, `_start_debug_dump`, `_save_debug_frame`): while it is
//! on, the last frames are kept in memory (640 px wide, as the outline detector sees them), and
//! when something looks wrong they are saved with the frames that follow, to look at later:
//! - `waiting`: scanning, a card is expected, and none has become ready for 2 s;
//! - `card_gone_soon_after_capture`: the card vanished within 2 s of being captured (a card seen
//!   twice is often this).
//!
//! Saved in `data/debug_frames/<time to the ms>_<reason>/` as `<epoch>.<ms>_s<stable frames>.jpg` plus an
//! `info.json`; the newest 30 of each reason are kept, and the whole folder stays under 500 MB.

use card_cv::img::{resize_area_rgb, ImgRgb};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub const KEEP_FRAMES: usize = 30;
pub const FRAMES_AFTER: usize = 20;
pub const KEEP_PER_REASON: usize = 30;
pub const MAX_TOTAL_BYTES: u64 = 500 * 1024 * 1024;
const WIDTH: usize = 640;

struct Kept {
    at: f64,
    small: ImgRgb,
    stable: usize,
}

pub struct DebugTrace {
    root: PathBuf,
    frames: VecDeque<Kept>,
    dump: Option<(PathBuf, usize)>,
    waiting_since: Option<Instant>,
    wait_dumped: bool,
    max_total: u64,
}

fn epoch() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

fn dir_size(dir: &Path) -> u64 {
    fs::read_dir(dir)
        .map(|d| {
            d.flatten()
                .map(|e| {
                    let p = e.path();
                    if p.is_dir() { dir_size(&p) } else { e.metadata().map(|m| m.len()).unwrap_or(0) }
                })
                .sum()
        })
        .unwrap_or(0)
}

impl DebugTrace {
    pub fn new(data_dir: &Path) -> Self {
        Self::with_cap(data_dir, MAX_TOTAL_BYTES)
    }

    pub fn with_cap(data_dir: &Path, max_total: u64) -> Self {
        Self {
            root: data_dir.join("debug_frames"),
            frames: VecDeque::with_capacity(KEEP_FRAMES),
            dump: None,
            waiting_since: None,
            wait_dumped: false,
            max_total,
        }
    }

    #[cfg(test)]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The trace switched off: nothing kept in memory.
    pub fn clear(&mut self) {
        self.frames.clear();
        self.dump = None;
        self.waiting_since = None;
    }

    /// Keep a processed frame; continue a dump under way.
    pub fn record(&mut self, frame: &ImgRgb, stable: usize) {
        let small = if frame.w > WIDTH {
            let h = (frame.h * WIDTH / frame.w).max(1);
            resize_area_rgb(frame, WIDTH, h)
        } else {
            frame.clone()
        };
        if self.frames.len() == KEEP_FRAMES {
            self.frames.pop_front();
        }
        self.frames.push_back(Kept { at: epoch(), small, stable });
        if let Some((folder, remaining)) = self.dump.take() {
            if let Some(k) = self.frames.back() {
                save(&folder, k);
            }
            if remaining > 1 {
                self.dump = Some((folder, remaining - 1));
            }
        }
    }

    /// Scanning waits for a card to become ready: after 2 s, once per wait, a `waiting` dump.
    pub fn waiting(&mut self, waiting: bool, info: Value) -> Option<PathBuf> {
        if !waiting {
            self.waiting_since = None;
            return None;
        }
        let now = Instant::now();
        let since = *self.waiting_since.get_or_insert_with(|| {
            self.wait_dumped = false;
            now
        });
        if !self.wait_dumped && now.duration_since(since).as_secs_f64() >= 2.0 {
            self.wait_dumped = true;
            return self.start_dump("waiting", info);
        }
        None
    }

    /// Save the frames kept and the next `FRAMES_AFTER`; one dump at a time.
    pub fn start_dump(&mut self, reason: &str, info: Value) -> Option<PathBuf> {
        if self.dump.is_some() {
            return None;
        }
        // To the millisecond: the names sort as the dumps were made (the oldest go first)
        let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S_%3f").to_string();
        let mut folder = self.root.join(format!("{stamp}_{reason}"));
        while folder.exists() {
            std::thread::sleep(std::time::Duration::from_millis(1));
            let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S_%3f").to_string();
            folder = self.root.join(format!("{stamp}_{reason}"));
        }
        if let Err(e) = fs::create_dir_all(&folder) {
            tracing::warn!("Could not save debug frames: {e}");
            return None;
        }
        let meta = json!({ "reason": reason, "saved": stamp, "info": info });
        let _ = fs::write(folder.join("info.json"), serde_json::to_string_pretty(&meta).unwrap_or_default());
        for k in &self.frames {
            save(&folder, k);
        }
        self.dump = Some((folder.clone(), FRAMES_AFTER));
        self.prune(reason, &folder);
        tracing::info!("Debug frames saved to {}", folder.display());
        Some(folder)
    }

    /// The newest `KEEP_PER_REASON` of this reason, and the whole under the size cap (oldest
    /// first; never the dump just started).
    fn prune(&self, reason: &str, current: &Path) {
        let Ok(entries) = fs::read_dir(&self.root) else { return };
        let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        dirs.sort();
        let suffix = format!("_{reason}");
        let same: Vec<&PathBuf> = dirs
            .iter()
            .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(&suffix)))
            .collect();
        if same.len() > KEEP_PER_REASON {
            for old in &same[..same.len() - KEEP_PER_REASON] {
                let _ = fs::remove_dir_all(old);
            }
        }
        let mut dirs: Vec<PathBuf> = dirs.into_iter().filter(|p| p.is_dir()).collect();
        let mut total: u64 = dirs.iter().map(|d| dir_size(d)).sum();
        while total > self.max_total && !dirs.is_empty() {
            let old = dirs.remove(0);
            if old == current {
                continue;
            }
            total = total.saturating_sub(dir_size(&old));
            let _ = fs::remove_dir_all(&old);
        }
    }
}

fn save(folder: &Path, k: &Kept) {
    if let Some(jpg) = crate::camera::encode_jpeg(&k.small, 90) {
        let _ = fs::write(folder.join(format!("{:.3}_s{}.jpg", k.at, k.stable)), jpg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(v: u8) -> ImgRgb {
        ImgRgb::from_raw(800, 450, vec![v; 800 * 450 * 3])
    }

    fn jpgs(dir: &Path) -> usize {
        fs::read_dir(dir).unwrap().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "jpg")).count()
    }

    #[test]
    fn a_dump_holds_the_frames_before_and_after() {
        let dir = std::env::temp_dir().join(format!("dbg-{}", uuid::Uuid::new_v4().simple()));
        let mut t = DebugTrace::new(&dir);
        for i in 0..40 {
            t.record(&frame(i), i as usize);
        }
        let folder = t.start_dump("card_gone_soon_after_capture", json!({"x": 1})).unwrap();
        assert_eq!(jpgs(&folder), KEEP_FRAMES);
        assert!(t.start_dump("waiting", json!({})).is_none(), "one at a time");
        for i in 0..(FRAMES_AFTER + 5) {
            std::thread::sleep(std::time::Duration::from_millis(2));
            t.record(&frame(i as u8), 0);
        }
        assert_eq!(jpgs(&folder), KEEP_FRAMES + FRAMES_AFTER);
        let img = image::open(fs::read_dir(&folder).unwrap().flatten().find(|e| e.path().extension().is_some_and(|x| x == "jpg")).unwrap().path()).unwrap();
        assert_eq!(img.width(), 640, "as the detector sees them");
        assert!(folder.join("info.json").is_file());
        let _ = fs::remove_dir_all(&dir);
    }

    /// A 640x360 frame of noise (JPEGs of ~100 KB: the size cap is reached quickly).
    fn noisy(seed: u32) -> ImgRgb {
        let data = (0..640 * 360 * 3u32).map(|i| (i.wrapping_mul(2_654_435_761).wrapping_add(seed * 97) >> 11) as u8).collect();
        ImgRgb::from_raw(640, 360, data)
    }

    #[test]
    fn waiting_dumps_once_after_2_seconds_and_old_dumps_go() {
        let dir = std::env::temp_dir().join(format!("dbg-{}", uuid::Uuid::new_v4().simple()));
        let cap = 24 * 1024 * 1024;
        let mut t = DebugTrace::with_cap(&dir, cap);
        t.record(&noisy(1), 0);
        assert!(t.waiting(true, json!({})).is_none());
        t.waiting_since = Some(Instant::now() - std::time::Duration::from_secs(3));
        assert!(t.waiting(true, json!({})).is_some());
        t.dump = None;
        assert!(t.waiting(true, json!({})).is_none(), "once per wait");
        t.waiting(false, json!({}));
        // The size cap: dumps of 30 noisy frames (~9 MB each); only what fits stays, oldest go first
        let mut made = Vec::new();
        for i in 0..4 {
            for f in 0..KEEP_FRAMES {
                t.record(&noisy(i * 100 + f as u32), f);
            }
            t.dump = None;
            made.push(t.start_dump("card_gone_soon_after_capture", json!({})).unwrap());
        }
        t.dump = None;
        let size = dir_size(t.root());
        assert!(size <= cap, "{size}");
        assert!(size > cap / 3, "more than the newest kept: {size}");
        assert!(made.last().unwrap().is_dir(), "the newest stays");
        assert!(!made[0].is_dir(), "the oldest went");
        let _ = fs::remove_dir_all(&dir);
    }
}
