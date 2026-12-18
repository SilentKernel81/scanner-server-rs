//! MTG Format Legality Engine (Section C).
//! Validates deck size, sideboard cap, copy limits (4-of vs singleton, basic lands & "any number" rules),
//! Commander / Brawl color identity, and per-format banned / restricted status from Scryfall `legalities`.

use crate::cards_db::CardInfo;
use crate::collection_db::DeckCardItem;
use serde::Serialize;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Serialize)]
pub struct DeckLegalityReport {
    pub format: String,
    pub legal: bool,
    pub main_count: i64,
    pub commander_count: i64,
    pub side_count: i64,
    pub issues: Vec<String>,
    pub warnings: Vec<String>,
}

pub fn is_basic_land(type_line: &str, name: &str) -> bool {
    let tl = type_line.to_ascii_lowercase();
    if tl.contains("basic") && tl.contains("land") {
        return true;
    }
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "plains"
            | "island"
            | "swamp"
            | "mountain"
            | "forest"
            | "wastes"
            | "snow-covered plains"
            | "snow-covered island"
            | "snow-covered swamp"
            | "snow-covered mountain"
            | "snow-covered forest"
            | "snow-covered wastes"
    )
}

fn allows_any_number(oracle_text: &str) -> bool {
    let lo = oracle_text.to_ascii_lowercase();
    lo.contains("a deck can have any number of cards named")
}

fn max_copies_override(oracle_text: &str) -> Option<i64> {
    let lo = oracle_text.to_ascii_lowercase();
    if lo.contains("a deck can have up to seven cards named") {
        return Some(7);
    }
    if lo.contains("a deck can have up to nine cards named") {
        return Some(9);
    }
    None
}

fn parse_color_set(raw: &str) -> HashSet<char> {
    raw.chars()
        .filter(|c| matches!(c, 'W' | 'U' | 'B' | 'R' | 'G'))
        .collect()
}

/// Formats with a commander: their side board is a list of cards being considered, not played.
pub fn is_commander_format(format: &str) -> bool {
    matches!(
        format.trim().to_ascii_lowercase().as_str(),
        "commander" | "edh" | "brawl" | "standardbrawl" | "historicbrawl" | "oathbreaker"
    )
}

