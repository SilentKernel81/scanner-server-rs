//! Native Rust MCP tools wrapping `card-server`'s authenticated API.
//! Faithfully mirrors the legacy `mcp_server/tools.py` contract:
//! - Read-only by default; deck writes are only registered when `--allow-deck-writes` is passed.
//! - Every tool response is annotated with `prices_in` (`USD`, `EUR`, `unknown`, or Arena wildcards note).

use crate::api::{ApiError, ScannerApi};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// What this card-mcp may change: decks (`--allow-deck-writes`), the MTG Arena collection
/// (`--allow-arena-import`, from the exporter's files in `arena_folder`). Never the paper collection.
#[derive(Debug, Clone, Default)]
pub struct Access {
    pub deck_writes: bool,
    pub arena_import: bool,
    /// Where mtga-export writes its files; None: $MTGA_EXPORT_DIR, or the exporter's own default
    pub arena_folder: Option<PathBuf>,
}

impl From<bool> for Access {
    fn from(deck_writes: bool) -> Self {
        Access { deck_writes, ..Access::default() }
    }
}

/// mtga-export's output folder: $MTGA_EXPORT_DIR, else its default ~/Work/mtga/collection
pub fn default_arena_folder() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("MTGA_EXPORT_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(d));
    }
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Work").join("mtga").join("collection"))
}

const ARENA_COLLECTION_FILE: &str = "mtga_collection.json";
const ARENA_DECKS_FILE: &str = "mtga_decks.json";
const ARENA_FILE_MAX: u64 = 20 * 1024 * 1024;

const COMMANDER_FORMATS: &[&str] = &[
    "commander",
    "brawl",
    "standardbrawl",
    "oathbreaker",
    "duel",
    "paupercommander",
];

fn normalize_name(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = true;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    out.trim().to_string()
}

fn front_name(s: &str) -> String {
    normalize_name(s.split(" // ").next().unwrap_or(s))
}

fn err(msg: impl Into<String>) -> ApiError {
    ApiError {
        status: None,
        message: msg.into(),
    }
}

fn is_basic_land(type_line: &str) -> bool {
    type_line.contains("Basic") && type_line.contains("Land")
}

fn extract_ci_letters(s: &str) -> HashSet<char> {
    s.chars()
        .filter(|c| matches!(c.to_ascii_uppercase(), 'W' | 'U' | 'B' | 'R' | 'G'))
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

async fn with_currency(api: &ScannerApi, mut answer: Value) -> Value {
    if let Some(obj) = answer.as_object_mut() {
        let is_arena = obj.get("kind").and_then(Value::as_str) == Some("arena")
            || obj.get("collection").and_then(Value::as_str) == Some("arena")
            || obj
                .get("now")
                .and_then(|n| n.get("kind"))
                .and_then(Value::as_str)
                == Some("arena");
        let cur = if is_arena {
            "none: MTG Arena cards cost wildcards".to_string()
        } else {
            api.active_currency().await
        };
        obj.insert("prices_in".into(), Value::String(cur));
    }
    answer
}

pub fn instructions(access: &Access) -> String {
    let deck_clause = if access.deck_writes {
        "- You CAN change decks: create_deck, change_deck, rename_deck (never delete one; nothing else can be changed). \
         Show the user the change and get their yes first — run propose_deck_changes before a write."
    } else {
        "- You cannot change the decks either: tell the user to make changes on the Decks page."
    };
    let arena_clause = if access.arena_import {
        "- You CAN refresh the user's MTG Arena collection from their exporter's files (mtga-export): import_arena. \
         It replaces the whole Arena collection (never the paper one). Call it first without confirm to see what \
         would change, show that to the user, and only with their yes call it again with confirm=true."
    } else {
        "- You cannot import the MTG Arena collection: the user imports it on the Collection page (Import from Arena)."
    };
    format!(
        "You can look at the user's Magic: The Gathering decks and card collection (kept by their card scanner) \
         and help them build and improve decks from the cards they own.\n\
         - Start with list_decks, then get_deck for one deck. 'owned_quantity' is how many copies the user owns.\n\
         - Prefer cards the user owns; say when a suggestion would need buying and what it costs.\n\
         - suggest_for_deck gives the cards EDHREC sees played with a deck's commander, marking which the user owns.\n\
         - A card with also_in_decks is wanted by another of the user's decks: say so.\n\
         - propose_deck_changes checks a change (legality, color identity, copy limits, owned copies) without mutating anything.\n\
         - Every price is in the currency named in 'prices_in' (USD or EUR); 'unknown' means do not guess a currency.\n\
         - For MTG Arena (kind='arena' / collection='arena'), missing cards cost wildcards of their rarity, never money.\n\
         - You cannot change the user's paper card collection.\n\
         {arena_clause}\n\
         {deck_clause}"
    )
}

pub fn tool_definitions(access: &Access) -> Vec<Value> {
    let ro = json!({ "readOnlyHint": true, "destructiveHint": false, "openWorldHint": false });
    let wr_add = json!({ "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false });
    let wr_mod = json!({ "readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": false });

    let mut tools = vec![
        json!({
            "name": "list_decks",
            "description": "List every deck: id, name, format, kind (paper or arena), commanders, card count, owned count, and owned_percent.",
            "inputSchema": { "type": "object", "properties": {} },
            "annotations": ro
        }),
        json!({
            "name": "get_deck",
            "description": "Get a deck's cards grouped by board (commander, main, side) with owned counts, mana cost, type, rarity, price, legality issues, and totals. Pass deck name, commander name, or numeric id.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "deck": { "type": "string", "description": "Deck id, exact/partial name, or commander name" },
                    "with_card_text": { "type": "boolean", "description": "Include oracle rules text for each card (default false)" }
                },
                "required": ["deck"]
            },
            "annotations": ro
        }),
        json!({
            "name": "suggest_for_deck",
            "description": "Cards other players put in a deck with the same commander (EDHREC): how often (inclusion_percent), how specific (synergy), the copies the user owns, and whether another of their decks uses it. only_owned=true leaves out what the user does not own. Needs the internet on the server; the first call can take several seconds.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "deck": { "type": "string", "description": "Deck id, name, or commander" },
                    "only_owned": { "type": "boolean", "description": "true: leave out what the user does not own (default false; owned_only is taken too)" },
                    "per_category": { "type": "integer", "description": "Most cards per category (default 8)" }
                },
                "required": ["deck"]
            },
            "annotations": json!({ "readOnlyHint": true, "destructiveHint": false, "openWorldHint": true })
        }),
        json!({
            "name": "check_deck",
            "description": "Check a deck's format legality (deck size, copy limits, Commander color identity, banned/restricted cards) and missing-card totals.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "deck": { "type": "string", "description": "Deck id, name, or commander" }
                },
                "required": ["deck"]
            },
            "annotations": ro
        }),
        json!({
            "name": "missing_cards",
            "description": "List the cards of a deck that the user does not own enough copies of, along with estimated cost (paper) or wildcards needed (Arena).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "deck": { "type": "string", "description": "Deck id, name, or commander" }
                },
                "required": ["deck"]
            },
            "annotations": ro
        }),
        json!({
            "name": "what_can_i_build",
            "description": "Decks the user's collection could make. kind='commanders': legendary creatures they own, by how much of their popular deck they own. kind='precons': preconstructed decks by the share they own (format and query narrow them). collection='arena': counted in the MTG Arena collection. The commanders search asks other sites and can take minutes: it waits up to wait_seconds, then returns what it has (running=true means ask again for more).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["commanders", "precons"], "description": "What to rank (default 'commanders')" },
                    "collection": { "type": "string", "enum": ["paper", "arena"], "description": "The collection counted (default 'paper')" },
                    "wait_seconds": { "type": "integer", "description": "Commanders: how long to wait for the search (default 40)" },
                    "format": { "type": "string", "description": "Precons: a format (commander, standard, modern, pauper, or all)" },
                    "query": { "type": "string", "description": "Precons: part of a name" },
                    "limit": { "type": "integer", "description": "Max results to return (default 10)" }
                }
            },
            "annotations": json!({ "readOnlyHint": true, "destructiveHint": false, "openWorldHint": true })
        }),
        json!({
            "name": "propose_deck_changes",
            "description": "Dry-run adding and/or removing cards from a deck WITHOUT changing anything. Checks card existence, format legality, Commander color identity, copy limits, owned copies, and resulting deck size.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "deck": { "type": "string", "description": "Deck id, name, or commander" },
                    "add": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "name": { "type": "string" },
                                "quantity": { "type": "integer" },
                                "board": { "type": "string" }
                            },
                            "required": ["name"]
                        }
                    },
                    "remove": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "name": { "type": "string" },
                                "quantity": { "type": "integer" },
                                "board": { "type": "string" }
                            },
                            "required": ["name"]
                        }
                    }
                },
                "required": ["deck"]
            },
            "annotations": ro
        }),
        json!({
            "name": "search_collection",
            "description": "Search cards the user owns in their paper or MTG Arena collection by name, set, rarity, type, tag, location, or deck membership.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": { "type": "string" },
                    "set_code": { "type": "string" },
                    "rarity": { "type": "string" },
                    "card_type": { "type": "string" },
                    "tag": { "type": "string" },
                    "location": { "type": "string" },
                    "in_a_deck": { "type": "boolean" },
                    "limit": { "type": "integer" },
                    "collection": { "type": "string", "enum": ["paper", "arena"] }
                }
            },
            "annotations": ro
        }),
        json!({
            "name": "search_cards",
            "description": "Search every card of the card database, like the decks page: by part of the name, rules text (text='lifelink'), type line (card_type='Creature'), colour identity within letters (identity='GW'), colours it must include (colors='R'; 'C' = colourless), mana value (cmc; 7 = seven or more), rarity, legal in a format (deck_format='standard'), mana it can make (produces='G': mana creatures, rocks, lands), sort='popularity' (EDHREC's rank, the most played first); owned_only=true (the default) keeps the cards the user owns - in the paper collection or, collection='arena', in MTG Arena. 'owned' is the copies; when the card has them: 'power_toughness' (\"4/3\"), 'loyalty', 'produces' (mana letters), 'game_changer'. Only cards that can be played are offered, and only where the collection is: collection='arena' finds no paper-only card (Black Lotus), the paper one no Alchemy-only card. Pages of results: offset, and 'more' when there is another page. The tool to find candidates for a deck.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "collection": { "type": "string", "enum": ["paper", "arena"] },
                    "deck_format": { "type": "string" },
                    "owned_only": { "type": "boolean" },
                    "name": { "type": "string" },
                    "text": { "type": "string" },
                    "card_type": { "type": "string" },
                    "identity": { "type": "string", "description": "Colour identity within these letters, e.g. 'GW'" },
                    "colors": { "type": "string", "description": "Colours it must include, e.g. 'R'; 'C' colourless" },
                    "cmc": { "type": "number", "description": "Mana value (7 = seven or more)" },
                    "rarity": { "type": "string" },
                    "produces": { "type": "string", "description": "Mana letters it must make, e.g. 'G'" },
                    "sort": { "type": "string", "enum": ["name", "popularity"] },
                    "offset": { "type": "integer" },
                    "limit": { "type": "integer" },
                    "with_card_text": { "type": "boolean" }
                }
            },
            "annotations": ro
        }),
        json!({
            "name": "find_card",
            "description": "Show everything about one card: copies owned (printings, finishes, locations), decks using it, and Scryfall rules/type/mana info.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "collection": { "type": "string", "enum": ["paper", "arena"] }
                },
                "required": ["name"]
            },
            "annotations": ro
        }),
        json!({
            "name": "collection_summary",
            "description": "Summarize the user's paper or MTG Arena collection: card count, value, top sets, rarities, types, locations, or Arena wildcards/gold/gems.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "collection": { "type": "string", "enum": ["paper", "arena"] }
                }
            },
            "annotations": ro
        }),
        json!({
            "name": "find_spare_cards",
            "description": "Find tradable spare cards in the user's paper collection using presets: free (not in decks), extra1 (keep 1), extra4 (keep 4), buylist (with Card Kingdom buylist offers), or all.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "preset": { "type": "string", "enum": ["free", "extra1", "extra4", "buylist", "all"] },
                    "q": { "type": "string" },
                    "min_price": { "type": "number" },
                    "location": { "type": "string" },
                    "sort": { "type": "string", "enum": ["value", "price", "buylist", "qty", "name"] },
                    "limit": { "type": "integer" }
                }
            },
            "annotations": ro
        }),
    ];

    if access.arena_import {
        tools.push(json!({
            "name": "import_arena",
            "description": "WRITES, MTG Arena only: replace the user's MTG Arena collection (cards, wildcards, gold, gems) with the latest export of their exporter, mtga-export (mtga_collection.json in its folder). The paper collection and paper decks are never touched. Without confirm=true nothing changes: the answer compares the file with what is imported now (export dates, cards, wildcards). Show that to the user and get their yes, then call again with confirm=true. An export older than the one imported now is refused unless allow_older=true. with_decks=true also replaces EVERY Arena deck with the export's decks (mtga_decks.json), including Arena decks made here: name those to the user first.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "folder": { "type": "string", "description": "The exporter's folder; default: where mtga-export writes" },
                    "with_decks": { "type": "boolean", "description": "Also replace every Arena deck with the export's (default false)" },
                    "confirm": { "type": "boolean", "description": "true: import (after the user's yes); false or missing: only compare" },
                    "allow_older": { "type": "boolean" }
                }
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "idempotentHint": true, "openWorldHint": false }
        }));
    }

    if access.deck_writes {
        tools.push(json!({
            "name": "create_deck",
            "description": "WRITES: Create a new deck and populate its cards. Refused if there are legality issues unless allow_problems=true.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "deck_format": { "type": "string" },
                    "kind": { "type": "string", "enum": ["paper", "arena"] },
                    "commander": { "type": "string" },
                    "cards": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "name": { "type": "string" },
                                "quantity": { "type": "integer" },
                                "board": { "type": "string" }
                            },
                            "required": ["name"]
                        }
                    },
                    "allow_problems": { "type": "boolean" }
                },
                "required": ["name", "deck_format"]
            },
            "annotations": wr_add
        }));
        tools.push(json!({
            "name": "change_deck",
            "description": "WRITES: Add and/or remove cards on an existing deck. Checks legality first; refused if new problems appear unless allow_problems=true.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "deck": { "type": "string" },
                    "add": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "name": { "type": "string" },
                                "quantity": { "type": "integer" },
                                "board": { "type": "string" }
                            },
                            "required": ["name"]
                        }
                    },
                    "remove": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "name": { "type": "string" },
                                "quantity": { "type": "integer" },
                                "board": { "type": "string" }
                            },
                            "required": ["name"]
                        }
                    },
                    "allow_problems": { "type": "boolean" }
                },
                "required": ["deck"]
            },
            "annotations": wr_mod
        }));
        tools.push(json!({
            "name": "rename_deck",
            "description": "WRITES: Rename a deck and/or replace its notes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "deck": { "type": "string" },
                    "name": { "type": "string" },
                    "notes": { "type": "string" }
                },
                "required": ["deck"]
            },
            "annotations": wr_mod
        }));
    }
    tools
}

