//! Native Rust MCP tools wrapping `card-server`'s authenticated API.
//! Faithfully mirrors the legacy `mcp_server/tools.py` contract:
//! - Read-only by default; deck writes are only registered when `--allow-deck-writes` is passed.
//! - Every tool response is annotated with `prices_in` (`USD`, `EUR`, `unknown`, or Arena wildcards note).

use crate::api::{ApiError, ScannerApi};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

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

pub fn instructions(allow_deck_writes: bool) -> String {
    let deck_clause = if allow_deck_writes {
        "- You CAN change decks: create_deck, change_deck, rename_deck (never delete one; nothing else can be changed). \
         Show the user the change and get their yes first — run propose_deck_changes before a write."
    } else {
        "- You cannot change the decks either: tell the user to make changes on the Decks page."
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
         - You cannot change the user's card collection.\n\
         {deck_clause}"
    )
}

pub fn tool_definitions(allow_deck_writes: bool) -> Vec<Value> {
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
            "description": "Popular cards for a commander deck (EDHREC): by category, each with how many of the commander's decks play it (inclusion %), synergy, the copies the user owns, its price (paper) or rarity (Arena), and the user's other decks that play it. The deck's own cards are left out. Commander decks only.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "deck": { "type": "string", "description": "Deck id, name, or commander" },
                    "owned_only": { "type": "boolean", "description": "Only cards the user owns (default false)" },
                    "per_category": { "type": "integer", "description": "Most cards per category (default 10)" }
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
            "description": "Rank preconstructed decks and popular archetypes by how much of them the user already owns in their Paper or Arena collection.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["paper", "arena"], "description": "Collection to match against (default 'paper')" },
                    "format": { "type": "string", "description": "Optional format filter (commander, standard, modern, pauper, or all)" },
                    "query": { "type": "string", "description": "Optional text filter" },
                    "limit": { "type": "integer", "description": "Max results to return (default 10)" }
                }
            },
            "annotations": ro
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
            "description": "Search cards in the local Scryfall catalog (or only owned cards with owned_only=true) by name, rules text, type, color identity, colors, rarity, and format legality.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "collection": { "type": "string", "enum": ["paper", "arena"] },
                    "deck_format": { "type": "string" },
                    "owned_only": { "type": "boolean" },
                    "name": { "type": "string" },
                    "text": { "type": "string" },
                    "card_type": { "type": "string" },
                    "identity": { "type": "string", "description": "Max color identity letters, e.g. 'GW'" },
                    "colors": { "type": "string", "description": "Required color letters, e.g. 'R' or 'C'" },
                    "rarity": { "type": "string" },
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

    if allow_deck_writes {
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
    allow_deck_writes: bool,
    name: &str,
    args: &Map<String, Value>,
) -> Result<Value, ApiError> {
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
            let owned_only = args.get("owned_only").and_then(Value::as_bool).unwrap_or(false);
            let per = args.get("per_category").and_then(Value::as_u64).unwrap_or(10).clamp(1, 100) as usize;
            suggest_for_deck(api, &deck, owned_only, per).await?
        }
        "missing_cards" => {
            let deck = req_str(args, "deck")?;
            missing_cards(api, &deck).await?
        }
        "what_can_i_build" => {
            let kind = args.get("kind").and_then(Value::as_str).unwrap_or("paper");
            let fmt = args.get("format").and_then(Value::as_str).unwrap_or("all");
            let q = args.get("query").and_then(Value::as_str).unwrap_or("");
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(10) as usize;
            what_can_i_build(api, kind, fmt, q, limit).await?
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
            if d.get("exact_set").and_then(Value::as_bool) == Some(true) {
                obj["exact_set"] = json!(true);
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
    Ok(json!({
        "id": deck["id"],
        "name": deck["name"],
        "format": deck["format"],
        "kind": deck["kind"],
        "exact_set": deck["exact_set"],
        "notes": deck["notes"],
        "totals": {
            "cards": deck["card_count"],
            "owned": deck["owned_count"],
            "missing": deck["missing_count"],
            "total_value": if arena { Value::Null } else { det["total_value"].clone() },
        },
        "legality": det["legality"],
        "boards": boards,
    }))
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
    Ok(json!({
        "name": deck["name"],
        "format": deck["format"],
        "kind": deck["kind"],
        "exact_set": deck["exact_set"],
        "legality": det["legality"],
        "totals": {
            "cards": deck["card_count"],
            "owned": deck["owned_count"],
            "missing": deck["missing_count"],
            "total_value": if arena { Value::Null } else { det["total_value"].clone() },
        },
    }))
}

async fn missing_cards(api: &ScannerApi, query: &str) -> Result<Value, ApiError> {
    let det = load_deck_detail(api, query).await?;
    let deck = &det["deck"];
    let arena = deck.get("kind").and_then(Value::as_str) == Some("arena");
    let fmt = deck.get("format").and_then(Value::as_str).unwrap_or("");
    let is_cmd = COMMANDER_FORMATS.iter().any(|f| f.eq_ignore_ascii_case(fmt));

    let mut missing = Vec::new();
    let mut copies_missing = 0i64;
    let mut cost_missing = 0.0f64;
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
            copies_missing += need;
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
                missing.push(json!({
                    "name": c["card_name"],
                    "missing": need,
                    "price_each": price,
                }));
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
        Ok(json!({
            "deck": deck["name"],
            "kind": "paper",
            "missing_cards": missing,
            "copies_missing": copies_missing,
            "cost_of_the_missing": (cost_missing * 100.0).round() / 100.0,
        }))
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
    Ok(json!({
        "kind": kind,
        "count": compact.len(),
        "ideas": compact,
    }))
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
    for a in add {
        let nm = a.get("name").and_then(Value::as_str).unwrap_or("").trim();
        let qty = a.get("quantity").and_then(Value::as_i64).unwrap_or(1).max(1);
        let search = api
            .get_query("/api/cards/search", &[("q", nm.to_string()), ("limit", "5".into())])
            .await?;
        let cards = search
            .get("cards")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let matched = cards
            .iter()
            .find(|c| front_name(c.get("name").and_then(Value::as_str).unwrap_or("")) == front_name(nm))
            .or_else(|| cards.first())
            .cloned();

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

async fn search_cards(api: &ScannerApi, args: &Map<String, Value>) -> Result<Value, ApiError> {
    let col = args.get("collection").and_then(Value::as_str).unwrap_or("paper");
    let area = if col == "arena" { "arena" } else { "paper" };
    let owned_only = args.get("owned_only").and_then(Value::as_bool).unwrap_or(true);
    let name = args.get("name").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
    let text = args.get("text").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
    let card_type = args.get("card_type").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
    let identity = args.get("identity").and_then(Value::as_str).unwrap_or("");
    let colors = args.get("colors").and_then(Value::as_str).unwrap_or("");
    let rarity = args.get("rarity").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
    let deck_format = args.get("deck_format").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
    let with_text = args.get("with_card_text").and_then(Value::as_bool).unwrap_or(false);
    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(30).clamp(1, 100) as usize;

    let max_ci = extract_ci_letters(identity);
    let req_cols = extract_ci_letters(colors);
    let want_colorless = colors.eq_ignore_ascii_case("c");

    if owned_only {
        let resp = api
            .get_query("/api/collection", &[("area", area.to_string()), ("limit", "0".into())])
            .await?;
        let items = resp.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
        let mut by_name: HashMap<String, Value> = HashMap::new();
        for it in items {
            let nm = it.get("card_name").and_then(Value::as_str).unwrap_or("");
            let tl = it.get("type_line").and_then(Value::as_str).unwrap_or("");
            let or = it.get("oracle_text").and_then(Value::as_str).unwrap_or("");
            let rr = it.get("rarity").and_then(Value::as_str).unwrap_or("");
            let ci = extract_ci_letters(it.get("color_identity").and_then(Value::as_str).unwrap_or(""));
            let cs = extract_ci_letters(it.get("colors").and_then(Value::as_str).unwrap_or(""));
            if !name.is_empty() && !nm.to_ascii_lowercase().contains(&name) { continue; }
            if !text.is_empty() && !or.to_ascii_lowercase().contains(&text) { continue; }
            if !card_type.is_empty() && !tl.to_ascii_lowercase().contains(&card_type) { continue; }
            if !rarity.is_empty() && !rr.eq_ignore_ascii_case(&rarity) { continue; }
            if !identity.is_empty() && !ci.is_subset(&max_ci) { continue; }
            if want_colorless && !cs.is_empty() { continue; }
            if !want_colorless && !req_cols.is_empty() && !req_cols.is_subset(&cs) { continue; }

            let key = nm.to_ascii_lowercase();
            let qty = it.get("quantity").and_then(Value::as_i64).unwrap_or(0);
            by_name
                .entry(key)
                .and_modify(|e| {
                    let prev = e.get("owned").and_then(Value::as_i64).unwrap_or(0);
                    e["owned"] = json!(prev + qty);
                })
                .or_insert_with(|| {
                    let mut row = json!({
                        "name": nm,
                        "owned": qty,
                        "type": tl,
                        "cost": it["mana_cost"],
                        "cmc": it["cmc"],
                        "rarity": rr,
                        "color_identity": it["color_identity"],
                        "price": if area == "arena" { Value::Null } else { it["price_usd"].clone() },
                    });
                    if with_text {
                        row["text"] = json!(or);
                    }
                    row
                });
        }
        let mut results: Vec<Value> = by_name.into_values().collect();
        results.sort_by(|a, b| {
            a.get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .cmp(b.get("name").and_then(Value::as_str).unwrap_or(""))
        });
        let total = results.len();
        results.truncate(limit);
        return Ok(json!({
            "collection": area,
            "owned_only": true,
            "matched": total,
            "cards": results,
        }));
    }

    // Catalog search
    let q = if !name.is_empty() { name.clone() } else { text.clone() };
    let resp = api
        .get_query("/api/cards/search", &[("q", q), ("limit", (limit * 3).min(200).to_string())])
        .await?;
    let cards = resp.get("cards").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for c in cards {
        let nm = c.get("name").and_then(Value::as_str).unwrap_or("");
        if !seen.insert(nm.to_ascii_lowercase()) { continue; }
        let tl = c.get("type_line").and_then(Value::as_str).unwrap_or("");
        let or = c.get("oracle_text").and_then(Value::as_str).unwrap_or("");
        let rr = c.get("rarity").and_then(Value::as_str).unwrap_or("");
        let ci = extract_ci_letters(c.get("color_identity").and_then(Value::as_str).unwrap_or(""));
        if !text.is_empty() && !or.to_ascii_lowercase().contains(&text) { continue; }
        if !card_type.is_empty() && !tl.to_ascii_lowercase().contains(&card_type) { continue; }
        if !rarity.is_empty() && !rr.eq_ignore_ascii_case(&rarity) { continue; }
        if !identity.is_empty() && !ci.is_subset(&max_ci) { continue; }
        if !deck_format.is_empty() {
            let leg = c
                .get("legalities")
                .and_then(Value::as_object)
                .and_then(|m| m.get(&deck_format))
                .and_then(Value::as_str)
                .unwrap_or("");
            if leg != "legal" && leg != "restricted" { continue; }
        }
        let mut row = json!({
            "name": nm,
            "type": tl,
            "cost": c["mana_cost"],
            "cmc": c["cmc"],
            "rarity": rr,
            "color_identity": c["color_identity"],
            "price": if area == "arena" { Value::Null } else { c["price_usd"].clone() },
        });
        if with_text {
            row["text"] = json!(or);
        }
        out.push(row);
        if out.len() >= limit { break; }
    }
    Ok(json!({
        "collection": area,
        "owned_only": false,
        "matched": out.len(),
        "cards": out,
    }))
}

async fn find_card(api: &ScannerApi, name: &str, collection: &str) -> Result<Value, ApiError> {
    let area = if collection == "arena" { "arena" } else { "paper" };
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
    let cat_resp = api
        .get_query("/api/cards/search", &[("q", name.to_string()), ("limit", "5".into())])
        .await?;
    let card_info = cat_resp
        .get("cards")
        .and_then(Value::as_array)
        .and_then(|arr| {
            arr.iter()
                .find(|c| front_name(c.get("name").and_then(Value::as_str).unwrap_or("")) == key)
                .or_else(|| arr.first())
        })
        .cloned();
    Ok(json!({
        "collection": area,
        "name": card_info.as_ref().and_then(|c| c.get("name")).cloned().unwrap_or_else(|| json!(name)),
        "total_owned": total_owned,
        "owned_entries": owned_entries.into_iter().map(|it| json!({
            "set": it["set_code"],
            "number": it["card_number"],
            "quantity": it["quantity"],
            "finish": it["finish"],
            "condition": it["condition"],
            "location": it["location"],
            "decks": it["decks"],
            "price": if area == "arena" { Value::Null } else { it["price_usd"].clone() },
        })).collect::<Vec<_>>(),
        "card": card_info.map(|c| json!({
            "type_line": c["type_line"],
            "mana_cost": c["mana_cost"],
            "cmc": c["cmc"],
            "rarity": c["rarity"],
            "color_identity": c["color_identity"],
            "oracle_text": c["oracle_text"],
            "legalities": c["legalities"],
            "price_usd": c["price_usd"],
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
    Ok(json!({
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
    }))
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
