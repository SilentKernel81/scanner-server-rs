/* Card Scanner (Rust) — View-Only Shared Collection & Decks Browser */
'use strict';

const $ = (id) => document.getElementById(id);
const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const fmtMoney = (v) => (v == null || isNaN(v)) ? '—' : '$' + Number(v).toFixed(2);
const COLOR_ORDER = ['W', 'U', 'B', 'R', 'G'];
const RARITY_ORDER = { mythic: 0, rare: 1, uncommon: 2, common: 3 };
const MAIN_TYPES = ['Creature', 'Instant', 'Sorcery', 'Artifact', 'Enchantment', 'Planeswalker', 'Land', 'Battle', 'Token'];

function extractColors(raw) {
  if (!raw) return [];
  const s = String(raw).toUpperCase();
  return COLOR_ORDER.filter((c) => s.includes(c));
}
function renderManaCost(cost) {
  if (!cost) return '';
  return String(cost).replace(/\{([^}]+)\}/g, (_, sym) => {
    const cls = COLOR_ORDER.includes(sym) ? sym : (sym === 'C' ? 'C' : '');
    return `<span class="mana-pip ${cls}">${esc(sym)}</span>`;
  });
}
function renderColorPips(ci) {
  const cols = extractColors(ci);
  if (!cols.length) return `<span class="mana-pip C">C</span>`;
  return cols.map((c) => `<span class="mana-pip ${c}">${c}</span>`).join('');
}
function cardPrimaryTypes(typeLine) {
  if (!typeLine) return ['Other'];
  const found = MAIN_TYPES.filter((t) => String(typeLine).includes(t));
  return found.length ? found : ['Other'];
}

const hoverEl = $('hover-preview');
let hoverActive = false;
function showHover(url, ev) {
  if (!url || !hoverEl) return;
  let img = hoverEl.querySelector('img');
  if (!img) { img = document.createElement('img'); hoverEl.appendChild(img); }
  if (img.src !== url) img.src = url;
  hoverEl.style.display = 'block';
  hoverActive = true;
  moveHover(ev);
}
function moveHover(ev) {
  if (!hoverActive || !hoverEl || !ev) return;
  let x = ev.clientX + 18, y = ev.clientY - 185;
  if (x + 265 > window.innerWidth - 10) x = ev.clientX - 283;
  if (y < 10) y = 10;
  if (y + 370 > window.innerHeight - 10) y = window.innerHeight - 380;
  hoverEl.style.left = x + 'px'; hoverEl.style.top = y + 'px';
}
function hideHover() { hoverActive = false; if (hoverEl) hoverEl.style.display = 'none'; }
document.addEventListener('mousemove', (e) => { if (hoverActive) moveHover(e); });
document.addEventListener('scroll', hideHover, true);

const CFG = window.SHARE_CFG || {};
const BASE = '/api/share/' + encodeURIComponent(CFG.token || '');

const S = {
  items: [],
  filtered: [],
  decks: [],
  view: 'grid',
  page: 1,
  pageSize: 48,
  sort: 'price_desc',
  text: '',
  colors: new Set(),
  type: '',
  rarity: '',
  set: '',
  finish: '',
};

function applyShareFilters() {
  const q = S.text.trim().toLowerCase();
  const cols = [...S.colors];
  const out = S.items.filter((it) => {
    if (q) {
      const hay = `${it.card_name} ${it.set_code || ''} ${it.set_name || ''} ${it.type_line || ''} ${it.location || ''} ${it.tags || ''}`.toLowerCase();
      if (!hay.includes(q)) return false;
    }
    if (cols.length) {
      const ci = extractColors(it.color_identity || it.colors);
      for (const c of cols) {
        if (c === 'C') { if (ci.length) return false; }
        else if (!ci.includes(c)) return false;
      }
    }
    if (S.type && !cardPrimaryTypes(it.type_line).includes(S.type)) return false;
    if (S.rarity && (it.rarity || '').toLowerCase() !== S.rarity) return false;
    if (S.set && (it.set_code || '').toUpperCase() !== S.set) return false;
    if (S.finish && (it.finish || 'regular').toLowerCase() !== S.finish) return false;
    return true;
  });

  out.sort((a, b) => {
    if (S.sort === 'name') return (a.card_name || '').localeCompare(b.card_name || '');
    if (S.sort === 'price_desc') return (b.price_usd ?? -1) - (a.price_usd ?? -1);
    if (S.sort === 'price_asc') return (a.price_usd ?? 1e9) - (b.price_usd ?? 1e9);
    if (S.sort === 'qty_desc') return b.quantity - a.quantity;
    if (S.sort === 'rarity') return (RARITY_ORDER[(a.rarity || '').toLowerCase()] ?? 9) - (RARITY_ORDER[(b.rarity || '').toLowerCase()] ?? 9);
    return (b.timestamp || '').localeCompare(a.timestamp || '');
  });

  S.filtered = out;
  renderShareSummary();
  renderShareCollection();
}