pub async fn dispatch_tool(
    api: &ScannerApi,
    access: &Access,
    name: &str,
    args: &Map<String, Value>,
) -> Result<Value, ApiError> {
    let allow_deck_writes = access.deck_writes;
    let raw = match name {
        "list_decks" => json!({ "decks": list_decks(api).await? }),
        "get_deck" => {
            let deck = req_str(args, "deck")?;
            let with_text = args.get("with_card_text").and_then(Value::as_bool).unwrap_or(false);
            get_deck(api, &deck, with_text).await?
        }
        "check_deck" => {
            let deck = req_str(args, "deck")?;
            check_deck(api, &deck).await?
        }
        "suggest_for_deck" => {
            let deck = req_str(args, "deck")?;
            // only_owned: the legacy tool's name; owned_only taken too
            let owned_only = args
                .get("only_owned")
                .or_else(|| args.get("owned_only"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let per = args.get("per_category").and_then(Value::as_u64).unwrap_or(8).clamp(1, 100) as usize;
            suggest_for_deck(api, &deck, owned_only, per).await?
        }
        "missing_cards" => {
            let deck = req_str(args, "deck")?;
            missing_cards(api, &deck).await?
        }
        "what_can_i_build" => {
            let kind = args.get("kind").and_then(Value::as_str).unwrap_or("commanders");
            // The collection: `collection`; an older client's kind='paper' / 'arena' meant it
            let collection = args
                .get("collection")
                .and_then(Value::as_str)
                .or(if matches!(kind, "paper" | "arena") { Some(kind) } else { None })
                .unwrap_or("paper");
            let fmt = args.get("format").and_then(Value::as_str).unwrap_or("all");
            let q = args.get("query").and_then(Value::as_str).unwrap_or("");
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(10).clamp(1, 50) as usize;
            let wait = args.get("wait_seconds").and_then(Value::as_u64).unwrap_or(40).clamp(1, 600);
            match kind {
                "commanders" => what_commanders(api, collection, wait, limit).await?,
                "precons" | "paper" | "arena" => what_can_i_build(api, collection, fmt, q, limit).await?,
                other => {
                    return Err(ApiError { status: None, message: format!("kind must be 'commanders' or 'precons', not '{other}'") })
                }
            }
        }
        "propose_deck_changes" => {
            let deck = req_str(args, "deck")?;
            let add = args.get("add").and_then(Value::as_array).cloned().unwrap_or_default();
            let remove = args.get("remove").and_then(Value::as_array).cloned().unwrap_or_default();
            propose_deck_changes(api, &deck, &add, &remove).await?
        }
        "search_collection" => search_collection(api, args).await?,
        "search_cards" => search_cards(api, args).await?,
        "find_card" => {
            let card_name = req_str(args, "name")?;
            let col = args.get("collection").and_then(Value::as_str).unwrap_or("paper");
            find_card(api, &card_name, col).await?
        }
        "collection_summary" => {
            let col = args.get("collection").and_then(Value::as_str).unwrap_or("paper");
            collection_summary(api, col).await?
        }
        "find_spare_cards" => find_spare_cards(api, args).await?,
        // no prices in it: no prices_in
        "import_arena" if access.arena_import => return import_arena(api, access, args).await,
        "import_arena" => {
            return Err(err(
                "Importing the Arena collection is off: restart card-mcp with --allow-arena-import",
            ));
        }
        "create_deck" if allow_deck_writes => create_deck(api, args).await?,
        "change_deck" if allow_deck_writes => change_deck(api, args).await?,
        "rename_deck" if allow_deck_writes => rename_deck(api, args).await?,
        "create_deck" | "change_deck" | "rename_deck" => {
            return Err(err(
                "Deck writes are disabled — restart card-mcp with --allow-deck-writes",
            ));
        }
        other => return Err(err(format!("Unknown tool '{other}'"))),
    };
    Ok(with_currency(api, raw).await)
}

fn req_str(args: &Map<String, Value>, key: &str) -> Result<String, ApiError> {
    args.get(key)
        .and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_i64().map(|n| n.to_string())))
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| err(format!("Missing required parameter '{key}'")))
}

