/* Card Scanner (Rust) — Rich Dark-Mode Frontend */
'use strict';

const $ = (id) => document.getElementById(id);
const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const fmtMoney = (v) => (v == null || isNaN(v)) ? '—' : '$' + Number(v).toFixed(2);

async function api(url, opts = {}) {
  const res = await fetch(url, {
    credentials: 'same-origin',
    headers: opts.body instanceof FormData ? {} : { 'Content-Type': 'application/json', ...(opts.headers || {}) },
    ...opts,
  });
  const text = await res.text();
  let data = {};
  try { data = text ? JSON.parse(text) : {}; } catch { data = { raw: text }; }
  if (!res.ok) throw new Error(data.error || `HTTP ${res.status}`);
  return data;
}

function toast(msg, isErr = false) {
  const stack = $('toast-stack');
  if (!stack) return;
  const el = document.createElement('div');
  el.className = 'toast' + (isErr ? ' err' : '');
  el.textContent = msg;
  stack.appendChild(el);
  setTimeout(() => el.remove(), isErr ? 4500 : 2800);
}

/* ---- Mana & Color Helpers ---- */
const COLOR_ORDER = ['W', 'U', 'B', 'R', 'G'];
const COLOR_NAMES = { W: 'White', U: 'Blue', B: 'Black', R: 'Red', G: 'Green', C: 'Colorless' };
const RARITY_ORDER = { mythic: 0, rare: 1, uncommon: 2, common: 3 };
const MAIN_TYPES = ['Creature', 'Instant', 'Sorcery', 'Artifact', 'Enchantment', 'Planeswalker', 'Land', 'Battle', 'Token'];

function extractColors(raw) {
  if (!raw) return [];
  const s = String(raw).toUpperCase();
  const out = [];
  for (const c of COLOR_ORDER) if (s.includes(c)) out.push(c);
  return out;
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
  const tl = String(typeLine);
  const found = MAIN_TYPES.filter((t) => tl.includes(t));
  return found.length ? found : ['Other'];
}

function cardMainType(typeLine) {
  if (!typeLine) return 'Other';
  const tl = String(typeLine);
  for (const t of ['Creature', 'Planeswalker', 'Instant', 'Sorcery', 'Artifact', 'Enchantment', 'Battle', 'Land', 'Token']) {
    if (tl.includes(t)) return t;
  }
  return 'Other';
}

/* ---- Clipboard Helper (works on both HTTPS/localhost and LAN HTTP) ---- */
async function copyText(text) {
  try {
    if (navigator.clipboard && window.isSecureContext) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch { /* fallback below */ }
  try {
    const ta = document.createElement('textarea');
    ta.value = text;
    ta.style.position = 'fixed';
    ta.style.left = '-9999px';
    document.body.appendChild(ta);
    ta.select();
    const ok = document.execCommand('copy');
    document.body.removeChild(ta);
    return ok;
  } catch {
    return false;
  }
}

/* ---- Floating Hover Card Preview ---- */
const hoverEl = $('hover-preview');
let hoverActive = false;
let hoverTarget = null;

function showHoverPreview(imgUrl, ev) {
  if (!imgUrl || !hoverEl) return;
  hoverTarget = ev?.currentTarget || null;
  let img = hoverEl.querySelector('img');
  if (!img) { img = document.createElement('img'); hoverEl.appendChild(img); }
  if (img.src !== imgUrl) img.src = imgUrl;
  hoverEl.style.display = 'block';
  hoverActive = true;
  moveHoverPreview(ev);
}

function moveHoverPreview(ev) {
  if (!hoverActive || !hoverEl || !ev) return;
  if (hoverTarget && (!hoverTarget.isConnected || !hoverTarget.matches(':hover'))) {
    hideHoverPreview();
    return;
  }
  const pad = 18;
  const w = 265, h = 370;
  let x = ev.clientX + pad;
  let y = ev.clientY - h / 2;
  if (x + w > window.innerWidth - 10) x = ev.clientX - w - pad;
  if (y < 10) y = 10;
  if (y + h > window.innerHeight - 10) y = window.innerHeight - h - 10;
  hoverEl.style.left = x + 'px';
  hoverEl.style.top = y + 'px';
}

function hideHoverPreview() {
  hoverActive = false;
  hoverTarget = null;
  if (hoverEl) hoverEl.style.display = 'none';
}

document.addEventListener('mousemove', (ev) => { if (hoverActive) moveHoverPreview(ev); });
document.addEventListener('scroll', hideHoverPreview, true);
document.addEventListener('pointerdown', hideHoverPreview, true);
document.addEventListener('keydown', hideHoverPreview, true);
document.documentElement.addEventListener('mouseleave', hideHoverPreview);
window.addEventListener('blur', hideHoverPreview);

/* ---- App State ---- */
const S = {
  user: null,
  activeTab: 'collection',
  // Collection
  area: localStorage.getItem('cs_area') || 'paper', // 'paper' | 'arena'
  arenaSummary: null,
  colLoaded: false,
  colSubTab: 'inventory', // 'inventory' | 'stats'
  allItems: [],
  filteredItems: [],
  selectedIds: new Set(),
  lastClickedIdx: null,
  view: localStorage.getItem('cs_view') || 'grid',
  pageSize: Number(localStorage.getItem('cs_pagesize') || 48),
  page: 1,
  sort: localStorage.getItem('cs_sort') || 'added',
  sellRate: Number(localStorage.getItem('cs_sellrate') ?? 70),
  filters: {
    text: '',
    not: false,
    colors: new Set(),
    colorMode: 'and', // 'and' | 'or'
    notInDeck: false,
    priceMin: '',
    priceMax: '',
    types: new Set(),
    rarities: new Set(),
    sets: new Set(),
    finishes: new Set(),
    locations: new Set(),
    tags: new Set(),
  },
  // Decks
  decks: [],
  deckKind: localStorage.getItem('cs_deckkind') || 'all', // 'all' | 'paper' | 'arena'
  activeDeckId: null,
  activeDeckDetail: null,
  deckView: localStorage.getItem('cs_deckview') || 'columns',
  deckGroup: localStorage.getItem('cs_deckgroup') || 'type',
  // Stations & Scanner
  stations: [],
  activeStationId: null,
  autoCapture: false,
  focusLocked: false,
  sse: null,
};

/* ---- Navigation ---- */
function switchTab(tab) {
  S.activeTab = tab;
  hideHoverPreview();
  document.querySelectorAll('nav.main-nav button[data-tab]').forEach((b) => {
    b.classList.toggle('active', b.dataset.tab === tab);
  });
  ['scanner', 'collection', 'decks', 'sharing', 'admin'].forEach((t) => {
    const el = $('tab-' + t);
    if (el) el.hidden = (t !== tab);
  });
  if (tab === 'scanner') { loadStations(); loadScanState(); }
  else { stopStream(); }
  if (tab === 'collection') {
    if (!S.colLoaded) loadCollection(); else renderCollection();
    refreshScannedNotice();
  }
  if (tab === 'decks') { loadDecks(); }
  if (tab === 'sharing') { loadShares(); loadStationTokens(); }
  if (tab === 'admin') { loadAdminUsers(); loadCatalogStatus(); loadVisionAiConfig(); }
}

document.querySelectorAll('nav.main-nav button[data-tab]').forEach((btn) => {
  btn.onclick = () => switchTab(btn.dataset.tab);
});

$('btn-logout').onclick = async () => {
  await api('/api/auth/logout', { method: 'POST' });
  location.href = '/login';
};

/* ============================================================================
   COLLECTION: LOAD, FILTER, SORT, RENDER GRID / LIST, STATS, BULK, MODAL
   ============================================================================ */
function renderArenaBar() {
  const isArena = S.area === 'arena';
  $('arena-bar').hidden = !isArena;
  $('f-price-wrap').hidden = isArena;
  $('paper-toolbar-actions').hidden = isArena;
  $('mf-finish').hidden = isArena;
  $('mf-location').hidden = isArena;
  $('mf-tags').hidden = isArena;
  if (typeof updateScannedNoticeBar === 'function') updateScannedNoticeBar();
  if (!isArena) return;

  const a = S.arenaSummary || {};
  if (!a.cards && !a.imported) {
    $('arena-meta').textContent = 'No Arena export imported yet — choose mtga_collection.json and/or mtga_decks.json.';
    $('arena-wildcards').innerHTML = '';
    return;
  }
  const dateTxt = a.exported ? a.exported.slice(0, 10) : (a.imported || '').slice(0, 10);
  $('arena-meta').textContent = `${(a.cards || 0).toLocaleString()} cards (${(a.entries || 0).toLocaleString()} printings)${dateTxt ? ' · Exported ' + dateTxt : ''}`;
  const wc = a.wildcards || {};
  $('arena-wildcards').innerHTML = [
    `<span class="wc-pill mythic" title="Mythic Wildcards">M: ${wc.mythic || 0}</span>`,
    `<span class="wc-pill rare" title="Rare Wildcards">R: ${wc.rare || 0}</span>`,
    `<span class="wc-pill uncommon" title="Uncommon Wildcards">U: ${wc.uncommon || 0}</span>`,
    `<span class="wc-pill common" title="Common Wildcards">C: ${wc.common || 0}</span>`,
    `<span class="wc-pill gold" title="Gold">Gold: ${(a.gold || 0).toLocaleString()}</span>`,
    `<span class="wc-pill gems" title="Gems">Gems: ${(a.gems || 0).toLocaleString()}</span>`,
  ].join('');
}

async function loadCollection(force = false) {
  if (S.colLoaded && !force) { renderArenaBar(); renderCollection(); return; }
  renderArenaBar();
  $('col-content').innerHTML = `<div class="empty-state">Loading ${S.area === 'arena' ? 'MTG Arena' : 'physical'} collection...</div>`;
  try {
    const res = await api(`/api/collection?area=${encodeURIComponent(S.area)}&limit=0`);
    S.allItems = res.items || [];
    if (res.arena) S.arenaSummary = res.arena;
    S.colLoaded = true;
    S.selectedIds.clear();
    // Also ensure decks list is cached for "Add to deck" controls
    if (!S.decks.length) {
      api('/api/decks').then((d) => { S.decks = d.decks || []; }).catch(() => {});
    }
    renderArenaBar();
    rebuildFilterDropdowns();
    applyFiltersAndRender();
  } catch (e) {
    $('col-content').innerHTML = `<div class="empty-state">Failed to load collection: ${esc(e.message)}</div>`;
  }
}

/* Parse search query into tokens: supports set:MH3, name:ring, type:elf, rarity:rare,
   loc:"Binder 1", tag:trade, finish:foil, number:14, qty:>2, deck:urza, -term */
function parseSearchTokens(raw) {
  const tokens = [];
  const re = /(-?)(?:([a-z]+):)?(?:"([^"]+)"|(\S+))/gi;
  let m;
  while ((m = re.exec(raw)) !== null) {
    const neg = m[1] === '-';
    const field = m[2] ? m[2].toLowerCase() : null;
    const val = (m[3] ?? m[4] ?? '').toLowerCase();
    if (!val) continue;
    tokens.push({ neg, field, val });
  }
  return tokens;
}

function matchToken(item, tok) {
  const { field, val } = tok;
  const sc = (item.set_code || '').toLowerCase();
  const sn = (item.set_name || '').toLowerCase();
  const nm = (item.card_name || '').toLowerCase();
  const tl = (item.type_line || '').toLowerCase();
  const rr = (item.rarity || '').toLowerCase();
  const loc = (item.location || '').toLowerCase();
  const tags = (item.tags || '').toLowerCase();
  const fin = (item.finish || '').toLowerCase();
  const num = (item.card_number || '').toLowerCase();
  const decks = (item.decks || []).join(' ').toLowerCase();
  const oracle = (item.oracle_text || '').toLowerCase();

  let ok = false;
  if (!field) {
    ok = nm.includes(val) || sn.includes(val) || sc === val || tl.includes(val) ||
         rr === val || loc.includes(val) || tags.includes(val) || num === val || oracle.includes(val);
  } else if (field === 'set' || field === 's' || field === 'e') {
    ok = sc === val || sn.includes(val);
  } else if (field === 'name' || field === 'n') {
    ok = nm.includes(val);
  } else if (field === 'type' || field === 't') {
    ok = tl.includes(val);
  } else if (field === 'rarity' || field === 'r') {
    ok = rr === val || rr.startsWith(val);
  } else if (field === 'loc' || field === 'location') {
    ok = loc.includes(val);
  } else if (field === 'tag' || field === 'tags') {
    ok = tags.includes(val);
  } else if (field === 'finish' || field === 'f') {
    ok = fin === val || fin.includes(val);
  } else if (field === 'number' || field === 'num' || field === 'cn') {
    ok = num === val;
  } else if (field === 'deck' || field === 'd') {
    ok = decks.includes(val);
  } else if (field === 'o' || field === 'oracle') {
    ok = oracle.includes(val);
  } else if (field === 'qty' || field === 'q') {
    const m = val.match(/^([<>]=?|=)?(\d+)$/);
    if (m) {
      const op = m[1] || '=';
      const n = Number(m[2]);
      const q = item.quantity || 0;
      if (op === '>') ok = q > n;
      else if (op === '>=') ok = q >= n;
      else if (op === '<') ok = q < n;
      else if (op === '<=') ok = q <= n;
      else ok = q === n;
    }
  } else if (field === 'cmc' || field === 'mv') {
    const m = val.match(/^([<>]=?|=)?(\d+(?:\.\d+)?)$/);
    if (m && item.cmc != null) {
      const op = m[1] || '=';
      const n = Number(m[2]);
      if (op === '>') ok = item.cmc > n;
      else if (op === '>=') ok = item.cmc >= n;
      else if (op === '<') ok = item.cmc < n;
      else if (op === '<=') ok = item.cmc <= n;
      else ok = item.cmc === n;
    }
  }
  return tok.neg ? !ok : ok;
}

function rebuildFilterDropdowns() {
  const counts = {
    types: new Map(),
    rarities: new Map(),
    sets: new Map(),
    finishes: new Map(),
    locations: new Map(),
    tags: new Map(),
  };
  const inc = (map, k, q) => { if (!k) return; map.set(k, (map.get(k) || 0) + q); };

  for (const it of S.allItems) {
    const q = it.quantity || 1;
    for (const t of cardPrimaryTypes(it.type_line)) inc(counts.types, t, q);
    if (it.rarity) inc(counts.rarities, it.rarity.toLowerCase(), q);
    const sc = (it.set_code || '').toUpperCase();
    if (sc) {
      const prev = counts.sets.get(sc) || { name: it.set_name || sc, count: 0 };
      prev.count += q;
      counts.sets.set(sc, prev);
    }
    inc(counts.finishes, (it.finish || 'regular').toLowerCase(), q);
    inc(counts.locations, it.location || '(No location)', q);
    if (it.tags) {
      for (const tg of it.tags.split(',').map((s) => s.trim()).filter(Boolean)) {
        inc(counts.tags, tg, q);
      }
    }
  }

  renderMultiFilter('mf-type', 'Type', S.filters.types,
    [...counts.types.entries()].sort((a, b) => b[1] - a[1]).map(([k, c]) => ({ val: k, label: k, count: c })));
  renderMultiFilter('mf-rarity', 'Rarity', S.filters.rarities,
    ['mythic', 'rare', 'uncommon', 'common'].filter((r) => counts.rarities.has(r))
      .map((r) => ({ val: r, label: r[0].toUpperCase() + r.slice(1), count: counts.rarities.get(r) })));
  renderMultiFilter('mf-set', 'Set', S.filters.sets,
    [...counts.sets.entries()].sort((a, b) => b[1].count - a[1].count)
      .map(([sc, o]) => ({ val: sc, label: `${sc} — ${o.name}`, count: o.count })), true);
  renderMultiFilter('mf-finish', 'Finish', S.filters.finishes,
    [...counts.finishes.entries()].sort((a, b) => b[1] - a[1])
      .map(([k, c]) => ({ val: k, label: k[0].toUpperCase() + k.slice(1), count: c })));
  renderMultiFilter('mf-location', 'Location', S.filters.locations,
    [...counts.locations.entries()].sort((a, b) => b[1] - a[1])
      .map(([k, c]) => ({ val: k, label: k, count: c })), counts.locations.size > 8);
  renderMultiFilter('mf-tags', 'Tags', S.filters.tags,
    [...counts.tags.entries()].sort((a, b) => b[1] - a[1])
      .map(([k, c]) => ({ val: k, label: k, count: c })), counts.tags.size > 8);
}