function renderShareSummary() {
  const copies = S.filtered.reduce((a, i) => a + i.quantity, 0);
  const val = S.filtered.reduce((a, i) => a + (i.price_usd || 0) * i.quantity, 0);
  const valHtml = CFG.show_prices ? ` &middot; Market Value: <span class="val">${fmtMoney(val)}</span>` : '';
  $('sh-summary').innerHTML = `<span class="summary-metric"><strong>${copies.toLocaleString()}</strong> cards across <strong>${S.filtered.length.toLocaleString()}</strong> entries${valHtml}</span>`;
}

function renderShareCollection() {
  const wrap = $('sh-col-content');
  const pager = $('sh-pager');
  const items = S.filtered;
  if (!items.length) {
    wrap.innerHTML = '<div class="empty-state">No cards match your filters.</div>';
    pager.hidden = true;
    return;
  }
  const totalPages = Math.max(1, Math.ceil(items.length / S.pageSize));
  if (S.page > totalPages) S.page = totalPages;
  const start = (S.page - 1) * S.pageSize;
  const slice = items.slice(start, start + S.pageSize);

  if (S.view === 'grid') {
    const grid = document.createElement('div');
    grid.className = 'card-grid';
    for (const it of slice) {
      const tile = document.createElement('div');
      tile.className = 'card-tile';
      const rar = (it.rarity || 'common').toLowerCase();
      const fin = it.finish && it.finish !== 'regular' ? `<span class="pill foil">${esc(it.finish.toUpperCase())}</span>` : '<span></span>';
      const price = (CFG.show_prices && it.price_usd != null) ? `<span class="card-tile-price">${fmtMoney(it.price_usd)}</span>` : '';
      tile.innerHTML = `
        <div class="card-tile-art">
          <div class="card-tile-qty">&times;${it.quantity}</div>
          ${it.image_uri ? `<img src="${esc(it.image_uri)}" loading="lazy">` : `<div class="art-fallback">${esc(it.card_name)}</div>`}
          <div class="card-tile-badges">${fin}${price}</div>
        </div>
        <div class="card-tile-meta">
          <div class="card-tile-name" title="${esc(it.card_name)}">${esc(it.card_name)}</div>
          <div class="card-tile-sub"><span><span class="rarity-dot rarity-${esc(rar)}"></span>${esc((it.set_code || '').toUpperCase())} #${esc(it.card_number || '')}</span><span>${esc(it.condition || '')}</span></div>
          ${CFG.show_locations && it.location ? `<div class="card-tile-tags"><span class="mini-tag">${esc(it.location)}</span></div>` : ''}
        </div>`;
      tile.onclick = () => openReadOnlyCard(it, tile.querySelector('.card-tile-art img') || tile);
      grid.appendChild(tile);
    }
    wrap.innerHTML = '';
    wrap.appendChild(grid);
  } else {
    const div = document.createElement('div');
    div.className = 'panel table-wrap';
    div.style.padding = '0.35rem 0.65rem';
    div.innerHTML = `<table class="data-table"><thead><tr>
      <th style="width:42px"></th><th>Card</th><th>Mana</th><th>Set</th><th>Finish</th>
      ${CFG.show_locations ? '<th>Location</th>' : ''}<th class="num">Qty</th>
      ${CFG.show_prices ? '<th class="num">Price</th>' : ''}
    </tr></thead><tbody></tbody></table>`;
    const tb = div.querySelector('tbody');
    for (const it of slice) {
      const tr = document.createElement('tr');
      const rar = (it.rarity || 'common').toLowerCase();
      tr.innerHTML = `
        <td>${it.image_uri ? `<img class="thumb" src="${esc(it.image_uri)}" loading="lazy">` : ''}</td>
        <td><div style="font-weight:700;color:var(--text-strong)">${esc(it.card_name)}</div><div class="muted" style="font-size:0.76rem">${esc(it.type_line || '')}</div></td>
        <td style="white-space:nowrap">${renderManaCost(it.mana_cost)}</td>
        <td><span class="rarity-dot rarity-${esc(rar)}"></span>${esc((it.set_code || '').toUpperCase())} #${esc(it.card_number || '')}</td>
        <td>${esc(it.finish || 'regular')}</td>
        ${CFG.show_locations ? `<td>${esc(it.location || '—')}</td>` : ''}
        <td class="num"><strong>${it.quantity}</strong></td>
        ${CFG.show_prices ? `<td class="num" style="color:var(--accent-ink);font-weight:700">${fmtMoney(it.price_usd)}</td>` : ''}`;
      if (it.image_uri) {
        tr.onmouseenter = (e) => showHover(it.image_uri, e);
        tr.onmouseleave = hideHover;
      }
      tr.onclick = () => openReadOnlyCard(it, tr.querySelector('img.thumb') || tr);
      tb.appendChild(tr);
    }
    wrap.innerHTML = '';
    wrap.appendChild(div);
  }

  pager.hidden = totalPages <= 1;
  $('sh-pg-text').textContent = `Page ${S.page} of ${totalPages}`;
  $('sh-pg-prev').disabled = S.page <= 1;
  $('sh-pg-next').disabled = S.page >= totalPages;
}