async fn find_deck_summary(api: &ScannerApi, query: &str) -> Result<Value, ApiError> {
    let resp = api.get("/api/decks").await?;
    let decks = resp
        .get("decks")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let trimmed = query.trim();
    if let Ok(id) = trimmed.parse::<i64>() {
        if let Some(found) = decks.iter().find(|d| d.get("id").and_then(Value::as_i64) == Some(id)) {
            return Ok(found.clone());
        }
    }
    let key = normalize_name(trimmed);
    let exact: Vec<&Value> = decks
        .iter()
        .filter(|d| normalize_name(d.get("name").and_then(Value::as_str).unwrap_or("")) == key)
        .collect();
    if exact.len() == 1 {
        return Ok(exact[0].clone());
    }
    let partial: Vec<&Value> = decks
        .iter()
        .filter(|d| {
            if key.is_empty() {
                return false;
            }
            let nm = normalize_name(d.get("name").and_then(Value::as_str).unwrap_or(""));
            let cmd_hit = d
                .get("commanders")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .any(|c| normalize_name(c.as_str().unwrap_or("")).contains(&key))
                })
                .unwrap_or(false);
            nm.contains(&key) || cmd_hit
        })
        .collect();
    if partial.len() == 1 {
        return Ok(partial[0].clone());
    }
    if partial.is_empty() {
        let names: Vec<String> = decks
            .iter()
            .map(|d| {
                format!(
                    "{} (#{})",
                    d.get("name").and_then(Value::as_str).unwrap_or("?"),
                    d.get("id").and_then(Value::as_i64).unwrap_or(0)
                )
            })
            .collect();
        return Err(err(format!(
            "No deck matches '{query}'. Available decks: {}",
            names.join(", ")
        )));
    }
    let names: Vec<String> = partial
        .iter()
        .map(|d| {
            format!(
                "{} (#{})",
                d.get("name").and_then(Value::as_str).unwrap_or("?"),
                d.get("id").and_then(Value::as_i64).unwrap_or(0)
            )
        })
        .collect();
    Err(err(format!(
        "Several decks match '{query}': {}. Specify its exact name or id.",
        names.join(", ")
    )))
}

async fn load_deck_detail(api: &ScannerApi, query: &str) -> Result<Value, ApiError> {
    let summary = find_deck_summary(api, query).await?;
    let id = summary
        .get("id")
        .and_then(Value::as_i64)
        .ok_or_else(|| err("Deck missing id"))?;
    let resp = api.get(&format!("/api/decks/{id}")).await?;
    resp.get("detail")
        .cloned()
        .ok_or_else(|| err("Malformed deck detail response"))
}

pub async fn list_decks(api: &ScannerApi) -> Result<Vec<Value>, ApiError> {
    let resp = api.get("/api/decks").await?;
    let decks = resp
        .get("decks")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Ok(decks
        .into_iter()
        .map(|d| {
            let cards = d.get("card_count").and_then(Value::as_i64).unwrap_or(0);
            let owned = d.get("owned_count").and_then(Value::as_i64).unwrap_or(0);
            let pct = if cards > 0 {
                ((owned as f64 / cards as f64) * 100.0).round() as i64
            } else {
                0
            };
            let mut obj = json!({
                "id": d["id"],
                "name": d["name"],
                "format": d["format"],
                "kind": d["kind"],
                "commanders": d["commanders"],
                "cards": cards,
                "owned": owned,
                "missing": d["missing_count"],
                "owned_percent": pct,
                "total_value": d["total_value"],
            });
            let loc = d.get("location").and_then(Value::as_str).unwrap_or("").trim();
            if !loc.is_empty() {
                obj["location"] = json!(loc);
            }
            let exact = d.get("exact_set").and_then(Value::as_bool) == Some(true);
            if exact {
                obj["exact_set"] = json!(true);
            }
            if exact || !loc.is_empty() {
                obj["owned_in_other_printings"] = json!(d.get("owned_other_printings_count").and_then(Value::as_i64).unwrap_or(0));
                if let Some(m_any) = d.get("missing_any_printing").and_then(Value::as_i64) {
                    obj["missing_any_printing"] = json!(m_any);
                }
            }
            obj
        })
        .collect())
}

async fn get_deck(api: &ScannerApi, query: &str, with_text: bool) -> Result<Value, ApiError> {
    let det = load_deck_detail(api, query).await?;
    let deck = &det["deck"];
    let arena = deck.get("kind").and_then(Value::as_str) == Some("arena");
    let mut boards: HashMap<String, Vec<Value>> = HashMap::new();
    for c in det
        .get("cards")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        let board = c
            .get("board")
            .and_then(Value::as_str)
            .unwrap_or("main")
            .to_string();
        let mut line = json!({
            "name": c["card_name"],
            "quantity": c["quantity"],
            "owned": c["owned_quantity"],
            "type": c["type_line"],
            "cost": c["mana_cost"],
            "cmc": c["cmc"],
            "rarity": c["rarity"],
        });
        let other_owned = c.get("owned_other_printings").and_then(Value::as_i64).unwrap_or(0);
        if other_owned > 0 {
            line["owned_in_other_printings"] = json!(other_owned);
        }
        if !arena {
            line["price"] = c["price_usd"].clone();
        }
        if with_text {
            line["text"] = c["oracle_text"].clone();
        }
        // The user's other decks (same kind) that want this card too
        let others: Vec<Value> = c
            .get("elsewhere")
            .and_then(Value::as_array)
            .map(|uses| uses.iter().map(|u| u["deck"].clone()).collect())
            .unwrap_or_default();
        if !others.is_empty() {
            line["also_in_decks"] = Value::Array(others);
        }
        boards.entry(board).or_default().push(line);
    }
    let mut totals = json!({
        "cards": deck["card_count"],
        "owned": deck["owned_count"],
        "missing": deck["missing_count"],
        "total_value": if arena { Value::Null } else { det["total_value"].clone() },
    });
    let deck_loc = deck.get("location").and_then(Value::as_str).unwrap_or("").trim();
    let constrained = !arena && (deck.get("exact_set").and_then(Value::as_bool) == Some(true) || !deck_loc.is_empty());
    if constrained {
        totals["owned_in_other_printings"] = json!(deck.get("owned_other_printings_count").and_then(Value::as_i64).unwrap_or(0));
        if let Some(m_any) = deck.get("missing_any_printing").and_then(Value::as_i64) {
            totals["missing_any_printing"] = json!(m_any);
        }
    }
    let mut out = json!({
        "id": deck["id"],
        "name": deck["name"],
        "format": deck["format"],
        "kind": deck["kind"],
        "exact_set": deck["exact_set"],
        "notes": deck["notes"],
        "totals": totals,
        "legality": det["legality"],
        "boards": boards,
    });
    if !deck_loc.is_empty() {
        out["location"] = json!(deck_loc);
    }
    Ok(out)
}

/// EDHREC's cards for a deck's commander (the server's `/api/decks/{id}/suggestions`), trimmed.
async fn suggest_for_deck(api: &ScannerApi, query: &str, owned_only: bool, per: usize) -> Result<Value, ApiError> {
    let det = load_deck_detail(api, query).await?;
    let deck = &det["deck"];
    let id = deck.get("id").and_then(Value::as_i64).unwrap_or(0);
    let arena = deck.get("kind").and_then(Value::as_str) == Some("arena");
    let found = api.get(&format!("/api/decks/{id}/suggestions")).await?;
    if let Some(msg) = found.get("message").and_then(Value::as_str) {
        return Ok(json!({ "deck": deck["name"], "message": msg, "categories": [] }));
    }
    let mut categories = Vec::new();
    for group in found.get("categories").and_then(Value::as_array).cloned().unwrap_or_default() {
        let cards: Vec<Value> = group
            .get("cards")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|c| !owned_only || c.get("owned").and_then(Value::as_i64).unwrap_or(0) > 0)
            .take(per)
            .map(|c| {
                let mut line = json!({
                    "name": c["name"],
                    "inclusion_percent": c["inclusion"],
                    "synergy_percent": c["synergy"],
                    "owned": c["owned"],
                    "type": c["type_line"],
                    "cost": c["mana_cost"],
                });
                if arena {
                    line["rarity"] = c["rarity"].clone();
                } else {
                    line["price"] = c["price_usd"].clone();
                }
                if c.get("elsewhere").and_then(Value::as_array).is_some_and(|a| !a.is_empty()) {
                    line["also_in_decks"] = c["elsewhere"].clone();
                }
                line
            })
            .collect();
        if !cards.is_empty() {
            categories.push(json!({ "title": group["title"], "cards": cards }));
        }
    }
    Ok(json!({
        "deck": deck["name"],
        "kind": deck["kind"],
        "edhrec_decks": found["decks"],
        "source": found["url"],
        "categories": categories,
    }))
}

