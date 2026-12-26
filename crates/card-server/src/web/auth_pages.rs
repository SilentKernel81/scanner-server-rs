use crate::db::ShareLink;
use axum::response::{Html, IntoResponse};

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

pub async fn login_page() -> impl IntoResponse {
    Html(LOGIN_HTML)
}

pub fn render_share_page(owner_name: &str, share: &ShareLink) -> String {
    let owner = escape_html(owner_name);
    let label = if share.label.is_empty() {
        "Shared Library".to_string()
    } else {
        escape_html(&share.label)
    };
    let token_js = escape_html(&share.token);
    let allows_col = share.scope.allows_collection();
    let allows_decks = share.scope.allows_decks();
    let show_prices = share.show_prices;
    let show_locations = share.show_locations;

    format!(
        r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width,initial-scale=1">
  <title>{owner} — {label} (View Only)</title>
  <link rel="icon" type="image/svg+xml" href="/assets/favicon.svg">
  <link rel="stylesheet" href="/assets/app.css">
</head>
<body>
  <header class="topbar">
    <div class="brand">
      <span class="brand-dot"></span>
      {owner} &mdash; {label}
      <span class="pill">VIEW ONLY</span>
    </div>
    <nav class="main-nav">
      <button data-tab="col" class="{col_active}" {col_hidden}>Collection</button>
      <button data-tab="decks" class="{decks_active}" {decks_hidden}>Decks</button>
    </nav>
  </header>

  <main class="shell">
    <section id="sh-tab-col" {col_sec_hidden}>
      <div class="panel filter-panel">
        <div class="filter-row">
          <input type="search" id="sh-q" class="filter-search" placeholder="Search cards, sets, types...">
          <div class="color-pips" id="sh-colors" title="Color identity">
            <button type="button" class="pip-btn pip-W" data-c="W">W</button>
            <button type="button" class="pip-btn pip-U" data-c="U">U</button>
            <button type="button" class="pip-btn pip-B" data-c="B">B</button>
            <button type="button" class="pip-btn pip-R" data-c="R">R</button>
            <button type="button" class="pip-btn pip-G" data-c="G">G</button>
            <button type="button" class="pip-btn pip-C" data-c="C">C</button>
          </div>
          <select id="sh-type">
            <option value="">All types</option>
            <option>Creature</option><option>Instant</option><option>Sorcery</option>
            <option>Artifact</option><option>Enchantment</option><option>Planeswalker</option>
            <option>Land</option><option>Token</option>
          </select>
          <select id="sh-rarity">
            <option value="">All rarities</option>
            <option value="mythic">Mythic</option><option value="rare">Rare</option>
            <option value="uncommon">Uncommon</option><option value="common">Common</option>
          </select>
          <select id="sh-set"><option value="">All sets</option></select>
          <select id="sh-finish">
            <option value="">All finishes</option>
            <option value="regular">Regular</option><option value="foil">Foil</option><option value="surge">Surge Foil</option><option value="etched">Etched</option>
          </select>
          <select id="sh-sort">
            <option value="price_desc">Price: high to low</option>
            <option value="price_asc">Price: low to high</option>
            <option value="name">Name A–Z</option>
            <option value="qty_desc">Quantity</option>
            <option value="rarity">Rarity</option>
          </select>
          <div class="segmented" id="sh-view">
            <button type="button" data-view="grid" class="active">Grid</button>
            <button type="button" data-view="list">List</button>
          </div>
        </div>
        <div class="summary-bar"><div id="sh-summary" class="muted">Loading...</div></div>
      </div>
      <div id="sh-col-content"><div class="empty-state">Loading collection...</div></div>
      <div class="pager" id="sh-pager" hidden>
        <button class="sm" id="sh-pg-prev">&lsaquo; Prev</button>
        <span class="muted" id="sh-pg-text"></span>
        <button class="sm" id="sh-pg-next">Next &rsaquo;</button>
      </div>
    </section>

    <section id="sh-tab-decks" {decks_sec_hidden}>
      <div class="deck-grid" id="sh-deck-grid"></div>
      <div id="sh-deck-detail" hidden></div>
    </section>
  </main>

  <div id="hover-preview"></div>
  <div id="modal-root"></div>
  <script>
    window.SHARE_CFG = {{
      token: "{token_js}",
      allows_collection: {allows_col},
      allows_decks: {allows_decks},
      show_prices: {show_prices},
      show_locations: {show_locations}
    }};
  </script>
  <script src="/assets/share.js"></script>
</body>
</html>"#,
        col_hidden = if allows_col { "" } else { "hidden" },
        decks_hidden = if allows_decks { "" } else { "hidden" },
        col_active = if allows_col { "active" } else { "" },
        decks_active = if !allows_col && allows_decks { "active" } else { "" },
        col_sec_hidden = if allows_col { "" } else { "hidden" },
        decks_sec_hidden = if !allows_col && allows_decks { "" } else { "hidden" },
    )
}

