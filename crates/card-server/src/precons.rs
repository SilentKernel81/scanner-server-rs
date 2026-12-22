//! "What Can I Build?" Deck Ideas & Preconstructed Deck Matcher (Section C).
//! Matches both curated iconic MTG Precons/Archetypes AND optionally fetched MTGJSON preconstructed
//! decks (`https://mtgjson.com/api/v5/DeckList.json`, cached in `data/precons_cache.json`) against
//! a user's Paper or Arena collection, computing exact owned %, missing cost, and Arena wildcard needs.

use crate::cards_db::CardsDb;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreconCard {
    pub name: String,
    pub quantity: i64,
    #[serde(default = "default_main")]
    pub board: String,
}

fn default_main() -> String {
    "main".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreconDeckDef {
    pub id: String,
    pub name: String,
    pub format: String,
    pub set_code: String,
    pub release_date: String,
    pub colors: String,
    pub description: String,
    pub cards: Vec<PreconCard>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScoredPrecon {
    pub id: String,
    pub name: String,
    pub format: String,
    pub set_code: String,
    pub release_date: String,
    pub colors: String,
    pub description: String,
    pub total_cards: i64,
    pub owned_cards: i64,
    pub missing_cards: i64,
    pub owned_percent: f64,
    pub missing_value_usd: Option<f64>,
    pub missing_wildcards: HashMap<String, i64>,
    pub cover_image: Option<String>,
    pub cards: Vec<PreconCard>,
}

/// Built-in curated MTG Precon & popular archetype templates (always available offline)
/// plus any additional precons cached in `data/precons_cache.json`.
pub fn load_precon_catalog(data_dir: &Path) -> Vec<PreconDeckDef> {
    let mut list = builtin_precons();
    let cache_path = data_dir.join("precons_cache.json");
    if let Ok(raw) = std::fs::read_to_string(&cache_path) {
        if let Ok(extra) = serde_json::from_str::<Vec<PreconDeckDef>>(&raw) {
            let mut seen: std::collections::HashSet<String> =
                list.iter().map(|d| d.id.clone()).collect();
            for d in extra {
                if seen.insert(d.id.clone()) {
                    list.push(d);
                }
            }
        }
    }
    list
}

pub fn score_precons(
    catalog: &[PreconDeckDef],
    owned_by_name: &HashMap<String, i64>,
    cards_db: &CardsDb,
    is_arena: bool,
    format_filter: Option<&str>,
    query: Option<&str>,
) -> Vec<ScoredPrecon> {
    let fmt_f = format_filter
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "all")
        .map(str::to_ascii_lowercase);
    let q_f = query
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);

    let filtered: Vec<&PreconDeckDef> = catalog
        .iter()
        .filter(|d| {
            if let Some(ref f) = fmt_f {
                if !d.format.eq_ignore_ascii_case(f) {
                    return false;
                }
            }
            if let Some(ref q) = q_f {
                let hay = format!("{} {} {} {}", d.name, d.set_code, d.format, d.description)
                    .to_ascii_lowercase();
                if !hay.contains(q) {
                    return false;
                }
            }
            true
        })
        .collect();

    let all_names: Vec<String> = filtered
        .iter()
        .flat_map(|d| d.cards.iter().map(|c| c.name.clone()))
        .collect();
    let by_name = cards_db.lookup_by_names(&all_names);

    let mut out = Vec::with_capacity(filtered.len());
    for d in filtered {
        let mut total_cards = 0i64;
        let mut owned_cards = 0i64;
        let mut missing_val = 0.0f64;
        let mut wildcards: HashMap<String, i64> = HashMap::new();
        let mut cover_image = None;

        for c in &d.cards {
            total_cards += c.quantity;
            let low = c.name.to_ascii_lowercase();
            let have = owned_by_name.get(&low).copied().unwrap_or(0).min(c.quantity);
            owned_cards += have;
            let miss = (c.quantity - have).max(0);
            if let Some(info) = by_name.get(&low) {
                if c.board == "commander" && cover_image.is_none() && !info.image_uri.is_empty() {
                    cover_image = Some(CardsDb::art_crop_from_image(&info.image_uri));
                }
                if cover_image.is_none() && !info.image_uri.is_empty() {
                    cover_image = Some(CardsDb::art_crop_from_image(&info.image_uri));
                }
                if miss > 0 {
                    if is_arena {
                        let is_basic = info.type_line.to_ascii_lowercase().contains("basic")
                            && info.type_line.to_ascii_lowercase().contains("land");
                        if !is_basic && !info.rarity.is_empty() {
                            *wildcards.entry(info.rarity.to_ascii_lowercase()).or_insert(0) += miss;
                        }
                    } else if let Some(p) = info.price_usd {
                        missing_val += p * miss as f64;
                    }
                }
            }
        }
        let missing_cards = (total_cards - owned_cards).max(0);
        let pct = if total_cards > 0 {
            ((owned_cards as f64 / total_cards as f64) * 1000.0).round() / 10.0
        } else {
            0.0
        };
        out.push(ScoredPrecon {
            id: d.id.clone(),
            name: d.name.clone(),
            format: d.format.clone(),
            set_code: d.set_code.clone(),
            release_date: d.release_date.clone(),
            colors: d.colors.clone(),
            description: d.description.clone(),
            total_cards,
            owned_cards,
            missing_cards,
            owned_percent: pct,
            missing_value_usd: (!is_arena).then(|| (missing_val * 100.0).round() / 100.0),
            missing_wildcards: wildcards,
            cover_image,
            cards: d.cards.clone(),
        });
    }

    out.sort_by(|a, b| {
        b.owned_percent
            .total_cmp(&a.owned_percent)
            .then_with(|| b.owned_cards.cmp(&a.owned_cards))
    });
    out
}