async fn check_deck(api: &ScannerApi, query: &str) -> Result<Value, ApiError> {
    let det = load_deck_detail(api, query).await?;
    let deck = &det["deck"];
    let arena = deck.get("kind").and_then(Value::as_str) == Some("arena");
    let mut totals = json!({
        "cards": deck["card_count"],
        "owned": deck["owned_count"],
        "missing": deck["missing_count"],
        "total_value": if arena { Value::Null } else { det["total_value"].clone() },
    });
    if !arena && deck.get("exact_set").and_then(Value::as_bool) == Some(true) {
        totals["owned_in_other_printings"] = json!(deck.get("owned_other_printings_count").and_then(Value::as_i64).unwrap_or(0));
        if let Some(m_any) = deck.get("missing_any_printing").and_then(Value::as_i64) {
            totals["missing_any_printing"] = json!(m_any);
        }
    }
    Ok(json!({
        "name": deck["name"],
        "format": deck["format"],
        "kind": deck["kind"],
        "exact_set": deck["exact_set"],
        "legality": det["legality"],
        "totals": totals,
    }))
}

async fn missing_cards(api: &ScannerApi, query: &str) -> Result<Value, ApiError> {
    let det = load_deck_detail(api, query).await?;
    let deck = &det["deck"];
    let arena = deck.get("kind").and_then(Value::as_str) == Some("arena");
    let exact_set = !arena && deck.get("exact_set").and_then(Value::as_bool) == Some(true);
    let fmt = deck.get("format").and_then(Value::as_str).unwrap_or("");
    let is_cmd = COMMANDER_FORMATS.iter().any(|f| f.eq_ignore_ascii_case(fmt));

    let mut missing = Vec::new();
    let mut copies_missing = 0i64;
    let mut copies_owned_other = 0i64;
    let mut cost_missing = 0.0f64;
    let mut cost_excl_other = 0.0f64;
    let mut wc_needed: HashMap<String, i64> = HashMap::new();

    for c in det
        .get("cards")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        if is_cmd && c.get("board").and_then(Value::as_str) == Some("side") {
            continue;
        }
        let qty = c.get("quantity").and_then(Value::as_i64).unwrap_or(0);
        let owned = c.get("owned_quantity").and_then(Value::as_i64).unwrap_or(0);
        if qty > owned {
            let need = qty - owned;
            let other = c.get("owned_other_printings").and_then(Value::as_i64).unwrap_or(0);
            copies_missing += need;
            let covered_by_other = need.min(other);
            copies_owned_other += covered_by_other;
            let truly_unowned = (need - covered_by_other).max(0);
            let price = c.get("price_usd").and_then(Value::as_f64);
            let tl = c.get("type_line").and_then(Value::as_str).unwrap_or("");
            let rar = c
                .get("rarity")
                .and_then(Value::as_str)
                .unwrap_or("common")
                .to_ascii_lowercase();
            if arena {
                if !is_basic_land(tl) {
                    *wc_needed.entry(rar.clone()).or_insert(0) += need;
                }
                missing.push(json!({
                    "name": c["card_name"],
                    "missing": need,
                    "rarity": rar,
                }));
            } else {
                cost_missing += need as f64 * price.unwrap_or(0.0);
                cost_excl_other += truly_unowned as f64 * price.unwrap_or(0.0);
                let mut row = json!({
                    "name": c["card_name"],
                    "missing": need,
                    "price_each": price,
                });
                if other > 0 {
                    row["owned_in_other_printings"] = json!(other);
                }
                missing.push(row);
            }
        }
    }

    if arena {
        let arena_stat = api.get("/api/arena").await.ok();
        let wc_have = arena_stat
            .as_ref()
            .and_then(|v| v.get("arena"))
            .and_then(|a| a.get("wildcards"))
            .cloned()
            .unwrap_or_else(|| json!({}));
        Ok(json!({
            "deck": deck["name"],
            "kind": "arena",
            "missing_cards": missing,
            "copies_missing": copies_missing,
            "wildcards_needed": wc_needed,
            "wildcards_have": wc_have,
        }))
    } else {
        let mut out = json!({
            "deck": deck["name"],
            "kind": "paper",
            "missing_cards": missing,
            "copies_missing": copies_missing,
            "cost_of_the_missing": (cost_missing * 100.0).round() / 100.0,
        });
        if exact_set {
            out["exact_set"] = json!(true);
            out["copies_owned_in_other_printings"] = json!(copies_owned_other);
            out["copies_missing_any_printing"] = json!((copies_missing - copies_owned_other).max(0));
            out["cost_excluding_other_printings"] = json!((cost_excl_other * 100.0).round() / 100.0);
        }
        Ok(out)
    }
}

async fn what_can_i_build(
    api: &ScannerApi,
    kind: &str,
    format: &str,
    query: &str,
    limit: usize,
) -> Result<Value, ApiError> {
    let mut params = vec![
        ("kind", kind.to_string()),
        ("format", format.to_string()),
    ];
    if !query.trim().is_empty() {
        params.push(("q", query.trim().to_string()));
    }
    let resp = api.get_query("/api/decks/ideas", &params).await?;
    let mut ideas = resp
        .get("ideas")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    ideas.truncate(limit.clamp(1, 50));
    let compact: Vec<Value> = ideas
        .into_iter()
        .map(|p| {
            json!({
                "id": p["id"],
                "name": p["name"],
                "format": p["format"],
                "set_code": p["set_code"],
                "colors": p["colors"],
                "description": p["description"],
                "owned_cards": p["owned_cards"],
                "total_cards": p["total_cards"],
                "missing_cards": p["missing_cards"],
                "owned_percent": p["owned_percent"],
                "missing_value_usd": p["missing_value_usd"],
                "missing_wildcards": p["missing_wildcards"],
            })
        })
        .collect();
    // Also fetch and score real official Wizards printed precons from MTGJSON when available
    let mut pp_params = vec![
        ("format", format.to_string()),
        ("limit", limit.clamp(1, 50).to_string()),
    ];
    if !query.trim().is_empty() {
        pp_params.push(("q", query.trim().to_string()));
    }
    let raw_precons: Vec<Value> = api
        .get_query("/api/precons", &pp_params)
        .await
        .ok()
        .and_then(|r| r.get("precons").and_then(Value::as_array).cloned())
        .unwrap_or_default();
    let score_cap = raw_precons.len().min(8);
    let mut printed_precons: Vec<Value> = Vec::with_capacity(raw_precons.len());
    for (idx, p) in raw_precons.into_iter().enumerate() {
        let file = p.get("file").and_then(Value::as_str).unwrap_or("");
        let mut entry = json!({
            "file": p["file"],
            "name": p["name"],
            "kind": p["kind"],
            "format": p["format"],
            "set": p["set"],
            "released": p["released"],
        });
        if idx < score_cap && !file.is_empty() {
            let path = format!("/api/precons/{}", urlencoding_segment(file));
            if let Ok(detail) = api.get_query(&path, &[("kind", kind.to_string())]).await {
                entry["total_cards"] = detail["total"].clone();
                entry["owned_cards"] = detail["owned"].clone();
                entry["missing_cards"] = detail["missing"].clone();
                entry["owned_percent"] = detail["owned_percent"].clone();
                if kind == "arena" {
                    entry["missing_wildcards"] = detail["missing_wildcards"].clone();
                } else {
                    entry["missing_value_usd"] = detail["missing_value_usd"].clone();
                }
            }
        }
        printed_precons.push(entry);
    }
    printed_precons.sort_by(|a, b| {
        let pa = a.get("owned_percent").and_then(Value::as_f64).unwrap_or(-1.0);
        let pb = b.get("owned_percent").and_then(Value::as_f64).unwrap_or(-1.0);
        pb.total_cmp(&pa)
    });

    let mut out = json!({
        "kind": "precons",
        "collection": kind,
        "source": "builtin_templates",
        "note": "Entries in 'best' are built-in offline starter templates; 'printed_precons' lists official Wizards preconstructed decks from MTGJSON (top results scored against your collection).",
        "count": compact.len(),
        "best": compact,
    });
    if !printed_precons.is_empty() {
        out["printed_precons"] = Value::Array(printed_precons);
    }
    Ok(out)
}

fn urlencoding_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn rarity_rank(raw: &str) -> u8 {
    match raw.trim().to_ascii_lowercase().as_str() {
        "common" => 0,
        "uncommon" => 1,
        "rare" => 2,
        "mythic" => 3,
        _ => 4,
    }
}

fn has_game(card: &Value, game: &str) -> bool {
    card.get("games")
        .and_then(Value::as_array)
        .is_some_and(|arr| arr.iter().any(|g| g.as_str().is_some_and(|s| s.eq_ignore_ascii_case(game))))
}