function renderMultiFilter(elId, title, selectedSet, options, searchable = false) {
  const details = $(elId);
  if (!details) return;
  const summary = details.querySelector('summary');
  const panel = details.querySelector('.multi-panel');
  const updateSummary = () => {
    const n = selectedSet.size;
    summary.textContent = n ? `${title} (${n}) ▾` : `${title} ▾`;
    details.classList.toggle('has-active', n > 0);
  };
  updateSummary();

  panel.innerHTML = '';
  let filterInput = null;
  if (searchable) {
    filterInput = document.createElement('input');
    filterInput.type = 'search';
    filterInput.className = 'multi-search';
    filterInput.placeholder = `Filter ${title.toLowerCase()}...`;
    panel.appendChild(filterInput);
  }
  const listDiv = document.createElement('div');
  panel.appendChild(listDiv);

  const drawOpts = (q = '') => {
    const ql = q.toLowerCase();
    listDiv.innerHTML = '';
    const filtered = ql ? options.filter((o) => o.label.toLowerCase().includes(ql)) : options;
    if (!filtered.length) {
      listDiv.innerHTML = '<div class="muted" style="padding:0.35rem">No matches</div>';
      return;
    }
    for (const o of filtered) {
      const row = document.createElement('div');
      row.className = 'multi-opt';
      const checked = selectedSet.has(o.val) ? 'checked' : '';
      row.innerHTML = `<label><input type="checkbox" ${checked}><span class="lbl" title="${esc(o.label)}">${esc(o.label)}</span></label><span class="cnt">${o.count}</span>`;
      row.querySelector('input').onchange = (ev) => {
        if (ev.target.checked) selectedSet.add(o.val); else selectedSet.delete(o.val);
        updateSummary();
        S.page = 1;
        applyFiltersAndRender();
      };
      listDiv.appendChild(row);
    }
  };
  drawOpts();
  if (filterInput) filterInput.oninput = () => drawOpts(filterInput.value);
}

function applyFiltersAndRender() {
  const f = S.filters;
  const tokens = parseSearchTokens(f.text);
  const pMin = f.priceMin !== '' ? Number(f.priceMin) : null;
  const pMax = f.priceMax !== '' ? Number(f.priceMax) : null;
  const colArr = [...f.colors];

  const out = S.allItems.filter((it) => {
    // Text query + optional NOT
    if (tokens.length) {
      const matched = tokens.every((t) => matchToken(it, t));
      if (f.not ? matched : !matched) return false;
    }
    // Color identity
    if (colArr.length) {
      const ci = extractColors(it.color_identity || it.colors);
      const isColorless = ci.length === 0;
      if (f.colorMode === 'and') {
        for (const c of colArr) {
          if (c === 'C') { if (!isColorless) return false; }
          else if (!ci.includes(c)) return false;
        }
      } else {
        const hit = colArr.some((c) => (c === 'C' ? isColorless : ci.includes(c)));
        if (!hit) return false;
      }
    }
    if (f.notInDeck && it.decks && it.decks.length > 0) return false;
    if (pMin != null && !isNaN(pMin) && (it.price_usd == null || it.price_usd < pMin)) return false;
    if (pMax != null && !isNaN(pMax) && (it.price_usd == null || it.price_usd > pMax)) return false;
    if (f.types.size) {
      const pt = cardPrimaryTypes(it.type_line);
      if (!pt.some((t) => f.types.has(t))) return false;
    }
    if (f.rarities.size && !f.rarities.has((it.rarity || '').toLowerCase())) return false;
    if (f.sets.size && !f.sets.has((it.set_code || '').toUpperCase())) return false;
    if (f.finishes.size && !f.finishes.has((it.finish || 'regular').toLowerCase())) return false;
    if (f.locations.size) {
      const loc = it.location || '(No location)';
      if (!f.locations.has(loc)) return false;
    }
    if (f.tags.size) {
      const itTags = (it.tags || '').split(',').map((s) => s.trim()).filter(Boolean);
      if (!itTags.some((t) => f.tags.has(t))) return false;
    }
    return true;
  });

  // Sort
  const s = S.sort;
  out.sort((a, b) => {
    switch (s) {
      case 'name': return (a.card_name || '').localeCompare(b.card_name || '');
      case 'price_desc': return (b.price_usd ?? -1) - (a.price_usd ?? -1);
      case 'price_asc': return (a.price_usd ?? 1e9) - (b.price_usd ?? 1e9);
      case 'value_desc': return ((b.price_usd ?? 0) * b.quantity) - ((a.price_usd ?? 0) * a.quantity);
      case 'qty_desc': return b.quantity - a.quantity || (a.card_name || '').localeCompare(b.card_name || '');
      case 'rarity': {
        const ra = RARITY_ORDER[(a.rarity || '').toLowerCase()] ?? 9;
        const rb = RARITY_ORDER[(b.rarity || '').toLowerCase()] ?? 9;
        return ra - rb || (b.price_usd ?? -1) - (a.price_usd ?? -1);
      }
      case 'set':
        return (a.set_code || '').localeCompare(b.set_code || '') ||
          (parseInt(a.card_number, 10) || 0) - (parseInt(b.card_number, 10) || 0);
      case 'cmc': return (a.cmc ?? 99) - (b.cmc ?? 99) || (a.card_name || '').localeCompare(b.card_name || '');
      case 'added':
      default:
        return (b.added_at || b.timestamp || '').localeCompare(a.added_at || a.timestamp || '') || b.id - a.id;
    }
  });

  S.filteredItems = out;
  renderActiveChips();
  renderCollectionSummary();
  if (S.colSubTab === 'stats') renderCollectionStats();
  else renderCollection();
}

function renderActiveChips() {
  const el = $('active-chips');
  const f = S.filters;
  const chips = [];
  if (f.text.trim()) chips.push({ lbl: (f.not ? 'NOT ' : '') + `"${f.text.trim()}"`, clear: () => { f.text = ''; f.not = false; $('f-search').value = ''; $('f-not').checked = false; } });
  if (f.colors.size) chips.push({ lbl: `Color (${f.colorMode.toUpperCase()}): ${[...f.colors].join('')}`, clear: () => { f.colors.clear(); updateColorButtons(); } });
  if (f.notInDeck) chips.push({ lbl: 'Not in a deck', clear: () => { f.notInDeck = false; $('f-not-in-deck').checked = false; } });
  if (f.priceMin !== '' || f.priceMax !== '') chips.push({ lbl: `Price: $${f.priceMin || '0'} – $${f.priceMax || '∞'}`, clear: () => { f.priceMin = ''; f.priceMax = ''; $('f-pmin').value = ''; $('f-pmax').value = ''; } });
  for (const [label, set] of [['Type', f.types], ['Rarity', f.rarities], ['Set', f.sets], ['Finish', f.finishes], ['Loc', f.locations], ['Tag', f.tags]]) {
    for (const v of set) chips.push({ lbl: `${label}: ${v}`, clear: () => { set.delete(v); rebuildFilterDropdowns(); } });
  }
  el.hidden = false;
  el.innerHTML = '';
  if (!chips.length) {
    el.innerHTML = '<span class="chips-placeholder">No active filters</span>';
    return;
  }
  for (const ch of chips) {
    const span = document.createElement('span');
    span.className = 'filter-chip';
    span.innerHTML = `${esc(ch.lbl)} <button title="Remove">&times;</button>`;
    span.querySelector('button').onclick = () => { ch.clear(); S.page = 1; applyFiltersAndRender(); };
    el.appendChild(span);
  }
}

function renderCollectionSummary() {
  const isArena = S.area === 'arena';
  const totalCopies = S.filteredItems.reduce((a, i) => a + (i.quantity || 0), 0);
  const allCopies = S.allItems.reduce((a, i) => a + (i.quantity || 0), 0);
  const filtered = S.filteredItems.length !== S.allItems.length;
  const countTxt = filtered
    ? `<strong>${totalCopies.toLocaleString()}</strong> / ${allCopies.toLocaleString()} cards`
    : `<strong>${totalCopies.toLocaleString()}</strong> cards (${S.allItems.length.toLocaleString()} unique)`;
  if (isArena) {
    $('col-summary').innerHTML = `<span class="summary-metric">${countTxt} (Arena)</span>`;
    return;
  }
  const totalVal = S.filteredItems.reduce((a, i) => a + (i.price_usd || 0) * (i.quantity || 0), 0);
  const sellHtml = S.sellRate > 0
    ? ` &middot; <span class="summary-metric">${S.sellRate}%: <span class="val">${fmtMoney(totalVal * S.sellRate / 100)}</span></span>`
    : '';
  $('col-summary').innerHTML =
    `<span class="summary-metric">${countTxt}</span>` +
    ` &middot; <span class="summary-metric">Market: <span class="val">${fmtMoney(totalVal)}</span></span>` + sellHtml;
}

function updateBulkBar() {
  const n = S.selectedIds.size;
  $('bulk-bar').hidden = (n === 0);
  if (n > 0) $('bulk-count').textContent = `${n} selected`;
}

function toggleSelect(id, idx, shiftKey, checked) {
  if (shiftKey && S.lastClickedIdx != null) {
    const start = Math.min(S.lastClickedIdx, idx);
    const end = Math.max(S.lastClickedIdx, idx);
    for (let i = start; i <= end; i++) {
      const it = S.filteredItems[i];
      if (!it) continue;
      if (checked) S.selectedIds.add(it.id); else S.selectedIds.delete(it.id);
    }
    renderCollection();
  } else {
    if (checked) S.selectedIds.add(id); else S.selectedIds.delete(id);
  }
  S.lastClickedIdx = idx;
  updateBulkBar();
}

function renderCollection() {
  hideHoverPreview();
  const wrap = $('col-content');
  const pager = $('col-pager');
  const items = S.filteredItems;
  if (!items.length) {
    wrap.innerHTML = `<div class="empty-state">${S.allItems.length ? 'No cards match your current filters.' : 'Your collection is empty — scan a card or click <b>+ Quick Add</b>.'}</div>`;
    pager.hidden = true;
    updateBulkBar();
    return;
  }

  const totalPages = Math.max(1, Math.ceil(items.length / S.pageSize));
  if (S.page > totalPages) S.page = totalPages;
  const start = (S.page - 1) * S.pageSize;
  const slice = items.slice(start, start + S.pageSize);

  const isArena = S.area === 'arena';
  if (S.view === 'grid') {
    const grid = document.createElement('div');
    grid.className = 'card-grid';
    slice.forEach((it, localIdx) => {
      const absIdx = start + localIdx;
      const sel = !isArena && S.selectedIds.has(it.id);
      const tile = document.createElement('div');
      tile.className = 'card-tile' + (sel ? ' selected' : '');
      const rar = (it.rarity || 'common').toLowerCase();
      const finBadge = !isArena && it.finish && it.finish !== 'regular'
        ? `<span class="pill foil">${esc(it.finish.toUpperCase())}</span>`
        : '<span></span>';
      const priceBadge = !isArena && it.price_usd != null ? `<span class="card-tile-price">${fmtMoney(it.price_usd)}</span>` : '';
      const artHtml = it.image_uri
        ? `<img src="${esc(it.image_uri)}" alt="${esc(it.card_name)}" loading="lazy">`
        : `<div class="art-fallback">${esc(it.card_name)}</div>`;
      const extraTags = [];
      if (!isArena && it.location) extraTags.push(`<span class="mini-tag">${esc(it.location)}</span>`);
      for (const dn of (it.decks || []).slice(0, 2)) extraTags.push(`<span class="mini-tag deck">${esc(dn)}</span>`);
      if (!isArena && it.tags) {
        for (const tg of it.tags.split(',').map((s) => s.trim()).filter(Boolean).slice(0, 2)) {
          extraTags.push(`<span class="mini-tag">#${esc(tg)}</span>`);
        }
      }
      tile.innerHTML = `
        <div class="card-tile-art">
          ${isArena ? '' : `<div class="card-tile-check"><input type="checkbox" ${sel ? 'checked' : ''}></div>`}
          <div class="card-tile-qty">&times;${it.quantity}</div>
          ${artHtml}
          <div class="card-tile-badges">${finBadge}${priceBadge}</div>
        </div>
        <div class="card-tile-meta">
          <div class="card-tile-name" title="${esc(it.card_name)}">${esc(it.card_name)}</div>
          <div class="card-tile-sub">
            <span><span class="rarity-dot rarity-${esc(rar)}"></span>${esc((it.set_code || '').toUpperCase())} #${esc(it.card_number || '')}</span>
            <span>${isArena ? 'Arena' : esc(it.condition || '')}</span>
          </div>
          ${extraTags.length ? `<div class="card-tile-tags">${extraTags.join('')}</div>` : ''}
        </div>`;
      if (!isArena) {
        const cb = tile.querySelector('input[type="checkbox"]');
        tile.querySelector('.card-tile-check').onclick = (ev) => ev.stopPropagation();
        cb.onclick = (ev) => {
          ev.stopPropagation();
          toggleSelect(it.id, absIdx, ev.shiftKey, cb.checked);
          tile.classList.toggle('selected', S.selectedIds.has(it.id));
        };
      }
      tile.onclick = () => openCardModal(it);
      grid.appendChild(tile);
    });
    wrap.innerHTML = '';
    wrap.appendChild(grid);
  } else {
    const tblWrap = document.createElement('div');
    tblWrap.className = 'panel table-wrap';
    tblWrap.style.padding = '0.35rem 0.65rem';
    tblWrap.innerHTML = `<table class="data-table"><thead><tr>
      ${isArena ? '' : '<th style="width:28px"></th>'}
      <th style="width:42px"></th>
      <th>Card</th>
      <th>Mana</th>
      <th>Set</th>
      ${isArena ? '' : '<th>Finish</th>'}
      <th>${isArena ? 'Arena Decks' : 'Location / Decks'}</th>
      <th class="num">Qty</th>
      ${isArena ? '' : '<th class="num">Price</th><th class="num">Total</th>'}
    </tr></thead><tbody></tbody></table>`;
    const tbody = tblWrap.querySelector('tbody');
    slice.forEach((it, localIdx) => {
      const absIdx = start + localIdx;
      const sel = !isArena && S.selectedIds.has(it.id);
      const tr = document.createElement('tr');
      if (sel) tr.className = 'selected';
      const rar = (it.rarity || 'common').toLowerCase();
      const thumb = it.image_uri ? `<img class="thumb" src="${esc(it.image_uri)}" loading="lazy">` : `<div class="thumb"></div>`;
      const fin = it.finish && it.finish !== 'regular' ? `<span class="pill foil">${esc(it.finish)}</span>` : `<span class="muted">regular</span>`;
      const locDecks = [
        (!isArena && it.location) ? `<span class="mini-tag">${esc(it.location)}</span>` : '',
        ...(it.decks || []).slice(0, 2).map((d) => `<span class="mini-tag deck">${esc(d)}</span>`),
      ].filter(Boolean).join(' ');
      const total = it.price_usd != null ? fmtMoney(it.price_usd * it.quantity) : '—';
      tr.innerHTML = `
        ${isArena ? '' : `<td><input type="checkbox" ${sel ? 'checked' : ''} style="accent-color:var(--accent)"></td>`}
        <td>${thumb}</td>
        <td>
          <div style="font-weight:700;color:var(--text-strong)">${esc(it.card_name)}</div>
          <div class="muted" style="font-size:0.76rem">${esc(it.type_line || '')}</div>
        </td>
        <td style="white-space:nowrap">${renderManaCost(it.mana_cost)}</td>
        <td style="white-space:nowrap"><span class="rarity-dot rarity-${esc(rar)}"></span><strong>${esc((it.set_code || '').toUpperCase())}</strong> <span class="muted">#${esc(it.card_number || '')}</span></td>
        ${isArena ? '' : `<td>${fin}</td>`}
        <td>${locDecks || '<span class="muted">—</span>'}</td>
        <td class="num">${isArena ? `<strong>${it.quantity}</strong>` : `
          <div class="qty-stepper">
            <button class="q-dec" title="Decrease">−</button>
            <span>${it.quantity}</span>
            <button class="q-inc" title="Increase">+</button>
          </div>`}
        </td>
        ${isArena ? '' : `<td class="num">${fmtMoney(it.price_usd)}</td><td class="num" style="color:var(--accent-ink);font-weight:700">${total}</td>`}`;

      if (!isArena) {
        const cb = tr.querySelector('input[type="checkbox"]');
        cb.onclick = (ev) => {
          ev.stopPropagation();
          toggleSelect(it.id, absIdx, ev.shiftKey, cb.checked);
          tr.classList.toggle('selected', S.selectedIds.has(it.id));
        };
        tr.querySelector('.q-dec').onclick = (ev) => { ev.stopPropagation(); stepQty(it, -1); };
        tr.querySelector('.q-inc').onclick = (ev) => { ev.stopPropagation(); stepQty(it, +1); };
      }
      if (it.image_uri) {
        tr.onmouseenter = (ev) => showHoverPreview(it.image_uri, ev);
        tr.onmouseleave = hideHoverPreview;
      }
      tr.onclick = () => openCardModal(it);
      tbody.appendChild(tr);
    });
    wrap.innerHTML = '';
    wrap.appendChild(tblWrap);
  }

  pager.hidden = totalPages <= 1;
  $('pg-text').textContent = `Page ${S.page} of ${totalPages} (${start + 1}–${Math.min(start + slice.length, items.length)} of ${items.length.toLocaleString()})`;
  $('pg-first').disabled = $('pg-prev').disabled = (S.page <= 1);
  $('pg-next').disabled = $('pg-last').disabled = (S.page >= totalPages);
  updateBulkBar();
}

async function stepQty(it, delta) {
  const next = (it.quantity || 1) + delta;
  if (next <= 0) {
    if (!confirm(`Remove "${it.card_name}" from your collection?`)) return;
    await api('/api/collection/' + it.id, { method: 'DELETE' });
    S.allItems = S.allItems.filter((x) => x.id !== it.id);
    S.selectedIds.delete(it.id);
    toast(`Removed ${it.card_name}`);
  } else {
    const res = await api('/api/collection/' + it.id, { method: 'PATCH', body: JSON.stringify({ quantity: next }) });
    Object.assign(it, res.item);
  }
  rebuildFilterDropdowns();
  applyFiltersAndRender();
}

