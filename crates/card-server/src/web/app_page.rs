use crate::auth::{extract_session_cookie, hash_token};
use crate::state::AppState;
use axum::extract::State;
use axum::http::{header, HeaderMap};
use axum::response::{Html, IntoResponse, Redirect, Response};

const APP_CSS: &str = include_str!("../../../../web/app/app.css");
const APP_JS: &str = include_str!("../../../../web/app/app.js");
const SHARE_JS: &str = include_str!("../../../../web/app/share.js");

const FAVICON_SVG: &str = include_str!("../../../../web/app/favicon.svg");
const FAVICON_ICO: &[u8] = include_bytes!("../../../../web/app/favicon.ico");

/// The tab icon: every page links the SVG; browsers that ask for `/favicon.ico` get the ICO.
pub async fn favicon_svg() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "image/svg+xml"), (header::CACHE_CONTROL, "public, max-age=86400")], FAVICON_SVG)
}

pub async fn favicon_ico() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "image/x-icon"), (header::CACHE_CONTROL, "public, max-age=86400")], FAVICON_ICO)
}

pub async fn app_css() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], APP_CSS)
}

pub async fn app_js() -> impl IntoResponse {
    (
        [(
            header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        APP_JS,
    )
}

pub async fn share_js() -> impl IntoResponse {
    (
        [(
            header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        SHARE_JS,
    )
}

/// Authenticated main dashboard (`GET /`). Unauthenticated visitors redirect to `/login`.
pub async fn index_page(State(st): State<AppState>, headers: HeaderMap) -> Response {
    let authed = extract_session_cookie(&headers)
        .and_then(|raw| st.db.validate_session(&hash_token(&raw)).ok().flatten());
    if authed.is_none() {
        return Redirect::to("/login").into_response();
    }
    Html(APP_HTML).into_response()
}

/// Legacy station page redirect (`GET /scan/{id}` -> `/?tab=scanner`), so older Android builds
/// and bookmarks land on the Scanner tab instead of 404.
pub async fn legacy_scan_redirect() -> impl IntoResponse {
    Redirect::to("/?tab=scanner")
}

const APP_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width,initial-scale=1">
  <title>Card Scanner</title>
  <link rel="icon" type="image/svg+xml" href="/assets/favicon.svg">
  <link rel="stylesheet" href="/assets/app.css">
</head>
<body>
  <header class="topbar">
    <div class="brand">
      <span class="brand-dot"></span>
      Card Scanner
      <span class="pill" id="user-badge">...</span>
    </div>
    <nav class="main-nav">
      <button data-tab="collection" class="active">Collection</button>
      <button data-tab="decks">Decks</button>
      <button data-tab="trades">Trades</button>
      <button data-tab="scanner">Scanner</button>
      <button data-tab="sharing">Sharing &amp; Stations</button>
      <button data-tab="admin" id="nav-admin" hidden>Admin</button>
      <button id="btn-logout">Sign Out</button>
    </nav>
  </header>

  <main class="shell">
    <div id="setup-banner" class="panel setup-banner" hidden></div>
    <!-- ==================== COLLECTION ==================== -->
    <section id="tab-collection">
      <div class="panel filter-panel">
        <div class="filter-row">
          <div class="segmented" id="col-area-switch" title="Switch between your physical paper collection and MTG Arena digital collection">
            <button type="button" data-area="paper" class="active">Physical</button>
            <button type="button" data-area="arena">Arena</button>
          </div>
          <div class="segmented" id="col-subtabs">
            <button data-sub="inventory" class="active">Inventory</button>
            <button data-sub="stats">Statistics</button>
          </div>
          <input type="search" id="f-search" class="filter-search" placeholder="Search name, text, or set:MH3 type:elf rarity:mythic loc:&quot;Binder&quot; qty:>2 -set:CMM" title="Supports plain text and fielded queries: set:, name:, type:, rarity:, loc:, tag:, finish:, number:, qty:, cmc:, deck:, o:, and -negation">
          <label class="chip-toggle" title="Invert active filters (show cards NOT matching your search/filters)"><input type="checkbox" id="f-not"><span>Not</span></label>
          <div class="color-group">
            <div class="color-pips" id="f-colors" title="Color identity">
              <button type="button" class="pip-btn pip-W" data-c="W" title="White">W</button>
              <button type="button" class="pip-btn pip-U" data-c="U" title="Blue">U</button>
              <button type="button" class="pip-btn pip-B" data-c="B" title="Black">B</button>
              <button type="button" class="pip-btn pip-R" data-c="R" title="Red">R</button>
              <button type="button" class="pip-btn pip-G" data-c="G" title="Green">G</button>
              <button type="button" class="pip-btn pip-C" data-c="C" title="Colorless">C</button>
            </div>
            <div class="segmented" id="f-color-mode" title="Match ALL selected colors (AND) or ANY selected color (OR)">
              <button type="button" data-mode="and" class="active">AND</button>
              <button type="button" data-mode="or">OR</button>
            </div>
          </div>
          <label class="chip-toggle" title="Hide cards that a deck already uses (copies in a deck's own box leave copies elsewhere free)"><input type="checkbox" id="f-not-in-deck"><span>Not in a deck</span></label>
          <button class="sm ghost" id="f-clear">Clear</button>
        </div>

        <div class="filter-row nowrap-desktop">
          <details class="multi-filter" id="mf-type"><summary>Type ▾</summary><div class="multi-panel"></div></details>
          <details class="multi-filter" id="mf-rarity"><summary>Rarity ▾</summary><div class="multi-panel"></div></details>
          <details class="multi-filter" id="mf-set"><summary>Set ▾</summary><div class="multi-panel"></div></details>
          <details class="multi-filter" id="mf-finish"><summary>Finish ▾</summary><div class="multi-panel"></div></details>
          <details class="multi-filter" id="mf-location"><summary>Location ▾</summary><div class="multi-panel"></div></details>
          <details class="multi-filter" id="mf-tags"><summary>Tags ▾</summary><div class="multi-panel"></div></details>
          <span class="price-range" id="f-price-wrap" title="Price of one copy ($)">
            $<input type="number" id="f-pmin" min="0" step="0.5" placeholder="min">
            –<input type="number" id="f-pmax" min="0" step="0.5" placeholder="max">
          </span>
          <span class="spacer"></span>
          <div class="row" style="flex:0 0 auto;flex-wrap:nowrap;gap:0.4rem">
            <select id="col-sort" title="Sort cards">
              <option value="added">Last added</option>
              <option value="price_desc">Price: high to low</option>
              <option value="price_asc">Price: low to high</option>
              <option value="value_desc">Total value: high to low</option>
              <option value="value_asc">Total value: low to high</option>
              <option value="name">Name A–Z</option>
              <option value="name_desc">Name Z–A</option>
              <option value="qty_desc">Quantity: most first</option>
              <option value="qty_asc">Quantity: fewest first</option>
              <option value="rarity">Rarity: mythic first</option>
              <option value="set">Set &amp; number (A–Z)</option>
              <option value="set_desc">Set &amp; number (Z–A)</option>
              <option value="cmc">Mana value: low to high</option>
              <option value="cmc_desc">Mana value: high to low</option>
              <option value="finish">Finish (A–Z)</option>
              <option value="finish_desc">Finish (Z–A)</option>
              <option value="location">Location / Decks (A–Z)</option>
              <option value="location_desc">Location / Decks (Z–A)</option>
            </select>
            <select id="col-pagesize" title="Cards per page">
              <option value="48">48 / pg</option>
              <option value="100">100 / pg</option>
              <option value="250">250 / pg</option>
              <option value="500">500 / pg</option>
            </select>
            <div class="segmented" id="col-view-switch" title="Switch card image grid / list view">
              <button type="button" data-view="grid" class="active">Grid</button>
              <button type="button" data-view="list">List</button>
            </div>
          </div>
        </div>

        <div class="summary-bar">
          <div id="col-summary" class="muted">Loading...</div>
          <div id="paper-toolbar-actions" class="row">
            <label class="chip-toggle" id="col-select-all-label" title="Select or deselect all rows on this page (use Select All Shown in the bulk bar for all pages)"><input type="checkbox" id="col-select-all"><span>Select page</span></label>
            <select id="f-batch" title="Filter by import or scan batch" style="max-width:170px" hidden>
              <option value="">All batches</option>
            </select>
            <button class="sm danger" id="btn-remove-batch" hidden title="Remove all cards from this batch">Remove Batch</button>
            <select id="col-sellrate" title="Estimated buylist / store sell percentage">
              <option value="0">Sell %: Off</option>
              <option value="50">Sell 50%</option>
              <option value="60">Sell 60%</option>
              <option value="65">Sell 65%</option>
              <option value="70">Sell 70%</option>
              <option value="75">Sell 75%</option>
              <option value="80">Sell 80%</option>
              <option value="85">Sell 85%</option>
              <option value="90">Sell 90%</option>
            </select>
            <button class="sm primary" id="btn-quick-add">+ Quick Add</button>
            <select id="col-export" title="Export CSV (selected, filtered, or all)">
              <option value="">Export CSV ▾</option>
              <option value="standard">Standard CSV</option>
              <option value="moxfield">Moxfield CSV</option>
              <option value="archidekt">Archidekt CSV</option>
            </select>
            <button class="sm" id="btn-import-csv">Import CSV</button>
            <input type="file" id="csv-file-input" accept=".csv,text/csv" hidden>
          </div>
        </div>

        <div class="active-chips" id="active-chips"></div>

        <div class="arena-banner-inline" id="arena-bar" hidden>
          <div class="row" style="gap:0.65rem">
            <span class="pill arena">MTG ARENA</span>
            <span class="muted" id="arena-meta">No Arena export imported yet.</span>
            <div class="wc-group" id="arena-wildcards"></div>
          </div>
          <div class="row">
            <button class="sm primary" id="btn-arena-import" title="Choose mtga_collection.json and/or mtga_decks.json">Import from Arena</button>
            <input type="file" id="arena-file-input" accept=".json,application/json" multiple hidden>
          </div>
        </div>

        <div class="scanned-notice-inline" id="scanned-notice" hidden>
          <div class="row" style="gap:0.55rem">
            <span class="pill warn">SCANNED INVENTORY</span>
            <span id="scanned-notice-text" class="muted"></span>
          </div>
          <div class="row" style="gap:0.45rem">
            <button class="sm" id="btn-notice-check">Check Scanned Cards</button>
            <button class="sm primary" id="btn-notice-add">Add to Collection</button>
          </div>
        </div>
      </div>

      <!-- Bulk selection bar -->
      <div class="bulk-bar" id="bulk-bar" hidden>
        <strong id="bulk-count">0 selected</strong>
        <button class="sm" id="bulk-loc">Move Location</button>
        <button class="sm" id="bulk-add-tag">Add Tag</button>
        <button class="sm" id="bulk-rem-tag">Remove Tag</button>
        <button class="sm" id="bulk-cond">Set Condition</button>
        <button class="sm" id="bulk-deck">Add to Deck</button>
        <button class="sm" id="bulk-trade">Set Aside for Trade</button>
        <button class="sm danger" id="bulk-del">Delete</button>
        <span class="spacer"></span>
        <button class="sm" id="bulk-select-all">Select All Shown</button>
        <button class="sm ghost" id="bulk-clear">Clear</button>
      </div>

      <div id="col-inventory-wrap">
        <div id="col-content"><div class="empty-state">Loading your collection...</div></div>
        <div class="pager" id="col-pager" hidden>
          <button id="pg-first">&laquo; First</button>
          <button id="pg-prev">&lsaquo; Prev</button>
          <span class="muted" id="pg-text"></span>
          <button id="pg-next">Next &rsaquo;</button>
          <button id="pg-last">Last &raquo;</button>
        </div>
      </div>

      <div id="col-stats-view" hidden></div>
    </section>

    <!-- ==================== DECKS ==================== -->
    <section id="tab-decks" hidden>
      <div id="deck-gallery-view">
        <div class="panel">
          <div class="row-between">
            <div class="row" style="flex:1">
              <div class="segmented" id="deck-kind-switch" title="Filter Physical paper decks vs MTG Arena decks">
                <button type="button" data-kind="all" class="active">All</button>
                <button type="button" data-kind="paper">Physical</button>
                <button type="button" data-kind="arena">Arena</button>
              </div>
              <input type="search" id="deck-search" style="min-width:220px;flex:1;max-width:320px" placeholder="Filter decks or commanders...">
              <select id="deck-filter-fmt">
                <option value="">All formats</option>
                <option value="commander">Commander</option>
                <option value="standard">Standard</option>
                <option value="modern">Modern</option>
                <option value="pioneer">Pioneer</option>
                <option value="pauper">Pauper</option>
                <option value="legacy">Legacy</option>
                <option value="vintage">Vintage</option>
                <option value="historic">Historic</option>
                <option value="brawl">Brawl</option>
                <option value="standardbrawl">Standard Brawl</option>
                <option value="timeless">Timeless</option>
                <option value="alchemy">Alchemy</option>
                <option value="oathbreaker">Oathbreaker</option>
                <option value="casual">Casual</option>
              </select>
              <select id="deck-sort">
                <option value="changed">Last updated</option>
                <option value="name">Name A–Z</option>
                <option value="owned">Most owned %</option>
                <option value="missing">Fewest missing</option>
                <option value="value">Value: high to low</option>
                <option value="cards">Card count</option>
              </select>
            </div>
            <div class="row">
              <button id="btn-deck-ideas" title="Precons, the commanders your collection builds, and decks that play a card, ranked by what you own">What Can I Build?</button>
              <button id="btn-deck-average" title="Start a Commander deck from EDHREC's average deck for a commander">+ EDHREC Average</button>
              <button id="btn-deck-url" title="Start a deck from a public Moxfield or Archidekt deck">+ From URL</button>
              <button class="primary" id="btn-new-deck">+ New Deck</button>
            </div>
          </div>
        </div>
        <div class="deck-grid" id="deck-grid"><div class="skeleton" role="status" aria-label="Loading your decks"><div class="skel-row"><span class="skel skel-thumb"></span><span class="skel skel-line"></span><span class="skel skel-short"></span></div><div class="skel-row"><span class="skel skel-thumb"></span><span class="skel skel-line"></span><span class="skel skel-short"></span></div><div class="skel-row"><span class="skel skel-thumb"></span><span class="skel skel-line"></span><span class="skel skel-short"></span></div><div class="skel-row"><span class="skel skel-thumb"></span><span class="skel skel-line"></span><span class="skel skel-short"></span></div></div></div>
      </div>

      <div id="deck-builder-view" hidden>
        <div class="row" style="margin-bottom:0.75rem">
          <button id="btn-deck-back">&larr; All Decks</button>
        </div>
        <div class="deck-hero" id="deck-hero">
          <div class="deck-hero-inner">
            <div style="flex:1;min-width:260px">
              <div class="row" style="margin-bottom:0.4rem">
                <input id="db-name" style="font-size:1.15rem;font-weight:800;min-width:240px">
                <select id="db-format">
                  <option value="commander">Commander</option>
                  <option value="standard">Standard</option>
                  <option value="modern">Modern</option>
                  <option value="pioneer">Pioneer</option>
                  <option value="pauper">Pauper</option>
                  <option value="legacy">Legacy</option>
                  <option value="vintage">Vintage</option>
                  <option value="historic">Historic</option>
                  <option value="brawl">Brawl</option>
                  <option value="standardbrawl">Standard Brawl</option>
                  <option value="timeless">Timeless</option>
                  <option value="alchemy">Alchemy</option>
                  <option value="oathbreaker">Oathbreaker</option>
                  <option value="casual">Casual</option>
                </select>
                <input id="db-location" list="db-location-list" placeholder="Deck box / location" style="width:170px" title="Optional: link this deck (e.g. a Pre-Con) to a physical box/location so only copies in that location count as in this deck">
                <datalist id="db-location-list"></datalist>
                <button class="sm" id="db-save-meta">Save</button>
                <label class="chip-toggle" title="Only count copies matching the exact set/printing"><input type="checkbox" id="db-exact-set"><span>Exact Set</span></label>
                <button type="button" class="sm" id="db-legality-btn" hidden></button>
                <span id="db-pips"></span>
              </div>
              <div id="db-totals" class="muted"></div>
              <div id="db-legality-box" class="legality-box" hidden></div>
            </div>
            <div class="row">
              <button class="primary" id="db-add-card">+ Add Cards</button>
              <button id="db-import">Import List</button>
              <button id="db-suggest" title="Cards EDHREC sees played with this deck's commander">Suggestions</button>
              <button id="db-popular" title="Public decks on Archidekt and Moxfield with this commander or of this format">Popular Decks</button>
              <button id="db-arena" title="The deck as text for MTG Arena's Import, and what it costs in wildcards">Arena&hellip;</button>
              <select id="db-export">
                <option value="">Export ▾</option>
                <option value="text">Decklist (.txt)</option>
                <option value="arena">MTG Arena (.txt)</option>
                <option value="buylist">Buy List (Missing)</option>
              </select>
              <button id="db-dup">Duplicate</button>
              <button class="danger" id="db-del">Delete</button>
            </div>
          </div>
        </div>

        <div class="panel">
          <div class="row-between">
            <div style="flex:1;min-width:240px;max-width:460px">
              <div class="muted" style="font-weight:700;font-size:0.78rem;text-transform:uppercase">Mana Curve (Non-lands)</div>
              <div class="mana-curve" id="db-curve"></div>
            </div>
            <div class="row">
              <div class="segmented" id="db-view-switch">
                <button type="button" data-view="columns" class="active">Columns</button>
                <button type="button" data-view="stacks">Visual Stacks</button>
              </div>
              <div class="segmented" id="db-group-switch">
                <button type="button" data-group="type" class="active">By Type</button>
                <button type="button" data-group="cost">By Mana</button>
                <button type="button" data-group="color">By Color</button>
              </div>
            </div>
          </div>
        </div>

        <div id="db-cards"></div>
      </div>
    </section>

    <!-- ==================== TRADES ==================== -->
    <section id="tab-trades" hidden>
      <div class="panel">
        <div class="row-between">
          <div class="segmented" id="trades-subtabs">
            <button type="button" data-sub="open" class="active">Open Trades <span class="badge-cnt" id="trades-open-badge">0</span></button>
            <button type="button" data-sub="spares">Find Spare Cards</button>
            <button type="button" data-sub="history">History <span class="badge-cnt" id="trades-hist-badge">0</span></button>
            <button type="button" data-sub="others" title="Other people's collections, imported from their file: browse them, receive their cards in a trade, or put them on the buy list">Others' Collections</button>
            <button type="button" data-sub="buy">Buy List <span class="badge-cnt" id="trades-buy-badge">0</span></button>
          </div>
          <span class="muted" id="trades-summary"></span>
        </div>
      </div>

      <div id="trades-panel-open">
        <div id="trades-open-list"><div class="skeleton" role="status" aria-label="Loading open trades"><div class="skel-row"><span class="skel skel-thumb"></span><span class="skel skel-line"></span><span class="skel skel-short"></span></div><div class="skel-row"><span class="skel skel-thumb"></span><span class="skel skel-line"></span><span class="skel skel-short"></span></div><div class="skel-row"><span class="skel skel-thumb"></span><span class="skel skel-line"></span><span class="skel skel-short"></span></div><div class="skel-row"><span class="skel skel-thumb"></span><span class="skel skel-line"></span><span class="skel skel-short"></span></div></div></div>
      </div>

      <div id="trades-panel-spares" hidden>
        <div class="panel">
          <div class="row-between" style="margin-bottom:0.65rem">
            <div class="segmented" id="spares-presets">
              <button type="button" data-preset="free" class="active">Not in a deck</button>
              <button type="button" data-preset="extra1">Keep 1</button>
              <button type="button" data-preset="extra4">Keep 4</button>
              <button type="button" data-preset="buylist">Buylist offers</button>
              <button type="button" data-preset="all">All free</button>
            </div>
            <div class="row">
              <span class="muted" id="spares-summary"></span>
              <button class="sm primary" id="btn-spares-trade" disabled>Set Aside Selected for Trade</button>
            </div>
          </div>
          <div class="row">
            <input type="search" id="spares-q" placeholder="Filter by card name, set, location..." style="flex:1;min-width:200px">
            <label class="muted">Min $<input type="number" id="spares-min" min="0" step="0.5" placeholder="0" style="width:76px"></label>
            <select id="spares-sort">
              <option value="value">Highest total value</option>
              <option value="price">Highest single price</option>
              <option value="buylist">Highest buylist</option>
              <option value="qty">Most spare copies</option>
              <option value="name">Name A–Z</option>
            </select>
            <button class="sm" id="btn-spares-refresh">Search</button>
          </div>
        </div>
        <div id="spares-list"><div class="empty-state">Choose a preset to find tradable spare cards.</div></div>
      </div>

      <div id="trades-panel-history" hidden>
        <div id="trades-history-list"><div class="skeleton" role="status" aria-label="Loading the trade history"><div class="skel-row"><span class="skel skel-thumb"></span><span class="skel skel-line"></span><span class="skel skel-short"></span></div><div class="skel-row"><span class="skel skel-thumb"></span><span class="skel skel-line"></span><span class="skel skel-short"></span></div><div class="skel-row"><span class="skel skel-thumb"></span><span class="skel skel-line"></span><span class="skel skel-short"></span></div><div class="skel-row"><span class="skel skel-thumb"></span><span class="skel skel-line"></span><span class="skel skel-short"></span></div></div></div>
      </div>

      <div id="trades-panel-others" hidden>
        <div class="panel">
          <div class="row-between" style="margin-bottom:0.5rem">
            <div>
              <strong>Someone else's collection</strong>
              <div class="muted" style="font-size:0.82rem">Import their Moxfield, ManaBox, Archidekt or Card Scanner CSV to browse it, receive cards in a trade, or put them on the buy list. Kept apart from your collection: nothing here changes it.</div>
            </div>
            <div class="row">
              <input id="others-name" placeholder="Whose is it? (name)" style="width:200px">
              <button class="sm primary" id="btn-others-import">Import CSV…</button>
              <input type="file" id="others-file" accept=".csv,text/csv" hidden>
            </div>
          </div>
          <div id="others-list"><div class="skeleton" role="status" aria-label="Loading others' collections"><div class="skel-row"><span class="skel skel-thumb"></span><span class="skel skel-line"></span><span class="skel skel-short"></span></div><div class="skel-row"><span class="skel skel-thumb"></span><span class="skel skel-line"></span><span class="skel skel-short"></span></div></div></div>
        </div>
        <div class="panel" id="others-browse" hidden>
          <div class="row-between" style="margin-bottom:0.5rem">
            <h2 style="margin:0" id="others-title"></h2>
            <div class="row">
              <span class="muted" id="others-summary"></span>
              <button class="sm" id="others-prev">&#8249;</button>
              <button class="sm" id="others-next">&#8250;</button>
              <button class="sm ghost" id="others-close">Close</button>
            </div>
          </div>
          <div class="row" style="margin-bottom:0.5rem">
            <input type="search" id="others-search" placeholder="Name, set, type, rarity…" style="flex:1;min-width:200px">
            <select id="others-sort">
              <option value="name">Name</option>
              <option value="price">Highest total value</option>
              <option value="price_each">Highest single price</option>
              <option value="set">Set</option>
              <option value="quantity">Most copies</option>
            </select>
          </div>
          <div id="others-cards"></div>
        </div>
      </div>

      <div id="trades-panel-buy" hidden>
        <div class="panel">
          <div class="row-between" style="margin-bottom:0.5rem">
            <div><strong>Buy list</strong> <span class="muted" id="buy-summary"></span></div>
            <div class="row">
              <select id="buy-export" title="Download the buy list as a file for another site or app"></select>
              <button class="sm danger" id="buy-clear">Empty the list</button>
            </div>
          </div>
          <div id="buy-list"><div class="skeleton" role="status" aria-label="Loading the buy list"><div class="skel-row"><span class="skel skel-thumb"></span><span class="skel skel-line"></span><span class="skel skel-short"></span></div><div class="skel-row"><span class="skel skel-thumb"></span><span class="skel skel-line"></span><span class="skel skel-short"></span></div><div class="skel-row"><span class="skel skel-thumb"></span><span class="skel skel-line"></span><span class="skel skel-short"></span></div><div class="skel-row"><span class="skel skel-thumb"></span><span class="skel skel-line"></span><span class="skel skel-short"></span></div></div></div>
        </div>
      </div>
    </section>

    <!-- ==================== SCANNER ==================== -->
    <section id="tab-scanner" hidden>
      <div class="scan-alert" id="scan-alert" role="alert" hidden>
        <div class="scan-alert-text"><strong id="scan-alert-title"></strong> <div id="scan-alert-msg"></div></div>
        <div class="row" style="gap:0.4rem" id="scan-alert-actions"></div>
        <button class="ghost" id="scan-alert-close" title="Dismiss" aria-label="Dismiss">&times;</button>
      </div>
      <div class="grid2" id="scan-grid">
        <div class="panel">
          <div class="row-between" style="margin-bottom:0.65rem">
            <h2 style="margin:0">Live Camera Station <span class="pill muted" id="st-status-pill">No station</span></h2>
            <div class="row">
              <button class="sm" id="btn-scan-sound" title="Toggle scan chime sounds">Sound: On</button>
              <button class="sm" id="btn-scan-upload" title="Scan a card image file through Rust PP-OCRv6">Upload Photo</button>
              <input type="file" id="scan-upload-input" accept="image/*" hidden>
              <button class="sm" id="btn-scan-undo" title="Undo the last scanned card (Ctrl+Z)">Undo Last</button>
            </div>
          </div>

          <div class="row" style="margin-bottom:0.65rem">
            <select id="station-select" style="min-width:190px"></select>
            <select id="webcam-device" hidden title="Choose camera device" style="max-width:190px"></select>
            <button id="btn-claim" hidden>Use Station</button>
            <button id="btn-release" hidden>Release</button>
            <button class="sm" id="btn-st-rename" hidden title="Give this station a name of your own">Rename</button>
            <button class="sm danger" id="btn-st-forget" hidden title="Remove this station from the list (it must be off)">Forget</button>
            <button class="primary big" id="btn-capture">Capture</button>
            <button class="big" id="btn-autocap">Auto-Capture: Off</button>
            <button class="sm" id="btn-webcam-mirror" hidden title="Mirror live preview (captured image is never flipped)">Mirror: On</button>
            <button class="sm" id="btn-rotate">Rotate 90&deg;</button>
            <button class="sm" id="btn-focus-lock">Lock Focus</button>
          </div>

          <div class="scan-telemetry-bar" id="scan-telemetry-bar">
            <span class="pill muted" id="scan-queue-pill">Queue: 0</span>
            <span class="t-sep">|</span>
            <span id="scan-last-read">Last read: —</span>
            <span class="t-sep">|</span>
            <span id="scan-perf-stats">Index ready</span>
          </div>

          <div class="video-box" id="video-box"><span class="muted">Select a connected station or click <b>Upload Photo</b> to test OCR</span></div>

          <details class="hw-details" id="hw-controls">
            <summary>Scan Settings &amp; Camera Area</summary>

            <div class="hw-section">
              <h4>Scan Destination &amp; Defaults</h4>
              <div class="row">
                <div class="segmented" id="scan-mode-switch" title="Stage scanned cards in Scanned Inventory to check and assign a location first, or add directly to your collection">
                  <button type="button" data-staging="true" class="active">Scanned Inventory (Check First)</button>
                  <button type="button" data-staging="false">Direct to Collection</button>
                </div>
                <input id="pref-loc" placeholder="Default binder / box" style="width:160px">
                <select id="pref-cond">
                  <option>Near Mint</option><option>Lightly Played</option><option>Moderately Played</option><option>Heavily Played</option>
                </select>
                <label class="muted">High-value chime $<input type="number" id="pref-hv" min="0" step="1" value="5" style="width:62px"></label>
                <button class="sm primary" id="btn-save-prefs">Save</button>
              </div>
              <div class="row" style="margin-top:0.45rem">
                <label class="muted" title="The same card &amp; finish taken twice by a station faster than this is one card photographed twice (a real drop takes about a second, so identical cards in a sorted stack are still all counted). Measured between the times the pictures were taken. 0 = off">Double-scan guard
                  <input type="number" id="pref-dup-ms" min="0" max="60000" step="50" value="1000" style="width:70px">ms
                </label>
                <select id="pref-dup-action" title="Action when a rapid duplicate scan is detected">
                  <option value="review">Send to Review</option>
                  <option value="skip">Skip Duplicate</option>
                  <option value="pause">Pause Auto-Capture</option>
                </select>
                <label class="muted" title="Delete capture photos after N days, except the scans of cards in your collection (a sale picture shows them; they go when the card does). 0 keeps every photo.">Keep photos
                  <input type="number" id="pref-ret-days" min="0" max="3650" value="30" style="width:62px">d
                </label>
              </div>
            </div>

            <div class="hw-section">
              <h4>Camera Focus &amp; Card Area</h4>
              <div class="row">
                <button class="sm" id="btn-focus-reset">Reset Autofocus</button>
                <button class="sm" id="btn-lock-area" title="Lock detection box to the currently detected card">Lock Card Area</button>
                <button class="sm" id="btn-unlock-area">Unlock Area</button>
              </div>
              <p class="muted" style="margin:0.45rem 0 0">This station's own settings (focus checks, scanning behaviour, the card dropper): <button type="button" class="sm ghost" id="lnk-station-settings">Sharing &amp; Stations &gt; Settings</button></p>
            </div>
          </details>
        </div>

        <div class="panel">
          <div class="row-between" style="margin-bottom:0.55rem">
            <div class="segmented" id="scan-right-tabs">
              <button type="button" data-panel="tray" class="active">Scanned Inventory <span class="badge-cnt" id="tray-badge">0</span></button>
              <button type="button" data-panel="review">Review Queue <span class="badge-cnt" id="review-badge">0</span></button>
            </div>
            <span class="muted" id="tray-val-summary"></span>
          </div>

          <!-- Scanned Inventory Panel (not in Collection yet — check, edit, then Add to Collection) -->
          <div id="panel-scan-tray">
            <div class="tray-toolbar" id="tray-commit-bar" hidden>
              <div class="row" style="gap:0.4rem;flex:1;min-width:0">
                <input type="search" id="tray-search" placeholder="Filter scanned cards..." style="flex:1;min-width:120px">
                <select id="tray-station-filter" hidden title="Filter by camera station"></select>
                <select id="tray-sort" title="Sort scanned inventory">
                  <option value="newest">Newest</option>
                  <option value="oldest">Oldest</option>
                  <option value="name">Name A–Z</option>
                  <option value="price_desc">Price High</option>
                  <option value="price_asc">Price Low</option>
                  <option value="qty_desc">Qty High</option>
                  <option value="set">Set &amp; #</option>
                </select>
              </div>
              <div class="row" style="gap:0.35rem">
                <button class="sm primary" id="btn-tray-commit" title="Move checked scanned cards to Collection and assign a location">Add to Collection</button>
                <button class="sm" id="btn-tray-modal" title="Open full-width Scanned Inventory checker">Full View</button>
                <button class="sm ghost" id="btn-tray-clear" title="Clear scanned inventory">Clear</button>
              </div>
            </div>
            <div id="scan-reading"></div>
            <div id="scan-feed"><div class="muted">Waiting for live captures... Scanned cards land here so you can check them before moving to Collection.</div></div>
          </div>

          <!-- Visual Review Queue Panel -->
          <div id="panel-scan-review" hidden>
            <div id="review-workspace"><div class="empty-state">Review queue is empty — all scans matched!</div></div>
          </div>
        </div>
      </div>
    </section>

    <!-- ==================== SHARING & STATIONS ==================== -->
    <section id="tab-sharing" hidden>
      <div class="grid2-even">
        <div class="panel">
          <h2>View-Only Share Links</h2>
          <p class="muted" style="margin-top:0">Share a live read-only view of your collection or decks with friends — card pictures and filters included, zero edit permissions.</p>
          <div class="row" style="margin-bottom:0.85rem">
            <input id="sh-label" placeholder="Label (e.g. Trade Binder)" style="flex:1">
            <select id="sh-scope">
              <option value="collection+decks">Collection + Decks</option>
              <option value="collection">Collection Only</option>
              <option value="decks">Decks Only</option>
            </select>
            <label class="chip-toggle"><input type="checkbox" id="sh-prices" checked><span>Prices</span></label>
            <label class="chip-toggle"><input type="checkbox" id="sh-locs"><span>Locations</span></label>
            <label class="chip-toggle" title="The photos of your scanned cards"><input type="checkbox" id="sh-scans"><span>Scans</span></label>
            <button class="primary" id="btn-create-share">Create Link</button>
          </div>
          <div id="shares-list"></div>
        </div>
        <div class="panel">
          <h2>Stations</h2>
          <p class="muted" style="margin-top:0">The camera stations you can scan with. <b>Camera settings</b> opens a station's own page: the camera, its resolution and the crop around the card.</p>
          <div id="stations-list"><div class="muted">Loading...</div></div>
        </div>
        <div class="panel">
          <h2>Camera Station Tokens</h2>
          <p class="muted" style="margin-top:0">Pair a personal camera station (scans go straight to your account) or, as admin, a shared station anyone can claim. Leave the custom token blank to auto-generate a secure key.</p>
          <div class="row" style="margin-bottom:0.85rem">
            <input id="tok-name" placeholder="Station label (e.g. Desk Cam)" style="flex:1;min-width:150px">
            <input id="tok-custom" placeholder="Custom token (optional)" style="flex:1;min-width:150px" autocomplete="off">
            <label class="chip-toggle" id="tok-shared-wrap" hidden><input type="checkbox" id="tok-shared"><span>Shared</span></label>
            <button class="primary" id="btn-create-token">Save / Generate</button>
          </div>
          <div id="tok-created" class="panel" style="background:var(--bg-deep);border-color:var(--accent)" hidden></div>
          <div id="tokens-list"></div>
        </div>
      </div>

      <div class="panel" id="station-settings" style="margin-top:0.9rem" hidden>
        <div class="row-between">
          <h2 style="margin:0">Station Settings: <span id="ss-name"></span> <span class="pill muted" id="ss-online"></span></h2>
          <button class="sm ghost" id="btn-ss-close">Close</button>
        </div>
        <p class="muted" id="ss-offline-note" style="margin:0.35rem 0 0" hidden>The station is offline: switches are kept and sent when it connects; focus checks, feeders and test drops need it online.</p>

        <div class="hw-section">
          <h4>Focus Checks</h4>
          <div class="row">
            <label class="muted" title="With the focus locked: every N captures, try one focus step and keep it when the card is clearly sharper; also checks the focus before the first card of each run. 0 = off">Focus check every <input type="number" id="inp-refocus-n" min="0" max="100" value="0" style="width:60px"> cards</label>
            <button class="sm" id="btn-set-refocus">Apply</button>
          </div>
          <div class="row" style="margin-top:0.45rem">
            <label class="muted" title="With the focus locked: when the last 3 cards are all less sharp than this share of the cards before them, find the focus again (a full sweep, at most once a minute). 0 = off">Refocus when cards get blurrier than <input type="number" id="inp-refocus-drop" min="0" max="90" step="5" value="0" style="width:56px">% of before</label>
            <button class="sm" id="btn-set-refocus-drop">Apply</button>
          </div>
        </div>

        <div class="hw-section">
          <h4>Scanning Behaviour</h4>
          <div class="row">
            <label class="chip-toggle" title="On: the station goes on to the next card as soon as one is sent. Off: each card waits until its answer is checked (Add / Skip in the review queue) before the dropper releases the next one"><input type="checkbox" id="chk-fast-scan"><span>Fast scan</span></label>
            <label class="chip-toggle" title="A face-down card stops auto-capture (a stop sign at the end of a pile). Off: it is read like any other card"><input type="checkbox" id="chk-stop-back"><span>Stop at a card back</span></label>
            <label class="chip-toggle" title="Every card lies the same way up under this camera: a card is never read as upside down (faster, and no upside-down mistakes)"><input type="checkbox" id="chk-same-way"><span>Cards all the same way up</span></label>
            <label class="chip-toggle" title="Save the frames around doubtful moments (no card ready for 2 s, a card gone right after its capture) on the station, in data/debug_frames, and send each capture's whole frame with it (kept with the capture on the server)"><input type="checkbox" id="chk-debug-trace"><span>Debug trace</span></label>
          </div>
        </div>

        <div class="hw-section">
          <h4>Card Dropper (Feeder)</h4>
          <div class="row" style="margin-bottom:0.45rem">
            <label class="chip-toggle"><input type="checkbox" id="chk-dropper-en"><span>Dropper Enabled</span></label>
            <button class="sm primary" id="btn-drop-test">Test Drop Card</button>
            <button class="sm" id="btn-find-feeders">Find Feeders on LAN</button>
            <button class="sm" id="btn-forget-feeder" title="Forget the paired feeder on this station (the feeder forgets the station on its own page)">Forget Feeder</button>
            <span class="muted" id="dropper-status"></span>
          </div>
          <div id="feeders-list"></div>
        </div>
      </div>

      <div class="panel" style="margin-top:0.9rem">
        <h2>AI Assistant (MCP) API Tokens</h2>
        <p class="muted" style="margin-top:0">Connect Claude Desktop, Claude Code, or any MCP client to your personal collection and decks via the native Rust <span class="mono">card-mcp</span> server. Tokens are read-only by default unless you enable deck edits.</p>
        <div class="row" style="margin-bottom:0.85rem">
          <input id="api-tok-label" placeholder="Assistant label (e.g. Claude Desktop)" style="flex:1;min-width:180px">
          <label class="chip-toggle" title="Allow creating and editing decks via MCP (collection &amp; admin remain read-only)"><input type="checkbox" id="api-tok-writes"><span>Allow Deck Edits</span></label>
          <button class="primary" id="btn-create-api-token">Generate API Token</button>
        </div>
        <div id="api-tok-created" class="panel" style="background:var(--bg-deep);border-color:var(--accent)" hidden></div>
        <div id="api-tokens-list"></div>
      </div>
    </section>

    <!-- ==================== ADMIN ==================== -->
    <section id="tab-admin" hidden>
      <div class="admin-layout">
        <aside class="panel admin-nav" id="admin-nav">
          <div class="admin-nav-title">Server Admin</div>
          <button type="button" data-admin="overview" class="active">Overview</button>
          <button type="button" data-admin="users">Users &amp; Stations</button>
          <button type="button" data-admin="reading">Card Recognition</button>
          <button type="button" data-admin="carddata">Card Data &amp; Prices</button>
          <button type="button" data-admin="schedules">Auto-Schedules</button>
          <button type="button" data-admin="storage">Storage &amp; Backups</button>
          <button type="button" data-admin="program" id="admin-nav-program" hidden>Program</button>
        </aside>

        <div class="admin-content">
          <!-- 1. Overview -->
          <div class="admin-sec" id="admin-sec-overview">
            <div class="panel">
              <h2>Server Overview</h2>
              <p class="muted" style="margin-top:0">Live health across users, camera stations, card recognition, catalog data, prices, and storage. Click any card to jump to its settings.</p>
              <div class="kpi-grid" id="admin-overview-grid">
                <div class="kpi-card clickable" data-jump="users">
                  <div class="kpi-label">Users &amp; Stations</div>
                  <div class="kpi-val" id="ov-users">—</div>
                  <div class="kpi-sub" id="ov-stations">Loading...</div>
                </div>
                <div class="kpi-card clickable" data-jump="carddata">
                  <div class="kpi-label">Scryfall Catalog</div>
                  <div class="kpi-val" id="ov-catalog">—</div>
                  <div class="kpi-sub" id="ov-index">Loading...</div>
                </div>
                <div class="kpi-card clickable" data-jump="carddata">
                  <div class="kpi-label">Price Source</div>
                  <div class="kpi-val accent" id="ov-price">—</div>
                  <div class="kpi-sub" id="ov-shops">Loading...</div>
                </div>
                <div class="kpi-card clickable" data-jump="reading">
                  <div class="kpi-label">Recognition Engine</div>
                  <div class="kpi-val" id="ov-reading">—</div>
                  <div class="kpi-sub" id="ov-ai">Loading...</div>
                </div>
                <div class="kpi-card clickable" data-jump="schedules">
                  <div class="kpi-label">Auto-Schedules</div>
                  <div class="kpi-val" id="ov-sched">—</div>
                  <div class="kpi-sub" id="ov-sched-sub">Loading...</div>
                </div>
                <div class="kpi-card clickable" data-jump="storage">
                  <div class="kpi-label">Disk Storage</div>
                  <div class="kpi-val" id="ov-storage">—</div>
                  <div class="kpi-sub" id="ov-storage-sub">Loading...</div>
                </div>
              </div>
            </div>
          </div>

          <!-- 2. Users & Stations -->
          <div class="admin-sec" id="admin-sec-users" hidden>
            <div class="panel">
              <h2>Create User Account</h2>
              <div class="admin-form-grid">
                <div class="field"><label>Username</label><input id="nu-user" placeholder="e.g. alex" autocomplete="off"></div>
                <div class="field"><label>Display Name</label><input id="nu-name" placeholder="e.g. Alex" autocomplete="off"></div>
                <div class="field"><label>Password (min 8 chars)</label><input id="nu-pass" type="password" placeholder="At least 8 characters" autocomplete="new-password"></div>
                <div class="field"><label>Role</label><select id="nu-role"><option value="member">Member</option><option value="admin">Admin</option></select></div>
              </div>
              <div class="row" style="margin-top:0.8rem">
                <button class="primary" id="btn-create-user">Add User</button>
                <span class="muted">Each user gets an isolated collection, decks, trades, and backup folder.</span>
              </div>
            </div>

            <div class="panel">
              <h2>Users</h2>
              <div id="admin-users"><div class="muted">Loading users...</div></div>
            </div>

            <div class="panel">
              <h2>Camera Stations Ownership</h2>
              <p class="muted" style="margin-top:0">Assign a camera station to a specific user (personal) or set it to <strong>Shared</strong> so any signed-in user can claim it.</p>
              <div id="admin-stations"><div class="muted">Loading stations...</div></div>
            </div>
          </div>

          <!-- 3. Card Recognition (3-Step Pipeline) -->
          <div class="admin-sec" id="admin-sec-reading" hidden>
            <div class="panel">
              <h2><span class="step-badge">1</span> Picture Fingerprint &amp; Pre-Modern Shield Index</h2>
              <p class="muted" id="reading-idx-summary" style="margin-top:0">Matches each card photo against every Scryfall printing in milliseconds.</p>
              <div class="switch-list">
                <label class="switch-row">
                  <span><strong>Read cards by picture fingerprint</strong><div class="muted">Compare captured card art against the local image index (117k+ printings &amp; DFC backs).</div></span>
                  <input type="checkbox" id="rd-use-picture" checked>
                </label>
                <label class="switch-row">
                  <span><strong>Accept clear picture-only matches</strong><div class="muted">When the visual match is decisive, accept it even without bottom-strip OCR confirmation.</div></span>
                  <input type="checkbox" id="rd-picture-alone" checked>
                </label>
                <label class="switch-row">
                  <span><strong>Pre-modern set-symbol (shield) tiebreaker (1993–2014)</strong><div class="muted">When whole-card art ties across pre-2015 reprints, compare the expansion symbol crop.</div></span>
                  <input type="checkbox" id="rd-premodern" checked>
                </label>
              </div>
            </div>

            <div class="panel">
              <h2><span class="step-badge">2</span> Local OCR (PP-OCRv6) <span class="pill muted" id="rd-ocr-pill">Checking...</span></h2>
              <div class="switch-list">
                <label class="switch-row">
                  <span><strong>Run local bottom-strip &amp; title OCR</strong><div class="muted">Reads collector numbers, set codes, and card titles locally on CPU/GPU via ONNX Runtime.</div></span>
                  <input type="checkbox" id="rd-use-ocr" checked>
                </label>
              </div>
              <div class="row" style="margin-top:0.85rem">
                <button class="primary" id="btn-save-reading">Save Recognition Settings</button>
              </div>
            </div>

            <div class="panel">
              <h2><span class="step-badge">3</span> Search with AI (Optional)</h2>
              <p class="muted" style="margin-top:0">Adds a "Search with AI" button to the review screen: the card's picture is sent to this provider only when someone presses it (scanning never sends one). Off by default.</p>
              <div class="admin-form-grid">
                <div class="field"><label>Provider</label>
                  <select id="ai-provider">
                    <option value="none">Disabled (Local Engine Only)</option>
                    <option value="openai">OpenAI (GPT-4o-mini)</option>
                    <option value="gemini">Google Gemini (2.5 Flash)</option>
                    <option value="anthropic">Anthropic Claude</option>
                    <option value="ollama">Local Ollama</option>
                  </select>
                </div>
                <div class="field"><label>Model <button type="button" id="btn-ai-models" style="margin-left:0.4rem;padding:0.1rem 0.45rem;font-size:0.75rem">Load Models</button></label>
                  <select id="ai-model-pick"></select>
                  <input id="ai-model" placeholder="Custom model id (e.g. gemini-2.5-flash)" style="margin-top:0.35rem" hidden>
                  <div id="ai-models-note" class="muted" style="font-size:0.76rem;margin-top:0.2rem"></div>
                </div>
                <div class="field"><label>Base URL (Ollama / custom)</label><input id="ai-url" placeholder="http://127.0.0.1:11434"></div>
                <div class="field"><label>API Key <span id="ai-key-status" class="muted"></span> <button type="button" id="btn-ai-clear-key" style="margin-left:0.35rem;padding:0.1rem 0.4rem;font-size:0.72rem" hidden>Clear</button></label><input id="ai-key" type="password" placeholder="Leave blank to keep saved key"></div>
              </div>
              <details style="margin-top:0.7rem">
                <summary class="muted" style="cursor:pointer">Custom Prompt <span id="ai-prompt-badge" class="pill muted" style="margin-left:0.4rem">Default</span></summary>
                <textarea id="ai-prompt" rows="4" style="width:100%;margin-top:0.45rem;font-family:monospace;font-size:0.82rem"></textarea>
                <div class="row" style="margin-top:0.4rem">
                  <button type="button" id="btn-ai-reset-prompt">Reset Prompt to Default</button>
                </div>
              </details>
              <div class="row" style="margin-top:0.85rem">
                <label class="chip-toggle"><input type="checkbox" id="ai-enabled"><span>Offer Search with AI</span></label>
                <button type="button" id="btn-test-ai">Test Provider</button>
                <button class="primary" id="btn-save-ai">Save Vision AI Settings</button>
                <span id="ai-test-status" class="muted" style="font-size:0.84rem"></span>
              </div>
            </div>

            <div class="panel">
              <div class="row" style="justify-content:space-between;align-items:center;margin-bottom:0.5rem">
                <h2 style="margin:0">Reading Report &amp; Session Analytics</h2>
                <div class="row">
                  <select id="rr-limit">
                    <option value="100">Last 100 reads</option>
                    <option value="500" selected>Last 500 reads</option>
                    <option value="2000">Last 2,000 reads</option>
                    <option value="0">All recent log</option>
                  </select>
                  <button id="btn-rr-refresh">Refresh</button>
                </div>
              </div>
              <div id="reading-report-body"><div class="muted">Loading reading report...</div></div>
            </div>
          </div>

          <!-- 4. Card Data & Prices -->
          <div class="admin-sec" id="admin-sec-carddata" hidden>
            <div class="panel">
              <h2>Scryfall Card Catalog</h2>
              <p class="muted" id="cat-status" style="margin-top:0">Loading catalog status...</p>
              <div class="row">
                <button class="primary" id="btn-cat-sync">Update Scryfall Catalog</button>
                <span class="muted">Downloads latest Scryfall printings, legalities, and USD/EUR prices. Scanning keeps working meanwhile.</span>
              </div>
            </div>

            <div class="panel">
              <h2>Picture &amp; Shield Index</h2>
              <p class="muted" id="idx-status" style="margin-top:0">Loading image index status...</p>
              <div class="row">
                <button class="primary" id="btn-idx-sync">Sync Missing Image Index</button>
                <span class="muted">Incrementally downloads only missing card fronts, DFC backs, and pre-modern set shields.</span>
              </div>
              <div class="row" style="margin-top:0.5rem">
                <a class="btn" id="btn-idx-export" href="/api/admin/index/export" download>Download index file</a>
                <button id="btn-idx-import">Replace from file…</button>
                <input type="file" id="idx-import-file" accept=".zip,application/zip" hidden>
                <a class="btn" id="btn-idx-backup" href="/api/admin/index/backup" download>Download last backup</a>
                <span class="muted">Copy the index to another server or the desktop program instead of building it there (hours). A file from the old server works too. The index it replaces is kept as the backup.</span>
              </div>
            </div>

            <div class="panel">
              <h2>Price Source &amp; Shop / Buylist Prices</h2>
              <p class="muted" id="price-source-status" style="margin-top:0">Loading price source...</p>
              <div class="admin-inline-bar">
                <select id="admin-price-source"></select>
                <button class="primary" id="btn-save-price-source">Switch &amp; Reprice All</button>
                <button id="btn-update-shop-prices">Update Shop &amp; Buylist Prices</button>
              </div>
              <p class="muted" id="shop-prices-status" style="margin:0.6rem 0 0;font-size:0.82rem"></p>
            </div>
          </div>

          <!-- 5. Auto-Schedules -->
          <div class="admin-sec" id="admin-sec-schedules" hidden>
            <div class="panel">
              <h2>Automatic Background Schedules</h2>
              <p class="muted" style="margin-top:0">Runs automatically while the server is online; overdue tasks catch up after restarts.</p>
              <div class="admin-schedule-list">
                <div class="admin-schedule-row">
                  <div><strong>Scryfall Catalog &amp; Image Index</strong><div class="muted">Refresh card catalog and fetch newly released printing fingerprints.</div></div>
                  <select id="sched-catalog">
                    <option value="0">Off (Manual only)</option>
                    <option value="24">Every day (24h)</option>
                    <option value="72">Every 3 days (72h)</option>
                    <option value="168">Every week (168h)</option>
                    <option value="720">Every month (720h)</option>
                  </select>
                </div>
                <div class="admin-schedule-row">
                  <div><strong>MTGJSON Shop &amp; Buylist Prices</strong><div class="muted">Download daily Card Kingdom retail/buylist &amp; Mana Pool prices.</div></div>
                  <select id="sched-prices">
                    <option value="0">Off (Manual only)</option>
                    <option value="12">Every 12 hours</option>
                    <option value="24">Every day (24h)</option>
                    <option value="72">Every 3 days (72h)</option>
                    <option value="168">Every week (168h)</option>
                  </select>
                </div>
                <div class="admin-schedule-row">
                  <div><strong>Auto-Backup All Users</strong><div class="muted">Back up every user's collections, decks and photos (the last 7 scheduled backups are kept).</div></div>
                  <select id="sched-backup">
                    <option value="0">Off (Manual only)</option>
                    <option value="6">Every 6 hours</option>
                    <option value="12">Every 12 hours</option>
                    <option value="24">Every day (24h)</option>
                    <option value="168">Every week (168h)</option>
                  </select>
                </div>
              </div>
              <div class="row" style="margin-top:0.95rem">
                <button class="primary" id="btn-save-schedules">Save Schedules</button>
              </div>
            </div>
          </div>

          <!-- 6. Storage, Backups & Diagnostics -->
          <div class="admin-sec" id="admin-sec-storage" hidden>
            <div class="panel">
              <h2>Disk Storage Usage</h2>
              <div class="kpi-grid" id="admin-storage-kpis">
                <div class="kpi-card"><div class="kpi-label">Catalog &amp; Shops DB</div><div class="kpi-val" id="st-db-sz">—</div><div class="kpi-sub">cards_database.db + shop_prices.db</div></div>
                <div class="kpi-card"><div class="kpi-label">Image &amp; Shield Indexes</div><div class="kpi-val" id="st-idx-sz">—</div><div class="kpi-sub">Fingerprint binary shards</div></div>
                <div class="kpi-card"><div class="kpi-label">Capture Photos</div><div class="kpi-val" id="st-cap-sz">—</div><div class="kpi-sub" id="st-cap-cnt">0 files across users</div></div>
                <div class="kpi-card"><div class="kpi-label">User Backups</div><div class="kpi-val" id="st-bak-sz">—</div><div class="kpi-sub" id="st-bak-cnt">0 snapshots</div></div>
              </div>
              <div class="row">
                <button id="btn-admin-cleanup">Run Capture Retention Cleanup Now</button>
                <button class="primary" id="btn-admin-backup-all">Backup All Users Now</button>
                <button id="btn-admin-open-backups">Manage My Backups</button>
              </div>
              <div class="row" style="margin-top:0.6rem">
                <a class="btn" id="btn-server-backup" href="/api/admin/server-backup" download>Download server backup</a>
                <span class="muted">Everything needed to set this server up again: every user's collections and photos, accounts, stations, settings and the picture index (not the card catalog, which downloads again). Writes pause for a few seconds while it is taken. To restore it, stop the server and run <code>card-server --data-dir &lt;new empty folder&gt; restore-server-backup &lt;file&gt;</code>.</span>
              </div>
            </div>

            <div class="panel">
              <h2>Support File</h2>
              <p class="muted" style="margin-top:0">One zip of plain text for whoever helps you with a problem: the build, the system, settings, stations, database row counts and the newest part of each log. Keys, passwords, tokens, share links, people's names, network addresses and this computer's name are removed; card names and camera names stay. Nothing is sent anywhere: you download it and decide.</p>
              <div class="row">
                <button id="btn-support-preview">What goes in?</button>
                <a class="btn primary" id="btn-support-bundle" href="/api/admin/support/bundle" download>Download support file</a>
              </div>
              <div id="support-preview" class="muted" style="margin-top:0.5rem"></div>
            </div>
          </div>

          <!-- Program (the desktop program only) -->
          <div class="admin-sec" id="admin-sec-program" hidden>
            <div class="panel">
              <h2>Program</h2>
              <p class="muted" style="margin-top:0">This computer's Card Scanner: the server and its camera station in one program.</p>
              <div id="prog-info" class="muted"></div>
            </div>
            <div class="panel">
              <h2>Network Access</h2>
              <label class="row" style="gap:0.5rem"><input type="checkbox" id="prog-network"> Let phones and other computers on this network connect</label>
              <p class="muted" id="prog-network-note"></p>
            </div>
            <div class="panel">
              <h2>Restart or Quit</h2>
              <p class="muted" style="margin-top:0">Restart stops the server and the camera station and starts them again (this page reconnects). Quit stops both.</p>
              <div class="row">
                <button id="prog-restart">Restart</button>
                <button class="danger" id="prog-quit">Quit</button>
              </div>
            </div>
          </div>
        </div>
      </div>
    </section>
  </main>

  <div id="hover-preview"></div>
  <div id="modal-root"></div>
  <div id="toast-stack"></div>
  <script src="/assets/app.js"></script>
</body>
</html>"#;