/// Pick the most accurate printing for rarity/metadata lookups:
/// - Arena: prefer printings available on Arena with the LOWEST rarity (Arena wildcard crafting cost),
///   breaking ties toward an owned printing and then newest release.
/// - Paper: prefer a printing matching the user's owned copy, else paper printings with the lowest
///   standard rarity (avoiding rare promo reprints overriding a common/uncommon card's rarity).
fn pick_representative_printing(
    cards: &[Value],
    key: &str,
    owned_entries: &[Value],
    is_arena: bool,
) -> Option<Value> {
    let exact: Vec<&Value> = cards
        .iter()
        .filter(|c| front_name(c.get("name").and_then(Value::as_str).unwrap_or("")) == key)
        .collect();
    if exact.is_empty() {
        return cards.first().cloned();
    }

    let owned_sets: Vec<String> = owned_entries
        .iter()
        .filter_map(|e| e.get("set_code").and_then(Value::as_str))
        .map(|s| s.to_ascii_lowercase())
        .collect();
    let owned_set_nums: Vec<(String, String)> = owned_entries
        .iter()
        .filter_map(|e| {
            let sc = e.get("set_code").and_then(Value::as_str)?.to_ascii_lowercase();
            let cn = e.get("card_number").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
            Some((sc, cn))
        })
        .collect();

    let target_game = if is_arena { "arena" } else { "paper" };
    let game_filtered: Vec<&Value> = exact
        .iter()
        .copied()
        .filter(|c| has_game(c, target_game))
        .collect();
    let pool = if game_filtered.is_empty() { &exact } else { &game_filtered };

    pool.iter()
        .copied()
        .min_by(|a, b| {
            let rar_a = rarity_rank(a.get("rarity").and_then(Value::as_str).unwrap_or(""));
            let rar_b = rarity_rank(b.get("rarity").and_then(Value::as_str).unwrap_or(""));
            let sc_a = a.get("set_code").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
            let sc_b = b.get("set_code").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
            let cn_a = a.get("collector_number").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
            let cn_b = b.get("collector_number").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
            let owned_exact_a = owned_set_nums.iter().any(|(s, n)| s == &sc_a && !n.is_empty() && n == &cn_a);
            let owned_exact_b = owned_set_nums.iter().any(|(s, n)| s == &sc_b && !n.is_empty() && n == &cn_b);
            let owned_set_a = owned_sets.iter().any(|s| s == &sc_a);
            let owned_set_b = owned_sets.iter().any(|s| s == &sc_b);
            let rel_a = a.get("released_at").and_then(Value::as_str).unwrap_or("");
            let rel_b = b.get("released_at").and_then(Value::as_str).unwrap_or("");

            if is_arena {
                // Arena wildcard crafting always uses the lowest Arena-available rarity
                rar_a
                    .cmp(&rar_b)
                    .then_with(|| owned_set_b.cmp(&owned_set_a))
                    .then_with(|| rel_b.cmp(rel_a))
            } else {
                // Paper: prefer exact owned printing, else lowest standard rarity, then newest
                owned_exact_b
                    .cmp(&owned_exact_a)
                    .then_with(|| owned_set_b.cmp(&owned_set_a))
                    .then_with(|| rar_a.cmp(&rar_b))
                    .then_with(|| rel_b.cmp(rel_a))
            }
        })
        .cloned()
}

async fn propose_deck_changes(
    api: &ScannerApi,
    query: &str,
    add: &[Value],
    remove: &[Value],
) -> Result<Value, ApiError> {
    let det = load_deck_detail(api, query).await?;
    let deck = &det["deck"];
    let fmt = deck.get("format").and_then(Value::as_str).unwrap_or("casual");
    let kind = deck.get("kind").and_then(Value::as_str).unwrap_or("paper");
    let is_cmd = COMMANDER_FORMATS.iter().any(|f| f.eq_ignore_ascii_case(fmt));
    let cmd_ci = extract_ci_letters(
        deck.get("color_identity").and_then(Value::as_str).unwrap_or(""),
    );

    // Current quantities by normalized name
    let mut cur_qty: HashMap<String, i64> = HashMap::new();
    let mut before_total = 0i64;
    for c in det
        .get("cards")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        let q = c.get("quantity").and_then(Value::as_i64).unwrap_or(0);
        before_total += q;
        let k = front_name(c.get("card_name").and_then(Value::as_str).unwrap_or(""));
        *cur_qty.entry(k).or_insert(0) += q;
    }

    // Fetch collection ownership map
    let area = if kind == "arena" { "arena" } else { "paper" };
    let col_resp = api
        .get_query("/api/collection", &[("area", area.to_string()), ("limit", "0".into())])
        .await?;
    let mut owned_map: HashMap<String, i64> = HashMap::new();
    let mut owned_entries_map: HashMap<String, Vec<Value>> = HashMap::new();
    let mut decks_map: HashMap<String, Vec<String>> = HashMap::new();
    for it in col_resp
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        let k = front_name(it.get("card_name").and_then(Value::as_str).unwrap_or(""));
        *owned_map.entry(k.clone()).or_insert(0) +=
            it.get("quantity").and_then(Value::as_i64).unwrap_or(0);
        if let Some(ds) = it.get("decks").and_then(Value::as_array) {
            for d in ds.iter().filter_map(Value::as_str) {
                let entry = decks_map.entry(k.clone()).or_default();
                if !entry.iter().any(|x| x == d) {
                    entry.push(d.to_string());
                }
            }
        }
        owned_entries_map.entry(k).or_default().push(it);
    }

    let mut delta_total = 0i64;
    let mut remove_report = Vec::new();
    for r in remove {
        let nm = r.get("name").and_then(Value::as_str).unwrap_or("").trim();
        let qty = r.get("quantity").and_then(Value::as_i64).unwrap_or(1).max(1);
        let k = front_name(nm);
        let have = cur_qty.get(&k).copied().unwrap_or(0);
        let actual = qty.min(have);
        *cur_qty.entry(k).or_insert(0) -= actual;
        delta_total -= actual;
        remove_report.push(json!({
            "name": nm,
            "requested": qty,
            "removed": actual,
            "problem": if have < qty { json!(format!("Deck only has {have} copies")) } else { Value::Null },
        }));
    }

    let mut add_report = Vec::new();
    let mut problems = Vec::new();
    let is_arena_deck = kind == "arena";
    for a in add {
        let nm = a.get("name").and_then(Value::as_str).unwrap_or("").trim();
        let qty = a.get("quantity").and_then(Value::as_i64).unwrap_or(1).max(1);
        let search = api
            .get_query("/api/cards/search", &[("q", nm.to_string()), ("limit", "50".into())])
            .await?;
        let cards = search
            .get("cards")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let key_nm = front_name(nm);
        let owned_for_nm = owned_entries_map.get(&key_nm).map(Vec::as_slice).unwrap_or(&[]);
        let matched = pick_representative_printing(&cards, &key_nm, owned_for_nm, is_arena_deck);

        let Some(card) = matched else {
            problems.push(format!("Card not found in local catalog: {nm}"));
            add_report.push(json!({ "name": nm, "quantity": qty, "exists": false }));
            continue;
        };
        let cname = card.get("name").and_then(Value::as_str).unwrap_or(nm);
        let k = front_name(cname);
        let tl = card.get("type_line").and_then(Value::as_str).unwrap_or("");
        let oracle = card.get("oracle_text").and_then(Value::as_str).unwrap_or("");
        let new_qty = cur_qty.get(&k).copied().unwrap_or(0) + qty;
        cur_qty.insert(k.clone(), new_qty);
        delta_total += qty;

        let mut card_probs = Vec::new();
        if !is_basic_land(tl) && !oracle.to_ascii_lowercase().contains("any number of cards named") {
            let max_c = if is_cmd { 1 } else { 4 };
            if new_qty > max_c {
                card_probs.push(format!("Would have {new_qty} copies (limit {max_c} in {fmt})"));
            }
        }
        if is_cmd && !cmd_ci.is_empty() {
            let ci = extract_ci_letters(card.get("color_identity").and_then(Value::as_str).unwrap_or(""));
            if !ci.is_subset(&cmd_ci) {
                card_probs.push("Outside commander color identity".to_string());
            }
        }
        if let Some(leg) = card
            .get("legalities")
            .and_then(Value::as_object)
            .and_then(|m| m.get(&fmt.to_ascii_lowercase()))
            .and_then(Value::as_str)
        {
            if leg == "banned" || leg == "not_legal" {
                card_probs.push(format!("{leg} in {fmt}"));
            }
        }
        for p in &card_probs {
            problems.push(format!("{cname}: {p}"));
        }
        let owned = owned_map.get(&k).copied().unwrap_or(0);
        let other_decks: Vec<String> = decks_map
            .get(&k)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|d| Some(d.as_str()) != deck.get("name").and_then(Value::as_str))
            .collect();
        add_report.push(json!({
            "name": cname,
            "quantity": qty,
            "exists": true,
            "owned": owned,
            "price": if kind == "arena" { Value::Null } else { card["price_usd"].clone() },
            "rarity": card["rarity"],
            "also_in_decks": other_decks,
            "problems": card_probs,
        }));
    }

    Ok(json!({
        "changed": false,
        "now": {
            "id": deck["id"],
            "name": deck["name"],
            "format": fmt,
            "kind": kind,
            "cards_before": before_total,
            "cards_after": before_total + delta_total,
        },
        "add": add_report,
        "remove": remove_report,
        "problems": problems,
    }))
}