/* ---- Collection Statistics Sub-Tab ---- */
function renderCollectionStats() {
  const items = S.filteredItems;
  const totalCopies = items.reduce((a, i) => a + i.quantity, 0);
  const totalVal = items.reduce((a, i) => a + (i.price_usd || 0) * i.quantity, 0);
  const sellVal = totalVal * (S.sellRate / 100);
  const foilCopies = items.filter((i) => i.finish && i.finish !== 'regular').reduce((a, i) => a + i.quantity, 0);
  const avgVal = totalCopies ? totalVal / totalCopies : 0;

  const byColor = new Map();
  const byRarity = new Map();
  const byType = new Map();
  const bySet = new Map();
  const byLoc = new Map();
  const addMap = (m, k, v) => m.set(k, (m.get(k) || 0) + v);

  for (const it of items) {
    const q = it.quantity || 1;
    const ci = extractColors(it.color_identity || it.colors);
    if (!ci.length) addMap(byColor, 'Colorless', q);
    else if (ci.length > 1) addMap(byColor, 'Multicolor', q);
    else addMap(byColor, COLOR_NAMES[ci[0]], q);

    const r = it.rarity ? (it.rarity[0].toUpperCase() + it.rarity.slice(1)) : 'Unknown';
    addMap(byRarity, r, q);
    addMap(byType, cardMainType(it.type_line), q);
    addMap(bySet, (it.set_code || '???').toUpperCase(), q);
    addMap(byLoc, it.location || '(Unassigned)', q);
  }

  const barBlock = (title, map, maxRows = 10) => {
    const sorted = [...map.entries()].sort((a, b) => b[1] - a[1]).slice(0, maxRows);
    const maxV = sorted.length ? sorted[0][1] : 1;
    return `<div class="panel"><h3>${esc(title)}</h3><div class="bar-list">${sorted.map(([k, v]) => `
      <div class="bar-item">
        <span style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap" title="${esc(k)}">${esc(k)}</span>
        <div class="bar-track"><div class="bar-fill" style="width:${Math.max(2, Math.round(v / maxV * 100))}%"></div></div>
        <span class="num"><strong>${v.toLocaleString()}</strong></span>
      </div>`).join('') || '<div class="muted">No data</div>'}</div></div>`;
  };

  const top12 = [...items]
    .filter((i) => i.price_usd != null)
    .sort((a, b) => (b.price_usd || 0) - (a.price_usd || 0))
    .slice(0, 12);

  const isArena = S.area === 'arena';
  const wc = (S.arenaSummary && S.arenaSummary.wildcards) || {};
  const wcTotal = (wc.common || 0) + (wc.uncommon || 0) + (wc.rare || 0) + (wc.mythic || 0);

  $('col-stats-view').innerHTML = `
    <div class="kpi-grid">
      <div class="kpi-card"><div class="kpi-label">Total Copies</div><div class="kpi-val">${totalCopies.toLocaleString()}</div><div class="kpi-sub">${items.length.toLocaleString()} unique printings</div></div>
      ${isArena ? `
      <div class="kpi-card"><div class="kpi-label">Wildcards</div><div class="kpi-val accent">${wcTotal}</div><div class="kpi-sub">M:${wc.mythic || 0} · R:${wc.rare || 0} · U:${wc.uncommon || 0} · C:${wc.common || 0}</div></div>
      <div class="kpi-card"><div class="kpi-label">Gold</div><div class="kpi-val">${(S.arenaSummary?.gold || 0).toLocaleString()}</div><div class="kpi-sub">MTG Arena currency</div></div>
      <div class="kpi-card"><div class="kpi-label">Gems</div><div class="kpi-val">${(S.arenaSummary?.gems || 0).toLocaleString()}</div><div class="kpi-sub">MTG Arena currency</div></div>
      ` : `
      <div class="kpi-card"><div class="kpi-label">Market Value</div><div class="kpi-val accent">${fmtMoney(totalVal)}</div><div class="kpi-sub">Avg ${fmtMoney(avgVal)} / card</div></div>
      <div class="kpi-card"><div class="kpi-label">Sell Estimate (${S.sellRate || 70}%)</div><div class="kpi-val">${fmtMoney(S.sellRate ? sellVal : totalVal * 0.7)}</div><div class="kpi-sub">Adjustable in toolbar</div></div>
      <div class="kpi-card"><div class="kpi-label">Foils &amp; Etched</div><div class="kpi-val">${foilCopies.toLocaleString()}</div><div class="kpi-sub">${totalCopies ? ((foilCopies / totalCopies) * 100).toFixed(1) : 0}% of cards</div></div>
      `}
    </div>
    ${!isArena && top12.length ? `<div class="panel"><h3>Top Most Valuable Cards</h3><div class="top-cards-strip" id="stats-top12"></div></div>` : ''}
    <div class="grid2-even">
      ${barBlock('By Color Identity', byColor, 8)}
      ${barBlock('By Rarity', byRarity, 6)}
      ${barBlock('By Card Type', byType, 10)}
      ${barBlock('Top Sets', bySet, 12)}
      ${isArena ? '' : barBlock('Top Locations', byLoc, 12)}
    </div>`;

  const topWrap = $('stats-top12');
  if (topWrap) {
    top12.forEach((it) => {
      const div = document.createElement('div');
      div.className = 'card-tile';
      div.innerHTML = `
        <div class="card-tile-art">
          <div class="card-tile-qty">&times;${it.quantity}</div>
          ${it.image_uri ? `<img src="${esc(it.image_uri)}" loading="lazy">` : `<div class="art-fallback">${esc(it.card_name)}</div>`}
          <div class="card-tile-badges"><span></span><span class="card-tile-price">${fmtMoney(it.price_usd)}</span></div>
        </div>
        <div class="card-tile-meta">
          <div class="card-tile-name">${esc(it.card_name)}</div>
          <div class="card-tile-sub"><span>${esc((it.set_code || '').toUpperCase())}</span><span>${esc(it.finish)}</span></div>
        </div>`;
      div.onclick = () => openCardModal(it);
      topWrap.appendChild(div);
    });
  }
}

/* ---- Card Detail & Edit Modal (with Flip + Switch Printing) ---- */
let modalItem = null;
let modalShowingBack = false;

async function openCardModal(it) {
  hideHoverPreview();
  modalItem = it;
  modalShowingBack = false;
  const isArena = S.area === 'arena';
  const root = $('modal-root');
  if (isArena) {
    const arenaDecks = S.decks.filter((d) => d.kind === 'arena');
    const deckOpts = arenaDecks.map((d) => `<option value="${d.id}">${esc(d.name)}</option>`).join('');
    root.innerHTML = `
      <div class="modal-backdrop" id="modal-bg">
        <div class="modal">
          <div class="modal-hdr">
            <h2>${esc(it.card_name)} ${renderManaCost(it.mana_cost)} <span class="pill arena">ARENA</span></h2>
            <button class="ghost" id="m-close">&times; Close</button>
          </div>
          <div class="card-modal-grid">
            <div class="card-modal-art">
              <img id="m-art" src="${esc(it.image_uri || '')}" alt="${esc(it.card_name)}" ${it.image_uri ? '' : 'hidden'}>
              ${it.back_image_uri ? `<button class="sm" id="m-flip" style="width:100%;margin-top:0.5rem">Flip Card Face</button>` : ''}
            </div>
            <div>
              <div style="font-weight:700;color:var(--text-strong)">${esc(it.type_line || '')}</div>
              ${it.oracle_text ? `<div class="oracle-box">${esc(it.oracle_text)}</div>` : ''}
              <div class="row" style="margin:0.6rem 0">
                <span class="pill">${esc((it.set_code || '').toUpperCase())} #${esc(it.card_number || '')}</span>
                <span class="pill muted">${esc(it.set_name || '')}</span>
                <span class="pill arena">Owned in Arena: &times;${it.quantity}</span>
              </div>
              ${it.decks && it.decks.length ? `<div class="row" style="margin:0.5rem 0"><span class="muted">In Arena decks:</span> ${it.decks.map((d) => `<span class="mini-tag deck">${esc(d)}</span>`).join('')}</div>` : ''}
              ${arenaDecks.length ? `<div class="row" style="margin-top:0.9rem"><select id="m-deck">${deckOpts}</select><button class="sm primary" id="m-add-deck">+ Add to Arena Deck</button></div>` : ''}
              <p class="muted" style="margin-top:0.9rem">MTG Arena cards are read-only here — re-import from Arena to update counts.</p>
            </div>
          </div>
        </div>
      </div>`;
    const close = () => { root.innerHTML = ''; modalItem = null; };
    $('m-close').onclick = close;
    $('modal-bg').onclick = (ev) => { if (ev.target.id === 'modal-bg') close(); };
    if ($('m-flip')) $('m-flip').onclick = () => { modalShowingBack = !modalShowingBack; $('m-art').src = modalShowingBack ? it.back_image_uri : it.image_uri; };
    if ($('m-add-deck')) {
      $('m-add-deck').onclick = async () => {
        const did = Number($('m-deck').value);
        try {
          await api(`/api/decks/${did}/cards`, { method: 'POST', body: JSON.stringify({ card_name: it.card_name, card_id: it.card_id, quantity: 1, board: 'main' }) });
          toast('Added to Arena deck');
        } catch (e) { toast(e.message, true); }
      };
    }
    return;
  }
  const deckOpts = S.decks.filter((d) => d.kind !== 'arena').map((d) => `<option value="${d.id}">${esc(d.name)}</option>`).join('');
  root.innerHTML = `
    <div class="modal-backdrop" id="modal-bg">
      <div class="modal">
        <div class="modal-hdr">
          <h2>${esc(it.card_name)} ${renderManaCost(it.mana_cost)}</h2>
          <button class="ghost" id="m-close">&times; Close</button>
        </div>
        <div class="card-modal-grid">
          <div class="card-modal-art">
            <img id="m-art" src="${esc(it.image_uri || '')}" alt="${esc(it.card_name)}" ${it.image_uri ? '' : 'hidden'}>
            ${it.back_image_uri ? `<button class="sm" id="m-flip" style="width:100%;margin-top:0.5rem">Flip Card Face</button>` : ''}
            <div style="margin-top:0.6rem;display:flex;justify-content:space-between;align-items:center">
              <span class="pill">${esc((it.set_code || '').toUpperCase())} #${esc(it.card_number || '')}</span>
              <strong style="color:var(--accent-ink);font-size:1.05rem">${fmtMoney(it.price_usd)}</strong>
            </div>
            <div class="muted" style="margin-top:0.25rem;font-size:0.8rem">${esc(it.set_name || '')}</div>
          </div>
          <div>
            <div style="font-weight:600;color:var(--text-strong)">${esc(it.type_line || '')}</div>
            ${it.oracle_text ? `<div class="oracle-box">${esc(it.oracle_text)}</div>` : ''}
            ${it.decks && it.decks.length ? `<div class="row" style="margin:0.5rem 0"><span class="muted">In decks:</span> ${it.decks.map((d) => `<span class="mini-tag deck">${esc(d)}</span>`).join('')}</div>` : ''}

            <div class="form-grid" style="margin-top:0.75rem">
              <div class="field"><label>Quantity</label><input type="number" id="m-qty" min="1" value="${it.quantity}"></div>
              <div class="field"><label>Condition</label>
                <select id="m-cond">${['Near Mint', 'Lightly Played', 'Moderately Played', 'Heavily Played', 'Damaged'].map((c) => `<option ${it.condition === c ? 'selected' : ''}>${c}</option>`).join('')}</select>
              </div>
              <div class="field"><label>Finish</label>
                <select id="m-finish">${['regular', 'foil', 'etched'].map((f) => `<option value="${f}" ${it.finish === f ? 'selected' : ''}>${f}</option>`).join('')}</select>
              </div>
              <div class="field"><label>Location</label><input id="m-loc" value="${esc(it.location || '')}" placeholder="Binder, box..."></div>
              <div class="field"><label>Tags</label><input id="m-tags" value="${esc(it.tags || '')}" placeholder="trade, staple..."></div>
              <div class="field"><label>Price Override ($)</label><input type="number" step="0.01" id="m-price" value="${it.price_usd != null ? it.price_usd : ''}"></div>
            </div>

            <div class="row" style="margin-top:0.9rem">
              <button class="primary" id="m-save">Save Changes</button>
              <button class="danger" id="m-del">Delete Entry</button>
              <span class="spacer"></span>
              ${S.decks.length ? `<select id="m-deck" style="max-width:170px">${deckOpts}</select><button class="sm" id="m-add-deck">+ Deck</button>` : ''}
            </div>

            <div style="margin-top:1.1rem">
              <div class="row-between" style="margin-bottom:0.25rem">
                <div class="muted" style="font-weight:700">Switch Printing</div>
                <span class="muted" id="m-printings-count" style="font-size:0.78rem"></span>
              </div>
              <div class="printings-carousel" id="m-printings-wrap">
                <div class="printings-strip" id="m-printings"><span class="muted">Loading printings...</span></div>
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>`;

  const close = () => { root.innerHTML = ''; modalItem = null; };
  $('m-close').onclick = close;
  $('modal-bg').onclick = (ev) => { if (ev.target.id === 'modal-bg') close(); };
  if ($('m-flip')) {
    $('m-flip').onclick = () => {
      modalShowingBack = !modalShowingBack;
      $('m-art').src = modalShowingBack ? it.back_image_uri : it.image_uri;
    };
  }

  let chosenCardId = it.card_id || null;
  $('m-save').onclick = async () => {
    try {
      const pVal = $('m-price').value.trim();
      const body = {
        card_id: chosenCardId,
        quantity: Number($('m-qty').value),
        condition: $('m-cond').value,
        finish: $('m-finish').value,
        location: $('m-loc').value.trim(),
        tags: $('m-tags').value.trim(),
        price_usd: pVal === '' ? null : Number(pVal),
      };
      const res = await api('/api/collection/' + it.id, { method: 'PATCH', body: JSON.stringify(body) });
      Object.assign(it, res.item);
      rebuildFilterDropdowns();
      applyFiltersAndRender();
      toast('Saved changes');
      close();
    } catch (e) { toast(e.message, true); }
  };

  $('m-del').onclick = async () => {
    if (!confirm(`Delete ${it.card_name} from your collection?`)) return;
    try {
      await api('/api/collection/' + it.id, { method: 'DELETE' });
      S.allItems = S.allItems.filter((x) => x.id !== it.id);
      S.selectedIds.delete(it.id);
      rebuildFilterDropdowns();
      applyFiltersAndRender();
      toast('Deleted entry');
      close();
    } catch (e) { toast(e.message, true); }
  };

  if ($('m-add-deck')) {
    $('m-add-deck').onclick = async () => {
      const did = Number($('m-deck').value);
      try {
        await api(`/api/decks/${did}/cards`, {
          method: 'POST',
          body: JSON.stringify({ card_name: it.card_name, card_id: it.card_id, quantity: 1, board: 'main' }),
        });
        const dname = S.decks.find((d) => d.id === did)?.name;
        if (dname && !it.decks.includes(dname)) it.decks.push(dname);
        applyFiltersAndRender();
        toast(`Added to ${dname || 'deck'}`);
      } catch (e) { toast(e.message, true); }
    };
  }

  // Fetch printings (3-at-a-time carousel; arrows only when > 3 printings)
  try {
    const pr = await api('/api/cards/printings?name=' + encodeURIComponent(it.card_name));
    const wrap = $('m-printings-wrap');
    const countEl = $('m-printings-count');
    if (!wrap) return;
    const allPrintings = pr.cards || [];
    if (!allPrintings.length) {
      wrap.innerHTML = '<span class="muted">No other printings found in local catalog.</span>';
      return;
    }
    const PAGE = 3;
    const activeIdx = allPrintings.findIndex((c) => c.id === chosenCardId);
    let offset = activeIdx >= 0 ? Math.floor(activeIdx / PAGE) * PAGE : 0;
    const maxOffset = Math.max(0, allPrintings.length - PAGE);
    if (offset > maxOffset) offset = maxOffset;

    const renderPrintingsPage = () => {
      const showArrows = allPrintings.length > PAGE;
      const slice = allPrintings.slice(offset, offset + PAGE);
      if (countEl) {
        countEl.textContent = showArrows
          ? `${offset + 1}–${offset + slice.length} of ${allPrintings.length}`
          : `${allPrintings.length} printing${allPrintings.length === 1 ? '' : 's'}`;
      }
      wrap.innerHTML = '';
      if (showArrows) {
        const prevBtn = document.createElement('button');
        prevBtn.type = 'button';
        prevBtn.className = 'printings-arrow';
        prevBtn.title = 'Previous printings';
        prevBtn.textContent = '‹';
        prevBtn.disabled = offset <= 0;
        prevBtn.onclick = () => { offset = Math.max(0, offset - PAGE); renderPrintingsPage(); };
        wrap.appendChild(prevBtn);
      }
      const strip = document.createElement('div');
      strip.className = 'printings-strip';
      for (const c of slice) {
        const div = document.createElement('div');
        div.className = 'printing-opt' + (c.id === chosenCardId ? ' active' : '');
        div.innerHTML = `
          ${c.image_uri ? `<img src="${esc(c.image_uri)}" loading="lazy">` : ''}
          <div class="p-set" title="${esc(c.set_name || c.set_code)}">${esc(c.set_code.toUpperCase())} #${esc(c.collector_number)}</div>
          <div class="p-price">${fmtMoney(c.price_usd)}</div>`;
        div.onclick = () => {
          chosenCardId = c.id;
          strip.querySelectorAll('.printing-opt').forEach((x) => x.classList.remove('active'));
          div.classList.add('active');
          if (c.image_uri) { $('m-art').src = c.image_uri; $('m-art').hidden = false; }
          if (c.price_usd != null) $('m-price').value = c.price_usd;
        };
        strip.appendChild(div);
      }
      wrap.appendChild(strip);
      if (showArrows) {
        const nextBtn = document.createElement('button');
        nextBtn.type = 'button';
        nextBtn.className = 'printings-arrow';
        nextBtn.title = 'Next printings';
        nextBtn.textContent = '›';
        nextBtn.disabled = offset >= maxOffset;
        nextBtn.onclick = () => { offset = Math.min(maxOffset, offset + PAGE); renderPrintingsPage(); };
        wrap.appendChild(nextBtn);
      }
    };
    renderPrintingsPage();
  } catch { /* ignore */ }
}

