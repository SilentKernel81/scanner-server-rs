//! Complete MTG card reading & identification engine.
//! Faithful Rust port of `src/card_scanner/core/printing_check.py` + `reading/decide.py`
//! + `reading/record.py` + `card_back.py` + `foil_marker.py` + `set_symbol.py`.

use crate::cards_db::{is_back_face_read, name_only_partly_read, names_match, search_key, CardInfo, CardsDb};
use crate::identify::{
    is_set_code_ocr_neighbor, parse_magic_with_sets, parse_strip_lines_with_sets,
    parse_title_strip, InProcessOcr, ParsedCardText, StripRead,
};
use crate::reading::card_back;
use crate::reading::decide::{
    accept_printing, confirm_by_ocr, decide_finish, decide_premodern_tie, decide_printing,
    plain_number, premodern_printed_number, premodern_tie_pool, AcceptFacts, FinishDecision,
    OcrConfirmFacts, PictureCandidate, PremodernTiebreakFacts, StripEvidence, AGREE_BELOW,
    FINISH_SURE, IMAGE_LEAD, IMAGE_MIN_SIMILARITY, LEAD_WAIVES_NAME, STRONG_MIN_SIMILARITY,
    TIE_MIN_SIMILARITY, TIE_WINDOW,
};
use crate::reading::foil_marker::{
    find_foil_model, fixed_crop, set_line_crop, strip_of, title_strip_of, FoilMarker, STRIP,
};
use crate::reading::ft_index::{find_ft_model, FtEmbedder, FtIndex};
use crate::reading::image_index::{rotate_180, ImageIndex, ImageMatch, OrientationSearch};
use crate::reading::set_symbol::{
    bottom_strip_of, classify_border, core_set_symbol_crop, has_list_planeswalker_symbol,
    parse_copyright_year, parse_core_set_code, parse_premodern_bottom_number, ShieldIndex,
};
use card_cv::img::ImgRgb;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub const DISAGREE_FROM: f64 = 0.06;
pub const ORIENTATION_MIN_SIMILARITY: f64 = 0.30;
pub const ORIENTATION_MIN_MARGIN: f64 = 0.20;
pub const MARKER_FROM: &str = "2023-06-23";
pub const MARKER_FRAME: &str = "2015";
pub const TIE_MAX_CANDIDATES: usize = 25;
const LOG_LIMIT_BYTES: u64 = 10 * 1024 * 1024;
// Calibrated cosine thresholds for the fine-tuned MobileNetV3 (ft_net.onnx) second-opinion fallback
const FT_STRONG_MIN_SIM: f64 = 0.62;
const FT_IMAGE_MIN_SIM: f64 = 0.70;
const FT_AGREE_BELOW: f64 = 0.06;
const FT_IMAGE_LEAD: f64 = 0.06;
const FT_LEAD_WAIVES_NAME: f64 = 0.14;

