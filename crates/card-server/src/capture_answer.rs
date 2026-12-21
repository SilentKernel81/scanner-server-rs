//! The answer a station gets about one of its captures: what the upload returns, what
//! `GET /api/stations/{id}/captures/{n}` returns later, and what `station_captures` keeps.
//!
//! The Android app parses it (`ScannerServer.kt` `ServerOutcome.parse`): `status` must be one of
//! `added` / `review` / `pending` / `card_back`; anything else it shows as an error **and sends
//! the capture again**, so a settled answer is always one of the first three or `card_back`.
//! It reads `capture`, `sync_key`, `card{name,set,number,finish}`, `reason`,
//! `read{name,number,set,reader}` and `message`. The Rust station reads only `capture` and
//! `status`. The server's own fields (`identify`, `tray_item`, ...) ride along unchanged.

use crate::collection_db::{ReviewQueueItem, ScanTrayItem};
use crate::routes::scan::CaptureOutcome;
use serde_json::{json, Value};

/// The station-facing status for the pipeline's own status.
/// `staged` (in the scanned cards) and `added` (straight into the collection) are both "added"
/// for a station; `duplicate_skipped` is "review" with its reason (decision 8 of the porting
/// plan: an unknown status would make the phone send the same capture again forever).
pub fn station_status(internal: &str) -> &'static str {
    match internal {
        "staged" | "added" => "added",
        "card_back" => "card_back",
        _ => "review",
    }
}

fn card_of_tray(t: &ScanTrayItem) -> Value {
    json!({
        "name": t.card_name,
        "set": t.set_code.to_uppercase(),
        "number": t.card_number,
        "finish": t.finish,
    })
}

/// A reader's name in the words the Android app knows (`ServerOutcome.readerLabel`): it calls
/// anything else "AI (...)". The engine's own name stays in `identify`.
fn phone_reader(reader: &str) -> Value {
    match reader.trim() {
        "" => Value::Null,
        // The full-card OCR read it (legacy's name for that reader)
        "ocr" => json!("light-ocr"),
        // The collector line settled a tie between pictures
        "tiebreak" | "ft+strip" | "ft+tiebreak" => json!("picture+strip"),
        "ft" => json!("picture"),
        other => json!(other),
    }
}

fn read_of_review(r: &ReviewQueueItem) -> Value {
    json!({
        "name": r.ocr_name,
        "number": r.ocr_number,
        "set": r.ocr_set,
        "reader": phone_reader(&r.provider),
    })
}

/// The settled answer for a capture the pipeline read.
pub fn from_outcome(out: &CaptureOutcome, number: i64, sync_key: &str) -> Value {
    let status = station_status(out.status);
    let reader = out
        .identify_json
        .get("reader")
        .or_else(|| out.identify_json.get("provider"))
        .and_then(Value::as_str)
        .map(phone_reader)
        .unwrap_or(Value::Null);
    let mut answer = json!({
        "success": true,
        "capture": number,
        "sync_key": sync_key,
        "status": status,
        "internal_status": out.status,
        "capture_id": out.capture_id,
        "file": out.file,
        "identify": out.identify_json,
        "added": out.added,
        "tray_item": out.tray_item,
        "review_item": out.review_item,
        "tray_count": out.tray_count,
        "review_count": out.review_count,
    });
    match (status, &out.tray_item, &out.review_item) {
        ("added", Some(t), _) => {
            answer["card"] = card_of_tray(t);
            answer["read"] = json!({
                "name": t.card_name, "number": t.card_number, "set": t.set_code, "reader": reader,
            });
        }
        ("review", _, Some(r)) => {
            answer["reason"] = json!(r.reason);
            answer["read"] = read_of_review(r);
        }
        ("review", _, None) => {
            // duplicate_skipped: nothing is queued; say why
            let why = out
                .identify_json
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("duplicate scan - skipped, not added again");
            answer["reason"] = json!(why);
        }
        ("card_back", _, _) => {
            answer["message"] = json!("Card back: auto-capture stopped");
        }
        _ => {}
    }
    answer
}

/// The answer for a capture whose reading failed: not final (the station sends it again and it
/// is read again).
pub fn error(number: i64, sync_key: &str, message: &str) -> Value {
    json!({
        "success": false,
        "capture": number,
        "sync_key": sync_key,
        "status": "error",
        "message": message,
    })
}