/* ---- Quick-Add from Scryfall Modal ---- */
function openQuickAddModal(onPick = null, title = 'Quick Add Card to Collection') {
  const root = $('modal-root');
  root.innerHTML = `
    <div class="modal-backdrop" id="modal-bg">
      <div class="modal">
        <div class="modal-hdr">
          <h2>${esc(title)}</h2>
          <button class="ghost" id="m-close">&times; Close</button>
        </div>
        <div class="row">
          <input id="qa-q" style="flex:1" placeholder="Search Scryfall catalog (e.g. Sol Ring, Lightning Bolt)..." autofocus>
          <input id="qa-set" style="width:95px" placeholder="Set (opt)">
          <button class="primary" id="qa-go">Search</button>
        </div>
        ${onPick ? '' : `
        <div class="row" style="margin-top:0.55rem">
          <label class="muted">Qty <input type="number" id="qa-qty" value="1" min="1" style="width:65px"></label>
          <select id="qa-finish"><option value="regular">Regular</option><option value="foil">Foil</option><option value="etched">Etched</option></select>
          <select id="qa-cond"><option>Near Mint</option><option>Lightly Played</option><option>Moderately Played</option><option>Heavily Played</option></select>
          <input id="qa-loc" placeholder="Location (opt)" style="width:150px">
        </div>`}
        <div class="search-results-grid" id="qa-res"><div class="muted">Type a card name to search 117k+ printings.</div></div>
      </div>
    </div>`;
  const close = () => { root.innerHTML = ''; };
  $('m-close').onclick = close;
  $('modal-bg').onclick = (ev) => { if (ev.target.id === 'modal-bg') close(); };

  const runSearch = async () => {
    const q = $('qa-q').value.trim();
    const set = $('qa-set').value.trim();
    if (!q && !set) return;
    $('qa-res').innerHTML = '<div class="muted">Searching...</div>';
    try {
      const res = await api(`/api/cards/search?q=${encodeURIComponent(q)}&set=${encodeURIComponent(set)}&limit=36`);
      const box = $('qa-res');
      if (!res.cards.length) { box.innerHTML = '<div class="muted">No cards found.</div>'; return; }
      box.innerHTML = '';
      for (const c of res.cards) {
        const tile = document.createElement('div');
        tile.className = 'card-tile';
        tile.innerHTML = `
          <div class="card-tile-art">
            ${c.image_uri ? `<img src="${esc(c.image_uri)}" loading="lazy">` : `<div class="art-fallback">${esc(c.name)}</div>`}
            <div class="card-tile-badges"><span></span><span class="card-tile-price">${fmtMoney(c.price_usd)}</span></div>
          </div>
          <div class="card-tile-meta">
            <div class="card-tile-name" title="${esc(c.name)}">${esc(c.name)}</div>
            <div class="card-tile-sub"><span>${esc(c.set_code.toUpperCase())} #${esc(c.collector_number)}</span><span>+ Add</span></div>
          </div>`;
        tile.onclick = async () => {
          if (onPick) {
            await onPick(c);
          } else {
            try {
              const r = await api('/api/collection', {
                method: 'POST',
                body: JSON.stringify({
                  card_id: c.id,
                  quantity: Number($('qa-qty').value) || 1,
                  finish: $('qa-finish').value,
                  condition: $('qa-cond').value,
                  location: $('qa-loc').value.trim(),
                }),
              });
              const idx = S.allItems.findIndex((x) => x.id === r.item.id);
              if (idx >= 0) S.allItems[idx] = r.item; else S.allItems.unshift(r.item);
              rebuildFilterDropdowns();
              applyFiltersAndRender();
              toast(`Added ${c.name} (${c.set_code.toUpperCase()})`);
            } catch (e) { toast(e.message, true); }
          }
        };
        box.appendChild(tile);
      }
    } catch (e) { toast(e.message, true); }
  };
  $('qa-go').onclick = runSearch;
  $('qa-q').onkeydown = (ev) => { if (ev.key === 'Enter') runSearch(); };
}

/* ---- Backups Modal ---- */
async function openBackupsModal() {
  const root = $('modal-root');
  root.innerHTML = `
    <div class="modal-backdrop" id="modal-bg">
      <div class="modal narrow">
        <div class="modal-hdr">
          <h2>Personal Collection Backups</h2>
          <button class="ghost" id="m-close">&times; Close</button>
        </div>
        <div class="row" style="margin-bottom:0.85rem">
          <button class="primary" id="bk-create">Create Snapshot Now</button>
          <span class="muted">Online SQLite snapshot of your collection &amp; decks.</span>
        </div>
        <div id="bk-list"><div class="muted">Loading...</div></div>
      </div>
    </div>`;
  const close = () => { root.innerHTML = ''; };
  $('m-close').onclick = close;
  $('modal-bg').onclick = (ev) => { if (ev.target.id === 'modal-bg') close(); };

  const load = async () => {
    const res = await api('/api/backups');
    const el = $('bk-list');
    if (!res.backups.length) { el.innerHTML = '<div class="muted">No backups yet.</div>'; return; }
    el.innerHTML = res.backups.map((b) => `
      <div class="row-between" style="padding:0.5rem 0;border-bottom:1px solid var(--border)">
        <div>
          <div style="font-weight:700">${esc(b.id)}</div>
          <div class="muted">${(b.size_bytes / 1024).toFixed(1)} KB</div>
        </div>
        <div class="row">
          <button class="sm" data-restore="${esc(b.id)}">Restore</button>
          <button class="sm danger" data-del="${esc(b.id)}">Delete</button>
        </div>
      </div>`).join('');
    el.querySelectorAll('[data-restore]').forEach((btn) => {
      btn.onclick = async () => {
        if (!confirm(`Restore backup ${btn.dataset.restore}? (A safety snapshot will be taken first.)`)) return;
        await api(`/api/backups/${encodeURIComponent(btn.dataset.restore)}/restore`, { method: 'POST' });
        toast('Backup restored!');
        S.colLoaded = false;
        loadCollection(true);
        load();
      };
    });
    el.querySelectorAll('[data-del]').forEach((btn) => {
      btn.onclick = async () => {
        await api(`/api/backups/${encodeURIComponent(btn.dataset.del)}`, { method: 'DELETE' });
        toast('Backup deleted');
        load();
      };
    });
  };
  $('bk-create').onclick = async () => {
    await api('/api/backups', { method: 'POST', body: JSON.stringify({ label: 'manual' }) });
    toast('Backup created');
    load();
  };
  load();
}

/* ---- Wire Collection Controls ---- */
function updateColorButtons() {
  document.querySelectorAll('#f-colors .pip-btn').forEach((b) => {
    b.classList.toggle('active', S.filters.colors.has(b.dataset.c));
  });
}

let searchDebounce = null;
$('f-search').oninput = () => {
  clearTimeout(searchDebounce);
  searchDebounce = setTimeout(() => {
    S.filters.text = $('f-search').value;
    S.page = 1;
    applyFiltersAndRender();
  }, 120);
};
$('f-not').onchange = () => { S.filters.not = $('f-not').checked; S.page = 1; applyFiltersAndRender(); };
$('f-not-in-deck').onchange = () => { S.filters.notInDeck = $('f-not-in-deck').checked; S.page = 1; applyFiltersAndRender(); };
$('f-pmin').oninput = () => { S.filters.priceMin = $('f-pmin').value; S.page = 1; applyFiltersAndRender(); };
$('f-pmax').oninput = () => { S.filters.priceMax = $('f-pmax').value; S.page = 1; applyFiltersAndRender(); };

document.querySelectorAll('#f-colors .pip-btn').forEach((btn) => {
  btn.onclick = () => {
    const c = btn.dataset.c;
    if (S.filters.colors.has(c)) S.filters.colors.delete(c); else S.filters.colors.add(c);
    updateColorButtons();
    S.page = 1;
    applyFiltersAndRender();
  };
});

document.querySelectorAll('#f-color-mode button').forEach((btn) => {
  btn.onclick = () => {
    S.filters.colorMode = btn.dataset.mode;
    document.querySelectorAll('#f-color-mode button').forEach((b) => b.classList.toggle('active', b === btn));
    S.page = 1;
    applyFiltersAndRender();
  };
});

$('f-clear').onclick = () => {
  S.filters = {
    text: '', not: false, colors: new Set(), colorMode: 'and', notInDeck: false,
    priceMin: '', priceMax: '', types: new Set(), rarities: new Set(),
    sets: new Set(), finishes: new Set(), locations: new Set(), tags: new Set(),
  };
  $('f-search').value = ''; $('f-not').checked = false; $('f-not-in-deck').checked = false;
  $('f-pmin').value = ''; $('f-pmax').value = '';
  updateColorButtons();
  rebuildFilterDropdowns();
  S.page = 1;
  applyFiltersAndRender();
};

$('col-sort').value = S.sort;
$('col-sort').onchange = () => {
  S.sort = $('col-sort').value;
  localStorage.setItem('cs_sort', S.sort);
  S.page = 1;
  applyFiltersAndRender();
};

$('col-pagesize').value = String(S.pageSize);
$('col-pagesize').onchange = () => {
  S.pageSize = Number($('col-pagesize').value);
  localStorage.setItem('cs_pagesize', String(S.pageSize));
  S.page = 1;
  renderCollection();
};

$('col-sellrate').value = String(S.sellRate);
$('col-sellrate').onchange = () => {
  S.sellRate = Number($('col-sellrate').value);
  localStorage.setItem('cs_sellrate', String(S.sellRate));
  renderCollectionSummary();
  if (S.colSubTab === 'stats') renderCollectionStats();
};

document.querySelectorAll('#col-view-switch button').forEach((btn) => {
  btn.classList.toggle('active', btn.dataset.view === S.view);
  btn.onclick = () => {
    S.view = btn.dataset.view;
    localStorage.setItem('cs_view', S.view);
    document.querySelectorAll('#col-view-switch button').forEach((b) => b.classList.toggle('active', b === btn));
    renderCollection();
  };
});

document.querySelectorAll('#col-area-switch button').forEach((btn) => {
  btn.classList.toggle('active', btn.dataset.area === S.area);
  btn.onclick = () => {
    if (S.area === btn.dataset.area) return;
    S.area = btn.dataset.area;
    localStorage.setItem('cs_area', S.area);
    document.querySelectorAll('#col-area-switch button').forEach((b) => b.classList.toggle('active', b === btn));
    S.colLoaded = false;
    S.page = 1;
    S.filters.sets.clear();
    S.filters.locations.clear();
    S.filters.tags.clear();
    S.filters.finishes.clear();
    loadCollection(true);
  };
});

$('btn-arena-import').onclick = () => $('arena-file-input').click();
$('arena-file-input').onchange = async (ev) => {
  const files = [...ev.target.files];
  ev.target.value = '';
  if (!files.length) return;
  const fd = new FormData();
  for (const f of files) fd.append('files', f, f.name);
  try {
    toast('Importing MTG Arena export...');
    const res = await api('/api/arena/import', { method: 'POST', body: fd });
    const r = res.result;
    const parts = [];
    if (r.collection_imported) parts.push(`${r.arena.cards.toLocaleString()} Arena cards`);
    if (r.decks_imported != null) parts.push(`${r.decks_imported} Arena decks`);
    toast(`Imported ${parts.join(' & ')}`);
    S.arenaSummary = r.arena;
    S.colLoaded = false;
    S.decks = [];
    loadCollection(true);
  } catch (e) { toast(e.message, true); }
};

document.querySelectorAll('#col-subtabs button').forEach((btn) => {
  btn.onclick = () => {
    S.colSubTab = btn.dataset.sub;
    document.querySelectorAll('#col-subtabs button').forEach((b) => b.classList.toggle('active', b === btn));
    $('col-inventory-wrap').hidden = (S.colSubTab !== 'inventory');
    $('col-stats-view').hidden = (S.colSubTab !== 'stats');
    if (S.colSubTab === 'stats') renderCollectionStats(); else renderCollection();
  };
});

$('pg-first').onclick = () => { S.page = 1; renderCollection(); window.scrollTo(0, 0); };
$('pg-prev').onclick = () => { S.page = Math.max(1, S.page - 1); renderCollection(); window.scrollTo(0, 0); };
$('pg-next').onclick = () => { S.page += 1; renderCollection(); window.scrollTo(0, 0); };
$('pg-last').onclick = () => { S.page = Math.ceil(S.filteredItems.length / S.pageSize); renderCollection(); window.scrollTo(0, 0); };

$('btn-quick-add').onclick = () => openQuickAddModal();
$('btn-backups').onclick = openBackupsModal;

$('col-export').onchange = () => {
  const fmt = $('col-export').value;
  $('col-export').value = '';
  if (!fmt) return;
  let url = `/api/collection/export?format=${encodeURIComponent(fmt)}`;
  if (S.selectedIds.size > 0) {
    url += `&ids=${[...S.selectedIds].join(',')}`;
  } else if (S.filteredItems.length < S.allItems.length) {
    url += `&ids=${S.filteredItems.map((i) => i.id).join(',')}`;
  }
  location.href = url;
};

$('btn-import-csv').onclick = () => $('csv-file-input').click();
$('csv-file-input').onchange = async (ev) => {
  const file = ev.target.files[0];
  ev.target.value = '';
  if (!file) return;
  try {
    const csv = await file.text();
    const res = await api('/api/collection/import', { method: 'POST', body: JSON.stringify({ csv }) });
    toast(`Imported ${res.imported} cards`);
    loadCollection(true);
  } catch (e) { toast(e.message, true); }
};

/* Bulk Actions */
$('bulk-select-all').onclick = () => {
  for (const it of S.filteredItems) S.selectedIds.add(it.id);
  renderCollection();
};
$('bulk-clear').onclick = () => { S.selectedIds.clear(); renderCollection(); };

async function runBulk(action, extra = {}) {
  const ids = [...S.selectedIds];
  if (!ids.length) return;
  try {
    const res = await api('/api/collection/bulk', { method: 'POST', body: JSON.stringify({ ids, action, ...extra }) });
    toast(`Updated ${res.affected} entries`);
    S.selectedIds.clear();
    loadCollection(true);
  } catch (e) { toast(e.message, true); }
}

$('bulk-loc').onclick = () => { const v = prompt('Move selected cards to location (leave empty to clear):'); if (v !== null) runBulk('location', { value: v }); };
$('bulk-add-tag').onclick = () => { const v = prompt('Tag to add:'); if (v) runBulk('add_tag', { value: v }); };
$('bulk-rem-tag').onclick = () => { const v = prompt('Tag to remove:'); if (v) runBulk('remove_tag', { value: v }); };
$('bulk-cond').onclick = () => { const v = prompt('Condition (Near Mint, Lightly Played, Moderately Played, Heavily Played, Damaged):', 'Near Mint'); if (v) runBulk('condition', { value: v }); };
$('bulk-deck').onclick = () => {
  if (!S.decks.length) { toast('Create a deck first on the Decks tab', true); return; }
  const list = S.decks.map((d) => `${d.id}: ${d.name}`).join('\n');
  const id = Number(prompt(`Enter Deck ID to add selected cards to:\n${list}`, String(S.decks[0].id)));
  if (id) runBulk('add_to_deck', { deck_id: id });
};
$('bulk-del').onclick = () => { if (confirm(`Delete ${S.selectedIds.size} selected entries permanently?`)) runBulk('delete'); };

// Close open multi-filter dropdowns when clicking outside
document.addEventListener('click', (ev) => {
  document.querySelectorAll('details.multi-filter[open]').forEach((d) => {
    if (!d.contains(ev.target)) d.open = false;
  });
});

/* ============================================================================
   DECKS: GALLERY + FULL DECK BUILDER
   ============================================================================ */