#[derive(Debug, Clone, Serialize)]
pub struct ReadingHealth {
    pub image_index_count: usize,
    pub image_index_backs: usize,
    pub missing_from_index: usize,
    pub index_covers_catalog: bool,
    pub shield_index_count: usize,
    pub foil_net_available: bool,
    pub ft_index_count: usize,
    pub ft_net_available: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct ReadingTelemetry {
    pub total_reads: usize,
    pub matched_count: usize,
    pub review_count: usize,
    pub card_back_count: usize,
    pub by_reader: HashMap<String, usize>,
    pub median_ms: u64,
    pub p95_ms: u64,
    pub last_read: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct ReadingReportSteps {
    pub picture_p50: u64,
    pub strip_p50: u64,
    pub ft_p50: Option<u64>,
    pub ft_count: usize,
    pub ocr_p50: Option<u64>,
    pub ocr_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReadingReportItem {
    pub ts: u64,
    pub kind: String,
    pub reader: String,
    pub name: String,
    pub set: String,
    pub number: String,
    pub finish: String,
    pub finish_source: String,
    pub similarity: Option<f64>,
    pub elapsed_ms: u64,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct ReadingReport {
    pub total_reads: usize,
    pub matched_count: usize,
    pub review_count: usize,
    pub card_back_count: usize,
    pub match_rate_pct: f64,
    pub by_reader: HashMap<String, usize>,
    pub by_finish: HashMap<String, usize>,
    pub by_finish_source: HashMap<String, usize>,
    pub by_refused: HashMap<String, usize>,
    pub median_ms: u64,
    pub p95_ms: u64,
    pub max_ms: u64,
    pub avg_ms: f64,
    pub steps: ReadingReportSteps,
    pub review_picks: usize,
    pub review_top1_agreed: usize,
    pub notable: Vec<ReadingReportItem>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VisualCandidate {
    pub id: String,
    pub name: String,
    pub set_code: String,
    pub set_name: String,
    pub collector_number: String,
    pub image_uri: String,
    pub back_image_uri: String,
    pub finishes: Vec<String>,
    pub similarity: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReadOutcome {
    /// Standard Magic card back detected — halt auto-capture feeder cleanly.
    CardBack {
        similarity: f64,
        elapsed_ms: u64,
    },
    /// Confidently identified printing + calibrated finish decision.
    Matched {
        card: CardInfo,
        /// `"regular"` | `"foil"` | `"unknown"`
        finish: String,
        finish_source: String,
        /// `"picture+strip"` | `"picture"` | `"tiebreak"` | `"ocr"`
        reader: String,
        similarity: Option<f64>,
        lead: Option<f64>,
        rotated: bool,
        ocr_name: String,
        ocr_set: String,
        ocr_number: String,
        provider: String,
        elapsed_ms: u64,
    },
    /// Needs human visual review (or optional Vision AI fallback).
    Review {
        reason: String,
        ocr_name: String,
        ocr_set: String,
        ocr_number: String,
        foil: String,
        rotated: bool,
        candidates: Vec<VisualCandidate>,
        provider: String,
        elapsed_ms: u64,
    },
}

/// What each step of a reading saw, for the reading log (`data/logs/reading.jsonl`): the picture's
/// five best printings, the collector line, the rule's path and the guard that stopped it, the
/// full-card OCR, and the milliseconds of each step. The thresholds are judged on these records.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ReadTrace {
    pub candidates: Vec<TraceCandidate>,
    /// best - second best similarity of the picture search
    pub picture_lead: Option<f64>,
    pub orientation_sure: bool,
    /// None: no OCR
    pub strip: Option<TraceStrip>,
    /// The foil network's probability on the station's own crop of the ★/• corner
    pub station_foil: Option<f64>,
    /// Rule A2's answer: "strong" | "image" | "review"
    pub path: Option<String>,
    /// The guard that stopped the picture's printing (decide.rs codes)
    pub refused: Option<String>,
    /// The full-card OCR, when it ran
    pub ocr: Option<TraceOcr>,
    pub ms: TraceTimes,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct TraceCandidate {
    pub id: String,
    pub set: String,
    pub number: String,
    pub similarity: f64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct TraceStrip {
    pub set: String,
    pub number: String,
    pub symbol: String,
    pub net: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct TraceOcr {
    pub name: String,
    pub set: String,
    pub number: String,
    pub foil: String,
    /// Whether it confirmed the picture's printing (asked to)
    pub confirmed: Option<bool>,
    /// The printing its read names (the fallback; None: no printing confirmed)
    pub printing: Option<String>,
    /// Its printing refused because the picture clearly looks like another
    pub picture_disagrees: bool,
}

impl TraceOcr {
    fn of(parsed: Option<&ParsedCardText>) -> Self {
        match parsed {
            Some(p) => Self {
                name: p.name.clone(),
                set: p.set_code.clone(),
                number: p.collector_number.clone(),
                foil: p.foil.clone(),
                ..Self::default()
            },
            None => Self::default(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct TraceTimes {
    pub picture: u64,
    pub strip: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ft: Option<u64>,
    pub ocr: u64,
}

/// One line of the reading log for a reading: what `recent_telemetry` counts (`kind`, `reader`,
/// `elapsed_ms`, ...) and, with a trace, what each step saw. The caller adds what became of the
/// card (`outcome`, `station`, `capture_id`) and writes it with `append_record`.
pub fn read_record(outcome: &ReadOutcome, trace: Option<&ReadTrace>) -> Value {
    let mut v = match outcome {
        ReadOutcome::CardBack { similarity, elapsed_ms } => json!({
            "kind": "card_back",
            "similarity": similarity,
            "elapsed_ms": elapsed_ms,
        }),
        ReadOutcome::Matched { card, finish, finish_source, reader, similarity, lead, rotated, elapsed_ms, .. } => json!({
            "kind": "matched",
            "reader": reader,
            "printing_id": card.id,
            "name": card.name,
            "set": card.set_code,
            "number": card.collector_number,
            "finish": finish,
            "finish_source": finish_source,
            "similarity": similarity,
            "lead": lead,
            "rotated": rotated,
            "elapsed_ms": elapsed_ms,
        }),
        ReadOutcome::Review { reason, ocr_name, ocr_set, ocr_number, rotated, elapsed_ms, .. } => json!({
            "kind": "review",
            "reason": reason,
            "ocr_name": ocr_name,
            "ocr_set": ocr_set,
            "ocr_number": ocr_number,
            "rotated": rotated,
            "elapsed_ms": elapsed_ms,
        }),
    };
    if let (Some(t), Some(obj)) = (trace, v.as_object_mut()) {
        if let Ok(Value::Object(extra)) = serde_json::to_value(t) {
            obj.extend(extra);
        }
    }
    v
}

struct IndexSnapshot {
    image_index: Option<ImageIndex>,
    shield_index: Option<ShieldIndex>,
    ft_index: Option<FtIndex>,
    known_sets: HashSet<String>,
    missing_from_index: usize,
    index_covers: bool,
}

impl IndexSnapshot {
    fn load(data_dir: &Path, cards_db: &CardsDb) -> Self {
        let index_dir = data_dir.join("image_index");
        let image_index = ImageIndex::load(&index_dir);
        let (missing_from_index, index_covers) = match &image_index {
            Some(idx) => {
                let missing = cards_db.missing_from_index(idx);
                if missing > 0 && missing != usize::MAX {
                    tracing::info!(
                        "Image index has {} printings not covered in cards_database.db (picture-alone disabled until index catches up)",
                        missing
                    );
                }
                let display_missing = if missing == usize::MAX { 0 } else { missing };
                (display_missing, missing == 0)
            }
            None => (0, false),
        };
        let shield_index = ShieldIndex::load(&index_dir);
        let ft_index = FtIndex::load(&index_dir);
        if let Some(ref fti) = ft_index {
            tracing::info!(
                "Loaded ft embedding index ({} printings, built={})",
                fti.len(),
                fti.built
            );
        }
        let known_sets = cards_db.known_set_codes();
        Self {
            image_index,
            shield_index,
            ft_index,
            known_sets,
            missing_from_index,
            index_covers,
        }
    }
}

pub struct ReadingEngine {
    indices: RwLock<Arc<IndexSnapshot>>,
    foil_net: Option<FoilMarker>,
    ft_embedder: Option<FtEmbedder>,
    log_path: PathBuf,
    log_lock: Mutex<()>,
}

impl ReadingEngine {
    /// Load binary indices (`data/image_index/`), ONNX foil classifier (`foil_net.onnx`),
    /// and optional second-opinion embedding network (`ft_net.onnx`) once at startup.
    /// Missing indices degrade gracefully rather than blocking server start.
    pub fn load(data_dir: &Path, cards_db: &CardsDb) -> Self {
        let snap = Arc::new(IndexSnapshot::load(data_dir, cards_db));
        let foil_net = find_foil_model().and_then(|p| match FoilMarker::load(&p) {
            Ok(net) => Some(net),
            Err(e) => {
                tracing::warn!("Foil marker network disabled: {e}");
                None
            }
        });
        let ft_embedder = if snap.ft_index.is_some() {
            find_ft_model().and_then(|p| match FtEmbedder::load(&p) {
                Ok(net) => {
                    tracing::info!("Loaded ft embedding network from {}", p.display());
                    Some(net)
                }
                Err(e) => {
                    tracing::warn!("ft embedding network disabled: {e}");
                    None
                }
            })
        } else {
            None
        };
        let log_path = data_dir.join("logs").join("reading.jsonl");
        Self {
            indices: RwLock::new(snap),
            foil_net,
            ft_embedder,
            log_path,
            log_lock: Mutex::new(()),
        }
    }

    pub fn ft_embedder(&self) -> Option<&FtEmbedder> {
        self.ft_embedder.as_ref()
    }

    /// Hot-reload `ImageIndex`, `ShieldIndex`, and `FtIndex` from disk and swap atomically.
    pub fn reload(&self, data_dir: &Path, cards_db: &CardsDb) -> ReadingHealth {
        let next = Arc::new(IndexSnapshot::load(data_dir, cards_db));
        {
            let mut guard = self.indices.write().unwrap();
            *guard = next;
        }
        let h = self.health();
        tracing::info!(
            "Hot-reloaded reading indices ({} printings, {} backs, {} shields, {} ft, missing={})",
            h.image_index_count,
            h.image_index_backs,
            h.shield_index_count,
            h.ft_index_count,
            h.missing_from_index
        );
        h
    }

    fn snapshot(&self) -> Arc<IndexSnapshot> {
        self.indices.read().unwrap().clone()
    }

    pub fn health(&self) -> ReadingHealth {
        let snap = self.snapshot();
        ReadingHealth {
            image_index_count: snap.image_index.as_ref().map(|i| i.len()).unwrap_or(0),
            image_index_backs: snap.image_index.as_ref().map(|i| i.back_count()).unwrap_or(0),
            missing_from_index: snap.missing_from_index,
            index_covers_catalog: snap.index_covers,
            shield_index_count: snap.shield_index.as_ref().map(|s| s.len()).unwrap_or(0),
            foil_net_available: self.foil_net.is_some(),
            ft_index_count: snap.ft_index.as_ref().map(|f| f.len()).unwrap_or(0),
            ft_net_available: self.ft_embedder.is_some(),
        }
    }

    /// Summarize the most recent reads from `data/logs/reading.jsonl` for live scanner telemetry.
    pub fn recent_telemetry(&self, max_records: usize) -> ReadingTelemetry {
        let mut out = ReadingTelemetry::default();
        let Ok(mut file) = std::fs::File::open(&self.log_path) else {
            return out;
        };
        // Read at most the last 256 KB so telemetry is always instant even on large logs
        if let Ok(meta) = file.metadata() {
            if meta.len() > 262_144 {
                let _ = file.seek(SeekFrom::End(-262_144));
            }
        }
        let reader = BufReader::new(file);
        let mut parsed: Vec<Value> = Vec::new();
        for line in reader.lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                parsed.push(v);
            }
        }
        let start = parsed.len().saturating_sub(max_records);
        let slice = &parsed[start..];
        let mut times: Vec<u64> = Vec::with_capacity(slice.len());
        let mut last: Option<&Value> = None;
        for v in slice {
            // A review pick (what the person chose for a card the reading left) or its undo is not a reading
            if v.get("kind").and_then(Value::as_str).is_some_and(|k| k.starts_with("review_pick")) {
                continue;
            }
            out.total_reads += 1;
            last = Some(v);
            if let Some(ms) = v.get("elapsed_ms").and_then(Value::as_u64) {
                times.push(ms);
            }
            match v.get("kind").and_then(Value::as_str).unwrap_or("") {
                "matched" => {
                    out.matched_count += 1;
                    let reader_name = v
                        .get("reader")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown")
                        .to_string();
                    *out.by_reader.entry(reader_name).or_insert(0) += 1;
                }
                "review" => out.review_count += 1,
                "card_back" => out.card_back_count += 1,
                _ => {}
            }
        }
        if !times.is_empty() {
            times.sort_unstable();
            out.median_ms = times[times.len() / 2];
            let p95_idx = ((times.len() - 1) as f64 * 0.95).round() as usize;
            out.p95_ms = times[p95_idx];
        }
        // The last reading as the Scan page shows it, and nothing more: the log is the whole server's,
        // and its lines name stations, captures and the steps' evidence
        out.last_read = last.map(|v| {
            let mut shown = serde_json::Map::new();
            for key in ["ts", "kind", "reader", "similarity", "finish", "elapsed_ms"] {
                if let Some(x) = v.get(key) {
                    shown.insert(key.into(), x.clone());
                }
            }
            if v.get("kind").and_then(Value::as_str) == Some("review") {
                if let Some(x) = v.get("reason") {
                    shown.insert("reason".into(), x.clone());
                }
            }
            Value::Object(shown)
        });
        out
    }

    /// Detailed summary of recent reads from `data/logs/reading.jsonl` for the Reading Report UI.
    /// Reads up to the last 2 MB of the log so even large histories stay instant.
    pub fn reading_report(&self, limit: usize) -> ReadingReport {
        let mut out = ReadingReport::default();
        let Ok(mut file) = std::fs::File::open(&self.log_path) else {
            return out;
        };
        if let Ok(meta) = file.metadata() {
            const MAX_TAIL: u64 = 2 * 1024 * 1024;
            if meta.len() > MAX_TAIL {
                let _ = file.seek(SeekFrom::End(-(MAX_TAIL as i64)));
            }
        }
        let reader = BufReader::new(file);
        let mut reads: Vec<Value> = Vec::new();
        let mut picks: Vec<Value> = Vec::new();
        for line in reader.lines().map_while(Result::ok) {
            let Ok(v) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            match v.get("kind").and_then(Value::as_str) {
                Some("matched" | "review" | "card_back") => reads.push(v),
                Some("review_pick") => picks.push(v),
                _ => {}
            }
        }
        let slice = if limit > 0 && reads.len() > limit {
            &reads[reads.len() - limit..]
        } else {
            &reads[..]
        };

        let mut times = Vec::with_capacity(slice.len());
        let mut pic_ms = Vec::new();
        let mut strip_ms = Vec::new();
        let mut ft_ms = Vec::new();
        let mut ocr_ms = Vec::new();
        let mut by_capture: HashMap<String, String> = HashMap::new();
        let mut notable = Vec::new();

        for v in slice {
            out.total_reads += 1;
            let em = v.get("elapsed_ms").and_then(Value::as_u64).unwrap_or(0);
            times.push(em);
            if let Some(ms) = v.get("ms") {
                if let Some(x) = ms.get("picture").and_then(Value::as_u64) {
                    pic_ms.push(x);
                }
                if let Some(x) = ms.get("strip").and_then(Value::as_u64).filter(|&x| x > 0) {
                    strip_ms.push(x);
                }
                if let Some(x) = ms.get("ft").and_then(Value::as_u64) {
                    ft_ms.push(x);
                }
                if let Some(x) = ms.get("ocr").and_then(Value::as_u64).filter(|&x| x > 0) {
                    ocr_ms.push(x);
                }
            }
            if let (Some(cid), Some(top_id)) = (
                v.get("capture_id").and_then(Value::as_str),
                v.pointer("/candidates/0/id").and_then(Value::as_str),
            ) {
                by_capture.insert(cid.to_string(), top_id.to_string());
            }

            let kind = v.get("kind").and_then(Value::as_str).unwrap_or("");
            let rdr = v.get("reader").and_then(Value::as_str).unwrap_or("");
            let fin = v.get("finish").and_then(Value::as_str).unwrap_or("");
            let fsrc = v.get("finish_source").and_then(Value::as_str).unwrap_or("");
            let refused = v
                .get("refused")
                .and_then(Value::as_str)
                .or_else(|| v.get("reason").and_then(Value::as_str))
                .unwrap_or("");

            match kind {
                "matched" => {
                    out.matched_count += 1;
                    *out.by_reader
                        .entry(if rdr.is_empty() { "unknown" } else { rdr }.to_string())
                        .or_insert(0) += 1;
                    if !fin.is_empty() {
                        *out.by_finish.entry(fin.to_string()).or_insert(0) += 1;
                    }
                    if !fsrc.is_empty() {
                        *out.by_finish_source.entry(fsrc.to_string()).or_insert(0) += 1;
                    }
                }
                "review" => {
                    out.review_count += 1;
                    let key = if refused.is_empty() { "unspecified" } else { refused };
                    *out.by_refused.entry(key.to_string()).or_insert(0) += 1;
                }
                "card_back" => out.card_back_count += 1,
                _ => {}
            }

            let is_notable = kind != "matched"
                || fin == "unknown"
                || matches!(rdr, "ocr" | "tiebreak" | "ft" | "ft+strip" | "ft+tiebreak");
            if is_notable {
                notable.push(ReadingReportItem {
                    ts: v.get("ts").and_then(Value::as_u64).unwrap_or(0),
                    kind: kind.to_string(),
                    reader: rdr.to_string(),
                    name: v
                        .get("name")
                        .or_else(|| v.get("ocr_name"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    set: v
                        .get("set")
                        .or_else(|| v.get("ocr_set"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    number: v
                        .get("number")
                        .or_else(|| v.get("ocr_number"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    finish: fin.to_string(),
                    finish_source: fsrc.to_string(),
                    similarity: v.get("similarity").and_then(Value::as_f64),
                    elapsed_ms: em,
                    reason: refused.to_string(),
                });
            }
        }

        // Review picks joined to the reads in this window
        for p in picks {
            let Some(cid) = p.get("capture_id").and_then(Value::as_str) else {
                continue;
            };
            if let Some(top_id) = by_capture.get(cid) {
                out.review_picks += 1;
                if p.get("chosen").and_then(Value::as_str) == Some(top_id.as_str()) {
                    out.review_top1_agreed += 1;
                }
            }
        }

        let denom = out.matched_count + out.review_count;
        if denom > 0 {
            out.match_rate_pct = ((out.matched_count as f64 * 1000.0) / denom as f64).round() / 10.0;
        }
        let median_of = |v: &mut Vec<u64>| -> u64 {
            if v.is_empty() {
                0
            } else {
                v.sort_unstable();
                v[v.len() / 2]
            }
        };
        if !times.is_empty() {
            let sum: u64 = times.iter().sum();
            out.avg_ms = ((sum as f64 / times.len() as f64) * 10.0).round() / 10.0;
            times.sort_unstable();
            out.median_ms = times[times.len() / 2];
            out.max_ms = *times.last().unwrap_or(&0);
            let p95_idx = ((times.len() - 1) as f64 * 0.95).round() as usize;
            out.p95_ms = times[p95_idx];
        }
        out.steps = ReadingReportSteps {
            picture_p50: median_of(&mut pic_ms),
            strip_p50: median_of(&mut strip_ms),
            ft_count: ft_ms.len(),
            ft_p50: (!ft_ms.is_empty()).then(|| median_of(&mut ft_ms)),
            ocr_count: ocr_ms.len(),
            ocr_p50: (!ocr_ms.is_empty()).then(|| median_of(&mut ocr_ms)),
        };
        notable.reverse();
        notable.truncate(25);
        out.notable = notable;
        out
    }

    pub fn foil_net(&self) -> Option<&FoilMarker> {
        self.foil_net.as_ref()
    }

    /// Return up to 5 visual candidates for a capture image (for the Review Queue picker).
    pub fn visual_candidates_for_rgb(
        &self,
        rgb: &ImgRgb,
        cards_db: &CardsDb,
    ) -> Vec<VisualCandidate> {
        let snap = self.snapshot();
        let Some(idx) = &snap.image_index else {
            return Vec::new();
        };
        let search = idx.search_both_orientations(rgb, 5);
        self.build_visual_candidates(&search.candidates, cards_db)
    }

    /// Cross-check a Vision AI match against `ImageIndex` (`verdict_of` / `DISAGREE_FROM = 0.06`).
    /// Returns `Some(gap)` when the picture clearly disagrees (`gap >= DISAGREE_FROM`), else `None`.
    pub fn picture_disagrees_with_card(
        &self,
        jpeg_bytes: &[u8],
        card: &CardInfo,
        read_name: &str,
    ) -> Option<f64> {
        let snap = self.snapshot();
        let idx = snap.image_index.as_ref()?;
        let rgb = decode_rgb(jpeg_bytes).ok()?;
        let search = idx.search_both_orientations(&rgb, 5);
        if is_back_face_read(read_name, card) && !idx.has_back(&card.id) {
            return None;
        }
        let best = search.candidates.first()?.similarity;
        let resolved_sim = idx.similarity_for(&card.id, &search.hash_upright, &search.hash_turned)?;
        let gap = best - resolved_sim;
        (gap >= DISAGREE_FROM).then_some(gap)
    }

    /// Main reading entry point: Picture + Strip (Rule A2) -> Pre-modern tiebreaker ->
    /// Full-card OCR confirmation / fallback -> Calibrated finish decision -> JSONL audit record.
    pub fn read_jpeg(
        &self,
        jpeg_bytes: &[u8],
        foil_bytes: Option<&[u8]>,
        cards_db: &CardsDb,
        ocr: &InProcessOcr,
    ) -> Result<ReadOutcome, String> {
        self.read_jpeg_with(jpeg_bytes, foil_bytes, cards_db, ocr, ReadOptions::default())
    }

    /// `read_jpeg` with the settings of the camera that took the picture.
    pub fn read_jpeg_with(
        &self,
        jpeg_bytes: &[u8],
        foil_bytes: Option<&[u8]>,
        cards_db: &CardsDb,
        ocr: &InProcessOcr,
        opts: ReadOptions,
    ) -> Result<ReadOutcome, String> {
        let (outcome, trace) = self.read_jpeg_traced(jpeg_bytes, foil_bytes, cards_db, ocr, opts)?;
        self.append_record(&read_record(&outcome, Some(&trace)));
        Ok(outcome)
    }

    /// `read_jpeg_with` without writing the reading log: with what each step saw (`ReadTrace`), for
    /// the caller to log once it knows what became of the card (`read_record` + `append_record`).
    pub fn read_jpeg_traced(
        &self,
        jpeg_bytes: &[u8],
        foil_bytes: Option<&[u8]>,
        cards_db: &CardsDb,
        ocr: &InProcessOcr,
        opts: ReadOptions,
    ) -> Result<(ReadOutcome, ReadTrace), String> {
        let t0 = Instant::now();
        let rgb = decode_rgb(jpeg_bytes)?;
        let mut trace = ReadTrace::default();
        let outcome = self.read_rgb_traced(&rgb, foil_bytes, cards_db, ocr, t0, opts, &mut trace);
        Ok((outcome, trace))
    }

    pub fn read_rgb(
        &self,
        rgb: &ImgRgb,
        foil_bytes: Option<&[u8]>,
        cards_db: &CardsDb,
        ocr: &InProcessOcr,
        t0: Instant,
    ) -> ReadOutcome {
        self.read_rgb_with(rgb, foil_bytes, cards_db, ocr, t0, ReadOptions::default())
    }

    pub fn read_rgb_with(
        &self,
        rgb: &ImgRgb,
        foil_bytes: Option<&[u8]>,
        cards_db: &CardsDb,
        ocr: &InProcessOcr,
        t0: Instant,
        opts: ReadOptions,
    ) -> ReadOutcome {
        self.read_rgb_traced(rgb, foil_bytes, cards_db, ocr, t0, opts, &mut ReadTrace::default())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn read_rgb_traced(
        &self,
        rgb: &ImgRgb,
        foil_bytes: Option<&[u8]>,
        cards_db: &CardsDb,
        ocr: &InProcessOcr,
        t0: Instant,
        opts: ReadOptions,
        trace: &mut ReadTrace,
    ) -> ReadOutcome {
        let snap = self.snapshot();
        // 1. Visual fingerprint search (both 0° & 180°) + card-back stop sign
        let step = Instant::now();
        let search_opt = snap
            .image_index
            .as_ref()
            .map(|idx| idx.search_both_orientations(rgb, TIE_MAX_CANDIDATES));
        trace.ms.picture = step.elapsed().as_millis() as u64;

        if !opts.stop_at_card_back {
            // The camera's "stop at a card back" is off: a face-down card is read like any other
        } else if let Some(ref search) = search_opt {
            let back_sim =
                card_back::card_back_similarity_from_hashes(&search.hash_upright, &search.hash_turned);
            if back_sim >= card_back::CARD_BACK_MIN_SIMILARITY {
                return ReadOutcome::CardBack {
                    similarity: round4(back_sim),
                    elapsed_ms: t0.elapsed().as_millis() as u64,
                };
            }
        } else {
            // Even without an image index, check the pinned card-back fingerprint directly
            let back_sim = card_back::card_back_similarity(rgb);
            if back_sim >= card_back::CARD_BACK_MIN_SIMILARITY {
                return ReadOutcome::CardBack {
                    similarity: round4(back_sim),
                    elapsed_ms: t0.elapsed().as_millis() as u64,
                };
            }
        }

        // After the card-back check (which compares the two orientations of the picture itself)
        let search_opt = search_opt.map(|search| if opts.cards_same_way { upright_only(search) } else { search });

        // Pre-compute station-provided foil image probability if present (already cropped by card-station)
        let station_foil_prob = foil_bytes.and_then(|b| self.score_station_foil_bytes(b));

        // 2. Determine orientation and run fast bottom-left strip OCR
        let orientation_sure = search_opt
            .as_ref()
            .map(orientation_established)
            .unwrap_or(false);
        let mut read_turned = if orientation_sure {
            search_opt.as_ref().map(|s| s.turned).unwrap_or(false)
        } else {
            false
        };

        let mut work_rgb = if read_turned {
            rotate_180(rgb)
        } else {
            rgb.clone()
        };

        let mut provider_used = String::new();
        let mut ocr_available = true;
        let step = Instant::now();
        let known_opt = (!snap.known_sets.is_empty()).then_some(&snap.known_sets);
        let (mut strip_read, mut strip_net, mut set_line_left_frac) =
            match self.read_strip_evidence(&work_rgb, ocr, known_opt, &mut provider_used) {
                Ok(triple) => triple,
                Err(_) => {
                    ocr_available = false;
                    (
                        StripRead {
                            symbol: "unknown".into(),
                            ..Default::default()
                        },
                        None,
                        None,
                    )
                }
            };

        // If OCR is available and didn't see a set line on this orientation, try upside-down
        // (never when the camera's cards all lie the same way up)
        if ocr_available && !opts.cards_same_way && !saw_a_set_line(&strip_read, strip_net) {
            let flipped = rotate_180(&work_rgb);
            if let Ok((other_strip, other_net, other_left)) =
                self.read_strip_evidence(&flipped, ocr, known_opt, &mut provider_used)
            {
                if saw_a_set_line(&other_strip, other_net) {
                    work_rgb = flipped;
                    read_turned = !read_turned;
                    strip_read = other_strip;
                    strip_net = other_net;
                    set_line_left_frac = other_left;
                }
            }
        }

        trace.ms.strip = step.elapsed().as_millis() as u64;
        trace.orientation_sure = orientation_sure;
        trace.strip = ocr_available.then(|| TraceStrip {
            set: strip_read.set_code.clone(),
            number: strip_read.collector_number.clone(),
            symbol: strip_read.symbol.clone(),
            net: strip_net.map(round4),
        });

        // Combine OCR-cropped foil_net probability with fixed_crop probability on the upright card
        // (never discard a high-confidence fixed_crop score when the OCR line box was wide/noisy).
        let fixed_net = if !read_turned && station_foil_prob.is_some() {
            station_foil_prob
        } else {
            self.foil_net
                .as_ref()
                .and_then(|net| fixed_crop(&work_rgb).and_then(|c| net.probability(&c).ok()))
        };
        let combined_foil_net = combine_foil_probs(strip_net, fixed_net);
        trace.station_foil = fixed_net.map(round4);

        // 3. Evidence Engine (Rule A2 + Pre-modern Tiebreaker + Guards)
        let mut full_ocr_cache: Option<Option<ParsedCardText>> = None;
        let mut review_reason = "No card matched".to_string();
        let mut top_visual_candidates: Vec<VisualCandidate> = Vec::new();

        if let (Some(idx), Some(ref search)) = (&snap.image_index, &search_opt) {
            let oriented_matches = if read_turned {
                &search.candidates_turned
            } else {
                &search.candidates_upright
            };
            top_visual_candidates =
                self.build_visual_candidates(&oriented_matches[..oriented_matches.len().min(5)], cards_db);
            trace.candidates = top_visual_candidates
                .iter()
                .map(|c| TraceCandidate {
                    id: c.id.clone(),
                    set: c.set_code.clone(),
                    number: c.collector_number.clone(),
                    similarity: round4(c.similarity),
                })
                .collect();
            trace.picture_lead = match oriented_matches.as_slice() {
                [a, b, ..] => Some(round4(a.similarity - b.similarity)),
                _ => None,
            };

            let top5_slice = &oriented_matches[..oriented_matches.len().min(5)];
            let (top5_cands, top5_cards) = enrich_candidates(top5_slice, cards_db);

            // Candidate-guided 1-char set-code repair when OCR produced a non-existent set code
            // whose collector number already matches a top visual candidate.
            if !strip_read.set_code.is_empty()
                && !strip_read.collector_number.is_empty()
                && !snap.known_sets.is_empty()
                && !snap.known_sets.contains(&strip_read.set_code)
            {
                let norm_num = plain_number(&strip_read.collector_number).to_ascii_lowercase();
                if let Some(c) = top5_cands.iter().find(|c| {
                    !c.number.is_empty()
                        && plain_number(&c.number).to_ascii_lowercase() == norm_num
                        && is_set_code_ocr_neighbor(&strip_read.set_code, &c.set)
                }) {
                    strip_read.set_code = c.set.to_ascii_lowercase();
                }
            }

            let strip_ev = StripEvidence {
                number: strip_read.collector_number.clone(),
                set: strip_read.set_code.clone(),
            };
            let mut decision = decide_printing(&top5_cands, Some(&strip_ev), AGREE_BELOW, IMAGE_LEAD);
            let mut chosen_card = decision
                .printing_id
                .as_deref()
                .and_then(|id| top5_cards.get(id).cloned());
            let mut reader_label = if decision.path == "strong" {
                "picture+strip"
            } else {
                "picture"
            };

            // Expand Rule A2 beyond top-5 (for heavily reprinted cards ranked #6+) AND allow
            // a slightly wider visual gap (up to 0.08) when the strip-named printing has the
            // exact same oracle_id as visual rank #1 (e.g. surge/rainbow foil ripple vs matte
            // regular printing of the same card).
            if decision.path != "strong"
                && !strip_read.set_code.is_empty()
                && !strip_read.collector_number.is_empty()
                && !top5_cands.is_empty()
            {
                if let Some(named) =
                    cards_db.printing_named_by_line(&strip_read.set_code, &strip_read.collector_number)
                {
                    let same_oracle = !named.oracle_id.is_empty()
                        && top5_cands[0].oracle_id == named.oracle_id;
                    let max_gap = if same_oracle { 0.08 } else { AGREE_BELOW };
                    if let Some(sim) =
                        idx.similarity_for(&named.id, &search.hash_upright, &search.hash_turned)
                    {
                        let best = top5_cands[0].similarity;
                        if sim >= STRONG_MIN_SIMILARITY && best - sim < max_gap {
                            let lead = (top5_cands.len() > 1)
                                .then(|| best - top5_cands[1].similarity);
                            decision = crate::reading::decide::PrintingDecision {
                                path: "strong".into(),
                                printing_id: Some(named.id.clone()),
                                similarity: Some(sim),
                                lead,
                            };
                            chosen_card = Some(named);
                            reader_label = "picture+strip";
                        }
                    }
                }
            }

            // On cards that have a The List (`plst`) counterpart (identical printed art/collector
            // line, distinguished by the bottom-left white Planeswalker symbol), check for the
            // List symbol so List reprints are not mis-added as their original printing.
            if matches!(decision.path.as_str(), "strong" | "image") {
                if let Some(ref card) = chosen_card {
                    if !card.set_code.eq_ignore_ascii_case("plst") {
                        if let Some(plst_card) =
                            cards_db.plst_counterpart(&card.set_code, &card.collector_number)
                        {
                            let left_frac = (card.frame == "2015").then_some(set_line_left_frac).flatten();
                            if has_list_planeswalker_symbol(&work_rgb, &card.frame, left_frac)
                                == Some(true)
                            {
                                decision.printing_id = Some(plst_card.id.clone());
                                chosen_card = Some(plst_card);
                            }
                        }
                    }
                }
            }

            let alone = decision.path == "image";
            let mut strip_names_val = if alone && snap.index_covers && chosen_card.is_some() {
                strip_names_status(
                    idx,
                    cards_db,
                    &strip_read,
                    decision.printing_id.as_deref().unwrap_or(""),
                )
            } else {
                None
            };
            // A garbled OCR strip (non-existent set code, or impossible collector number like "0"
            // or >4 digits) should not hard-veto a strong visual match when OCR can still confirm
            // the card's title via `needs_ocr` -> `confirm_by_ocr`.
            if strip_names_val.as_deref() == Some("unknown") && ocr_available {
                let garbled_set = !snap.known_sets.is_empty()
                    && !snap.known_sets.contains(&strip_read.set_code);
                let garbled_num = strip_read.collector_number == "0"
                    || strip_read.collector_number.len() > 4;
                if garbled_set || garbled_num {
                    strip_names_val = None;
                }
            }
            let mut verdict = accept_printing(
                &decision,
                &AcceptFacts {
                    accept_image_alone: snap.index_covers,
                    index_covers: Some(snap.index_covers),
                    in_data: chosen_card.is_some(),
                    strip_names: strip_names_val,
                    ocr_on: ocr_available,
                },
                IMAGE_MIN_SIMILARITY,
                STRONG_MIN_SIMILARITY,
            );

            // Pre-modern / Core Set / List tiebreaker when Rule A2 returned 'review' and orientation is established
            if !(verdict.accepted || verdict.needs_ocr)
                && decision.path == "review"
                && orientation_sure
            {
                if let Some((tie_dec, tie_card)) = self.try_premodern_tiebreak(
                    snap.shield_index.as_ref(),
                    &work_rgb,
                    oriented_matches,
                    cards_db,
                    if ocr_available { Some(ocr) } else { None },
                ) {
                    let tie_strip_names = if snap.index_covers {
                        strip_names_status(
                            idx,
                            cards_db,
                            &strip_read,
                            tie_dec.printing_id.as_deref().unwrap_or(""),
                        )
                    } else {
                        None
                    };
                    let tie_printing_dec = crate::reading::decide::PrintingDecision {
                        path: tie_dec.path.clone(),
                        printing_id: tie_dec.printing_id.clone(),
                        similarity: tie_dec.similarity,
                        lead: tie_dec.lead,
                    };
                    let tie_verdict = accept_printing(
                        &tie_printing_dec,
                        &AcceptFacts {
                            accept_image_alone: snap.index_covers,
                            index_covers: Some(snap.index_covers),
                            in_data: true,
                            strip_names: tie_strip_names,
                            ocr_on: ocr_available,
                        },
                        IMAGE_MIN_SIMILARITY,
                        STRONG_MIN_SIMILARITY,
                    );
                    if tie_verdict.accepted || tie_verdict.needs_ocr {
                        decision = tie_printing_dec;
                        chosen_card = Some(tie_card);
                        verdict = tie_verdict;
                        reader_label = "tiebreak";
                    } else if let Some(ref r) = tie_verdict.refused {
                        review_reason = r.clone();
                    }
                }
            }

            if let Some(ref r) = verdict.refused {
                review_reason = r.clone();
            }
            trace.path = Some(decision.path.clone());
            trace.refused = verdict.refused.clone();

            // If picture-alone / tiebreak requires OCR confirmation, run fast title-strip OCR
            // first (falling back to full-card OCR only if title strip finds no name) and verify.
            if verdict.needs_ocr {
                if let Some(ref card) = chosen_card {
                    let step = Instant::now();
                    let parsed = get_or_run_ocr(
                        &mut full_ocr_cache,
                        &work_rgb,
                        ocr,
                        known_opt,
                        &mut provider_used,
                    );
                    trace.ms.ocr += step.elapsed().as_millis() as u64;
                    trace.ocr = Some(TraceOcr::of(parsed.as_ref()));
                    let facts = build_ocr_confirm_facts(
                        parsed.as_ref(),
                        card,
                        cards_db,
                        &strip_read,
                    );
                    let conf = confirm_by_ocr(&facts, decision.lead, LEAD_WAIVES_NAME);
                    if let Some(o) = trace.ocr.as_mut() {
                        o.confirmed = Some(conf.accepted);
                    }
                    if conf.accepted {
                        verdict.accepted = true;
                        verdict.needs_ocr = false;
                    } else if let Some(r) = conf.refused {
                        trace.refused = Some(r.clone());
                        review_reason = r;
                    }
                }
            }

            if verdict.accepted {
                if let Some(card) = chosen_card {
                    let finish_dec = self.compute_finish(
                        &card,
                        &work_rgb,
                        &strip_read,
                        combined_foil_net,
                        ocr_available,
                        orientation_sure,
                    );
                    let parsed_opt = full_ocr_cache.as_ref().and_then(|o| o.as_ref());
                    return ReadOutcome::Matched {
                        card,
                        finish: finish_dec.finish,
                        finish_source: finish_dec.source,
                        reader: reader_label.to_string(),
                        similarity: decision.similarity.map(round4),
                        lead: decision.lead.map(round4),
                        rotated: read_turned,
                        ocr_name: parsed_opt.map(|p| p.name.clone()).unwrap_or_default(),
                        ocr_set: strip_read.set_code.clone(),
                        ocr_number: strip_read.collector_number.clone(),
                        provider: provider_used,
                        elapsed_ms: t0.elapsed().as_millis() as u64,
                    };
                }
            }
        }

        // 3b. Hybrid second-opinion learned embedding fallback (`ft_net.onnx` + `ft_emb_i8_v1`):
        // Runs ONLY when pHash did not reach a confident match (0 ms overhead on the ~98% fast path).
        if let (Some(ft_idx), Some(ft_emb)) = (&snap.ft_index, &self.ft_embedder) {
                let ft_step = Instant::now();
                if let Ok((ft_search, ft_query)) =
                    ft_idx.search_oriented(ft_emb, &work_rgb, 10, opts.cards_same_way)
                {
                    trace.ms.ft = Some(ft_step.elapsed().as_millis() as u64);
                    let ft_rgb = if ft_search.rotated {
                        rotate_180(&work_rgb)
                    } else {
                        work_rgb.clone()
                    };
                    let ft_turned = if ft_search.rotated { !read_turned } else { read_turned };
                    let mut ft_strip = strip_read.clone();
                    let mut ft_strip_net = strip_net;
                    let mut ft_left_frac = set_line_left_frac;
                    if ft_search.rotated && ocr_available && !saw_a_set_line(&ft_strip, ft_strip_net)
                    {
                        if let Ok((s2, n2, l2)) =
                            self.read_strip_evidence(&ft_rgb, ocr, known_opt, &mut provider_used)
                        {
                            if saw_a_set_line(&s2, n2) {
                                ft_strip = s2;
                                ft_strip_net = n2;
                                ft_left_frac = l2;
                            }
                        }
                    }

                    let ft_top5_slice = &ft_search.matches[..ft_search.matches.len().min(5)];
                    let (ft_top5_cands, ft_top5_cards) = enrich_candidates(ft_top5_slice, cards_db);
                    // Upgrade Review candidates if ft found a much stronger visual match than pHash
                    let phash_best = top_visual_candidates.first().map(|c| c.similarity).unwrap_or(0.0);
                    let ft_best = ft_search.matches.first().map(|m| m.similarity).unwrap_or(0.0);
                    if ft_best >= 0.65 && phash_best < 0.45 {
                        top_visual_candidates =
                            self.build_visual_candidates(ft_top5_slice, cards_db);
                    }

                    // Candidate-guided 1-char set-code repair against ft's top-5
                    if !ft_strip.set_code.is_empty()
                        && !ft_strip.collector_number.is_empty()
                        && !snap.known_sets.is_empty()
                        && !snap.known_sets.contains(&ft_strip.set_code)
                    {
                        let norm_num = plain_number(&ft_strip.collector_number).to_ascii_lowercase();
                        if let Some(c) = ft_top5_cands.iter().find(|c| {
                            !c.number.is_empty()
                                && plain_number(&c.number).to_ascii_lowercase() == norm_num
                                && is_set_code_ocr_neighbor(&ft_strip.set_code, &c.set)
                        }) {
                            ft_strip.set_code = c.set.to_ascii_lowercase();
                        }
                    }

                    let ft_strip_ev = StripEvidence {
                        number: ft_strip.collector_number.clone(),
                        set: ft_strip.set_code.clone(),
                    };
                    let mut ft_dec = decide_printing(
                        &ft_top5_cands,
                        Some(&ft_strip_ev),
                        FT_AGREE_BELOW,
                        FT_IMAGE_LEAD,
                    );
                    let mut ft_card = ft_dec
                        .printing_id
                        .as_deref()
                        .and_then(|id| ft_top5_cards.get(id).cloned());
                    let mut ft_reader = if ft_dec.path == "strong" {
                        "ft+strip"
                    } else {
                        "ft"
                    };

                    // Expand Rule A2 beyond top-5 via ft cosine similarity (including wider gap
                    // when the strip-named printing shares exact oracle_id with ft rank #1).
                    if ft_dec.path != "strong"
                        && !ft_strip.set_code.is_empty()
                        && !ft_strip.collector_number.is_empty()
                        && !ft_top5_cands.is_empty()
                    {
                        if let Some(named) = cards_db
                            .printing_named_by_line(&ft_strip.set_code, &ft_strip.collector_number)
                        {
                            let same_oracle = !named.oracle_id.is_empty()
                                && ft_top5_cands[0].oracle_id == named.oracle_id;
                            let max_gap = if same_oracle { 0.10 } else { FT_AGREE_BELOW };
                            if let Some(sim) = ft_idx.similarity_for(&named.id, &ft_query) {
                                let best = ft_top5_cands[0].similarity;
                                if sim >= FT_STRONG_MIN_SIM && best - sim < max_gap {
                                    let lead = (ft_top5_cands.len() > 1)
                                        .then(|| best - ft_top5_cands[1].similarity);
                                    ft_dec = crate::reading::decide::PrintingDecision {
                                        path: "strong".into(),
                                        printing_id: Some(named.id.clone()),
                                        similarity: Some(sim),
                                        lead,
                                    };
                                    ft_card = Some(named);
                                    ft_reader = "ft+strip";
                                }
                            }
                        }
                    }

                    // Check The List (`plst`) counterpart on ft matches
                    if matches!(ft_dec.path.as_str(), "strong" | "image") {
                        if let Some(ref card) = ft_card {
                            if !card.set_code.eq_ignore_ascii_case("plst") {
                                if let Some(plst_card) =
                                    cards_db.plst_counterpart(&card.set_code, &card.collector_number)
                                {
                                    let left_frac =
                                        (card.frame == "2015").then_some(ft_left_frac).flatten();
                                    if has_list_planeswalker_symbol(&ft_rgb, &card.frame, left_frac)
                                        == Some(true)
                                    {
                                        ft_dec.printing_id = Some(plst_card.id.clone());
                                        ft_card = Some(plst_card);
                                    }
                                }
                            }
                        }
                    }

                    let ft_alone = ft_dec.path == "image";
                    let mut ft_strip_names = if ft_alone && snap.index_covers && ft_card.is_some() {
                        snap.image_index.as_ref().and_then(|idx| {
                            strip_names_status(
                                idx,
                                cards_db,
                                &ft_strip,
                                ft_dec.printing_id.as_deref().unwrap_or(""),
                            )
                        })
                    } else {
                        None
                    };
                    if ft_strip_names.as_deref() == Some("unknown") && ocr_available {
                        let garbled_set = !snap.known_sets.is_empty()
                            && !snap.known_sets.contains(&ft_strip.set_code);
                        let garbled_num =
                            ft_strip.collector_number == "0" || ft_strip.collector_number.len() > 4;
                        if garbled_set || garbled_num {
                            ft_strip_names = None;
                        }
                    }

                    let mut ft_verdict = accept_printing(
                        &ft_dec,
                        &AcceptFacts {
                            accept_image_alone: snap.index_covers,
                            index_covers: Some(snap.index_covers),
                            in_data: ft_card.is_some(),
                            strip_names: ft_strip_names,
                            ocr_on: ocr_available,
                        },
                        FT_IMAGE_MIN_SIM,
                        FT_STRONG_MIN_SIM,
                    );

                    // Pre-modern / Core Set / List tiebreak on ft candidates when glare broke pHash
                    if !(ft_verdict.accepted || ft_verdict.needs_ocr)
                        && ft_dec.path == "review"
                        && ft_search.orientation_sure
                        && ft_best >= FT_STRONG_MIN_SIM
                    {
                        if let Some((tie_dec, tie_card)) = self.try_premodern_tiebreak(
                            snap.shield_index.as_ref(),
                            &ft_rgb,
                            &ft_search.matches,
                            cards_db,
                            if ocr_available { Some(ocr) } else { None },
                        ) {
                            let tie_strip_names = if snap.index_covers {
                                snap.image_index.as_ref().and_then(|idx| {
                                    strip_names_status(
                                        idx,
                                        cards_db,
                                        &ft_strip,
                                        tie_dec.printing_id.as_deref().unwrap_or(""),
                                    )
                                })
                            } else {
                                None
                            };
                            let tie_printing_dec = crate::reading::decide::PrintingDecision {
                                path: tie_dec.path.clone(),
                                printing_id: tie_dec.printing_id.clone(),
                                similarity: tie_dec.similarity,
                                lead: tie_dec.lead,
                            };
                            let tie_verdict = accept_printing(
                                &tie_printing_dec,
                                &AcceptFacts {
                                    accept_image_alone: snap.index_covers,
                                    index_covers: Some(snap.index_covers),
                                    in_data: true,
                                    strip_names: tie_strip_names,
                                    ocr_on: ocr_available,
                                },
                                FT_IMAGE_MIN_SIM,
                                FT_STRONG_MIN_SIM,
                            );
                            if tie_verdict.accepted || tie_verdict.needs_ocr {
                                ft_dec = tie_printing_dec;
                                ft_card = Some(tie_card);
                                ft_verdict = tie_verdict;
                                ft_reader = "ft+tiebreak";
                            }
                        }
                    }

                    let mut ft_ocr_cache: Option<Option<ParsedCardText>> = None;
                    if ft_verdict.needs_ocr {
                        if let Some(ref card) = ft_card {
                            let step = Instant::now();
                            let parsed = if ft_search.rotated {
                                get_or_run_ocr(
                                    &mut ft_ocr_cache,
                                    &ft_rgb,
                                    ocr,
                                    known_opt,
                                    &mut provider_used,
                                )
                            } else {
                                get_or_run_ocr(
                                    &mut full_ocr_cache,
                                    &ft_rgb,
                                    ocr,
                                    known_opt,
                                    &mut provider_used,
                                )
                            };
                            trace.ms.ocr += step.elapsed().as_millis() as u64;
                            trace.ocr = Some(TraceOcr::of(parsed.as_ref()));
                            let facts =
                                build_ocr_confirm_facts(parsed.as_ref(), card, cards_db, &ft_strip);
                            let conf = confirm_by_ocr(&facts, ft_dec.lead, FT_LEAD_WAIVES_NAME);
                            if let Some(o) = trace.ocr.as_mut() {
                                o.confirmed = Some(conf.accepted);
                            }
                            if conf.accepted {
                                ft_verdict.accepted = true;
                                ft_verdict.needs_ocr = false;
                            }
                        }
                    }

                    if ft_verdict.accepted {
                        if let Some(card) = ft_card {
                            let ft_fixed_net = if !ft_search.rotated {
                                fixed_net
                            } else {
                                self.foil_net.as_ref().and_then(|net| {
                                    fixed_crop(&ft_rgb).and_then(|c| net.probability(&c).ok())
                                })
                            };
                            let ft_foil_net = combine_foil_probs(ft_strip_net, ft_fixed_net);
                            let finish_dec = self.compute_finish(
                                &card,
                                &ft_rgb,
                                &ft_strip,
                                ft_foil_net,
                                ocr_available,
                                ft_search.orientation_sure,
                            );
                            let parsed_opt = if ft_search.rotated {
                                ft_ocr_cache.as_ref().and_then(|o| o.as_ref())
                            } else {
                                full_ocr_cache.as_ref().and_then(|o| o.as_ref())
                            };
                            trace.path = Some(ft_dec.path.clone());
                            trace.refused = None;
                            return ReadOutcome::Matched {
                                card,
                                finish: finish_dec.finish,
                                finish_source: finish_dec.source,
                                reader: ft_reader.to_string(),
                                similarity: ft_dec.similarity.map(round4),
                                lead: ft_dec.lead.map(round4),
                                rotated: ft_turned,
                                ocr_name: parsed_opt.map(|p| p.name.clone()).unwrap_or_default(),
                                ocr_set: ft_strip.set_code.clone(),
                                ocr_number: ft_strip.collector_number.clone(),
                                provider: provider_used,
                                elapsed_ms: t0.elapsed().as_millis() as u64,
                            };
                        }
                    }
                }
        }

        // 4. OCR fallback (cross-checked against ImageIndex when present), merging zoomed strip_read
        // whenever full/title OCR did not read the collector number or set code.
        if ocr_available {
            let step = Instant::now();
            let parsed_opt = get_or_run_ocr(
                &mut full_ocr_cache,
                &work_rgb,
                ocr,
                known_opt,
                &mut provider_used,
            )
            .clone();
            trace.ms.ocr += step.elapsed().as_millis() as u64;
            trace.ocr = Some(TraceOcr::of(parsed_opt.as_ref()));
            if let Some(ref parsed) = parsed_opt {
                let mut candidate = resolve_ocr_card(parsed, cards_db);
                if candidate.is_none()
                    && (!strip_read.collector_number.is_empty() || !strip_read.set_code.is_empty())
                {
                    let mut merged = parsed.clone();
                    if !strip_read.collector_number.is_empty() {
                        merged.collector_number = strip_read.collector_number.clone();
                    }
                    if !strip_read.set_code.is_empty() {
                        merged.set_code = strip_read.set_code.clone();
                        merged.is_token = false; // strip_read already prefixes 't' for tokens
                    }
                    candidate = resolve_ocr_card(&merged, cards_db);
                }
                if let Some(o) = trace.ocr.as_mut() {
                    o.printing = candidate.as_ref().map(|c| c.id.clone());
                }
                if candidate.is_none() && !parsed.name.trim().is_empty() && review_reason == "No card matched" {
                    review_reason =
                        "printing not confirmed (the name was read without a collector number naming one printing)".into();
                }
                if let Some(card) = candidate {
                    let mut rejected_by_picture = false;
                    if let (Some(idx), Some(ref search)) = (&snap.image_index, &search_opt) {
                        // Skip picture disagreement on DFC back-face scans when back is not indexed
                        let skip_back =
                            is_back_face_read(&parsed.name, &card) && !idx.has_back(&card.id);
                        if !skip_back {
                            if let Some(check) =
                                check_against_picture(idx, search, &card, cards_db)
                            {
                                if check.verdict == "disagree" {
                                    // Secret Lair protection: same_card contradiction always rejects;
                                    // partial-name read rejects on any disagreement.
                                    if check.same_card
                                        || name_only_partly_read(&parsed.name, &card)
                                    {
                                        rejected_by_picture = true;
                                        if let Some(o) = trace.ocr.as_mut() {
                                            o.picture_disagrees = true;
                                        }
                                        review_reason = if check.same_card {
                                            "picture_contradicts_printing".into()
                                        } else {
                                            "picture_disagrees_partial_name".into()
                                        };
                                    }
                                }
                            }
                        }
                    }

                    if !rejected_by_picture {
                        let finish_dec = self.compute_finish(
                            &card,
                            &work_rgb,
                            &strip_read,
                            combined_foil_net,
                            ocr_available,
                            orientation_sure,
                        );
                        // If strip didn't yield a finish but full-card OCR saw a marker on modern frame
                        let (finish, finish_source) = if finish_dec.finish == "unknown"
                            && marker_on_line(&card)
                            && (parsed.foil == "foil" || parsed.foil == "non-foil")
                        {
                            let f = if parsed.foil == "foil" {
                                specialize_foil_finish(&card, "foil")
                            } else {
                                "regular".to_string()
                            };
                            (f, "symbol".to_string())
                        } else {
                            (finish_dec.finish, finish_dec.source)
                        };
                        let sim = snap.image_index.as_ref().zip(search_opt.as_ref()).and_then(
                            |(idx, s)| idx.similarity_for(&card.id, &s.hash_upright, &s.hash_turned),
                        );
                        return ReadOutcome::Matched {
                            card,
                            finish,
                            finish_source,
                            reader: "ocr".into(),
                            similarity: sim.map(round4),
                            lead: None,
                            rotated: read_turned,
                            ocr_name: parsed.name.clone(),
                            ocr_set: if !parsed.set_code.is_empty() {
                                parsed.set_code.clone()
                            } else {
                                strip_read.set_code.clone()
                            },
                            ocr_number: if !parsed.collector_number.is_empty() {
                                parsed.collector_number.clone()
                            } else {
                                strip_read.collector_number.clone()
                            },
                            provider: provider_used,
                            elapsed_ms: t0.elapsed().as_millis() as u64,
                        };
                    }
                }
            }
        }

        let parsed_opt = full_ocr_cache.as_ref().and_then(|o| o.as_ref());
        let ocr_name = parsed_opt.map(|p| p.name.clone()).unwrap_or_default();
        let ocr_set = parsed_opt
            .map(|p| p.set_code.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| strip_read.set_code.clone());
        let ocr_number = parsed_opt
            .map(|p| p.collector_number.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| strip_read.collector_number.clone());
        let foil_guess = if strip_read.symbol == "foil"
            || parsed_opt.is_some_and(|p| p.foil == "foil")
            || combined_foil_net.is_some_and(|p| p >= FINISH_SURE)
        {
            "foil"
        } else {
            "regular"
        };

        ReadOutcome::Review {
            reason: review_reason,
            ocr_name,
            ocr_set,
            ocr_number,
            foil: foil_guess.to_string(),
            rotated: read_turned,
            candidates: top_visual_candidates,
            provider: provider_used,
            elapsed_ms: t0.elapsed().as_millis() as u64,
        }
    }

    fn read_strip_evidence(
        &self,
        card_rgb: &ImgRgb,
        ocr: &InProcessOcr,
        known_sets: Option<&HashSet<String>>,
        provider_out: &mut String,
    ) -> Result<(StripRead, Option<f64>, Option<f64>), String> {
        let strip_img = strip_of(card_rgb);
        let (lines, prov) = ocr.read_lines_rgb(&strip_img)?;
        if provider_out.is_empty() {
            *provider_out = prov;
        }
        let parsed = parse_strip_lines_with_sets(&lines, known_sets);
        let left_frac = parsed.set_line_box.map(|b| {
            let min_x = b.iter().map(|p| p[0] as f64).fold(f64::INFINITY, f64::min).max(0.0);
            (min_x / strip_img.w.max(1) as f64) * STRIP.3
        });
        let net_prob = if let (Some(net), Some(box_q)) = (&self.foil_net, parsed.set_line_box) {
            set_line_crop(&strip_img, &box_q).and_then(|crop| net.probability(&crop).ok())
        } else {
            None
        };
        Ok((parsed, net_prob, left_frac))
    }

    fn score_station_foil_bytes(&self, bytes: &[u8]) -> Option<f64> {
        let net = self.foil_net.as_ref()?;
        let rgb = decode_rgb(bytes).ok()?;
        let crop = fixed_crop(&rgb)?;
        net.probability(&crop).ok()
    }

    fn compute_finish(
        &self,
        card: &CardInfo,
        work_rgb: &ImgRgb,
        strip_read: &StripRead,
        strip_net: Option<f64>,
        ocr_available: bool,
        orientation_sure: bool,
    ) -> FinishDecision {
        let use_marker = if ocr_available {
            marker_on_line(card)
        } else {
            prints_a_marker(card) && orientation_sure
        };
        let mut dec = if !use_marker {
            decide_finish(&card.finishes, "unknown", None, FINISH_SURE)
        } else {
            let net_prob = if strip_net.is_some() {
                strip_net
            } else if !ocr_available && orientation_sure && prints_a_marker(card) {
                self.foil_net
                    .as_ref()
                    .and_then(|net| fixed_crop(work_rgb).and_then(|c| net.probability(&c).ok()))
            } else {
                None
            };
            decide_finish(&card.finishes, &strip_read.symbol, net_prob, FINISH_SURE)
        };
        dec.finish = specialize_foil_finish(card, &dec.finish);
        dec
    }

    fn try_premodern_tiebreak(
        &self,
        shield_index: Option<&ShieldIndex>,
        upright_rgb: &ImgRgb,
        oriented_matches: &[ImageMatch],
        cards_db: &CardsDb,
        ocr: Option<&InProcessOcr>,
    ) -> Option<(crate::reading::decide::TiebreakDecision, CardInfo)> {
        let best_sim = oriented_matches.first()?.similarity;
        if best_sim < TIE_MIN_SIMILARITY {
            return None;
        }
        let tied: Vec<ImageMatch> = oriented_matches
            .iter()
            .filter(|m| m.similarity >= best_sim - TIE_WINDOW)
            .cloned()
            .collect();
        if tied.len() < 2 || tied.len() > TIE_MAX_CANDIDATES {
            return None;
        }
        let (cands, cards_map) = enrich_candidates(&tied, cards_db);
        let pool = premodern_tie_pool(&cands).ok()?;

        let border = classify_border(upright_rgb);
        let mut work_pool = pool;
        if matches!(border, "white" | "black" | "gold")
            && work_pool.iter().all(|c| !c.border_color.is_empty())
        {
            let matched: Vec<PictureCandidate> = work_pool
                .iter()
                .filter(|c| c.border_color.eq_ignore_ascii_case(border))
                .cloned()
                .collect();
            if !matched.is_empty() && matched.len() < work_pool.len() {
                work_pool = matched;
            }
        }

        let bottom_lines = if let Some(ocr_eng) = ocr {
            bottom_strip_of(upright_rgb)
                .and_then(|s| ocr_eng.read_lines_rgb(&s).ok())
                .map(|(lines, _)| lines)
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let bottom_number = parse_premodern_bottom_number(&bottom_lines);
        let copyright_year = parse_copyright_year(&bottom_lines);
        let lead = (cands.len() >= 2).then(|| cands[0].similarity - cands[1].similarity);
        let initial_size = work_pool.len();

        // 1a. The List (`plst`) vs original printing tie: distinguish by the bottom-left
        // white Planeswalker symbol (identical art, shield, and collector number).
        if work_pool.len() == 2 {
            let plst_idx = work_pool
                .iter()
                .position(|c| c.set.eq_ignore_ascii_case("plst"));
            let orig_idx = work_pool
                .iter()
                .position(|c| !c.set.eq_ignore_ascii_case("plst"));
            if let (Some(pi), Some(oi)) = (plst_idx, orig_idx) {
                let frame = work_pool[oi].frame.as_str();
                if let Some(is_list) = has_list_planeswalker_symbol(upright_rgb, frame, None) {
                    let pick = &work_pool[if is_list { pi } else { oi }];
                    if pick.similarity >= TIE_MIN_SIMILARITY {
                        if let Some(card) = cards_map.get(&pick.id).cloned() {
                            return Some((
                                crate::reading::decide::TiebreakDecision {
                                    path: "tiebreak".into(),
                                    printing_id: Some(pick.id.clone()),
                                    similarity: Some(pick.similarity),
                                    lead,
                                    source: "list_symbol".into(),
                                    reason: None,
                                    pool_size: initial_size,
                                    shield_score: None,
                                    shield_lead: None,
                                },
                                card,
                            ));
                        }
                    }
                }
            }
        }

        // 1b. Core Set symbol OCR (`M10`-`M14`, `8ED`/`9ED`/`10E`): tiny white-on-black text
        // symbols look nearly identical to 32x24 grayscale shields, but PP-OCR reads `M12` cleanly.
        if work_pool.len() >= 2 {
            if let Some(ocr_eng) = ocr {
                const CORE_SETS: &[&str] = &["m10", "m11", "m12", "m13", "m14", "10e", "9ed", "8ed"];
                let has_core = work_pool
                    .iter()
                    .any(|c| CORE_SETS.contains(&c.set.to_ascii_lowercase().as_str()));
                if has_core {
                    let frame = work_pool[0].frame.as_str();
                    if let Some(sym_crop) = core_set_symbol_crop(upright_rgb, frame) {
                        if let Ok((sym_lines, _)) = ocr_eng.read_lines_rgb(&sym_crop) {
                            if let Some(sym_set) = parse_core_set_code(&sym_lines) {
                                let matched: Vec<PictureCandidate> = work_pool
                                    .iter()
                                    .filter(|c| c.set.eq_ignore_ascii_case(&sym_set))
                                    .cloned()
                                    .collect();
                                if matched.len() == 1 && matched[0].similarity >= TIE_MIN_SIMILARITY {
                                    let chosen = &matched[0];
                                    if let Some(card) = cards_map.get(&chosen.id).cloned() {
                                        return Some((
                                            crate::reading::decide::TiebreakDecision {
                                                path: "tiebreak".into(),
                                                printing_id: Some(chosen.id.clone()),
                                                similarity: Some(chosen.similarity),
                                                lead,
                                                source: "core_set_symbol".into(),
                                                reason: None,
                                                pool_size: initial_size,
                                                shield_score: None,
                                                shield_lead: None,
                                            },
                                            card,
                                        ));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // 1c. Copyright-year narrowing (`©1993-2011` -> 2011 -> M12, `©1995` -> 4ED, etc.)
        if let Some(yr) = copyright_year {
            if work_pool.len() >= 2 {
                let yr_str = yr.to_string();
                let all_dated = work_pool.iter().all(|c| {
                    cards_map
                        .get(&c.id)
                        .is_some_and(|card| card.released_at.len() >= 4)
                });
                if all_dated {
                    let matched: Vec<PictureCandidate> = work_pool
                        .iter()
                        .filter(|c| {
                            cards_map
                                .get(&c.id)
                                .is_some_and(|card| card.released_at.starts_with(&yr_str))
                        })
                        .cloned()
                        .collect();
                    if matched.len() == 1 && matched[0].similarity >= TIE_MIN_SIMILARITY {
                        let chosen = &matched[0];
                        if let Some(card) = cards_map.get(&chosen.id).cloned() {
                            return Some((
                                crate::reading::decide::TiebreakDecision {
                                    path: "tiebreak".into(),
                                    printing_id: Some(chosen.id.clone()),
                                    similarity: Some(chosen.similarity),
                                    lead,
                                    source: "copyright_year".into(),
                                    reason: None,
                                    pool_size: initial_size,
                                    shield_score: None,
                                    shield_lead: None,
                                },
                                card,
                            ));
                        }
                    }
                }
            }
        }

        let mut shield_pool = work_pool;
        if !bottom_number.is_empty() && shield_pool.len() >= 2 {
            let norm = plain_number(&bottom_number).to_ascii_lowercase();
            let num_matched: Vec<PictureCandidate> = shield_pool
                .iter()
                .filter(|c| !c.number.is_empty() && premodern_printed_number(&c.number) == norm)
                .cloned()
                .collect();
            if num_matched.len() > 1 && num_matched.len() < shield_pool.len() {
                shield_pool = num_matched;
            }
        }

        let (shields, shield_pair_max, no_symbol_in_pool) = if shield_pool.len() >= 2 {
            if let Some(store) = shield_index {
                let res = store.score_candidates(upright_rgb, &shield_pool);
                (res.shields, res.shield_pair_max, res.no_symbol_in_pool)
            } else {
                (HashMap::new(), None, false)
            }
        } else {
            (HashMap::new(), None, false)
        };

        let facts = PremodernTiebreakFacts {
            border: border.to_string(),
            bottom_number,
            shields,
            shield_pair_max,
            no_symbol_in_pool,
        };
        let dec = decide_premodern_tie(&cands, &facts);
        if dec.path == "tiebreak" {
            let pid = dec.printing_id.as_deref()?;
            let card = cards_map.get(pid)?.clone();
            return Some((dec, card));
        }
        None
    }

    fn build_visual_candidates(
        &self,
        matches: &[ImageMatch],
        cards_db: &CardsDb,
    ) -> Vec<VisualCandidate> {
        let ids: Vec<String> = matches.iter().map(|m| m.id.clone()).collect();
        let fetched = cards_db.lookup_many(&ids);
        matches
            .iter()
            .filter_map(|m| {
                let c = fetched.get(&m.id)?;
                Some(VisualCandidate {
                    id: c.id.clone(),
                    name: c.name.clone(),
                    set_code: c.set_code.clone(),
                    set_name: c.set_name.clone(),
                    collector_number: c.collector_number.clone(),
                    image_uri: c.image_uri.clone(),
                    back_image_uri: c.back_image_uri.clone(),
                    finishes: c.finishes.clone(),
                    similarity: round4(m.similarity),
                })
            })
            .collect()
    }

    /// Append one line to the reading log (`data/logs/reading.jsonl`, renamed to `.jsonl.1` past its
    /// limit), with the time it was written (`ts`) put first.
    pub fn append_record(&self, record: &Value) {
        let _guard = self.log_lock.lock().unwrap();
        if let Some(parent) = self.log_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(meta) = std::fs::metadata(&self.log_path) {
            if meta.len() >= LOG_LIMIT_BYTES {
                let rotated = self.log_path.with_extension("jsonl.1");
                let _ = std::fs::rename(&self.log_path, rotated);
            }
        }
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let mut line = serde_json::Map::new();
        line.insert("ts".into(), json!(ts));
        if let Some(obj) = record.as_object() {
            for (k, v) in obj {
                if k != "ts" {
                    line.insert(k.clone(), v.clone());
                }
            }
        }
        let line = Value::Object(line);
        if let Ok(mut f) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log_path)
        {
            let _ = writeln!(f, "{line}");
        }
    }
}

fn decode_rgb(bytes: &[u8]) -> Result<ImgRgb, String> {
    let dyn_img = image::load_from_memory(bytes).map_err(|e| format!("invalid image: {e}"))?;
    let rgb = dyn_img.to_rgb8();
    Ok(ImgRgb::from_raw(
        rgb.width() as usize,
        rgb.height() as usize,
        rgb.into_raw(),
    ))
}

/// The settings of the camera a capture comes from (per station: Scanner > Station settings).
#[derive(Debug, Clone, Copy)]
pub struct ReadOptions {
    /// A face-down card is a stop sign (its capture is answered `card_back` and the station's
    /// auto-capture is switched off). On unless switched off.
    pub stop_at_card_back: bool,
    /// Every card lies the same way up: never read one as upside down. Off unless switched on.
    pub cards_same_way: bool,
}

impl Default for ReadOptions {
    fn default() -> Self {
        Self {
            stop_at_card_back: true,
            cards_same_way: false,
        }
    }
}

/// The search as it is when the cards are known to lie upright (legacy `_search_now` with
/// `_known_upright`): the upright orientation only, the other one no match at all.
fn upright_only(mut search: OrientationSearch) -> OrientationSearch {
    search.turned = false;
    search.candidates = search.candidates_upright.clone();
    search.candidates_turned = search.candidates_upright.clone();
    search.best_turned = -1.0;
    search.orientation_margin = search.best_upright + 1.0;
    search.hash_turned = search.hash_upright;
    search
}

fn orientation_established(search: &OrientationSearch) -> bool {
    let best = search.best_upright.max(search.best_turned);
    best >= ORIENTATION_MIN_SIMILARITY && search.orientation_margin >= ORIENTATION_MIN_MARGIN
}

fn saw_a_set_line(strip: &StripRead, net: Option<f64>) -> bool {
    !strip.set_code.is_empty() || strip.symbol != "unknown" || net.is_some()
}

fn marker_on_line(card: &CardInfo) -> bool {
    card.frame == MARKER_FRAME || card.frame.is_empty()
}

fn prints_a_marker(card: &CardInfo) -> bool {
    card.frame == MARKER_FRAME && card.released_at.as_str() >= MARKER_FROM
}

fn enrich_candidates(
    matches: &[ImageMatch],
    cards_db: &CardsDb,
) -> (Vec<PictureCandidate>, HashMap<String, CardInfo>) {
    let ids: Vec<String> = matches.iter().map(|m| m.id.clone()).collect();
    let fetched = cards_db.lookup_many(&ids);
    let mut cands = Vec::with_capacity(matches.len());
    for m in matches {
        let card = fetched.get(&m.id);
        cands.push(PictureCandidate {
            id: m.id.clone(),
            similarity: m.similarity,
            set: card.map(|c| c.set_code.clone()).unwrap_or_default(),
            number: card.map(|c| c.collector_number.clone()).unwrap_or_default(),
            frame: card.map(|c| c.frame.clone()).unwrap_or_default(),
            oracle_id: card.map(|c| c.oracle_id.clone()).unwrap_or_default(),
            border_color: card.map(|c| c.border_color.clone()).unwrap_or_default(),
        });
    }
    (cands, fetched)
}

fn strip_names_status(
    index: &ImageIndex,
    cards_db: &CardsDb,
    strip: &StripRead,
    chosen_id: &str,
) -> Option<String> {
    if strip.collector_number.is_empty() || strip.set_code.is_empty() {
        return None;
    }
    match cards_db.printing_named_by_line(&strip.set_code, &strip.collector_number) {
        None => Some("unknown".into()),
        Some(named) => {
            if !index.contains(&named.id) {
                Some("unindexed".into())
            } else if named.id == chosen_id {
                Some("chosen".into())
            } else {
                Some("indexed_other".into())
            }
        }
    }
}

/// Combine OCR-box and fixed-box foil probabilities: keep the more confident signal when they
/// agree on side, or abstain (`None`) when they strongly contradict.
fn combine_foil_probs(strip_net: Option<f64>, fixed_net: Option<f64>) -> Option<f64> {
    match (strip_net, fixed_net) {
        (Some(a), Some(b)) => {
            if (a - b).abs() > 0.45 && (a >= 0.5) != (b >= 0.5) {
                None
            } else if (a - 0.5).abs() >= (b - 0.5).abs() {
                Some(a)
            } else {
                Some(b)
            }
        }
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

/// Fast title-bar-only OCR first (since bottom-left `strip_read` already ran), falling back to
/// full-card OCR only when the title strip yields no candidate card name.
fn get_or_run_ocr<'a>(
    cache: &'a mut Option<Option<ParsedCardText>>,
    work_rgb: &ImgRgb,
    ocr: &InProcessOcr,
    known_sets: Option<&HashSet<String>>,
    provider_out: &mut String,
) -> &'a Option<ParsedCardText> {
    if cache.is_none() {
        let title_img = title_strip_of(work_rgb);
        let title_name = match ocr.read_lines_rgb(&title_img) {
            Ok((lines, prov)) => {
                if provider_out.is_empty() {
                    *provider_out = prov;
                }
                parse_title_strip(&lines, title_img.w as f32).into_iter().next()
            }
            Err(_) => None,
        };
        let res = if let Some(name) = title_name {
            Some(ParsedCardText {
                name,
                collector_number: String::new(),
                set_code: String::new(),
                foil: "unknown".into(),
                is_token: false,
            })
        } else {
            match ocr.read_lines_rgb(work_rgb) {
                Ok((lines, prov)) => {
                    if provider_out.is_empty() {
                        *provider_out = prov;
                    }
                    parse_magic_with_sets(&lines, work_rgb.w as f32, work_rgb.h as f32, known_sets)
                }
                Err(_) => None,
            }
        };
        *cache = Some(res);
    }
    cache.as_ref().unwrap()
}

fn line_names_vs_card(
    set_code: &str,
    number: &str,
    card: &CardInfo,
    cards_db: &CardsDb,
) -> (Option<String>, Option<CardInfo>) {
    let num = number.trim();
    let sc = set_code.trim().to_ascii_lowercase();
    if num.is_empty() || sc.is_empty() {
        return (None, None);
    }
    if sc == card.set_code.to_ascii_lowercase()
        && plain_number(num).eq_ignore_ascii_case(&plain_number(&card.collector_number))
    {
        return (Some("chosen".into()), None);
    }
    let Some(named) = cards_db.printing_named_by_line(&sc, num) else {
        return (Some("unknown".into()), None);
    };
    let same_card = if !named.oracle_id.is_empty() && !card.oracle_id.is_empty() {
        named.oracle_id == card.oracle_id
    } else {
        search_key(&named.name) == search_key(&card.name)
    };
    let label = if same_card { "same_card" } else { "other_card" };
    (Some(label.into()), Some(named))
}

fn build_ocr_confirm_facts(
    read: Option<&ParsedCardText>,
    card: &CardInfo,
    cards_db: &CardsDb,
    strip: &StripRead,
) -> OcrConfirmFacts {
    let (strip_names, strip_named) =
        line_names_vs_card(&strip.set_code, &strip.collector_number, card, cards_db);
    let Some(r) = read else {
        return OcrConfirmFacts {
            name_matches: false,
            line_names: None,
            name_of_other_line: false,
            strip_names,
        };
    };
    let name_matches = !r.name.is_empty() && names_match(&r.name, card);
    let eff_set = if r.is_token && !r.set_code.is_empty() {
        format!("t{}", r.set_code.to_ascii_lowercase())
    } else {
        r.set_code.clone()
    };
    let (line_names, line_named) = line_names_vs_card(&eff_set, &r.collector_number, card, cards_db);
    let mut name_of_other_line = false;
    if !r.name.is_empty() && !name_matches {
        for (kind, other) in [(&line_names, &line_named), (&strip_names, &strip_named)] {
            if kind.as_deref() == Some("other_card") {
                if let Some(o) = other {
                    if names_match(&r.name, o) {
                        name_of_other_line = true;
                    }
                }
            }
        }
    }
    OcrConfirmFacts {
        name_matches,
        line_names,
        name_of_other_line,
        strip_names,
    }
}

/// The printing a full-card read CONFIRMS, or None: the card then goes to review under the name read
/// (legacy `confirmed_card` / `search_card_exact`: every confirmed read needs its collector number).
///   1. the set + number printed on the card, when the name read is that card's;
///   2. otherwise the name read with that number, when exactly one printing has both.
/// A name alone, a name with a set but no number, or a number several printings of the card share is
/// NOT a printing: taking the first printing of the name added Stegron SPM 95 as MSC 810, Thorin's Last
/// Stand HOB 28 as HOB 209 (measured 2026-12-19 on 400 collection photos: 11 wrong printings, all here).
pub(crate) fn resolve_ocr_card(p: &ParsedCardText, cards_db: &CardsDb) -> Option<CardInfo> {
    if p.name.trim().is_empty() || p.collector_number.trim().is_empty() {
        return None;
    }
    let lookup_set = if p.is_token && !p.set_code.is_empty() {
        format!("T{}", p.set_code)
    } else {
        p.set_code.clone()
    };
    if !lookup_set.is_empty() {
        if let Some(card) = cards_db.printing_named_by_line(&lookup_set, &p.collector_number) {
            if names_match(&p.name, &card) {
                return Some(card);
            }
        }
    }
    let mut named: Vec<CardInfo> = cards_db
        .printings_numbered(&p.collector_number)
        .into_iter()
        .filter(|c| names_match(&p.name, c))
        .collect();
    if named.len() == 1 {
        named.pop()
    } else {
        None
    }
}

struct PictureCheckVerdict {
    verdict: &'static str,
    same_card: bool,
}

fn check_against_picture(
    idx: &ImageIndex,
    search: &OrientationSearch,
    resolved: &CardInfo,
    cards_db: &CardsDb,
) -> Option<PictureCheckVerdict> {
    let best = search.candidates.first()?;
    let resolved_sim = idx.similarity_for(&resolved.id, &search.hash_upright, &search.hash_turned)?;
    let gap = best.similarity - resolved_sim;
    let verdict = if gap < AGREE_BELOW {
        "agree"
    } else if gap >= DISAGREE_FROM {
        "disagree"
    } else {
        "weak"
    };
    let same_card = if verdict == "disagree" {
        if let Some(best_card) = cards_db.get_by_id(&best.id) {
            if !best_card.oracle_id.is_empty() && !resolved.oracle_id.is_empty() {
                best_card.oracle_id == resolved.oracle_id
            } else {
                search_key(&best_card.name) == search_key(&resolved.name)
            }
        } else {
            false
        }
    } else {
        false
    };
    Some(PictureCheckVerdict { verdict, same_card })
}

fn round4(v: f64) -> f64 {
    (v * 10000.0).round() / 10000.0
}

#[cfg(test)]
mod ocr_read_tests {
    use super::*;

    fn catalog() -> (PathBuf, CardsDb) {
        let dir = std::env::temp_dir().join(format!("ocr-read-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cards_database.db");
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE cards (id TEXT PRIMARY KEY, name TEXT NOT NULL, flavor_name TEXT, set_code TEXT, set_name TEXT,
                collector_number TEXT, rarity TEXT, price_usd REAL, price_usd_foil REAL, price_usd_etched REAL, price REAL,
                price_foil REAL, price_etched REAL, image_uri TEXT, oracle_text TEXT, type_line TEXT, colors TEXT,
                mana_cost TEXT, color_identity TEXT, cmc REAL, released_at TEXT);
             INSERT INTO cards (id, name, set_code, collector_number) VALUES
               ('spm-95', 'Stegron the Dinosaur Man', 'spm', '95'),
               ('msc-810', 'Stegron the Dinosaur Man', 'msc', '810'),
               ('hob-28', 'Thorin''s Last Stand', 'hob', '28'),
               ('hob-209', 'Thorin''s Last Stand', 'hob', '209'),
               ('hob-29', 'An Unexpected Party // At the Door', 'hob', '29'),
               ('pw26-14', 'An Unexpected Party // At the Door', 'pw26', '14'),
               ('trk-88', 'Vulcan Mind-Meld', 'trk', '88'),
               ('trk-579', 'Vulcan', 'trk', '579'),
               ('m10-33', 'Solemn Offering', 'm10', '33'),
               ('m15-33', 'Solemn Offering', 'm15', '33');",
        )
        .unwrap();
        (dir, CardsDb::new(path))
    }

    fn read(name: &str, set: &str, number: &str) -> ParsedCardText {
        ParsedCardText { name: name.into(), set_code: set.into(), collector_number: number.into(), foil: "unknown".into(), is_token: false }
    }

    #[test]
    fn a_full_card_read_names_a_printing_only_with_its_collector_number() {
        let (dir, db) = catalog();
        let id = |p: ParsedCardText| resolve_ocr_card(&p, &db).map(|c| c.id);
        // set + number with the name read: that printing
        assert_eq!(id(read("Stegron the Dinosaur Man", "SPM", "0095")).as_deref(), Some("spm-95"));
        // a misread set ("HOD"), the name and the number still name one printing
        assert_eq!(id(read("An Unexpected Party", "HOD", "0029")).as_deref(), Some("hob-29"));
        // a name alone, or a name and a set without a number, is no printing: review
        assert_eq!(id(read("Stegron the Dinosaur Man", "", "")), None);
        assert_eq!(id(read("Thorin's Last Stand", "HOB", "")), None);
        // the year read as the number: no printing has it
        assert_eq!(id(read("Thorin's Last Stand", "", "2026")), None);
        // the set + number belong to another card and no "Vulcan" has that number: not "Vulcan" TRK 579
        assert_eq!(id(read("Vulcan", "TRK", "0088")), None);
        // a number two printings of the card share, and no set to choose: review
        assert_eq!(id(read("Solemn Offering", "", "33")), None);
        // no name read: the line alone does not confirm the card
        assert_eq!(id(read("", "SPM", "95")), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn specialize_foil_finish_maps_surge_and_etched_only() {
        let mk = |finishes: &[&str], treatments: &[&str]| CardInfo {
            id: "x".into(), name: "Sol Ring".into(), flavor_name: String::new(),
            set_code: "tmc".into(), set_name: "TMC".into(),
            collector_number: "59".into(), rarity: "uncommon".into(), price_usd: Some(2.0),
            price_usd_foil: Some(25.0), price_usd_etched: None, price_eur: None, price_eur_foil: None,
            image_uri: String::new(), back_image_uri: String::new(),
            oracle_text: String::new(), type_line: String::new(),
            colors: "[]".into(), color_identity: "[]".into(), cmc: Some(1.0), mana_cost: "{1}".into(),
            oracle_id: String::new(), frame: "2015".into(), border_color: "black".into(),
            released_at: String::new(),
            finishes: finishes.iter().map(|s| s.to_string()).collect(),
            games: vec![], legalities: HashMap::new(),
            treatments: treatments.iter().map(|s| s.to_string()).collect(),
        };
        let surge_dual = mk(&["nonfoil", "foil"], &["Surge Foil"]);
        assert_eq!(specialize_foil_finish(&surge_dual, "foil"), "surge");
        assert_eq!(specialize_foil_finish(&surge_dual, "regular"), "regular");
        assert_eq!(specialize_foil_finish(&surge_dual, "unknown"), "unknown");

        let etched_only = mk(&["etched"], &["Etched"]);
        assert_eq!(specialize_foil_finish(&etched_only, "foil"), "etched");

        let normal_dual = mk(&["nonfoil", "foil"], &[]);
        assert_eq!(specialize_foil_finish(&normal_dual, "foil"), "foil");
    }
}

/// Maps generic `"foil"` from the marker/network decision to `"surge"` when the printing's
/// Scryfall promo_types mark it as a Surge Foil (Scryfall stores Surge Foils as `"foil"` in
/// `finishes` + `"surgefoil"` in `promo_types`), or `"etched"` when a printing is etched-only.
fn specialize_foil_finish(card: &CardInfo, finish: &str) -> String {
    if finish == "foil" {
        if card.treatments.iter().any(|t| t == "Surge Foil") {
            return "surge".into();
        }
        if !card.finishes.iter().any(|f| f == "foil")
            && card.finishes.iter().any(|f| f == "etched")
        {
            return "etched".into();
        }
    }
    finish.to_string()
}
