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
  <style>
    body {{ font-family: system-ui, -apple-system, sans-serif; background: #0f172a; color: #e2e8f0; margin: 0; }}
    header {{ background: #1e293b; border-bottom: 1px solid #334155; padding: 1rem 1.5rem; display: flex; flex-wrap: wrap; align-items: center; gap: 1rem; justify-content: space-between; }}
    .title-wrap {{ display: flex; align-items: center; gap: 0.75rem; flex-wrap: wrap; }}
    .badge {{ background: #065f46; color: #a7f3d0; font-size: 0.75rem; padding: 0.2rem 0.6rem; border-radius: 999px; font-weight: 700; letter-spacing: 0.03em; }}
    h1 {{ margin: 0; font-size: 1.25rem; }}
    .tabs {{ display: flex; gap: 0.5rem; }}
    .tab {{ background: #0f172a; color: #cbd5e1; border: 1px solid #334155; padding: 0.45rem 0.9rem; border-radius: 8px; cursor: pointer; font-weight: 600; }}
    .tab.active {{ background: #10b981; color: #052e16; border-color: #10b981; }}
    main {{ max-width: 1120px; margin: 1.5rem auto; padding: 0 1.25rem 3rem; }}
    .bar {{ display: flex; flex-wrap: wrap; gap: 0.75rem; align-items: center; justify-content: space-between; margin-bottom: 1rem; }}
    input.search {{ flex: 1; min-width: 220px; max-width: 420px; padding: 0.55rem 0.8rem; border-radius: 8px; border: 1px solid #475569; background: #1e293b; color: #f8fafc; font-size: 0.95rem; }}
    .stats {{ color: #94a3b8; font-size: 0.9rem; }}
    table {{ width: 100%; border-collapse: collapse; background: #1e293b; border-radius: 10px; overflow: hidden; }}
    th, td {{ text-align: left; padding: 0.65rem 0.85rem; border-bottom: 1px solid #334155; font-size: 0.9rem; }}
    th {{ color: #94a3b8; font-weight: 600; background: #172033; }}
    .decks-grid {{ display: grid; grid-template-columns: repeat(auto-fill, minmax(260px, 1fr)); gap: 1rem; }}
    .deck-card {{ background: #1e293b; border: 1px solid #334155; border-radius: 10px; padding: 1rem 1.2rem; cursor: pointer; }}
    .deck-card:hover {{ border-color: #10b981; }}
    .deck-meta {{ color: #94a3b8; font-size: 0.85rem; margin-top: 0.35rem; }}
    .deck-detail {{ margin-top: 1.25rem; background: #1e293b; border: 1px solid #334155; border-radius: 10px; padding: 1.25rem; }}
    .muted {{ color: #94a3b8; }}
    [hidden] {{ display: none !important; }}
  </style>
</head>
<body>
  <header>
    <div class="title-wrap">
      <span class="badge">VIEW ONLY</span>
      <h1>{owner} &mdash; {label}</h1>
    </div>
    <div class="tabs">
      <button class="tab" id="tab-col" {col_hidden}>Collection</button>
      <button class="tab" id="tab-decks" {decks_hidden}>Decks</button>
    </div>
  </header>
  <main>
    <section id="view-col" hidden>
      <div class="bar">
        <input class="search" id="col-search" placeholder="Search cards, sets, collector #...">
        <div class="stats" id="col-stats"></div>
      </div>
      <table>
        <thead><tr>
          <th>Qty</th><th>Card</th><th>Set</th><th>Finish</th><th>Condition</th>
          {loc_th}{price_th}
        </tr></thead>
        <tbody id="col-rows"></tbody>
      </table>
    </section>
    <section id="view-decks" hidden>
      <div class="decks-grid" id="decks-grid"></div>
      <div class="deck-detail" id="deck-detail" hidden></div>
    </section>
  </main>
  <script>
    const TOKEN = "{token_js}";
    const ALLOW_COL = {allows_col};
    const ALLOW_DECKS = {allows_decks};
    const SHOW_PRICES = {show_prices};
    const SHOW_LOC = {show_locations};
    const esc = (s) => String(s ?? '').replace(/[&<>"']/g, m => ({{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}}[m]));

    async function loadCollection(q = '') {{
      const r = await fetch(`/api/share/${{TOKEN}}/collection?limit=200&search=${{encodeURIComponent(q)}}`);
      if (!r.ok) return;
      const d = await r.json();
      const val = (SHOW_PRICES && d.stats.total_value != null) ? ` · $${{d.stats.total_value.toFixed(2)}}` : '';
      document.getElementById('col-stats').textContent = `${{d.stats.total_cards}} cards (${{d.stats.unique_entries}} entries)${{val}}`;
      document.getElementById('col-rows').innerHTML = d.items.map(it => `<tr>
        <td>${{it.quantity}}</td>
        <td><strong>${{esc(it.card_name)}}</strong></td>
        <td>${{esc((it.set_code || '').toUpperCase())}} ${{esc(it.card_number)}}</td>
        <td>${{esc(it.finish)}}</td>
        <td>${{esc(it.condition)}}</td>
        ${{SHOW_LOC ? `<td>${{esc(it.location)}}</td>` : ''}}
        ${{SHOW_PRICES ? `<td>${{it.price_usd != null ? '$' + Number(it.price_usd).toFixed(2) : '—'}}</td>` : ''}}
      </tr>`).join('') || '<tr><td colspan="7" class="muted">No cards found.</td></tr>';
    }}

    async function loadDecks() {{
      const r = await fetch(`/api/share/${{TOKEN}}/decks`);
      if (!r.ok) return;
      const d = await r.json();
      const grid = document.getElementById('decks-grid');
      grid.innerHTML = d.decks.map(dk => `<div class="deck-card" data-id="${{dk.id}}">
        <strong>${{esc(dk.name)}}</strong>
        <div class="deck-meta">${{esc(dk.format)}} · ${{dk.card_count}} cards</div>
      </div>`).join('') || '<div class="muted">No decks yet.</div>';
      grid.querySelectorAll('.deck-card').forEach(el => el.addEventListener('click', () => loadDeckDetail(el.dataset.id)));
    }}

    async function loadDeckDetail(id) {{
      const r = await fetch(`/api/share/${{TOKEN}}/decks/${{id}}`);
      if (!r.ok) return;
      const d = await r.json();
      const box = document.getElementById('deck-detail');
      box.hidden = false;
      const val = (SHOW_PRICES && d.detail.total_value != null) ? ` · Est. $${{d.detail.total_value.toFixed(2)}}` : '';
      box.innerHTML = `<h2>${{esc(d.detail.deck.name)}} <span class="muted">(${{esc(d.detail.deck.format)}}${{val}})</span></h2>
        <table><thead><tr><th>Qty</th><th>Board</th><th>Card</th><th>Owned</th>${{SHOW_PRICES ? '<th>Price</th>' : ''}}</tr></thead>
        <tbody>${{d.detail.cards.map(c => `<tr>
          <td>${{c.quantity}}</td><td>${{esc(c.board)}}</td><td>${{esc(c.card_name)}}</td>
          <td>${{c.owned_quantity}}</td>${{SHOW_PRICES ? `<td>${{c.price_usd != null ? '$' + Number(c.price_usd).toFixed(2) : '—'}}</td>` : ''}}
        </tr>`).join('')}}</tbody></table>`;
    }}

    function showTab(which) {{
      document.getElementById('view-col').hidden = which !== 'col';
      document.getElementById('view-decks').hidden = which !== 'decks';
      document.getElementById('tab-col').classList.toggle('active', which === 'col');
      document.getElementById('tab-decks').classList.toggle('active', which === 'decks');
      if (which === 'col') loadCollection(document.getElementById('col-search').value);
      if (which === 'decks') loadDecks();
    }}
    document.getElementById('tab-col').addEventListener('click', () => showTab('col'));
    document.getElementById('tab-decks').addEventListener('click', () => showTab('decks'));
    let timer;
    document.getElementById('col-search').addEventListener('input', (e) => {{
      clearTimeout(timer);
      timer = setTimeout(() => loadCollection(e.target.value), 180);
    }});
    showTab(ALLOW_COL ? 'col' : 'decks');
  </script>
</body>
</html>"#,
        col_hidden = if allows_col { "" } else { "hidden" },
        decks_hidden = if allows_decks { "" } else { "hidden" },
        loc_th = if show_locations { "<th>Location</th>" } else { "" },
        price_th = if show_prices { "<th>Price</th>" } else { "" },
    )
}

const LOGIN_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width,initial-scale=1">
  <title>Card Scanner — Sign In</title>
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