fn c(name: &str, quantity: i64, board: &str) -> PreconCard {
    PreconCard {
        name: name.to_string(),
        quantity,
        board: board.to_string(),
    }
}

fn builtin_precons() -> Vec<PreconDeckDef> {
    vec![
        PreconDeckDef {
            id: "precon-ltr-riders-of-rohan".into(),
            name: "Riders of Rohan (LTR Commander)".into(),
            format: "commander".into(),
            set_code: "LTC".into(),
            release_date: "2023-06-23".into(),
            colors: "WUR".into(),
            description: "Jeskai Humans & Monarch aggro precon led by Eowyn, Shieldmaiden.".into(),
            cards: vec![
                c("Éowyn, Shieldmaiden", 1, "commander"),
                c("Sol Ring", 1, "main"),
                c("Arcane Signet", 1, "main"),
                c("Command Tower", 1, "main"),
                c("Swords to Plowshares", 1, "main"),
                c("Path to Exile", 1, "main"),
                c("Shared Animosity", 1, "main"),
                c("Vanquisher's Banner", 1, "main"),
                c("Herald's Horn", 1, "main"),
                c("Talisman of Conviction", 1, "main"),
                c("Talisman of Progress", 1, "main"),
                c("Thought Vessel", 1, "main"),
                c("Bastion Protector", 1, "main"),
                c("Frontline Medic", 1, "main"),
                c("Mentor of the Meek", 1, "main"),
                c("Thalia's Lieutenant", 1, "main"),
                c("Supreme Verdict", 1, "main"),
                c("Plains", 10, "main"),
                c("Island", 7, "main"),
                c("Mountain", 8, "main"),
            ],
        },
        PreconDeckDef {
            id: "precon-ltr-food-and-fellowship".into(),
            name: "Food and Fellowship (LTR Commander)".into(),
            format: "commander".into(),
            set_code: "LTC".into(),
            release_date: "2023-06-23".into(),
            colors: "WBG".into(),
            description: "Abzan Food & Lifegain synergies led by Frodo & Sam.".into(),
            cards: vec![
                c("Frodo, Adventurous Hobbit", 1, "commander"),
                c("Sam, Loyal Attendant", 1, "commander"),
                c("Sol Ring", 1, "main"),
                c("Arcane Signet", 1, "main"),
                c("Command Tower", 1, "main"),
                c("Swords to Plowshares", 1, "main"),
                c("Birds of Paradise", 1, "main"),
                c("Farseek", 1, "main"),
                c("Cultivate", 1, "main"),
                c("Night's Whisper", 1, "main"),
                c("Sanguine Bond", 1, "main"),
                c("Toxic Deluge", 1, "main"),
                c("Gilded Goose", 1, "main"),
                c("Tireless Provisioner", 1, "main"),
                c("Savvy Hunter", 1, "main"),
                c("Essence Warden", 1, "main"),
                c("Plains", 9, "main"),
                c("Swamp", 9, "main"),
                c("Forest", 10, "main"),
            ],
        },
        PreconDeckDef {
            id: "precon-lci-velociramptor".into(),
            name: "Veloci-ramp-tor (LCI Commander)".into(),
            format: "commander".into(),
            set_code: "LCC".into(),
            release_date: "2023-11-17".into(),
            colors: "WRG".into(),
            description: "Naya Dinosaurs & Discover ramp led by Pantlaza, Sun-Favored.".into(),
            cards: vec![
                c("Pantlaza, Sun-Favored", 1, "commander"),
                c("Sol Ring", 1, "main"),
                c("Arcane Signet", 1, "main"),
                c("Command Tower", 1, "main"),
                c("Cultivate", 1, "main"),
                c("Farseek", 1, "main"),
                c("Rampant Growth", 1, "main"),
                c("Path to Exile", 1, "main"),
                c("Akroma's Will", 1, "main"),
                c("Rhythm of the Wild", 1, "main"),
                c("Garruk's Uprising", 1, "main"),
                c("Etali, Primal Storm", 1, "main"),
                c("Zacama, Primal Calamity", 1, "main"),
                c("Regisaur Alpha", 1, "main"),
                c("Ripjaw Raptor", 1, "main"),
                c("Plains", 8, "main"),
                c("Mountain", 8, "main"),
                c("Forest", 12, "main"),
            ],
        },
        PreconDeckDef {
            id: "precon-blb-squirreled-away".into(),
            name: "Squirreled Away (BLB Commander)".into(),
            format: "commander".into(),
            set_code: "BLC".into(),
            release_date: "2024-08-02".into(),
            colors: "BG".into(),
            description: "Golgari Squirrel tokens & sacrifice led by Hazel of the Rootbloom.".into(),
            cards: vec![
                c("Hazel of the Rootbloom", 1, "commander"),
                c("Sol Ring", 1, "main"),
                c("Arcane Signet", 1, "main"),
                c("Command Tower", 1, "main"),
                c("Chatterfang, Squirrel General", 1, "main"),
                c("Toski, Bearer of Secrets", 1, "main"),
                c("Deep Forest Hermit", 1, "main"),
                c("Ravenous Squirrel", 1, "main"),
                c("Second Harvest", 1, "main"),
                c("Beastmaster Ascension", 1, "main"),
                c("Skullclamp", 1, "main"),
                c("Putrefy", 1, "main"),
                c("Cultivate", 1, "main"),
                c("Swamp", 12, "main"),
                c("Forest", 14, "main"),
            ],
        },
        PreconDeckDef {
            id: "archetype-std-mono-red-aggro".into(),
            name: "Mono-Red Aggro (Standard Archetype Template)".into(),
            format: "standard".into(),
            set_code: String::new(),
            release_date: "2025-01-01".into(),
            colors: "R".into(),
            description: "Built-in starter archetype shell (fast red prowess & burn core).".into(),
            cards: vec![
                c("Monastery Swiftspear", 4, "main"),
                c("Heartfire Hero", 4, "main"),
                c("Emberheart Challenger", 4, "main"),
                c("Slickshot Show-Off", 4, "main"),
                c("Monstrous Rage", 4, "main"),
                c("Burst Lightning", 4, "main"),
                c("Lightning Strike", 4, "main"),
                c("Shock", 4, "main"),
                c("Hired Claw", 4, "main"),
                c("Screaming Nemesis", 4, "main"),
                c("Mountain", 20, "main"),
            ],
        },
        PreconDeckDef {
            id: "archetype-pauper-burn".into(),
            name: "Mono-Red Burn (Pauper Archetype Template)".into(),
            format: "pauper".into(),
            set_code: String::new(),
            release_date: "2024-06-01".into(),
            colors: "R".into(),
            description: "Built-in starter archetype shell (classic Pauper red burn & pingers).".into(),
            cards: vec![
                c("Lightning Bolt", 4, "main"),
                c("Chain Lightning", 4, "main"),
                c("Lava Spike", 4, "main"),
                c("Rift Bolt", 4, "main"),
                c("Fireblast", 4, "main"),
                c("Kessig Flamebreather", 4, "main"),
                c("Thermo-Alchemist", 4, "main"),
                c("Reckless Impulse", 4, "main"),
                c("Wrenn's Resolve", 4, "main"),
                c("Voldaren Epicure", 4, "main"),
                c("Mountain", 20, "main"),
            ],
        },
        PreconDeckDef {
            id: "archetype-modern-burn".into(),
            name: "Boros Burn (Modern Archetype Template)".into(),
            format: "modern".into(),
            set_code: String::new(),
            release_date: "2024-06-14".into(),
            colors: "WR".into(),
            description: "Built-in starter archetype shell (Modern Boros Burn).".into(),
            cards: vec![
                c("Goblin Guide", 4, "main"),
                c("Monastery Swiftspear", 4, "main"),
                c("Eidolon of the Great Revel", 4, "main"),
                c("Lightning Bolt", 4, "main"),
                c("Lava Spike", 4, "main"),
                c("Rift Bolt", 4, "main"),
                c("Skewer the Critics", 4, "main"),
                c("Searing Blaze", 4, "main"),
                c("Boros Charm", 4, "main"),
                c("Lightning Helix", 4, "main"),
                c("Sacred Foundry", 4, "main"),
                c("Inspiring Vantage", 4, "main"),
                c("Sunbaked Canyon", 4, "main"),
                c("Mountain", 8, "main"),
            ],
        },
    ]
}