async function loadDecks() {
  try {
    const res = await api('/api/decks');
    S.decks = res.decks || [];
    if (S.activeDeckId) openDeck(S.activeDeckId);
    else renderDeckGallery();
  } catch (e) { toast(e.message, true); }
}

function renderDeckGallery() {
  $('deck-gallery-view').hidden = false;
  $('deck-builder-view').hidden = true;
  const q = ($('deck-search').value || '').toLowerCase().trim();
  const fmt = $('deck-filter-fmt').value;
  const sort = $('deck-sort').value;

  let list = S.decks.filter((d) => {
    if (S.deckKind !== 'all' && d.kind !== S.deckKind) return false;
    if (fmt && d.format !== fmt) return false;
    if (q) {
      const hay = `${d.name} ${(d.commanders || []).join(' ')} ${d.format}`.toLowerCase();
      if (!hay.includes(q)) return false;
    }
    return true;
  });

  list.sort((a, b) => {
    if (sort === 'name') return a.name.localeCompare(b.name);
    if (sort === 'owned') return (b.owned_count / Math.max(1, b.card_count)) - (a.owned_count / Math.max(1, a.card_count));
    if (sort === 'missing') return a.missing_count - b.missing_count;
    if (sort === 'value') return (b.total_value || 0) - (a.total_value || 0);
    if (sort === 'cards') return b.card_count - a.card_count;
    return (b.updated_at || '').localeCompare(a.updated_at || '');
  });

  const grid = $('deck-grid');
  if (!list.length) {
    grid.innerHTML = '<div class="empty-state">No decks found — create one above!</div>';
    return;
  }
  grid.innerHTML = '';
  for (const d of list) {
    const pct = d.card_count ? Math.round((d.owned_count / d.card_count) * 100) : 0;
    const card = document.createElement('div');
    card.className = 'deck-card';
    const bgStyle = d.cover_image ? `style="background-image:url('${esc(d.cover_image)}')"` : '';
    card.innerHTML = `
      <div class="deck-card-banner" ${bgStyle}>
        <div class="deck-card-banner-content">
          <div class="deck-card-title">${esc(d.name)}</div>
          <div class="deck-card-cmd">${esc((d.commanders || []).join(' / ') || d.format)}</div>
        </div>
      </div>
      <div class="deck-card-body">
        <div class="row-between">
          <div class="row" style="gap:0.35rem">
            <span class="pill muted">${esc(d.format)}</span>
            ${d.kind === 'arena' ? '<span class="pill arena">ARENA</span>' : ''}
          </div>
          <span>${renderColorPips(d.color_identity)}</span>
        </div>
        <div class="progress-track"><div class="progress-fill" style="width:${pct}%"></div></div>
        <div class="row-between muted" style="font-size:0.8rem">
          <span><strong>${d.owned_count}</strong> / ${d.card_count} owned (${pct}%)</span>
          <strong style="color:var(--accent-ink)">${d.kind === 'arena' ? 'Digital' : fmtMoney(d.total_value)}</strong>
        </div>
        ${d.missing_count > 0 ? `<div class="owned-miss">Missing ${d.missing_count} cards</div>` : `<div class="owned-ok">Complete in collection!</div>`}
      </div>`;
    card.onclick = () => openDeck(d.id);
    grid.appendChild(card);
  }
}

document.querySelectorAll('#deck-kind-switch button').forEach((btn) => {
  btn.classList.toggle('active', btn.dataset.kind === S.deckKind);
  btn.onclick = () => {
    S.deckKind = btn.dataset.kind;
    localStorage.setItem('cs_deckkind', S.deckKind);
    document.querySelectorAll('#deck-kind-switch button').forEach((b) => b.classList.toggle('active', b === btn));
    renderDeckGallery();
  };
});

$('deck-search').oninput = renderDeckGallery;
$('deck-filter-fmt').onchange = renderDeckGallery;
$('deck-sort').onchange = renderDeckGallery;

$('btn-new-deck').onclick = async () => {
  const name = prompt('New deck name:');
  if (!name || !name.trim()) return;
  const kindDefault = S.deckKind === 'arena' ? 'arena' : 'paper';
  const kind = (prompt('Collection kind (paper or arena):', kindDefault) || kindDefault).trim().toLowerCase() === 'arena' ? 'arena' : 'paper';
  const format = prompt('Format (commander, standard, historic, brawl, modern, pioneer, pauper, legacy, casual):', kind === 'arena' ? 'standard' : 'commander') || 'commander';
  try {
    const r = await api('/api/decks', { method: 'POST', body: JSON.stringify({ name: name.trim(), format: format.trim().toLowerCase(), kind }) });
    toast(`Created "${r.deck.name}"`);
    await loadDecks();
    openDeck(r.deck.id);
  } catch (e) { toast(e.message, true); }
};

async function openDeck(deckId) {
  S.activeDeckId = deckId;
  $('deck-gallery-view').hidden = true;
  $('deck-builder-view').hidden = false;
  try {
    const res = await api('/api/decks/' + deckId);
    S.activeDeckDetail = res.detail;
    renderDeckBuilder();
  } catch (e) { toast(e.message, true); }
}

$('btn-deck-back').onclick = () => { S.activeDeckId = null; S.activeDeckDetail = null; loadDecks(); };

function renderDeckBuilder() {
  hideHoverPreview();
  const det = S.activeDeckDetail;
  if (!det) return;
  const d = det.deck;
  const hero = $('deck-hero');
  hero.style.backgroundImage = d.cover_image ? `url('${d.cover_image}')` : 'none';
  $('db-name').value = d.name;
  $('db-format').value = d.format;
  $('db-pips').innerHTML = renderColorPips(d.color_identity);
  const pct = d.card_count ? Math.round((d.owned_count / d.card_count) * 100) : 0;
  $('db-totals').innerHTML =
    `<strong>${d.card_count}</strong> cards &middot; <span class="owned-ok">${d.owned_count} owned (${pct}%)</span>` +
    (d.missing_count ? ` &middot; <span class="owned-miss">${d.missing_count} missing</span>` : '') +
    ` &middot; <strong style="color:var(--accent-ink)">${fmtMoney(det.total_value)}</strong>`;

  // Mana Curve
  const buckets = [0, 0, 0, 0, 0, 0, 0, 0]; // 0,1,2,3,4,5,6,7+
  const nonLands = det.cards.filter((c) => !(c.type_line || '').includes('Land'));
  for (const c of nonLands) {
    const mv = Math.min(7, Math.max(0, Math.floor(c.cmc ?? 0)));
    buckets[mv] += c.quantity;
  }
  const maxB = Math.max(1, ...buckets);
  $('db-curve').innerHTML = buckets.map((cnt, i) => `
    <div class="curve-col">
      <div class="curve-cnt">${cnt || ''}</div>
      <div class="curve-bar" style="height:${Math.max(4, Math.round((cnt / maxB) * 76))}px"></div>
      <div class="curve-lbl">${i === 7 ? '7+' : i}</div>
    </div>`).join('');

  // Group cards
  const groups = new Map();
  const pushGrp = (k, c) => { if (!groups.has(k)) groups.set(k, []); groups.get(k).push(c); };
  for (const c of det.cards) {
    if (c.board === 'commander') { pushGrp('Commander', c); continue; }
    if (c.board === 'side') { pushGrp('Sideboard', c); continue; }
    if (S.deckGroup === 'cost') {
      const mv = (c.type_line || '').includes('Land') ? 'Lands' : `Mana ${Math.min(7, Math.floor(c.cmc ?? 0))}${Math.floor(c.cmc ?? 0) >= 7 ? '+' : ''}`;
      pushGrp(mv, c);
    } else if (S.deckGroup === 'color') {
      const ci = extractColors(c.colors || c.color_identity);
      const lbl = (c.type_line || '').includes('Land') ? 'Lands'
        : (!ci.length ? 'Colorless' : ci.length > 1 ? 'Multicolor' : COLOR_NAMES[ci[0]]);
      pushGrp(lbl, c);
    } else {
      pushGrp(cardMainType(c.type_line), c);
    }
  }

  const host = $('db-cards');
  host.innerHTML = '';
  if (!det.cards.length) {
    host.innerHTML = '<div class="empty-state">No cards in this deck yet — click <b>+ Add Cards</b> or <b>Import List</b>.</div>';
    return;
  }

  if (S.deckView === 'stacks') {
    const stacks = document.createElement('div');
    stacks.className = 'deck-stacks';
    for (const [grpName, list] of groups.entries()) {
      const col = document.createElement('div');
      col.className = 'stack-col';
      const total = list.reduce((a, c) => a + c.quantity, 0);
      col.innerHTML = `<div class="deck-group-hdr"><span>${esc(grpName)}</span><span>${total}</span></div><div class="stack-list"></div>`;
      const sl = col.querySelector('.stack-list');
      for (const c of list) {
        const sc = document.createElement('div');
        sc.className = 'stack-card';
        sc.innerHTML = `${c.image_uri ? `<img src="${esc(c.image_uri)}" loading="lazy">` : `<div style="padding:1rem;background:var(--card)">${esc(c.card_name)}</div>`}
          <div class="stack-card-badge">&times;${c.quantity}${c.owned_quantity < c.quantity ? ' · Need ' + (c.quantity - c.owned_quantity) : ''}</div>`;
        sc.onclick = () => {
          if (confirm(`Remove 1× ${c.card_name} from deck?`)) adjustDeckCard(c, -1);
        };
        sl.appendChild(sc);
      }
      stacks.appendChild(col);
    }
    host.appendChild(stacks);
  } else {
    const cols = document.createElement('div');
    cols.className = 'deck-columns';
    for (const [grpName, list] of groups.entries()) {
      const box = document.createElement('div');
      box.className = 'deck-group';
      const total = list.reduce((a, c) => a + c.quantity, 0);
      box.innerHTML = `<div class="deck-group-hdr"><span>${esc(grpName)}</span><span>${total}</span></div>`;
      for (const c of list) {
        const miss = Math.max(0, c.quantity - c.owned_quantity);
        const row = document.createElement('div');
        row.className = 'deck-row';
        row.innerHTML = `
          <div class="qty-stepper">
            <button class="dc-dec">−</button>
            <span>${c.quantity}</span>
            <button class="dc-inc">+</button>
          </div>
          <div class="deck-row-name" title="${esc(c.card_name)}">${esc(c.card_name)}</div>
          <span style="white-space:nowrap">${renderManaCost(c.mana_cost)}</span>
          <span class="${miss ? 'owned-miss' : 'owned-ok'}">${miss ? `Need ${miss}` : '✓'}</span>
          <span class="muted num" style="font-size:0.78rem">${c.price_usd != null ? fmtMoney(c.price_usd) : ''}</span>`;
        if (c.image_uri) {
          row.onmouseenter = (ev) => showHoverPreview(c.image_uri, ev);
          row.onmouseleave = hideHoverPreview;
        }
        row.querySelector('.dc-dec').onclick = () => adjustDeckCard(c, -1);
        row.querySelector('.dc-inc').onclick = () => adjustDeckCard(c, +1);
        box.appendChild(row);
      }
      cols.appendChild(box);
    }
    host.appendChild(cols);
  }
}

async function adjustDeckCard(c, delta) {
  const next = c.quantity + delta;
  if (next <= 0) {
    await api(`/api/decks/${S.activeDeckId}/cards/${c.id}`, { method: 'DELETE' });
    openDeck(S.activeDeckId);
  } else {
    const res = await api(`/api/decks/${S.activeDeckId}/cards`, {
      method: 'POST',
      body: JSON.stringify({ card_name: c.card_name, card_id: c.card_id, quantity: next, board: c.board }),
    });
    S.activeDeckDetail = res.detail;
    renderDeckBuilder();
  }
}

$('db-save-meta').onclick = async () => {
  await api('/api/decks/' + S.activeDeckId, {
    method: 'PATCH',
    body: JSON.stringify({ name: $('db-name').value.trim(), format: $('db-format').value }),
  });
  toast('Deck updated');
  openDeck(S.activeDeckId);
};

$('db-add-card').onclick = () => openQuickAddModal(async (c) => {
  const board = prompt('Add to board (main, commander, side):', 'main') || 'main';
  const res = await api(`/api/decks/${S.activeDeckId}/cards`, {
    method: 'POST',
    body: JSON.stringify({ card_name: c.name, card_id: c.id, quantity: 1, board }),
  });
  S.activeDeckDetail = res.detail;
  renderDeckBuilder();
  toast(`Added ${c.name} to deck`);
}, 'Add Cards to Deck');

$('db-import').onclick = () => {
  const root = $('modal-root');
  root.innerHTML = `
    <div class="modal-backdrop" id="modal-bg">
      <div class="modal narrow">
        <div class="modal-hdr"><h2>Import Decklist Text</h2><button class="ghost" id="m-close">&times; Close</button></div>
        <textarea id="imp-txt" rows="12" style="width:100%" placeholder="Commander&#10;1 Atraxa, Praetors' Voice&#10;&#10;Deck&#10;1 Sol Ring (CMM) 410&#10;1 Arcane Signet"></textarea>
        <div class="row" style="margin-top:0.75rem"><button class="primary" id="imp-go">Import Cards</button></div>
      </div>
    </div>`;
  const close = () => { root.innerHTML = ''; };
  $('m-close').onclick = close;
  $('modal-bg').onclick = (ev) => { if (ev.target.id === 'modal-bg') close(); };
  $('imp-go').onclick = async () => {
    try {
      const res = await api(`/api/decks/${S.activeDeckId}/import`, { method: 'POST', body: JSON.stringify({ text: $('imp-txt').value }) });
      S.activeDeckDetail = res.detail;
      renderDeckBuilder();
      toast(`Imported ${res.added} cards into deck`);
      close();
    } catch (e) { toast(e.message, true); }
  };
};

$('db-export').onchange = () => {
  const kind = $('db-export').value;
  $('db-export').value = '';
  if (!kind) return;
  location.href = `/api/decks/${S.activeDeckId}/export?kind=${encodeURIComponent(kind)}`;
};

$('db-dup').onclick = async () => {
  const res = await api(`/api/decks/${S.activeDeckId}/duplicate`, { method: 'POST' });
  toast(`Duplicated as "${res.deck.name}"`);
  openDeck(res.deck.id);
};

$('db-del').onclick = async () => {
  if (!confirm('Delete this deck permanently?')) return;
  await api('/api/decks/' + S.activeDeckId, { method: 'DELETE' });
  toast('Deck deleted');
  S.activeDeckId = null;
  loadDecks();
};

document.querySelectorAll('#db-view-switch button').forEach((btn) => {
  btn.classList.toggle('active', btn.dataset.view === S.deckView);
  btn.onclick = () => {
    S.deckView = btn.dataset.view;
    localStorage.setItem('cs_deckview', S.deckView);
    document.querySelectorAll('#db-view-switch button').forEach((b) => b.classList.toggle('active', b === btn));
    renderDeckBuilder();
  };
});

document.querySelectorAll('#db-group-switch button').forEach((btn) => {
  btn.classList.toggle('active', btn.dataset.group === S.deckGroup);
  btn.onclick = () => {
    S.deckGroup = btn.dataset.group;
    localStorage.setItem('cs_deckgroup', S.deckGroup);
    document.querySelectorAll('#db-group-switch button').forEach((b) => b.classList.toggle('active', b === btn));
    renderDeckBuilder();
  };
});

/* ============================================================================
   SCANNER TAB: STATIONS, HARDWARE/DROPPER, STAGING TRAY, REVIEW QUEUE, AUDIO
   ============================================================================ */
const SCAN = {
  tray: [],
  review: [],
  stagedCopies: 0,
  traySearch: '',
  traySort: 'newest',
  trayStation: '',
  prefs: {
    staging_mode: true,
    default_location: '',
    default_condition: 'Near Mint',
    sound_enabled: true,
    high_value_threshold: 5,
    duplicate_guard_secs: 0,
    duplicate_guard_action: 'review',
    capture_retention_days: 30,
  },
  rightPanel: 'tray', // 'tray' | 'review'
  rotation: 0,
  reviewPhotoRot: 0,
  selectedCandidate: null,
};

/* Web Audio API scan chimes (zero external files needed) */
let audioCtx = null;
function playTone(kind) {
  if (!SCAN.prefs.sound_enabled) return;
  try {
    if (!audioCtx) audioCtx = new (window.AudioContext || window.webkitAudioContext)();
    if (audioCtx.state === 'suspended') audioCtx.resume();
    const now = audioCtx.currentTime;
    const beep = (freq, start, dur, type = 'sine', gain = 0.14) => {
      const osc = audioCtx.createOscillator();
      const g = audioCtx.createGain();
      osc.type = type;
      osc.frequency.setValueAtTime(freq, now + start);
      g.gain.setValueAtTime(gain, now + start);
      g.gain.exponentialRampToValueAtTime(0.001, now + start + dur);
      osc.connect(g);
      g.connect(audioCtx.destination);
      osc.start(now + start);
      osc.stop(now + start + dur);
    };
    if (kind === 'high') {
      beep(880, 0, 0.12, 'triangle', 0.18);
      beep(1174.66, 0.11, 0.16, 'triangle', 0.18);
      beep(1567.98, 0.22, 0.24, 'triangle', 0.18);
    } else if (kind === 'ok') {
      beep(660, 0, 0.1, 'sine', 0.14);
      beep(990, 0.09, 0.15, 'sine', 0.14);
    } else {
      beep(240, 0, 0.18, 'sawtooth', 0.1);
      beep(185, 0.16, 0.22, 'sawtooth', 0.1);
    }
  } catch { /* audio blocked */ }
}

