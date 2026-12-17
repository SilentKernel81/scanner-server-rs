//! Pure Rule A2 decision engine, guards, finish decision, and pre-modern tie-breaking.
//! Faithful 1:1 Rust port of `src/card_scanner/core/reading/decide.py`.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub const AGREE_BELOW: f64 = 0.02;
pub const IMAGE_LEAD: f64 = 0.05;
pub const FINISH_SURE: f64 = 0.9;
pub const IMAGE_MIN_SIMILARITY: f64 = 0.5;
pub const STRONG_MIN_SIMILARITY: f64 = 0.30;
pub const LEAD_WAIVES_NAME: f64 = 0.10;

pub const PREMODERN_FRAMES: &[&str] = &["1993", "1997", "2003"];
pub const TIE_MIN_SIMILARITY: f64 = IMAGE_MIN_SIMILARITY;
pub const TIE_WINDOW: f64 = 0.06;
pub const SHIELD_MIN_SCORE: f64 = 0.50;
pub const SHIELD_MIN_LEAD: f64 = 0.12;
pub const SHIELD_SAME_SYMBOL_MAX: f64 = 0.72;

// Guard refusal names (exact strings matching Python & test fixtures)
pub const IMAGE_ALONE_OFF: &str = "image_alone_off";
pub const INDEX_INCOMPLETE: &str = "index_incomplete";
pub const CARD_NOT_IN_DATA: &str = "card_not_in_data";
pub const BELOW_IMAGE_FLOOR: &str = "below_image_floor";
pub const BELOW_STRONG_FLOOR: &str = "below_strong_floor";
pub const STRIP_NAMES_UNINDEXED: &str = "strip_names_unindexed";
pub const STRIP_NAMES_UNKNOWN: &str = "strip_names_unknown";
pub const OCR_DID_NOT_CONFIRM: &str = "ocr_did_not_confirm";