async fn search_collection(api: &ScannerApi, args: &Map<String, Value>) -> Result<Value, ApiError> {
    let col = args.get("collection").and_then(Value::as_str).unwrap_or("paper");
    let area = if col == "arena" { "arena" } else { "paper" };
    let resp = api
        .get_query("/api/collection", &[("area", area.to_string()), ("limit", "0".into())])
        .await?;
    let items = resp
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let text = args.get("text").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
    let set_code = args.get("set_code").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
    let rarity = args.get("rarity").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
    let card_type = args.get("card_type").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
    let tag = args.get("tag").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
    let loc = args.get("location").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
    let in_deck = args.get("in_a_deck").and_then(Value::as_bool);
    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(25).clamp(1, 100) as usize;

    let mut matched: Vec<Value> = items
        .into_iter()
        .filter(|it| {
            let nm = it.get("card_name").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
            let sc = it.get("set_code").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
            let rr = it.get("rarity").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
            let tl = it.get("type_line").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
            let tg = it.get("tags").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
            let lc = it.get("location").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
            let has_deck = it.get("decks").and_then(Value::as_array).map(|a| !a.is_empty()).unwrap_or(false);
            if !text.is_empty() && !nm.contains(&text) { return false; }
            if !set_code.is_empty() && sc != set_code { return false; }
            if !rarity.is_empty() && rr != rarity { return false; }
            if !card_type.is_empty() && !tl.contains(&card_type) { return false; }
            if !tag.is_empty() && !tg.contains(&tag) { return false; }
            if !loc.is_empty() && !lc.contains(&loc) { return false; }
            if let Some(want_deck) = in_deck {
                if has_deck != want_deck { return false; }
            }
            true
        })
        .collect();

    matched.sort_by(|a, b| {
        let pa = a.get("price_usd").and_then(Value::as_f64).unwrap_or(-1.0);
        let pb = b.get("price_usd").and_then(Value::as_f64).unwrap_or(-1.0);
        pb.partial_cmp(&pa).unwrap_or(std::cmp::Ordering::Equal)
    });
    let total_matched = matched.len();
    matched.truncate(limit);
    let compact: Vec<Value> = matched
        .into_iter()
        .map(|it| {
            json!({
                "name": it["card_name"],
                "set": it["set_code"],
                "number": it["card_number"],
                "quantity": it["quantity"],
                "finish": it["finish"],
                "rarity": it["rarity"],
                "type": it["type_line"],
                "location": it["location"],
                "decks": it["decks"],
                "price": if area == "arena" { Value::Null } else { it["price_usd"].clone() },
            })
        })
        .collect();
    Ok(json!({
        "collection": area,
        "matched": total_matched,
        "returned": compact.len(),
        "cards": compact,
    }))
}

/// What a card's line says of it beside type and cost, each only when it has it (legacy
/// `card_facts`): power_toughness ("4/3"), loyalty, defense, produces (mana letters), game_changer
fn card_facts(card: &Value, line: &mut Value) {
    let text = |k: &str| card.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    if let (Some(p), Some(t)) = (text("power"), text("toughness")) {
        line["power_toughness"] = json!(format!("{p}/{t}"));
    }
    for key in ["loyalty", "defense"] {
        if let Some(v) = text(key) {
            line[key] = json!(v);
        }
    }
    let mana: String = card
        .get("produced_mana")
        .and_then(Value::as_array)
        .map(|m| m.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if !mana.is_empty() {
        line["produces"] = json!(mana);
    }
    if card.get("game_changer").and_then(Value::as_bool) == Some(true) {
        line["game_changer"] = json!(true);
    }
}

/// The decks page's card search (`GET /api/cards/deck-search`): every card of the card data,
/// one per name, with the copies owned - in the paper collection or the Arena one.
async fn search_cards(api: &ScannerApi, args: &Map<String, Value>) -> Result<Value, ApiError> {
    let text = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim).unwrap_or("").to_string();
    let arena = text("collection") == "arena";
    let owned_only = args.get("owned_only").and_then(Value::as_bool).unwrap_or(true);
    let with_text = args.get("with_card_text").and_then(Value::as_bool).unwrap_or(false);
    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(50).clamp(1, 200);
    let offset = args.get("offset").and_then(Value::as_u64).unwrap_or(0);
    let deck_format = text("deck_format").to_ascii_lowercase();
    let mut params: Vec<(&str, String)> = vec![
        ("q", text("name")),
        ("text", text("text")),
        ("type", text("card_type")),
        ("colors", text("colors").to_ascii_uppercase()),
        ("rarity", text("rarity").to_ascii_lowercase()),
        ("format", deck_format.clone()),
        ("produces", text("produces").to_ascii_uppercase()),
        ("sort", text("sort").to_ascii_lowercase()),
        ("offset", offset.to_string()),
        ("limit", limit.to_string()),
    ];
    // identity: present (even empty: colourless only) only when given
    if let Some(identity) = args.get("identity").and_then(Value::as_str) {
        params.push(("identity", identity.trim().to_ascii_uppercase()));
    }
    if let Some(cmc) = args.get("cmc").and_then(Value::as_f64) {
        params.push(("cmc", cmc.to_string()));
    }
    if owned_only {
        params.push(("owned", "1".into()));
    }
    if arena {
        params.push(("kind", "arena".into()));
    }
    params.retain(|(k, v)| !v.is_empty() || *k == "identity");
    let answer = api.get_query("/api/cards/deck-search", &params).await?;
    let cards: Vec<Value> = answer
        .get("cards")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|c| {
            let mut line = json!({
                "name": c["name"],
                "owned": c.get("owned").cloned().unwrap_or(json!(0)),
                "type": c["type_line"],
                "cost": c.get("mana_cost").and_then(Value::as_str).unwrap_or(""),
                "cmc": c["cmc"],
            });
            card_facts(c, &mut line);
            let identity: String = c
                .get("identity")
                .and_then(Value::as_array)
                .map(|i| i.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            line["identity"] = json!(identity);
            line["rarity"] = c["rarity"].clone();
            if !arena {
                line["price"] = c["price"].clone();
            }
            if with_text {
                line["text"] = json!(c.get("oracle_text").and_then(Value::as_str).unwrap_or(""));
            }
            line
        })
        .collect();
    Ok(json!({
        "collection": if arena { "arena" } else { "paper" },
        "format": if deck_format.is_empty() { "any".to_string() } else { deck_format },
        "owned_only": owned_only,
        "offset": offset,
        "shown": cards.len(),
        "more": answer.get("more").and_then(Value::as_bool).unwrap_or(false),
        "cards": cards,
    }))
}

/// "What can I build?" by commander: the user's legendary creatures, by how much of their
/// popular (EDHREC) deck the user owns. A search on the server that asks EDHREC card by card:
/// started, then looked at every 2 seconds for up to `wait` seconds; what it found by then, and
/// `running` while it goes on (ask again: the answers are cached there, so it is quicker).
async fn what_commanders(api: &ScannerApi, collection: &str, wait: u64, limit: usize) -> Result<Value, ApiError> {
    let arena = collection == "arena";
    let start = api
        .post_json("/api/decks/ideas/commanders", &json!({ "collection": if arena { "arena" } else { "paper" } }))
        .await?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(wait);
    let mut state = start;
    while state.get("running").and_then(Value::as_bool).unwrap_or(false) && std::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_secs(2).min(deadline.saturating_duration_since(std::time::Instant::now()))).await;
        state = api.get("/api/decks/ideas/commanders").await?;
    }
    let best: Vec<Value> = state
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .take(limit)
        .map(|item| {
            let mut line = Map::new();
            for key in ["name", "commander", "type", "identity", "owned", "total", "percent", "fit", "decks", "url"] {
                if let Some(v) = item.get(key) {
                    line.insert(key.into(), v.clone());
                }
            }
            Value::Object(line)
        })
        .collect();
    Ok(json!({
        "kind": "commanders",
        "collection": if arena { "arena" } else { "paper" },
        "running": state.get("running").and_then(Value::as_bool).unwrap_or(false),
        "checked": state.get("done"),
        "of": state.get("total"),
        "error": state.get("error"),
        "best": best,
    }))
}