function stopStream() { $('video-box').innerHTML = '<span class="muted">Stream paused</span>'; }

function startStream(id) {
  if (!id) { $('video-box').innerHTML = '<span class="muted">Select a connected station or click <b>Upload Photo</b> to test OCR</span>'; return; }
  const st = S.stations.find((s) => s.id === id);
  if (!st || !st.connected) {
    $('video-box').innerHTML = '<span class="muted">Station is offline — waiting for connection (or click <b>Upload Photo</b>)</span>';
    return;
  }
  $('video-box').innerHTML = `<img src="/api/stations/${encodeURIComponent(id)}/video_feed?t=${Date.now()}" alt="Live camera preview">`;
}

async function loadStations() {
  try {
    const res = await api('/api/stations');
    S.stations = res.stations || [];
    const sel = $('station-select');
    sel.innerHTML = S.stations.map((s) => {
      const online = !!s.connected;
      const tag = s.owner_user_id ? 'Personal' : (s.active_user_id ? `Shared · ${s.active_display_name || 'Claimed'}` : 'Shared · Available');
      return `<option value="${esc(s.id)}">${esc(s.name)} (${tag}) ${online ? '●' : '○'}</option>`;
    }).join('') || '<option value="">No stations paired</option>';
    if (S.stations.length) {
      if (!S.activeStationId || !S.stations.find((s) => s.id === S.activeStationId)) S.activeStationId = S.stations[0].id;
      sel.value = S.activeStationId;
      updateStationControls();
      if (S.activeTab === 'scanner') startStream(S.activeStationId);
    } else {
      $('st-status-pill').textContent = 'No station';
      $('st-status-pill').className = 'pill muted';
    }
  } catch (e) { toast(e.message, true); }
}

function updateStationControls() {
  const st = S.stations.find((s) => s.id === S.activeStationId);
  const pill = $('st-status-pill');
  if (!st) {
    pill.textContent = 'No station'; pill.className = 'pill muted';
    $('btn-claim').hidden = true; $('btn-release').hidden = true;
    return;
  }
  const online = !!st.connected;
  pill.textContent = online ? 'Online' : 'Offline';
  pill.className = online ? 'pill' : 'pill muted';
  const shared = !st.owner_user_id;
  $('btn-claim').hidden = !(shared && st.active_user_id !== S.user?.id);
  $('btn-release').hidden = !(shared && st.active_user_id === S.user?.id);

  // Sync hardware state from live snapshot if present
  const liveState = st.live_state || {};
  if (typeof liveState.rotation === 'number') SCAN.rotation = liveState.rotation;
  if (typeof liveState.auto_capture_enabled === 'boolean') {
    S.autoCapture = liveState.auto_capture_enabled;
    $('btn-autocap').textContent = `Auto-Capture: ${S.autoCapture ? 'On' : 'Off'}`;
    $('btn-autocap').classList.toggle('primary', S.autoCapture);
  }
  const drop = liveState.dropper || st.settings?.dropper || {};
  $('chk-dropper-en').checked = !!drop.enabled;
  const parts = [];
  if (drop.feeder?.name || drop.feeder?.ip) parts.push(`Feeder: ${drop.feeder.name || drop.feeder.ip}`);
  if (typeof drop.pulses === 'number') parts.push(`Drops: ${drop.pulses}`);
  if (drop.error) parts.push(`Error: ${drop.error}`);
  $('dropper-status').textContent = parts.join(' · ');
}

$('station-select').onchange = () => { S.activeStationId = $('station-select').value; updateStationControls(); startStream(S.activeStationId); };
$('btn-claim').onclick = async () => { await api(`/api/stations/${encodeURIComponent(S.activeStationId)}/claim`, { method: 'POST', body: JSON.stringify({}) }); toast('Station claimed'); loadStations(); };
$('btn-release').onclick = async () => { await api(`/api/stations/${encodeURIComponent(S.activeStationId)}/release`, { method: 'POST' }); toast('Station released'); loadStations(); };

async function sendStationCmd(method, args = [], kwargs = {}) {
  if (!S.activeStationId) { toast('No station selected', true); return null; }
  try {
    const res = await api(`/api/stations/${encodeURIComponent(S.activeStationId)}/command`, {
      method: 'POST',
      body: JSON.stringify({ method, args, kwargs }),
    });
    if (res.reply && res.reply.ok === false) {
      toast(res.reply.error || `Command ${method} failed`, true);
    }
    return res.reply;
  } catch (e) { toast(e.message, true); return null; }
}

async function sendStationSet(updates) {
  if (!S.activeStationId) { toast('No station selected', true); return false; }
  try {
    await api(`/api/stations/${encodeURIComponent(S.activeStationId)}/set`, {
      method: 'POST',
      body: JSON.stringify(updates),
    });
    return true;
  } catch (e) { toast(e.message, true); return false; }
}

$('btn-capture').onclick = () => sendStationCmd('capture');
$('btn-autocap').onclick = async () => {
  if (!S.activeStationId) { toast('No station selected', true); return; }
  S.autoCapture = !S.autoCapture;
  try {
    await api(`/api/stations/${encodeURIComponent(S.activeStationId)}/auto-capture`, {
      method: 'POST',
      body: JSON.stringify({ enabled: S.autoCapture }),
    });
    $('btn-autocap').textContent = `Auto-Capture: ${S.autoCapture ? 'On' : 'Off'}`;
    $('btn-autocap').classList.toggle('primary', S.autoCapture);
  } catch (e) { S.autoCapture = !S.autoCapture; toast(e.message, true); }
};
$('btn-rotate').onclick = async () => {
  SCAN.rotation = (SCAN.rotation + 90) % 360;
  const r = await sendStationCmd('set_rotation', [SCAN.rotation]);
  if (r?.ok) toast(`Rotation: ${SCAN.rotation}°`);
};
$('btn-focus-lock').onclick = async () => {
  S.focusLocked = !S.focusLocked;
  $('btn-focus-lock').textContent = S.focusLocked ? 'Unlock Focus' : 'Lock Focus';
  $('btn-focus-lock').classList.toggle('primary', S.focusLocked);
  await sendStationCmd('set_continuous_autofocus', [!S.focusLocked]);
};
$('btn-focus-reset').onclick = async () => {
  S.focusLocked = false;
  $('btn-focus-lock').textContent = 'Lock Focus';
  $('btn-focus-lock').classList.remove('primary');
  await sendStationCmd('reset_focus');
  toast('Autofocus reset');
};
$('btn-lock-area').onclick = async () => {
  const r = await sendStationCmd('detected_area');
  if (r?.ok && Array.isArray(r.result)) {
    await sendStationCmd('set_fixed_area', [], { enabled: true, area: r.result });
    toast('Detection area locked to current card');
  } else {
    toast('No card currently detected to lock onto', true);
  }
};
$('btn-unlock-area').onclick = async () => {
  await sendStationCmd('set_fixed_area', [], { enabled: false });
  toast('Detection area unlocked');
};
$('btn-set-refocus').onclick = async () => {
  const n = Math.max(0, Number($('inp-refocus-n').value) || 0);
  await sendStationCmd('set_refocus_every', [n]);
  toast(n ? `Will refocus every ${n} cards` : 'Periodic refocus disabled');
};
$('chk-dropper-en').onchange = async () => {
  const st = S.stations.find((s) => s.id === S.activeStationId);
  const cur = (st?.settings?.dropper && typeof st.settings.dropper === 'object') ? { ...st.settings.dropper } : {};
  cur.enabled = $('chk-dropper-en').checked;
  if (await sendStationSet({ dropper: cur })) {
    toast(`Card dropper ${cur.enabled ? 'enabled' : 'disabled'}`);
    loadStations();
  }
};
$('btn-drop-test').onclick = async () => {
  const r = await sendStationCmd('drop_card');
  if (r?.ok) toast(`Dropped card (pulse #${r.result})`);
};
$('btn-find-feeders').onclick = async () => {
  $('feeders-list').innerHTML = '<div class="muted">Searching LAN for feeders...</div>';
  const r = await sendStationCmd('find_feeders');
  const list = Array.isArray(r?.result) ? r.result : [];
  if (!list.length) { $('feeders-list').innerHTML = '<div class="muted">No network card feeders found on LAN.</div>'; return; }
  $('feeders-list').innerHTML = list.map((f) => `
    <div class="row-between" style="padding:0.35rem 0;border-bottom:1px solid var(--border)">
      <span><strong>${esc(f.name || f.ip)}</strong> <span class="muted mono">${esc(f.ip)}</span> ${f.paired ? '<span class="pill">Paired</span>' : ''}</span>
      <button class="sm primary" data-pair-ip="${esc(f.ip)}" data-pair-name="${esc(f.name || f.ip)}" data-pair-mac="${esc(f.mac || '')}">Pair &amp; Use</button>
    </div>`).join('');
  $('feeders-list').querySelectorAll('[data-pair-ip]').forEach((btn) => {
    btn.onclick = async () => {
      const ip = btn.dataset.pairIp;
      const key = Math.random().toString(36).slice(2) + Math.random().toString(36).slice(2);
      const pr = await sendStationCmd('pair_feeder', [ip, key]);
      if (pr?.ok) {
        await sendStationSet({
          dropper: {
            enabled: true,
            feeder: { ip, name: btn.dataset.pairName, mac: btn.dataset.pairMac || null },
            pair_key: key,
          },
        });
        toast(`Paired feeder ${btn.dataset.pairName}`);
        loadStations();
      }
    };
  });
};

/* ---- Scan State, Preferences, Staging Tray & Review Queue ---- */
function updateQueuePill(n) {
  const pill = $('scan-queue-pill');
  if (!pill) return;
  const cnt = Number(n) || 0;
  pill.textContent = `Queue: ${cnt}`;
  pill.className = cnt > 0 ? 'pill warn' : 'pill muted';
}

function renderLastReadTelemetry(rec) {
  const el = $('scan-last-read');
  if (!el) return;
  if (!rec) { el.textContent = 'Last read: —'; return; }
  if (rec.kind === 'card_back') {
    el.innerHTML = `Last: <span class="t-strong">Card Back Stop</span> (${Math.round((rec.similarity || 0) * 100)}%) · ${rec.elapsed_ms ?? 0}ms`;
  } else if (rec.kind === 'matched') {
    const sim = typeof rec.similarity === 'number' ? ` · ${Math.round(rec.similarity * 100)}%` : '';
    const fin = rec.finish ? ` · ${esc(rec.finish)}` : '';
    el.innerHTML = `Last: <span class="t-strong">${esc(rec.reader || 'ocr')}</span>${sim}${fin} · ${rec.elapsed_ms ?? 0}ms`;
  } else {
    el.innerHTML = `Last: <span class="t-strong">Review</span> (${esc(rec.reason || 'unmatched')}) · ${rec.elapsed_ms ?? 0}ms`;
  }
}

async function loadScanTelemetry() {
  try {
    const res = await api('/api/scan/telemetry');
    updateQueuePill(res.pending_captures);
    const t = res.telemetry || {};
    const h = res.health || {};
    renderLastReadTelemetry(t.last_read);
    const perf = $('scan-perf-stats');
    if (perf) {
      if (t.total_reads > 0) {
        const autoPct = Math.round(((t.matched_count || 0) / t.total_reads) * 100);
        perf.textContent = `${autoPct}% auto (${t.total_reads} reads) · p50 ${t.median_ms}ms · p95 ${t.p95_ms}ms`;
      } else {
        const idxCnt = (h.image_index_count || 0).toLocaleString();
        perf.textContent = `Index: ${idxCnt} printings · ${h.foil_net_available ? 'FoilNet on' : 'OCR only'}`;
      }
    }
  } catch { /* ignore */ }
}

async function refreshScannedNotice() {
  try {
    const res = await api('/api/scan/state');
    SCAN.tray = res.tray || [];
    SCAN.review = res.review || [];
    SCAN.stagedCopies = Number(res.staged_copies || 0);
    if (res.prefs) SCAN.prefs = res.prefs;
    updateScannedNoticeBar();
  } catch { /* ignore */ }
}

function updateScannedNoticeBar() {
  const bar = $('scanned-notice');
  if (!bar) return;
  const staged = SCAN.tray.filter((i) => !i.committed_inventory_id);
  const copies = staged.reduce((a, i) => a + (i.quantity || 1), 0);
  const show = copies > 0 && S.area === 'paper';
  bar.hidden = !show;
  if (show) {
    const val = staged.reduce((a, i) => a + (i.price_usd || 0) * (i.quantity || 1), 0);
    $('scanned-notice-text').textContent =
      `${copies} scanned card${copies === 1 ? '' : 's'} (${staged.length} unique · ${fmtMoney(val)}) waiting to be checked and moved to Collection.`;
  }
}

async function loadScanState() {
  try {
    const res = await api('/api/scan/state');
    SCAN.tray = res.tray || [];
    SCAN.review = res.review || [];
    SCAN.stagedCopies = Number(res.staged_copies || 0);
    if (res.prefs) SCAN.prefs = res.prefs;
    updateQueuePill(res.pending_captures);
    syncScanPrefsUi();
    renderScanRightPanel();
    updateScannedNoticeBar();
    loadScanTelemetry();
  } catch (e) { toast(e.message, true); }
}

function syncScanPrefsUi() {
  const p = SCAN.prefs;
  document.querySelectorAll('#scan-mode-switch button').forEach((b) => {
    b.classList.toggle('active', String(p.staging_mode) === b.dataset.staging);
  });
  $('pref-loc').value = p.default_location || '';
  $('pref-cond').value = p.default_condition || 'Near Mint';
  $('pref-hv').value = p.high_value_threshold ?? 5;
  if ($('pref-dup-secs')) $('pref-dup-secs').value = p.duplicate_guard_secs ?? 0;
  if ($('pref-dup-action')) $('pref-dup-action').value = p.duplicate_guard_action || 'review';
  if ($('pref-ret-days')) $('pref-ret-days').value = p.capture_retention_days ?? 30;
  $('btn-scan-sound').textContent = `Sound: ${p.sound_enabled ? 'On' : 'Off'}`;
}

document.querySelectorAll('#scan-mode-switch button').forEach((btn) => {
  btn.onclick = async () => {
    SCAN.prefs.staging_mode = (btn.dataset.staging === 'true');
    syncScanPrefsUi();
    await api('/api/scan/prefs', { method: 'PATCH', body: JSON.stringify(SCAN.prefs) });
    toast(SCAN.prefs.staging_mode ? 'Scans will stage in tray until moved' : 'Scans will add directly to collection');
  };
});

$('btn-save-prefs').onclick = async () => {
  SCAN.prefs.default_location = $('pref-loc').value.trim();
  SCAN.prefs.default_condition = $('pref-cond').value;
  SCAN.prefs.high_value_threshold = Number($('pref-hv').value) || 0;
  if ($('pref-dup-secs')) SCAN.prefs.duplicate_guard_secs = Math.max(0, Number($('pref-dup-secs').value) || 0);
  if ($('pref-dup-action')) SCAN.prefs.duplicate_guard_action = $('pref-dup-action').value || 'review';
  if ($('pref-ret-days')) SCAN.prefs.capture_retention_days = Math.max(0, Number($('pref-ret-days').value) || 0);
  await api('/api/scan/prefs', { method: 'PATCH', body: JSON.stringify(SCAN.prefs) });
  toast('Scan preferences saved');
};

$('btn-scan-sound').onclick = async () => {
  SCAN.prefs.sound_enabled = !SCAN.prefs.sound_enabled;
  syncScanPrefsUi();
  await api('/api/scan/prefs', { method: 'PATCH', body: JSON.stringify(SCAN.prefs) });
  if (SCAN.prefs.sound_enabled) playTone('ok');
};

$('btn-scan-upload').onclick = () => $('scan-upload-input').click();
$('scan-upload-input').onchange = async (ev) => {
  const file = ev.target.files[0];
  ev.target.value = '';
  if (!file) return;
  const fd = new FormData();
  fd.append('image', file, file.name);
  try {
    toast('Scanning uploaded photo...');
    const res = await api('/api/scan/upload', { method: 'POST', body: fd });
    if (res.status === 'review') toast('No exact match — added to Review Queue', true);
    else toast(`Matched ${res.tray_item?.card_name || res.added?.card_name || 'card'} (${res.status})`);
    loadScanState();
    S.colLoaded = false;
  } catch (e) { toast(e.message, true); }
};

async function undoLastScan() {
  try {
    const res = await api('/api/scan/tray/undo', { method: 'POST' });
    if (res.undone) {
      toast(`Undid ${res.undone.card_name}`);
      S.colLoaded = false;
      loadScanState();
    } else {
      toast('Nothing to undo');
    }
  } catch (e) { toast(e.message, true); }
}
$('btn-scan-undo').onclick = undoLastScan;
document.addEventListener('keydown', (ev) => {
  if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === 'z' && S.activeTab === 'scanner' && !['INPUT', 'TEXTAREA'].includes(document.activeElement?.tagName)) {
    ev.preventDefault();
    undoLastScan();
  }
});