const LOGIN_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width,initial-scale=1">
  <title>Card Scanner — Sign In</title>
  <link rel="icon" type="image/svg+xml" href="/assets/favicon.svg">
  <style>
    body { font-family: system-ui, -apple-system, sans-serif; background: #0f172a; color: #e2e8f0; margin: 0; min-height: 100vh; display: grid; place-items: center; }
    .box { width: 100%; max-width: 380px; background: #1e293b; border: 1px solid #334155; border-radius: 12px; padding: 2rem; box-sizing: border-box; }
    h1 { margin: 0 0 0.25rem; font-size: 1.4rem; }
    p.sub { margin: 0 0 1.5rem; color: #94a3b8; font-size: 0.9rem; }
    label { display: block; font-size: 0.85rem; color: #cbd5e1; margin-bottom: 0.35rem; }
    input { width: 100%; box-sizing: border-box; padding: 0.6rem 0.75rem; border-radius: 8px; border: 1px solid #475569; background: #0f172a; color: #f8fafc; margin-bottom: 1rem; font-size: 0.95rem; }
    button { width: 100%; padding: 0.7rem; border-radius: 8px; border: 0; background: #10b981; color: #052e16; font-weight: 700; font-size: 0.95rem; cursor: pointer; }
    button:hover { background: #34d399; }
    .err { color: #fca5a5; font-size: 0.85rem; margin-bottom: 1rem; min-height: 1.2em; }
    [hidden] { display: none !important; }
  </style>
</head>
<body>
  <div class="box">
    <h1 id="title">Sign In</h1>
    <p class="sub" id="sub">Card Scanner Server</p>
    <div class="err" id="err"></div>
    <form id="form">
      <label for="username">Username</label>
      <input id="username" name="username" autocomplete="username" required>
      <div id="dn-wrap" hidden>
        <label for="display_name">Display name</label>
        <input id="display_name" name="display_name">
      </div>
      <label for="password">Password</label>
      <input id="password" name="password" type="password" autocomplete="current-password" required>
      <button type="submit" id="btn">Sign In</button>
    </form>
  </div>
  <script>
    let bootstrap = false;
    async function init() {
      const r = await fetch('/api/auth/status');
      const d = await r.json();
      if (d.authenticated) { location.href = '/'; return; }
      bootstrap = !!d.needs_bootstrap;
      if (bootstrap) {
        document.getElementById('title').textContent = 'Create Admin Account';
        document.getElementById('sub').textContent = 'First-time setup — existing single-user data will be adopted into this account.';
        document.getElementById('dn-wrap').hidden = false;
        document.getElementById('btn').textContent = 'Create Admin';
      }
    }
    document.getElementById('form').addEventListener('submit', async (e) => {
      e.preventDefault();
      const err = document.getElementById('err');
      err.textContent = '';
      const payload = {
        username: document.getElementById('username').value,
        password: document.getElementById('password').value,
      };
      if (bootstrap) payload.display_name = document.getElementById('display_name').value;
      const endpoint = bootstrap ? '/api/auth/bootstrap' : '/api/auth/login';
      const r = await fetch(endpoint, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(payload),
      });
      const d = await r.json().catch(() => ({}));
      if (!r.ok) { err.textContent = d.error || 'Request failed'; return; }
      location.href = '/';
    });
    init();
  </script>
</body>
</html>"#;