/// While it is being read.
pub fn pending(number: i64) -> Value {
    json!({ "success": true, "capture": number, "status": "pending" })
}

/// A capture already read before a restart: its result rows are the answer (it is not read twice).
pub fn from_rows(
    tray: Option<&ScanTrayItem>,
    review: Option<&ReviewQueueItem>,
    number: i64,
    sync_key: &str,
) -> Option<Value> {
    if let Some(t) = tray {
        return Some(json!({
            "success": true,
            "capture": number,
            "sync_key": sync_key,
            "status": "added",
            "internal_status": if t.committed_inventory_id.is_some() { "added" } else { "staged" },
            "capture_id": t.capture_id,
            "card": card_of_tray(t),
            "read": { "name": t.card_name, "number": t.card_number, "set": t.set_code, "reader": phone_reader(&t.match_source) },
            "tray_item": t,
            "recovered": true,
        }));
    }
    review.map(|r| {
        json!({
            "success": true,
            "capture": number,
            "sync_key": sync_key,
            "status": "review",
            "internal_status": "review",
            "capture_id": r.capture_id,
            "reason": r.reason,
            "read": read_of_review(r),
            "review_item": r,
            "recovered": true,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tray(committed: Option<i64>) -> ScanTrayItem {
        ScanTrayItem {
            id: 7,
            capture_id: "cap-1".into(),
            station_id: "phone".into(),
            capture_file: "cap-1.jpg".into(),
            card_id: Some("c-bolt".into()),
            card_name: "Lightning Bolt".into(),
            set_name: "Mystical Archive".into(),
            set_code: "sta".into(),
            card_number: "42".into(),
            rarity: "rare".into(),
            type_line: "Instant".into(),
            mana_cost: "{R}".into(),
            price_usd: Some(2.5),
            quantity: 1,
            condition: "Near Mint".into(),
            finish: "foil".into(),
            match_source: "picture+strip".into(),
            committed_inventory_id: committed,
            image_uri: None,
            scanned_at: "2026-12-17 20:00:00".into(),
        }
    }

    fn outcome(status: &'static str, tray_item: Option<ScanTrayItem>, identify: Value) -> CaptureOutcome {
        CaptureOutcome {
            status,
            capture_id: "cap-1".into(),
            file: "cap-1.jpg".into(),
            identify_json: identify,
            added: None,
            tray_item,
            review_item: None,
            tray_count: 1,
            review_count: 0,
        }
    }

    /// What the Android app's `ServerOutcome.parse` reads for an added card.
    #[test]
    fn staged_and_direct_adds_are_added_for_the_phone() {
        for (internal, committed) in [("staged", None), ("added", Some(3))] {
            let a = from_outcome(
                &outcome(internal, Some(tray(committed)), json!({"reader": "picture+strip"})),
                5,
                "k5",
            );
            assert_eq!(a["status"], "added");
            assert_eq!(a["internal_status"], internal);
            assert_eq!(a["capture"], 5);
            assert_eq!(a["sync_key"], "k5");
            assert_eq!(
                a["card"],
                json!({"name": "Lightning Bolt", "set": "STA", "number": "42", "finish": "foil"})
            );
            assert_eq!(a["read"]["reader"], "picture+strip");
        }
    }

    /// Readers the phone doesn't know would show as "AI (...)": no AI read these.
    #[test]
    fn readers_are_named_in_the_phones_words() {
        for (engine, phone) in [("ocr", "light-ocr"), ("tiebreak", "picture+strip"), ("picture", "picture"), ("picture+strip", "picture+strip")] {
            assert_eq!(phone_reader(engine), json!(phone), "{engine}");
        }
        assert_eq!(phone_reader(""), Value::Null);
    }

    /// The phone sends anything it doesn't know again forever: a skipped duplicate is "review" with its reason.
    #[test]
    fn a_skipped_duplicate_is_review_with_its_reason() {
        let a = from_outcome(
            &outcome("duplicate_skipped", None, json!({"reason": "Duplicate scan of Lightning Bolt within 1.2s - skipped, not added again"})),
            6,
            "k6",
        );
        assert_eq!(a["status"], "review");
        assert!(a["reason"].as_str().unwrap().contains("skipped"));
        for s in ["staged", "added", "review", "card_back", "duplicate_skipped", "anything"] {
            assert!(["added", "review", "card_back"].contains(&station_status(s)));
        }
    }
}