document.querySelectorAll('#scan-right-tabs button').forEach((btn) => {
  btn.onclick = () => {
    SCAN.rightPanel = btn.dataset.panel;
    document.querySelectorAll('#scan-right-tabs button').forEach((b) => b.classList.toggle('active', b === btn));
    $('panel-scan-tray').hidden = SCAN.rightPanel !== 'tray';
    $('panel-scan-review').hidden = SCAN.rightPanel !== 'review';
    renderScanRightPanel();
  };
});

function filteredSortedTray(items) {
  const q = (SCAN.traySearch || '').trim().toLowerCase();
  const st = SCAN.trayStation || '';
  let list = items.filter((it) => {
    if (st && (it.station_id || '') !== st) return false;
    if (!q) return true;
    return `${it.card_name} ${it.set_code} ${it.set_name} ${it.rarity} ${it.finish} ${it.card_number}`
      .toLowerCase()
      .includes(q);
  });
  const s = SCAN.traySort || 'newest';
  list = [...list];
  if (s === 'oldest') list.sort((a, b) => a.id - b.id);
  else if (s === 'name') list.sort((a, b) => a.card_name.localeCompare(b.card_name));
  else if (s === 'price_desc') list.sort((a, b) => (b.price_usd || 0) - (a.price_usd || 0));
  else if (s === 'price_asc') list.sort((a, b) => (a.price_usd || 0) - (b.price_usd || 0));
  else if (s === 'qty_desc') list.sort((a, b) => (b.quantity || 1) - (a.quantity || 1));
  else if (s === 'set') list.sort((a, b) => `${a.set_code}-${a.card_number}`.localeCompare(`${b.set_code}-${b.card_number}`));
  else list.sort((a, b) => b.id - a.id);
  return list;
}

function buildTrayRowElement(it, onChanged) {
  const row = document.createElement('div');
  row.className = 'scan-card-row';
  const capImg = it.capture_file ? `<img class="cap-thumb" src="/api/collection/captures/${encodeURIComponent(it.capture_file)}" title="Camera capture" loading="lazy">` : '';
  const artImg = it.image_uri ? `<img src="${esc(it.image_uri)}" loading="lazy">` : '';
  const isStaged = !it.committed_inventory_id;
  const badge = isStaged
    ? '<span class="pill warn">Staged</span>'
    : '<span class="pill">In Collection</span>';
  const unitPrice = it.price_usd != null ? fmtMoney(it.price_usd) : '—';
  const totalPrice = it.price_usd != null && (it.quantity || 1) > 1 ? ` (${fmtMoney(it.price_usd * it.quantity)})` : '';
  const editHtml = isStaged ? `
    <div class="tray-inline-edit">
      <div class="qty-stepper">
        <button type="button" data-qdec="${it.id}" title="Decrease quantity">−</button>
        <span>${it.quantity || 1}</span>
        <button type="button" data-qinc="${it.id}" title="Increase quantity">+</button>
      </div>
      <select data-fin="${it.id}" title="Finish">
        <option value="regular" ${it.finish === 'regular' ? 'selected' : ''}>Regular</option>
        <option value="foil" ${it.finish === 'foil' ? 'selected' : ''}>Foil</option>
        <option value="etched" ${it.finish === 'etched' ? 'selected' : ''}>Etched</option>
      </select>
      <select data-cond="${it.id}" title="Condition">
        <option ${it.condition === 'Near Mint' ? 'selected' : ''}>Near Mint</option>
        <option ${it.condition === 'Lightly Played' ? 'selected' : ''}>Lightly Played</option>
        <option ${it.condition === 'Moderately Played' ? 'selected' : ''}>Moderately Played</option>
        <option ${it.condition === 'Heavily Played' ? 'selected' : ''}>Heavily Played</option>
      </select>
    </div>` : '';
  row.innerHTML = `
    ${capImg}${artImg}
    <div style="flex:1;min-width:0">
      <div style="font-weight:700;color:var(--text-strong)">${esc(it.card_name)} ${badge}</div>
      <div class="muted">${esc((it.set_code || '').toUpperCase())} #${esc(it.card_number)} · <strong style="color:var(--accent-ink)">${unitPrice}${totalPrice}</strong> · ${esc(it.match_source)}${it.station_id ? ` · ${esc(it.station_id)}` : ''}</div>
      ${editHtml}
    </div>
    <div class="row" style="gap:0.25rem">
      <button class="sm" data-torev="${it.id}" title="Wrong card? Send to Review Queue">Review</button>
      <button class="sm danger" data-undo="${it.id}" title="Remove / Delete">&times;</button>
    </div>`;
  if (it.image_uri) {
    row.onmouseenter = (e) => showHoverPreview(it.image_uri, e);
    row.onmouseleave = hideHoverPreview;
  }
  const patchTray = async (body) => {
    try {
      const res = await api(`/api/scan/tray/${it.id}`, { method: 'PATCH', body: JSON.stringify(body) });
      const idx = SCAN.tray.findIndex((x) => x.id === it.id);
      if (idx >= 0 && res.item) SCAN.tray[idx] = res.item;
      onChanged();
    } catch (e) { toast(e.message, true); }
  };
  const qDec = row.querySelector('[data-qdec]');
  const qInc = row.querySelector('[data-qinc]');
  if (qDec) qDec.onclick = async () => {
    if ((it.quantity || 1) <= 1) {
      await api(`/api/scan/tray/${it.id}`, { method: 'DELETE' });
      toast(`Removed ${it.card_name}`);
      await loadScanState();
      onChanged();
    } else {
      await patchTray({ quantity: (it.quantity || 1) - 1 });
    }
  };
  if (qInc) qInc.onclick = () => patchTray({ quantity: (it.quantity || 1) + 1 });
  const finSel = row.querySelector('[data-fin]');
  if (finSel) finSel.onchange = () => patchTray({ finish: finSel.value });
  const condSel = row.querySelector('[data-cond]');
  if (condSel) condSel.onchange = () => patchTray({ condition: condSel.value });

  row.querySelector('[data-torev]').onclick = async () => {
    await api(`/api/scan/tray/${it.id}/to-review`, { method: 'POST' });
    toast(`Sent ${it.card_name} to Review Queue`);
    S.colLoaded = false;
    await loadScanState();
    onChanged();
  };
  row.querySelector('[data-undo]').onclick = async () => {
    await api(`/api/scan/tray/${it.id}`, { method: 'DELETE' });
    toast(`Removed ${it.card_name}`);
    S.colLoaded = false;
    await loadScanState();
    onChanged();
  };
  return row;
}

function renderScanRightPanel() {
  hideHoverPreview();
  const trayCnt = SCAN.tray.reduce((a, i) => a + (i.quantity || 1), 0);
  const revCnt = SCAN.review.length;
  $('tray-badge').textContent = String(trayCnt);
  const rb = $('review-badge');
  rb.textContent = String(revCnt);
  rb.classList.toggle('warn', revCnt > 0);

  const trayVal = SCAN.tray.reduce((a, i) => a + (i.price_usd || 0) * (i.quantity || 1), 0);
  $('tray-val-summary').textContent = trayCnt ? `${trayCnt} cards · ${fmtMoney(trayVal)}` : '';

  // Station filter dropdown (shown when scans came from 2+ stations)
  const stIds = [...new Set(SCAN.tray.map((i) => i.station_id).filter(Boolean))];
  const stSel = $('tray-station-filter');
  if (stSel) {
    stSel.hidden = stIds.length < 2;
    if (stIds.length >= 2) {
      stSel.innerHTML = '<option value="">All cameras</option>' + stIds.map((s) => `<option value="${esc(s)}" ${SCAN.trayStation === s ? 'selected' : ''}>${esc(s)}</option>`).join('');
    } else {
      SCAN.trayStation = '';
    }
  }

  const hasUncommitted = SCAN.tray.some((i) => !i.committed_inventory_id);
  $('tray-commit-bar').hidden = SCAN.tray.length === 0;
  $('btn-tray-commit').hidden = !hasUncommitted;

  const feed = $('scan-feed');
  const shown = filteredSortedTray(SCAN.tray);
  if (!SCAN.tray.length) {
    feed.innerHTML = '<div class="muted">Waiting for live captures... Scanned cards land here so you can check them before moving to Collection.</div>';
  } else if (!shown.length) {
    feed.innerHTML = '<div class="muted">No scanned cards match that filter.</div>';
  } else {
    feed.innerHTML = '';
    for (const it of shown) {
      feed.appendChild(buildTrayRowElement(it, () => {
        renderScanRightPanel();
        updateScannedNoticeBar();
      }));
    }
  }

  updateScannedNoticeBar();

  // Review Queue panel
  if (SCAN.rightPanel === 'review') renderReviewWorkspace();
}

if ($('tray-search')) {
  $('tray-search').oninput = () => { SCAN.traySearch = $('tray-search').value; renderScanRightPanel(); };
}
if ($('tray-sort')) {
  $('tray-sort').onchange = () => { SCAN.traySort = $('tray-sort').value; renderScanRightPanel(); };
}
if ($('tray-station-filter')) {
  $('tray-station-filter').onchange = () => { SCAN.trayStation = $('tray-station-filter').value; renderScanRightPanel(); };
}

async function openAddToCollectionModal(stationId = '') {
  hideHoverPreview();
  try {
    const info = await api('/api/scan/tray/to-collection' + (stationId ? `?station_id=${encodeURIComponent(stationId)}` : ''));
    if (!info.cards) {
      toast('No staged scanned cards waiting to move to Collection');
      return;
    }
    const decksSet = new Set((info.decks || []).map((d) => d.toLowerCase()));
    const regularLocs = (info.locations || []).filter((l) => !decksSet.has(l.toLowerCase()));
    const deckLocs = info.decks || [];
    const defaultLoc = SCAN.prefs.default_location || '';

    const optHtml = [
      '<option value="">— No location (or type a new one below) —</option>',
      ...regularLocs.map((l) => `<option value="${esc(l)}" ${l === defaultLoc ? 'selected' : ''}>${esc(l)}</option>`),
      ...(deckLocs.length ? ['<option disabled>──────── Decks ────────</option>', ...deckLocs.map((d) => `<option value="${esc(d)}" ${d === defaultLoc ? 'selected' : ''}>${esc(d)}</option>`)] : []),
    ].join('');

    const root = $('modal-root');
    root.innerHTML = `
      <div class="modal-backdrop" id="modal-bg">
        <div class="modal narrow">
          <div class="modal-hdr">
            <h2>Add Scanned Cards to Collection</h2>
            <button class="ghost" id="m-close">&times; Close</button>
          </div>
          <p class="muted" style="margin-top:0">
            Move <strong>${info.cards} scanned card${info.cards === 1 ? '' : 's'}</strong> (${info.entries} unique)
            ${stationId ? `from <strong>${esc(stationId)}</strong> ` : ''}into your Collection.
            Matching cards already in that location have their quantities merged.
          </p>
          <div class="field" style="margin-bottom:0.75rem">
            <label>Choose Existing Location or Deck</label>
            <select id="atc-loc-pick">${optHtml}</select>
          </div>
          <div class="field" style="margin-bottom:0.75rem">
            <label>Assigned Location (Binder / Box / Deck)</label>
            <input id="atc-loc-input" value="${esc(defaultLoc)}" placeholder="e.g. Trade Binder, Box 3, or leave blank">
          </div>
          <div class="field" style="margin-bottom:1rem">
            <label>Condition</label>
            <select id="atc-cond">
              <option value="">Keep each card's checked condition</option>
              <option value="Near Mint">Override all: Near Mint</option>
              <option value="Lightly Played">Override all: Lightly Played</option>
              <option value="Moderately Played">Override all: Moderately Played</option>
              <option value="Heavily Played">Override all: Heavily Played</option>
            </select>
          </div>
          <div class="row" style="justify-content:flex-end">
            <button class="ghost" id="atc-cancel">Cancel</button>
            <button class="primary" id="atc-confirm">Move ${info.cards} Card${info.cards === 1 ? '' : 's'} to Collection</button>
          </div>
        </div>
      </div>`;
    const close = () => { root.innerHTML = ''; };
    $('m-close').onclick = close;
    $('atc-cancel').onclick = close;
    $('modal-bg').onclick = (ev) => { if (ev.target.id === 'modal-bg') close(); };
    $('atc-loc-pick').onchange = () => {
      const v = $('atc-loc-pick').value;
      if (v) $('atc-loc-input').value = v;
    };
    $('atc-confirm').onclick = async () => {
      const loc = $('atc-loc-input').value.trim();
      const cond = $('atc-cond').value;
      try {
        const res = await api('/api/scan/tray/commit', {
          method: 'POST',
          body: JSON.stringify({
            location: loc || null,
            condition: cond || null,
            station_id: stationId || null,
          }),
        });
        close();
        const where = loc ? ` → ${loc}` : '';
        toast(`Moved ${res.moved_copies || res.committed} card(s) to Collection${where}`);
        S.colLoaded = false;
        await loadScanState();
        if (S.activeTab === 'collection') loadCollection();
      } catch (e) { toast(e.message, true); }
    };
  } catch (e) { toast(e.message, true); }
}

async function openScannedInventoryModal() {
  hideHoverPreview();
  await loadScanState();
  const root = $('modal-root');
  const renderModalBody = () => {
    const shown = filteredSortedTray(SCAN.tray);
    const totalCopies = shown.reduce((a, i) => a + (i.quantity || 1), 0);
    const totalVal = shown.reduce((a, i) => a + (i.price_usd || 0) * (i.quantity || 1), 0);
    const statsEl = $('sim-stats');
    if (statsEl) statsEl.textContent = `${shown.length} entries · ${totalCopies} copies · ${fmtMoney(totalVal)}`;
    const listEl = $('sim-list');
    if (!listEl) return;
    if (!shown.length) {
      listEl.innerHTML = '<div class="empty-state">Scanned Inventory is empty!</div>';
      return;
    }
    listEl.innerHTML = '';
    for (const it of shown) {
      listEl.appendChild(buildTrayRowElement(it, () => {
        renderScanRightPanel();
        renderModalBody();
      }));
    }
  };
  root.innerHTML = `
    <div class="modal-backdrop" id="modal-bg">
      <div class="modal">
        <div class="modal-hdr">
          <div>
            <h2>Scanned Inventory</h2>
            <div class="muted" style="font-size:0.82rem">Not in your Collection yet — check cards, fix qty/finish/condition, then Add to Collection.</div>
          </div>
          <button class="ghost" id="m-close">&times; Close</button>
        </div>
        <div class="row" style="margin-bottom:0.55rem">
          <input type="search" id="sim-search" value="${esc(SCAN.traySearch)}" placeholder="Filter by name, set, rarity..." style="flex:1">
          <select id="sim-sort">
            <option value="newest" ${SCAN.traySort === 'newest' ? 'selected' : ''}>Newest first</option>
            <option value="oldest" ${SCAN.traySort === 'oldest' ? 'selected' : ''}>Oldest first</option>
            <option value="name" ${SCAN.traySort === 'name' ? 'selected' : ''}>Name A–Z</option>
            <option value="price_desc" ${SCAN.traySort === 'price_desc' ? 'selected' : ''}>Price: high to low</option>
            <option value="price_asc" ${SCAN.traySort === 'price_asc' ? 'selected' : ''}>Price: low to high</option>
            <option value="qty_desc" ${SCAN.traySort === 'qty_desc' ? 'selected' : ''}>Quantity: high to low</option>
            <option value="set" ${SCAN.traySort === 'set' ? 'selected' : ''}>Set &amp; number</option>
          </select>
          <button class="sm primary" id="sim-add">Add to Collection</button>
          <button class="sm danger" id="sim-clear">Clear All</button>
        </div>
        <div class="muted" id="sim-stats" style="font-size:0.82rem;margin-bottom:0.35rem"></div>
        <div class="tray-modal-list" id="sim-list"></div>
      </div>
    </div>`;
  const close = () => { hideHoverPreview(); root.innerHTML = ''; };
  $('m-close').onclick = close;
  $('modal-bg').onclick = (ev) => { if (ev.target.id === 'modal-bg') close(); };
  $('sim-search').oninput = () => { SCAN.traySearch = $('sim-search').value; if ($('tray-search')) $('tray-search').value = SCAN.traySearch; renderModalBody(); };
  $('sim-sort').onchange = () => { SCAN.traySort = $('sim-sort').value; if ($('tray-sort')) $('tray-sort').value = SCAN.traySort; renderModalBody(); };
  $('sim-add').onclick = () => openAddToCollectionModal(SCAN.trayStation);
  $('sim-clear').onclick = async () => {
    if (!confirm('Delete all staged cards in Scanned Inventory?')) return;
    await api('/api/scan/tray/clear', { method: 'POST', body: JSON.stringify({ station_id: SCAN.trayStation || null }) });
    toast('Scanned Inventory cleared');
    await loadScanState();
    renderModalBody();
  };
  renderModalBody();
}