// The card window grows out of the card clicked and shrinks back into it (as in the app's page)
const REDUCED_MOTION = window.matchMedia ? window.matchMedia('(prefers-reduced-motion: reduce)') : { matches: false };
function zoomBetween(el, from, reverse = false) {
  const to = el.getBoundingClientRect();
  if (!from || !from.width || !to.width || REDUCED_MOTION.matches) return null;
  const sc = Math.max(0.05, from.width / to.width);
  const dx = from.left + from.width / 2 - (to.left + to.width / 2);
  const dy = from.top + from.height / 2 - (to.top + to.height / 2);
  const start = { transform: `translate(${dx}px, ${dy}px) scale(${sc})`, opacity: 0.2 };
  const end = { transform: 'none', opacity: 1 };
  return el.animate(reverse ? [end, start] : [start, end], { duration: reverse ? 180 : 240, easing: 'cubic-bezier(0.2, 0.7, 0.2, 1)', fill: 'forwards' });
}
document.addEventListener('keydown', (ev) => {
  if (ev.key === 'Escape' && $('m-close')) $('m-close').click();
});

function openReadOnlyCard(it, origin = null) {
  hideHover();
  let back = false;
  const root = $('modal-root');
  root.innerHTML = `
    <div class="modal-backdrop" id="modal-bg">
      <div class="modal">
        <div class="modal-hdr"><h2>${esc(it.card_name)} ${renderManaCost(it.mana_cost)}</h2><button class="ghost" id="m-close">&times; Close</button></div>
        <div class="card-modal-grid">
          <div class="card-modal-art">
            ${it.image_uri ? `<img id="m-art" src="${esc(it.image_uri)}">` : ''}
            ${it.back_image_uri ? `<button class="sm" id="m-flip" style="width:100%;margin-top:0.5rem">Flip Face</button>` : ''}
            ${it.scan ? `<div class="muted" style="font-size:0.78rem;margin-top:0.6rem">The owner's scan of this card</div>
              <img class="share-scan" src="${BASE}/captures/${encodeURIComponent(it.scan)}" alt="Scan of this card" loading="lazy">` : ''}
          </div>
          <div>
            <div style="font-weight:700">${esc(it.type_line || '')}</div>
            ${it.oracle_text ? `<div class="oracle-box">${esc(it.oracle_text)}</div>` : ''}
            <div class="row" style="margin-top:0.6rem">
              <span class="pill">${esc((it.set_code || '').toUpperCase())} #${esc(it.card_number || '')}</span>
              <span class="pill muted">${esc(it.condition || '')} · ${esc(it.finish || 'regular')}</span>
              <span class="pill muted">Qty: ${it.quantity}</span>
              ${CFG.show_prices && it.price_usd != null ? `<span class="pill">${fmtMoney(it.price_usd)}</span>` : ''}
              ${CFG.show_locations && it.location ? `<span class="pill muted">${esc(it.location)}</span>` : ''}
            </div>
          </div>
        </div>
      </div>
    </div>`;
  const bg = $('modal-bg');
  const box = bg.querySelector('.modal');
  if (!REDUCED_MOTION.matches) {
    bg.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 180 });
    zoomBetween(box, origin && origin.getBoundingClientRect());
  }
  const close = () => {
    const from = origin && origin.isConnected ? origin.getBoundingClientRect() : null;
    const a = REDUCED_MOTION.matches ? null : (from ? zoomBetween(box, from, true) : null);
    if (!a) { if (root.contains(bg)) root.innerHTML = ''; return; }
    bg.style.pointerEvents = 'none';
    bg.id = '';
    box.querySelector('#m-close').id = '';
    bg.animate([{ opacity: 1 }, { opacity: 0 }], { duration: 180, fill: 'forwards' });
    a.onfinish = () => { if (root.contains(bg)) root.innerHTML = ''; };
  };
  $('m-close').onclick = close;
  bg.onclick = (e) => { if (e.target === bg) close(); };
  if ($('m-flip')) $('m-flip').onclick = () => { back = !back; $('m-art').src = back ? it.back_image_uri : it.image_uri; };
}