pub fn check_deck_legality(
    format_raw: &str,
    cards: &[DeckCardItem],
    catalog_by_id: &HashMap<String, CardInfo>,
    catalog_by_name: &HashMap<String, CardInfo>,
) -> DeckLegalityReport {
    let fmt = format_raw.trim().to_ascii_lowercase();
    let scryfall_key = match fmt.as_str() {
        "edh" | "commander" => "commander",
        "standardbrawl" | "brawl" => "brawl",
        "historicbrawl" => "brawl",
        "standard" => "standard",
        "pioneer" => "pioneer",
        "modern" => "modern",
        "legacy" => "legacy",
        "vintage" => "vintage",
        "pauper" => "pauper",
        "historic" => "historic",
        "timeless" => "timeless",
        "alchemy" => "alchemy",
        "oathbreaker" => "oathbreaker",
        _ => fmt.as_str(),
    };
    let is_commander = matches!(scryfall_key, "commander" | "brawl" | "oathbreaker");
    let is_singleton = is_commander;

    let mut main_count = 0i64;
    let mut commander_count = 0i64;
    let mut side_count = 0i64;
    let mut issues = Vec::new();
    let mut warnings = Vec::new();

    let mut total_by_name: HashMap<String, i64> = HashMap::new();
    let mut commander_ci: HashSet<char> = HashSet::new();

    let lookup = |c: &DeckCardItem| -> Option<&CardInfo> {
        c.card_id
            .as_ref()
            .and_then(|id| catalog_by_id.get(id))
            .or_else(|| catalog_by_name.get(&c.card_name.to_ascii_lowercase()))
    };

    // A commander deck's side board holds cards being considered: not part of the deck, so
    // neither counted nor checked (legacy's "considering" list)
    let considered = |c: &DeckCardItem| is_commander && c.board == "side";
    for c in cards {
        match c.board.as_str() {
            "commander" => {
                commander_count += c.quantity;
                if let Some(info) = lookup(c) {
                    commander_ci.extend(parse_color_set(&info.color_identity));
                } else if let Some(ref ci) = c.color_identity {
                    commander_ci.extend(parse_color_set(ci));
                }
            }
            "side" => side_count += c.quantity,
            _ => main_count += c.quantity,
        }
        if considered(c) {
            continue;
        }
        *total_by_name
            .entry(c.card_name.to_ascii_lowercase())
            .or_insert(0) += c.quantity;
    }

    // 1. Deck size checks
    let total_main = main_count + commander_count;
    match scryfall_key {
        "commander" => {
            if commander_count == 0 {
                issues.push("Commander deck needs a commander in the Commander board".into());
            } else if commander_count > 2 {
                issues.push(format!("Too many commanders ({commander_count}; max 2 with Partner)"));
            }
            if total_main != 100 {
                issues.push(format!("Commander deck must be exactly 100 cards (currently {total_main})"));
            }
            if side_count > 0 {
                warnings.push(format!("{side_count} card(s) in the side board are being considered: not part of the deck"));
            }
        }
        "brawl" => {
            if commander_count == 0 {
                issues.push("Brawl deck needs a commander".into());
            }
            if total_main != 60 && total_main != 100 {
                issues.push(format!("Brawl deck must be 60 or 100 cards (currently {total_main})"));
            }
        }
        "standard" | "pioneer" | "modern" | "legacy" | "vintage" | "pauper" | "historic" | "timeless" | "alchemy" => {
            if main_count < 60 {
                issues.push(format!("Mainboard must have at least 60 cards (currently {main_count})"));
            }
            if side_count > 15 {
                issues.push(format!("Sideboard cannot exceed 15 cards (currently {side_count})"));
            }
        }
        _ => {}
    }

    // 2. Per-card copy limits, color identity & banned/restricted checks
    let mut checked_names: HashSet<String> = HashSet::new();
    for c in cards.iter().filter(|c| !considered(c)) {
        let low = c.card_name.to_ascii_lowercase();
        if !checked_names.insert(low.clone()) {
            continue;
        }
        let info = lookup(c);
        let type_line = info
            .map(|i| i.type_line.as_str())
            .or(c.type_line.as_deref())
            .unwrap_or("");
        let oracle = info
            .map(|i| i.oracle_text.as_str())
            .or(c.oracle_text.as_deref())
            .unwrap_or("");
        let total_qty = total_by_name.get(&low).copied().unwrap_or(c.quantity);

        let unlimited = is_basic_land(type_line, &c.card_name) || allows_any_number(oracle);
        if !unlimited {
            let limit = max_copies_override(oracle).unwrap_or(if is_singleton { 1 } else { 4 });
            if total_qty > limit {
                issues.push(format!(
                    "Too many copies of {} ({total_qty}; max {limit} in {})",
                    c.card_name, scryfall_key
                ));
            }
        }

        // Commander color identity check
        if is_commander && commander_count > 0 && c.board != "commander" {
            let card_ci = info
                .map(|i| parse_color_set(&i.color_identity))
                .or_else(|| c.color_identity.as_deref().map(parse_color_set))
                .unwrap_or_default();
            let outside: Vec<char> = card_ci
                .into_iter()
                .filter(|ch| !commander_ci.contains(ch))
                .collect();
            if !outside.is_empty() {
                let bad: String = outside.into_iter().collect();
                issues.push(format!(
                    "{} has color identity ({bad}) outside commander's identity",
                    c.card_name
                ));
            }
        }

        // Scryfall format legality check
        if let Some(info) = info {
            if let Some(status) = info.legalities.get(scryfall_key) {
                match status.as_str() {
                    "legal" => {}
                    "restricted" => {
                        if total_qty > 1 {
                            issues.push(format!(
                                "{} is restricted to 1 copy in {} (have {total_qty})",
                                c.card_name, scryfall_key
                            ));
                        }
                    }
                    "banned" => {
                        issues.push(format!("{} is banned in {}", c.card_name, scryfall_key));
                    }
                    "not_legal" => {
                        issues.push(format!("{} is not legal in {}", c.card_name, scryfall_key));
                    }
                    _ => {}
                }
            }
        }
    }

    DeckLegalityReport {
        format: scryfall_key.to_string(),
        legal: issues.is_empty(),
        main_count,
        commander_count,
        side_count,
        issues,
        warnings,
    }
}