$('btn-tray-commit').onclick = () => openAddToCollectionModal(SCAN.trayStation);
if ($('btn-tray-modal')) $('btn-tray-modal').onclick = openScannedInventoryModal;
if ($('btn-notice-check')) $('btn-notice-check').onclick = openScannedInventoryModal;
if ($('btn-notice-add')) $('btn-notice-add').onclick = () => openAddToCollectionModal('');
$('btn-tray-clear').onclick = async () => {
  const msg = SCAN.trayStation
    ? `Clear scanned cards from ${SCAN.trayStation}?`
    : 'Clear the Scanned Inventory list? (Cards already moved to Collection stay in Collection.)';
  if (!confirm(msg)) return;
  await api('/api/scan/tray/clear', { method: 'POST', body: JSON.stringify({ station_id: SCAN.trayStation || null }) });
  loadScanState();
};

function renderReviewWorkspace() {
  const ws = $('review-workspace');
  if (!SCAN.review.length) {
    ws.innerHTML = '<div class="empty-state">Review queue is empty — all scans matched!</div>';
    return;
  }
  const cur = SCAN.review[0];
  SCAN.reviewPhotoRot = 0;
  SCAN.selectedCandidate = null;
  const initialQuery = cur.ocr_name || '';

  ws.innerHTML = `
    <div class="review-workspace">
      <div class="row-between">
        <span class="pill warn">1 of ${SCAN.review.length} pending</span>
        <span class="muted">${esc(cur.reason)}${cur.ocr_set ? ` · OCR: ${esc(cur.ocr_set)} #${esc(cur.ocr_number)}` : ''}</span>
      </div>
      <div class="review-photo-box">
        <img id="rev-photo" src="/api/collection/captures/${encodeURIComponent(cur.capture_file)}" alt="Captured card">
        <div class="row">
          <button class="sm" id="rev-rot">Rotate Photo 90&deg;</button>
          <button class="sm danger" id="rev-discard">Discard &amp; Next</button>
        </div>
      </div>
      <div class="row">
        <input id="rev-q" value="${esc(initialQuery)}" placeholder="Search Scryfall card name..." style="flex:1">
        <input id="rev-set" value="${esc(cur.ocr_set || '')}" placeholder="Set" style="width:76px">
        <button class="sm primary" id="rev-search-go">Search</button>
      </div>
      <div class="review-candidates" id="rev-cands"><div class="muted">Searching Scryfall...</div></div>
      <div class="row">
        <select id="rev-finish">
          <option value="regular" ${cur.ocr_foil !== 'foil' ? 'selected' : ''}>Regular</option>
          <option value="foil" ${cur.ocr_foil === 'foil' ? 'selected' : ''}>Foil</option>
          <option value="etched">Etched</option>
        </select>
        <select id="rev-cond"><option>Near Mint</option><option>Lightly Played</option><option>Moderately Played</option><option>Heavily Played</option></select>
        <input id="rev-loc" value="${esc(SCAN.prefs.default_location || '')}" placeholder="Location" style="width:130px">
        <button class="primary" id="rev-approve" disabled>Approve &amp; Next</button>
      </div>
    </div>`;

  $('rev-rot').onclick = () => {
    SCAN.reviewPhotoRot = (SCAN.reviewPhotoRot + 90) % 360;
    $('rev-photo').style.transform = `rotate(${SCAN.reviewPhotoRot}deg)`;
  };
  $('rev-discard').onclick = async () => {
    await api('/api/review/' + cur.id, { method: 'DELETE' });
    toast('Discarded capture');
    loadScanState();
  };

  const renderCandList = (cards, labelPrefix = '') => {
    const box = $('rev-cands');
    if (!cards.length) { box.innerHTML = '<div class="muted">No matching cards found — try searching by card name.</div>'; return; }
    box.innerHTML = '';
    cards.forEach((c, idx) => {
      const d = document.createElement('div');
      d.className = 'review-cand' + (idx === 0 ? ' active' : '');
      if (idx === 0) { SCAN.selectedCandidate = c; $('rev-approve').disabled = false; }
      const simTag = typeof c.similarity === 'number' ? ` · ${Math.round(c.similarity * 100)}%` : '';
      const priceTag = c.price_usd != null ? ` · ${fmtMoney(c.price_usd)}` : '';
      d.innerHTML = `${c.image_uri ? `<img src="${esc(c.image_uri)}" loading="lazy">` : ''}
        <div class="rc-name" title="${esc(c.name)}">${esc(c.name)}</div>
        <div class="rc-sub">${esc(labelPrefix)}${esc((c.set_code || '').toUpperCase())} #${esc(c.collector_number)}${simTag}${priceTag}</div>`;
      d.onclick = () => {
        SCAN.selectedCandidate = c;
        $('rev-approve').disabled = false;
        box.querySelectorAll('.review-cand').forEach((x) => x.classList.remove('active'));
        d.classList.add('active');
      };
      box.appendChild(d);
    });
  };

  const runRevSearch = async () => {
    const q = $('rev-q').value.trim();
    const set = $('rev-set').value.trim();
    if (!q && !set) { $('rev-cands').innerHTML = '<div class="muted">Type a card name or set code to search.</div>'; return; }
    $('rev-cands').innerHTML = '<div class="muted">Searching...</div>';
    const res = await api(`/api/cards/search?q=${encodeURIComponent(q)}&set=${encodeURIComponent(set)}&limit=24`);
    renderCandList(res.cards || []);
  };
  $('rev-search-go').onclick = runRevSearch;
  $('rev-q').onkeydown = (e) => { if (e.key === 'Enter') runRevSearch(); };
  $('rev-set').onkeydown = (e) => { if (e.key === 'Enter') runRevSearch(); };

  $('rev-approve').onclick = async () => {
    if (!SCAN.selectedCandidate) return;
    await api(`/api/review/${cur.id}/approve`, {
      method: 'POST',
      body: JSON.stringify({
        card_id: SCAN.selectedCandidate.id,
        quantity: 1,
        finish: $('rev-finish').value,
        condition: $('rev-cond').value,
        location: $('rev-loc').value.trim(),
        destination: SCAN.prefs.staging_mode ? 'tray' : 'collection',
      }),
    });
    playTone('ok');
    toast(`Approved ${SCAN.selectedCandidate.name}`);
    S.colLoaded = false;
    loadScanState();
  };

  // Prefer visual image-index candidates immediately; fall back to OCR search if none
  (async () => {
    try {
      const vis = await api(`/api/review/${cur.id}/candidates`);
      if (vis.candidates && vis.candidates.length) {
        renderCandList(vis.candidates, 'Match ');
        return;
      }
    } catch { /* ignore */ }
    if (initialQuery || cur.ocr_set) runRevSearch();
    else $('rev-cands').innerHTML = '<div class="muted">Type a card name or set code to search.</div>';
  })();
}

function connectEvents() {
  if (S.sse) S.sse.close();
  S.sse = new EventSource('/api/events');
  S.sse.addEventListener('card_captured', (m) => {
    try {
      const ev = JSON.parse(m.data);
      if (ev.status === 'review') {
        playTone('review');
      } else {
        const price = ev.tray_item?.price_usd ?? ev.added?.price_usd ?? ev.identify?.matched?.price_usd ?? 0;
        playTone(price >= (SCAN.prefs.high_value_threshold || 5) ? 'high' : 'ok');
        S.colLoaded = false;
      }
      if (ev.tray_item) SCAN.tray.unshift(ev.tray_item);
      if (ev.review_item) SCAN.review.push(ev.review_item);
      updateQueuePill(ev.pending_captures);
      renderScanRightPanel();
      loadScanTelemetry();
    } catch { /* ignore */ }
  });
  S.sse.addEventListener('card_back_stop', (m) => {
    try {
      const ev = JSON.parse(m.data);
      playTone('review');
      toast(ev.message || 'Card back detected — auto-capture paused', true);
      loadStations();
      loadScanTelemetry();
    } catch { /* ignore */ }
  });
  S.sse.addEventListener('duplicate_scan', (m) => {
    try {
      const ev = JSON.parse(m.data);
      playTone('review');
      toast(ev.message || 'Duplicate scan detected', true);
      if (ev.action === 'pause') loadStations();
    } catch { /* ignore */ }
  });
}

/* ============================================================================
   SHARING & STATION TOKENS + ADMIN
   ============================================================================ */
async function loadShares() {
  const res = await api('/api/shares');
  const el = $('shares-list');
  if (!res.shares.length) { el.innerHTML = '<div class="muted">No active share links yet.</div>'; return; }
  el.innerHTML = res.shares.map((s) => {
    const fullUrl = `${location.origin}/share/${s.token}`;
    return `<div class="row-between" style="padding:0.55rem 0;border-bottom:1px solid var(--border)">
      <div style="min-width:0">
        <div style="font-weight:700">${esc(s.label || 'Untitled Share')} <span class="pill muted">${esc(s.scope)}</span></div>
        <div class="mono"><a href="/share/${esc(s.token)}" target="_blank">${esc(fullUrl)}</a></div>
        <div class="muted" style="font-size:0.78rem">Prices: ${s.show_prices ? 'Shown' : 'Hidden'} · Locations: ${s.show_locations ? 'Shown' : 'Hidden'}</div>
      </div>
      <div class="row">
        <button class="sm" data-copy="${esc(fullUrl)}">Copy Link</button>
        <button class="sm danger" data-rev="${esc(s.token)}">Revoke</button>
      </div>
    </div>`;
  }).join('');
  el.querySelectorAll('[data-copy]').forEach((b) => {
    b.onclick = async () => {
      const ok = await copyText(b.dataset.copy);
      toast(ok ? 'Share link copied' : 'Copy failed — select link manually', !ok);
    };
  });
  el.querySelectorAll('[data-rev]').forEach((b) => {
    b.onclick = async () => { await api('/api/shares/' + encodeURIComponent(b.dataset.rev), { method: 'DELETE' }); toast('Share link revoked'); loadShares(); };
  });
}

$('btn-create-share').onclick = async () => {
  await api('/api/shares', {
    method: 'POST',
    body: JSON.stringify({
      label: $('sh-label').value.trim(),
      scope: $('sh-scope').value,
      show_prices: $('sh-prices').checked,
      show_locations: $('sh-locs').checked,
    }),
  });
  $('sh-label').value = '';
  toast('Share link created');
  loadShares();
};

async function loadStationTokens() {
  try {
    const res = await api('/api/station-tokens');
    const el = $('tokens-list');
    if (!res.tokens.length) { el.innerHTML = '<div class="muted">No station tokens saved on the server yet.</div>'; return; }
    el.innerHTML = res.tokens.map((t) => {
      const dt = t.created_at ? new Date(t.created_at * 1000).toLocaleString() : '';
      return `<div class="row-between" style="padding:0.5rem 0;border-bottom:1px solid var(--border)">
        <div>
          <strong>${esc(t.label || 'Station Token')}</strong>
          <span class="pill muted">${t.owner_user_id ? 'Personal' : 'Shared'}</span>
          <span class="pill">Active</span>
          ${dt ? `<div class="muted" style="font-size:0.75rem">Saved ${esc(dt)}</div>` : ''}
        </div>
        <button class="sm danger" data-tok="${esc(t.id)}">Revoke</button>
      </div>`;
    }).join('');
    el.querySelectorAll('[data-tok]').forEach((b) => {
      b.onclick = async () => {
        try {
          await api('/api/station-tokens/' + encodeURIComponent(b.dataset.tok), { method: 'DELETE' });
          toast('Token revoked');
          loadStationTokens();
        } catch (e) { toast(e.message, true); }
      };
    });
  } catch (e) {
    toast(e.message, true);
  }
}

$('btn-create-token').onclick = async () => {
  try {
    const label = $('tok-name').value.trim() || 'My Camera Station';
    const custom_token = ($('tok-custom')?.value || '').trim();
    const shared = $('tok-shared') && !$('tok-shared-wrap').hidden && $('tok-shared').checked;
    const payload = { label, shared };
    if (custom_token) payload.custom_token = custom_token;
    const res = await api('/api/station-tokens', { method: 'POST', body: JSON.stringify(payload) });
    $('tok-name').value = '';
    if ($('tok-custom')) $('tok-custom').value = '';
    const box = $('tok-created');
    box.hidden = false;
    box.innerHTML = `
      <div style="margin-bottom:0.4rem"><strong>Saved on server (shown once — paste into Camera Station Setup):</strong></div>
      <div class="row" style="gap:0.4rem">
        <input class="mono" id="tok-val-inp" readonly value="${esc(res.token)}" style="flex:1">
        <button class="sm primary" id="tok-copy-btn">Copy Token</button>
        <button class="sm ghost" id="tok-hide-btn">Done</button>
      </div>
      <div class="muted" style="font-size:0.76rem;margin-top:0.35rem">Server URL: <span class="mono">${esc(location.origin)}</span></div>`;
    $('tok-val-inp').onclick = (ev) => ev.target.select();
    $('tok-copy-btn').onclick = async () => {
      const ok = await copyText(res.token);
      toast(ok ? 'Token copied to clipboard' : 'Select the token box and press Ctrl+C', !ok);
    };
    $('tok-hide-btn').onclick = () => { box.hidden = true; };
    toast(`Station token "${label}" saved`);
    await loadStationTokens();
  } catch (e) {
    toast(e.message, true);
  }
};

async function loadAdminUsers() {
  const res = await api('/api/admin/users');
  const el = $('admin-users');
  el.innerHTML = res.users.map((u) => `
    <div class="row-between" style="padding:0.5rem 0;border-bottom:1px solid var(--border)">
      <div><strong>${esc(u.username)}</strong> <span class="muted">(${esc(u.display_name)})</span> <span class="pill muted">${esc(u.role)}</span></div>
      <span class="muted">${u.disabled ? 'Disabled' : 'Active'}</span>
    </div>`).join('');
}

$('btn-create-user').onclick = async () => {
  try {
    await api('/api/admin/users', {
      method: 'POST',
      body: JSON.stringify({
        username: $('nu-user').value.trim(),
        display_name: $('nu-name').value.trim(),
        password: $('nu-pass').value,
        role: $('nu-role').value === 'admin' ? 'admin' : 'member',
      }),
    });
    $('nu-user').value = ''; $('nu-name').value = ''; $('nu-pass').value = '';
    toast('User created');
    loadAdminUsers();
  } catch (e) { toast(e.message, true); }
};

let adminPollTimer = null;
async function loadCatalogStatus() {
  const res = await api('/api/admin/catalog/status');
  const c = res.catalog, s = res.sync, ix = res.index || {}, is = res.index_sync || {};
  $('cat-status').textContent = `Catalog: ${c.card_count.toLocaleString()} cards across ${c.set_count} sets · Sync: ${s.running ? s.phase : (s.phase || 'Idle')}`;
  if ($('idx-status')) {
    const cov = ix.index_covers_catalog
      ? 'Complete ✓'
      : `${(ix.missing_from_index || 0).toLocaleString()} missing`;
    const prog = is.running
      ? `Syncing ${is.done}/${is.total} (+${is.added_front} fronts, +${is.added_back} backs, +${is.added_shields} shields)`
      : (is.phase || 'Idle');
    $('idx-status').textContent = `Image Index: ${(ix.image_index_count || 0).toLocaleString()} fronts · ${(ix.image_index_backs || 0).toLocaleString()} backs · ${(ix.shield_index_count || 0).toLocaleString()} shields · Coverage: ${cov} · ${prog}`;
  }
  clearTimeout(adminPollTimer);
  if ((s.running || is.running) && S.activeTab === 'admin') {
    adminPollTimer = setTimeout(loadCatalogStatus, 2500);
  }
}

$('btn-cat-sync').onclick = async () => {
  await api('/api/admin/catalog/update', { method: 'POST' });
  toast('Scryfall catalog sync started (image index will sync automatically after)');
  loadCatalogStatus();
};

if ($('btn-idx-sync')) {
  $('btn-idx-sync').onclick = async () => {
    await api('/api/admin/index/update', { method: 'POST' });
    toast('Incremental image & shield index sync started');
    loadCatalogStatus();
  };
}

async function loadVisionAiConfig() {
  try {
    const res = await api('/api/admin/vision-ai');
    const v = res.vision_ai || {};
    $('ai-provider').value = v.provider || 'none';
    $('ai-model').value = v.model || '';
    $('ai-url').value = v.base_url || '';
    $('ai-enabled').checked = !!v.enabled;
    $('ai-key-status').textContent = v.has_api_key ? '(saved ✓)' : '(not set)';
    $('ai-key').value = '';
  } catch { /* ignore */ }
}

$('btn-save-ai').onclick = async () => {
  try {
    const body = {
      enabled: $('ai-enabled').checked,
      provider: $('ai-provider').value,
      model: $('ai-model').value.trim(),
      base_url: $('ai-url').value.trim(),
    };
    const key = $('ai-key').value.trim();
    if (key) body.api_key = key;
    await api('/api/admin/vision-ai', { method: 'PATCH', body: JSON.stringify(body) });
    toast('Vision AI settings saved');
    loadVisionAiConfig();
  } catch (e) { toast(e.message, true); }
};

/* ---- Boot ---- */
(async () => {
  try {
    const me = await api('/api/auth/status');
    if (!me.authenticated) { location.href = '/login'; return; }
    S.user = me.user;
    $('user-badge').textContent = `${me.user.display_name} (${me.user.role})`;
    if (me.user.role === 'admin') {
      $('nav-admin').hidden = false;
      $('tok-shared-wrap').hidden = false;
    }
    connectEvents();
    switchTab('collection');
  } catch { location.href = '/login'; }
})();