async function loadSharedCollection() {
  const res = await fetch(BASE + '/collection?limit=0');
  const d = await res.json();
  S.items = d.items || [];
  // Populate set dropdown
  const sets = [...new Set(S.items.map((i) => (i.set_code || '').toUpperCase()).filter(Boolean))].sort();
  $('sh-set').innerHTML = '<option value="">All sets</option>' + sets.map((s) => `<option value="${esc(s)}">${esc(s)}</option>`).join('');
  applyShareFilters();
}

async function loadSharedDecks() {
  const res = await fetch(BASE + '/decks');
  const d = await res.json();
  S.decks = d.decks || [];
  const grid = $('sh-deck-grid');
  $('sh-deck-detail').hidden = true;
  grid.hidden = false;
  if (!S.decks.length) { grid.innerHTML = '<div class="empty-state">No decks shared.</div>'; return; }
  grid.innerHTML = '';
  for (const dk of S.decks) {
    const card = document.createElement('div');
    card.className = 'deck-card';
    const bg = dk.cover_image ? `style="background-image:url('${esc(dk.cover_image)}')"` : '';
    card.innerHTML = `
      <div class="deck-card-banner" ${bg}>
        <div class="deck-card-banner-content">
          <div class="deck-card-title">${esc(dk.name)}</div>
          <div class="deck-card-cmd">${esc((dk.commanders || []).join(' / ') || dk.format)}</div>
        </div>
      </div>
      <div class="deck-card-body">
        <div class="row-between"><span class="pill muted">${esc(dk.format)}</span><span>${renderColorPips(dk.color_identity)}</span></div>
        <div class="row-between muted" style="font-size:0.82rem"><span><strong>${dk.card_count}</strong> cards</span>${CFG.show_prices ? `<strong style="color:var(--accent-ink)">${fmtMoney(dk.total_value)}</strong>` : ''}</div>
      </div>`;
    card.onclick = () => openSharedDeck(dk.id);
    grid.appendChild(card);
  }
}