async fn find_card(api: &ScannerApi, name: &str, collection: &str) -> Result<Value, ApiError> {
    let area = if collection == "arena" { "arena" } else { "paper" };
    let is_arena = area == "arena";
    let col_resp = api
        .get_query(
            "/api/collection",
            &[("area", area.to_string()), ("search", name.to_string()), ("limit", "100".into())],
        )
        .await?;
    let key = front_name(name);
    let owned_entries: Vec<Value> = col_resp
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|it| front_name(it.get("card_name").and_then(Value::as_str).unwrap_or("")) == key)
        .collect();
    let total_owned: i64 = owned_entries
        .iter()
        .map(|it| it.get("quantity").and_then(Value::as_i64).unwrap_or(0))
        .sum();
    // Deduplicate decks once at the top level instead of repeating them on every copy
    let mut in_decks: Vec<String> = Vec::new();
    for it in &owned_entries {
        if let Some(ds) = it.get("decks").and_then(Value::as_array) {
            for d in ds.iter().filter_map(Value::as_str) {
                if !in_decks.iter().any(|x| x == d) {
                    in_decks.push(d.to_string());
                }
            }
        }
    }
    in_decks.sort();

    let cat_resp = api
        .get_query("/api/cards/search", &[("q", name.to_string()), ("limit", "50".into())])
        .await?;
    let cat_cards = cat_resp
        .get("cards")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let card_info = pick_representative_printing(&cat_cards, &key, &owned_entries, is_arena);

    Ok(json!({
        "collection": area,
        "name": card_info.as_ref().and_then(|c| c.get("name")).cloned().unwrap_or_else(|| json!(name)),
        "total_owned": total_owned,
        "in_decks": in_decks,
        "owned_entries": owned_entries.into_iter().map(|it| {
            let mut row = json!({
                "set": it["set_code"],
                "number": it["card_number"],
                "quantity": it["quantity"],
                "rarity": it["rarity"],
            });
            if !is_arena {
                row["finish"] = it["finish"].clone();
                row["condition"] = it["condition"].clone();
                row["location"] = it["location"].clone();
                row["price"] = it["price_usd"].clone();
            }
            row
        }).collect::<Vec<_>>(),
        "card": card_info.map(|c| json!({
            "set": c["set_code"],
            "type_line": c["type_line"],
            "mana_cost": c["mana_cost"],
            "cmc": c["cmc"],
            "rarity": c["rarity"],
            "color_identity": c["color_identity"],
            "oracle_text": c["oracle_text"],
            "legalities": c["legalities"],
            "price_usd": if is_arena { Value::Null } else { c["price_usd"].clone() },
        })),
    }))
}

async fn collection_summary(api: &ScannerApi, collection: &str) -> Result<Value, ApiError> {
    let area = if collection == "arena" { "arena" } else { "paper" };
    let resp = api
        .get_query("/api/collection", &[("area", area.to_string()), ("limit", "0".into())])
        .await?;
    let items = resp.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
    let total_copies: i64 = items
        .iter()
        .map(|i| i.get("quantity").and_then(Value::as_i64).unwrap_or(0))
        .sum();
    let in_decks: i64 = items
        .iter()
        .filter(|i| i.get("decks").and_then(Value::as_array).map(|a| !a.is_empty()).unwrap_or(false))
        .map(|i| i.get("quantity").and_then(Value::as_i64).unwrap_or(0))
        .sum();
    let mut by_set: HashMap<String, i64> = HashMap::new();
    let mut by_rar: HashMap<String, i64> = HashMap::new();
    let mut by_loc: HashMap<String, i64> = HashMap::new();
    let mut total_val = 0.0f64;
    for it in &items {
        let q = it.get("quantity").and_then(Value::as_i64).unwrap_or(0);
        *by_set
            .entry(it.get("set_code").and_then(Value::as_str).unwrap_or("?").to_ascii_uppercase())
            .or_insert(0) += q;
        *by_rar
            .entry(it.get("rarity").and_then(Value::as_str).unwrap_or("unknown").to_string())
            .or_insert(0) += q;
        if area == "paper" {
            total_val += it.get("price_usd").and_then(Value::as_f64).unwrap_or(0.0) * q as f64;
            let lc = it.get("location").and_then(Value::as_str).unwrap_or("");
            if !lc.is_empty() {
                *by_loc.entry(lc.to_string()).or_insert(0) += q;
            }
        }
    }
    let top_n = |m: HashMap<String, i64>, n: usize| -> Vec<Value> {
        let mut v: Vec<(String, i64)> = m.into_iter().collect();
        v.sort_by(|a, b| b.1.cmp(&a.1));
        v.truncate(n);
        v.into_iter().map(|(k, c)| json!({ "name": k, "copies": c })).collect()
    };
    if area == "arena" {
        return Ok(json!({
            "collection": "arena",
            "total_cards": total_copies,
            "unique_entries": items.len(),
            "in_decks": in_decks,
            "arena": resp["arena"],
            "rarities": by_rar,
            "top_sets": top_n(by_set, 10),
        }));
    }
    Ok(json!({
        "collection": "paper",
        "total_cards": total_copies,
        "unique_entries": items.len(),
        "in_decks": in_decks,
        "total_value": (total_val * 100.0).round() / 100.0,
        "rarities": by_rar,
        "top_sets": top_n(by_set, 10),
        "top_locations": top_n(by_loc, 10),
    }))
}

async fn find_spare_cards(api: &ScannerApi, args: &Map<String, Value>) -> Result<Value, ApiError> {
    let preset = args.get("preset").and_then(Value::as_str).unwrap_or("free");
    let sort = args.get("sort").and_then(Value::as_str).unwrap_or("value");
    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(25).clamp(1, 100) as usize;
    let mut params = vec![("preset", preset.to_string()), ("sort", sort.to_string())];
    if let Some(q) = args.get("q").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
        params.push(("q", q.trim().to_string()));
    }
    if let Some(mp) = args.get("min_price").and_then(Value::as_f64) {
        params.push(("min_price", mp.to_string()));
    }
    if let Some(loc) = args.get("location").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
        params.push(("location", loc.trim().to_string()));
    }
    let resp = api.get_query("/api/trades/spares", &params).await?;
    let mut items = resp.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
    let total = items.len();
    items.truncate(limit);
    let no_buylist_data = resp["buylist_date"].is_null()
        && (preset == "buylist" || (!items.is_empty() && items.iter().all(|i| i["buylist_usd"].is_null())));
    let mut out = json!({
        "preset": preset,
        "total_matched": total,
        "total_copies": resp["total_copies"],
        "total_value": resp["total_value"],
        "items": items.into_iter().map(|i| json!({
            "name": i["card_name"],
            "set": i["set_code"],
            "finish": i["finish"],
            "location": i["location"],
            "spare_quantity": i["spare_quantity"],
            "total_quantity": i["total_quantity"],
            "price": i["price_usd"],
            "buylist_usd": i["buylist_usd"],
            "total_value": i["total_value"],
        })).collect::<Vec<_>>(),
    });
    if no_buylist_data {
        out["buylist_note"] = json!("No buylist prices loaded yet (run Admin -> Prices -> Update Shop Prices to load Card Kingdom buylist data)");
    }
    Ok(out)
}

