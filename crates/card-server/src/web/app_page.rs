use crate::auth::{extract_session_cookie, hash_token};
use crate::state::AppState;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{Html, IntoResponse, Redirect, Response};

/// Authenticated main dashboard (`GET /`). Unauthenticated visitors redirect to `/login`.
pub async fn index_page(State(st): State<AppState>, headers: HeaderMap) -> Response {
    let authed = extract_session_cookie(&headers)
        .and_then(|raw| st.db.validate_session(&hash_token(&raw)).ok().flatten());
    if authed.is_none() {
        return Redirect::to("/login").into_response();
    }
    Html(APP_HTML).into_response()
}

const APP_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width,initial-scale=1">
  <title>Card Scanner (Rust)</title>
  <style>
    :root { --bg:#0f172a; --card:#1e293b; --border:#334155; --text:#e2e8f0; --muted:#94a3b8; --accent:#10b981; --danger:#ef4444; }
    * { box-sizing: border-box; }
    body { margin:0; font-family: system-ui,-apple-system,sans-serif; background:var(--bg); color:var(--text); }
    header { background:var(--card); border-bottom:1px solid var(--border); padding:0.75rem 1.25rem; display:flex; flex-wrap:wrap; align-items:center; justify-content:space-between; gap:0.75rem; }
    .brand { font-weight:700; font-size:1.1rem; display:flex; align-items:center; gap:0.5rem; }
    .pill { font-size:0.75rem; background:#065f46; color:#a7f3d0; padding:0.15rem 0.5rem; border-radius:999px; font-weight:600; }
    nav { display:flex; flex-wrap:wrap; gap:0.4rem; }
    button { background:#0f172a; color:var(--text); border:1px solid var(--border); padding:0.45rem 0.8rem; border-radius:8px; cursor:pointer; font-size:0.88rem; font-weight:600; }
    button.primary, nav button.active { background:var(--accent); color:#052e16; border-color:var(--accent); }
    button.danger { border-color:#7f1d1d; color:#fca5a5; }
    main { max-width:1200px; margin:1.25rem auto; padding:0 1.25rem 3rem; }
    .grid2 { display:grid; grid-template-columns: 1.4fr 1fr; gap:1rem; }
    @media (max-width: 860px) { .grid2 { grid-template-columns: 1fr; } }
    .panel { background:var(--card); border:1px solid var(--border); border-radius:10px; padding:1rem 1.2rem; margin-bottom:1rem; }
    .panel h2 { margin:0 0 0.75rem; font-size:1.05rem; }
    .row { display:flex; flex-wrap:wrap; gap:0.5rem; align-items:center; margin-bottom:0.75rem; }
    input, select { padding:0.45rem 0.65rem; border-radius:8px; border:1px solid #475569; background:#0f172a; color:#f8fafc; font-size:0.9rem; }
    table { width:100%; border-collapse:collapse; font-size:0.88rem; }
    th, td { text-align:left; padding:0.55rem 0.65rem; border-bottom:1px solid var(--border); }
    th { color:var(--muted); font-weight:600; }
    .video-box { background:#020617; border-radius:8px; overflow:hidden; min-height:280px; display:grid; place-items:center; }
    .video-box img { width:100%; height:auto; display:block; }
    .muted { color:var(--muted); font-size:0.88rem; }
    .mono { font-family: ui-monospace, monospace; font-size:0.82rem; word-break:break-all; }
    .log-item { padding:0.45rem 0; border-bottom:1px solid #263246; font-size:0.86rem; }
    [hidden] { display:none !important; }
  </style>
</head>
<body>
  <header>
    <div class="brand">Card Scanner <span class="pill" id="user-badge">...</span></div>
    <nav>
      <button data-tab="scanner" class="active">Scanner</button>
      <button data-tab="collection">Collection</button>
      <button data-tab="decks">Decks</button>
      <button data-tab="sharing">Sharing &amp; Stations</button>
      <button data-tab="admin" id="nav-admin" hidden>Admin</button>
      <button id="btn-logout">Sign Out</button>
    </nav>
  </header>

  <main>
    <!-- SCANNER -->
    <section id="tab-scanner">
      <div class="grid2">
        <div class="panel">
          <h2>Live Station</h2>
          <div class="row">
            <select id="station-select"></select>
            <button id="btn-claim" hidden>Use Station</button>
            <button id="btn-release" hidden>Release</button>
            <button class="primary" id="btn-capture">Capture</button>
            <button id="btn-autocap">Auto-Capture: Off</button>
            <button id="btn-rotate">Rotate 90°</button>
            <button id="btn-focus-lock">Lock Focus</button>
          </div>
          <div class="video-box" id="video-box"><span class="muted">Select a connected station</span></div>
        </div>
        <div class="panel">
          <h2>Recent Scans (Your Account Only)</h2>
          <div id="scan-feed"><div class="muted">Waiting for captures...</div></div>
        </div>
      </div>
    </section>

    <!-- COLLECTION -->
    <section id="tab-collection" hidden>
      <div class="panel">
        <div class="row" style="justify-content:space-between">
          <div class="row" style="margin:0">
            <input id="col-search" placeholder="Filter your collection...">
            <span class="muted" id="col-stats"></span>
          </div>
          <div class="row" style="margin:0">
            <input id="add-card-q" placeholder="Quick-add from Scryfall...">
            <button class="primary" id="btn-add-search">Find</button>
            <button id="btn-backup">Create Backup</button>
          </div>
        </div>
        <div id="add-results" class="row"></div>
        <table>
          <thead><tr><th>Qty</th><th>Card</th><th>Set</th><th>Finish</th><th>Location</th><th>Price</th><th></th></tr></thead>
          <tbody id="col-body"></tbody>
        </table>
      </div>
      <div class="panel">
        <h2>Your Backups</h2>
        <div id="backups-list" class="muted">Loading...</div>
      </div>
    </section>

    <!-- DECKS -->
    <section id="tab-decks" hidden>
      <div class="panel">
        <h2>Create Deck</h2>
        <div class="row">
          <input id="deck-name" placeholder="Deck name">
          <select id="deck-format"><option value="commander">Commander</option><option value="standard">Standard</option><option value="modern">Modern</option><option value="pioneer">Pioneer</option><option value="pauper">Pauper</option></select>
          <button class="primary" id="btn-create-deck">Create</button>
        </div>
      </div>
      <div class="grid2">
        <div class="panel"><h2>Your Decks</h2><div id="decks-list"></div></div>
        <div class="panel" id="deck-detail-panel"><h2>Deck Detail</h2><div class="muted">Select a deck</div></div>
      </div>
    </section>

    <!-- SHARING & STATIONS -->
    <section id="tab-sharing" hidden>
      <div class="panel">
        <h2>View-Only Share Links</h2>
        <div class="row">
          <input id="share-label" placeholder="Label (e.g. Trade Binder)">
          <select id="share-scope">
            <option value="collection+decks">Collection + Decks</option>
            <option value="collection">Collection Only</option>
            <option value="decks">Decks Only</option>
          </select>
          <label><input type="checkbox" id="share-prices" checked> Prices</label>
          <label><input type="checkbox" id="share-loc"> Locations</label>
          <button class="primary" id="btn-create-share">Create Link</button>
        </div>
        <div id="shares-list"></div>
      </div>
      <div class="panel">
        <h2>Camera Station Tokens</h2>
        <div class="row">
          <input id="tok-label" placeholder="Station label (e.g. My Laptop)">
          <label id="tok-shared-wrap" hidden><input type="checkbox" id="tok-shared"> Shared Station (All Users)</label>
          <button class="primary" id="btn-create-tok">Generate Token</button>
        </div>
        <div id="new-tok-out" class="mono" style="margin-bottom:0.75rem;color:#6ee7b7"></div>
        <div id="tokens-list"></div>
      </div>
    </section>

    <!-- ADMIN -->
    <section id="tab-admin" hidden>
      <div class="panel">
        <h2>User Management</h2>
        <div class="row">
          <input id="u-name" placeholder="Username">
          <input id="u-dn" placeholder="Display Name">
          <input id="u-pw" type="password" placeholder="Password (8+ chars)">
          <select id="u-role"><option value="member">Member</option><option value="admin">Admin</option></select>
          <button class="primary" id="btn-add-user">Create User</button>
        </div>
        <table>
          <thead><tr><th>Username</th><th>Display Name</th><th>Role</th><th>Status</th><th>Actions</th></tr></thead>
          <tbody id="users-body"></tbody>
        </table>
      </div>
      <div class="panel">
        <h2>Shared Scryfall Card Catalog</h2>
        <div class="row">
          <span id="cat-status" class="muted">Loading...</span>
          <button class="primary" id="btn-cat-sync">Update from Scryfall</button>
        </div>
      </div>
    </section>
  </main>

  <script>
    const esc = s => String(s ?? '').replace(/[&<>"']/g, m => ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[m]));
    let ME = null, STATIONS = [], CURRENT_STATION = null, AUTO_CAP = false;

    async function api(url, opts = {}) {
      const r = await fetch(url, { headers: { 'Content-Type': 'application/json', ...(opts.headers || {}) }, ...opts });
      if (r.status === 401) { location.href = '/login'; throw new Error('unauthorized'); }
      const d = await r.json().catch(() => ({}));
      if (!r.ok) { alert(d.error || 'Request failed'); throw new Error(d.error || r.statusText); }
      return d;
    }

    function showTab(name) {
      document.querySelectorAll('main > section').forEach(s => s.hidden = s.id !== `tab-${name}`);
      document.querySelectorAll('nav button[data-tab]').forEach(b => b.classList.toggle('active', b.dataset.tab === name));
      if (name === 'scanner') loadStations();
      if (name === 'collection') { loadCollection(); loadBackups(); }
      if (name === 'decks') loadDecks();
      if (name === 'sharing') { loadShares(); loadTokens(); }
      if (name === 'admin') { loadUsers(); loadCatalog(); }
    }
    document.querySelectorAll('nav button[data-tab]').forEach(b => b.addEventListener('click', () => showTab(b.dataset.tab)));
    document.getElementById('btn-logout').addEventListener('click', async () => { await fetch('/api/auth/logout', { method:'POST' }); location.href = '/login'; });

    async function loadStations() {
      const d = await api('/api/stations');
      STATIONS = d.stations || [];
      const sel = document.getElementById('station-select');
      const prev = CURRENT_STATION || sel.value;
      sel.innerHTML = STATIONS.map(s => {
        const tag = s.owner_user_id ? 'Personal' : (s.active_display_name ? `Shared · ${s.active_display_name}` : 'Shared · Free');
        return `<option value="${esc(s.id)}">${esc(s.name)} (${tag}${s.connected ? '' : ' · offline'})</option>`;
      }).join('') || '<option value="">No stations yet</option>';
      if (prev && STATIONS.some(s => s.id === prev)) sel.value = prev;
      selectStation(sel.value);
    }

    function selectStation(id) {
      CURRENT_STATION = id || null;
      const st = STATIONS.find(s => s.id === id);
      const claimBtn = document.getElementById('btn-claim');
      const relBtn = document.getElementById('btn-release');
      const vBox = document.getElementById('video-box');
      if (!st) { claimBtn.hidden = relBtn.hidden = true; vBox.innerHTML = '<span class="muted">No station selected</span>'; return; }
      const isShared = !st.owner_user_id;
      claimBtn.hidden = !(isShared && st.active_user_id !== ME.id);
      relBtn.hidden = !(isShared && (st.active_user_id === ME.id || ME.role === 'admin') && st.active_user_id);
      vBox.innerHTML = st.connected
        ? `<img src="/api/stations/${encodeURIComponent(st.id)}/video_feed?t=${Date.now()}" alt="Live camera">`
        : '<span class="muted">Station offline</span>';
    }
    document.getElementById('station-select').addEventListener('change', e => selectStation(e.target.value));
    document.getElementById('btn-claim').addEventListener('click', async () => { await api(`/api/stations/${encodeURIComponent(CURRENT_STATION)}/claim`, { method:'POST', body:'{}' }); loadStations(); });
    document.getElementById('btn-release').addEventListener('click', async () => { await api(`/api/stations/${encodeURIComponent(CURRENT_STATION)}/release`, { method:'POST' }); loadStations(); });
    document.getElementById('btn-capture').addEventListener('click', () => CURRENT_STATION && api(`/api/stations/${encodeURIComponent(CURRENT_STATION)}/command`, { method:'POST', body: JSON.stringify({ method:'capture' }) }));
    document.getElementById('btn-rotate').addEventListener('click', () => CURRENT_STATION && api(`/api/stations/${encodeURIComponent(CURRENT_STATION)}/command`, { method:'POST', body: JSON.stringify({ method:'set_rotation', args:[90] }) }));
    document.getElementById('btn-focus-lock').addEventListener('click', () => CURRENT_STATION && api(`/api/stations/${encodeURIComponent(CURRENT_STATION)}/command`, { method:'POST', body: JSON.stringify({ method:'set_continuous_autofocus', args:[false] }) }));
    document.getElementById('btn-autocap').addEventListener('click', async () => {
      if (!CURRENT_STATION) return;
      AUTO_CAP = !AUTO_CAP;
      await api(`/api/stations/${encodeURIComponent(CURRENT_STATION)}/auto-capture`, { method:'POST', body: JSON.stringify({ enabled: AUTO_CAP }) });
      document.getElementById('btn-autocap').textContent = `Auto-Capture: ${AUTO_CAP ? 'On' : 'Off'}`;
    });

    async function loadCollection() {
      const q = document.getElementById('col-search').value;
      const d = await api(`/api/collection?limit=200&search=${encodeURIComponent(q)}`);
      document.getElementById('col-stats').textContent = `${d.stats.total_cards} cards · $${(d.stats.total_value || 0).toFixed(2)}`;
      document.getElementById('col-body').innerHTML = d.items.map(it => `<tr>
        <td>${it.quantity}</td><td><strong>${esc(it.card_name)}</strong></td>
        <td>${esc((it.set_code||'').toUpperCase())} ${esc(it.card_number)}</td>
        <td>${esc(it.finish)}</td><td>${esc(it.location)}</td>
        <td>${it.price_usd != null ? '$' + Number(it.price_usd).toFixed(2) : '—'}</td>
        <td><button class="danger" onclick="delItem(${it.id})">Delete</button></td>
      </tr>`).join('') || '<tr><td colspan="7" class="muted">No cards in your collection yet.</td></tr>';
    }
    window.delItem = async (id) => { await api(`/api/collection/${id}`, { method:'DELETE' }); loadCollection(); };
    document.getElementById('col-search').addEventListener('input', loadCollection);
    document.getElementById('btn-add-search').addEventListener('click', async () => {
      const q = document.getElementById('add-card-q').value;
      const d = await api(`/api/cards/search?q=${encodeURIComponent(q)}&limit=6`);
      document.getElementById('add-results').innerHTML = d.cards.map(c =>
        `<button onclick="quickAdd('${esc(c.id)}')">+ ${esc(c.name)} [${esc(c.set_code.toUpperCase())} #${esc(c.collector_number)}]</button>`
      ).join('') || '<span class="muted">No catalog matches</span>';
    });
    window.quickAdd = async (card_id) => { await api('/api/collection', { method:'POST', body: JSON.stringify({ card_id, quantity:1 }) }); loadCollection(); };

    async function loadBackups() {
      const d = await api('/api/backups');
      document.getElementById('backups-list').innerHTML = d.backups.map(b => `<div class="row">
        <span><strong>${esc(b.id)}</strong> · ${b.cards} cards, ${b.decks} decks ${b.note ? '· ' + esc(b.note) : ''}</span>
        <button onclick="restoreBk('${esc(b.id)}')">Restore</button>
        <button class="danger" onclick="delBk('${esc(b.id)}')">Delete</button>
      </div>`).join('') || '<span class="muted">No backups yet.</span>';
    }
    document.getElementById('btn-backup').addEventListener('click', async () => { await api('/api/backups', { method:'POST', body: JSON.stringify({ note:'Manual' }) }); loadBackups(); });
    window.restoreBk = async (id) => { if (!confirm(`Restore backup ${id}?`)) return; await api(`/api/backups/${encodeURIComponent(id)}/restore`, { method:'POST' }); loadCollection(); loadBackups(); };
    window.delBk = async (id) => { await api(`/api/backups/${encodeURIComponent(id)}`, { method:'DELETE' }); loadBackups(); };

    async function loadDecks() {
      const d = await api('/api/decks');
      document.getElementById('decks-list').innerHTML = d.decks.map(dk => `<div class="row" style="justify-content:space-between">
        <button onclick="openDeck(${dk.id})">${esc(dk.name)} (${esc(dk.format)} · ${dk.card_count})</button>
        <button class="danger" onclick="delDeck(${dk.id})">Delete</button>
      </div>`).join('') || '<span class="muted">No decks yet.</span>';
    }
    document.getElementById('btn-create-deck').addEventListener('click', async () => {
      const name = document.getElementById('deck-name').value;
      const format = document.getElementById('deck-format').value;
      await api('/api/decks', { method:'POST', body: JSON.stringify({ name, format }) });
      document.getElementById('deck-name').value = '';
      loadDecks();
    });
    window.delDeck = async (id) => { await api(`/api/decks/${id}`, { method:'DELETE' }); loadDecks(); };
    window.openDeck = async (id) => {
      const d = await api(`/api/decks/${id}`);
      const det = d.detail;
      document.getElementById('deck-detail-panel').innerHTML = `<h2>${esc(det.deck.name)} (${esc(det.deck.format)})</h2>
        <div class="row"><input id="dc-name" placeholder="Card name"><input id="dc-qty" type="number" value="1" style="width:70px"><select id="dc-board"><option value="main">main</option><option value="commander">commander</option><option value="side">side</option></select><button class="primary" onclick="addDeckCard(${id})">Add</button></div>
        <table><thead><tr><th>Qty</th><th>Board</th><th>Card</th><th>Owned</th><th></th></tr></thead>
        <tbody>${det.cards.map(c => `<tr><td>${c.quantity}</td><td>${esc(c.board)}</td><td>${esc(c.card_name)}</td><td>${c.owned_quantity}</td><td><button class="danger" onclick="rmDeckCard(${id},${c.id})">×</button></td></tr>`).join('')}</tbody></table>`;
    };
    window.addDeckCard = async (id) => {
      await api(`/api/decks/${id}/cards`, { method:'POST', body: JSON.stringify({ card_name: document.getElementById('dc-name').value, quantity: Number(document.getElementById('dc-qty').value)||1, board: document.getElementById('dc-board').value }) });
      openDeck(id); loadDecks();
    };
    window.rmDeckCard = async (did, eid) => { await api(`/api/decks/${did}/cards/${eid}`, { method:'DELETE' }); openDeck(did); loadDecks(); };

    async function loadShares() {
      const d = await api('/api/shares');
      document.getElementById('shares-list').innerHTML = d.shares.map(s => `<div class="row">
        <a style="color:#6ee7b7" target="_blank" href="/share/${esc(s.token)}">${location.origin}/share/${esc(s.token)}</a>
        <span class="muted">(${esc(s.scope)}${s.label ? ' · ' + esc(s.label) : ''})</span>
        <button class="danger" onclick="revokeShare('${esc(s.token)}')">Revoke</button>
      </div>`).join('') || '<span class="muted">No active share links.</span>';
    }
    document.getElementById('btn-create-share').addEventListener('click', async () => {
      await api('/api/shares', { method:'POST', body: JSON.stringify({ label: document.getElementById('share-label').value, scope: document.getElementById('share-scope').value, show_prices: document.getElementById('share-prices').checked, show_locations: document.getElementById('share-loc').checked }) });
      loadShares();
    });
    window.revokeShare = async (tok) => { await api(`/api/shares/${encodeURIComponent(tok)}`, { method:'DELETE' }); loadShares(); };

    async function loadTokens() {
      const d = await api('/api/station-tokens');
      document.getElementById('tokens-list').innerHTML = d.tokens.map(t => `<div class="row">
        <span><strong>${esc(t.label || 'Unnamed')}</strong> · ${t.owner_user_id ? 'Personal' : 'Shared'}</span>
        <button class="danger" onclick="revokeTok('${esc(t.id)}')">Revoke</button>
      </div>`).join('') || '<span class="muted">No station tokens yet.</span>';
    }
    document.getElementById('btn-create-tok').addEventListener('click', async () => {
      const d = await api('/api/station-tokens', { method:'POST', body: JSON.stringify({ label: document.getElementById('tok-label').value, shared: document.getElementById('tok-shared').checked }) });
      document.getElementById('new-tok-out').textContent = `Copy token now (shown once): ${d.token}`;
      loadTokens();
    });
    window.revokeTok = async (id) => { await api(`/api/station-tokens/${encodeURIComponent(id)}`, { method:'DELETE' }); loadTokens(); };

    async function loadUsers() {
      const d = await api('/api/admin/users');
      document.getElementById('users-body').innerHTML = d.users.map(u => `<tr>
        <td>${esc(u.username)}</td><td>${esc(u.display_name)}</td><td>${esc(u.role)}</td>
        <td>${u.disabled ? 'Disabled' : 'Active'}</td>
        <td><button onclick="toggleDisable('${esc(u.id)}', ${!u.disabled})">${u.disabled ? 'Enable' : 'Disable'}</button></td>
      </tr>`).join('');
    }
    document.getElementById('btn-add-user').addEventListener('click', async () => {
      await api('/api/admin/users', { method:'POST', body: JSON.stringify({ username: document.getElementById('u-name').value, display_name: document.getElementById('u-dn').value, password: document.getElementById('u-pw').value, role: document.getElementById('u-role').value }) });
      document.getElementById('u-name').value = document.getElementById('u-dn').value = document.getElementById('u-pw').value = '';
      loadUsers();
    });
    window.toggleDisable = async (id, dis) => { await api(`/api/admin/users/${encodeURIComponent(id)}`, { method:'PATCH', body: JSON.stringify({ disabled: dis }) }); loadUsers(); };

    async function loadCatalog() {
      const d = await api('/api/admin/catalog/status');
      document.getElementById('cat-status').textContent = `${d.catalog.card_count.toLocaleString()} cards across ${d.catalog.set_count} sets · ${d.sync.running ? d.sync.phase : (d.sync.last_updated || 'Ready')}`;
    }
    document.getElementById('btn-cat-sync').addEventListener('click', async () => { await api('/api/admin/catalog/update', { method:'POST' }); loadCatalog(); });

    (async () => {
      const st = await fetch('/api/auth/status').then(r => r.json());
      if (!st.authenticated) { location.href = '/login'; return; }
      ME = st.user;
      document.getElementById('user-badge').textContent = `${ME.display_name} (${ME.role})`;
      if (ME.role === 'admin') {
        document.getElementById('nav-admin').hidden = false;
        document.getElementById('tok-shared-wrap').hidden = false;
      }
      loadStations();
      const es = new EventSource('/api/events');
      es.addEventListener('card_captured', (e) => {
        const d = JSON.parse(e.data);
        const feed = document.getElementById('scan-feed');
        const name = d.identify?.matched?.name || d.identify?.ocr?.name || 'Unidentified card';
        const row = document.createElement('div');
        row.className = 'log-item';
        row.textContent = `[${d.station}] ${name} (${d.status})`;
        feed.prepend(row);
      });
    })();
  </script>
</body>
</html>"#;