async function openSharedDeck(id) {
  const res = await fetch(BASE + '/decks/' + id);
  const d = await res.json();
  const det = d.detail;
  $('sh-deck-grid').hidden = true;
  const el = $('sh-deck-detail');
  el.hidden = false;
  el.innerHTML = `
    <div class="row" style="margin-bottom:0.75rem"><button id="sh-dk-back">&larr; All Decks</button></div>
    <div class="deck-hero" style="background-image:${det.deck.cover_image ? `url('${esc(det.deck.cover_image)}')` : 'none'}">
      <div class="deck-hero-inner">
        <div>
          <h2 style="margin:0;color:var(--text-strong)">${esc(det.deck.name)}</h2>
          <div class="muted" style="margin-top:0.25rem">${esc(det.deck.format)} &middot; ${det.deck.card_count} cards ${CFG.show_prices ? `&middot; ${fmtMoney(det.total_value)}` : ''}</div>
        </div>
        <div>${renderColorPips(det.deck.color_identity)}</div>
      </div>
    </div>
    <div class="card-grid" id="sh-dk-cards"></div>`;
  $('sh-dk-back').onclick = () => { el.hidden = true; $('sh-deck-grid').hidden = false; };
  const host = $('sh-dk-cards');
  for (const c of det.cards) {
    const tile = document.createElement('div');
    tile.className = 'card-tile';
    tile.innerHTML = `
      <div class="card-tile-art">
        <div class="card-tile-qty">&times;${c.quantity}</div>
        ${c.image_uri ? `<img src="${esc(c.image_uri)}" loading="lazy">` : `<div class="art-fallback">${esc(c.card_name)}</div>`}
        <div class="card-tile-badges"><span class="pill muted">${esc(c.board)}</span>${CFG.show_prices && c.price_usd != null ? `<span class="card-tile-price">${fmtMoney(c.price_usd)}</span>` : ''}</div>
      </div>
      <div class="card-tile-meta"><div class="card-tile-name">${esc(c.card_name)}</div></div>`;
    host.appendChild(tile);
  }
}

// Wire controls
if ($('sh-q')) $('sh-q').oninput = (e) => { S.text = e.target.value; S.page = 1; applyShareFilters(); };
if ($('sh-type')) $('sh-type').onchange = (e) => { S.type = e.target.value; S.page = 1; applyShareFilters(); };
if ($('sh-rarity')) $('sh-rarity').onchange = (e) => { S.rarity = e.target.value; S.page = 1; applyShareFilters(); };
if ($('sh-set')) $('sh-set').onchange = (e) => { S.set = e.target.value; S.page = 1; applyShareFilters(); };
if ($('sh-finish')) $('sh-finish').onchange = (e) => { S.finish = e.target.value; S.page = 1; applyShareFilters(); };
if ($('sh-sort')) $('sh-sort').onchange = (e) => { S.sort = e.target.value; S.page = 1; applyShareFilters(); };
document.querySelectorAll('#sh-colors .pip-btn').forEach((b) => {
  b.onclick = () => {
    if (S.colors.has(b.dataset.c)) S.colors.delete(b.dataset.c); else S.colors.add(b.dataset.c);
    b.classList.toggle('active', S.colors.has(b.dataset.c));
    S.page = 1; applyShareFilters();
  };
});
document.querySelectorAll('#sh-view button').forEach((b) => {
  b.onclick = () => {
    S.view = b.dataset.view;
    document.querySelectorAll('#sh-view button').forEach((x) => x.classList.toggle('active', x === b));
    renderShareCollection();
  };
});
if ($('sh-pg-prev')) $('sh-pg-prev').onclick = () => { S.page = Math.max(1, S.page - 1); renderShareCollection(); window.scrollTo(0, 0); };
if ($('sh-pg-next')) $('sh-pg-next').onclick = () => { S.page += 1; renderShareCollection(); window.scrollTo(0, 0); };

document.querySelectorAll('nav.main-nav button[data-tab]').forEach((b) => {
  b.onclick = () => {
    document.querySelectorAll('nav.main-nav button[data-tab]').forEach((x) => x.classList.toggle('active', x === b));
    const t = b.dataset.tab;
    if ($('sh-tab-col')) $('sh-tab-col').hidden = t !== 'col';
    if ($('sh-tab-decks')) $('sh-tab-decks').hidden = t !== 'decks';
    if (t === 'decks' && !S.decks.length) loadSharedDecks();
  };
});

if (CFG.allows_collection) loadSharedCollection();
else if (CFG.allows_decks) loadSharedDecks();