async fn create_deck(api: &ScannerApi, args: &Map<String, Value>) -> Result<Value, ApiError> {
    let name = req_str(args, "name")?;
    let format = req_str(args, "deck_format")?;
    let kind = args.get("kind").and_then(Value::as_str).unwrap_or("paper");
    let commander = args.get("commander").and_then(Value::as_str).unwrap_or("").trim();
    let cards = args.get("cards").and_then(Value::as_array).cloned().unwrap_or_default();

    let created = api
        .post_json(
            "/api/decks",
            &json!({ "name": name, "format": format, "kind": kind }),
        )
        .await?;
    let deck_id = created
        .get("deck")
        .and_then(|d| d.get("id"))
        .and_then(Value::as_i64)
        .ok_or_else(|| err("Server did not return new deck id"))?;

    if !commander.is_empty() {
        api.post_json(
            &format!("/api/decks/{deck_id}/cards"),
            &json!({ "card_name": commander, "quantity": 1, "board": "commander" }),
        )
        .await?;
    }
    for c in cards {
        let Some(cn) = c.get("name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let qty = c.get("quantity").and_then(Value::as_i64).unwrap_or(1).max(1);
        let board = c.get("board").and_then(Value::as_str).unwrap_or("main");
        api.post_json(
            &format!("/api/decks/{deck_id}/cards"),
            &json!({ "card_name": cn, "quantity": qty, "board": board }),
        )
        .await?;
    }
    let detail = api.get(&format!("/api/decks/{deck_id}")).await?;
    Ok(json!({
        "created": true,
        "kind": kind,
        "deck": detail["detail"]["deck"],
        "legality": detail["detail"]["legality"],
    }))
}

async fn change_deck(api: &ScannerApi, args: &Map<String, Value>) -> Result<Value, ApiError> {
    let deck_q = req_str(args, "deck")?;
    let add = args.get("add").and_then(Value::as_array).cloned().unwrap_or_default();
    let remove = args.get("remove").and_then(Value::as_array).cloned().unwrap_or_default();
    let allow_problems = args.get("allow_problems").and_then(Value::as_bool).unwrap_or(false);

    let proposal = propose_deck_changes(api, &deck_q, &add, &remove).await?;
    let probs = proposal
        .get("problems")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if !probs.is_empty() && !allow_problems {
        return Ok(json!({
            "changed": false,
            "refused_reason": "Changes introduced legality problems (pass allow_problems=true to apply anyway)",
            "problems": probs,
            "proposal": proposal,
        }));
    }

    let det = load_deck_detail(api, &deck_q).await?;
    let deck_id = det["deck"]["id"]
        .as_i64()
        .ok_or_else(|| err("Missing deck id"))?;
    let kind = det["deck"]["kind"].as_str().unwrap_or("paper").to_string();
    let existing = det["cards"].as_array().cloned().unwrap_or_default();

    for r in &remove {
        let nm = r.get("name").and_then(Value::as_str).unwrap_or("").trim();
        let qty = r.get("quantity").and_then(Value::as_i64).unwrap_or(1).max(1);
        let board = r.get("board").and_then(Value::as_str);
        if let Some(entry) = existing.iter().find(|c| {
            front_name(c["card_name"].as_str().unwrap_or("")) == front_name(nm)
                && board.map(|b| c["board"].as_str() == Some(b)).unwrap_or(true)
        }) {
            let entry_id = entry["id"].as_i64().unwrap_or(0);
            let cur = entry["quantity"].as_i64().unwrap_or(0);
            let next = cur - qty;
            if next <= 0 {
                api.delete(&format!("/api/decks/{deck_id}/cards/{entry_id}")).await?;
            } else {
                api.post_json(
                    &format!("/api/decks/{deck_id}/cards"),
                    &json!({
                        "card_name": entry["card_name"],
                        "card_id": entry["card_id"],
                        "quantity": next,
                        "board": entry["board"],
                    }),
                )
                .await?;
            }
        }
    }

    for a in &add {
        let nm = a.get("name").and_then(Value::as_str).unwrap_or("").trim();
        if nm.is_empty() { continue; }
        let qty = a.get("quantity").and_then(Value::as_i64).unwrap_or(1).max(1);
        let board = a.get("board").and_then(Value::as_str).unwrap_or("main");
        let prev = existing
            .iter()
            .find(|c| {
                front_name(c["card_name"].as_str().unwrap_or("")) == front_name(nm)
                    && c["board"].as_str() == Some(board)
            })
            .and_then(|c| c["quantity"].as_i64())
            .unwrap_or(0);
        api.post_json(
            &format!("/api/decks/{deck_id}/cards"),
            &json!({ "card_name": nm, "quantity": prev + qty, "board": board }),
        )
        .await?;
    }

    let after = api.get(&format!("/api/decks/{deck_id}")).await?;
    Ok(json!({
        "changed": true,
        "kind": kind,
        "deck": after["detail"]["deck"],
        "legality": after["detail"]["legality"],
    }))
}

async fn rename_deck(api: &ScannerApi, args: &Map<String, Value>) -> Result<Value, ApiError> {
    let deck_q = req_str(args, "deck")?;
    let det = load_deck_detail(api, &deck_q).await?;
    let deck_id = det["deck"]["id"]
        .as_i64()
        .ok_or_else(|| err("Missing deck id"))?;
    let mut patch = Map::new();
    if let Some(n) = args.get("name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        patch.insert("name".into(), json!(n));
    }
    if let Some(notes) = args.get("notes").and_then(Value::as_str) {
        patch.insert("notes".into(), json!(notes));
    }
    if patch.is_empty() {
        return Err(err("Pass 'name' and/or 'notes' to rename_deck"));
    }
    let resp = api
        .patch_json(&format!("/api/decks/{deck_id}"), &Value::Object(patch))
        .await?;
    Ok(json!({
        "changed": true,
        "deck": resp["deck"],
    }))
}

/// One of the exporter's files, read from its folder by its own name only (never another
/// path an agent names), at most 20 MB, a JSON object
fn read_arena_file(folder: &Path, file: &str) -> Result<(Vec<u8>, Value), ApiError> {
    let path = folder.join(file);
    let meta = std::fs::metadata(&path)
        .map_err(|_| err(format!("No {file} in {}: run mtga-export first, or name its folder", folder.display())))?;
    if !meta.is_file() {
        return Err(err(format!("{} is not a file", path.display())));
    }
    if meta.len() > ARENA_FILE_MAX {
        return Err(err(format!("{} is over 20 MB", path.display())));
    }
    let bytes = std::fs::read(&path).map_err(|e| err(format!("Could not read {}: {e}", path.display())))?;
    let text = String::from_utf8_lossy(&bytes);
    let parsed: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|e| err(format!("{} is not an Arena export: {e}", path.display())))?;
    if !parsed.is_object() {
        return Err(err(format!("{} is not an Arena export", path.display())));
    }
    Ok((bytes, parsed))
}

async fn import_arena(api: &ScannerApi, access: &Access, args: &Map<String, Value>) -> Result<Value, ApiError> {
    let folder = args
        .get("folder")
        .and_then(Value::as_str)
        .filter(|f| !f.trim().is_empty())
        .map(|f| {
            // ~ for the home folder, as a person would write it
            match (f.strip_prefix("~/"), std::env::var_os("HOME")) {
                (Some(rest), Some(h)) => PathBuf::from(h).join(rest),
                _ => PathBuf::from(f),
            }
        })
        .or_else(|| access.arena_folder.clone())
        .or_else(default_arena_folder)
        .ok_or_else(|| err("No folder: name the exporter's folder"))?;
    let with_decks = args.get("with_decks").and_then(Value::as_bool).unwrap_or(false);
    let confirm = args.get("confirm").and_then(Value::as_bool).unwrap_or(false);
    let allow_older = args.get("allow_older").and_then(Value::as_bool).unwrap_or(false);

    let (col_bytes, col) = read_arena_file(&folder, ARENA_COLLECTION_FILE)?;
    let cards = col.get("cards").and_then(Value::as_array).ok_or_else(|| {
        err(format!("{} has no card list: not mtga-export's collection file", folder.join(ARENA_COLLECTION_FILE).display()))
    })?;
    // as the server counts them: a rebalanced (A-) card is Arena's other version, not imported
    let counted: Vec<(&str, i64)> = cards
        .iter()
        .filter(|c| c.get("rebalanced").and_then(Value::as_bool) != Some(true))
        .filter_map(|c| Some((c.get("name")?.as_str()?, c.get("count").and_then(Value::as_i64).unwrap_or(0))))
        .filter(|(name, n)| *n > 0 && !name.starts_with("A-"))
        .collect();
    if counted.is_empty() {
        return Err(err("The Arena collection file lists no cards: not imported (did the exporter read the game?)"));
    }
    let inv = col.get("inventory").cloned().unwrap_or(Value::Null);
    let num = |k: &str| inv.get(k).and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).unwrap_or(0);
    let exported = col.get("export_date").and_then(Value::as_str).unwrap_or("").to_string();
    let in_file = json!({
        "file": folder.join(ARENA_COLLECTION_FILE).display().to_string(),
        "exported": exported,
        "cards": counted.iter().map(|(_, n)| n).sum::<i64>(),
        "entries": counted.len(),
        "wildcards": { "common": num("WildCardCommons"), "uncommon": num("WildCardUnCommons"), "rare": num("WildCardRares"), "mythic": num("WildCardMythics") },
        "gold": num("Gold"),
        "gems": num("Gems"),
    });

    let mut files = vec![(ARENA_COLLECTION_FILE.to_string(), col_bytes)];
    let mut decks_part = Value::Null;
    if with_decks {
        let (bytes, decks) = read_arena_file(&folder, ARENA_DECKS_FILE)?;
        let list = decks.get("decks").and_then(Value::as_array).ok_or_else(|| {
            err(format!("{} has no deck list: not mtga-export's decks file", folder.join(ARENA_DECKS_FILE).display()))
        })?;
        let now_arena: Vec<Value> = list_decks(api)
            .await?
            .into_iter()
            .filter(|d| d["kind"] == "arena")
            .map(|d| json!({ "id": d["id"], "name": d["name"], "format": d["format"] }))
            .collect();
        decks_part = json!({
            "file": folder.join(ARENA_DECKS_FILE).display().to_string(),
            "in_file": list.iter().map(|d| json!({ "name": d["name"], "format": d["format"] })).collect::<Vec<_>>(),
            "arena_decks_replaced": now_arena,
        });
        files.push((ARENA_DECKS_FILE.to_string(), bytes));
    }

    let now = api.get("/api/arena").await?.get("arena").cloned().unwrap_or(Value::Null);
    let now_exported = now.get("exported").and_then(Value::as_str).unwrap_or("");
    let older = !now_exported.is_empty() && !exported.is_empty() && exported.as_str() < now_exported;
    let same = !now_exported.is_empty() && exported == now_exported;
    let now_part = json!({
        "imported": now["imported"],
        "exported": now["exported"],
        "cards": now["cards"],
        "entries": now["entries"],
        "wildcards": now["wildcards"],
        "gold": now["gold"],
        "gems": now["gems"],
    });

    if !confirm {
        let mut out = json!({
            "preview": true,
            "changed": false,
            "now": now_part,
            "export": in_file,
            "older_than_now": older,
            "same_export_as_now": same,
            "next": "Nothing was changed. Show this to the user; only with their yes call import_arena again with confirm=true.",
        });
        if with_decks {
            out["decks"] = decks_part;
        }
        return Ok(out);
    }
    if older && !allow_older {
        return Err(err(format!(
            "The export ({exported}) is older than the one imported now ({now_exported}): not imported. With the user's yes, allow_older=true"
        )));
    }

    let res = api.post_files("/api/arena/import", "files", files).await?;
    let r = res.get("result").cloned().unwrap_or(Value::Null);
    let mut out = json!({
        "changed": true,
        "before": now_part,
        "after": r["arena"],
        "by_printing": r["by_printing"],
        "by_name": r["by_name"],
        "rebalanced_skipped": r["rebalanced_skipped"],
        "unknown_count": r["unknown_count"],
        "unknown": r["unknown"],
    });
    if with_decks {
        out["decks_imported"] = r["decks_imported"].clone();
        out["decks_replaced"] = decks_part["arena_decks_replaced"].clone();
    }
    Ok(out)
}