fn null_to_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PictureCandidate {
    pub id: String,
    pub similarity: f64,
    #[serde(default, deserialize_with = "null_to_default")]
    pub set: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub number: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub frame: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub oracle_id: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub border_color: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct StripEvidence {
    #[serde(default, deserialize_with = "null_to_default")]
    pub number: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub set: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrintingDecision {
    /// "strong" | "image" | "tiebreak" | "review"
    pub path: String,
    pub printing_id: Option<String>,
    pub similarity: Option<f64>,
    pub lead: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FinishDecision {
    /// "foil" | "regular" | "unknown"
    pub finish: String,
    /// "printing" | "symbol" | "network" | "conflict" | "none"
    pub source: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct AcceptFacts {
    #[serde(default)]
    pub accept_image_alone: bool,
    pub index_covers: Option<bool>,
    #[serde(default)]
    pub in_data: bool,
    pub strip_names: Option<String>,
    #[serde(default)]
    pub ocr_on: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcceptResult {
    pub accepted: bool,
    pub refused: Option<String>,
    pub needs_ocr: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct OcrConfirmFacts {
    #[serde(default)]
    pub name_matches: bool,
    pub line_names: Option<String>,
    #[serde(default)]
    pub name_of_other_line: bool,
    pub strip_names: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrConfirmResult {
    pub accepted: bool,
    pub refused: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PremodernTiebreakFacts {
    #[serde(default, deserialize_with = "null_to_default")]
    pub border: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub bottom_number: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub shields: HashMap<String, f64>,
    pub shield_pair_max: Option<f64>,
    #[serde(default, deserialize_with = "null_to_default")]
    pub no_symbol_in_pool: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TiebreakDecision {
    pub path: String,
    pub printing_id: Option<String>,
    pub similarity: Option<f64>,
    pub lead: Option<f64>,
    pub source: String,
    pub reason: Option<String>,
    pub pool_size: usize,
    pub shield_score: Option<f64>,
    pub shield_lead: Option<f64>,
}

/// Strip leading zeros: `"0172"` -> `"172"`, `"0"` -> `"0"`.
pub fn plain_number(number: &str) -> String {
    let t = number.trim().trim_start_matches('0');
    if t.is_empty() {
        "0".to_string()
    } else {
        t.to_string()
    }
}

/// Strip reprint prefix (`"SOK-27"` -> `"27"`) and trailing symbols (`"38★"` -> `"38"`).
pub fn premodern_printed_number(number: &str) -> String {
    let mut raw = number.trim();
    if let Some((_, right)) = raw.rsplit_once('-') {
        raw = right.trim();
    }
    let mut s = raw.to_string();
    while s.chars().last().is_some_and(|c| !c.is_alphanumeric()) {
        s.pop();
    }
    if s.is_empty() {
        String::new()
    } else {
        plain_number(&s).to_ascii_lowercase()
    }
}

/// Rule A2 (`decide.decide_printing`).
pub fn decide_printing(
    candidates: &[PictureCandidate],
    strip: Option<&StripEvidence>,
    agree_below: f64,
    image_lead: f64,
) -> PrintingDecision {
    if candidates.is_empty() {
        return PrintingDecision {
            path: "review".into(),
            printing_id: None,
            similarity: None,
            lead: None,
        };
    }
    let best = candidates[0].similarity;
    let lead = (candidates.len() > 1).then(|| best - candidates[1].similarity);
    let number = strip.map(|s| s.number.as_str()).unwrap_or("");
    let set_code = strip.map(|s| s.set.as_str()).unwrap_or("");

    if !number.is_empty() && !set_code.is_empty() {
        let norm_number = plain_number(number).to_ascii_lowercase();
        for cand in candidates {
            let raw_cand = cand.number.trim();
            if !raw_cand.is_empty()
                && plain_number(raw_cand).to_ascii_lowercase() == norm_number
                && cand.set.to_ascii_lowercase() == set_code
            {
                if best - cand.similarity < agree_below {
                    return PrintingDecision {
                        path: "strong".into(),
                        printing_id: Some(cand.id.clone()),
                        similarity: Some(cand.similarity),
                        lead,
                    };
                }
                break; // named candidate disagrees visually -> strip not believed
            }
        }
    }

    if let Some(l) = lead {
        if l >= image_lead {
            return PrintingDecision {
                path: "image".into(),
                printing_id: Some(candidates[0].id.clone()),
                similarity: Some(best),
                lead,
            };
        }
    }
    PrintingDecision {
        path: "review".into(),
        printing_id: None,
        similarity: None,
        lead,
    }
}

/// Finish decision (`decide.decide_finish`).
pub fn decide_finish(
    finishes: &[String],
    symbol: &str,
    net: Option<f64>,
    sure: f64,
) -> FinishDecision {
    let has_foil = finishes.iter().any(|f| f == "foil" || f == "etched");
    let has_nonfoil = finishes.iter().any(|f| f == "nonfoil");
    if has_foil && !has_nonfoil {
        return FinishDecision {
            finish: "foil".into(),
            source: "printing".into(),
        };
    }
    if has_nonfoil && !has_foil {
        return FinishDecision {
            finish: "regular".into(),
            source: "printing".into(),
        };
    }
    if symbol == "foil" || symbol == "non-foil" {
        if let Some(p) = net {
            let contradicts = if symbol == "foil" {
                p <= 1.0 - sure
            } else {
                p >= sure
            };
            if contradicts {
                return FinishDecision {
                    finish: "unknown".into(),
                    source: "conflict".into(),
                };
            }
        }
        return FinishDecision {
            finish: if symbol == "foil" { "foil" } else { "regular" }.into(),
            source: "symbol".into(),
        };
    }
    if let Some(p) = net {
        if p >= sure {
            return FinishDecision {
                finish: "foil".into(),
                source: "network".into(),
            };
        }
        if p <= 1.0 - sure {
            return FinishDecision {
                finish: "regular".into(),
                source: "network".into(),
            };
        }
    }
    FinishDecision {
        finish: "unknown".into(),
        source: "none".into(),
    }
}

/// Guards (`decide.accept_printing`).
pub fn accept_printing(
    decision: &PrintingDecision,
    facts: &AcceptFacts,
    image_min_similarity: f64,
    strong_min_similarity: f64,
) -> AcceptResult {
    let path = decision.path.as_str();
    if !matches!(path, "strong" | "image" | "tiebreak") {
        return AcceptResult {
            accepted: false,
            refused: None,
            needs_ocr: false,
        };
    }
    let alone = matches!(path, "image" | "tiebreak");
    let refuse = |g: &str| AcceptResult {
        accepted: false,
        refused: Some(g.to_string()),
        needs_ocr: false,
    };

    if alone && !facts.accept_image_alone {
        return refuse(IMAGE_ALONE_OFF);
    }
    if alone && facts.index_covers != Some(true) {
        return refuse(INDEX_INCOMPLETE);
    }
    if !facts.in_data {
        return refuse(CARD_NOT_IN_DATA);
    }
    let sim = decision.similarity.unwrap_or(-1.0);
    let floor = if alone {
        image_min_similarity
    } else {
        strong_min_similarity
    };
    if sim < floor {
        return refuse(if alone {
            BELOW_IMAGE_FLOOR
        } else {
            BELOW_STRONG_FLOOR
        });
    }
    if alone {
        match facts.strip_names.as_deref() {
            Some("unindexed") | Some("lookup_failed") => return refuse(STRIP_NAMES_UNINDEXED),
            Some("unknown") => return refuse(STRIP_NAMES_UNKNOWN),
            _ => {}
        }
    }
    let needs_ocr = alone && facts.ocr_on;
    AcceptResult {
        accepted: !needs_ocr,
        refused: None,
        needs_ocr,
    }
}

/// Full-card OCR confirmation of a picture-alone decision (`decide.confirm_by_ocr`).
pub fn confirm_by_ocr(
    ocr: &OcrConfirmFacts,
    lead: Option<f64>,
    lead_waives_name: f64,
) -> OcrConfirmResult {
    if ocr.strip_names.as_deref() == Some("same_card") {
        return OcrConfirmResult {
            accepted: false,
            refused: Some(OCR_DID_NOT_CONFIRM.into()),
        };
    }
    if !ocr.name_matches && ocr.name_of_other_line {
        return OcrConfirmResult {
            accepted: false,
            refused: Some(OCR_DID_NOT_CONFIRM.into()),
        };
    }
    let name_ok = ocr.name_matches
        || lead.is_some_and(|l| l >= lead_waives_name)
        || ocr.line_names.as_deref() == Some("chosen");
    let line_ok = matches!(
        ocr.line_names.as_deref(),
        None | Some("chosen") | Some("other_card")
    );
    if name_ok && line_ok {
        OcrConfirmResult {
            accepted: true,
            refused: None,
        }
    } else {
        OcrConfirmResult {
            accepted: false,
            refused: Some(OCR_DID_NOT_CONFIRM.into()),
        }
    }
}

/// Eligible tied pre-modern same-card pool (`decide.premodern_tie_pool`).
pub fn premodern_tie_pool(candidates: &[PictureCandidate]) -> Result<Vec<PictureCandidate>, &'static str> {
    if candidates.len() < 2 {
        return Err("too_few_candidates");
    }
    let best_sim = candidates[0].similarity;
    let lead = best_sim - candidates[1].similarity;
    if best_sim < TIE_MIN_SIMILARITY {
        return Err("below_similarity_floor");
    }
    if lead >= IMAGE_LEAD {
        return Err("not_tied");
    }
    let pool: Vec<PictureCandidate> = candidates
        .iter()
        .filter(|c| best_sim - c.similarity <= TIE_WINDOW)
        .cloned()
        .collect();
    if pool.len() < 2 {
        return Err("not_tied");
    }
    if pool.iter().any(|c| !PREMODERN_FRAMES.contains(&c.frame.as_str())) {
        return Err("not_premodern");
    }
    let oracle_ids: HashSet<&str> = pool.iter().map(|c| c.oracle_id.as_str()).collect();
    if oracle_ids.len() != 1 || oracle_ids.contains("") {
        return Err("mixed_cards");
    }
    Ok(pool)
}

/// Pre-modern tie-breaking (`decide.decide_premodern_tie`).
pub fn decide_premodern_tie(
    candidates: &[PictureCandidate],
    tb: &PremodernTiebreakFacts,
) -> TiebreakDecision {
    let lead = (candidates.len() >= 2).then(|| candidates[0].similarity - candidates[1].similarity);
    let abstain = |reason: &str, pool_size: usize, ss: Option<f64>, sl: Option<f64>| TiebreakDecision {
        path: "review".into(),
        printing_id: None,
        similarity: None,
        lead,
        source: "none".into(),
        reason: Some(reason.into()),
        pool_size,
        shield_score: ss,
        shield_lead: sl,
    };

    let mut pool = match premodern_tie_pool(candidates) {
        Ok(p) => p,
        Err(reason) => return abstain(reason, 0, None, None),
    };
    let initial_size = pool.len();
    let bottom_number = tb.bottom_number.trim();

    // 1. Border color narrowing only (never decides on border alone)
    let border = tb.border.to_ascii_lowercase();
    if matches!(border.as_str(), "white" | "black" | "gold")
        && pool.iter().all(|c| !c.border_color.is_empty())
    {
        let matching: Vec<PictureCandidate> = pool
            .iter()
            .filter(|c| c.border_color.eq_ignore_ascii_case(&border))
            .cloned()
            .collect();
        if matching.is_empty() {
            return abstain("border_mismatch", initial_size, None, None);
        }
        if matching.len() < pool.len() {
            pool = matching;
            if pool.len() == 1 {
                let chosen = &pool[0];
                if bottom_number.is_empty() {
                    return abstain("border_only", initial_size, None, None);
                }
                if chosen.number.is_empty()
                    || premodern_printed_number(&chosen.number)
                        != plain_number(bottom_number).to_ascii_lowercase()
                {
                    return abstain("border_number_conflict", initial_size, None, None);
                }
                if chosen.similarity < TIE_MIN_SIMILARITY {
                    return abstain("below_similarity_floor", initial_size, None, None);
                }
                return TiebreakDecision {
                    path: "tiebreak".into(),
                    printing_id: Some(chosen.id.clone()),
                    similarity: Some(chosen.similarity),
                    lead,
                    source: "collector_number".into(),
                    reason: None,
                    pool_size: initial_size,
                    shield_score: None,
                    shield_lead: None,
                };
            }
        }
    }

    // 2. Pre-modern bottom collector number ('N/NNN') narrowing
    if !bottom_number.is_empty() {
        let norm = plain_number(bottom_number).to_ascii_lowercase();
        let matching: Vec<PictureCandidate> = pool
            .iter()
            .filter(|c| !c.number.is_empty() && premodern_printed_number(&c.number) == norm)
            .cloned()
            .collect();
        if matching.is_empty() {
            return abstain("number_mismatch", initial_size, None, None);
        }
        if matching.len() == 1 {
            let chosen = &matching[0];
            if chosen.similarity < TIE_MIN_SIMILARITY {
                return abstain("below_similarity_floor", initial_size, None, None);
            }
            if !tb.no_symbol_in_pool
                && tb.shield_pair_max.is_some_and(|pm| pm < SHIELD_SAME_SYMBOL_MAX)
                && pool.iter().all(|c| tb.shields.contains_key(&c.id))
            {
                let chosen_s = tb.shields[&chosen.id];
                let best_other_s = pool
                    .iter()
                    .filter(|c| c.id != chosen.id)
                    .map(|c| tb.shields[&c.id])
                    .fold(f64::NEG_INFINITY, f64::max);
                if best_other_s - chosen_s >= SHIELD_MIN_LEAD {
                    return abstain(
                        "number_shield_conflict",
                        initial_size,
                        Some(chosen_s),
                        Some(chosen_s - best_other_s),
                    );
                }
            }
            return TiebreakDecision {
                path: "tiebreak".into(),
                printing_id: Some(chosen.id.clone()),
                similarity: Some(chosen.similarity),
                lead,
                source: "collector_number".into(),
                reason: None,
                pool_size: initial_size,
                shield_score: None,
                shield_lead: None,
            };
        }
        if matching.len() < pool.len() {
            pool = matching;
        }
    }

    // 3. Set-symbol ("collection shield") matching
    if tb.no_symbol_in_pool {
        return abstain("no_symbol_set", initial_size, None, None);
    }
    if pool.iter().any(|c| !tb.shields.contains_key(&c.id)) {
        return abstain("missing_shields", initial_size, None, None);
    }
    pool.sort_by(|a, b| tb.shields[&b.id].total_cmp(&tb.shields[&a.id]));
    let winner = &pool[0];
    let runner_up = &pool[1];
    let win_score = tb.shields[&winner.id];
    let win_lead = win_score - tb.shields[&runner_up.id];

    if tb.shield_pair_max.is_none_or(|pm| pm >= SHIELD_SAME_SYMBOL_MAX) {
        return abstain("same_symbol", initial_size, Some(win_score), Some(win_lead));
    }
    if win_score < SHIELD_MIN_SCORE {
        return abstain("low_shield_score", initial_size, Some(win_score), Some(win_lead));
    }
    if win_lead < SHIELD_MIN_LEAD {
        return abstain("low_shield_lead", initial_size, Some(win_score), Some(win_lead));
    }
    if winner.similarity < TIE_MIN_SIMILARITY {
        return abstain("below_similarity_floor", initial_size, Some(win_score), Some(win_lead));
    }
    TiebreakDecision {
        path: "tiebreak".into(),
        printing_id: Some(winner.id.clone()),
        similarity: Some(winner.similarity),
        lead,
        source: "shield".into(),
        reason: None,
        pool_size: initial_size,
        shield_score: Some(win_score),
        shield_lead: Some(win_lead),
    }
}
