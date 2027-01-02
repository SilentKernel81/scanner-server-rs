/* Card Scanner (Rust) — Rich Dark-Mode Frontend */
'use strict';

const $ = (id) => document.getElementById(id);
const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const fmtMoney = (v, sym = null) => (v == null || isNaN(v)) ? '—' : (sym || S.priceSymbol || '$') + Number(v).toFixed(2);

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

/* ---- Pulse to confirm ----
   One short glow on what just changed: `pulse(el)` (a control: a ring), `pulse(el, 'row')` (a row:
   its background). Restarted when it comes again before the last one ended. */
function pulse(el, kind = 'ring') {
  if (!el || !el.isConnected) return;
  const cls = kind === 'row' ? 'pulse-row' : 'pulse';
  el.classList.remove(cls);
  void el.offsetWidth; // the animation starts again
  el.classList.add(cls);
  el.addEventListener('animationend', () => el.classList.remove(cls), { once: true });
}
/* ---- Expand the same element ----
   A picture opened from a thumbnail grows out of it, and shrinks back into it when closed (the
   Web Animations API; nothing moves with reduced motion). */
const REDUCED_MOTION = window.matchMedia ? window.matchMedia('(prefers-reduced-motion: reduce)') : { matches: false };
function flipBetween(el, from, reverse = false) {
  const to = el.getBoundingClientRect();
  if (!from || !from.width || !to.width || REDUCED_MOTION.matches) return null;
  const start = {
    transformOrigin: 'top left',
    transform: `translate(${from.left - to.left}px, ${from.top - to.top}px) scale(${from.width / to.width}, ${from.height / to.height})`,
    opacity: 0.5,
  };
  const end = { transformOrigin: 'top left', transform: 'none', opacity: 1 };
  return el.animate(reverse ? [end, start] : [start, end], { duration: reverse ? 180 : 240, easing: 'cubic-bezier(0.2, 0.7, 0.2, 1)', fill: 'forwards' });
}
// The thumbnail's picture, large, over the page: grown from the thumbnail; a click or Esc closes it
function expandPicture(thumb, url) {
  if (!thumb || !url) return;
  hideHoverPreview();
  closeExpandedPicture(true);
  const bg = document.createElement('div');
  bg.className = 'pic-lightbox';
  bg.id = 'pic-lightbox';
  bg.title = 'Close (Esc or click)';
  const img = document.createElement('img');
  img.alt = thumb.alt || '';
  bg.appendChild(img);
  bg.onclick = () => closeExpandedPicture();
  bg._thumb = thumb;
  const show = () => {
    document.body.appendChild(bg);
    flipBetween(img, thumb.getBoundingClientRect());
    bg.animate([{ backgroundColor: 'rgba(2, 6, 23, 0)' }, { backgroundColor: 'rgba(2, 6, 23, 0.82)' }], { duration: 200, fill: 'forwards' });
  };
  // At once with the thumbnail's own picture (already loaded), the large one put in when it is here
  if (thumb.complete && thumb.naturalWidth && thumb.currentSrc !== url) {
    img.src = thumb.currentSrc || thumb.src;
    img.style.minWidth = 'min(60vh * 0.716, 92vw)';
    show();
    const large = new Image();
    large.onload = () => { img.src = url; };
    large.src = url;
  } else {
    img.onload = () => { img.onload = null; show(); };
    img.onerror = () => toast('The picture could not be loaded', true);
    img.src = url;
  }
}
function closeExpandedPicture(now = false) {
  const bg = $('pic-lightbox');
  if (!bg) return;
  const img = bg.querySelector('img');
  const thumb = bg._thumb;
  bg.id = '';
  const anim = !now && thumb && thumb.isConnected ? flipBetween(img, thumb.getBoundingClientRect(), true) : null;
  if (!anim) { bg.remove(); return; }
  bg.animate([{ backgroundColor: 'rgba(2, 6, 23, 0.82)' }, { backgroundColor: 'rgba(2, 6, 23, 0)' }], { duration: 180, fill: 'forwards' });
  anim.onfinish = () => bg.remove();
}
document.addEventListener('keydown', (ev) => {
  if (ev.key === 'Escape' && $('pic-lightbox')) { ev.stopPropagation(); closeExpandedPicture(); }
}, true);
// Esc closes the window open (any of them: they all have a Close button)
document.addEventListener('keydown', (ev) => {
  if (ev.key !== 'Escape' || ev.defaultPrevented || $('pic-lightbox')) return;
  const bg = $('modal-bg');
  if (!bg || bg.style.pointerEvents === 'none') return;
  // In a text box with something typed (a pasted list, a search): the first Esc only leaves it
  const t = document.activeElement;
  if (t && bg.contains(t) && (t.tagName === 'TEXTAREA' || (t.tagName === 'INPUT' && t.value && !['checkbox', 'radio', 'button'].includes(t.type)))) { t.blur(); return; }
  const btn = bg.querySelector('#m-close, #sale-close');
  if (btn) { ev.preventDefault(); btn.click(); }
});
// A thumbnail that opens large on a click (and shows its picture on hover)
function expandable(el, url) {
  if (!el || !url) return;
  hoverPicture(el, url);
  el.classList.add('expandable');
  el.onclick = (ev) => { ev.stopPropagation(); expandPicture(el, url); };
}

// A count's text set, pulsing when it changed (not the first time it is drawn)
function setCount(el, text) {
  if (!el) return;
  const was = el.textContent;
  el.textContent = text;
  if (el.dataset.counted && was !== text) pulse(el);
  el.dataset.counted = '1';
}
// The control last clicked: a success toast soon after confirms it with a pulse, wherever it is
// in the page (a deck saved, a setting applied, a link created...)
let lastControl = null;
document.addEventListener('pointerdown', (ev) => {
  const c = ev.target.closest && ev.target.closest('button, .chip-toggle, label, select, [role="button"]');
  lastControl = c ? { el: c, at: Date.now() } : null;
}, true);
document.addEventListener('keydown', (ev) => {
  if (ev.key === 'Enter' || ev.key === ' ') {
    const c = document.activeElement && document.activeElement.closest && document.activeElement.closest('button, select, input');
    lastControl = c ? { el: c, at: Date.now() } : null;
  }
}, true);

function toast(msg, isErr = false) {
  // "Importing...": still going, nothing confirmed yet
  if (!isErr && lastControl && Date.now() - lastControl.at < 6000 && !/\.\.\.$|…$/.test(msg)) {
    pulse(lastControl.el);
    lastControl = null;
  }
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
  if (Array.isArray(raw)) {
    const out = [];
    for (const c of COLOR_ORDER) if (raw.some((x) => String(x).toUpperCase() === c)) out.push(c);
    return out;
  }
  const s = String(raw).trim();
  if (!s) return [];
  const lo = s.toLowerCase();
  if (lo === '[]' || lo === 'colorless' || lo === 'multicolor' || lo === 'land') return [];
  if (lo === 'white') return ['W'];
  if (lo === 'blue') return ['U'];
  if (lo === 'black') return ['B'];
  if (lo === 'red') return ['R'];
  if (lo === 'green') return ['G'];
  const upper = s.toUpperCase();
  const out = [];
  if (/^[WUBRG\s,\[\]"'{}]+$/.test(upper)) {
    for (const c of COLOR_ORDER) if (upper.includes(c)) out.push(c);
    return out;
  }
  for (const c of COLOR_ORDER) if (new RegExp(`\\b${c}\\b`).test(upper)) out.push(c);
  return out;
}

function itemColorIdentity(it) {
  const rawCi = String(it.color_identity || '').trim();
  if (rawCi && rawCi.toLowerCase() !== 'multicolor') return extractColors(rawCi);
  return extractColors(it.colors);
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
let hoverAnchor = null;

function showHoverPreview(imgUrl, ev, opts = null) {
  if (!imgUrl || !hoverEl) return;
  hoverTarget = ev?.currentTarget || null;
  const isCompare = !!(opts && opts.compare);
  hoverAnchor = (opts && opts.anchor) || null;
  hoverEl.classList.toggle('compare', isCompare);
  let img = hoverEl.querySelector('img');
  if (!img) { img = document.createElement('img'); hoverEl.appendChild(img); }
  if (img.src !== imgUrl) img.src = imgUrl;
  let cap = hoverEl.querySelector('.hp-cap');
  if (isCompare && (opts.title || opts.sub)) {
    if (!cap) { cap = document.createElement('div'); cap.className = 'hp-cap'; hoverEl.appendChild(cap); }
    cap.innerHTML = `<div><strong>${esc(opts.title || '')}</strong></div>${opts.sub ? `<div class="hp-cap-sub">${esc(opts.sub)}</div>` : ''}`;
  } else if (cap) {
    cap.textContent = '';
  }
  hoverEl.style.display = 'block';
  hoverActive = true;
  moveHoverPreview(ev);
}

function moveHoverPreview(ev) {
  if (!hoverActive || !hoverEl) return;
  if (hoverTarget && (!hoverTarget.isConnected || !hoverTarget.matches(':hover'))) {
    hideHoverPreview();
    return;
  }
  const isCompare = hoverEl.classList.contains('compare');
  const w = isCompare ? Math.min(350, window.innerWidth - 24) : 265;
  const h = isCompare ? Math.round(w * 1.4) + 48 : 370;
  // In Review compare mode, dock beside the review workspace (next to the scanned photo)
  // whenever there is room on the left, so the zoomed print never covers the card being reviewed.
  if (isCompare && hoverAnchor && hoverAnchor.isConnected) {
    const ar = hoverAnchor.getBoundingClientRect();
    const photo = $('rev-photo');
    const pr = photo && photo.isConnected ? photo.getBoundingClientRect() : ar;
    if (ar.left >= w + 24) {
      const x = Math.max(12, ar.left - w - 14);
      const y = Math.min(Math.max(12, pr.top - 12), Math.max(12, window.innerHeight - h - 12));
      hoverEl.style.left = x + 'px';
      hoverEl.style.top = y + 'px';
      return;
    }
  }
  if (!ev) return;
  const pad = 18;
  let x = ev.clientX + pad;
  let y = ev.clientY - h / 2;
  if (x + w > window.innerWidth - 10) x = ev.clientX - w - pad;
  if (y < 10) y = 10;
  if (y + h > window.innerHeight - 10) y = window.innerHeight - h - 10;
  hoverEl.style.left = x + 'px';
  hoverEl.style.top = y + 'px';
}

/* A card's picture is shown big only while its own thumbnail (or, in a list with none, its
   name) is under the mouse, never over the rest of the row */
function hoverPicture(el, url) {
  if (!el || !url) return;
  el.onmouseenter = (ev) => showHoverPreview(url, ev);
  el.onmouseleave = hideHoverPreview;
}

function hideHoverPreview() {
  hoverActive = false;
  hoverTarget = null;
  hoverAnchor = null;
  if (hoverEl) {
    hoverEl.style.display = 'none';
    hoverEl.classList.remove('compare');
  }
}

document.addEventListener('mousemove', (ev) => { if (hoverActive) moveHoverPreview(ev); });
document.addEventListener('scroll', hideHoverPreview, true);
document.addEventListener('pointerdown', hideHoverPreview, true);
document.addEventListener('keydown', hideHoverPreview, true);
document.documentElement.addEventListener('mouseleave', hideHoverPreview);
window.addEventListener('blur', hideHoverPreview);

/* ---- App State ---- */
function makeEmptyColFilters() {
  return {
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
    batch: '',
  };
}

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
  displayGroups: [],
  expandedGroups: new Set(),
  selectedIds: new Set(),
  lastClickedIdx: null,
  view: localStorage.getItem('cs_view') || 'grid',
  pageSize: Number(localStorage.getItem('cs_pagesize') || 48),
  page: 1,
  sort: localStorage.getItem('cs_sort') || 'added',
  sort2: localStorage.getItem('cs_sort2') || '',
  sellRate: Number(localStorage.getItem('cs_sellrate') ?? 70),
  priceSymbol: '$',
  priceSource: null,
  batches: [],
  filtersByArea: {
    paper: makeEmptyColFilters(),
    arena: makeEmptyColFilters(),
  },
  filters: null,
  // Decks
  decks: [],
  deckKind: localStorage.getItem('cs_deckkind') || 'all', // 'all' | 'paper' | 'arena'
  deckFiltersByKind: {
    all: { search: '', fmt: '', sort: 'changed' },
    paper: { search: '', fmt: '', sort: 'changed' },
    arena: { search: '', fmt: '', sort: 'changed' },
  },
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
S.filters = S.filtersByArea[S.area] || S.filtersByArea.paper;

/* ---- Navigation ---- */
function switchTab(tab) {
  S.activeTab = tab;
  hideHoverPreview();
  document.querySelectorAll('nav.main-nav button[data-tab]').forEach((b) => {
    b.classList.toggle('active', b.dataset.tab === tab);
  });
  ['scanner', 'collection', 'decks', 'trades', 'sharing', 'admin'].forEach((t) => {
    const el = $('tab-' + t);
    if (el) el.hidden = (t !== tab);
  });
  if (tab === 'scanner') { previewIdlePaused = false; previewTouchedAt = Date.now(); loadStations(); loadScanState(); }
  else { stopStream(); }
  if (tab === 'collection') {
    if (!S.colLoaded) loadCollection(); else renderCollection();
    refreshScannedNotice();
  }
  if (tab === 'decks') { loadDecks(); }
  if (tab === 'trades') { loadTrades(); }
  if (tab === 'sharing') { loadShares(); loadStationList(); loadStationTokens(); loadApiTokens(); }
  if (tab === 'admin') { loadAdminAll(); }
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

// The outline of a list while it loads (grey rows where the cards will be), in place of an empty page
function skeletonRows(n, label) {
  const row = '<div class="skel-row"><span class="skel skel-thumb"></span><span class="skel skel-line"></span><span class="skel skel-short"></span></div>';
  return `<div class="skeleton" role="status" aria-label="${esc(label)}">${row.repeat(n)}</div>`;
}

async function loadCollection(force = false) {
  if (S.colLoaded && !force) { renderArenaBar(); renderCollection(); return; }
  renderArenaBar();
  $('col-content').innerHTML = skeletonRows(12, `Loading the ${S.area === 'arena' ? 'MTG Arena' : 'physical'} collection`);
  try {
    const res = await api(`/api/collection?area=${encodeURIComponent(S.area)}&limit=0`);
    S.allItems = res.items || [];
    if (res.arena) S.arenaSummary = res.arena;
    if (res.price_source) {
      S.priceSource = res.price_source;
      S.priceSymbol = res.price_source.symbol || '$';
    }
    S.colLoaded = true;
    S.selectedIds.clear();
    if (S.area === 'paper') loadBatches();
    // Also ensure decks list is cached for "Add to deck" controls and Location filter grouping
    if (!S.decks.length || force) {
      api('/api/decks').then((d) => {
        S.decks = d.decks || [];
        if (S.colLoaded) rebuildFilterDropdowns();
      }).catch(() => {});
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
    const quoted = m[3] != null;
    const val = (m[3] ?? m[4] ?? '').toLowerCase();
    if (!val) continue;
    const prev = tokens[tokens.length - 1];
    // Keep adjacent unquoted plain words together (e.g. "sol ring") so they don't match
    // unrelated substrings in different fields ("Soldier" + "during" / "Lord of the Rings")
    if (!neg && !field && !quoted && prev && !prev.neg && !prev.field && !prev.quoted) {
      prev.val += ' ' + val;
    } else {
      tokens.push({ neg, field, val, quoted });
    }
  }
  return tokens;
}

function hasWordStart(hay, needle) {
  if (!hay || !needle) return false;
  let idx = hay.indexOf(needle);
  while (idx !== -1) {
    if (idx === 0 || !/[a-z0-9]/.test(hay[idx - 1])) return true;
    idx = hay.indexOf(needle, idx + 1);
  }
  return false;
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
    const words = val.split(' ');
    const allInName = !tok.quoted && words.length > 1 && words.every((w) => hasWordStart(nm, w));
    ok = nm.includes(val) || allInName ||
         hasWordStart(sn, val) || sc === val || hasWordStart(tl, val) ||
         rr === val || hasWordStart(loc, val) || hasWordStart(tags, val) ||
         num === val || hasWordStart(oracle, val);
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

function deckLocationKeys() {
  const keys = new Set();
  for (const d of S.decks || []) {
    if (d.kind === 'arena') continue;
    const nm = (d.name || '').trim().toLowerCase();
    const loc = (d.location || '').trim().toLowerCase();
    if (nm) keys.add(nm);
    if (loc) keys.add(loc);
  }
  if (S.area !== 'arena') {
    for (const it of S.allItems || []) {
      for (const dn of it.decks || []) {
        const k = (dn || '').trim().toLowerCase();
        if (k) keys.add(k);
      }
    }
  }
  return keys;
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
      .map(([k, c]) => ({ val: k, label: k === 'surge' ? 'Surge Foil' : k[0].toUpperCase() + k.slice(1), count: c })));
  const deckLocs = deckLocationKeys();
  const cmpName = (a, b) => a[0].localeCompare(b[0], undefined, { sensitivity: 'base', numeric: true });
  const locEntries = [...counts.locations.entries()];
  const noLoc = locEntries.filter(([k]) => k === '(No location)');
  const regularLocs = locEntries.filter(([k]) => k !== '(No location)' && !deckLocs.has(k.trim().toLowerCase())).sort(cmpName);
  const deckLocEntries = locEntries.filter(([k]) => k !== '(No location)' && deckLocs.has(k.trim().toLowerCase())).sort(cmpName);
  const locOptions = [
    ...noLoc.map(([k, c]) => ({ val: k, label: k, count: c })),
    ...regularLocs.map(([k, c]) => ({ val: k, label: k, count: c })),
    ...deckLocEntries.map(([k, c]) => ({ val: k, label: k, count: c, group: 'Decks' })),
  ];
  renderMultiFilter('mf-location', 'Location', S.filters.locations, locOptions, counts.locations.size > 8);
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
    let lastGroup = '';
    for (const o of filtered) {
      if (o.group && o.group !== lastGroup) {
        const hdr = document.createElement('div');
        hdr.className = 'multi-group';
        hdr.textContent = o.group;
        listDiv.appendChild(hdr);
        lastGroup = o.group;
      }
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
  const hasMin = pMin != null && !isNaN(pMin);
  const hasMax = pMax != null && !isNaN(pMax);
  const colArr = [...f.colors];
  const hasInvertibleFilter =
    tokens.length > 0 || colArr.length > 0 || hasMin || hasMax ||
    f.types.size > 0 || f.rarities.size > 0 || f.sets.size > 0 ||
    f.finishes.size > 0 || f.locations.size > 0 || f.tags.size > 0 || !!f.batch;

  const matchesActiveFilters = (it) => {
    if (tokens.length && !tokens.every((t) => matchToken(it, t))) return false;
    if (colArr.length) {
      const ci = itemColorIdentity(it);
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
    if (hasMin && (it.price_usd == null || it.price_usd < pMin)) return false;
    if (hasMax && (it.price_usd == null || it.price_usd > pMax)) return false;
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
    if (f.batch && !(it.batches || []).includes(f.batch)) return false;
    return true;
  };

  const inDeck = (it) => !!(it.decks && it.decks.length > 0);
  const out = S.allItems.filter((it) => {
    if (hasInvertibleFilter) {
      const matched = matchesActiveFilters(it);
      if (f.not ? matched : !matched) return false;
      if (f.notInDeck && inDeck(it)) return false;
    } else if (f.notInDeck) {
      const used = inDeck(it);
      if (f.not ? !used : used) return false;
    }
    return true;
  });

  // Group paper items by printing + finish so identical printings in different locations
  // collapse into one row/tile (expandable in List view, tabbed in the card modal).
  const isArena = S.area === 'arena';
  const groups = buildCollectionGroups(out, isArena);

  // Sort groups (primary S.sort + optional secondary S.sort2 via Shift+Click on column header)
  const s1 = S.sort;
  const s2 = S.sort2 || '';
  const locKey = (g) => {
    const deck = (g.decks && g.decks[0]) || '';
    const loc = !isArena ? (g.locations[0] || '') : '';
    return deck || loc;
  };
  const cmpLoc = (a, b, desc) => {
    const ka = locKey(a);
    const kb = locKey(b);
    if (!ka && !kb) return 0;
    if (!ka) return 1; // keep unassigned at bottom in both directions
    if (!kb) return -1;
    const d = ka.localeCompare(kb);
    return desc ? -d : d;
  };
  const cmpBy = (key, ga, gb, hasSecondary) => {
    const a = ga.rep;
    const b = gb.rep;
    switch (key) {
      case 'name': return (a.card_name || '').localeCompare(b.card_name || '');
      case 'name_desc': return (b.card_name || '').localeCompare(a.card_name || '');
      case 'price_desc': return (gb.price_usd ?? -1) - (ga.price_usd ?? -1);
      case 'price_asc': return (ga.price_usd ?? 1e9) - (gb.price_usd ?? 1e9);
      case 'value_desc': return (gb.totalValue ?? 0) - (ga.totalValue ?? 0);
      case 'value_asc': return (ga.totalValue ?? 1e9) - (gb.totalValue ?? 1e9);
      case 'qty_desc': return gb.quantity - ga.quantity;
      case 'qty_asc': return ga.quantity - gb.quantity;
      case 'rarity': {
        const ra = RARITY_ORDER[(a.rarity || '').toLowerCase()] ?? 9;
        const rb = RARITY_ORDER[(b.rarity || '').toLowerCase()] ?? 9;
        return ra - rb;
      }
      case 'set': {
        const sc = (a.set_code || '').localeCompare(b.set_code || '');
        if (sc || hasSecondary) return sc;
        return (parseInt(a.card_number, 10) || 0) - (parseInt(b.card_number, 10) || 0);
      }
      case 'set_desc': {
        const sc = (b.set_code || '').localeCompare(a.set_code || '');
        if (sc || hasSecondary) return sc;
        return (parseInt(b.card_number, 10) || 0) - (parseInt(a.card_number, 10) || 0);
      }
      case 'cmc': return (a.cmc ?? 99) - (b.cmc ?? 99);
      case 'cmc_desc': return (b.cmc ?? -1) - (a.cmc ?? -1);
      case 'finish': return (a.finish || 'regular').localeCompare(b.finish || 'regular');
      case 'finish_desc': return (b.finish || 'regular').localeCompare(a.finish || 'regular');
      case 'location': return cmpLoc(ga, gb, false);
      case 'location_desc': return cmpLoc(ga, gb, true);
      case 'added':
      default:
        return (gb.added_at || '').localeCompare(ga.added_at || '') || (gb.max_id || 0) - (ga.max_id || 0);
    }
  };
  groups.sort((a, b) => {
    const primary = cmpBy(s1, a, b, !!s2);
    if (primary) return primary;
    if (s2) {
      const secondary = cmpBy(s2, a, b, false);
      if (secondary) return secondary;
    }
    // Natural fallback tie-breaker
    if (s1 === 'rarity') return (b.price_usd ?? -1) - (a.price_usd ?? -1);
    if (s1 === 'set') return (parseInt(a.rep.card_number, 10) || 0) - (parseInt(b.rep.card_number, 10) || 0);
    if (s1 === 'set_desc') return (parseInt(b.rep.card_number, 10) || 0) - (parseInt(a.rep.card_number, 10) || 0);
    return (a.rep.card_name || '').localeCompare(b.rep.card_name || '');
  });

  S.filteredItems = out;
  S.displayGroups = groups;
  renderActiveChips();
  renderCollectionSummary();
  if (S.colSubTab === 'stats') renderCollectionStats();
  else renderCollection();
}

const COND_ORDER = {
  'near mint': 0,
  'lightly played': 1,
  'moderately played': 2,
  'heavily played': 3,
  'damaged': 4,
};

function shortCond(cond) {
  switch ((cond || '').toLowerCase()) {
    case 'near mint': return 'NM';
    case 'lightly played': return 'LP';
    case 'moderately played': return 'MP';
    case 'heavily played': return 'HP';
    case 'damaged': return 'DMG';
    default: return cond || 'NM';
  }
}

function colGroupKey(it) {
  const base = it.card_id
    ? it.card_id
    : `${(it.card_name || '').toLowerCase()}|${(it.set_code || '').toLowerCase()}|${(it.card_number || '').toLowerCase()}`;
  return `${base}|${(it.finish || 'regular').toLowerCase()}`;
}

function sortGroupCopies(items) {
  return [...items].sort((a, b) => {
    const la = (a.location || '').trim();
    const lb = (b.location || '').trim();
    if (la && !lb) return -1;
    if (!la && lb) return 1;
    const lc = la.localeCompare(lb);
    if (lc) return lc;
    const ca = COND_ORDER[(a.condition || '').toLowerCase()] ?? 9;
    const cb = COND_ORDER[(b.condition || '').toLowerCase()] ?? 9;
    if (ca !== cb) return ca - cb;
    return (a.id || 0) - (b.id || 0);
  });
}

function buildCollectionGroups(items, isArena) {
  if (isArena) {
    return items.map((it) => ({
      key: itemKey(it),
      rep: it,
      items: [it],
      quantity: it.quantity || 0,
      price_usd: null,
      totalValue: null,
      decks: it.decks || [],
      free_quantity: it.free_quantity,
      held_quantity: 0,
      trades: [],
      locations: [],
      tags: [],
      added_at: it.added_at || it.timestamp || '',
      max_id: it.id || 0,
    }));
  }
  const map = new Map();
  for (const it of items) {
    const k = colGroupKey(it);
    let arr = map.get(k);
    if (!arr) { arr = []; map.set(k, arr); }
    arr.push(it);
  }
  const groups = [];
  for (const [key, rawItems] of map.entries()) {
    const sorted = sortGroupCopies(rawItems);
    const rep = sorted.find((x) => x.image_uri) || sorted[0];
    let quantity = 0;
    let totalValue = 0;
    let hasPrice = false;
    let priceUsd = rep.price_usd ?? null;
    let freeQty = 0;
    let hasFree = false;
    let heldQty = 0;
    let addedAt = '';
    let maxId = 0;
    const deckSet = new Set();
    const tradeSet = new Set();
    const locSet = new Set();
    const tagSet = new Set();
    for (const it of sorted) {
      const q = it.quantity || 0;
      quantity += q;
      if (it.price_usd != null) {
        hasPrice = true;
        totalValue += it.price_usd * q;
        if (priceUsd == null) priceUsd = it.price_usd;
      }
      for (const d of (it.decks || [])) deckSet.add(d);
      if (it.free_quantity != null) { hasFree = true; freeQty += it.free_quantity; }
      if (it.held_quantity) heldQty += it.held_quantity;
      for (const t of (it.trades || [])) tradeSet.add(t);
      const loc = (it.location || '').trim();
      if (loc) locSet.add(loc);
      if (it.tags) {
        for (const tg of it.tags.split(',').map((s) => s.trim()).filter(Boolean)) tagSet.add(tg);
      }
      const ts = it.added_at || it.timestamp || '';
      if (ts > addedAt) addedAt = ts;
      if ((it.id || 0) > maxId) maxId = it.id || 0;
    }
    groups.push({
      key,
      rep,
      items: sorted,
      quantity,
      price_usd: priceUsd,
      totalValue: hasPrice ? totalValue : null,
      decks: [...deckSet],
      free_quantity: hasFree ? freeQty : null,
      held_quantity: heldQty,
      trades: [...tradeSet],
      locations: [...locSet].sort((a, b) => a.localeCompare(b)),
      tags: [...tagSet],
      added_at: addedAt,
      max_id: maxId,
    });
  }
  return groups;
}

function renderActiveChips() {
  const el = $('active-chips');
  const f = S.filters;
  const chips = [];
  if (f.not) chips.push({ lbl: 'NOT (inverted)', clear: () => { f.not = false; $('f-not').checked = false; } });
  if (f.text.trim()) chips.push({ lbl: `"${f.text.trim()}"`, clear: () => { f.text = ''; $('f-search').value = ''; } });
  if (f.colors.size) chips.push({ lbl: `Color (${f.colorMode.toUpperCase()}): ${[...f.colors].join('')}`, clear: () => { f.colors.clear(); updateColorButtons(); } });
  if (f.notInDeck) chips.push({ lbl: 'Not in a deck', clear: () => { f.notInDeck = false; $('f-not-in-deck').checked = false; } });
  if (f.priceMin !== '' || f.priceMax !== '') chips.push({ lbl: `Price: $${f.priceMin || '0'} – $${f.priceMax || '∞'}`, clear: () => { f.priceMin = ''; f.priceMax = ''; $('f-pmin').value = ''; $('f-pmax').value = ''; } });
  for (const [label, set] of [['Type', f.types], ['Rarity', f.rarities], ['Set', f.sets], ['Finish', f.finishes], ['Loc', f.locations], ['Tag', f.tags]]) {
    for (const v of set) chips.push({ lbl: `${label}: ${v}`, clear: () => { set.delete(v); rebuildFilterDropdowns(); } });
  }
  if (f.batch) {
    chips.push({ lbl: `Batch: ${f.batch}`, clear: () => { f.batch = ''; if ($('f-batch')) $('f-batch').value = ''; updateBatchRemoveBtn(); } });
  }
  if (S.sort2) {
    const s2Lbl = [...($('col-sort')?.options || [])].find((o) => o.value === S.sort2)?.textContent || S.sort2;
    chips.push({ lbl: `Then by: ${s2Lbl}`, clear: () => { S.sort2 = ''; localStorage.setItem('cs_sort2', ''); } });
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
    : `<strong>${totalCopies.toLocaleString()}</strong> cards (${S.displayGroups.length.toLocaleString()} unique)`;
  if (isArena) {
    $('col-summary').innerHTML = `<span class="summary-metric">${countTxt} (Arena)</span>`;
    return;
  }
  const totalVal = S.filteredItems.reduce((a, i) => a + (i.price_usd || 0) * (i.quantity || 0), 0);
  const sellHtml = S.sellRate > 0
    ? ` &middot; <span class="summary-metric">${S.sellRate}%: <span class="val">${fmtMoney(totalVal * S.sellRate / 100)}</span></span>`
    : '';
  const srcNote = S.priceSource && S.priceSource.id !== 'scryfall_usd'
    ? ` <span class="muted">(${esc(S.priceSource.label)})</span>` : '';
  $('col-summary').innerHTML =
    `<div class="summary-line"><span class="summary-metric">${countTxt}</span></div>` +
    `<div class="summary-line summary-prices"><span class="summary-metric">Market: <span class="val">${fmtMoney(totalVal)}</span>${srcNote}</span>${sellHtml}</div>`;
}

function currentPageGroups() {
  const groups = S.displayGroups;
  const totalPages = Math.max(1, Math.ceil(groups.length / S.pageSize));
  const page = Math.min(S.page, totalPages);
  const start = (page - 1) * S.pageSize;
  return groups.slice(start, start + S.pageSize);
}

function currentPageItemIds() {
  const ids = [];
  for (const g of currentPageGroups()) {
    for (const it of g.items) ids.push(it.id);
  }
  return ids;
}

function syncSelectPageBoxes() {
  const isArena = S.area === 'arena';
  const lbl = $('col-select-all-label');
  if (lbl) lbl.hidden = isArena || S.colSubTab !== 'inventory';
  const ids = isArena ? [] : currentPageItemIds();
  const chosen = ids.filter((id) => S.selectedIds.has(id)).length;
  const all = ids.length > 0 && chosen === ids.length;
  const some = chosen > 0 && chosen < ids.length;
  for (const id of ['col-select-page', 'col-select-all']) {
    const el = $(id);
    if (!el) continue;
    el.checked = all;
    el.indeterminate = some;
    el.disabled = !ids.length;
  }
}

function toggleSelectPage(checked) {
  for (const id of currentPageItemIds()) {
    if (checked) S.selectedIds.add(id);
    else S.selectedIds.delete(id);
  }
  renderCollection();
}

function updateBulkBar() {
  const n = S.selectedIds.size;
  $('bulk-bar').hidden = (n === 0);
  if (n > 0) setCount($('bulk-count'), `${n} selected`);
  syncSelectPageBoxes();
}

function toggleSelectGroup(group, idx, shiftKey, checked) {
  if (shiftKey && S.lastClickedIdx != null) {
    const start = Math.min(S.lastClickedIdx, idx);
    const end = Math.max(S.lastClickedIdx, idx);
    for (let i = start; i <= end; i++) {
      const g = S.displayGroups[i];
      if (!g) continue;
      for (const it of g.items) {
        if (checked) S.selectedIds.add(it.id); else S.selectedIds.delete(it.id);
      }
    }
    renderCollection();
  } else {
    for (const it of group.items) {
      if (checked) S.selectedIds.add(it.id); else S.selectedIds.delete(it.id);
    }
  }
  S.lastClickedIdx = idx;
  updateBulkBar();
}

function toggleSelectSingle(id, checked) {
  if (checked) S.selectedIds.add(id); else S.selectedIds.delete(id);
  updateBulkBar();
}

function deckTagHtml(name, isArena = false) {
  return `<span class="mini-tag deck" data-deck-name="${esc(name)}" data-deck-kind="${isArena ? 'arena' : 'paper'}" title="Open deck: ${esc(name)}">${esc(name)}</span>`;
}

function wireDeckTagClicks(root) {
  if (!root) return;
  root.querySelectorAll('.mini-tag.deck[data-deck-name]').forEach((el) => {
    el.onclick = (ev) => {
      ev.stopPropagation();
      openDeckByName(el.dataset.deckName, el.dataset.deckKind || 'paper');
    };
  });
}

async function openDeckByName(deckName, kind = 'paper') {
  if (!deckName) return;
  if (!S.decks.length) {
    try {
      const res = await api('/api/decks');
      S.decks = res.decks || [];
    } catch (_) {}
  }
  const match = S.decks.find((d) => d.name === deckName && (d.kind || 'paper') === kind)
    || S.decks.find((d) => d.name === deckName);
  if (!match) {
    toast(`Deck "${deckName}" not found`, true);
    return;
  }
  if ($('modal-root') && $('modal-root').innerHTML) closeCardWindow();
  S.activeDeckId = match.id;
  switchTab('decks');
}

function renderCollection() {
  hideHoverPreview();
  const wrap = $('col-content');
  const pager = $('col-pager');
  const groups = S.displayGroups;
  if (!groups.length) {
    wrap.innerHTML = `<div class="empty-state">${S.allItems.length ? 'No cards match your current filters.' : 'Your collection is empty — scan a card or click <b>+ Quick Add</b>.'}</div>`;
    pager.hidden = true;
    updateBulkBar();
    return;
  }

  const totalPages = Math.max(1, Math.ceil(groups.length / S.pageSize));
  if (S.page > totalPages) S.page = totalPages;
  const start = (S.page - 1) * S.pageSize;
  const slice = groups.slice(start, start + S.pageSize);

  const isArena = S.area === 'arena';
  if (S.view === 'grid') {
    const grid = document.createElement('div');
    grid.className = 'card-grid';
    slice.forEach((g, localIdx) => {
      const it = g.rep;
      const absIdx = start + localIdx;
      const selCount = isArena ? 0 : g.items.filter((x) => S.selectedIds.has(x.id)).length;
      const allSel = !isArena && selCount === g.items.length;
      const someSel = !isArena && selCount > 0 && selCount < g.items.length;
      const tile = document.createElement('div');
      tile.className = 'card-tile' + (allSel || someSel ? ' selected' : '');
      const rar = (it.rarity || 'common').toLowerCase();
      const finBadge = !isArena && it.finish && it.finish !== 'regular'
        ? `<span class="pill foil">${esc(it.finish === 'surge' ? 'SURGE FOIL' : it.finish.toUpperCase())}</span>`
        : '<span></span>';
      const priceBadge = !isArena && g.price_usd != null ? `<span class="card-tile-price">${fmtMoney(g.price_usd)}</span>` : '';
      const artHtml = it.image_uri
        ? `<img src="${esc(it.image_uri)}" alt="${esc(it.card_name)}" loading="lazy">`
        : `<div class="art-fallback">${esc(it.card_name)}</div>`;
      const extraTags = [];
      if (!isArena && g.items.length > 1) {
        extraTags.push(`<span class="mini-tag grp-count" title="Click to inspect all ${g.items.length} locations / copies">${g.items.length} locs</span>`);
      }
      for (const dn of (g.decks || []).slice(0, 2)) extraTags.push(deckTagHtml(dn, isArena));
      if (g.decks && g.decks.length && g.free_quantity != null && g.free_quantity > 0) {
        extraTags.push(`<span class="mini-tag free" title="${g.free_quantity} spare ${g.free_quantity === 1 ? 'copy' : 'copies'} not needed by decks">${g.free_quantity} free</span>`);
      }
      if (!isArena && g.trades && g.trades.length) {
        extraTags.push(`<span class="mini-tag trade" title="Held in open trade: ${esc(g.trades.join(', '))}">Trade &times;${g.held_quantity || 1}</span>`);
      }
      if (!isArena && g.tags && g.tags.length) {
        for (const tg of g.tags.slice(0, 2)) extraTags.push(`<span class="mini-tag">#${esc(tg)}</span>`);
      }
      const condSub = isArena
        ? 'Arena'
        : (g.items.length > 1 ? `${g.items.length} entries` : esc(it.condition || ''));
      tile.innerHTML = `
        <div class="card-tile-art">
          ${isArena ? '' : `<div class="card-tile-check"><input type="checkbox" ${allSel ? 'checked' : ''}></div>`}
          <div class="card-tile-qty">&times;${g.quantity}</div>
          ${artHtml}
          <div class="card-tile-badges">${finBadge}${priceBadge}</div>
        </div>
        <div class="card-tile-meta">
          <div class="card-tile-name" title="${esc(it.card_name)}">${esc(it.card_name)}</div>
          <div class="card-tile-sub">
            <span><span class="rarity-dot rarity-${esc(rar)}"></span>${esc((it.set_code || '').toUpperCase())} #${esc(it.card_number || '')}</span>
            <span>${condSub}</span>
          </div>
          ${extraTags.length ? `<div class="card-tile-tags">${extraTags.join('')}</div>` : ''}
        </div>`;
      if (!isArena) {
        const cb = tile.querySelector('input[type="checkbox"]');
        cb.indeterminate = someSel;
        tile.querySelector('.card-tile-check').onclick = (ev) => ev.stopPropagation();
        cb.onclick = (ev) => {
          ev.stopPropagation();
          toggleSelectGroup(g, absIdx, ev.shiftKey, cb.checked);
          const nowSel = g.items.some((x) => S.selectedIds.has(x.id));
          cb.indeterminate = false;
          tile.classList.toggle('selected', nowSel);
        };
      }
      wireDeckTagClicks(tile);
      tile.dataset.item = itemKey(it);
      tile.onclick = () => openCardModal(g.items[0], tile.querySelector('.card-tile-art img') || tile, g.items);
      grid.appendChild(tile);
    });
    wrap.innerHTML = '';
    wrap.appendChild(grid);
  } else {
    const sortTh = (label, ascKey, descKey, defaultDir = 'asc', cls = '') => {
      const pAsc = S.sort === ascKey;
      const pDesc = S.sort === descKey;
      const sAsc = S.sort2 === ascKey;
      const sDesc = S.sort2 === descKey;
      const isP = pAsc || pDesc;
      const isS = !isP && (sAsc || sDesc);
      const arrow = (pAsc || sAsc) ? '▲' : ((pDesc || sDesc) ? '▼' : '⇅');
      const ind = S.sort2 ? (isP ? `1${arrow}` : (isS ? `2${arrow}` : '⇅')) : arrow;
      const classes = ['sortable', isP ? 'sorted' : (isS ? 'sorted-2' : ''), cls].filter(Boolean).join(' ');
      return `<th class="${classes}" data-sort-asc="${ascKey}" data-sort-desc="${descKey}" data-sort-def="${defaultDir}" title="Click to sort by ${esc(label)} · Shift+Click to add as 2nd sort">${esc(label)}<span class="sort-ind">${ind}</span></th>`;
    };
    const tblWrap = document.createElement('div');
    tblWrap.className = 'panel table-wrap';
    tblWrap.style.padding = '0.35rem 0.65rem';
    tblWrap.innerHTML = `<table class="data-table"><thead><tr>
      ${isArena ? '' : '<th style="width:28px"><input type="checkbox" id="col-select-page" style="accent-color:var(--accent)" title="Select or deselect all rows on this page"></th><th class="grp-arrow-col"></th>'}
      <th style="width:42px"></th>
      ${sortTh('Card', 'name', 'name_desc', 'asc')}
      ${sortTh('Mana', 'cmc', 'cmc_desc', 'asc')}
      ${sortTh('Set', 'set', 'set_desc', 'asc')}
      ${isArena ? '' : sortTh('Finish', 'finish', 'finish_desc', 'asc')}
      ${sortTh(isArena ? 'Arena Decks' : 'Decks', 'location', 'location_desc', 'asc')}
      ${sortTh('Qty', 'qty_asc', 'qty_desc', 'desc', 'num')}
      ${isArena ? '' : sortTh('Price', 'price_asc', 'price_desc', 'desc', 'num') + sortTh('Total', 'value_asc', 'value_desc', 'desc', 'num')}
    </tr></thead><tbody></tbody></table>`;
    tblWrap.querySelectorAll('th.sortable').forEach((th) => {
      th.onclick = (ev) => {
        const asc = th.dataset.sortAsc;
        const desc = th.dataset.sortDesc;
        const def = th.dataset.sortDef;
        const defKey = def === 'desc' ? desc : asc;
        if (ev.shiftKey) {
          if (S.sort === asc) S.sort = desc;
          else if (S.sort === desc) S.sort = asc;
          else if (S.sort2 === asc) S.sort2 = desc;
          else if (S.sort2 === desc) S.sort2 = asc;
          else S.sort2 = defKey;
        } else {
          if (S.sort === asc) S.sort = desc;
          else if (S.sort === desc) S.sort = asc;
          else S.sort = defKey;
          if (S.sort2 === asc || S.sort2 === desc) S.sort2 = '';
          else S.sort2 = '';
        }
        localStorage.setItem('cs_sort', S.sort);
        localStorage.setItem('cs_sort2', S.sort2);
        if ($('col-sort')) $('col-sort').value = S.sort;
        S.page = 1;
        applyFiltersAndRender();
      };
    });
    const tbody = tblWrap.querySelector('tbody');

    const syncParentRowState = (tr, g) => {
      const cb = tr.querySelector('input[type="checkbox"]');
      if (!cb) return;
      const cnt = g.items.filter((x) => S.selectedIds.has(x.id)).length;
      cb.checked = cnt === g.items.length;
      cb.indeterminate = cnt > 0 && cnt < g.items.length;
      tr.classList.toggle('selected', cnt > 0);
    };

    const buildSubRow = (sub, g, parentTr) => {
      const subSel = S.selectedIds.has(sub.id);
      const str = document.createElement('tr');
      str.className = 'grp-subrow' + (subSel ? ' selected' : '');
      str.dataset.item = itemKey(sub);
      str.dataset.groupKey = g.key;
      const subDecks = [
        ...(sub.decks || []).slice(0, 2).map((d) => deckTagHtml(d, false)),
        (sub.decks && sub.decks.length && sub.free_quantity != null && sub.free_quantity > 0)
          ? `<span class="mini-tag free" title="${sub.free_quantity} spare ${sub.free_quantity === 1 ? 'copy' : 'copies'} not needed by decks">${sub.free_quantity} free</span>`
          : '',
        (sub.trades && sub.trades.length) ? `<span class="mini-tag trade">Trade &times;${sub.held_quantity || 1}</span>` : '',
      ].filter(Boolean).join(' ');
      const subTags = (sub.tags || '').split(',').map((s) => s.trim()).filter(Boolean).slice(0, 2)
        .map((tg) => `<span class="mini-tag">#${esc(tg)}</span>`).join(' ');
      const subTotal = sub.price_usd != null ? fmtMoney(sub.price_usd * sub.quantity) : '—';
      str.innerHTML = `
        <td><input type="checkbox" ${subSel ? 'checked' : ''} style="accent-color:var(--accent)"></td>
        <td class="grp-arrow-col"></td>
        <td colspan="5">
          <div class="grp-sub-indent">
            <span class="grp-sub-loc">${esc(sub.location || '(No location)')}</span>
            <span class="muted" style="font-size:0.78rem">${esc(sub.condition || 'Near Mint')}</span>
            ${subTags}
          </div>
        </td>
        <td>${subDecks || '<span class="muted">—</span>'}</td>
        <td class="num">
          <div class="qty-stepper">
            <button class="q-dec" title="Decrease">−</button>
            <span>${sub.quantity}</span>
            <button class="q-inc" title="Increase">+</button>
          </div>
        </td>
        <td class="num">${fmtMoney(sub.price_usd)}</td>
        <td class="num" style="color:var(--accent-ink);font-weight:700">${subTotal}</td>`;
      const scb = str.querySelector('input[type="checkbox"]');
      scb.onclick = (ev) => {
        ev.stopPropagation();
        toggleSelectSingle(sub.id, scb.checked);
        str.classList.toggle('selected', S.selectedIds.has(sub.id));
        syncParentRowState(parentTr, g);
      };
      str.querySelector('.q-dec').onclick = (ev) => { ev.stopPropagation(); stepQty(sub, -1); };
      str.querySelector('.q-inc').onclick = (ev) => { ev.stopPropagation(); stepQty(sub, +1); };
      wireDeckTagClicks(str);
      str.onclick = () => openCardModal(sub, parentTr.querySelector('img.thumb') || str, g.items);
      return str;
    };

    slice.forEach((g, localIdx) => {
      const it = g.rep;
      const absIdx = start + localIdx;
      const isMulti = !isArena && g.items.length > 1;
      const isExpanded = isMulti && S.expandedGroups.has(g.key);
      const selCount = isArena ? 0 : g.items.filter((x) => S.selectedIds.has(x.id)).length;
      const allSel = !isArena && selCount === g.items.length;
      const someSel = !isArena && selCount > 0 && selCount < g.items.length;
      const tr = document.createElement('tr');
      if (allSel || someSel) tr.className = 'selected';
      const rar = (it.rarity || 'common').toLowerCase();
      const thumb = it.image_uri ? `<img class="thumb" src="${esc(it.image_uri)}" loading="lazy">` : `<div class="thumb"></div>`;
      const fin = it.finish && it.finish !== 'regular'
        ? `<span class="pill foil">${esc(it.finish === 'surge' ? 'Surge Foil' : it.finish)}</span>`
        : `<span class="muted">regular</span>`;
      const deckBadges = [
        isMulti ? `<span class="mini-tag grp-count" title="Click to show or hide all ${g.items.length} locations / copies">${g.items.length} locs</span>` : '',
        ...(g.decks || []).slice(0, 2).map((d) => deckTagHtml(d, isArena)),
        (g.decks && g.decks.length && g.free_quantity != null && g.free_quantity > 0)
          ? `<span class="mini-tag free" title="${g.free_quantity} spare ${g.free_quantity === 1 ? 'copy' : 'copies'} not needed by decks">${g.free_quantity} free</span>`
          : '',
        (!isArena && g.trades && g.trades.length) ? `<span class="mini-tag trade">Trade &times;${g.held_quantity || 1}</span>` : '',
      ].filter(Boolean).join(' ');
      const total = g.totalValue != null ? fmtMoney(g.totalValue) : '—';
      const qtyCell = (isArena || isMulti)
        ? `<strong>${g.quantity}</strong>`
        : `<div class="qty-stepper">
            <button class="q-dec" title="Decrease">−</button>
            <span>${it.quantity}</span>
            <button class="q-inc" title="Increase">+</button>
          </div>`;
      tr.innerHTML = `
        ${isArena ? '' : `<td><input type="checkbox" ${allSel ? 'checked' : ''} style="accent-color:var(--accent)"></td><td class="grp-arrow-col">${isMulti ? `<button type="button" class="grp-toggle ${isExpanded ? 'open' : ''}" title="${isExpanded ? 'Hide locations' : 'Show ' + g.items.length + ' locations / copies'}">▸</button>` : ''}</td>`}
        <td>${thumb}</td>
        <td>
          <div style="font-weight:700;color:var(--text-strong)">${esc(it.card_name)}</div>
          <div class="muted" style="font-size:0.76rem">${esc(it.type_line || '')}</div>
        </td>
        <td style="white-space:nowrap">${renderManaCost(it.mana_cost)}</td>
        <td style="white-space:nowrap"><span class="rarity-dot rarity-${esc(rar)}"></span><strong>${esc((it.set_code || '').toUpperCase())}</strong> <span class="muted">#${esc(it.card_number || '')}</span></td>
        ${isArena ? '' : `<td>${fin}</td>`}
        <td>${deckBadges || '<span class="muted">—</span>'}</td>
        <td class="num">${qtyCell}</td>
        ${isArena ? '' : `<td class="num">${fmtMoney(g.price_usd)}</td><td class="num" style="color:var(--accent-ink);font-weight:700">${total}</td>`}`;

      if (!isArena) {
        const cb = tr.querySelector('input[type="checkbox"]');
        cb.indeterminate = someSel;
        cb.onclick = (ev) => {
          ev.stopPropagation();
          toggleSelectGroup(g, absIdx, ev.shiftKey, cb.checked);
          syncParentRowState(tr, g);
          // Also sync any currently visible sub-rows for this group
          let next = tr.nextElementSibling;
          while (next && next.classList.contains('grp-subrow') && next.dataset.groupKey === g.key) {
            const scb = next.querySelector('input[type="checkbox"]');
            if (scb) scb.checked = cb.checked;
            next.classList.toggle('selected', cb.checked);
            next = next.nextElementSibling;
          }
        };
        if (!isMulti) {
          tr.querySelector('.q-dec').onclick = (ev) => { ev.stopPropagation(); stepQty(g.items[0], -1); };
          tr.querySelector('.q-inc').onclick = (ev) => { ev.stopPropagation(); stepQty(g.items[0], +1); };
        }
      }

      const toggleExpand = (ev) => {
        ev.stopPropagation();
        const btn = tr.querySelector('.grp-toggle');
        if (S.expandedGroups.has(g.key)) {
          S.expandedGroups.delete(g.key);
          if (btn) { btn.classList.remove('open'); btn.title = `Show ${g.items.length} locations / copies`; }
          let next = tr.nextElementSibling;
          while (next && next.classList.contains('grp-subrow') && next.dataset.groupKey === g.key) {
            const rm = next;
            next = next.nextElementSibling;
            rm.remove();
          }
        } else {
          S.expandedGroups.add(g.key);
          if (btn) { btn.classList.add('open'); btn.title = 'Hide locations'; }
          let anchor = tr;
          for (const sub of g.items) {
            const str = buildSubRow(sub, g, tr);
            anchor.insertAdjacentElement('afterend', str);
            anchor = str;
          }
        }
      };
      if (isMulti) {
        const btn = tr.querySelector('.grp-toggle');
        if (btn) btn.onclick = toggleExpand;
        const pill = tr.querySelector('.mini-tag.grp-count');
        if (pill) pill.onclick = toggleExpand;
      }

      wireDeckTagClicks(tr);
      hoverPicture(tr.querySelector('img.thumb'), it.image_uri);
      tr.dataset.item = itemKey(it);
      tr.onclick = () => openCardModal(g.items[0], tr.querySelector('img.thumb') || tr, g.items);
      tbody.appendChild(tr);

      if (isExpanded) {
        for (const sub of g.items) {
          tbody.appendChild(buildSubRow(sub, g, tr));
        }
      }
    });
    wrap.innerHTML = '';
    wrap.appendChild(tblWrap);
    const hdrCb = $('col-select-page');
    if (hdrCb) hdrCb.onchange = () => toggleSelectPage(hdrCb.checked);
  }

  pager.hidden = totalPages <= 1;
  $('pg-text').textContent = `Page ${S.page} of ${totalPages} (${start + 1}–${Math.min(start + slice.length, groups.length)} of ${groups.length.toLocaleString()})`;
  $('pg-first').disabled = $('pg-prev').disabled = (S.page <= 1);
  $('pg-next').disabled = $('pg-last').disabled = (S.page >= totalPages);
  updateBulkBar();
}

// − / + in the Collection's list: the new count at once, the server after (in order); refused: put back
let qtyQueue = Promise.resolve();
function stepQty(it, delta) {
  const before = it.quantity || 1;
  const next = before + delta;
  if (next <= 0) {
    queueUndoDelete([it]);
    return;
  }
  // The count the server has: what a refused click goes back to (clicks waiting don't change it)
  if (!it._qtyWaiting) it._qtyServer = before;
  it._qtyWaiting = (it._qtyWaiting || 0) + 1;
  it.quantity = next;
  const n = document.querySelector(`#col-content tr[data-item="${CSS.escape(itemKey(it))}"] .qty-stepper span`);
  if (n) n.textContent = String(next);
  const seq = it._qtySeq = (it._qtySeq || 0) + 1;
  qtyQueue = qtyQueue.then(async () => {
    try {
      const res = await api('/api/collection/' + it.id, { method: 'PATCH', body: JSON.stringify({ quantity_delta: delta }) });
      it._qtyWaiting -= 1;
      it._qtyServer = res.item ? res.item.quantity : next;
      if (seq !== it._qtySeq) return; // a later click is on its way
      Object.assign(it, res.item);
    } catch (e) {
      it._qtyWaiting -= 1;
      toast(e.message, true);
      it.quantity = it._qtyServer;
      if (seq !== it._qtySeq) return;
    }
    rebuildFilterDropdowns();
    applyFiltersAndRender();
    const targetRow = document.querySelector(`#col-content tr.grp-subrow[data-item="${CSS.escape(itemKey(it))}"]`)
      || document.querySelector(`#col-content tr[data-item="${CSS.escape(itemKey(it))}"]`);
    pulse(targetRow, 'row');
  });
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
    const ci = itemColorIdentity(it);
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
      div.dataset.item = itemKey(it);
      div.onclick = () => openCardModal(it, div.querySelector('.card-tile-art img') || div);
      topWrap.appendChild(div);
    });
  }
}

/* ---- Card Detail & Edit Modal (with Flip + Switch Printing) ---- */
// The card window grows out of the card clicked and shrinks back into it (expand the same element).
// Where it came from is found again by the item's key on close: the list may have been drawn again
let cardWindowFrom = null;
function itemKey(it) { return String(it.id ?? it.card_id ?? it.card_name ?? ''); }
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
function growCardWindow() {
  const bg = $('modal-bg');
  const box = bg && bg.querySelector('.modal');
  if (!box || REDUCED_MOTION.matches) return;
  bg.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 180 });
  zoomBetween(box, cardWindowFrom && cardWindowFrom.rect);
}
function cardWindowOriginEl(key) {
  return [...document.querySelectorAll(`[data-item="${CSS.escape(key)}"]`)].find((e) => e.offsetParent !== null) || null;
}
function cardWindowOrigin() {
  if (!cardWindowFrom) return null;
  const hit = cardWindowOriginEl(cardWindowFrom.key);
  if (!hit) return null;
  const img = hit.querySelector('.card-tile-art img, img.thumb') || hit;
  const r = img.getBoundingClientRect();
  return r.bottom > 0 && r.top < innerHeight ? r : null;
}
// changed: the card was edited - its tile or row pulses once the window is back in it
function closeCardWindow(changed = false) {
  const root = $('modal-root');
  const bg = $('modal-bg');
  modalItem = null;
  const box = bg && bg.querySelector('.modal');
  const from = cardWindowOrigin();
  const key = cardWindowFrom && cardWindowFrom.key;
  cardWindowFrom = null;
  let finished = false;
  const done = () => {
    if (finished) return;
    finished = true;
    if (bg && root.contains(bg)) root.innerHTML = '';
    if (changed && key) { const el = cardWindowOriginEl(key); pulse(el, el && el.tagName === 'TR' ? 'row' : 'ring'); }
  };
  if (!box || REDUCED_MOTION.matches) { done(); return; }
  bg.style.pointerEvents = 'none';
  bg.animate([{ opacity: 1 }, { opacity: 0 }], { duration: 180, fill: 'forwards' });
  const a = from ? zoomBetween(box, from, true) : box.animate([{ opacity: 1, transform: 'none' }, { opacity: 0, transform: 'scale(0.96)' }], { duration: 150, fill: 'forwards' });
  if (a) a.onfinish = done; else done();
  setTimeout(done, 400);
}
let modalItem = null;
let modalShowingBack = false;

// The card window's picture: your scan (one of the entry's scans; a click shows the next) or the
// printing's own picture. The scan is the default for a scanned entry: the copy you really have
let modalScans = [];
let modalScanIndex = 0;
function showModalArt(view) {
  const scanImg = $('m-scan-img');
  if (!scanImg) return;
  const showScan = view === 'scan' && modalScans.length > 0;
  if (showScan) {
    scanImg.src = `/api/collection/captures/${encodeURIComponent(modalScans[modalScanIndex])}`;
    $('m-scan-cap').textContent = modalScans.length > 1
      ? `Your scan ${modalScanIndex + 1} of ${modalScans.length} — click for the next` : 'Your scan';
  }
  scanImg.hidden = !showScan;
  scanImg.classList.toggle('is-clickable', modalScans.length > 1);
  $('m-scan-cap').hidden = !showScan;
  $('m-art').hidden = showScan || !$('m-art').getAttribute('src');
  if ($('m-flip')) $('m-flip').hidden = showScan;
  if ($('m-views')) $('m-views').querySelectorAll('button').forEach((b) => b.classList.toggle('active', b.dataset.view === (showScan ? 'scan' : 'card')));
}

async function openCardModal(it, origin = null, groupItems = null, skipZoom = false) {
  hideHoverPreview();
  if (!skipZoom) {
    cardWindowFrom = { key: itemKey(it), rect: origin ? origin.getBoundingClientRect() : null };
  }
  modalItem = it;
  modalScans = [];
  modalScanIndex = 0;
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
              ${it.decks && it.decks.length ? `<div class="row" style="margin:0.5rem 0"><span class="muted">In Arena decks:</span> ${it.decks.map((d) => deckTagHtml(d, true)).join('')}</div>` : ''}
              ${arenaDecks.length ? `<div class="row" style="margin-top:0.9rem"><select id="m-deck">${deckOpts}</select><button class="sm primary" id="m-add-deck">+ Add to Arena Deck</button></div>` : ''}
              <p class="muted" style="margin-top:0.9rem">MTG Arena cards are read-only here — re-import from Arena to update counts.</p>
            </div>
          </div>
        </div>
      </div>`;
    const close = () => closeCardWindow();
    growCardWindow();
    wireDeckTagClicks(root);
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
  // Collect sibling entries of this exact printing & finish so the modal shows one tab per location/copy
  let copies = Array.isArray(groupItems) && groupItems.length ? groupItems : null;
  if (!copies) {
    const gk = colGroupKey(it);
    const matches = S.allItems.filter((x) => colGroupKey(x) === gk);
    copies = matches.length > 1 ? sortGroupCopies(matches) : [it];
  } else {
    copies = sortGroupCopies(copies);
  }
  const totalCopies = copies.reduce((a, x) => a + (x.quantity || 0), 0);
  const copyTabsHtml = copies.length > 1 ? `
    <div class="modal-copy-tabs" id="m-copy-tabs">
      <div class="modal-copy-tabs-list">
        ${copies.map((c) => `
          <button type="button" class="copy-tab ${c.id === it.id ? 'active' : ''}" data-copy-id="${c.id}">
            <span class="copy-tab-loc">${esc(c.location || 'No location')}</span>
            <span class="copy-tab-meta">${esc(shortCond(c.condition))} &middot; &times;${c.quantity}</span>
          </button>`).join('')}
      </div>
      <div class="modal-copy-summary muted">${copies.length} locations/entries &middot; ${totalCopies} copies total</div>
    </div>` : '';
  root.innerHTML = `
    <div class="modal-backdrop" id="modal-bg">
      <div class="modal">
        <div class="modal-hdr">
          <h2>${esc(it.card_name)} ${renderManaCost(it.mana_cost)}</h2>
          <button class="ghost" id="m-close">&times; Close</button>
        </div>
        ${copyTabsHtml}
        <div class="card-modal-grid">
          <div class="card-modal-art">
            <div class="seg art-views" id="m-views" hidden>
              <button class="sm active" data-view="scan" title="The photo the scanner took of your copy">Your scan</button>
              <button class="sm" data-view="card" title="The printing's picture (Scryfall)">Card picture</button>
            </div>
            <img id="m-scan-img" class="scan-photo" alt="Your scan of this card" hidden>
            <div class="muted art-caption" id="m-scan-cap" hidden></div>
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
            ${it.decks && it.decks.length ? `<div class="row" style="margin:0.5rem 0"><span class="muted">In decks:</span> ${it.decks.map((d) => deckTagHtml(d, false)).join('')}${it.free_quantity != null && it.free_quantity > 0 ? `<span class="mini-tag free">${it.free_quantity} free</span>` : ''}</div>` : ''}
            ${it.trades && it.trades.length ? `<div class="row" style="margin:0.4rem 0"><span class="muted">Open trade hold (&times;${it.held_quantity || 1}):</span> ${it.trades.map((t) => `<span class="mini-tag trade">${esc(t)}</span>`).join('')}</div>` : ''}
            ${it.buylist_usd != null ? `<div class="muted" style="font-size:0.8rem;margin:0.3rem 0">Card Kingdom Buylist: <strong style="color:var(--accent-ink)">${fmtMoney(it.buylist_usd, '$')}</strong> / copy</div>` : ''}

            <div class="form-grid" style="margin-top:0.75rem">
              <div class="field"><label>Quantity</label><input type="number" id="m-qty" min="1" value="${it.quantity}"></div>
              <div class="field"><label>Condition</label>
                <select id="m-cond">${['Near Mint', 'Lightly Played', 'Moderately Played', 'Heavily Played', 'Damaged'].map((c) => `<option ${it.condition === c ? 'selected' : ''}>${c}</option>`).join('')}</select>
              </div>
              <div class="field"><label>Finish</label>
                <select id="m-finish">${[['regular', 'Regular'], ['foil', 'Foil'], ['surge', 'Surge Foil'], ['etched', 'Etched']].map(([f, lbl]) => `<option value="${f}" ${it.finish === f ? 'selected' : ''}>${lbl}</option>`).join('')}</select>
              </div>
              <div class="field"><label>Location</label><input id="m-loc" value="${esc(it.location || '')}" placeholder="Binder, box..."></div>
              <div class="field"><label>Tags</label><input id="m-tags" value="${esc(it.tags || '')}" placeholder="trade, staple..."></div>
              <div class="field"><label>Price Override ($)</label><input type="number" step="0.01" id="m-price" value="${it.price_usd != null ? it.price_usd : ''}"></div>
              ${S.area === 'paper' && it.quantity > 1 ? `<div class="field"><label>Copies to change</label><input type="number" id="m-split" min="1" max="${it.quantity}" value="${it.quantity}" title="A new condition, finish, location or printing applies to this many copies; the rest stay as they are"></div>` : ''}
            </div>

            <div id="m-scan" class="entry-scan" hidden></div>

            <div class="row" style="margin-top:0.9rem">
              <button class="primary" id="m-save">Save Changes</button>
              <button class="sm" id="m-trade">Set Aside for Trade</button>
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

  const close = (changed) => closeCardWindow(changed === true);
  if (!skipZoom) growCardWindow();
  wireDeckTagClicks(root);
  if (copies.length > 1) {
    root.querySelectorAll('.copy-tab[data-copy-id]').forEach((btn) => {
      btn.onclick = () => {
        const cid = Number(btn.dataset.copyId);
        const target = copies.find((c) => c.id === cid);
        if (target && target.id !== it.id) openCardModal(target, null, copies, true);
      };
    });
  }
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
      };
      // The price only when it was edited: a new finish or printing otherwise takes its own
      const shownPrice = it.price_usd != null ? String(it.price_usd) : '';
      if (pVal !== shownPrice) body.price_usd = pVal === '' ? null : Number(pVal);
      const split = $('m-split') ? Number($('m-split').value) : it.quantity;
      if (split < it.quantity) {
        if (body.quantity !== it.quantity) { toast('Change the quantity and move copies in two steps', true); return; }
        body.split_quantity = split;
      }
      const res = await api('/api/collection/' + it.id, { method: 'PATCH', body: JSON.stringify(body) });
      if (res.item && res.item.id === it.id && !body.split_quantity) {
        Object.assign(it, res.item);
        rebuildFilterDropdowns();
        applyFiltersAndRender();
      } else {
        // Copies moved to another entry (split or merged): the list changed shape
        await loadCollection(true);
      }
      toast(body.split_quantity ? `${split} of ${it.quantity} copies changed` : (res.item && res.item.id !== it.id ? 'Merged with the matching entry' : 'Saved changes'));
      close(true);
    } catch (e) { toast(e.message, true); }
  };

  $('m-trade').onclick = async () => {
    close();
    await promptAddToTrade([it.id]);
  };

  // The entry's scans (newest first): shown in place of the card's picture, the switch above
  // it goes between them; "this copy is the wrong card / printing" sends the scan shown back
  // (paper only: an Arena entry's id is of the Arena collection, never scanned)
  if (S.area === 'paper') api(`/api/collection/${it.id}/scans`).then((res) => {
    const scans = res.scans || [];
    if (!scans.length || modalItem !== it || !$('m-scan')) return;
    modalScans = scans;
    modalScanIndex = 0;
    $('m-views').hidden = false;
    $('m-views').querySelectorAll('button').forEach((b) => { b.onclick = () => showModalArt(b.dataset.view); });
    $('m-scan-img').onclick = () => {
      if (modalScans.length < 2) return;
      modalScanIndex = (modalScanIndex + 1) % modalScans.length;
      showModalArt('scan');
    };
    const box = $('m-scan');
    box.hidden = false;
    box.innerHTML = `
      <div class="muted" style="font-size:0.8rem">Is your scan a different card or printing?</div>
      <button class="sm" id="m-to-review" title="The wrong card or printing: one copy leaves this entry and waits in the review queue with the scan shown">Send Back to Review</button>`;
    $('m-to-review').onclick = async () => {
      try {
        const file = modalScans[modalScanIndex];
        const sent = await api(`/api/collection/${it.id}/to-review`, { method: 'POST', body: JSON.stringify({ capture: file }) });
        toast(sent.message || 'Sent back to review');
        close();
        await loadCollection(true);
      } catch (e) { toast(e.message, true); }
    };
    showModalArt('scan');
  }).catch(() => {});

  $('m-del').onclick = async () => {
    if (it.held_quantity > 0) {
      toast(`Held in open trade (${(it.trades || []).join(', ')}) — cancel or reduce the trade first`, true);
      return;
    }
    close();
    queueUndoDelete([it]);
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
          if (c.image_uri) { $('m-art').src = c.image_uri; showModalArt('card'); }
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
          <select id="qa-finish"><option value="regular">Regular</option><option value="foil">Foil</option><option value="surge">Surge Foil</option><option value="etched">Etched</option></select>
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
        <div class="row" style="margin-bottom:0.85rem;flex-wrap:wrap">
          <button class="primary" id="bk-create">Create Snapshot Now</button>
          <button id="bk-upload-btn">Upload &amp; Restore…</button>
          <input type="file" id="bk-upload-input" accept=".zip,.db,.sqlite,.sqlite3" hidden>
          <span class="muted">Your collection, decks, trades, scanned cards, Arena collection and capture photos. A backup downloaded here (.zip, or an older .db) restores on any server.</span>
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
    el.innerHTML = res.backups.map((b) => {
      const kb = ((b.bytes ?? b.size_bytes ?? 0) / 1024).toFixed(1);
      const counts = b.cards != null ? ` · ${b.cards.toLocaleString()} cards, ${b.decks || 0} decks` : '';
      const arena = b.arena != null ? ` · ${b.arena.toLocaleString()} Arena` : '';
      const photos = b.photos ? ` · ${b.photos.toLocaleString()} photos` : '';
      const kind = b.kind === 'automatic' ? ' · before a restore' : b.kind === 'scheduled' ? ' · scheduled' : '';
      const old = b.format === 1 ? ' · collection only (older backup)' : '';
      return `
      <div class="row-between" style="padding:0.55rem 0;border-bottom:1px solid var(--border)">
        <div style="min-width:0">
          <div style="font-weight:700">${esc(b.id)}</div>
          <div class="muted" style="font-size:0.78rem">${kb} KB${counts}${arena}${photos}${kind}${old}${b.note ? ` · ${esc(b.note)}` : ''}</div>
        </div>
        <div class="row">
          <a class="button sm" href="/api/backups/${encodeURIComponent(b.id)}/download" style="text-decoration:none;padding:0.28rem 0.55rem;border:1px solid var(--border);border-radius:6px;color:var(--text);font-size:0.78rem">Download</a>
          <button class="sm" data-restore="${esc(b.id)}">Restore</button>
          <button class="sm danger" data-del="${esc(b.id)}">Delete</button>
        </div>
      </div>`;
    }).join('');
    el.querySelectorAll('[data-restore]').forEach((btn) => {
      btn.onclick = async () => {
        if (!confirm(`Restore backup ${btn.dataset.restore}? What you have now is backed up first, so this can be undone.`)) return;
        try {
          const res = await api(`/api/backups/${encodeURIComponent(btn.dataset.restore)}/restore`, { method: 'POST' });
          toast(`Backup restored. What you had before is in the backup ${res.previous ? res.previous.id : ''}`);
          S.colLoaded = false;
          loadCollection(true);
          load();
        } catch (e) { toast(e.message, true); }
      };
    });
    el.querySelectorAll('[data-del]').forEach((btn) => {
      btn.onclick = async () => {
        try {
          await api(`/api/backups/${encodeURIComponent(btn.dataset.del)}`, { method: 'DELETE' });
          toast('Backup deleted');
          load();
        } catch (e) { toast(e.message, true); }
      };
    });
  };
  $('bk-create').onclick = async () => {
    try {
      await api('/api/backups', { method: 'POST', body: JSON.stringify({ note: 'Manual snapshot' }) });
      toast('Backup created');
      load();
    } catch (e) { toast(e.message, true); }
  };
  $('bk-upload-btn').onclick = () => $('bk-upload-input').click();
  $('bk-upload-input').onchange = async (ev) => {
    const file = ev.target.files[0];
    ev.target.value = '';
    if (!file) return;
    if (!confirm(`Restore the backup "${file.name}"? What you have now is backed up first, so this can be undone.`)) return;
    const fd = new FormData();
    fd.append('file', file, file.name);
    try {
      const res = await api('/api/backups/upload', { method: 'POST', body: fd });
      toast(`Restored ${res.cards.toLocaleString()} cards & ${res.decks} decks` + (res.arena != null ? `, ${res.arena.toLocaleString()} Arena cards` : '') + (res.photos ? `, ${res.photos.toLocaleString()} photos` : '') + ` from ${file.name}`);
      S.colLoaded = false;
      loadCollection(true);
      load();
    } catch (e) { toast(e.message, true); }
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

function syncColFilterInputs() {
  $('f-search').value = S.filters.text;
  $('f-not').checked = S.filters.not;
  $('f-not-in-deck').checked = S.filters.notInDeck;
  $('f-pmin').value = S.filters.priceMin;
  $('f-pmax').value = S.filters.priceMax;
  if ($('f-batch')) $('f-batch').value = S.filters.batch;
  document.querySelectorAll('#f-color-mode button').forEach((b) => {
    b.classList.toggle('active', b.dataset.mode === S.filters.colorMode);
  });
  updateBatchRemoveBtn();
  updateColorButtons();
}

$('f-clear').onclick = () => {
  S.filters = makeEmptyColFilters();
  S.filtersByArea[S.area] = S.filters;
  syncColFilterInputs();
  rebuildFilterDropdowns();
  S.page = 1;
  applyFiltersAndRender();
};

$('col-sort').value = S.sort;
$('col-sort').onchange = () => {
  S.sort = $('col-sort').value;
  S.sort2 = '';
  localStorage.setItem('cs_sort', S.sort);
  localStorage.setItem('cs_sort2', '');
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
    S.filtersByArea[S.area] = S.filters;
    S.area = btn.dataset.area;
    localStorage.setItem('cs_area', S.area);
    document.querySelectorAll('#col-area-switch button').forEach((b) => b.classList.toggle('active', b === btn));
    if (!S.filtersByArea[S.area]) S.filtersByArea[S.area] = makeEmptyColFilters();
    S.filters = S.filtersByArea[S.area];
    S.selectedIds.clear();
    S.colLoaded = false;
    S.page = 1;
    syncColFilterInputs();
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
    syncSelectPageBoxes();
    if (S.colSubTab === 'stats') renderCollectionStats(); else renderCollection();
  };
});

$('pg-first').onclick = () => { S.page = 1; renderCollection(); window.scrollTo(0, 0); };
$('pg-prev').onclick = () => { S.page = Math.max(1, S.page - 1); renderCollection(); window.scrollTo(0, 0); };
$('pg-next').onclick = () => { S.page += 1; renderCollection(); window.scrollTo(0, 0); };
$('pg-last').onclick = () => { S.page = Math.max(1, Math.ceil(S.displayGroups.length / S.pageSize)); renderCollection(); window.scrollTo(0, 0); };

$('btn-quick-add').onclick = () => openQuickAddModal();
if ($('btn-backups')) $('btn-backups').onclick = openBackupsModal;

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
if ($('col-select-all')) {
  $('col-select-all').onchange = () => toggleSelectPage($('col-select-all').checked);
}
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

$('bulk-loc').onclick = async () => {
  const n = S.selectedIds.size;
  if (!n) return;
  if (!S.decks.length) {
    try {
      const d = await api('/api/decks');
      S.decks = d.decks || [];
    } catch { /* ignore */ }
  }
  const locCounts = new Map();
  for (const it of S.allItems) {
    const loc = (it.location || '').trim();
    if (loc) locCounts.set(loc, (locCounts.get(loc) || 0) + (it.quantity || 1));
  }
  const deckKeys = deckLocationKeys();
  const cmp = (a, b) => a[0].localeCompare(b[0], undefined, { sensitivity: 'base', numeric: true });
  const regularLocs = [...locCounts.entries()].filter(([l]) => !deckKeys.has(l.toLowerCase())).sort(cmp);
  const deckMap = new Map();
  for (const [l, c] of locCounts.entries()) {
    if (deckKeys.has(l.toLowerCase())) deckMap.set(l.toLowerCase(), [l, c]);
  }
  for (const d of S.decks || []) {
    if (d.kind === 'arena') continue;
    const target = ((d.location || '').trim() || (d.name || '').trim());
    if (target && !deckMap.has(target.toLowerCase())) deckMap.set(target.toLowerCase(), [target, 0]);
  }
  const deckLocs = [...deckMap.values()].sort(cmp);
  const optHtml = [
    '<option value="">— Pick existing, or type a new location below —</option>',
    ...(regularLocs.length ? [
      `<optgroup label="Locations">${regularLocs.map(([l, c]) => `<option value="${esc(l)}">${esc(l)} (${c})</option>`).join('')}</optgroup>`,
    ] : []),
    ...(deckLocs.length ? [
      `<optgroup label="Decks">${deckLocs.map(([l, c]) => `<option value="${esc(l)}">${esc(l)}${c > 0 ? ` (${c})` : ''}</option>`).join('')}</optgroup>`,
    ] : []),
  ].join('');
  modalShell(`Move ${n} Selected ${n === 1 ? 'Entry' : 'Entries'} to Location`, `
    <div class="field" style="margin-bottom:0.75rem">
      <label>Choose Existing Location or Deck</label>
      <select id="bl-pick" style="width:100%">${optHtml}</select>
    </div>
    <div class="field">
      <label>Location Name (or type a new one)</label>
      <input id="bl-input" placeholder="e.g. Trade Binder, Box 3, Commander Staples..." style="width:100%">
    </div>
    <div class="row" style="margin-top:0.9rem;justify-content:space-between;align-items:center">
      <button type="button" class="ghost sm" id="bl-clear" title="Remove location from selected entries">Clear Location</button>
      <div class="row" style="gap:0.45rem">
        <button type="button" id="bl-cancel">Cancel</button>
        <button type="button" class="primary" id="bl-go">Move</button>
      </div>
    </div>`, false, false);
  const pick = $('bl-pick'), inp = $('bl-input');
  pick.onchange = () => {
    if (pick.value) inp.value = pick.value;
    inp.focus();
  };
  inp.oninput = () => {
    const v = inp.value.trim().toLowerCase();
    const match = [...pick.options].find((o) => o.value && o.value.toLowerCase() === v);
    pick.value = match ? match.value : '';
  };
  inp.focus();
  $('bl-cancel').onclick = closeModal;
  const moveTo = async (val) => {
    $('bl-go').disabled = true;
    $('bl-clear').disabled = true;
    closeModal();
    await runBulk('location', { value: val });
  };
  const submit = async () => {
    const val = inp.value.trim();
    if (!val) { inp.focus(); toast('Type a location name, pick one above, or click Clear Location', true); return; }
    await moveTo(val);
  };
  $('bl-go').onclick = submit;
  $('bl-clear').onclick = () => moveTo('');
  inp.onkeydown = (e) => { if (e.key === 'Enter') submit(); };
};

$('bulk-add-tag').onclick = () => {
  const n = S.selectedIds.size;
  if (!n) return;
  const tagCounts = new Map();
  for (const it of S.allItems) {
    if (!it.tags) continue;
    for (const tg of it.tags.split(',').map((s) => s.trim()).filter(Boolean)) {
      tagCounts.set(tg, (tagCounts.get(tg) || 0) + 1);
    }
  }
  const tags = [...tagCounts.entries()].sort((a, b) => a[0].localeCompare(b[0]));
  const opts = tags.map(([t, c]) => `<option value="${esc(t)}">${esc(t)} (${c})</option>`).join('');
  modalShell(`Add Tag to ${n} Selected ${n === 1 ? 'Entry' : 'Entries'}`, `
    <div class="field">
      <label>Tag</label>
      <select id="bt-pick" style="width:100%">
        ${opts}
        <option value="__new__">+ New tag…</option>
      </select>
      <input id="bt-custom" placeholder="Enter new tag" style="width:100%;margin-top:0.5rem" ${tags.length ? 'hidden' : ''}>
    </div>
    <div class="row" style="margin-top:0.85rem;justify-content:flex-end">
      <button type="button" id="bt-cancel">Cancel</button>
      <button type="button" class="primary" id="bt-go">Add Tag</button>
    </div>`, false, false);
  const pick = $('bt-pick'), custom = $('bt-custom');
  if (!tags.length) pick.value = '__new__';
  const sync = () => { const isNew = pick.value === '__new__'; custom.hidden = !isNew; if (isNew) custom.focus(); };
  pick.onchange = sync;
  sync();
  $('bt-cancel').onclick = closeModal;
  const submit = async () => {
    const val = pick.value === '__new__' ? custom.value.trim() : pick.value;
    if (!val) { custom.focus(); return; }
    closeModal();
    await runBulk('add_tag', { value: val });
  };
  $('bt-go').onclick = submit;
  custom.onkeydown = (e) => { if (e.key === 'Enter') submit(); };
};

$('bulk-rem-tag').onclick = () => {
  const n = S.selectedIds.size;
  if (!n) return;
  const selTags = new Map();
  for (const it of S.allItems) {
    if (!S.selectedIds.has(it.id) || !it.tags) continue;
    for (const tg of it.tags.split(',').map((s) => s.trim()).filter(Boolean)) {
      selTags.set(tg, (selTags.get(tg) || 0) + 1);
    }
  }
  const tags = [...selTags.entries()].sort((a, b) => a[0].localeCompare(b[0]));
  if (!tags.length) { toast('None of the selected cards have tags', true); return; }
  modalShell(`Remove Tag from ${n} Selected ${n === 1 ? 'Entry' : 'Entries'}`, `
    <div class="field">
      <label>Tag to remove</label>
      <select id="btr-pick" style="width:100%">
        ${tags.map(([t, c]) => `<option value="${esc(t)}">${esc(t)} (${c})</option>`).join('')}
      </select>
    </div>
    <div class="row" style="margin-top:0.85rem;justify-content:flex-end">
      <button type="button" id="btr-cancel">Cancel</button>
      <button type="button" class="primary" id="btr-go">Remove Tag</button>
    </div>`, false, false);
  $('btr-cancel').onclick = closeModal;
  $('btr-go').onclick = async () => {
    const val = $('btr-pick').value;
    closeModal();
    if (val) await runBulk('remove_tag', { value: val });
  };
};

$('bulk-cond').onclick = () => {
  const n = S.selectedIds.size;
  if (!n) return;
  const conds = ['Near Mint', 'Lightly Played', 'Moderately Played', 'Heavily Played', 'Damaged'];
  modalShell(`Set Condition for ${n} Selected ${n === 1 ? 'Entry' : 'Entries'}`, `
    <div class="field">
      <label>Condition</label>
      <select id="bc-pick" style="width:100%">
        ${conds.map((c) => `<option value="${esc(c)}">${esc(c)}</option>`).join('')}
      </select>
    </div>
    <div class="row" style="margin-top:0.85rem;justify-content:flex-end">
      <button type="button" id="bc-cancel">Cancel</button>
      <button type="button" class="primary" id="bc-go">Update Condition</button>
    </div>`, false, false);
  $('bc-cancel').onclick = closeModal;
  $('bc-go').onclick = async () => {
    const val = $('bc-pick').value;
    closeModal();
    if (val) await runBulk('condition', { value: val });
  };
};

$('bulk-deck').onclick = () => {
  const n = S.selectedIds.size;
  if (!n) return;
  if (!S.decks.length) { toast('Create a deck first on the Decks tab', true); return; }
  modalShell(`Add ${n} Selected ${n === 1 ? 'Entry' : 'Entries'} to Deck`, `
    <div class="field">
      <label>Deck</label>
      <select id="bd-pick" style="width:100%">
        ${S.decks.map((d) => `<option value="${d.id}">${esc(d.name)}${d.format ? ` (${esc(d.format)})` : ''}</option>`).join('')}
      </select>
    </div>
    <div class="row" style="margin-top:0.85rem;justify-content:flex-end">
      <button type="button" id="bd-cancel">Cancel</button>
      <button type="button" class="primary" id="bd-go">Add to Deck</button>
    </div>`, false, false);
  $('bd-cancel').onclick = closeModal;
  $('bd-go').onclick = async () => {
    const id = Number($('bd-pick').value);
    closeModal();
    if (id) await runBulk('add_to_deck', { deck_id: id });
  };
};
$('bulk-trade').onclick = () => {
  const ids = [...S.selectedIds];
  if (ids.length) promptAddToTrade(ids);
};
$('bulk-del').onclick = () => {
  const ids = [...S.selectedIds];
  if (!ids.length) return;
  const items = S.allItems.filter((x) => S.selectedIds.has(x.id));
  const held = items.filter((x) => x.held_quantity > 0);
  if (held.length) {
    toast(`${held[0].card_name} is held in an open trade — cancel or reduce the trade first`, true);
    return;
  }
  S.selectedIds.clear();
  queueUndoDelete(items);
};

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
    if (S.colLoaded) rebuildFilterDropdowns();
    if (S.activeDeckId) openDeck(S.activeDeckId);
    else renderDeckGallery();
  } catch (e) {
    toast(e.message, true);
    if ($('deck-grid').querySelector('.skeleton')) $('deck-grid').innerHTML = `<div class="empty-state">Failed to load your decks: ${esc(e.message)}</div>`;
  }
}

function ensureFormatOption(sel, rawFmt) {
  const val = (rawFmt || '').trim().toLowerCase();
  if (!sel || !val) return val;
  if (![...sel.options].some((o) => o.value === val)) {
    const opt = document.createElement('option');
    opt.value = val;
    opt.textContent = val.charAt(0).toUpperCase() + val.slice(1);
    sel.appendChild(opt);
  }
  return val;
}

function renderDeckGallery() {
  $('deck-gallery-view').hidden = false;
  $('deck-builder-view').hidden = true;
  const fmtSel = $('deck-filter-fmt');
  for (const d of S.decks) ensureFormatOption(fmtSel, d.format);
  const q = ($('deck-search').value || '').toLowerCase().trim();
  const fmt = fmtSel.value;
  const sort = $('deck-sort').value;

  let list = S.decks.filter((d) => {
    if (S.deckKind !== 'all' && d.kind !== S.deckKind) return false;
    if (fmt && (d.format || '').trim().toLowerCase() !== fmt) return false;
    if (q) {
      const hay = `${d.name} ${(d.commanders || []).join(' ')} ${d.format} ${d.location || ''}`.toLowerCase();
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
            ${d.location ? `<span class="pill muted" title="Linked box / location">${esc(d.location)}</span>` : ''}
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

function saveDeckFilters(kind) {
  S.deckFiltersByKind[kind] = {
    search: $('deck-search').value,
    fmt: $('deck-filter-fmt').value,
    sort: $('deck-sort').value,
  };
}

function restoreDeckFilters(kind) {
  const f = S.deckFiltersByKind[kind] || { search: '', fmt: '', sort: 'changed' };
  $('deck-search').value = f.search || '';
  if (f.fmt) ensureFormatOption($('deck-filter-fmt'), f.fmt);
  $('deck-filter-fmt').value = f.fmt || '';
  $('deck-sort').value = f.sort || 'changed';
}

document.querySelectorAll('#deck-kind-switch button').forEach((btn) => {
  btn.classList.toggle('active', btn.dataset.kind === S.deckKind);
  btn.onclick = () => {
    if (S.deckKind === btn.dataset.kind) return;
    saveDeckFilters(S.deckKind);
    S.deckKind = btn.dataset.kind;
    localStorage.setItem('cs_deckkind', S.deckKind);
    document.querySelectorAll('#deck-kind-switch button').forEach((b) => b.classList.toggle('active', b === btn));
    restoreDeckFilters(S.deckKind);
    renderDeckGallery();
  };
});

$('deck-search').oninput = () => { saveDeckFilters(S.deckKind); renderDeckGallery(); };
$('deck-filter-fmt').onchange = () => { saveDeckFilters(S.deckKind); renderDeckGallery(); };
$('deck-sort').onchange = () => { saveDeckFilters(S.deckKind); renderDeckGallery(); };

$('btn-new-deck').onclick = () => {
  const kindDefault = S.deckKind === 'arena' ? 'arena' : 'paper';
  const fmtOpts = [...$('db-format').options].map((o) => `<option value="${esc(o.value)}">${esc(o.textContent)}</option>`).join('');
  modalShell('New Deck', `
    <div class="field">
      <label>Deck name</label>
      <input id="nd-name" placeholder="Enter deck name" style="width:100%">
    </div>
    <div class="row" style="gap:0.75rem;margin-top:0.5rem">
      <div class="field" style="flex:1">
        <label>Collection</label>
        <select id="nd-kind" style="width:100%">
          <option value="paper" ${kindDefault === 'paper' ? 'selected' : ''}>Physical</option>
          <option value="arena" ${kindDefault === 'arena' ? 'selected' : ''}>MTG Arena</option>
        </select>
      </div>
      <div class="field" style="flex:1">
        <label>Format</label>
        <select id="nd-fmt" style="width:100%">${fmtOpts}</select>
      </div>
    </div>
    <div class="row" style="justify-content:flex-end;margin-top:0.75rem">
      <button type="button" id="nd-cancel">Cancel</button>
      <button type="button" class="primary" id="nd-go">Create Deck</button>
    </div>`, false, false);
  const nameEl = $('nd-name');
  const kindEl = $('nd-kind');
  const fmtEl = $('nd-fmt');
  fmtEl.value = kindDefault === 'arena' ? 'standard' : 'commander';
  kindEl.onchange = () => {
    if (kindEl.value === 'arena' && fmtEl.value === 'commander') fmtEl.value = 'brawl';
    else if (kindEl.value === 'paper' && fmtEl.value === 'brawl') fmtEl.value = 'commander';
  };
  nameEl.focus();
  $('nd-cancel').onclick = closeModal;
  const submit = async () => {
    const name = nameEl.value.trim();
    if (!name) { nameEl.focus(); return; }
    $('nd-go').disabled = true;
    try {
      const r = await api('/api/decks', {
        method: 'POST',
        body: JSON.stringify({ name, format: fmtEl.value, kind: kindEl.value }),
      });
      closeModal();
      toast(`Created "${r.deck.name}"`);
      await loadDecks();
      openDeck(r.deck.id);
    } catch (e) {
      $('nd-go').disabled = false;
      toast(e.message, true);
    }
  };
  $('nd-go').onclick = submit;
  nameEl.onkeydown = (e) => { if (e.key === 'Enter') submit(); };
};

// Another deck opening: its outline while it loads, never the last deck's cards under its name
function showDeckSkeleton() {
  $('deck-hero').style.backgroundImage = 'none';
  $('db-name').value = '';
  $('db-pips').innerHTML = '';
  $('db-totals').innerHTML = '<span class="skel skel-short"></span>';
  if ($('db-legality-btn')) $('db-legality-btn').hidden = true;
  if ($('db-legality-box')) $('db-legality-box').hidden = true;
  $('db-curve').innerHTML = '';
  $('db-cards').innerHTML = skeletonRows(10, 'Loading the deck');
}

async function openDeck(deckId) {
  const another = String(S.activeDeckDetail?.deck?.id) !== String(deckId);
  S.activeDeckId = deckId;
  $('deck-gallery-view').hidden = true;
  $('deck-builder-view').hidden = false;
  if (another) {
    S.activeDeckDetail = null;
    showDeckSkeleton();
  }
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
  const dbFmt = $('db-format');
  dbFmt.value = ensureFormatOption(dbFmt, d.format) || 'commander';
  const isArenaDeck = d.kind === 'arena';
  if ($('db-exact-set')) {
    $('db-exact-set').checked = !!d.exact_set;
    if ($('db-exact-set').parentElement) $('db-exact-set').parentElement.hidden = isArenaDeck;
  }
  if ($('db-location')) {
    $('db-location').hidden = isArenaDeck;
    $('db-location').value = d.location || '';
    const dl = $('db-location-list');
    if (dl && !isArenaDeck) {
      const locs = new Set();
      if (S.area === 'paper') {
        for (const it of S.allItems) {
          if (it.location && it.location.trim()) locs.add(it.location.trim());
        }
      }
      if (d.location && d.location.trim()) locs.add(d.location.trim());
      dl.innerHTML = [...locs].sort((a, b) => a.localeCompare(b)).map((l) => `<option value="${esc(l)}">`).join('');
    }
  }
  $('db-pips').innerHTML = renderColorPips(d.color_identity);
  const pct = d.card_count ? Math.round((d.owned_count / d.card_count) * 100) : 0;
  const otherHint = d.owned_other_printings_count > 0
    ? ` <span class="muted">(${d.owned_other_printings_count} in other ${d.location ? 'locations/printings' : 'printings'})</span>`
    : '';
  $('db-totals').innerHTML =
    `<strong>${d.card_count}</strong> cards &middot; <span class="owned-ok">${d.owned_count} owned (${pct}%)</span>` +
    (d.missing_count ? ` &middot; <span class="owned-miss">${d.missing_count} missing</span>${otherHint}` : '') +
    ` &middot; <strong style="color:var(--accent-ink)">${fmtMoney(det.total_value)}</strong>`;

  // Format Legality badge & expandable issue list
  const leg = det.legality;
  // The server names the format by its id: its label is the deck's format list's
  if (leg && !leg.format_label) leg.format_label = [...$('db-format').options].find((o) => o.value === leg.format)?.textContent || leg.format || 'this format';
  const legBtn = $('db-legality-btn');
  const legBox = $('db-legality-box');
  if (legBtn && legBox) {
    if (!leg) {
      legBtn.hidden = true;
      legBox.hidden = true;
    } else {
      legBtn.hidden = false;
      legBtn.className = 'sm ' + (!leg.legal ? 'legality-bad' : (leg.warnings?.length ? 'legality-warn' : 'legality-ok'));
      if (leg.legal && !(leg.warnings || []).length) {
        legBtn.textContent = `Legal (${leg.format_label}) ✓`;
      } else if (leg.legal) {
        legBtn.textContent = `Legal (${leg.warnings.length} note${leg.warnings.length === 1 ? '' : 's'})`;
      } else {
        legBtn.textContent = `${leg.issues.length} Legality Issue${leg.issues.length === 1 ? '' : 's'}`;
      }
      const issHtml = (leg.issues || []).length
        ? `<div style="color:#fca5a5;font-weight:700">Issues (${leg.format_label}):</div><ul>${leg.issues.map((i) => `<li>${esc(i)}</li>`).join('')}</ul>`
        : `<div style="color:var(--accent-ink);font-weight:700">Deck is legal for ${esc(leg.format_label)} (${leg.main_count} main${leg.commander_count ? ` + ${leg.commander_count} cmdr` : ''}${leg.side_count ? `, ${leg.side_count} side` : ''}).</div>`;
      const warnHtml = (leg.warnings || []).length
        ? `<div style="color:#fbbf24;font-weight:700;margin-top:0.35rem">Notes:</div><ul>${leg.warnings.map((w) => `<li>${esc(w)}</li>`).join('')}</ul>`
        : '';
      legBox.innerHTML = issHtml + warnHtml;
      legBox.hidden = leg.legal;
    }
  }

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

  // Order groups shortest-list first (keeping Commander first) so long lists like Creatures
  // sit in the bottom row instead of pushing shorter groups far down the page.
  const orderedGroups = [...groups.entries()].sort((a, b) => {
    if (a[0] === 'Commander' && b[0] !== 'Commander') return -1;
    if (b[0] === 'Commander' && a[0] !== 'Commander') return 1;
    return (a[1].length - b[1].length) || a[0].localeCompare(b[0]);
  });

  if (S.deckView === 'stacks') {
    const stacks = document.createElement('div');
    stacks.className = 'deck-stacks';
    for (const [grpName, list] of orderedGroups) {
      const col = document.createElement('div');
      col.className = 'stack-col';
      const total = list.reduce((a, c) => a + c.quantity, 0);
      col.innerHTML = `<div class="deck-group-hdr"><span>${esc(grpName)}</span><span>${total}</span></div><div class="stack-list"></div>`;
      const sl = col.querySelector('.stack-list');
      for (const c of list) {
        const sc = document.createElement('div');
        sc.className = 'stack-card';
        sc.innerHTML = `${c.image_uri ? `<img src="${esc(c.image_uri)}" loading="lazy">` : `<div style="padding:1rem;background:var(--card)">${esc(c.card_name)}</div>`}
          <div class="stack-card-badge"><button class="sc-dec" title="One copy less">−</button><span>&times;${c.quantity}${c.owned_quantity < c.quantity ? ' · Need ' + (c.quantity - c.owned_quantity) : ''}</span><button class="sc-inc" title="One copy more">+</button></div>`;
        if ((c.elsewhere || []).length) sc.title = 'Also in: ' + c.elsewhere.map((u) => `${u.deck} (${u.quantity})`).join(', ');
        sc.dataset.deckCard = c.id;
        // A click shows the card large (it used to remove a copy); − / + on its badge change the count
        const scImg = sc.querySelector('img');
        sc.onclick = () => { if (scImg) expandPicture(scImg, c.image_uri.replace('/normal/', '/large/')); };
        sc.querySelector('.sc-dec').onclick = (ev) => { ev.stopPropagation(); adjustDeckCard(c, -1); };
        sc.querySelector('.sc-inc').onclick = (ev) => { ev.stopPropagation(); adjustDeckCard(c, +1); };
        sl.appendChild(sc);
      }
      stacks.appendChild(col);
    }
    host.appendChild(stacks);
  } else {
    const cols = document.createElement('div');
    cols.className = 'deck-columns';
    for (const [grpName, list] of orderedGroups) {
      const box = document.createElement('div');
      box.className = 'deck-group';
      const total = list.reduce((a, c) => a + c.quantity, 0);
      box.innerHTML = `<div class="deck-group-hdr"><span>${esc(grpName)}</span><span>${total}</span></div>`;
      for (const c of list) {
        const miss = Math.max(0, c.quantity - c.owned_quantity);
        const row = document.createElement('div');
        row.className = 'deck-row';
        row.dataset.deckCard = c.id;
        row.innerHTML = `
          <div class="qty-stepper">
            <button class="dc-dec">−</button>
            <span>${c.quantity}</span>
            <button class="dc-inc">+</button>
          </div>
          <div class="deck-row-name" title="${esc(c.card_name)}"><span>${esc(c.card_name)}</span>${d.exact_set && c.set_code ? ` <span class="muted" style="font-size:0.75rem">${esc(c.set_code.toUpperCase())}${c.card_number ? ' #' + esc(c.card_number) : ''}</span>` : ''}${alsoInHtml(c)}</div>
          <span style="white-space:nowrap">${renderManaCost(c.mana_cost)}</span>
          <span class="${miss ? 'owned-miss' : 'owned-ok'}">${miss ? `Need ${miss}` : '✓'}</span>
          <span class="muted num" style="font-size:0.78rem">${c.price_usd != null ? fmtMoney(c.price_usd) : ''}</span>`;
        hoverPicture(row.querySelector('.deck-row-name > span'), c.image_uri);
        row.querySelector('.dc-dec').onclick = () => adjustDeckCard(c, -1);
        row.querySelector('.dc-inc').onclick = () => adjustDeckCard(c, +1);
        box.appendChild(row);
      }
      cols.appendChild(box);
    }
    host.appendChild(cols);
  }
}

/* The other decks (of this kind) that want a card: their copies are not free for this one */
function alsoInHtml(c) {
  const uses = c.elsewhere || [];
  if (!uses.length) return '';
  const names = uses.map((u) => `${u.deck} (${u.quantity})`).join(', ');
  return ` <span class="pill muted also-in" title="Also in: ${esc(names)}">also in ${uses.length === 1 ? esc(uses[0].deck) : uses.length + ' decks'}</span>`;
}

function closeModal() {
  const root = $('modal-root');
  if (root) root.innerHTML = '';
}

function modalShell(title, body, wide = false, showClose = true) {
  const root = $('modal-root');
  root.innerHTML = `
    <div class="modal-backdrop" id="modal-bg">
      <div class="modal ${wide ? '' : 'narrow'}">
        <div class="modal-hdr"><h2>${title}</h2>${showClose ? '<button class="ghost" id="m-close">&times; Close</button>' : ''}</div>
        ${body}
      </div>
    </div>`;
  const close = () => { root.innerHTML = ''; };
  if ($('m-close')) $('m-close').onclick = close;
  $('modal-bg').onclick = (ev) => { if (ev.target.id === 'modal-bg') close(); };
  return close;
}

function unknownNote(unknown) {
  return (unknown || []).length ? ` (${unknown.length} not in the card data, kept as written: ${unknown.slice(0, 5).join(', ')}${unknown.length > 5 ? '…' : ''})` : '';
}

/* A new deck from a public Moxfield / Archidekt deck */
async function deckFromUrl(url, kind) {
  const r = await api('/api/decks', { method: 'POST', body: JSON.stringify({ url, kind }) });
  toast(`Created "${r.deck.name}": ${r.added} cards${unknownNote(r.unknown)}`, (r.unknown || []).length > 0);
  $('modal-root').innerHTML = '';
  await loadDecks();
  openDeck(r.deck.id);
}

$('btn-deck-average').onclick = () => {
  modalShell('New Deck from EDHREC Average', `
    <p class="muted" style="margin-top:0">Import EDHREC's average Commander deck for any commander (plus optional partner).</p>
    <input id="avg-cmd1" style="width:100%" placeholder="Commander name (e.g. Atraxa, Praetors' Voice)">
    <input id="avg-cmd2" style="width:100%;margin-top:0.5rem" placeholder="Partner / Background (optional)">
    <div class="row" style="margin-top:0.75rem">
      <select id="avg-kind"><option value="paper">Paper deck</option><option value="arena" ${S.deckKind === 'arena' ? 'selected' : ''}>MTG Arena deck</option></select>
      <button class="primary" id="avg-go">Import Average Deck</button>
    </div>`);
  $('avg-cmd1').focus();
  $('avg-go').onclick = async () => {
    const c1 = $('avg-cmd1').value.trim();
    const c2 = $('avg-cmd2').value.trim();
    if (!c1) return;
    const cmds = c2 ? [c1, c2] : [c1];
    $('avg-go').disabled = true;
    try {
      const r = await api('/api/decks', { method: 'POST', body: JSON.stringify({ average: cmds, kind: $('avg-kind').value }) });
      closeModal();
      const unk = (r.unknown || []).length ? ` (${r.unknown.length} unrecognised)` : '';
      toast(`Imported "${r.deck.name}" (${r.added} cards)${unk}`);
      await loadDecks();
      openDeck(r.deck.id);
    } catch (e) {
      toast(e.message, true);
      $('avg-go').disabled = false;
    }
  };
};

$('btn-deck-url').onclick = () => {
  modalShell('New Deck from a URL', `
    <p class="muted" style="margin-top:0">The address of a public Moxfield or Archidekt deck. Its name and format come with it.</p>
    <input id="url-in" style="width:100%" placeholder="https://archidekt.com/decks/... or https://moxfield.com/decks/...">
    <div class="row" style="margin-top:0.75rem">
      <select id="url-kind"><option value="paper">Paper deck</option><option value="arena" ${S.deckKind === 'arena' ? 'selected' : ''}>MTG Arena deck</option></select>
      <button class="primary" id="url-go">Create Deck</button>
    </div>`);
  $('url-in').focus();
  $('url-go').onclick = async () => {
    const url = $('url-in').value.trim();
    if (!url) return;
    $('url-go').disabled = true;
    try { await deckFromUrl(url, $('url-kind').value); } catch (e) { toast(e.message, true); $('url-go').disabled = false; }
  };
};

/* EDHREC's cards for the deck's commander */
$('db-suggest').onclick = async () => {
  const det = S.activeDeckDetail;
  const paper = det.deck.kind !== 'arena';
  modalShell('Suggestions', `<div id="sg-body"><div class="muted">Asking EDHREC…</div>${skeletonRows(6, 'Asking EDHREC')}</div>`, true);
  let res;
  try { res = await api(`/api/decks/${S.activeDeckId}/suggestions`); } catch (e) { $('sg-body').textContent = e.message; return; }
  if (res.message) { $('sg-body').textContent = res.message; return; }
  const body = $('sg-body');
  body.className = '';
  body.innerHTML = `
    <div class="row-between" style="margin-bottom:0.5rem">
      <span class="muted">Played with this commander in ${res.decks.toLocaleString()} decks on <a href="${esc(res.url)}" target="_blank" rel="noopener">EDHREC</a>. The deck's own cards are left out.</span>
      <label class="chip-toggle"><input type="checkbox" id="sg-owned"><span>Owned only</span></label>
    </div>
    <div id="sg-list" class="suggest-list"></div>`;
  const draw = () => {
    const ownedOnly = $('sg-owned').checked;
    $('sg-list').innerHTML = res.categories.map((cat, ci) => {
      const cards = cat.cards.filter((c) => !ownedOnly || c.owned > 0);
      if (!cards.length) return '';
      return `<div class="suggest-cat"><div class="deck-group-hdr"><span>${esc(cat.title)}</span><span>${cards.length}</span></div>
        ${cards.map((c, i) => `
          <div class="deck-row suggest-row" data-cat="${ci}" data-i="${cat.cards.indexOf(c)}">
            <button class="sm sg-add" title="Add to the deck">+</button>
            <div class="deck-row-name" title="${esc(c.type_line)}"><span>${esc(c.name)}</span>${(c.elsewhere || []).length ? ` <span class="pill muted also-in" title="Also in: ${esc(c.elsewhere.join(', '))}">also in ${c.elsewhere.length === 1 ? esc(c.elsewhere[0]) : c.elsewhere.length + ' decks'}</span>` : ''}</div>
            <span class="muted num" title="Share of the commander's decks playing it · synergy">${c.inclusion}% · ${c.synergy > 0 ? '+' : ''}${c.synergy}</span>
            <span class="${c.owned ? 'owned-ok' : 'owned-miss'}">${c.owned ? `✓ ${c.owned}` : (paper ? (c.price_usd != null ? fmtMoney(c.price_usd) : 'buy') : esc(c.rarity || ''))}</span>
          </div>`).join('')}</div>`;
    }).join('') || '<div class="muted">Nothing owned among the suggestions.</div>';
    $('sg-list').querySelectorAll('.suggest-row').forEach((row) => {
      const c = res.categories[+row.dataset.cat].cards[+row.dataset.i];
      hoverPicture(row.querySelector('.deck-row-name > span'), c.image_uri);
      row.querySelector('.sg-add').onclick = async (ev) => {
        ev.target.disabled = true;
        try {
          const r = await api(`/api/decks/${S.activeDeckId}/cards`, { method: 'POST', body: JSON.stringify({ card_name: c.name, card_id: c.card_id, quantity: 1, board: 'main' }) });
          S.activeDeckDetail = r.detail;
          renderDeckBuilder();
          row.classList.add('added');
          toast(`Added ${c.name}`);
        } catch (e) { toast(e.message, true); ev.target.disabled = false; }
      };
    });
  };
  $('sg-owned').onchange = draw;
  draw();
};

/* Public decks with this commander, or of this format */
$('db-popular').onclick = async () => {
  const kind = S.activeDeckDetail.deck.kind;
  modalShell('Popular Decks', `<div id="pop-body"><div class="muted">Asking Archidekt and Moxfield…</div>${skeletonRows(6, 'Asking Archidekt and Moxfield')}</div>`, true);
  let res;
  try { res = await api(`/api/decks/popular?deck_id=${S.activeDeckId}`); } catch (e) { $('pop-body').textContent = e.message; return; }
  const body = $('pop-body');
  body.className = '';
  body.innerHTML = `
    ${res.commander ? `<p class="muted" style="margin-top:0">Most viewed public decks with ${esc(res.commander)}.</p>` : ''}
    ${(res.problems || []).map((p) => `<div class="owned-miss">${esc(p)}</div>`).join('')}
    ${res.decks.length ? res.decks.map((d, i) => `
      <div class="deck-row popular-row">
        <div class="deck-row-name"><a href="${esc(d.url)}" target="_blank" rel="noopener">${esc(d.name)}</a> <span class="muted">${esc(d.source)}${d.author ? ' · ' + esc(d.author) : ''}</span></div>
        <span class="muted num">${d.views.toLocaleString()} views · ${d.cards} cards</span>
        <button class="sm" data-pop="${i}">New deck from it</button>
      </div>`).join('') : '<div class="muted">No public decks found.</div>'}`;
  body.querySelectorAll('[data-pop]').forEach((b) => {
    b.onclick = async () => {
      b.disabled = true;
      try { await deckFromUrl(res.decks[+b.dataset.pop].url, kind); } catch (e) { toast(e.message, true); b.disabled = false; }
    };
  });
};

/* The deck as Arena's Import takes it, and what building it there costs */
$('db-arena').onclick = async () => {
  modalShell('MTG Arena', '<div id="ar-body" class="muted">Checking…</div>');
  let r;
  try { r = await api(`/api/decks/${S.activeDeckId}/arena`); } catch (e) { $('ar-body').textContent = e.message; return; }
  const ck = r.check;
  const need = ck.wildcards.needed;
  const have = ck.wildcards.have || {};
  const wcRow = ['mythic', 'rare', 'uncommon', 'common'].map((k) =>
    `<span class="pill ${need[k] > (have[k] || 0) ? 'warn' : 'muted'}" title="${need[k]} needed, ${have[k] || 0} held">${k[0].toUpperCase()}: ${need[k]} / ${have[k] || 0}</span>`).join(' ');
  const body = $('ar-body');
  body.className = '';
  body.innerHTML = `
    <p class="muted" style="margin-top:0">${ck.imported ? `Against the Arena collection exported ${esc(ck.imported)}.` : 'No Arena collection imported yet: nothing to compare with.'}
      Basic lands are free in Arena.</p>
    <div class="row" style="gap:0.35rem;margin-bottom:0.5rem"><strong>${ck.have}</strong>&nbsp;of ${r.cards} cards held · wildcards needed / held: ${wcRow}</div>
    ${ck.craft.length ? `<details><summary>${ck.craft.reduce((a, c) => a + c.copies, 0)} to craft</summary><ul class="craft-list">${ck.craft.map((c) => `<li>${c.copies}× ${esc(c.name)} <span class="muted">${esc(c.rarity)}</span></li>`).join('')}</ul></details>` : ''}
    ${r.left_out.length ? `<div class="owned-miss" style="margin:0.4rem 0">Not on Arena, left out (${ck.not_on_arena}): ${r.left_out.map(esc).join(', ')}</div>` : ''}
    ${ck.considered ? `<div class="muted">${ck.considered} considered card(s) of the side board not written.</div>` : ''}
    <textarea id="ar-text" rows="10" style="width:100%;margin-top:0.5rem" readonly>${esc(r.text)}</textarea>
    <div class="row" style="margin-top:0.5rem"><button class="primary" id="ar-copy">Copy for Arena</button>
      <button id="ar-dl">Download .txt</button></div>`;
  $('ar-dl').onclick = () => { location.href = `/api/decks/${S.activeDeckId}/export?kind=arena`; };
  $('ar-copy').onclick = async () => {
    try { await navigator.clipboard.writeText(r.text); toast('Copied: paste it with Import in Arena'); }
    catch { $('ar-text').select(); document.execCommand('copy'); toast('Copied'); }
  };
};

// − / + on a deck's card: the new count shows at once, the server after (one request at a time, in
// order, so quick clicks end on the last count); the deck is drawn again from the server's answer
// to the last click, and the row pulses. Refused: the deck as the server has it, and why
let deckAdjustSeq = 0;
let deckAdjustQueue = Promise.resolve();
function deckCardEls(c) {
  return [...document.querySelectorAll(`#db-cards [data-deck-card="${CSS.escape(String(c.id))}"]`)];
}
function adjustDeckCard(c, delta) {
  if (c.quantity <= 0) return;
  const next = c.quantity + delta;
  c.quantity = next;
  for (const el of deckCardEls(c)) {
    const n = el.querySelector('.qty-stepper span, .stack-card-badge span');
    if (n) n.textContent = el.classList.contains('stack-card') ? `×${next}` : String(next);
    el.classList.toggle('removing', next <= 0);
  }
  const deckId = S.activeDeckId;
  const seq = ++deckAdjustSeq;
  deckAdjustQueue = deckAdjustQueue.then(async () => {
    try {
      const res = next <= 0
        ? await api(`/api/decks/${deckId}/cards/${c.id}`, { method: 'DELETE' })
        : await api(`/api/decks/${deckId}/cards`, {
          method: 'POST',
          body: JSON.stringify({ card_name: c.card_name, card_id: c.card_id, quantity: next, board: c.board }),
        });
      if (seq !== deckAdjustSeq || S.activeDeckId !== deckId) return;
      if (res && res.detail) { S.activeDeckDetail = res.detail; renderDeckBuilder(); } else await openDeck(deckId);
      for (const el of deckCardEls(c)) pulse(el, 'row');
    } catch (e) {
      toast(e.message, true);
      if (S.activeDeckId === deckId) openDeck(deckId);
    }
  });
}

$('db-save-meta').onclick = async () => {
  await api('/api/decks/' + S.activeDeckId, {
    method: 'PATCH',
    body: JSON.stringify({
      name: $('db-name').value.trim(),
      format: $('db-format').value,
      exact_set: $('db-exact-set') ? $('db-exact-set').checked : false,
      location: $('db-location') ? $('db-location').value.trim() : undefined,
    }),
  });
  S.colLoaded = false;
  toast('Deck updated');
  openDeck(S.activeDeckId);
};

if ($('db-exact-set')) {
  $('db-exact-set').onchange = async () => {
    try {
      await api('/api/decks/' + S.activeDeckId, {
        method: 'PATCH',
        body: JSON.stringify({ exact_set: $('db-exact-set').checked }),
      });
      S.colLoaded = false;
      toast($('db-exact-set').checked ? 'Matching exact printings only' : 'Matching any printing by card name');
      openDeck(S.activeDeckId);
    } catch (e) { toast(e.message, true); }
  };
}

if ($('db-legality-btn')) {
  $('db-legality-btn').onclick = () => {
    const box = $('db-legality-box');
    if (box) box.hidden = !box.hidden;
  };
}

/* The deck builder's card search (legacy's panel): every card, one per name, by name, type,
   rules text, mana value, rarity, colours; owned, not in the user's other decks, legal in the
   deck's format, within the commander's colours. An Arena deck: the Arena collection and only
   cards on Arena (the server's `kind`). By printing…: Quick Add, a card picked by set. */
const COMMANDER_FORMATS = ['commander', 'brawl', 'standardbrawl', 'oathbreaker', 'duel', 'paupercommander'];

function canLead(card) {
  const front = String(card.type_line || '').split(' // ')[0].toLowerCase();
  return (front.includes('legendary') && front.includes('creature')) || /can be your commander/i.test(card.oracle_text || '');
}

function deckSearchRow(c, i, { paper, actions }) {
  return `
    <div class="deck-row suggest-row search-row" data-i="${i}" title="${esc(c.oracle_text || '')}">
      <div class="deck-row-name"><span>${esc(c.name)}</span> ${renderManaCost(c.mana_cost)}
        <div class="muted search-sub">${esc(c.type_line || '')}${c.power != null && c.toughness != null ? ` · ${esc(c.power)}/${esc(c.toughness)}` : ''}${c.loyalty ? ` · loyalty ${esc(c.loyalty)}` : ''}</div></div>
      <span class="${c.owned ? 'owned-ok' : 'muted'} num">${c.owned ? `✓ ${c.owned}` : (paper ? fmtMoney(c.price) : esc(c.rarity || ''))}</span>
      ${actions(c)}
    </div>`;
}

function openDeckSearch() {
  const det = S.activeDeckDetail;
  const deck = det.deck;
  const paper = deck.kind !== 'arena';
  const cmdFormat = COMMANDER_FORMATS.includes(deck.format);
  const cmdIdentity = () => {
    const leaders = (S.activeDeckDetail.cards || []).filter((c) => c.board === 'commander');
    return leaders.length ? [...new Set(leaders.flatMap((c) => extractColors(c.color_identity || c.colors)))].join('') : null;
  };
  const colours = new Set();
  modalShell('Add Cards', `
    <div class="row search-filters">
      <input type="search" id="ds-q" placeholder="Card name" style="flex:1;min-width:150px">
      <input type="search" id="ds-type" placeholder="Type (creature elf)" style="flex:1;min-width:130px">
    </div>
    <div class="row search-filters">
      <input type="search" id="ds-text" placeholder="Rules text contains…" style="flex:1;min-width:150px">
      <select id="ds-cmc" title="Mana value"><option value="">Any cost</option>${[0, 1, 2, 3, 4, 5, 6].map((n) => `<option>${n}</option>`).join('')}<option value="7">7+</option></select>
      <select id="ds-rarity" title="Rarity"><option value="">Any rarity</option><option value="common">Common</option><option value="uncommon">Uncommon</option><option value="rare">Rare</option><option value="mythic">Mythic</option></select>
      <select id="ds-sort" title="Order"><option value="">By name</option><option value="popularity">Most played (EDHREC)</option></select>
    </div>
    <div class="row search-filters">
      <span id="ds-colours" title="Colours the card includes">${['W', 'U', 'B', 'R', 'G', 'C'].map((c) => `<button type="button" class="pip-toggle" data-c="${c}" title="${COLOR_NAMES[c]}"><span class="mana-pip ${c}">${c}</span></button>`).join('')}</span>
      <label class="chip-toggle"><input type="checkbox" id="ds-owned"><span>Owned${paper ? '' : ' (Arena)'}</span></label>
      <label class="chip-toggle" title="Hide the cards your other ${paper ? 'paper' : 'Arena'} decks already use"><input type="checkbox" id="ds-free"><span>Not in other decks</span></label>
      <label class="chip-toggle" title="Only cards legal in ${esc(deck.format)}"><input type="checkbox" id="ds-legal" checked><span>Legal</span></label>
      ${cmdFormat ? `<label class="chip-toggle" title="Only cards within the commander's colour identity"><input type="checkbox" id="ds-identity" checked><span>Commander's colours</span></label>` : ''}
      <button class="sm" id="ds-printing" title="Pick a card by set and printing (Quick Add)">By printing…</button>
    </div>
    <div class="muted" id="ds-note" style="margin:0.25rem 0"></div>
    <div id="ds-list" class="suggest-list"></div>
    <div class="row" style="justify-content:center;margin-top:0.5rem"><button class="sm" id="ds-more" hidden>More results</button></div>`, true);
  let cards = [];
  let seq = 0;
  const inDeck = (name) => (S.activeDeckDetail.cards || []).filter((c) => c.card_name === name).reduce((a, c) => a + c.quantity, 0);
  const actions = (c) => `<span class="row" style="gap:0.25rem;flex-wrap:nowrap">
      ${cmdFormat && canLead(c) ? '<button class="sm" data-board="commander" title="Make it the commander">Cmdr</button>' : ''}
      <button class="sm" data-board="side" title="Add to the side board">Side</button>
      <button class="sm primary" data-board="main" title="Add to the deck">${inDeck(c.name) ? `${inDeck(c.name)} +` : '+'}</button></span>`;
  const params = (offset) => {
    const p = new URLSearchParams({ offset, limit: 60 });
    const add = (k, v) => { if (v) p.set(k, v); };
    add('q', $('ds-q').value.trim());
    add('type', $('ds-type').value.trim());
    add('text', $('ds-text').value.trim());
    add('cmc', $('ds-cmc').value);
    add('rarity', $('ds-rarity').value);
    add('sort', $('ds-sort').value);
    add('colors', [...colours].join(''));
    add('owned', $('ds-owned').checked ? '1' : '');
    add('kind', paper ? '' : 'arena');
    if ($('ds-free').checked) { p.set('free', '1'); p.set('deck_id', deck.id); }
    add('format', $('ds-legal').checked && deck.format !== 'casual' ? deck.format : '');
    const ident = cmdFormat && $('ds-identity').checked ? cmdIdentity() : null;
    if (ident !== null) p.set('identity', ident);
    return p;
  };
  const draw = () => {
    const list = $('ds-list');
    if (!list) return;
    list.innerHTML = cards.map((c, i) => deckSearchRow(c, i, { paper, actions })).join('') || '<div class="muted">No cards match.</div>';
    list.querySelectorAll('.search-row').forEach((row) => {
      const c = cards[+row.dataset.i];
      hoverPicture(row.querySelector('.deck-row-name > span'), c.image_uri);
      row.querySelectorAll('[data-board]').forEach((b) => {
        b.onclick = async () => {
          b.disabled = true;
          try {
            const r = await api(`/api/decks/${deck.id}/cards`, { method: 'POST', body: JSON.stringify({ card_name: c.name, card_id: c.id, quantity: 1, board: b.dataset.board }) });
            S.activeDeckDetail = r.detail;
            renderDeckBuilder();
            toast(`Added ${c.name}${b.dataset.board === 'main' ? '' : ' (' + b.dataset.board + ')'}`);
            draw();
          } catch (e) { toast(e.message, true); b.disabled = false; }
        };
      });
    });
  };
  const run = async (more = false) => {
    const mine = ++seq;
    const offset = more ? cards.length : 0;
    let res;
    try { res = await api('/api/cards/deck-search?' + params(offset)); } catch (e) { if (mine === seq && $('ds-note')) $('ds-note').textContent = e.message; return; }
    if (mine !== seq || !$('ds-list')) return;
    cards = more ? cards.concat(res.cards) : res.cards;
    const ident = cmdFormat && $('ds-identity').checked ? cmdIdentity() : null;
    $('ds-note').textContent = (paper ? '' : 'Cards on MTG Arena; owned is the Arena collection. ')
      + (cmdFormat && $('ds-identity').checked && ident === null ? 'No commander yet: every colour. ' : '');
    $('ds-more').hidden = !res.more;
    draw();
  };
  let timer = null;
  const soon = () => { clearTimeout(timer); timer = setTimeout(() => run(), 250); };
  ['ds-q', 'ds-type', 'ds-text'].forEach((id) => { $(id).oninput = soon; });
  ['ds-cmc', 'ds-rarity', 'ds-sort', 'ds-owned', 'ds-free', 'ds-legal', 'ds-identity'].forEach((id) => { if ($(id)) $(id).onchange = () => run(); });
  document.querySelectorAll('#ds-colours [data-c]').forEach((b) => {
    b.onclick = () => {
      const c = b.dataset.c;
      if (colours.has(c)) colours.delete(c); else colours.add(c);
      b.classList.toggle('active', colours.has(c));
      run();
    };
  });
  $('ds-more').onclick = () => run(true);
  $('ds-printing').onclick = () => openQuickAddModal(async (c) => {
    const board = prompt('Add to board (main, commander, side):', 'main') || 'main';
    const res = await api(`/api/decks/${S.activeDeckId}/cards`, {
      method: 'POST',
      body: JSON.stringify({ card_name: c.name, card_id: c.id, quantity: 1, board }),
    });
    S.activeDeckDetail = res.detail;
    renderDeckBuilder();
    toast(`Added ${c.name} to deck`);
  }, 'Add a Printing to the Deck');
  run();
  $('ds-q').focus();
}

$('db-add-card').onclick = openDeckSearch;

$('db-import').onclick = () => {
  const root = $('modal-root');
  root.innerHTML = `
    <div class="modal-backdrop" id="modal-bg">
      <div class="modal narrow">
        <div class="modal-hdr"><h2>Import Cards</h2><button class="ghost" id="m-close">&times; Close</button></div>
        <input id="imp-url" style="width:100%;margin-bottom:0.5rem" placeholder="A Moxfield or Archidekt deck's address (or paste a list below)">
        <textarea id="imp-txt" rows="12" style="width:100%" placeholder="Commander&#10;1 Atraxa, Praetors' Voice&#10;&#10;Deck&#10;1 Sol Ring (CMM) 410&#10;1 Arcane Signet"></textarea>
        <div class="row" style="margin-top:0.75rem"><button class="primary" id="imp-go">Import Cards</button>
          <label class="chip-toggle" title="From a URL: empty the deck first"><input type="checkbox" id="imp-replace"><span>Replace the deck's cards</span></label></div>
      </div>
    </div>`;
  const close = () => { root.innerHTML = ''; };
  $('m-close').onclick = close;
  $('modal-bg').onclick = (ev) => { if (ev.target.id === 'modal-bg') close(); };
  $('imp-go').onclick = async () => {
    try {
      const url = $('imp-url').value.trim();
      if (url && $('imp-replace').checked && !confirm('Replace every card of this deck with that deck\'s?')) return;
      const body = url ? { url, replace: $('imp-replace').checked } : { text: $('imp-txt').value };
      $('imp-go').disabled = true;
      const res = await api(`/api/decks/${S.activeDeckId}/import`, { method: 'POST', body: JSON.stringify(body) }).finally(() => { if ($('imp-go')) $('imp-go').disabled = false; });
      S.activeDeckDetail = res.detail;
      renderDeckBuilder();
      toast(`Imported ${res.added} cards into deck${unknownNote(res.unknown)}`, (res.unknown || []).length > 0);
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
  const deck = S.activeDeckDetail?.deck;
  const deckId = S.activeDeckId;
  if (!deckId) return;
  const batch = (deck && deck.kind !== 'arena' ? (deck.batch || '').trim() : '');
  const loc = (deck && deck.kind !== 'arena' ? (deck.location || '').trim() : '');

  if (batch) {
    let batchInfo = null;
    try {
      const bres = await api('/api/collection/batches');
      S.batches = bres.batches || [];
      batchInfo = S.batches.find((b) => b.batch === batch) || null;
    } catch { /* ignore */ }
    const copies = batchInfo ? batchInfo.total_copies : 0;
    const entries = batchInfo ? batchInfo.entry_count : 0;
    modalShell(`Delete precon "${deck.name}"?`, `
      <p style="margin-top:0">${batchInfo
        ? `This deck was added as an owned precon. Deleting it will also remove its <strong>${copies} ${copies === 1 ? 'card' : 'cards'}</strong> (${entries} ${entries === 1 ? 'entry' : 'entries'}) from your Collection.`
        : 'This precon deck\'s cards have already been removed from your Collection.'}</p>
      ${batchInfo ? `
        <label class="chip-toggle" style="display:flex;align-items:center;gap:0.5rem;padding:0.55rem 0.7rem;margin:0.6rem 0">
          <input type="checkbox" id="dd-rem-cards" checked>
          <span>Remove <strong>${copies} precon ${copies === 1 ? 'card' : 'cards'}</strong> from Collection (keeps any non-precon copies)</span>
        </label>
      ` : ''}
      <div class="row" style="justify-content:flex-end;margin-top:0.85rem">
        <button id="dd-cancel">Cancel</button>
        <button class="danger" id="dd-confirm">Delete Deck</button>
      </div>`);
    $('dd-cancel').onclick = closeModal;
    $('dd-confirm').onclick = async () => {
      const remCards = batchInfo ? !!($('dd-rem-cards') && $('dd-rem-cards').checked) : false;
      $('dd-confirm').disabled = true;
      try {
        const res = await api('/api/decks/' + deckId + '?remove_cards=' + (remCards ? 'true' : 'false'), { method: 'DELETE' });
        closeModal();
        const removed = res.cards_removed || 0;
        toast(removed > 0
          ? `Precon deleted and ${removed} ${removed === 1 ? 'card' : 'cards'} removed from Collection`
          : 'Deck deleted (cards kept in Collection)');
        S.activeDeckId = null;
        S.colLoaded = false;
        if (S.area === 'paper') loadBatches();
        loadDecks();
      } catch (e) {
        toast(e.message, true);
        $('dd-confirm').disabled = false;
      }
    };
    return;
  }

  if (!loc) {
    if (!confirm('Delete this deck permanently?\n\nCards in your Collection will not be removed.')) return;
    await api('/api/decks/' + deckId, { method: 'DELETE' });
    toast('Deck deleted (cards kept in Collection)');
    S.activeDeckId = null;
    S.colLoaded = false;
    loadDecks();
    return;
  }

  let locItems = [];
  try {
    const items = S.colLoaded && S.area === 'paper'
      ? S.allItems
      : ((await api('/api/collection?area=paper&limit=0')).items || []);
    const lk = loc.toLowerCase();
    locItems = items.filter((it) => (it.location || '').trim().toLowerCase() === lk);
  } catch { /* ignore */ }
  const totalCopies = locItems.reduce((a, x) => a + (x.quantity || 1), 0);
  const heldCount = locItems.filter((x) => x.held_quantity > 0).length;
  modalShell(`Delete "${deck.name}"?`, `
    <p style="margin-top:0">Deleting a deck removes the deck list only — your cards in the Collection stay unless you choose to remove them below.</p>
    ${locItems.length ? `
      <label class="chip-toggle" style="display:flex;align-items:center;gap:0.5rem;padding:0.55rem 0.7rem;margin:0.6rem 0">
        <input type="checkbox" id="dd-rem-cards" ${heldCount ? 'disabled' : ''}>
        <span>Also remove <strong>${totalCopies} ${totalCopies === 1 ? 'card' : 'cards'}</strong> (${locItems.length} ${locItems.length === 1 ? 'entry' : 'entries'}) located in <strong>${esc(loc)}</strong> from Collection</span>
      </label>
      ${heldCount ? `<div class="muted" style="font-size:0.8rem">Cannot remove cards automatically because ${heldCount} ${heldCount === 1 ? 'entry is' : 'entries are'} held in an open trade.</div>` : ''}
    ` : `<div class="muted" style="font-size:0.82rem">No cards are currently located in "${esc(loc)}".</div>`}
    <div class="row" style="justify-content:flex-end;margin-top:0.85rem">
      <button id="dd-cancel">Cancel</button>
      <button class="danger" id="dd-confirm">Delete Deck</button>
    </div>`);
  $('dd-cancel').onclick = closeModal;
  $('dd-confirm').onclick = async () => {
    const remCards = !!($('dd-rem-cards') && $('dd-rem-cards').checked);
    $('dd-confirm').disabled = true;
    try {
      if (remCards && locItems.length) {
        await api('/api/collection/bulk', {
          method: 'POST',
          body: JSON.stringify({ ids: locItems.map((x) => x.id), action: 'delete' }),
        });
      }
      await api('/api/decks/' + deckId, { method: 'DELETE' });
      closeModal();
      toast(remCards && locItems.length
        ? `Deck deleted and ${totalCopies} cards removed from "${loc}"`
        : 'Deck deleted (cards kept in Collection)');
      S.activeDeckId = null;
      S.colLoaded = false;
      if (S.area === 'paper') loadBatches();
      loadDecks();
    } catch (e) {
      toast(e.message, true);
      $('dd-confirm').disabled = false;
    }
  };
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
  // capture_id -> {file, station, at}: received, being read (renderReadingRows)
  reading: new Map(),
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
    duplicate_guard_ms: 1000,
    duplicate_guard_action: 'review',
    capture_retention_days: 30,
  },
  rightPanel: 'tray', // 'tray' | 'review'
  rotation: 0,
  reviewUndo: null, // the latest review approval's card, while it can be undone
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

const WEBCAM_ID = '__webcam__';
const WEBCAM = {
  stream: null,
  video: null,
  overlay: null,
  hud: null,
  deviceId: localStorage.getItem('cs_webcam_dev') || '',
  mirror: localStorage.getItem('cs_webcam_mirror') !== '0',
  auto: false,
  busy: false,
  rafId: 0,
  autoTimer: 0,
  autoState: 'ready', // 'ready' | 'wait_change'
  prevGray: null,
  scannedGray: null,
  noCardGray: null,
  steadySince: 0,
  steadyPct: 0,
  lastAttemptAt: 0,
  flashQuad: null,
  hudTimer: 0,
  sampleCanvas: null,
  sampleCtx: null,
};
const isWebcamMode = () => S.activeStationId === WEBCAM_ID;

function webcamGuideRect(vw, vh) {
  const ratio = 63 / 88;
  let gh = vh * 0.78;
  let gw = gh * ratio;
  if (gw > vw * 0.72) {
    gw = vw * 0.72;
    gh = gw / ratio;
  }
  const x0 = (vw - gw) / 2;
  const y0 = (vh - gh) / 2;
  return { x0: x0 / vw, y0: y0 / vh, x1: (x0 + gw) / vw, y1: (y0 + gh) / vh };
}

function setWebcamHud(text, tone = '', ttlMs = 0) {
  if (!WEBCAM.hud) return;
  clearTimeout(WEBCAM.hudTimer);
  WEBCAM.hud.textContent = text;
  WEBCAM.hud.className = 'webcam-hud' + (tone ? ' ' + tone : '');
  if (ttlMs > 0) {
    WEBCAM.hudTimer = setTimeout(() => {
      if (!WEBCAM.hud || !isWebcamMode()) return;
      WEBCAM.hud.className = 'webcam-hud';
      WEBCAM.hud.textContent = WEBCAM.auto
        ? (WEBCAM.autoState === 'wait_change' ? 'Show next card inside the frame' : 'Auto-Scan active — hold card steady inside the frame')
        : 'Hold card inside frame · Press Space or click Capture';
    }, ttlMs);
  }
}

function stopWebcam() {
  if (WEBCAM.rafId) { cancelAnimationFrame(WEBCAM.rafId); WEBCAM.rafId = 0; }
  if (WEBCAM.autoTimer) { clearInterval(WEBCAM.autoTimer); WEBCAM.autoTimer = 0; }
  clearTimeout(WEBCAM.hudTimer);
  if (WEBCAM.stream) {
    WEBCAM.stream.getTracks().forEach((t) => { try { t.stop(); } catch {} });
    WEBCAM.stream = null;
  }
  WEBCAM.video = null;
  WEBCAM.overlay = null;
  WEBCAM.hud = null;
  WEBCAM.prevGray = null;
  WEBCAM.scannedGray = null;
  WEBCAM.noCardGray = null;
  WEBCAM.steadySince = 0;
  WEBCAM.steadyPct = 0;
  WEBCAM.autoState = 'ready';
  WEBCAM.flashQuad = null;
}

function drawWebcamOverlay() {
  if (!WEBCAM.overlay || !WEBCAM.video) return;
  const canvas = WEBCAM.overlay;
  const video = WEBCAM.video;
  const rect = canvas.getBoundingClientRect();
  if (rect.width < 10 || rect.height < 10 || !video.videoWidth || !video.videoHeight) {
    WEBCAM.rafId = requestAnimationFrame(drawWebcamOverlay);
    return;
  }
  const dpr = Math.min(window.devicePixelRatio || 1, 2);
  const cw = Math.round(rect.width * dpr);
  const ch = Math.round(rect.height * dpr);
  if (canvas.width !== cw || canvas.height !== ch) {
    canvas.width = cw;
    canvas.height = ch;
  }
  const ctx = canvas.getContext('2d');
  ctx.save();
  ctx.scale(dpr, dpr);
  ctx.clearRect(0, 0, rect.width, rect.height);

  // Exact letterboxed display rectangle of the <video> inside .webcam-stage
  const vw = video.videoWidth;
  const vh = video.videoHeight;
  const scale = Math.min(rect.width / vw, rect.height / vh);
  const dispW = vw * scale;
  const dispH = vh * scale;
  const ox = (rect.width - dispW) / 2;
  const oy = (rect.height - dispH) / 2;

  const g = webcamGuideRect(vw, vh);
  const gx = ox + g.x0 * dispW;
  const gy = oy + g.y0 * dispH;
  const gw = (g.x1 - g.x0) * dispW;
  const gh = (g.y1 - g.y0) * dispH;

  // Subtle dark mask outside the card guide rectangle
  ctx.fillStyle = 'rgba(2, 6, 23, 0.42)';
  ctx.beginPath();
  ctx.rect(0, 0, rect.width, rect.height);
  ctx.rect(gx, gy, gw, gh);
  ctx.fill('evenodd');

  // Guide corner brackets
  const now = performance.now();
  const flashActive = WEBCAM.flashQuad && now < WEBCAM.flashQuad.until;
  const bracketColor = WEBCAM.busy
    ? '#38bdf8'
    : (WEBCAM.steadyPct > 0.05 ? '#22c55e' : 'rgba(248, 250, 252, 0.88)');
  const br = Math.max(14, Math.min(26, gw * 0.14));
  ctx.strokeStyle = bracketColor;
  ctx.lineWidth = 2.5;
  ctx.lineCap = 'round';
  ctx.beginPath();
  // Top-left
  ctx.moveTo(gx, gy + br); ctx.lineTo(gx, gy); ctx.lineTo(gx + br, gy);
  // Top-right
  ctx.moveTo(gx + gw - br, gy); ctx.lineTo(gx + gw, gy); ctx.lineTo(gx + gw, gy + br);
  // Bottom-right
  ctx.moveTo(gx + gw, gy + gh - br); ctx.lineTo(gx + gw, gy + gh); ctx.lineTo(gx + gw - br, gy + gh);
  // Bottom-left
  ctx.moveTo(gx + br, gy + gh); ctx.lineTo(gx, gy + gh); ctx.lineTo(gx, gy + gh - br);
  ctx.stroke();

  // Subtle dashed outline connecting the guide
  ctx.save();
  ctx.strokeStyle = 'rgba(248, 250, 252, 0.22)';
  ctx.lineWidth = 1;
  ctx.setLineDash([5, 5]);
  ctx.strokeRect(gx, gy, gw, gh);
  ctx.restore();

  // Hold-steady progress bar along the bottom edge of the guide
  if (WEBCAM.auto && WEBCAM.steadyPct > 0.02 && !WEBCAM.busy) {
    const pct = Math.min(1, WEBCAM.steadyPct);
    ctx.fillStyle = 'rgba(34, 197, 94, 0.9)';
    ctx.fillRect(gx + 3, gy + gh - 5, (gw - 6) * pct, 4);
  }

  // Flash server-detected CornerNet quad (mirror X when preview is mirrored)
  if (flashActive) {
    const pts = WEBCAM.flashQuad.pts;
    ctx.strokeStyle = WEBCAM.flashQuad.color;
    ctx.lineWidth = 3;
    ctx.beginPath();
    pts.forEach(([nx, ny], idx) => {
      const mx = WEBCAM.mirror ? (1 - nx) : nx;
      const px = ox + mx * dispW;
      const py = oy + ny * dispH;
      if (idx === 0) ctx.moveTo(px, py);
      else ctx.lineTo(px, py);
    });
    ctx.closePath();
    ctx.stroke();
  }

  ctx.restore();
  WEBCAM.rafId = requestAnimationFrame(drawWebcamOverlay);
}

function sampleWebcamGuideGray() {
  const video = WEBCAM.video;
  if (!video || !video.videoWidth || !video.videoHeight || video.readyState < 2) return null;
  const sw = 64;
  const sh = 90;
  if (!WEBCAM.sampleCanvas) {
    WEBCAM.sampleCanvas = document.createElement('canvas');
    WEBCAM.sampleCanvas.width = sw;
    WEBCAM.sampleCanvas.height = sh;
    WEBCAM.sampleCtx = WEBCAM.sampleCanvas.getContext('2d', { willReadFrequently: true });
  }
  const vw = video.videoWidth;
  const vh = video.videoHeight;
  const g = webcamGuideRect(vw, vh);
  WEBCAM.sampleCtx.drawImage(
    video,
    g.x0 * vw, g.y0 * vh, (g.x1 - g.x0) * vw, (g.y1 - g.y0) * vh,
    0, 0, sw, sh,
  );
  const rgba = WEBCAM.sampleCtx.getImageData(0, 0, sw, sh).data;
  const gray = new Uint8Array(sw * sh);
  for (let i = 0, p = 0; i < gray.length; i++, p += 4) {
    gray[i] = (rgba[p] * 77 + rgba[p + 1] * 150 + rgba[p + 2] * 29) >> 8;
  }
  // Average local gradient magnitude (rejects flat empty walls / dark lens)
  let edgeSum = 0;
  let edgeCnt = 0;
  for (let y = 1; y < sh - 1; y += 2) {
    const row = y * sw;
    for (let x = 1; x < sw - 1; x += 2) {
      const i = row + x;
      edgeSum += Math.abs(gray[i + 1] - gray[i - 1]) + Math.abs(gray[i + sw] - gray[i - sw]);
      edgeCnt++;
    }
  }
  return { gray, edgeEnergy: edgeCnt ? edgeSum / edgeCnt : 0 };
}

function meanAbsDiff(a, b) {
  if (!a || !b || a.length !== b.length) return 999;
  let s = 0;
  for (let i = 0; i < a.length; i++) s += Math.abs(a[i] - b[i]);
  return s / a.length;
}

function startWebcamAutoLoop() {
  if (WEBCAM.autoTimer) clearInterval(WEBCAM.autoTimer);
  WEBCAM.autoTimer = setInterval(() => {
    if (!isWebcamMode() || !WEBCAM.auto || WEBCAM.busy || document.hidden) return;
    const sample = sampleWebcamGuideGray();
    if (!sample) return;
    const { gray, edgeEnergy } = sample;
    const now = Date.now();

    if (WEBCAM.autoState === 'wait_change') {
      const diffFromScanned = meanAbsDiff(gray, WEBCAM.scannedGray);
      WEBCAM.steadySince = 0;
      WEBCAM.steadyPct = 0;
      WEBCAM.prevGray = gray;
      if (diffFromScanned > 16) {
        WEBCAM.autoState = 'ready';
        WEBCAM.scannedGray = null;
        WEBCAM.noCardGray = null;
        setWebcamHud('Auto-Scan active — hold card steady inside the frame');
      }
      return;
    }

    // If our last auto attempt saw no card, wait until the guide region actually changes
    if (WEBCAM.noCardGray && meanAbsDiff(gray, WEBCAM.noCardGray) < 10) {
      WEBCAM.steadySince = 0;
      WEBCAM.steadyPct = 0;
      WEBCAM.prevGray = gray;
      return;
    }
    WEBCAM.noCardGray = null;

    const diffPrev = meanAbsDiff(gray, WEBCAM.prevGray);
    WEBCAM.prevGray = gray;

    if (edgeEnergy >= 6.0 && diffPrev < 5.0) {
      if (!WEBCAM.steadySince) WEBCAM.steadySince = now;
      const heldMs = now - WEBCAM.steadySince;
      WEBCAM.steadyPct = Math.min(1, heldMs / 450);
      if (heldMs >= 450 && now - WEBCAM.lastAttemptAt >= 900) {
        WEBCAM.steadySince = 0;
        WEBCAM.steadyPct = 0;
        WEBCAM.lastAttemptAt = now;
        captureWebcamFrame(true, gray);
      }
    } else {
      WEBCAM.steadySince = 0;
      WEBCAM.steadyPct = 0;
    }
  }, 120);
}

async function populateWebcamDevices() {
  if (!navigator.mediaDevices?.enumerateDevices) return;
  try {
    const devs = (await navigator.mediaDevices.enumerateDevices()).filter((d) => d.kind === 'videoinput');
    const sel = $('webcam-device');
    if (!sel) return;
    if (devs.length <= 1) {
      sel.hidden = true;
      return;
    }
    const activeTrack = WEBCAM.stream?.getVideoTracks?.()[0];
    const activeId = activeTrack?.getSettings?.()?.deviceId || WEBCAM.deviceId;
    sel.innerHTML = devs.map((d, idx) => `<option value="${esc(d.deviceId)}">${esc(d.label || `Camera ${idx + 1}`)}</option>`).join('');
    if (activeId && devs.some((d) => d.deviceId === activeId)) sel.value = activeId;
    sel.hidden = !isWebcamMode();
  } catch { /* ignore */ }
}

async function startWebcam() {
  if (document.hidden) { stopWebcam(); return; }
  if (WEBCAM.stream && WEBCAM.video && $('video-box').contains(WEBCAM.video)) return;
  stopWebcam();
  endStream();

  const pill = $('st-status-pill');
  if (!navigator.mediaDevices?.getUserMedia) {
    pill.textContent = 'Webcam unavailable';
    pill.className = 'pill muted';
    $('video-box').innerHTML = `<div class="muted" style="padding:1rem;text-align:center;max-width:28rem">
      Browser webcam access requires a secure context (<code>http://localhost</code> or <code>https://</code>).
      Open this page on <code>localhost</code> or over HTTPS to use your device camera.
    </div>`;
    return;
  }

  pill.textContent = 'Starting camera…';
  pill.className = 'pill muted';
  $('video-box').innerHTML = '<span class="muted">Requesting webcam access…</span>';

  const videoConstraints = {
    width: { ideal: 1280 },
    height: { ideal: 720 },
    facingMode: WEBCAM.deviceId ? undefined : 'user',
  };
  if (WEBCAM.deviceId) videoConstraints.deviceId = { ideal: WEBCAM.deviceId };

  try {
    const stream = await navigator.mediaDevices.getUserMedia({ video: videoConstraints, audio: false });
    if (!isWebcamMode() || S.activeTab !== 'scanner' || document.hidden) {
      stream.getTracks().forEach((t) => t.stop());
      return;
    }
    WEBCAM.stream = stream;
    $('video-box').innerHTML = `
      <div class="webcam-stage">
        <video id="webcam-video" autoplay playsinline muted class="${WEBCAM.mirror ? 'mirrored' : ''}"></video>
        <canvas id="webcam-overlay" class="webcam-overlay"></canvas>
        <div id="webcam-hud" class="webcam-hud"></div>
      </div>`;
    WEBCAM.video = $('webcam-video');
    WEBCAM.overlay = $('webcam-overlay');
    WEBCAM.hud = $('webcam-hud');
    WEBCAM.video.srcObject = stream;
    await WEBCAM.video.play();

    const settings = stream.getVideoTracks()[0]?.getSettings?.() || {};
    pill.textContent = settings.width ? `Webcam ${settings.width}×${settings.height}` : 'Webcam live';
    pill.className = 'pill';
    $('btn-capture').classList.remove('dim');
    $('btn-capture').title = 'Capture the card in view now (Space)';
    setWebcamHud(WEBCAM.auto
      ? 'Auto-Scan active — hold card steady inside the frame'
      : 'Hold card inside frame · Press Space or click Capture');
    await populateWebcamDevices();
    WEBCAM.rafId = requestAnimationFrame(drawWebcamOverlay);
    if (WEBCAM.auto) startWebcamAutoLoop();
  } catch (e) {
    stopWebcam();
    pill.textContent = 'Camera blocked';
    pill.className = 'pill muted';
    $('btn-capture').classList.add('dim');
    const msg = e?.name === 'NotAllowedError'
      ? 'Camera permission denied — allow camera access in your browser and reload.'
      : (e?.name === 'NotReadableError'
        ? 'Camera is busy (possibly in use by card-station or another app). Pick another camera or release it.'
        : (e?.message || 'Could not open webcam'));
    $('video-box').innerHTML = `<div class="muted" style="padding:1rem;text-align:center;max-width:28rem">
      ${esc(msg)}<div style="margin-top:0.6rem"><button type="button" class="sm" id="btn-webcam-retry">Retry Camera</button></div>
    </div>`;
    if ($('btn-webcam-retry')) $('btn-webcam-retry').onclick = () => startWebcam();
  }
}

async function captureWebcamFrame(isAuto = false, sampleGray = null) {
  if (WEBCAM.busy || !WEBCAM.video || !WEBCAM.video.videoWidth || !WEBCAM.video.videoHeight) return;
  WEBCAM.busy = true;
  if (!isAuto) setWebcamHud('Scanning…');
  else setWebcamHud('Auto-scanning…');

  try {
    const video = WEBCAM.video;
    const vw = video.videoWidth;
    const vh = video.videoHeight;
    const cap = document.createElement('canvas');
    cap.width = vw;
    cap.height = vh;
    // Always capture un-mirrored so card text and artwork are in true orientation
    cap.getContext('2d').drawImage(video, 0, 0, vw, vh);
    const blob = await new Promise((resolve) => cap.toBlob(resolve, 'image/jpeg', 0.92));
    if (!blob) throw new Error('Could not grab frame from webcam');

    const g = webcamGuideRect(vw, vh);
    const fd = new FormData();
    fd.append('image', blob, 'webcam.jpg');
    fd.append('auto', isAuto ? '1' : '0');
    fd.append('guide', `${g.x0.toFixed(4)},${g.y0.toFixed(4)},${g.x1.toFixed(4)},${g.y1.toFixed(4)}`);

    const res = await api('/api/scan/webcam', { method: 'POST', body: fd });

    if (res.status === 'no_card') {
      if (isAuto) {
        WEBCAM.noCardGray = sampleGray ? sampleGray.slice() : null;
        setWebcamHud('Hold a card upright inside the frame', '', 1600);
      } else {
        setWebcamHud(res.message || 'No card detected — hold card inside frame', 'warn', 2400);
        toast(res.message || 'No card detected', true);
      }
      return;
    }

    if (res.status === 'clipped') {
      if (res.quad) WEBCAM.flashQuad = { pts: res.quad, color: '#f59e0b', until: performance.now() + 1100 };
      setWebcamHud('Card edge cut off — center it inside the frame', 'warn', 2200);
      if (!isAuto) toast(res.message || 'Card partially out of frame', true);
      return;
    }

    if (res.status === 'card_back') {
      if (res.quad) WEBCAM.flashQuad = { pts: res.quad, color: '#f59e0b', until: performance.now() + 1100 };
      setWebcamHud('Card back detected — show the front of the card', 'warn', 2400);
      if (isAuto && sampleGray) {
        WEBCAM.scannedGray = sampleGray.slice();
        WEBCAM.autoState = 'wait_change';
      }
      return;
    }

    if (res.status === 'review') {
      if (res.quad) WEBCAM.flashQuad = { pts: res.quad, color: '#f59e0b', until: performance.now() + 1200 };
      setWebcamHud(res.used_guide_crop ? 'Guide crop sent to Review Queue' : 'No exact match — sent to Review Queue', 'warn', 2600);
      if (!isAuto) toast('No exact match — added to Review Queue', true);
    } else if (res.status === 'duplicate_skipped') {
      if (res.quad) WEBCAM.flashQuad = { pts: res.quad, color: '#38bdf8', until: performance.now() + 1000 };
      setWebcamHud('Duplicate scan skipped — show next card', '', 2000);
    } else {
      const item = res.tray_item || res.added;
      const label = item ? `${item.card_name} (${(item.set_code || '').toUpperCase()})` : 'Card matched';
      if (res.quad) WEBCAM.flashQuad = { pts: res.quad, color: '#22c55e', until: performance.now() + 1200 };
      setWebcamHud(`✓ ${label}`, 'ok', 2600);
      if (!isAuto) toast(`Matched ${label}`);
    }

    if (isAuto) {
      const snap = sampleGray || sampleWebcamGuideGray()?.gray;
      if (snap) {
        WEBCAM.scannedGray = snap.slice();
        WEBCAM.autoState = 'wait_change';
      }
    }
    loadScanState();
    S.colLoaded = false;
  } catch (e) {
    setWebcamHud(e.message || 'Webcam scan failed', 'warn', 2600);
    if (!isAuto) toast(e.message, true);
  } finally {
    WEBCAM.busy = false;
  }
}

// An MJPEG <img> taken out of the page is not always closed by the browser: its connection stays
// open, and after six of them every other request to the server waited (refreshing the station
// list restarted the stream each time). The old one is ended first; the same stream is kept.
function endStream() {
  const img = $('video-box').querySelector('img');
  if (img) { img.src = ''; img.dataset.station = ''; }
}
function stopStream() { stopWebcam(); endStream(); $('video-box').innerHTML = '<span class="muted">Stream paused</span>'; }

// The preview keeps the station's camera decoding, finding the card and encoding about 10 pictures a
// second (some 40% of a core): it runs only while someone can see it - not while the page is hidden
// (another tab, minimized), nor after 5 minutes without a touch of the mouse or keyboard while
// auto-capture is off (a click on the picture brings it back)
const PREVIEW_IDLE_MS = 5 * 60 * 1000;
let previewTouchedAt = Date.now();
let previewIdlePaused = false;
function previewPaused(why) {
  endStream();
  $('video-box').innerHTML = `<button type="button" class="ghost preview-resume" id="preview-resume">${why} &mdash; click to show it again</button>`;
  $('preview-resume').onclick = () => { previewIdlePaused = false; previewTouchedAt = Date.now(); startStream(S.activeStationId); };
}
['pointermove', 'pointerdown', 'keydown', 'wheel'].forEach((t) => document.addEventListener(t, () => { previewTouchedAt = Date.now(); }, { passive: true, capture: true }));
setInterval(() => {
  if (S.activeTab !== 'scanner' || S.autoCapture || previewIdlePaused || document.hidden) return;
  if (!$('video-box').querySelector('img')) return;
  if (Date.now() - previewTouchedAt >= PREVIEW_IDLE_MS) {
    previewIdlePaused = true;
    previewPaused('Preview paused after 5 minutes untouched, to spare the computer');
  }
}, 15000);
document.addEventListener('visibilitychange', () => {
  if (S.activeTab !== 'scanner') return;
  if (document.hidden) { stopWebcam(); endStream(); }
  else if (isWebcamMode()) { startWebcam(); }
  else if (!previewIdlePaused) { previewTouchedAt = Date.now(); startStream(S.activeStationId); }
});

function startStream(id) {
  if (id === WEBCAM_ID) {
    startWebcam();
    return;
  }
  stopWebcam();
  if (document.hidden) { endStream(); return; }
  if (!id) { previewIdlePaused = false; endStream(); $('video-box').innerHTML = '<span class="muted">Select a connected station, <b>This Device (Webcam)</b>, or click <b>Upload Photo</b></span>'; return; }
  const st = S.stations.find((s) => s.id === id);
  if (!st || !st.connected) {
    endStream();
    $('video-box').innerHTML = '<span class="muted">Station is offline — switch to <b>This Device (Webcam)</b> or click <b>Upload Photo</b></span>';
    return;
  }
  if (previewIdlePaused && !S.autoCapture) { previewPaused('Preview paused after 5 minutes untouched, to spare the computer'); return; }
  previewIdlePaused = false;
  const running = $('video-box').querySelector('img');
  if (running && running.dataset.station === id) return;
  endStream();
  $('video-box').innerHTML = `<img data-station="${esc(id)}" onerror="this.dataset.station=''" src="/api/stations/${encodeURIComponent(id)}/video_feed?t=${Date.now()}" alt="Live camera preview">`;
}

async function loadStations() {
  try {
    const res = await api('/api/stations');
    S.stations = res.stations || [];
    const sel = $('station-select');
    const stationOpts = S.stations.map((s) => {
      const online = !!s.connected;
      const tag = s.owner_user_id ? 'Personal' : (s.active_user_id ? `Shared · ${esc(s.active_display_name || 'Claimed')}` : 'Shared · Available');
      return `<option value="${esc(s.id)}">${esc(s.name)} (${tag}) ${online ? '●' : '○'}</option>`;
    }).join('');
    sel.innerHTML = stationOpts + `<option value="${WEBCAM_ID}">This Device (Webcam)</option>`;

    if (S.activeStationId === WEBCAM_ID) {
      sel.value = WEBCAM_ID;
      updateStationControls();
      if (S.activeTab === 'scanner') startStream(WEBCAM_ID);
    } else if (S.stations.length) {
      if (!S.activeStationId || !S.stations.find((s) => s.id === S.activeStationId)) S.activeStationId = S.stations[0].id;
      sel.value = S.activeStationId;
      updateStationControls();
      if (S.activeTab === 'scanner') startStream(S.activeStationId);
    } else {
      S.activeStationId = WEBCAM_ID;
      sel.value = WEBCAM_ID;
      updateStationControls();
      if (S.activeTab === 'scanner') startStream(WEBCAM_ID);
    }
  } catch (e) { toast(e.message, true); }
}

function updateStationControls() {
  const pill = $('st-status-pill');
  const webcam = isWebcamMode();
  $('btn-rotate').hidden = webcam;
  $('btn-focus-lock').hidden = webcam;
  $('btn-webcam-mirror').hidden = !webcam;
  $('btn-webcam-mirror').textContent = `Mirror: ${WEBCAM.mirror ? 'On' : 'Off'}`;
  if (!webcam) $('webcam-device').hidden = true;

  if (webcam) {
    $('btn-claim').hidden = true; $('btn-release').hidden = true;
    $('btn-st-rename').hidden = true; $('btn-st-forget').hidden = true;
    $('btn-capture').classList.toggle('dim', !WEBCAM.stream);
    $('btn-capture').title = 'Capture the card in view now (Space)';
    $('btn-autocap').textContent = `Auto-Scan: ${WEBCAM.auto ? 'On' : 'Off'}`;
    $('btn-autocap').classList.toggle('primary', WEBCAM.auto);
    if (!WEBCAM.stream) {
      pill.textContent = 'Webcam';
      pill.className = 'pill muted';
    }
    return;
  }

  const st = S.stations.find((s) => s.id === S.activeStationId);
  if (!st) {
    pill.textContent = 'No station'; pill.className = 'pill muted';
    $('btn-capture').classList.add('dim');
    $('btn-capture').title = 'No station selected';
    $('btn-claim').hidden = true; $('btn-release').hidden = true;
    $('btn-st-rename').hidden = true; $('btn-st-forget').hidden = true;
    return;
  }
  const online = !!st.connected;
  pill.textContent = online ? 'Online' : 'Offline';
  const noCamera = stationCamera();
  $('btn-capture').classList.toggle('dim', !!noCamera);
  $('btn-capture').title = noCamera || 'Capture the card in view now';
  pill.className = online ? 'pill' : 'pill muted';
  const shared = !st.owner_user_id;
  $('btn-claim').hidden = !(shared && st.active_user_id !== S.user?.id);
  $('btn-release').hidden = !(shared && st.active_user_id === S.user?.id);
  // Rename / forget: an admin, or the owner of a personal station
  const manages = S.user?.role === 'admin' || (!!st.owner_user_id && st.owner_user_id === S.user?.id);
  $('btn-st-rename').hidden = !manages;
  $('btn-st-forget').hidden = !manages || online;

  // Sync hardware state from live snapshot if present
  const liveState = st.live_state || {};
  if (typeof liveState.rotation === 'number') SCAN.rotation = liveState.rotation;
  if (typeof liveState.auto_capture_enabled === 'boolean') {
    S.autoCapture = liveState.auto_capture_enabled;
    $('btn-autocap').textContent = `Auto-Capture: ${S.autoCapture ? 'On' : 'Off'}`;
    $('btn-autocap').classList.toggle('primary', S.autoCapture);
  }
  renderStationSettings();
}

/* A station's own settings (Sharing & Stations > Settings): focus checks, scanning behaviour,
   the card dropper - for the station whose settings are open, not the one the Scanner page shows */
function settingsStation() {
  return (S.stations || []).find((s) => s.id === S.settingsStationId) || null;
}
function renderStationSettings() {
  const panel = $('station-settings');
  const st = settingsStation();
  if (!st) { panel.hidden = true; return; }
  panel.hidden = false;
  $('ss-name').textContent = st.name || st.id;
  $('ss-online').textContent = st.connected ? 'Online' : 'Offline';
  $('ss-online').className = st.connected ? 'pill' : 'pill muted';
  $('ss-offline-note').hidden = !!st.connected;
  const liveState = st.live_state || {};
  // Station settings: what the server keeps for it first (a change is kept there at once; the
  // live state only catches up at the station's next report, and showed the old value meanwhile),
  // then the station's own value, then the default
  const pick = (key, dflt) => (typeof st.settings?.[key] === typeof dflt ? st.settings[key]
    : (typeof liveState[key] === typeof dflt ? liveState[key] : dflt));
  $('chk-fast-scan').checked = pick('fast_scan_mode', true);
  $('chk-debug-trace').checked = pick('debug_trace_enabled', false);
  $('chk-stop-back').checked = st.settings?.stop_at_card_back !== false;
  $('chk-same-way').checked = st.settings?.cards_same_way === true;
  if (document.activeElement !== $('inp-refocus-n')) $('inp-refocus-n').value = pick('refocus_every', 0);
  if (document.activeElement !== $('inp-refocus-drop')) $('inp-refocus-drop').value = Math.round(pick('refocus_on_drop', 0) * 100);
  const drop = liveState.dropper || st.settings?.dropper || {};
  $('chk-dropper-en').checked = !!drop.enabled;
  $('btn-forget-feeder').hidden = !(drop.feeder || st.settings?.dropper?.feeder);
  const parts = [];
  if (drop.feeder?.name || drop.feeder?.ip) parts.push(`Feeder: ${drop.feeder.name || drop.feeder.ip}`);
  if (typeof drop.pulses === 'number') parts.push(`Drops: ${drop.pulses}`);
  if (drop.error) parts.push(`Error: ${drop.error}`);
  $('dropper-status').textContent = parts.join(' · ');
}
function openStationSettings(id) {
  if (S.settingsStationId !== id) $('feeders-list').innerHTML = '';
  S.settingsStationId = id;
  renderStationSettings();
  $('station-settings').scrollIntoView({ behavior: 'smooth', block: 'start' });
}
$('btn-ss-close').onclick = () => { S.settingsStationId = null; $('feeders-list').innerHTML = ''; renderStationSettings(); };
$('lnk-station-settings').onclick = () => {
  switchTab('sharing');
  const st = (S.stations || []).find((x) => x.id === S.activeStationId);
  if (st && canControlStation(st)) openStationSettings(st.id);
};
// After a change: both lists (the Scanner page's and Sharing & Stations') read again
async function reloadStations() {
  await loadStations();
  if (S.activeTab === 'sharing') await loadStationList();
  else renderStationSettings();
}

$('station-select').onchange = () => { S.activeStationId = $('station-select').value; previewIdlePaused = false; previewTouchedAt = Date.now(); updateStationControls(); startStream(S.activeStationId); };
$('webcam-device').onchange = () => {
  WEBCAM.deviceId = $('webcam-device').value;
  localStorage.setItem('cs_webcam_dev', WEBCAM.deviceId);
  stopWebcam();
  startWebcam();
};
$('btn-webcam-mirror').onclick = () => {
  WEBCAM.mirror = !WEBCAM.mirror;
  localStorage.setItem('cs_webcam_mirror', WEBCAM.mirror ? '1' : '0');
  $('btn-webcam-mirror').textContent = `Mirror: ${WEBCAM.mirror ? 'On' : 'Off'}`;
  if (WEBCAM.video) WEBCAM.video.classList.toggle('mirrored', WEBCAM.mirror);
};
$('btn-claim').onclick = async () => { await api(`/api/stations/${encodeURIComponent(S.activeStationId)}/claim`, { method: 'POST', body: JSON.stringify({}) }); toast('Station claimed'); loadStations(); };
$('btn-release').onclick = async () => { await api(`/api/stations/${encodeURIComponent(S.activeStationId)}/release`, { method: 'POST' }); toast('Station released'); loadStations(); };

async function sendStationCmd(method, args = [], kwargs = {}, stationId = S.activeStationId) {
  if (!stationId) { toast('No station selected', true); return null; }
  try {
    const res = await api(`/api/stations/${encodeURIComponent(stationId)}/command`, {
      method: 'POST',
      body: JSON.stringify({ method, args, kwargs }),
    });
    if (res.reply && res.reply.ok === false) {
      toast(res.reply.error || `Command ${method} failed`, true);
    }
    return res.reply;
  } catch (e) { toast(e.message, true); return null; }
}

async function sendStationSet(updates, stationId = S.activeStationId) {
  if (!stationId) { toast('No station selected', true); return false; }
  try {
    await api(`/api/stations/${encodeURIComponent(stationId)}/set`, {
      method: 'POST',
      body: JSON.stringify(updates),
    });
    return true;
  } catch (e) { toast(e.message, true); return false; }
}

/* A capture is now or never: with no station, an offline one or one with no camera, a click is
   ignored (told why) - never kept until a camera is chosen; one capture at a time */
function stationCamera() {
  const st = (S.stations || []).find((s) => s.id === S.activeStationId);
  if (!st) return 'No station selected';
  if (!st.connected) return 'The station is offline';
  if (!(st.live_state || {}).camera_type) return 'No camera on this station: choose one on its setup page (Sharing & Stations > Camera settings)';
  return null;
}
let captureBusy = false;
$('btn-capture').onclick = async () => {
  if (isWebcamMode()) {
    await captureWebcamFrame(false);
    return;
  }
  if (captureBusy) return;
  captureBusy = true;
  try {
    // What the page knows may be old (a camera chosen since): asked again before giving up
    if (stationCamera()) await loadStations();
    const why = stationCamera();
    if (why) { toast(why, true); return; }
    const r = await sendStationCmd('capture');
    if (r && r.ok === false) loadStations();
  } finally { captureBusy = false; }
};
function syncAutoCaptureBtn(on) {
  S.autoCapture = !!on;
  $('btn-autocap').textContent = `Auto-Capture: ${S.autoCapture ? 'On' : 'Off'}`;
  $('btn-autocap').classList.toggle('primary', S.autoCapture);
}
async function setAutoCapture(enabled, stationId = S.activeStationId) {
  if (stationId === WEBCAM_ID || (isWebcamMode() && stationId === S.activeStationId)) {
    WEBCAM.auto = !!enabled;
    WEBCAM.autoState = 'ready';
    WEBCAM.steadySince = 0;
    WEBCAM.steadyPct = 0;
    WEBCAM.noCardGray = null;
    $('btn-autocap').textContent = `Auto-Scan: ${WEBCAM.auto ? 'On' : 'Off'}`;
    $('btn-autocap').classList.toggle('primary', WEBCAM.auto);
    if (WEBCAM.auto) {
      startWebcamAutoLoop();
      setWebcamHud('Auto-Scan active — hold card steady inside the frame');
    } else {
      if (WEBCAM.autoTimer) { clearInterval(WEBCAM.autoTimer); WEBCAM.autoTimer = 0; }
      setWebcamHud('Hold card inside frame · Press Space or click Capture');
    }
    return true;
  }
  if (!stationId) { toast('No station selected', true); return false; }
  const prev = S.autoCapture;
  const next = !!enabled;
  try {
    await api(`/api/stations/${encodeURIComponent(stationId)}/auto-capture`, {
      method: 'POST',
      body: JSON.stringify({ enabled: next }),
    });
    syncAutoCaptureBtn(next);
    if (S.autoCapture) hideScanAlert();
    if (S.autoCapture && previewIdlePaused) startStream(stationId);
    return true;
  } catch (e) { syncAutoCaptureBtn(prev); toast(e.message, true); return false; }
}
$('btn-autocap').onclick = () => setAutoCapture(isWebcamMode() ? !WEBCAM.auto : !S.autoCapture);
$('btn-rotate').onclick = async () => {
  SCAN.rotation = (SCAN.rotation + 90) % 360;
  const r = await sendStationCmd('set_rotation', [SCAN.rotation]);
  if (r?.ok) toast(`Rotation: ${SCAN.rotation}°`);
};
$('btn-focus-lock').onclick = async () => {
  S.focusLocked = !S.focusLocked;
  $('btn-focus-lock').textContent = S.focusLocked ? 'Unlock Focus' : 'Lock Focus';
  $('btn-focus-lock').classList.toggle('primary', S.focusLocked);
  const r = await sendStationCmd('set_continuous_autofocus', [!S.focusLocked]);
  if (r && r.ok !== false) {
    toast(S.focusLocked ? 'Finding the sharpest focus on the card under the camera, then locking it…' : 'Focus unlocked: continuous autofocus');
  }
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
  const n = Math.max(0, Math.round(Number($('inp-refocus-n').value) || 0));
  const r = await sendStationCmd('set_refocus_every', [n], {}, S.settingsStationId);
  if (r?.ok) reloadStations();
  if (r?.ok) toast(n ? `Focus check every ${n} cards (and before the first card of a run)` : 'Focus check while scanning: off');
};
$('btn-set-refocus-drop').onclick = async () => {
  const pct = Math.max(0, Math.round(Number($('inp-refocus-drop').value) || 0));
  const r = await sendStationCmd('set_refocus_on_drop', [pct / 100], {}, S.settingsStationId);
  if (r?.ok) reloadStations();
  if (r?.ok) toast(pct ? `Refocus when cards get blurrier than ${pct}% of before` : 'Refocus on blurry cards: off');
};
const stationSwitch = (id, key, on, off) => {
  $(id).onchange = async () => {
    const v = $(id).checked;
    if (await sendStationSet({ [key]: v }, S.settingsStationId)) {
      toast(v ? on : off);
      reloadStations();
    } else {
      $(id).checked = !v;
    }
  };
};
stationSwitch('chk-fast-scan', 'fast_scan_mode', 'Fast scan on', 'Fast scan off: each card waits for its answer');
stationSwitch('chk-debug-trace', 'debug_trace_enabled', 'Debug trace on', 'Debug trace off');
stationSwitch('chk-stop-back', 'stop_at_card_back', 'A card back stops auto-capture', 'Card backs are read like any card');
stationSwitch('chk-same-way', 'cards_same_way', 'Cards read upright only', 'Cards read either way up');
$('btn-forget-feeder').onclick = async () => {
  if (!confirm('Forget the paired feeder? The dropper is switched off; pair a feeder again to use it.')) return;
  if (await sendStationSet({ dropper: { enabled: false, feeder: null, pair_key: null } }, S.settingsStationId)) {
    toast('Feeder forgotten');
    reloadStations();
  }
};
$('chk-dropper-en').onchange = async () => {
  const st = settingsStation();
  const cur = (st?.settings?.dropper && typeof st.settings.dropper === 'object') ? { ...st.settings.dropper } : {};
  cur.enabled = $('chk-dropper-en').checked;
  if (await sendStationSet({ dropper: cur }, S.settingsStationId)) {
    toast(`Card dropper ${cur.enabled ? 'enabled' : 'disabled'}`);
  } else {
    $('chk-dropper-en').checked = !cur.enabled;
  }
  reloadStations();
};
$('btn-drop-test').onclick = async () => {
  const r = await sendStationCmd('drop_card', [], {}, S.settingsStationId);
  if (r?.ok) toast(`Dropped card (pulse #${r.result})`);
};
$('btn-find-feeders').onclick = async () => {
  $('feeders-list').innerHTML = '<div class="muted">Searching LAN for feeders...</div>';
  const r = await sendStationCmd('find_feeders', [], {}, S.settingsStationId);
  const list = Array.isArray(r?.result) ? r.result : [];
  if (!list.length) { $('feeders-list').innerHTML = '<div class="muted">No network card feeders found on LAN.</div>'; return; }
  // Pairing takes the feeder's own key (the one set on its Wi-Fi page), passed through the station
  // once and kept nowhere; the feeder then takes a key of the station's own, which only feeds cards
  $('feeders-list').innerHTML = `
    <div class="row" style="padding:0.35rem 0">
      <label for="feeder-config-key">The feeder's key</label>
      <input type="password" id="feeder-config-key" autocomplete="off" spellcheck="false" style="max-width:14rem">
      <span class="muted">The key set on the feeder's own Wi-Fi page. Used once to pair, kept nowhere.</span>
    </div>` + list.map((f) => `
    <div class="row-between" style="padding:0.35rem 0;border-bottom:1px solid var(--border)">
      <span><strong>${esc(f.name || f.ip)}</strong> <span class="muted mono">${esc(f.ip)}</span> ${f.paired ? `<span class="pill">Paired${f.station ? ` with ${esc(f.station)}` : ''}</span>` : ''}</span>
      <button class="sm primary" data-pair-ip="${esc(f.ip)}">Pair &amp; Use</button>
    </div>`).join('');
  $('feeders-list').querySelectorAll('[data-pair-ip]').forEach((btn) => {
    btn.onclick = async () => {
      const key = $('feeder-config-key').value;
      if (!key) { toast("Type the feeder's key first", true); $('feeder-config-key').focus(); return; }
      btn.disabled = true;
      try {
        const stationId = S.settingsStationId;
        const pr = await sendStationCmd('pair_feeder', [btn.dataset.pairIp, key], {}, stationId);
        // The feeder and the key it took come from the station's answer (never made up here)
        const paired = pr?.ok ? pr.result : null;
        if (!paired?.feeder || !paired?.pair_key) return;
        const st = (S.stations || []).find((s) => s.id === stationId);
        const cur = (st?.settings?.dropper && typeof st.settings.dropper === 'object') ? { ...st.settings.dropper } : {};
        if (await sendStationSet({ dropper: { ...cur, enabled: true, feeder: paired.feeder, pair_key: paired.pair_key } }, stationId)) {
          $('feeder-config-key').value = '';
          $('feeders-list').innerHTML = '';
          toast(`Paired with ${paired.feeder.name || paired.feeder.ip}`);
          reloadStations();
        }
      } finally {
        btn.disabled = false;
      }
    };
  });
};

/* ---- Scan State, Preferences, Staging Tray & Review Queue ---- */
function updateQueuePill(n) {
  const pill = $('scan-queue-pill');
  if (!pill) return;
  const cnt = Number(n) || 0;
  setCount(pill, `Queue: ${cnt}`);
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
    SCAN.reviewUndo = res.review_undo || null;
    SCAN.aiSearch = !!res.ai_search;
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
    SCAN.reviewUndo = res.review_undo || null;
    SCAN.aiSearch = !!res.ai_search;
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
  if ($('pref-dup-ms')) $('pref-dup-ms').value = p.duplicate_guard_ms ?? 1000;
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
  if ($('pref-dup-ms')) SCAN.prefs.duplicate_guard_ms = Math.min(60000, Math.max(0, Math.round(Number($('pref-dup-ms').value) || 0)));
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
  if (S.activeTab !== 'scanner') return;
  const tag = document.activeElement?.tagName || '';
  if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === 'z' && !['INPUT', 'TEXTAREA'].includes(tag)) {
    ev.preventDefault();
    undoLastScan();
  } else if (ev.code === 'Space' && isWebcamMode() && !ev.ctrlKey && !ev.metaKey && !ev.altKey
    && !['INPUT', 'TEXTAREA', 'SELECT', 'BUTTON'].includes(tag) && !$('modal-root')?.innerHTML) {
    ev.preventDefault();
    captureWebcamFrame(false);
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
  row.dataset.tray = it.id;
  const capImg = it.capture_file ? `<img class="cap-thumb" src="/api/collection/captures/${encodeURIComponent(it.capture_file)}" title="Camera capture" loading="lazy">` : '';
  const artImg = it.image_uri ? `<img class="art-thumb" src="${esc(it.image_uri)}" loading="lazy">` : '';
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
        <option value="surge" ${it.finish === 'surge' ? 'selected' : ''}>Surge Foil</option>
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
  // A picture shown big only while its own thumbnail is under the mouse (not the whole row):
  // the card's picture over the card's thumbnail, the camera's capture over the capture's
  expandable(row.querySelector('img.cap-thumb'), it.capture_file ? `/api/collection/captures/${encodeURIComponent(it.capture_file)}` : null);
  expandable(row.querySelector('img.art-thumb'), it.image_uri ? it.image_uri.replace('/normal/', '/large/') : null);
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

// Captures that reached the server and are being read: shown, when the reading takes over 250 ms,
// with their photo ("Reading…") above the scanned cards, until their reading arrives (card_captured). One still
// unread after 30 s says so (a long queue, or the reading failed); after 10 min it is dropped
const READING_SHOW_MS = 250;
const READING_SLOW_MS = 30000;
const READING_DROP_MS = 600000;
let readingTimer = null;
function renderReadingRows() {
  const box = $('scan-reading');
  if (!box) return;
  const now = Date.now();
  for (const [id, r] of SCAN.reading) if (now - r.at > READING_DROP_MS) SCAN.reading.delete(id);
  const items = [...SCAN.reading.entries()].filter(([, r]) => now - r.at >= READING_SHOW_MS).sort((a, b) => b[1].at - a[1].at);
  const have = new Map([...box.children].map((el) => [el.dataset.capture, el]));
  for (const [id, el] of have) if (!SCAN.reading.has(id)) el.remove();
  let prev = null;
  for (const [id, r] of items) {
    let el = have.get(id);
    if (!el) {
      el = document.createElement('div');
      el.className = 'scan-card-row reading-row';
      el.dataset.capture = id;
      el.innerHTML = `<img class="cap-thumb" src="/api/collection/captures/${encodeURIComponent(r.file)}" alt="Camera capture">
        <div style="flex:1;min-width:0"><div class="reading-label"></div>
        <div class="muted">${r.station ? esc(r.station) : ''}</div></div>`;
      expandable(el.querySelector('img'), `/api/collection/captures/${encodeURIComponent(r.file)}`);
    }
    const slow = now - r.at > READING_SLOW_MS;
    el.classList.toggle('slow', slow);
    el.querySelector('.reading-label').textContent = slow ? 'Still waiting to be read (see the queue count)' : 'Reading…';
    if (prev ? prev.nextSibling !== el : box.firstChild !== el) box.insertBefore(el, prev ? prev.nextSibling : box.firstChild);
    prev = el;
  }
  clearTimeout(readingTimer);
  if (SCAN.reading.size) readingTimer = setTimeout(renderReadingRows, items.length < SCAN.reading.size ? READING_SHOW_MS : 5000);
}

function renderScanRightPanel() {
  hideHoverPreview();
  const trayCnt = SCAN.tray.reduce((a, i) => a + (i.quantity || 1), 0);
  const revCnt = SCAN.review.length;
  setCount($('tray-badge'), String(trayCnt));
  const rb = $('review-badge');
  setCount(rb, String(revCnt));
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
    const cmpLoc = (a, b) => a.localeCompare(b, undefined, { sensitivity: 'base', numeric: true });
    const regularLocs = (info.locations || []).filter((l) => !decksSet.has(l.toLowerCase())).sort(cmpLoc);
    const deckLocs = [...(info.decks || [])].sort(cmpLoc);
    const defaultLoc = SCAN.prefs.default_location || '';

    const optHtml = [
      '<option value="">— No location (or type a new one below) —</option>',
      ...(regularLocs.length ? [`<optgroup label="Locations">${regularLocs.map((l) => `<option value="${esc(l)}" ${l === defaultLoc ? 'selected' : ''}>${esc(l)}</option>`).join('')}</optgroup>`] : []),
      ...(deckLocs.length ? [`<optgroup label="Decks">${deckLocs.map((d) => `<option value="${esc(d)}" ${d === defaultLoc ? 'selected' : ''}>${esc(d)}</option>`).join('')}</optgroup>`] : []),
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

/* ---- Review workspace (legacy review desk, Phase 13) ----
   The queue as a strip of thumbnails; Prev / Next move without deleting; the item's reason;
   the capture with a zoom of its collector line (★ foil / • non-foil marker); the picture's
   candidates (1-5) and a search (name, set, number, treatment, All printings); a quantity per
   finish; Undo of the latest approval. A scan arriving re-draws only the strip: what was typed
   and picked stays. */
const REV = {
  id: null,          // the item shown
  index: 0,          // its place, to stay there when it goes
  rot: 0,            // 0 or 180
  card: null,        // the printing picked
  qty: {},           // finish -> quantity
  visual: [],        // the picture's candidates
  searchTop: null,   // the search's first card
  searchExact: null, // ... when it was found by set and number as read
  byHand: false,     // a card was picked by hand: no default replaces it
  treatments: null,  // the Treatment filter's choices (loaded once)
  keys: false,       // the keyboard listener is registered
};

function reviewReasonInfo(reason) {
  const raw = (reason || '').toLowerCase();
  if (raw.includes('finish')) return { label: 'Check the finish (foil ★ / non-foil • not read)', cls: 'warn' };
  if (raw.includes('sent back')) return { label: reason, cls: 'info' };
  if (raw.includes('duplicate') || raw.includes('double')) return { label: reason, cls: 'warn' };
  if (raw.includes('no card') || raw.includes('not read') || raw.includes('not found') || raw.includes('unidentified')) return { label: reason || 'Not identified', cls: 'err' };
  return { label: reason || 'To check', cls: '' };
}

function reviewCaptureUrl(item) {
  return `/api/collection/captures/${encodeURIComponent(item.capture_file)}`;
}

function cardFinishKeys(card) {
  const isSurge = !!(card && Array.isArray(card.treatments) && card.treatments.includes('Surge Foil'));
  const list = (card && card.finishes && card.finishes.length ? card.finishes : ['nonfoil', 'foil'])
    .map((f) => (f === 'nonfoil' ? 'regular' : (f === 'foil' && isSurge ? 'surge' : f)))
    .filter((f) => ['regular', 'foil', 'surge', 'etched'].includes(f));
  return list.length ? list : ['regular'];
}
const FINISH_LABEL = { regular: 'Non-foil', foil: 'Foil', surge: 'Surge Foil', etched: 'Etched' };

function reviewCurrent() {
  return SCAN.review.find((r) => r.id === REV.id) || null;
}

function renderReviewWorkspace() {
  const ws = $('review-workspace');
  if (!ws) return;
  if (!SCAN.review.length) {
    REV.id = null;
    ws.dataset.item = '';
    ws.innerHTML = `<div class="empty-state">Review queue is empty — all scans matched!
      ${SCAN.reviewUndo ? `<div style="margin-top:0.6rem"><button class="sm" id="rev-undo">Undo: ${esc(SCAN.reviewUndo)}</button></div>` : ''}</div>`;
    if ($('rev-undo')) $('rev-undo').onclick = undoReviewApproval;
    return;
  }
  // The item shown stays shown (a new scan only adds a thumbnail); gone, the one now in its place
  if (!reviewCurrent()) {
    const at = Math.min(REV.index, SCAN.review.length - 1);
    openReviewItem(SCAN.review[Math.max(0, at)].id);
    return;
  }
  if (ws.dataset.item !== String(REV.id)) {
    openReviewItem(REV.id);
    return;
  }
  renderReviewStrip();
}

function renderReviewStrip() {
  const strip = $('rev-strip');
  if (!strip) return;
  REV.index = SCAN.review.findIndex((r) => r.id === REV.id);
  const max = 80;
  const start = Math.max(0, Math.min(REV.index - 10, SCAN.review.length - max));
  const shown = SCAN.review.slice(start, start + max);
  strip.innerHTML = shown.map((q, k) => {
    const n = start + k + 1;
    const info = reviewReasonInfo(q.reason);
    const title = `#${n}: ${q.ocr_name || 'not read'} — ${q.reason || ''}`;
    return `<button type="button" class="rev-thumb${q.id === REV.id ? ' current' : ''}" data-rev="${q.id}" title="${esc(title)}">
        <img src="${reviewCaptureUrl(q)}" alt="" loading="lazy">
        <span class="rev-thumb-n">${n}</span><span class="rev-dot ${info.cls}"></span></button>`;
  }).join('') + (SCAN.review.length > start + max ? `<span class="muted rev-more">+${SCAN.review.length - start - max} more</span>` : '');
  strip.querySelectorAll('[data-rev]').forEach((b) => { b.onclick = () => openReviewItem(Number(b.dataset.rev)); });
  const cur = strip.querySelector('.rev-thumb.current');
  if (cur) {
    // Keep the current thumbnail in the strip's view (scrolling the strip only, never the page)
    const box = strip.getBoundingClientRect();
    const at = cur.getBoundingClientRect();
    if (at.top < box.top) strip.scrollTop -= box.top - at.top + 2;
    else if (at.bottom > box.bottom) strip.scrollTop += at.bottom - box.bottom + 2;
  }
  $('rev-pos').textContent = `${REV.index + 1} of ${SCAN.review.length}`;
  $('rev-prev').disabled = $('rev-next').disabled = SCAN.review.length < 2;
  const undo = $('rev-undo');
  undo.hidden = !SCAN.reviewUndo;
  undo.textContent = SCAN.reviewUndo ? `Undo: ${SCAN.reviewUndo}` : 'Undo';
}

function stepReview(delta) {
  if (SCAN.review.length < 2) return;
  const i = SCAN.review.findIndex((r) => r.id === REV.id);
  const next = SCAN.review[(i + delta + SCAN.review.length) % SCAN.review.length];
  openReviewItem(next.id);
}

async function loadTreatments() {
  if (REV.treatments) return REV.treatments;
  try { REV.treatments = (await api('/api/cards/treatments')).treatments || []; } catch { REV.treatments = []; }
  return REV.treatments;
}

function openReviewItem(id) {
  hideHoverPreview();
  const cur = SCAN.review.find((r) => r.id === id);
  if (!cur) return;
  REV.id = id;
  REV.index = SCAN.review.indexOf(cur);
  REV.rot = 0;
  REV.card = null;
  REV.qty = {};
  REV.visual = [];
  REV.searchTop = REV.searchExact = null;
  REV.byHand = false;
  const ws = $('review-workspace');
  ws.dataset.item = String(id);
  const info = reviewReasonInfo(cur.reason);
  const marker = cur.ocr_foil === 'surge' ? '★ surge foil' : cur.ocr_foil === 'foil' ? '★ foil' : cur.ocr_foil === 'regular' ? '• non-foil' : 'not read';
  const read = [cur.ocr_name || 'no name', cur.ocr_set ? cur.ocr_set.toUpperCase() : '', cur.ocr_number ? '#' + cur.ocr_number : ''].filter(Boolean).join(' · ');
  const created = (cur.created_at || '').replace('T', ' ').slice(0, 19);
  ws.innerHTML = `
    <div class="review-workspace">
      <div class="rev-strip" id="rev-strip"></div>
      <div class="row-between rev-head">
        <div class="row" style="gap:0.3rem">
          <button class="sm" id="rev-prev" title="Previous item, without deleting (←)">&lsaquo;</button>
          <span class="pill" id="rev-pos"></span>
          <button class="sm" id="rev-next" title="Next item, without deleting (→)">&rsaquo;</button>
        </div>
        <div class="row" style="gap:0.3rem">
          <button class="sm" id="rev-undo" hidden title="Take back the latest approval and review that card again">Undo</button>
          <button class="sm danger" id="rev-discard" title="Remove this capture from the queue without adding it">Delete</button>
        </div>
      </div>
      <div class="rev-reason ${info.cls}">${esc(info.label)}</div>
      <div class="muted rev-label">Collector line &amp; ★/• marker <span id="rev-corner-scale"></span></div>
      <canvas class="rev-corner" id="rev-corner" title="The capture's collector line in its real pixels, enlarged (click: the whole capture)"></canvas>
      <div class="rev-body">
        <div class="rev-photo-col">
          <div class="rev-photo-wrap"><img id="rev-photo" src="${reviewCaptureUrl(cur)}" alt="Captured card" title="Zoom (Z)"></div>
          <div class="row" style="gap:0.3rem">
            <button class="sm" id="rev-rot" title="Rotate 180° (R)">Rotate 180°</button>
            <button class="sm" id="rev-zoom" title="Full size (Z)">Zoom</button>
          </div>
        </div>
        <div class="rev-side">
          <div class="muted rev-label">Read</div>
          <div class="rev-read">${esc(read)}</div>
          <div class="muted" style="font-size:0.78rem">Marker: ${esc(marker)}${cur.station_id ? ` · ${esc(cur.station_id)}` : ''}${created ? ` · ${esc(created)}` : ''}</div>
          ${cur.ocr_foil !== 'foil' && cur.ocr_foil !== 'surge' && cur.ocr_foil !== 'regular' ? '<div class="rev-hint">The foil marker was not read: check the finish before adding.</div>' : ''}
          <div class="muted rev-label" style="margin-top:0.45rem">The picture looks like <span class="kbd">1</span>–<span class="kbd">5</span></div>
          <div class="review-candidates rev-visual" id="rev-visual"><div class="muted">Looking…</div></div>
        </div>
      </div>
      <div class="rev-search">
        <input id="rev-q" value="${esc(cur.ocr_name || '')}" placeholder="Card name">
        <input id="rev-set" value="${esc(cur.ocr_set || '')}" placeholder="Set" maxlength="6">
        <input id="rev-num" value="${esc(cur.ocr_number || '')}" placeholder="No.">
        <select id="rev-treat" title="Treatment"><option value="">Any treatment</option></select>
        <button class="sm primary" id="rev-search-go">Search</button>
        <button class="sm" id="rev-all" title="Every printing of this card name">All printings</button>
        ${SCAN.aiSearch ? '<button class="sm" id="rev-ai" title="Send this picture to the AI provider chosen in Settings and show its guess">Search with AI</button>' : ''}
      </div>
      <div class="review-candidates" id="rev-cands"></div>
      <div class="rev-decide">
      <div class="rev-pick" id="rev-pick"><div class="muted">Pick a card above (double-click: pick and add).</div></div>
      <div class="row rev-add">
        <select id="rev-cond">${['Near Mint', 'Lightly Played', 'Moderately Played', 'Heavily Played', 'Damaged']
          .map((c) => `<option ${c === (SCAN.prefs.default_condition || 'Near Mint') ? 'selected' : ''}>${c}</option>`).join('')}</select>
        <input id="rev-loc" value="${esc(SCAN.prefs.default_location || '')}" placeholder="Location" style="width:120px">
        <button class="primary" id="rev-approve" disabled title="Add, then the next item (Ctrl+Enter)">${SCAN.prefs.staging_mode ? 'Add to Scanned' : 'Add to Collection'} &amp; Next</button>
      </div>
      </div>
      <div class="muted rev-keys"><span class="kbd">←</span><span class="kbd">→</span> item · <span class="kbd">1</span>–<span class="kbd">5</span> candidate · <span class="kbd">F</span> finish · <span class="kbd">R</span> rotate · <span class="kbd">Z</span> zoom · <span class="kbd">Ctrl</span>+<span class="kbd">Enter</span> add</div>
    </div>`;
  renderReviewStrip();
  ensureReviewKeys();
  loadTreatments().then((list) => {
    const sel = $('rev-treat');
    if (!sel || REV.id !== id) return;
    sel.innerHTML = '<option value="">Any treatment</option>' + list.map((t) => `<option value="${esc(t.key)}">${esc(t.label)}</option>`).join('');
  });

  $('rev-prev').onclick = () => stepReview(-1);
  $('rev-next').onclick = () => stepReview(1);
  $('rev-undo').onclick = undoReviewApproval;
  $('rev-rot').onclick = rotateReview;
  $('rev-zoom').onclick = zoomReview;
  $('rev-photo').onclick = zoomReview;
  $('rev-corner').onclick = zoomReview;
  loadReviewPicture(cur);
  $('rev-discard').onclick = async () => {
    try {
      await api('/api/review/' + cur.id, { method: 'DELETE' });
      toast('Capture deleted');
      await loadScanState();
    } catch (e) { toast(e.message, true); }
  };
  $('rev-search-go').onclick = () => runReviewSearch();
  $('rev-all').onclick = () => reviewAllPrintings();
  ['rev-q', 'rev-set', 'rev-num'].forEach((k) => { $(k).onkeydown = (e) => { if (e.key === 'Enter' && !e.ctrlKey && !e.metaKey) runReviewSearch(); }; });
  $('rev-treat').onchange = () => runReviewSearch();
  $('rev-approve').onclick = approveReview;
  if ($('rev-ai')) $('rev-ai').onclick = () => reviewAskAi(cur);

  // The picture's candidates first; a search with what was read beside them
  (async () => {
    let vis = [];
    try { vis = (await api(`/api/review/${id}/candidates`)).candidates || []; } catch { /* no image index */ }
    if (REV.id !== id) return;
    REV.visual = vis.slice(0, 5);
    renderCandTiles('rev-visual', REV.visual, true);
    chooseDefaultPick();
  })();
  if (cur.ocr_name || cur.ocr_set) runReviewSearch();
  else $('rev-cands').innerHTML = '<div class="muted">Nothing was read: search by name, or set and number.</div>';
}

function renderCandTiles(boxId, cards, numbered, labelPrefix = '') {
  const box = $(boxId);
  if (!box) return;
  if (!cards.length) {
    box.innerHTML = `<div class="muted">${numbered ? 'No picture match (no image index, or nothing close).' : 'No card found: try another name, set or number.'}</div>`;
    return;
  }
  box.innerHTML = '';
  cards.forEach((c, idx) => {
    const d = document.createElement('div');
    d.className = 'review-cand' + (REV.card && REV.card.id === c.id ? ' active' : '');
    d.dataset.card = c.id;
    const sim = typeof c.similarity === 'number' ? ` · ${Math.round(c.similarity * 100)}%` : '';
    const tags = (c.treatments || []).map((t) => `<span class="rev-tag">${esc(t)}</span>`).join('');
    d.innerHTML = `${numbered ? `<span class="rev-cand-n">${idx + 1}</span>` : ''}${c.image_uri ? `<img src="${esc(c.image_uri)}" loading="lazy">` : ''}
      <div class="rc-name" title="${esc(c.name)}">${esc(c.name)}</div>
      <div class="rc-sub">${esc(labelPrefix)}${esc((c.set_code || '').toUpperCase())} #${esc(c.collector_number)}${sim}</div>${tags ? `<div class="rev-tags">${tags}</div>` : ''}`;
    if (c.image_uri) {
      const sub = [
        `${(c.set_code || '').toUpperCase()} #${c.collector_number || ''}`.trim(),
        c.set_name || '',
        ...(c.treatments || []),
        typeof c.similarity === 'number' ? `${Math.round(c.similarity * 100)}% match` : '',
      ].filter(Boolean).join(' · ');
      d.onmouseenter = (ev) => showHoverPreview(c.image_uri, ev, {
        compare: true,
        anchor: $('review-workspace'),
        title: c.name || '',
        sub,
      });
      d.onmouseleave = hideHoverPreview;
    }
    d.onclick = () => pickReviewCard(c, true);
    // The tile is the big target: a double-click adds it at once - unless the finish was not read,
    // then it is picked and the finish buttons ask to be checked
    d.ondblclick = () => {
      const kept = REV.card && REV.card.id === c.id && REV.finishByHand;
      if (!kept) pickReviewCard(c, true);
      const cur = reviewCurrent();
      const finishSure = kept || cardFinishKeys(c).length === 1
        || (cur && !String(cur.reason || '').toLowerCase().includes('finish') && (cur.ocr_foil === 'foil' || cur.ocr_foil === 'surge' || cur.ocr_foil === 'regular'));
      if (cur && finishSure) {
        approveReview();
      } else {
        document.querySelectorAll('#rev-pick .rev-qty-pick').forEach((b) => pulse(b));
        toast('Check the finish (★ foil or • non-foil), then Add', true);
      }
    };
    box.appendChild(d);
  });
}

// The card picked until one is picked by hand, whichever answer comes first: the printing the
// set and number as read name, else the picture's closest, else the search's first
function chooseDefaultPick() {
  if (REV.byHand) return;
  const c = REV.searchExact || REV.visual[0] || REV.searchTop;
  if (c && (!REV.card || REV.card.id !== c.id)) pickReviewCard(c, false);
}

function pickReviewCard(card, byHand) {
  if (byHand) REV.byHand = true;
  const cur = reviewCurrent();
  if (!cur) return;
  if (!REV.card || REV.card.id !== card.id) REV.finishByHand = false;
  REV.card = card;
  document.querySelectorAll('#review-workspace .review-cand').forEach((x) => {
    x.classList.toggle('active', x.dataset.card === card.id);
    if (x.dataset.card === card.id && byHand) pulse(x);
  });
  const keys = cardFinishKeys(card);
  // One copy, in the finish the marker read when the printing has it
  const read = (cur.ocr_foil === 'foil' || cur.ocr_foil === 'surge')
    ? (keys.includes('surge') ? 'surge' : keys.includes('foil') ? 'foil' : 'etched')
    : 'regular';
  const start = keys.includes(read) ? read : keys[0];
  REV.qty = {};
  keys.forEach((k) => { REV.qty[k] = k === start ? 1 : 0; });
  renderReviewPick();
}

function renderReviewPick() {
  const box = $('rev-pick');
  const c = REV.card;
  if (!box || !c) return;
  const keys = Object.keys(REV.qty);
  const price = (k) => (k === 'foil' || k === 'surge' ? c.price_usd_foil : k === 'etched' ? c.price_usd_etched : c.price_usd);
  box.innerHTML = `
    <div class="rev-pick-head"><strong>${esc(c.name)}</strong> <span class="muted">${esc((c.set_code || '').toUpperCase())} #${esc(c.collector_number)} · ${esc(c.set_name || '')}</span>
      ${(c.treatments || []).map((t) => `<span class="rev-tag">${esc(t)}</span>`).join('')}</div>
    <div class="rev-qty-grid">${keys.map((k) => `
      <div class="rev-qty ${k === 'surge' ? 'foil' : k}${REV.qty[k] > 0 ? ' on' : ''}">
        <button type="button" class="rev-qty-pick" data-one="${k}" title="One ${FINISH_LABEL[k]} copy only (F switches)">${k === 'foil' || k === 'surge' ? '★' : k === 'etched' ? '◆' : '•'} ${FINISH_LABEL[k]}${price(k) != null ? ` <span class="muted">${fmtMoney(price(k))}</span>` : ''}</button>
        <div class="rev-stepper">
          <button type="button" class="sm" data-dec="${k}" aria-label="One fewer">−</button>
          <input type="number" min="0" max="999" value="${REV.qty[k]}" data-qty="${k}" aria-label="${FINISH_LABEL[k]} quantity">
          <button type="button" class="sm" data-inc="${k}" aria-label="One more">+</button>
        </div>
      </div>`).join('')}</div>`;
  box.querySelectorAll('[data-one]').forEach((b) => { b.onclick = () => pickSingleFinish(b.dataset.one); });
  box.querySelectorAll('[data-dec]').forEach((b) => { b.onclick = () => setFinishQty(b.dataset.dec, REV.qty[b.dataset.dec] - 1); });
  box.querySelectorAll('[data-inc]').forEach((b) => { b.onclick = () => setFinishQty(b.dataset.inc, REV.qty[b.dataset.inc] + 1); });
  box.querySelectorAll('[data-qty]').forEach((i) => { i.onchange = () => setFinishQty(i.dataset.qty, parseInt(i.value, 10) || 0); });
  updateApproveButton();
}

function setFinishQty(k, n) {
  REV.finishByHand = true;
  REV.qty[k] = Math.max(0, Math.min(999, n));
  renderReviewPick();
}

function pickSingleFinish(k) {
  REV.finishByHand = true;
  Object.keys(REV.qty).forEach((f) => { REV.qty[f] = f === k ? 1 : 0; });
  renderReviewPick();
}

function updateApproveButton() {
  const total = Object.values(REV.qty).reduce((a, n) => a + n, 0);
  $('rev-approve').disabled = !REV.card || total < 1;
}

async function runReviewSearch() {
  const id = REV.id;
  const q = $('rev-q').value.trim();
  const set = $('rev-set').value.trim();
  const num = $('rev-num').value.trim();
  const treat = $('rev-treat').value;
  if (!q && !set) { $('rev-cands').innerHTML = '<div class="muted">Type a card name, or a set (and number).</div>'; return; }
  $('rev-cands').innerHTML = '<div class="muted">Searching…</div>';
  const p = new URLSearchParams({ q, set, limit: '24' });
  if (num && set) p.set('number', num);
  if (treat) p.set('treatment', treat);
  try {
    let cards = (await api('/api/cards/search?' + p)).cards || [];
    // A misread number: the name and set alone
    if (!cards.length && num && set && !treat) {
      p.delete('number');
      cards = (await api('/api/cards/search?' + p)).cards || [];
    }
    if (REV.id !== id) return;
    renderCandTiles('rev-cands', cards, false);
    REV.searchTop = cards[0] || null;
    REV.searchExact = p.has('number') && cards.length ? cards[0] : null;
    chooseDefaultPick();
  } catch (e) {
    if (REV.id === id) $('rev-cands').innerHTML = `<div class="muted">${esc(e.message)}</div>`;
  }
}

async function reviewAllPrintings() {
  const id = REV.id;
  const name = (REV.card && REV.card.name) || $('rev-q').value.trim();
  if (!name) { toast('Pick a card or type its name first', true); return; }
  $('rev-cands').innerHTML = '<div class="muted">Every printing…</div>';
  try {
    const res = await api(`/api/cards/printings?name=${encodeURIComponent(name)}&limit=200`);
    if (REV.id !== id) return;
    const treat = $('rev-treat').value;
    const label = treat && REV.treatments ? (REV.treatments.find((t) => t.key === treat) || {}).label : '';
    let cards = res.cards || [];
    if (label) cards = cards.filter((c) => (c.treatments || []).includes(label) || (treat === 'regular' && !(c.treatments || []).length));
    renderCandTiles('rev-cands', cards, false);
    if (!cards.length) $('rev-cands').innerHTML = `<div class="muted">No printing named “${esc(name)}”${label ? ` with ${esc(label)}` : ''}.</div>`;
  } catch (e) {
    if (REV.id === id) $('rev-cands').innerHTML = `<div class="muted">${esc(e.message)}</div>`;
  }
}

async function reviewAskAi(cur) {
  const btn = $('rev-ai');
  btn.disabled = true;
  $('rev-cands').innerHTML = '<div class="muted">Asking the AI…</div>';
  try {
    const res = await api(`/api/review/${cur.id}/ai`, { method: 'POST', body: '{}' });
    if (REV.id !== cur.id) return;
    const g = res.guess || {};
    if (g.name) $('rev-q').value = g.name;
    if (g.set_code) $('rev-set').value = g.set_code;
    if (g.collector_number) $('rev-num').value = g.collector_number;
    if (res.card) {
      renderCandTiles('rev-cands', [res.card], false, 'AI · ');
      pickReviewCard(res.card, true);
      if (g.foil && REV.qty.foil !== undefined) pickSingleFinish('foil');
      if (res.disagrees != null) {
        $('rev-cands').insertAdjacentHTML('beforeend', '<div class="muted" style="font-size:0.8rem">The picture index sees a different card: check before adding.</div>');
      }
    } else if (g.name || g.set_code) {
      toast(`The AI says "${g.name || '?'}"${g.set_code ? ` (${g.set_code} #${g.collector_number || '?'})` : ''}: not found as such, searching`);
      await runReviewSearch();
    } else {
      $('rev-cands').innerHTML = '<div class="muted">The AI could not name this card.</div>';
    }
  } catch (e) {
    if (REV.id === cur.id) $('rev-cands').innerHTML = `<div class="muted">${esc(e.message)}</div>`;
  } finally { btn.disabled = false; }
}

function rotateReview() {
  REV.rot = REV.rot ? 0 : 180;
  $('rev-photo').style.transform = REV.rot ? 'rotate(180deg)' : '';
  // Upside down, the collector line is at the top right: the enlargement follows it
  drawReviewCorner();
}

// The capture as decoded once per item: the collector-line enlargement and the zoom draw its pixels
function loadReviewPicture(cur) {
  const url = reviewCaptureUrl(cur);
  if (REV.picture && REV.picture.url === url) { drawReviewCorner(); return; }
  const img = new Image();
  REV.picture = { url, img, ready: false };
  img.onload = () => { if (REV.picture && REV.picture.img === img) { REV.picture.ready = true; drawReviewCorner(); } };
  img.src = url;
}

// Draw `img` turned 180° or not into a canvas of the given part (sx, sy, sw, sh of the turned picture)
function drawTurned(canvas, img, rot, sx, sy, sw, sh) {
  canvas.width = Math.max(1, Math.round(sw));
  canvas.height = Math.max(1, Math.round(sh));
  const ctx = canvas.getContext('2d');
  ctx.imageSmoothingEnabled = false;
  if (rot) {
    // the turned picture's (sx, sy) is the original's (W - sx - sw, H - sy - sh), turned
    ctx.translate(canvas.width, canvas.height);
    ctx.rotate(Math.PI);
    ctx.drawImage(img, img.naturalWidth - sx - sw, img.naturalHeight - sy - sh, sw, sh, 0, 0, canvas.width, canvas.height);
  } else {
    ctx.drawImage(img, sx, sy, sw, sh, 0, 0, canvas.width, canvas.height);
  }
}

// The collector line (set code, ★/•, number) in the capture's own pixels, enlarged with square
// pixels: no smoothing that would blur a 5-pixel star into a dot, and never shown smaller than it is
function drawReviewCorner() {
  const canvas = $('rev-corner');
  const pic = REV.picture;
  if (!canvas || !pic || !pic.ready) return;
  const { img } = pic;
  const W = img.naturalWidth, H = img.naturalHeight;
  const sx = W * 0.015, sw = W * 0.25, sy = H * 0.915, sh = H * 0.075;
  drawTurned(canvas, img, REV.rot, sx, sy, sw, sh);
  const scale = canvas.clientWidth / canvas.width;
  const label = $('rev-corner-scale');
  if (label) label.textContent = scale > 0 ? `(×${scale.toFixed(1)}, ${W}×${H} capture)` : '';
}

// The whole capture at twice its size or more, square pixels, scrolled to the collector line
function zoomReview(ev) {
  const cur = reviewCurrent();
  if (!cur) return;
  if ($('rev-zoom-view')) { closeReviewZoom(); return; }
  const pic = REV.picture;
  if (!pic || !pic.ready) return;
  const { img } = pic;
  const el = document.createElement('div');
  el.id = 'rev-zoom-view';
  el.className = 'rev-zoom-view';
  el.title = 'Close (Z, Esc or click)';
  const canvas = document.createElement('canvas');
  drawTurned(canvas, img, REV.rot, 0, 0, img.naturalWidth, img.naturalHeight);
  const fit = Math.min(window.innerWidth / img.naturalWidth, window.innerHeight / img.naturalHeight);
  const scale = Math.max(2, Math.ceil(fit));
  canvas.style.width = `${img.naturalWidth * scale}px`;
  canvas.style.height = `${img.naturalHeight * scale}px`;
  el.appendChild(canvas);
  el.onclick = closeReviewZoom;
  document.body.appendChild(el);
  el.scrollTop = el.scrollHeight;
  el.scrollLeft = 0;
  // Grown from the picture (or the collector line) it was opened from
  const from = (ev && ev.currentTarget && ev.currentTarget.id === 'rev-corner') ? $('rev-corner') : $('rev-photo');
  if (from) flipBetween(canvas, from.getBoundingClientRect());
}
function closeReviewZoom() { const z = $('rev-zoom-view'); if (z) z.remove(); }

async function approveReview() {
  const cur = reviewCurrent();
  const card = REV.card;
  if (!cur || !card) return;
  const finishes = Object.entries(REV.qty).filter(([, n]) => n > 0).map(([finish, quantity]) => ({ finish, quantity }));
  if (!finishes.length) return;
  $('rev-approve').disabled = true;
  try {
    const res = await api(`/api/review/${cur.id}/approve`, {
      method: 'POST',
      body: JSON.stringify({
        card_id: card.id,
        finishes,
        condition: $('rev-cond').value,
        location: $('rev-loc').value.trim(),
        destination: SCAN.prefs.staging_mode ? 'tray' : 'collection',
      }),
    });
    playTone('ok');
    const copies = finishes.reduce((a, f) => a + f.quantity, 0);
    toast(`Added ${copies > 1 ? copies + '× ' : ''}${card.name} (Undo above)`);
    SCAN.reviewUndo = res.review_undo || card.name;
    S.colLoaded = false;
    await loadScanState();
  } catch (e) {
    toast(e.message, true);
    updateApproveButton();
  }
}

async function undoReviewApproval() {
  try {
    const res = await api('/api/review/undo', { method: 'POST', body: '{}' });
    toast(`Taken back: ${SCAN.reviewUndo || 'the card'} is in the review queue again`);
    SCAN.reviewUndo = null;
    S.colLoaded = false;
    if (res.review_item) REV.id = res.review_item.id;
    const ws = $('review-workspace');
    if (ws) ws.dataset.item = '';
    await loadScanState();
  } catch (e) {
    toast(e.message, true);
    await loadScanState();
  }
}

function reviewKeysActive() {
  return S.activeTab === 'scanner' && SCAN.rightPanel === 'review' && !!reviewCurrent()
    && !($('modal-root') && $('modal-root').innerHTML.trim());
}

function ensureReviewKeys() {
  if (REV.keys) return;
  REV.keys = true;
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape' && $('rev-zoom-view')) { closeReviewZoom(); return; }
    if (!reviewKeysActive()) return;
    if ((e.ctrlKey || e.metaKey) && !e.altKey && e.key === 'Enter') {
      e.preventDefault();
      if (!$('rev-approve').disabled) approveReview();
      return;
    }
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    const tag = document.activeElement ? document.activeElement.tagName : '';
    if (['INPUT', 'SELECT', 'TEXTAREA'].includes(tag)) return;
    const k = e.key.toLowerCase();
    if (k === 'z') { e.preventDefault(); zoomReview(); return; }
    if ($('rev-zoom-view')) return;
    if (e.key === 'ArrowLeft') { e.preventDefault(); stepReview(-1); }
    else if (e.key === 'ArrowRight') { e.preventDefault(); stepReview(1); }
    else if (k === 'r') { e.preventDefault(); rotateReview(); }
    else if (k === 'f' && REV.card) {
      const keys = Object.keys(REV.qty);
      if (keys.length > 1) {
        e.preventDefault();
        const on = keys.findIndex((f) => REV.qty[f] > 0);
        pickSingleFinish(keys[(on + 1) % keys.length]);
      }
    } else if (/^[1-5]$/.test(e.key)) {
      const c = REV.visual[Number(e.key) - 1];
      if (c) { e.preventDefault(); pickReviewCard(c, true); }
    }
  });
}

/* ---- Stage the focus: what stopped scanning ----
   A banner over the Scanner page that stays until it is dealt with (unlike a toast), with the next
   step as a button; the rest of the page dims a little. Gone when auto-capture is on again, or
   dismissed. `kind` keeps one per cause: a newer one replaces it. */
// The dropper's error (card-station dropper.rs) as a short title and what to do
function dropperStopText(err) {
  const then = 'then turn Auto-Capture on.';
  const raw = String(err || '').trim();
  let clean = raw;
  // Older stations forwarded raw JSON in "(409: {...})"; pull out the feeder's own error text
  const rawJson = clean.match(/\((\d+):\s*(\{.*\})\)\s*$/);
  if (rawJson) {
    try {
      const parsed = JSON.parse(rawJson[2]);
      if (typeof parsed.error === 'string' && parsed.error.trim()) clean = parsed.error.trim();
    } catch { /* keep as-is */ }
  }
  // First: the holder's name is free text and could match any of the words below
  const holder = clean.match(/\bin use by (.+) - nothing fed/i);
  if (holder) return [`Dropper in use by ${holder[1]}`, `Wait until it has been idle for 5 minutes, or press Release on the dropper's page, ${then}`];
  // The card may have dropped all the same: never "released no card"
  if (/sensor not answering/i.test(clean)) return ['Ramp sensor not answering', `The card may have dropped: look at the tray, check the sensor's wires, ${then}`];
  if (/clipped|not drop completely|frame edge/i.test(clean)) return ['Card did not drop flat', `Remove it (or put it back in the feeder), ${then}`];
  if (/magazine empty|no card seen/i.test(clean)) return ['Dropper empty', `Refill it, ${then}`];
  if (/\bnot (?:in )?wi-?fi\b|"refused"\s*:\s*"mode"|\bis in [a-z0-9_-]+ mode\b/i.test(clean)) {
    const mode = clean.match(/\bis in ([a-z0-9_-]+) mode\b/i);
    const title = (mode && !/^wi-?fi$/i.test(mode[1])) ? `Dropper is in ${mode[1]} mode` : 'Dropper not in Wi-Fi mode';
    return [title, `Switch the feeder to Wi-Fi mode, ${then}`];
  }
  if (/still busy/i.test(clean)) return ['Dropper still busy', `Wait for it to finish, ${then}`];
  if (/does not answer|did not answer|did not finish|did not return a boot id/i.test(clean)) return ['Dropper not answering', `Check its power and Wi-Fi, ${then}`];
  if (/key/i.test(clean)) return ['Dropper refused the key', 'Pair it again in Sharing & Stations.'];
  if (/restarted/i.test(clean)) return ['Dropper restarted', `Look at the pile, ${then}`];
  const why = clean ? clean.charAt(0).toUpperCase() + clean.slice(1).replace(/\.+$/, '') + '. ' : '';
  if (/nothing fed|nothing asked|refused/i.test(raw) || /nothing fed|nothing asked/i.test(clean)) {
    return ['Dropper refused to feed', `${why}Check the feeder, ${then}`];
  }
  return ['Dropper released no card', `${why}Clear the ramp, ${then}`];
}
function showScanAlert(kind, title, msg, actions = []) {
  const box = $('scan-alert');
  if (!box) return;
  box.dataset.kind = kind;
  $('scan-alert-title').textContent = title;
  $('scan-alert-msg').textContent = msg || '';
  const acts = $('scan-alert-actions');
  acts.innerHTML = '';
  for (const a of actions) {
    const b = document.createElement('button');
    b.className = a.primary ? 'primary' : '';
    b.textContent = a.label;
    b.onclick = a.run;
    acts.appendChild(b);
  }
  box.hidden = false;
  $('scan-grid').classList.add('dimmed');
  pulse(box);
}
function hideScanAlert(kind) {
  const box = $('scan-alert');
  if (!box || box.hidden || (kind && box.dataset.kind !== kind)) return;
  box.hidden = true;
  $('scan-grid').classList.remove('dimmed');
}
if ($('scan-alert-close')) $('scan-alert-close').onclick = () => hideScanAlert();

// Auto-Capture on again, from the banner: explicitly turns it on (never skipped on stale state)
async function autoCaptureOnAgain(stationId) {
  if (stationId && stationId !== S.activeStationId) {
    S.activeStationId = stationId;
    if ($('station-select')) $('station-select').value = stationId;
  }
  await setAutoCapture(true, S.activeStationId);
}
function openReviewPanel() {
  hideScanAlert();
  const b = document.querySelector('[data-panel="review"]');
  if (b) b.click();
}

// A station gone while it was scanning: said when it is still gone after 5 s (a station restarting
// for new settings is back sooner)
const stationGone = new Map();

function connectEvents() {
  if (S.sse) S.sse.close();
  S.sse = new EventSource('/api/events');
  // Back after the server restarted (the event stream reconnects by itself): the camera picture
  // ended with it and the page kept its last frame, with no error to notice - started again
  let opened = false;
  S.sse.onopen = () => {
    if (opened) {
      const img = $('video-box').querySelector('img');
      if (img) img.dataset.station = '';
      loadStations();
    }
    opened = true;
  };
  // The server dropped events for this page (it fell behind): everything they could have changed
  // is loaded again
  S.sse.addEventListener('resync', () => {
    loadStations();
    loadScanState();
    loadScanTelemetry();
    refreshScannedNotice();
  });
  S.sse.addEventListener('capture_received', (m) => {
    try {
      const ev = JSON.parse(m.data);
      if (ev.capture_id && ev.file) {
        SCAN.reading.set(ev.capture_id, { file: ev.file, station: ev.station || '', at: Date.now() });
        // Shown only when the reading takes longer than that: a quick one goes straight to its row
        setTimeout(renderReadingRows, READING_SHOW_MS);
      }
    } catch { /* ignore */ }
  });
  S.sse.addEventListener('card_captured', (m) => {
    try {
      const ev = JSON.parse(m.data);
      if (ev.capture_id && SCAN.reading.delete(ev.capture_id)) renderReadingRows();
      if (ev.status === 'review') {
        playTone('review');
      } else {
        const price = ev.tray_item?.price_usd ?? ev.added?.price_usd ?? ev.identify?.matched?.price_usd ?? 0;
        playTone(price >= (SCAN.prefs.high_value_threshold || 5) ? 'high' : 'ok');
        S.colLoaded = false;
      }
      if (ev.tray_item) {
        // A copy of a card already there comes back as that row, its quantity up
        SCAN.tray = SCAN.tray.filter((t) => t.id !== ev.tray_item.id);
        SCAN.tray.unshift(ev.tray_item);
      }
      if (ev.review_item) SCAN.review.push(ev.review_item);
      updateQueuePill(ev.pending_captures);
      renderScanRightPanel();
      if (ev.tray_item) pulse(document.querySelector(`#scan-feed [data-tray="${CSS.escape(String(ev.tray_item.id))}"]`), 'row');
      loadScanTelemetry();
    } catch { /* ignore */ }
  });
  S.sse.addEventListener('card_back_stop', (m) => {
    try {
      const ev = JSON.parse(m.data);
      if (ev.station === 'webcam') {
        playTone('review');
        setWebcamHud('Card back detected — show the front of the card', 'warn', 2400);
        return;
      }
      if (!ev.station || ev.station === S.activeStationId) syncAutoCaptureBtn(false);
      playTone('review');
      showScanAlert('card_back', 'Card back seen',
        'Turn the card over or take it away, then turn Auto-Capture on.',
        [{ label: 'Auto-Capture On', primary: true, run: () => autoCaptureOnAgain(ev.station) }]);
      loadStations();
      loadScanTelemetry();
    } catch { /* ignore */ }
  });
  // The card dropper released no card (empty, a card stuck): the station's auto-capture is off
  S.sse.addEventListener('dropper_stop', (m) => {
    try {
      const ev = JSON.parse(m.data);
      if (!ev.station || ev.station === S.activeStationId) syncAutoCaptureBtn(false);
      playTone('review');
      const [title, msg] = dropperStopText(ev.error || '');
      showScanAlert('dropper', title, msg,
        [{ label: 'Auto-Capture On', primary: true, run: () => autoCaptureOnAgain(ev.station) }]);
      loadStations();
    } catch { /* ignore */ }
  });
  // A capture the station could not take or save: the run stopped there (auto-capture off)
  S.sse.addEventListener('capture_stop', (m) => {
    try {
      const ev = JSON.parse(m.data);
      if (!ev.station || ev.station === S.activeStationId) syncAutoCaptureBtn(false);
      playTone('review');
      const why = ev.error ? ev.error.charAt(0).toUpperCase() + ev.error.slice(1) + '. ' : '';
      showScanAlert('capture', 'Capture failed', `${why}This card was not saved: turn Auto-Capture on to scan it again.`,
        [{ label: 'Auto-Capture On', primary: true, run: () => autoCaptureOnAgain(ev.station) }]);
      loadStations();
    } catch { /* ignore */ }
  });
  // The station's own messages: its errors (a manual capture that failed) as a toast
  S.sse.addEventListener('station_log', (m) => {
    try {
      const ev = JSON.parse(m.data);
      const d = ev.data || {};
      if (d.level === 'error' && d.message) toast(`Station: ${d.message}`, true);
    } catch { /* ignore */ }
  });
  S.sse.addEventListener('station_offline', (m) => {
    try {
      const ev = JSON.parse(m.data);
      const scanning = ev.station === S.activeStationId && S.autoCapture;
      clearTimeout(stationGone.get(ev.station));
      stationGone.set(ev.station, setTimeout(() => {
        stationGone.delete(ev.station);
        loadStations();
        if (scanning) {
          playTone('review');
          showScanAlert('offline', 'Station offline',
            'Check the station program and the camera; this clears when it is back.');
        }
      }, 5000));
    } catch { /* ignore */ }
  });
  S.sse.addEventListener('station_online', (m) => {
    try {
      const ev = JSON.parse(m.data);
      clearTimeout(stationGone.get(ev.station));
      stationGone.delete(ev.station);
      if (ev.station === S.activeStationId) hideScanAlert('offline');
      loadStations();
    } catch { /* ignore */ }
  });
  // A station (the Android app) removed one of its cards, or took back its last one
  for (const name of ['tray_changed', 'review_changed']) {
    S.sse.addEventListener(name, () => {
      S.colLoaded = false;
      loadScanState();
    });
  }
  S.sse.addEventListener('duplicate_scan', (m) => {
    try {
      const ev = JSON.parse(m.data);
      playTone('review');
      if (ev.action === 'pause') {
        const targetId = ev.station === 'webcam' ? WEBCAM_ID : ev.station;
        if (targetId === WEBCAM_ID) setAutoCapture(false, WEBCAM_ID);
        else if (!targetId || targetId === S.activeStationId) syncAutoCaptureBtn(false);
        showScanAlert('duplicate', `Same card twice${ev.card_name ? `: ${ev.card_name} (${String(ev.set_code || '').toUpperCase()} #${ev.collector_number || ''})` : ''}`,
          'Auto-capture paused. Check the review, then turn it on again.',
          [{ label: 'Auto-Capture On', primary: true, run: () => autoCaptureOnAgain(targetId) },
           { label: 'Open Review', run: openReviewPanel }]);
        if (targetId !== WEBCAM_ID) loadStations();
      } else {
        toast(ev.message || 'Duplicate scan detected', true);
      }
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
        <div class="muted" style="font-size:0.78rem">Prices: ${s.show_prices ? 'Shown' : 'Hidden'} · Locations: ${s.show_locations ? 'Shown' : 'Hidden'} · Scans: ${s.show_scans ? 'Shown' : 'Hidden'}</div>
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
  try {
    await api('/api/shares', {
      method: 'POST',
      body: JSON.stringify({
        label: $('sh-label').value.trim(),
        scope: $('sh-scope').value,
        show_prices: $('sh-prices').checked,
        show_locations: $('sh-locs').checked,
        show_scans: $('sh-scans').checked,
      }),
    });
  } catch (e) { toast(e.message, true); return; }
  $('sh-label').value = '';
  toast('Share link created');
  loadShares();
};

// A station's own setup page (camera, resolution, crop): on the machine the station connected
// from; a station on the server's machine (setup_host null) at the address the browser uses
function stationSetupUrl(st) {
  if (!st.connected || !st.setup_port) return null;
  const host = st.setup_host || location.hostname;
  return `http://${host.includes(':') ? `[${host}]` : host}:${st.setup_port}/`;
}

// Who may change a station's settings (as the server's can_control_station): an admin, the
// owner of a personal station, whoever uses a shared one
function canControlStation(st) {
  if (S.user?.role === 'admin') return true;
  return st.owner_user_id ? st.owner_user_id === S.user?.id : st.active_user_id === S.user?.id;
}

async function loadStationList() {
  const el = $('stations-list');
  try {
    const res = await api('/api/stations');
    const list = res.stations || [];
    S.stations = list;
    if (S.settingsStationId && !list.find((s) => s.id === S.settingsStationId)) S.settingsStationId = null;
    renderStationSettings();
    if (!list.length) { el.innerHTML = '<div class="muted">No station has connected yet: pair one with a token below.</div>'; return; }
    el.innerHTML = list.map((st) => {
      const url = stationSetupUrl(st);
      const kind = st.owner_user_id ? 'Personal' : (st.active_user_id ? `Shared · ${esc(st.active_display_name || 'Claimed')}` : 'Shared · Available');
      const where = st.connected ? (st.setup_host ? `at ${esc(st.setup_host)}` : 'on this server\'s computer') : '';
      return `<div class="row-between" style="padding:0.5rem 0;border-bottom:1px solid var(--border)">
        <div>
          <strong>${esc(st.name || st.id)}</strong>
          <span class="pill muted">${kind}</span>
          <span class="pill ${st.connected ? '' : 'muted'}">${st.connected ? 'Online' : 'Offline'}</span>
          ${where ? `<div class="muted" style="font-size:0.75rem">${where}</div>` : ''}
        </div>
        <div class="row" style="gap:0.35rem">
        ${canControlStation(st) ? `<button class="sm${S.settingsStationId === st.id ? ' primary' : ''}" data-st-settings="${esc(st.id)}" title="Focus checks, scanning behaviour and the card dropper of this station">Settings</button>`
    : `<span class="muted" style="font-size:0.78rem" title="A shared station's settings are changed by whoever uses it (Use Station on the Scanner page), or an admin">Settings: claim it first</span>`}
        ${url ? `<a class="btn sm" href="${esc(url)}" target="_blank" rel="noopener" title="The station's own page: camera, resolution and the crop around the card">Camera settings</a>`
    : `<span class="muted" style="font-size:0.78rem">${st.connected ? 'No setup page' : 'Camera settings when online'}</span>`}
        </div>
      </div>`;
    }).join('');
    el.querySelectorAll('[data-st-settings]').forEach((b) => {
      b.onclick = () => { openStationSettings(b.dataset.stSettings); loadStationList(); };
    });
  } catch (e) { el.innerHTML = `<div class="muted">${esc(e.message)}</div>`; }
}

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

let ADMIN_USERS_CACHE = [];

function fmtBytes(b) {
  const n = Number(b || 0);
  if (n >= 1024 * 1024 * 1024) return (n / (1024 * 1024 * 1024)).toFixed(2) + ' GB';
  if (n >= 1024 * 1024) return (n / (1024 * 1024)).toFixed(1) + ' MB';
  if (n >= 1024) return (n / 1024).toFixed(0) + ' KB';
  return n + ' B';
}

function switchAdminSection(sec) {
  document.querySelectorAll('#admin-nav button[data-admin]').forEach((b) => {
    b.classList.toggle('active', b.dataset.admin === sec);
  });
  document.querySelectorAll('.admin-sec').forEach((el) => {
    el.hidden = (el.id !== 'admin-sec-' + sec);
  });
}

document.querySelectorAll('#admin-nav button[data-admin]').forEach((btn) => {
  btn.onclick = () => switchAdminSection(btn.dataset.admin);
});
document.querySelectorAll('#admin-overview-grid [data-jump]').forEach((card) => {
  card.onclick = () => switchAdminSection(card.dataset.jump);
});

async function loadAdminAll() {
  await loadAdminUsers();
  loadAdminStations();
  loadCatalogStatus();
  loadReadingConfig();
  loadVisionAiConfig();
  loadAdminPrices();
  loadAdminSchedules();
  loadAdminStorage();
  loadAdminProgram();
}

// ---- The desktop program (Admin > Program): absent on a server (its routes answer 404) ----
async function loadAdminProgram() {
  let res;
  try { res = await api('/api/program'); } catch { return; }
  const p = res.program;
  $('admin-nav-program').hidden = false;
  const reach = p.on_network
    ? (p.network_url ? `On this network: <code>${esc(p.network_url)}</code>` : 'On this network')
    : 'This computer only';
  $('prog-info').innerHTML = `Address: <code>${esc(p.url)}</code> · ${reach}<br>Data folder: <code>${esc(p.home)}</code><br>Camera station: ${esc(p.station.text)}`;
  $('prog-network').checked = !!p.network_access;
  $('prog-network-note').textContent = p.network_access !== p.on_network
    ? 'Takes effect after a restart.'
    : (p.on_network ? 'Others on this network reach the sign-in page; they still need an account.' : 'Only this computer can reach it.');
}

if ($('prog-network')) {
  $('prog-network').onchange = async () => {
    try {
      await api('/api/program/network-access', { method: 'POST', body: JSON.stringify({ enabled: $('prog-network').checked }) });
      loadAdminProgram();
    } catch (e) { toast(e.message, true); loadAdminProgram(); }
  };
  $('prog-restart').onclick = async () => {
    if (!confirm('Restart Card Scanner? A scan in progress is interrupted.')) return;
    try { await api('/api/program/restart', { method: 'POST' }); } catch (e) { toast(e.message, true); return; }
    toast('Restarting…');
    const started = Date.now();
    await new Promise((r) => setTimeout(r, 2500));
    const poll = async () => {
      try { const r = await fetch('/api/auth/status'); if (r.ok) { location.reload(); return; } } catch {}
      if (Date.now() - started < 120000) setTimeout(poll, 1000);
      else toast('Card Scanner did not come back: start it again from the menu', true);
    };
    poll();
  };
  $('prog-quit').onclick = async () => {
    if (!confirm('Quit Card Scanner? The server and the camera station stop.')) return;
    try { await api('/api/program/quit', { method: 'POST' }); } catch (e) { toast(e.message, true); return; }
    document.querySelector('main').innerHTML = '<div class="panel"><h2>Card Scanner stopped</h2><p class="muted">You can close this tab. Start Card Scanner again from your applications menu.</p></div>';
  };
}

// ---- First start: what scanning still needs (admins; the card data, then the picture index) ----
async function checkSetup() {
  if (S.user?.role !== 'admin') return;
  let res;
  try { res = await api('/api/admin/catalog/status'); } catch { return; }
  const c = res.catalog || {}, s = res.sync || {}, ix = res.index || {}, is = res.index_sync || {};
  let html = '';
  if (!c.available || !c.card_count) {
    html = s.running
      ? `<b>Downloading the card data…</b> ${esc(s.phase || '')}`
      : (s.error ? `<b>The card data download failed:</b> ${esc(s.error)} ` : `<b>First step: the card data.</b> Scanning needs Scryfall's card list (about 270 MB; a few minutes). `)
        + `<button class="primary" id="setup-catalog">Download card data</button>`;
  } else if (!ix.image_index_count) {
    html = is.running
      ? `<b>Building the picture index…</b> ${is.done || 0} / ${is.total || 0}`
      : `<b>Next: the picture index</b>, which recognises a card by its picture. Build it (hours: it fetches every printing's picture) or import a file from another Card Scanner, in <a href="#" id="setup-goto">Admin &gt; Card Data &amp; Prices</a>. Until then cards are read by their text alone.`;
  }
  const b = $('setup-banner');
  b.innerHTML = html;
  b.hidden = !html;
  if ($('setup-catalog')) $('setup-catalog').onclick = async () => {
    try { await api('/api/admin/catalog/update', { method: 'POST' }); } catch (e) { toast(e.message, true); }
    checkSetup();
  };
  if ($('setup-goto')) $('setup-goto').onclick = (e) => { e.preventDefault(); switchTab('admin'); switchAdminSection('carddata'); };
  if (s.running || is.running) setTimeout(checkSetup, 3000);
}

async function loadAdminUsers() {
  const res = await api('/api/admin/users');
  ADMIN_USERS_CACHE = res.users || [];
  if ($('ov-users')) {
    const activeCnt = ADMIN_USERS_CACHE.filter((u) => !u.disabled).length;
    $('ov-users').textContent = `${activeCnt} active / ${ADMIN_USERS_CACHE.length} user${ADMIN_USERS_CACHE.length === 1 ? '' : 's'}`;
  }
  const el = $('admin-users');
  if (!ADMIN_USERS_CACHE.length) {
    el.innerHTML = '<div class="muted">No users found.</div>';
    return;
  }
  el.innerHTML = `<div class="table-wrap"><table class="data-table">
    <thead><tr><th>User</th><th>Role</th><th>Status</th><th class="num">Actions</th></tr></thead>
    <tbody>${ADMIN_USERS_CACHE.map((u) => {
      const isSelf = S.user && S.user.id === u.id;
      return `<tr>
        <td><strong>${esc(u.username)}</strong> <span class="muted">(${esc(u.display_name)})</span>${isSelf ? ' <span class="pill">You</span>' : ''}</td>
        <td>
          <select class="sm" data-urole="${esc(u.id)}" ${isSelf ? 'disabled' : ''}>
            <option value="member" ${u.role === 'member' ? 'selected' : ''}>Member</option>
            <option value="admin" ${u.role === 'admin' ? 'selected' : ''}>Admin</option>
          </select>
        </td>
        <td><span class="pill ${u.disabled ? 'danger' : ''}">${u.disabled ? 'Disabled' : 'Active'}</span></td>
        <td class="num">
          <div class="row" style="justify-content:flex-end;gap:0.35rem">
            <button class="sm" data-upw="${esc(u.id)}" data-uname="${esc(u.username)}">Reset Password</button>
            <button class="sm" data-udis="${esc(u.id)}" data-next="${u.disabled ? '0' : '1'}" ${isSelf ? 'disabled' : ''}>${u.disabled ? 'Enable' : 'Disable'}</button>
            <button class="sm danger" data-udel="${esc(u.id)}" data-uname="${esc(u.username)}" ${isSelf ? 'disabled' : ''}>Delete</button>
          </div>
        </td>
      </tr>`;
    }).join('')}</tbody>
  </table></div>`;

  el.querySelectorAll('[data-urole]').forEach((sel) => {
    sel.onchange = async () => {
      try {
        await api('/api/admin/users/' + encodeURIComponent(sel.dataset.urole), {
          method: 'PATCH',
          body: JSON.stringify({ role: sel.value }),
        });
        toast('User role updated');
        loadAdminUsers();
      } catch (e) { toast(e.message, true); loadAdminUsers(); }
    };
  });
  el.querySelectorAll('[data-udis]').forEach((btn) => {
    btn.onclick = async () => {
      try {
        const disabled = btn.dataset.next === '1';
        await api('/api/admin/users/' + encodeURIComponent(btn.dataset.udis), {
          method: 'PATCH',
          body: JSON.stringify({ disabled }),
        });
        toast(disabled ? 'User disabled' : 'User enabled');
        loadAdminUsers();
      } catch (e) { toast(e.message, true); }
    };
  });
  el.querySelectorAll('[data-upw]').forEach((btn) => {
    btn.onclick = async () => {
      const pw = prompt(`New password for "${btn.dataset.uname}" (min 8 chars):`);
      if (!pw) return;
      try {
        await api(`/api/admin/users/${encodeURIComponent(btn.dataset.upw)}/reset-password`, {
          method: 'POST',
          body: JSON.stringify({ new_password: pw }),
        });
        toast(`Password reset for ${btn.dataset.uname}`);
      } catch (e) { toast(e.message, true); }
    };
  });
  el.querySelectorAll('[data-udel]').forEach((btn) => {
    btn.onclick = async () => {
      if (!confirm(`Delete user "${btn.dataset.uname}" permanently?`)) return;
      try {
        await api('/api/admin/users/' + encodeURIComponent(btn.dataset.udel), { method: 'DELETE' });
        toast(`Deleted ${btn.dataset.uname}`);
        loadAdminUsers();
      } catch (e) { toast(e.message, true); }
    };
  });
}

async function renameStation(id, current) {
  const name = prompt('New name for this station (leave empty to use the name the station gives itself)', current || '');
  if (name == null) return false;
  try {
    await api(`/api/stations/${encodeURIComponent(id)}`, { method: 'PATCH', body: JSON.stringify({ name: name.trim() }) });
    toast(name.trim() ? 'Station renamed' : 'The station names itself again (at its next connection)');
    return true;
  } catch (e) { toast(e.message, true); return false; }
}

async function forgetStation(id, name) {
  if (!confirm(`Forget ${name}? It leaves the list; cards it scanned stay in the scanned cards and the review queue. It comes back if it connects again with a valid token.`)) return false;
  try {
    await api(`/api/stations/${encodeURIComponent(id)}`, { method: 'DELETE' });
    toast(`${name} forgotten`);
    return true;
  } catch (e) { toast(e.message, true); return false; }
}

$('btn-st-rename').onclick = async () => {
  const st = S.stations.find((s) => s.id === S.activeStationId);
  if (st && await renameStation(st.id, st.name)) loadStations();
};
$('btn-st-forget').onclick = async () => {
  const st = S.stations.find((s) => s.id === S.activeStationId);
  if (st && await forgetStation(st.id, st.name)) { S.activeStationId = null; loadStations(); }
};

async function loadAdminStations() {
  try {
    const res = await api('/api/stations');
    const list = res.stations || [];
    const online = list.filter((s) => s.connected).length;
    if ($('ov-stations')) {
      $('ov-stations').textContent = `${online} online · ${list.length} registered station${list.length === 1 ? '' : 's'}`;
    }
    const el = $('admin-stations');
    if (!el) return;
    if (!list.length) {
      el.innerHTML = '<div class="muted">No camera stations registered yet. Pair one in Sharing &amp; Stations.</div>';
      return;
    }
    const userOpts = (ownerId) => `<option value="" ${!ownerId ? 'selected' : ''}>Shared (any user can claim)</option>` +
      ADMIN_USERS_CACHE.map((u) => `<option value="${esc(u.id)}" ${ownerId === u.id ? 'selected' : ''}>Personal: ${esc(u.display_name)} (${esc(u.username)})</option>`).join('');
    el.innerHTML = `<div class="table-wrap"><table class="data-table">
      <thead><tr><th>Station</th><th>Status</th><th>Active User</th><th>Ownership</th><th></th></tr></thead>
      <tbody>${list.map((s) => `<tr>
        <td><strong>${esc(s.name)}</strong> <span class="mono muted">(${esc(s.id)})</span></td>
        <td><span class="pill ${s.connected ? '' : 'muted'}">${s.connected ? 'Online' : 'Offline'}</span></td>
        <td class="muted">${esc(s.active_display_name || 'Unclaimed')}</td>
        <td><select data-st-owner="${esc(s.id)}">${userOpts(s.owner_user_id)}</select></td>
        <td class="row"><button class="sm" data-st-rename="${esc(s.id)}">Rename</button>${s.connected ? '' : `<button class="sm danger" data-st-forget="${esc(s.id)}">Forget</button>`}</td>
      </tr>`).join('')}</tbody>
    </table></div>`;
    el.querySelectorAll('[data-st-rename]').forEach((b) => {
      const s = list.find((x) => x.id === b.dataset.stRename);
      b.onclick = async () => { if (await renameStation(s.id, s.name)) loadAdminStations(); };
    });
    el.querySelectorAll('[data-st-forget]').forEach((b) => {
      const s = list.find((x) => x.id === b.dataset.stForget);
      b.onclick = async () => { if (await forgetStation(s.id, s.name)) loadAdminStations(); };
    });
    el.querySelectorAll('[data-st-owner]').forEach((sel) => {
      sel.onchange = async () => {
        try {
          await api(`/api/admin/stations/${encodeURIComponent(sel.dataset.stOwner)}/owner`, {
            method: 'PATCH',
            body: JSON.stringify({ owner_user_id: sel.value || null }),
          });
          toast('Station ownership updated');
          loadAdminStations();
        } catch (e) { toast(e.message, true); loadAdminStations(); }
      };
    });
  } catch { /* ignore */ }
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
    await loadAdminUsers();
    loadAdminStations();
  } catch (e) { toast(e.message, true); }
};

let adminPollTimer = null;
async function loadCatalogStatus() {
  const res = await api('/api/admin/catalog/status');
  const c = res.catalog, s = res.sync, ix = res.index || {}, is = res.index_sync || {};
  $('cat-status').textContent = `Catalog: ${c.card_count.toLocaleString()} cards across ${c.set_count} sets · Sync: ${s.running ? s.phase : (s.phase || 'Idle')}`;
  if ($('ov-catalog')) $('ov-catalog').textContent = `${c.card_count.toLocaleString()} cards`;
  if ($('ov-index')) {
    $('ov-index').textContent = `${(ix.image_index_count || 0).toLocaleString()} indexed · ${ix.index_covers_catalog ? '100% covered' : `${(ix.missing_from_index || 0).toLocaleString()} missing`}`;
  }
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

async function loadReadingConfig() {
  try {
    const res = await api('/api/admin/reading-config');
    const r = res.reading || {};
    const ix = res.index || {};
    if ($('rd-use-picture')) $('rd-use-picture').checked = r.use_picture !== false;
    if ($('rd-picture-alone')) $('rd-picture-alone').checked = r.picture_alone !== false;
    if ($('rd-premodern')) $('rd-premodern').checked = r.premodern_tiebreak !== false;
    if ($('rd-use-ocr')) $('rd-use-ocr').checked = r.use_ocr !== false;
    if ($('reading-idx-summary')) {
      const ftTxt = ix.ft_net_available && ix.ft_index_count
        ? ` · FtNet ${(ix.ft_index_count || 0).toLocaleString()} ready ✓`
        : '';
      $('reading-idx-summary').textContent =
        `Index loaded: ${(ix.image_index_count || 0).toLocaleString()} fronts, ${(ix.image_index_backs || 0).toLocaleString()} DFC backs, ${(ix.shield_index_count || 0).toLocaleString()} pre-modern shields · FoilNet ${ix.foil_net_available ? 'ready ✓' : 'missing'}${ftTxt}.`;
    }
    loadReadingReport();
    if ($('rd-ocr-pill')) {
      const ok = res.ort_available && res.ocr_bundle_available;
      $('rd-ocr-pill').className = 'pill ' + (ok ? '' : 'warn');
      $('rd-ocr-pill').textContent = ok ? 'Ready ✓' : 'Bundle Missing';
    }
    if ($('ov-reading')) {
      const steps = [];
      if (r.use_picture !== false) steps.push('Picture');
      if (r.use_ocr !== false) steps.push('OCR');
      $('ov-reading').textContent = steps.length ? steps.join(' + ') : 'Manual Review';
    }
  } catch { /* ignore */ }
}

if ($('btn-save-reading')) {
  $('btn-save-reading').onclick = async () => {
    try {
      await api('/api/admin/reading-config', {
        method: 'PATCH',
        body: JSON.stringify({
          use_picture: $('rd-use-picture').checked,
          picture_alone: $('rd-picture-alone').checked,
          premodern_tiebreak: $('rd-premodern').checked,
          use_ocr: $('rd-use-ocr').checked,
        }),
      });
      toast('Card recognition settings saved');
      loadReadingConfig();
    } catch (e) { toast(e.message, true); }
  };
}

async function loadAdminStorage() {
  try {
    const res = await api('/api/admin/storage');
    const st = res.storage || {};
    if ($('st-db-sz')) $('st-db-sz').textContent = fmtBytes((st.cards_db_bytes || 0) + (st.shop_prices_bytes || 0));
    if ($('st-idx-sz')) $('st-idx-sz').textContent = fmtBytes(st.index_bytes || 0);
    if ($('st-cap-sz')) $('st-cap-sz').textContent = fmtBytes(st.capture_bytes || 0);
    if ($('st-cap-cnt')) $('st-cap-cnt').textContent = `${(st.capture_files || 0).toLocaleString()} photo file(s) across users`;
    if ($('st-bak-sz')) $('st-bak-sz').textContent = fmtBytes(st.backup_bytes || 0);
    if ($('st-bak-cnt')) $('st-bak-cnt').textContent = `${(st.backup_files || 0).toLocaleString()} snapshot file(s)`;
    if ($('ov-storage')) $('ov-storage').textContent = fmtBytes(st.total_bytes || 0);
    if ($('ov-storage-sub')) $('ov-storage-sub').textContent = `${(st.capture_files || 0).toLocaleString()} captures · ${(st.backup_files || 0).toLocaleString()} backups`;
  } catch { /* ignore */ }
}

if ($('btn-admin-cleanup')) {
  $('btn-admin-cleanup').onclick = async () => {
    try {
      const res = await api('/api/admin/storage/cleanup', { method: 'POST' });
      toast(`Cleanup complete — removed ${res.pruned_files} expired capture file(s)`);
      loadAdminStorage();
    } catch (e) { toast(e.message, true); }
  };
}
if ($('btn-admin-backup-all')) {
  $('btn-admin-backup-all').onclick = async () => {
    try {
      const res = await api('/api/admin/backups/all', { method: 'POST' });
      toast(`Created SQLite snapshot for ${res.count} user(s)`);
      loadAdminStorage();
    } catch (e) { toast(e.message, true); }
  };
}
if ($('btn-support-preview')) {
  $('btn-support-preview').onclick = async () => {
    try {
      const res = await api('/api/admin/support');
      const size = (b) => b == null ? '' : ` (${b < 1024 ? b + ' B' : (b / 1024).toFixed(0) + ' KB'})`;
      $('support-preview').innerHTML = `<div>The file will hold:</div><ul style="margin:0.3rem 0">${
        (res.files || []).map(f => `<li><code>${esc(f.name)}</code>${size(f.bytes)}</li>`).join('')}</ul>`;
    } catch (e) { toast(e.message); }
  };
}
if ($('btn-admin-open-backups')) {
  $('btn-admin-open-backups').onclick = openBackupsModal;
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

if ($('btn-idx-import')) {
  $('btn-idx-import').onclick = () => $('idx-import-file').click();
  $('idx-import-file').onchange = async () => {
    const file = $('idx-import-file').files[0];
    $('idx-import-file').value = '';
    if (!file) return;
    if (!confirm(`Replace the picture index with ${file.name}? The current one is kept as the backup.`)) return;
    const form = new FormData();
    form.append('file', file);
    toast('Checking and importing the picture index…');
    try {
      const res = await api('/api/admin/index/import', { method: 'POST', body: form });
      const i = res.imported || {};
      toast(i.unchanged
        ? 'That file is the index already in use - nothing changed'
        : `Picture index replaced: ${Number(i.count).toLocaleString()} printings` + (i.backup ? ' (previous one kept as the backup)' : ''));
      loadCatalogStatus();
    } catch (e) { toast(e.message, true); }
  };
}

let visionAiState = null;

function syncVisionAiProviderUi() {
  const p = $('ai-provider').value;
  const savedKeys = (visionAiState && visionAiState.saved_key_providers) || [];
  const pModels = (visionAiState && visionAiState.provider_models) || {};
  const hasKey = savedKeys.includes(p) || (visionAiState && visionAiState.provider === p && visionAiState.has_api_key);
  $('ai-key-status').textContent = p === 'ollama' || p === 'none'
    ? '(not required)'
    : (hasKey ? '(saved ✓)' : '(not set)');
  if ($('btn-ai-clear-key')) $('btn-ai-clear-key').hidden = !(hasKey && p !== 'ollama' && p !== 'none');
  if (pModels[p] !== undefined && (!$('ai-model').value || visionAiState?.provider !== p)) {
    $('ai-model').value = pModels[p] || '';
  }
  if ($('btn-ai-models')) {
    $('btn-ai-models').textContent = p === 'ollama' ? 'Detect Ollama Models' : 'Load Models';
  }
}

function syncModelSelect(models, currentVal, defaultModel) {
  const pick = $('ai-model-pick');
  const inp = $('ai-model');
  if (!pick || !inp) return;
  const p = $('ai-provider').value;
  if (!p || p === 'none') {
    pick.innerHTML = '<option value="">— Select a provider first —</option>';
    pick.disabled = true;
    inp.hidden = true;
    return;
  }
  pick.disabled = false;
  const cur = (currentVal || '').trim();
  const opts = [];
  if (defaultModel) {
    opts.push(`<option value="">Default (${esc(defaultModel)})</option>`);
  }
  for (const m of models) {
    opts.push(`<option value="${esc(m)}">${esc(m)}</option>`);
  }
  opts.push('<option value="__custom__">Custom model…</option>');
  pick.innerHTML = opts.join('');

  if (!cur) {
    pick.value = '';
    inp.value = '';
    inp.hidden = true;
  } else if (models.includes(cur)) {
    pick.value = cur;
    inp.value = cur;
    inp.hidden = true;
  } else {
    pick.value = '__custom__';
    inp.value = cur;
    inp.hidden = false;
  }
}

if ($('ai-model-pick')) {
  $('ai-model-pick').onchange = () => {
    const v = $('ai-model-pick').value;
    const inp = $('ai-model');
    if (v === '__custom__') {
      inp.hidden = false;
      inp.focus();
    } else {
      inp.value = v;
      inp.hidden = true;
    }
  };
}

async function loadVisionAiModels(showToast = false) {
  const p = $('ai-provider').value;
  const note = $('ai-models-note');
  const btn = $('btn-ai-models');
  if (!p || p === 'none') {
    syncModelSelect([], '', '');
    if (note) note.textContent = '';
    if (showToast) toast('Select a provider first', true);
    return;
  }
  const baseUrl = encodeURIComponent(($('ai-url').value || '').trim());
  if (showToast && btn) btn.disabled = true;
  if (showToast && note) note.textContent = 'Loading models…';
  try {
    const res = await api(`/api/admin/vision-ai/models?provider=${encodeURIComponent(p)}&base_url=${baseUrl}`);
    const models = res.models || [];
    syncModelSelect(models, $('ai-model').value, res.default_model || '');
    if (note) {
      if (res.discovery_error) {
        note.textContent = `${res.discovery_error} — showing ${models.length} default(s)`;
      } else if (res.discovered) {
        note.textContent = `Loaded ${models.length} model(s) live from ${p}`;
      } else {
        note.textContent = `${models.length} suggested model(s) (save an API key to query ${p} live)`;
      }
    }
    if (showToast) {
      if (res.discovery_error) {
        toast(res.discovery_error, true);
      } else {
        toast(`Loaded ${models.length} model(s) for ${p}`);
      }
      $('ai-model-pick')?.focus();
    }
  } catch (e) {
    if (note) note.textContent = e.message;
    if (showToast) toast(e.message, true);
  } finally {
    if (btn) btn.disabled = false;
  }
}

async function loadVisionAiConfig() {
  try {
    const res = await api('/api/admin/vision-ai');
    const v = res.vision_ai || {};
    visionAiState = v;
    $('ai-provider').value = v.provider || 'none';
    $('ai-model').value = v.model || '';
    $('ai-url').value = v.base_url || '';
    $('ai-enabled').checked = !!v.enabled;
    $('ai-key').value = '';
    if ($('ai-prompt')) $('ai-prompt').value = v.prompt || v.default_prompt || '';
    if ($('ai-prompt-badge')) {
      $('ai-prompt-badge').textContent = v.prompt_is_custom ? 'Custom' : 'Default';
      $('ai-prompt-badge').className = 'pill ' + (v.prompt_is_custom ? '' : 'muted');
    }
    if ($('ai-test-status')) $('ai-test-status').textContent = '';
    syncVisionAiProviderUi();
    loadVisionAiModels(false);
    if ($('ov-ai')) {
      $('ov-ai').textContent = v.enabled && v.provider !== 'none'
        ? `Search with AI: ${v.provider}`
        : 'Search with AI: Off';
    }
  } catch { /* ignore */ }
}

if ($('ai-provider')) {
  $('ai-provider').onchange = () => {
    const p = $('ai-provider').value;
    const pModels = (visionAiState && visionAiState.provider_models) || {};
    $('ai-model').value = pModels[p] || '';
    $('ai-key').value = '';
    if ($('ai-test-status')) $('ai-test-status').textContent = '';
    syncVisionAiProviderUi();
    loadVisionAiModels(false);
  };
}
if ($('btn-ai-models')) $('btn-ai-models').onclick = () => loadVisionAiModels(true);
if ($('btn-ai-clear-key')) {
  $('btn-ai-clear-key').onclick = async () => {
    const p = $('ai-provider').value;
    if (!confirm(`Clear saved API key for ${p}?`)) return;
    try {
      await api('/api/admin/vision-ai', { method: 'PATCH', body: JSON.stringify({ provider: p, clear_api_key: true }) });
      toast(`Cleared API key for ${p}`);
      loadVisionAiConfig();
    } catch (e) { toast(e.message, true); }
  };
}
if ($('btn-ai-reset-prompt')) {
  $('btn-ai-reset-prompt').onclick = async () => {
    try {
      await api('/api/admin/vision-ai', { method: 'PATCH', body: JSON.stringify({ reset_prompt: true }) });
      toast('Prompt reset to default');
      loadVisionAiConfig();
    } catch (e) { toast(e.message, true); }
  };
}
if ($('btn-test-ai')) {
  $('btn-test-ai').onclick = async () => {
    const statusEl = $('ai-test-status');
    const btn = $('btn-test-ai');
    btn.disabled = true;
    if (statusEl) statusEl.textContent = 'Testing...';
    try {
      const body = {
        provider: $('ai-provider').value,
        model: $('ai-model').value.trim(),
        base_url: $('ai-url').value.trim(),
      };
      const key = $('ai-key').value.trim();
      if (key) body.api_key = key;
      const res = await api('/api/admin/vision-ai/test', { method: 'POST', body: JSON.stringify(body) });
      const t = res.test || {};
      if (statusEl) statusEl.textContent = `✓ ${t.detail || 'OK'} (${t.latency_ms || 0} ms)`;
      toast(t.detail || 'Provider verified');
    } catch (e) {
      if (statusEl) statusEl.textContent = `✗ ${e.message}`;
      toast(e.message, true);
    } finally {
      btn.disabled = false;
    }
  };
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
    if ($('ai-prompt')) body.prompt = $('ai-prompt').value;
    await api('/api/admin/vision-ai', { method: 'PATCH', body: JSON.stringify(body) });
    toast('Vision AI settings saved');
    loadVisionAiConfig();
  } catch (e) { toast(e.message, true); }
};

/* ---- Admin Reading Report ---- */
async function loadReadingReport() {
  const box = $('reading-report-body');
  if (!box) return;
  const limit = Number($('rr-limit')?.value ?? 500);
  try {
    const res = await api(`/api/admin/reading/report?limit=${limit}`);
    const r = res.report || {};
    if (!r.total_reads) {
      box.innerHTML = '<div class="muted">No reading records in log yet.</div>';
      return;
    }
    const fmtMap = (obj) => {
      const entries = Object.entries(obj || {}).sort((a, b) => b[1] - a[1]);
      if (!entries.length) return '<span class="muted">none</span>';
      return entries.map(([k, v]) => `<span class="pill muted">${esc(k)}: <strong>${v}</strong></span>`).join(' ');
    };
    const st = r.steps || {};
    const stepParts = [`pic ${st.picture_p50 || 0} ms`, `strip ${st.strip_p50 || 0} ms`];
    if (st.ft_count) stepParts.push(`ft ${st.ft_p50 || 0} ms (${st.ft_count})`);
    if (st.ocr_count) stepParts.push(`ocr ${st.ocr_p50 || 0} ms (${st.ocr_count})`);
    const pickTxt = r.review_picks
      ? `${r.review_top1_agreed}/${r.review_picks} (${Math.round(100 * r.review_top1_agreed / r.review_picks)}%)`
      : '—';
    const notableRows = (r.notable || []).map((x) => {
      const card = x.name ? `${esc(x.name)}${x.set ? ` (${esc(x.set.toUpperCase())}${x.number ? ` #${esc(x.number)}` : ''})` : ''}` : '<span class="muted">—</span>';
      const sim = x.similarity != null ? x.similarity.toFixed(3) : '—';
      return `<tr>
        <td><span class="pill ${x.kind === 'matched' ? '' : 'warn'}">${esc(x.kind)}</span></td>
        <td>${esc(x.reader || '—')}</td>
        <td>${card}</td>
        <td>${esc(x.finish || '—')}${x.finish_source ? ` <span class="muted">(${esc(x.finish_source)})</span>` : ''}</td>
        <td>${sim}</td>
        <td>${x.elapsed_ms} ms</td>
        <td class="muted" style="font-size:0.78rem">${esc(x.reason || '')}</td>
      </tr>`;
    }).join('');
    box.innerHTML = `
      <div class="row" style="gap:0.6rem;flex-wrap:wrap;margin-bottom:0.65rem">
        <span class="pill">Reads: <strong>${r.total_reads.toLocaleString()}</strong></span>
        <span class="pill">Match Rate: <strong>${r.match_rate_pct}%</strong> (${r.matched_count} matched / ${r.review_count} review${r.card_back_count ? ` / ${r.card_back_count} back` : ''})</span>
        <span class="pill muted">Latency: <strong>p50 ${r.median_ms} ms</strong> · p95 ${r.p95_ms} ms · max ${r.max_ms} ms</span>
        <span class="pill muted">Steps: ${stepParts.join(' · ')}</span>
        <span class="pill muted">Review Top-1 Agreement: ${pickTxt}</span>
      </div>
      <div style="margin-bottom:0.45rem"><strong style="font-size:0.82rem">Readers:</strong> ${fmtMap(r.by_reader)}</div>
      <div style="margin-bottom:0.45rem"><strong style="font-size:0.82rem">Finishes:</strong> ${fmtMap(r.by_finish)} <span class="muted" style="margin-left:0.4rem">Sources:</span> ${fmtMap(r.by_finish_source)}</div>
      ${Object.keys(r.by_refused || {}).length ? `<div style="margin-bottom:0.55rem"><strong style="font-size:0.82rem">Review / Refusal Reasons:</strong> ${fmtMap(r.by_refused)}</div>` : ''}
      ${notableRows ? `
        <details style="margin-top:0.5rem">
          <summary class="muted" style="cursor:pointer">Recent Reviews &amp; Fallback Rescues (${r.notable.length})</summary>
          <div style="overflow-x:auto;margin-top:0.4rem">
            <table class="data-table" style="width:100%;font-size:0.82rem">
              <thead><tr><th>Kind</th><th>Reader</th><th>Card</th><th>Finish</th><th>Sim</th><th>Time</th><th>Note</th></tr></thead>
              <tbody>${notableRows}</tbody>
            </table>
          </div>
        </details>` : ''}
    `;
  } catch (e) {
    box.innerHTML = `<div class="muted">Could not load reading report: ${esc(e.message)}</div>`;
  }
}
if ($('rr-limit')) $('rr-limit').onchange = loadReadingReport;
if ($('btn-rr-refresh')) $('btn-rr-refresh').onclick = loadReadingReport;

/* ============================================================================
   SECTION B / C / D: UNDO TOAST, BATCHES, TRADES, PRECONS, MCP TOKENS, PRICES
   ============================================================================ */

/* ---- Deferred Delete with Undo Toast + Ctrl+Z ---- */
let pendingUndoDelete = null;

function flushPendingUndoDelete() {
  if (!pendingUndoDelete) return;
  const job = pendingUndoDelete;
  pendingUndoDelete = null;
  clearTimeout(job.timer);
  job.toastEl?.remove();
  const ids = job.items.map((x) => x.id);
  const req = ids.length === 1
    ? api('/api/collection/' + ids[0], { method: 'DELETE' })
    : api('/api/collection/bulk', { method: 'POST', body: JSON.stringify({ ids, action: 'delete' }) });
  req.catch((e) => {
    toast(`Delete failed: ${e.message}`, true);
    S.colLoaded = false;
    loadCollection(true);
  });
}

function undoLastDelete() {
  if (!pendingUndoDelete) return false;
  const job = pendingUndoDelete;
  pendingUndoDelete = null;
  clearTimeout(job.timer);
  job.toastEl?.remove();
  S.allItems = [...job.items, ...S.allItems];
  rebuildFilterDropdowns();
  applyFiltersAndRender();
  toast(`Restored ${job.items.length} entr${job.items.length === 1 ? 'y' : 'ies'}`);
  return true;
}

function queueUndoDelete(items) {
  if (!items || !items.length) return;
  flushPendingUndoDelete();
  const idSet = new Set(items.map((x) => x.id));
  S.allItems = S.allItems.filter((x) => !idSet.has(x.id));
  for (const id of idSet) S.selectedIds.delete(id);
  rebuildFilterDropdowns();
  applyFiltersAndRender();

  const stack = $('toast-stack');
  const el = document.createElement('div');
  el.className = 'toast undo-toast';
  const label = items.length === 1 ? `Removed "${items[0].card_name}"` : `Removed ${items.length} entries`;
  el.innerHTML = `<span>${esc(label)}</span><button class="sm primary">Undo</button>`;
  el.querySelector('button').onclick = () => undoLastDelete();
  if (stack) stack.appendChild(el);

  pendingUndoDelete = {
    items,
    toastEl: el,
    timer: setTimeout(() => flushPendingUndoDelete(), 5200),
  };
}

document.addEventListener('keydown', (ev) => {
  if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === 'z' && !ev.shiftKey) {
    const tag = (ev.target?.tagName || '').toLowerCase();
    if (tag === 'input' || tag === 'textarea' || tag === 'select') return;
    if (S.activeTab === 'collection' && pendingUndoDelete) {
      ev.preventDefault();
      undoLastDelete();
    }
  }
});

/* ---- Import / Scan Batches ---- */
async function loadBatches() {
  try {
    const res = await api('/api/collection/batches');
    S.batches = res.batches || [];
    const sel = $('f-batch');
    if (!sel) return;
    if (!S.batches.length) {
      sel.hidden = true;
      S.filters.batch = '';
      updateBatchRemoveBtn();
      return;
    }
    sel.hidden = false;
    sel.innerHTML = `<option value="">All batches (${S.batches.length})</option>` +
      S.batches.map((b) => `<option value="${esc(b.batch)}" ${S.filters.batch === b.batch ? 'selected' : ''}>${esc(b.batch)} (${b.total_copies})</option>`).join('');
    updateBatchRemoveBtn();
  } catch { /* ignore */ }
}

function updateBatchRemoveBtn() {
  const btn = $('btn-remove-batch');
  if (btn) btn.hidden = !S.filters.batch;
}

if ($('f-batch')) {
  $('f-batch').onchange = () => {
    S.filters.batch = $('f-batch').value;
    updateBatchRemoveBtn();
    S.page = 1;
    applyFiltersAndRender();
  };
}
if ($('btn-remove-batch')) {
  $('btn-remove-batch').onclick = async () => {
    const batch = S.filters.batch;
    if (!batch) return;
    if (!confirm(`Remove all cards added in batch "${batch}" from your collection?`)) return;
    try {
      const res = await api('/api/collection/batches/' + encodeURIComponent(batch), { method: 'DELETE' });
      toast(`Removed batch "${batch}" (${res.removed_copies} copies)`);
      S.filters.batch = '';
      S.colLoaded = false;
      loadCollection(true);
    } catch (e) { toast(e.message, true); }
  };
}

/* ---- Trades Tab & Spare-Card Finder ---- */
const TRADES = {
  sub: 'open',
  open: [],
  history: [],
  preset: 'free',
  spares: [],
  selectedSpares: new Set(),
};

document.querySelectorAll('#trades-subtabs button').forEach((btn) => {
  btn.onclick = () => {
    TRADES.sub = btn.dataset.sub;
    document.querySelectorAll('#trades-subtabs button').forEach((b) => b.classList.toggle('active', b === btn));
    $('trades-panel-open').hidden = TRADES.sub !== 'open';
    $('trades-panel-spares').hidden = TRADES.sub !== 'spares';
    $('trades-panel-history').hidden = TRADES.sub !== 'history';
    $('trades-panel-others').hidden = TRADES.sub !== 'others';
    $('trades-panel-buy').hidden = TRADES.sub !== 'buy';
    if (TRADES.sub === 'spares') loadSpares();
    if (TRADES.sub === 'others') loadOthers();
    if (TRADES.sub === 'buy') loadBuyList();
  };
});

document.querySelectorAll('#spares-presets button').forEach((btn) => {
  btn.onclick = () => {
    TRADES.preset = btn.dataset.preset;
    document.querySelectorAll('#spares-presets button').forEach((b) => b.classList.toggle('active', b === btn));
    loadSpares();
  };
});

if ($('btn-spares-refresh')) $('btn-spares-refresh').onclick = loadSpares;
if ($('spares-sort')) $('spares-sort').onchange = loadSpares;
if ($('spares-q')) $('spares-q').onkeydown = (e) => { if (e.key === 'Enter') loadSpares(); };
if ($('spares-min')) $('spares-min').onchange = loadSpares;

async function promptAddToTrade(ids, quantities = {}) {
  const existing = TRADES.open.map((t) => t.name);
  const hint = existing.length ? ` (existing: ${existing.join(', ')})` : '';
  const name = prompt(`Trade name${hint}:`, existing[0] || 'Binder Trade');
  if (!name || !name.trim()) return;
  try {
    const res = await api('/api/trades', {
      method: 'POST',
      body: JSON.stringify({ name: name.trim(), ids, quantities }),
    });
    toast(`Set aside ${res.added} card(s) in trade "${res.trade.name}"`);
    S.colLoaded = false;
    if (S.activeTab === 'collection') loadCollection(true);
    if (S.activeTab === 'trades') { await loadTrades(); if (TRADES.sub === 'spares') loadSpares(); }
  } catch (e) { toast(e.message, true); }
}

if ($('btn-spares-trade')) {
  $('btn-spares-trade').onclick = async () => {
    const ids = [...TRADES.selectedSpares];
    if (!ids.length) return;
    const quantities = {};
    for (const sp of TRADES.spares) {
      if (TRADES.selectedSpares.has(sp.inventory_id)) quantities[sp.inventory_id] = sp.spare_quantity;
    }
    await promptAddToTrade(ids, quantities);
    TRADES.selectedSpares.clear();
  };
}

async function loadTrades() {
  try {
    const res = await api('/api/trades');
    TRADES.open = res.open || [];
    TRADES.history = res.history || [];
    if (res.price_source) {
      S.priceSource = res.price_source;
      S.priceSymbol = res.price_source.symbol || '$';
    }
    setCount($('trades-open-badge'), String(TRADES.open.length));
    setCount($('trades-hist-badge'), String(TRADES.history.length));
    const openVal = TRADES.open.reduce((a, t) => a + (t.total_value || 0), 0);
    const openCopies = TRADES.open.reduce((a, t) => a + (t.total_copies || 0), 0);
    $('trades-summary').textContent = TRADES.open.length
      ? `${TRADES.open.length} open trade(s) · ${openCopies} cards held · ${fmtMoney(openVal)}`
      : 'No cards currently held in open trades';
    renderOpenTrades();
    renderTradeHistory();
    if (TRADES.sub === 'spares') loadSpares();
    loadBuyList();
  } catch (e) {
    toast(e.message, true);
    // A list never loaded: why, instead of its outline
    for (const id of ['trades-open-list', 'trades-history-list', 'buy-list']) if ($(id) && $(id).querySelector('.skeleton')) $(id).innerHTML = `<div class="empty-state">Could not load: ${esc(e.message)}</div>`;
  }
}

/* The export formats a trade, the buy list and the collection share (card_csv.rs) */
const EXPORT_FORMATS = [['csv', 'Card Scanner CSV'], ['moxfield', 'Moxfield CSV'], ['archidekt', 'Archidekt CSV']];

function exportSelectHtml(attrs, first) {
  return `<select class="sm" ${attrs}><option value="">${esc(first)}</option>${EXPORT_FORMATS.map(([id, label]) => `<option value="${id}">${esc(label)}</option>`).join('')}</select>`;
}

function downloadUrl(href) {
  const a = document.createElement('a');
  a.href = href;
  a.download = '';
  document.body.appendChild(a);
  a.click();
  a.remove();
}

/* The trade's exports: what it gives and, when it receives something, what it receives */
function tradeExportsHtml(t) {
  const receives = t.receives || [];
  let html = '';
  if (t.cards.length || !receives.length) html += exportSelectHtml(`data-texport="${t.id}" data-side="give" title="Download the cards you give as a file for another site or app"`, receives.length ? 'Export what I give…' : 'Export…');
  if (receives.length) html += exportSelectHtml(`data-texport="${t.id}" data-side="receive" title="Download the cards you would receive as a file for another site or app"`, 'Export what I receive…');
  return html;
}

function bindTradeExports(el) {
  el.querySelectorAll('[data-texport]').forEach((sel) => {
    sel.onchange = () => {
      if (sel.value) downloadUrl(`/api/trades/${sel.dataset.texport}/export/${encodeURIComponent(sel.value)}${sel.dataset.side === 'receive' ? '?side=receive' : ''}`);
      sel.value = '';
    };
  });
}

function cardWhere(c) {
  // Set and number, a finish other than regular, the condition
  return [`${(c.set_code || c.set_name || '').toUpperCase()}${c.number ? ' #' + c.number : ''}`,
          c.finish && c.finish !== 'regular' ? c.finish : '', c.condition].filter(Boolean).join(' · ');
}

/* What an open trade receives: a record only, never an entry of the collection */
function receivesTableHtml(t, open) {
  return `<table class="data-table">
    <thead><tr><th>Card</th><th>Printing</th><th>From</th><th class="num">Qty</th><th class="num">Unit</th><th class="num">Total</th></tr></thead>
    <tbody>${t.receives.map((c) => `
      <tr>
        <td><strong>${esc(c.name)}</strong></td>
        <td class="muted">${esc(cardWhere(c))}</td>
        <td>${esc(c.seller || '')}</td>
        <td class="num">${open ? `
          <div class="qty-stepper">
            <button data-rdec="${t.id}:${c.row}:${c.quantity}" title="One copy less (at 1: take it out)">−</button>
            <span>${c.quantity}</span>
            <button data-rinc="${t.id}:${c.row}:${c.quantity}" ${c.quantity >= (c.most || 0) ? 'disabled' : ''} title="One copy more (${esc(c.seller || '')} has ${c.most})">+</button>
          </div>` : c.quantity}</td>
        <td class="num">${fmtMoney(c.price)}</td>
        <td class="num" style="color:var(--accent-ink);font-weight:700">${fmtMoney((c.price || 0) * c.quantity)}</td>
      </tr>`).join('')}
    </tbody></table>`;
}

function bindReceiveSteps(el) {
  const step = async (spec, by) => {
    const [tid, row, cur] = spec.split(':').map(Number);
    try {
      await api(`/api/trades/${tid}/receives/${row}`, { method: 'PUT', body: JSON.stringify({ quantity: by ? cur + by : 0 }) });
      loadTrades();
    } catch (e) { toast(e.message, true); }
  };
  el.querySelectorAll('[data-rdec]').forEach((b) => { b.onclick = () => step(b.dataset.rdec, Number(b.dataset.rdec.split(':')[2]) > 1 ? -1 : 0); });
  el.querySelectorAll('[data-rinc]').forEach((b) => { b.onclick = () => step(b.dataset.rinc, 1); });
}

function renderOpenTrades() {
  const el = $('trades-open-list');
  if (!TRADES.open.length) {
    el.innerHTML = '<div class="empty-state">No open trades yet. Select cards in <b>Collection</b> or use <b>Find Spare Cards</b> to set cards aside for a trade.</div>';
    return;
  }
  el.innerHTML = '';
  for (const t of TRADES.open) {
    const card = document.createElement('div');
    card.className = 'trade-card';
    card.innerHTML = `
      <div class="trade-card-hdr">
        <div>
          <strong style="font-size:1.05rem">${esc(t.name)}</strong>
          <span class="pill warn" style="margin-left:0.4rem">OPEN HOLD</span>
          <span class="muted" style="margin-left:0.5rem">${t.total_copies} copies · <strong style="color:var(--accent-ink)">${fmtMoney(t.total_value)}</strong>${(t.receives || []).length ? ` · receives ${t.receive_copies} · <strong>${fmtMoney(t.receive_value)}</strong>` : ''}</span>
        </div>
        <div class="row">
          ${tradeExportsHtml(t)}
          <button class="sm" data-sale="${t.id}" ${t.cards.length ? '' : 'disabled'} title="A picture of these cards - your scans, 3 × 3 with their names - to post on Facebook Marketplace or another site">Sale Picture…</button>
          <button class="sm" data-rename="${t.id}">Rename</button>
          <button class="sm danger" data-cancel="${t.id}">Cancel Hold</button>
          <button class="sm primary" data-confirm="${t.id}" title="The trade happened: the cards you give leave your collection (what you receive is only a record)">Confirm Trade</button>
        </div>
      </div>
      ${(t.receives || []).length ? '<div class="muted" style="font-weight:700;margin:0.2rem 0">You give</div>' : ''}
      ${t.cards.length ? '' : '<div class="muted" style="font-size:0.84rem">None of your cards.</div>'}
      <table class="data-table" ${t.cards.length ? '' : 'hidden'}>
        <thead><tr><th>Card</th><th>Set</th><th>Finish</th><th>Location</th><th class="num">Trade Qty</th><th class="num">Unit</th><th class="num">Total</th></tr></thead>
        <tbody>${t.cards.map((c) => `
          <tr>
            <td><strong>${esc(c.card_name)}</strong></td>
            <td>${esc((c.set_code || '').toUpperCase())} #${esc(c.card_number || '')}</td>
            <td>${esc(c.finish)}</td>
            <td>${esc(c.location || '—')}</td>
            <td class="num">
              <div class="qty-stepper">
                <button data-tdec="${t.id}:${c.inventory_id}:${c.quantity}">−</button>
                <span>${c.quantity}</span>
                <button data-tinc="${t.id}:${c.inventory_id}:${c.quantity}">+</button>
              </div>
            </td>
            <td class="num">${fmtMoney(c.price_usd)}</td>
            <td class="num" style="color:var(--accent-ink);font-weight:700">${fmtMoney((c.price_usd || 0) * c.quantity)}</td>
          </tr>`).join('')}
        </tbody>
      </table>
      ${(t.receives || []).length ? `<div class="muted" style="font-weight:700;margin:0.6rem 0 0.2rem">You receive</div>${receivesTableHtml(t, true)}` : ''}`;
    bindTradeExports(card);
    bindReceiveSteps(card);
    card.querySelector(`[data-sale="${t.id}"]`).onclick = () => openSalePicture(t);
    card.querySelector(`[data-rename="${t.id}"]`).onclick = async () => {
      const next = prompt('Rename trade:', t.name);
      if (!next || !next.trim()) return;
      try {
        await api('/api/trades/' + t.id, { method: 'PUT', body: JSON.stringify({ name: next.trim() }) });
        toast('Trade renamed');
        loadTrades();
      } catch (e) { toast(e.message, true); }
    };
    card.querySelector(`[data-cancel="${t.id}"]`).onclick = async () => {
      if (!confirm(`Cancel open trade "${t.name}" and release all held cards?`)) return;
      try {
        await api(`/api/trades/${t.id}?action=cancel`, { method: 'DELETE' });
        toast('Trade cancelled; cards released');
        S.colLoaded = false;
        loadTrades();
      } catch (e) { toast(e.message, true); }
    };
    card.querySelector(`[data-confirm="${t.id}"]`).onclick = async () => {
      const gets = (t.receives || []).length
        ? `\nWhat it receives (${t.receive_copies} card(s), ${fmtMoney(t.receive_value)}) is kept as a record only: it is not added to your collection.`
        : '';
      if (!confirm(`Confirm trade "${t.name}"?\nThis will deduct ${t.total_copies} card(s) (${fmtMoney(t.total_value)}) from your collection and archive the trade.${gets}`)) return;
      try {
        await api(`/api/trades/${t.id}/confirm`, { method: 'POST', body: JSON.stringify({ fingerprint: t.fingerprint }) });
        toast(`Confirmed trade "${t.name}"`);
        S.colLoaded = false;
        loadTrades();
      } catch (e) { toast(e.message, true); loadTrades(); }
    };
    card.querySelectorAll('[data-tdec]').forEach((b) => {
      b.onclick = async () => {
        const [tid, iid, cur] = b.dataset.tdec.split(':').map(Number);
        try {
          await api(`/api/trades/${tid}/cards/${iid}`, { method: 'PUT', body: JSON.stringify({ quantity: cur - 1 }) });
          S.colLoaded = false;
          loadTrades();
        } catch (e) { toast(e.message, true); }
      };
    });
    card.querySelectorAll('[data-tinc]').forEach((b) => {
      b.onclick = async () => {
        const [tid, iid, cur] = b.dataset.tinc.split(':').map(Number);
        try {
          await api(`/api/trades/${tid}/cards/${iid}`, { method: 'PUT', body: JSON.stringify({ quantity: cur + 1 }) });
          S.colLoaded = false;
          loadTrades();
        } catch (e) { toast(e.message, true); }
      };
    });
    el.appendChild(card);
  }
}

function renderTradeHistory() {
  const el = $('trades-history-list');
  if (!TRADES.history.length) {
    el.innerHTML = '<div class="empty-state">No confirmed trades in history yet.</div>';
    return;
  }
  el.innerHTML = '';
  for (const t of TRADES.history) {
    const card = document.createElement('div');
    card.className = 'trade-card';
    card.innerHTML = `
      <div class="trade-card-hdr">
        <div>
          <strong>${esc(t.name)}</strong>
          <span class="pill" style="margin-left:0.4rem">CONFIRMED</span>
          <span class="muted" style="margin-left:0.5rem">${esc(t.closed_at || t.created_at)} · ${t.total_copies} copies · <strong style="color:var(--accent-ink)">${fmtMoney(t.total_value)}</strong>${(t.receives || []).length ? ` · received ${t.receive_copies} · <strong>${fmtMoney(t.receive_value)}</strong>` : ''}</span>
        </div>
        <div class="row">
          ${tradeExportsHtml(t)}
          <button class="sm danger" data-forget="${t.id}">Forget</button>
        </div>
      </div>
      <div class="muted" style="font-size:0.84rem">${(t.receives || []).length ? '<strong>Gave:</strong> ' : ''}${t.cards.map((c) => `${c.quantity}× ${esc(c.card_name)} (${esc((c.set_code || '').toUpperCase())})`).join(' · ') || '—'}</div>
      ${(t.receives || []).length ? `<div class="muted" style="font-size:0.84rem;margin-top:0.25rem"><strong>Received:</strong> ${t.receives.map((c) => `${c.quantity}× ${esc(c.name)} (${esc((c.set_code || '').toUpperCase())}) from ${esc(c.seller || '')}`).join(' · ')}</div>` : ''}`;
    bindTradeExports(card);
    card.querySelector(`[data-forget="${t.id}"]`).onclick = async () => {
      if (!confirm(`Delete "${t.name}" from trade history?`)) return;
      try {
        await api(`/api/trades/${t.id}?action=forget`, { method: 'DELETE' });
        toast('Removed from history');
        loadTrades();
      } catch (e) { toast(e.message, true); }
    };
    el.appendChild(card);
  }
}

async function loadSpares() {
  const q = $('spares-q')?.value.trim() || '';
  const minP = $('spares-min')?.value.trim() || '';
  const sort = $('spares-sort')?.value || 'value';
  const params = new URLSearchParams({ preset: TRADES.preset, sort });
  if (q) params.set('q', q);
  if (minP) params.set('min_price', minP);
  try {
    const res = await api('/api/trades/spares?' + params.toString());
    TRADES.spares = res.items || [];
    TRADES.selectedSpares.clear();
    $('spares-summary').textContent = `${res.count} entries · ${res.total_copies} spare copies · ${fmtMoney(res.total_value)}`;
    $('btn-spares-trade').disabled = true;
    renderSpares();
  } catch (e) { toast(e.message, true); }
}

function renderSpares() {
  const el = $('spares-list');
  if (!TRADES.spares.length) {
    el.innerHTML = '<div class="empty-state">No spare cards match this preset &amp; filter.</div>';
    return;
  }
  const wrap = document.createElement('div');
  wrap.className = 'panel table-wrap';
  wrap.innerHTML = `<table class="data-table">
    <thead><tr>
      <th style="width:28px"><input type="checkbox" id="spares-chk-all"></th>
      <th>Card</th><th>Set</th><th>Location</th>
      <th class="num">Spare / Own</th><th class="num">Price</th><th class="num">Buylist</th><th class="num">Total</th>
    </tr></thead><tbody></tbody></table>`;
  const tbody = wrap.querySelector('tbody');
  for (const sp of TRADES.spares) {
    const tr = document.createElement('tr');
    tr.innerHTML = `
      <td><input type="checkbox" data-spid="${sp.inventory_id}"></td>
      <td><strong>${esc(sp.card_name)}</strong> <span class="muted" style="font-size:0.75rem">${esc(sp.finish !== 'regular' ? sp.finish : '')}</span></td>
      <td>${esc((sp.set_code || '').toUpperCase())} #${esc(sp.card_number || '')}</td>
      <td>${esc(sp.location || '—')}</td>
      <td class="num"><strong>${sp.spare_quantity}</strong> <span class="muted">/ ${sp.total_quantity}</span></td>
      <td class="num">${fmtMoney(sp.price_usd)}</td>
      <td class="num">${sp.buylist_usd != null ? fmtMoney(sp.buylist_usd, '$') : '—'}</td>
      <td class="num" style="color:var(--accent-ink);font-weight:700">${fmtMoney(sp.total_value)}</td>`;
    if (sp.image_uri) {
      tr.onmouseenter = (ev) => showHoverPreview(sp.image_uri, ev);
      tr.onmouseleave = hideHoverPreview;
    }
    const cb = tr.querySelector('input');
    cb.onchange = () => {
      if (cb.checked) TRADES.selectedSpares.add(sp.inventory_id);
      else TRADES.selectedSpares.delete(sp.inventory_id);
      $('btn-spares-trade').disabled = TRADES.selectedSpares.size === 0;
    };
    tbody.appendChild(tr);
  }
  wrap.querySelector('#spares-chk-all').onchange = (ev) => {
    const checked = ev.target.checked;
    TRADES.selectedSpares.clear();
    tbody.querySelectorAll('input[data-spid]').forEach((cb) => {
      cb.checked = checked;
      if (checked) TRADES.selectedSpares.add(Number(cb.dataset.spid));
    });
    $('btn-spares-trade').disabled = TRADES.selectedSpares.size === 0;
  };
  el.innerHTML = '';
  el.appendChild(wrap);
}

/* ---- Other people's collections and the buy list ----
   Kept on the server apart from this collection (/api/others, /api/buy_list): a row here is not
   an entry of the collection, and nothing below changes the collection. */
const OTHERS = { list: [], view: null, asked: 0, buy: [] };
const OTHERS_PAGE = 40;

async function loadOthers() {
  try {
    const res = await api('/api/others');
    OTHERS.list = res.collections || [];
    if (OTHERS.view && !OTHERS.list.some((c) => c.id === OTHERS.view.id)) closeOthers();
    renderOthersList();
  } catch (e) {
    toast(e.message, true);
    // A list never loaded: why, instead of its outline
    for (const id of ['others-list']) if ($(id) && $(id).querySelector('.skeleton')) $(id).innerHTML = `<div class="empty-state">Could not load: ${esc(e.message)}</div>`;
  }
}

function renderOthersList() {
  const el = $('others-list');
  if (!OTHERS.list.length) {
    el.innerHTML = '<div class="empty-state">No collection imported yet.</div>';
    return;
  }
  el.innerHTML = `<table class="data-table"><thead><tr><th>Whose</th><th>File</th><th class="num">Entries</th><th class="num">Cards</th><th class="num">Value</th><th></th></tr></thead>
    <tbody>${OTHERS.list.map((c) => `
      <tr>
        <td><strong>${esc(c.name)}</strong></td>
        <td class="muted">${esc(c.format || '')} · ${esc((c.imported_at || '').slice(0, 10))}</td>
        <td class="num">${c.entries}</td>
        <td class="num">${c.cards}</td>
        <td class="num" style="color:var(--accent-ink);font-weight:700">${fmtMoney(c.value)}</td>
        <td class="num"><button class="sm" data-obrowse="${c.id}">Browse</button>
          <button class="sm danger" data-odelete="${c.id}" title="Forget this import - what a trade or the buy list took from it stays">Delete</button></td>
      </tr>`).join('')}</tbody></table>`;
  el.querySelectorAll('[data-obrowse]').forEach((b) => {
    b.onclick = () => { const c = OTHERS.list.find((x) => x.id === Number(b.dataset.obrowse)); if (c) openOther(c.id, c.name); };
  });
  el.querySelectorAll('[data-odelete]').forEach((b) => {
    b.onclick = async () => {
      const c = OTHERS.list.find((x) => x.id === Number(b.dataset.odelete));
      if (!c || !confirm(`Delete the collection of ${c.name}?\nIts ${c.cards} imported card(s) are forgotten. Cards a trade or the buy list took from it stay there. Your collection is not touched.`)) return;
      try {
        await api(`/api/others/${c.id}`, { method: 'DELETE' });
        toast('Deleted');
        loadOthers();
      } catch (e) { toast(e.message, true); }
    };
  });
}

async function importOther(file) {
  if (!file) return;
  let name = $('others-name').value.trim();
  if (!name) name = (prompt('Whose collection is it? (name)', file.name.replace(/\.csv$/i, '')) || '').trim();
  if (!name) return;
  const same = OTHERS.list.find((c) => c.name.toLowerCase() === name.toLowerCase());
  if (same && !confirm(`Replace the collection of ${same.name}?\nIts ${same.cards} card(s) imported on ${(same.imported_at || '').slice(0, 10)} are swapped for this file's. Trades and the buy list keep what they took.`)) return;
  try {
    const csv = await file.text();
    const res = await api('/api/others/import', { method: 'POST', body: JSON.stringify({ name, csv, filename: file.name, replace: !!same }) });
    toast(`${res.name}: ${res.cards} card(s) (${res.format})` + (res.not_found_count ? ` - ${res.not_found_count} row(s) left out: ${(res.not_found || []).slice(0, 3).join(', ')}` : ''), !!res.not_found_count);
    $('others-name').value = '';
    await loadOthers();
    openOther(res.id, res.name);
  } catch (e) { toast(e.message, true); }
}

function openOther(id, name) {
  OTHERS.view = { id, name, q: '', sort: 'name', page: 0, total: 0 };
  $('others-search').value = '';
  $('others-sort').value = 'name';
  $('others-browse').hidden = false;
  loadOtherCards();
}

function closeOthers() {
  OTHERS.view = null;
  $('others-browse').hidden = true;
}

async function loadOtherCards() {
  const view = OTHERS.view;
  if (!view) return;
  const asked = ++OTHERS.asked;
  let res;
  try {
    res = await api(`/api/others/${view.id}/cards?q=${encodeURIComponent(view.q)}&sort=${view.sort}&page=${view.page}&size=${OTHERS_PAGE}`);
  } catch (e) { toast(e.message, true); return; }
  // An older answer (typed on since) is dropped
  if (view !== OTHERS.view || asked !== OTHERS.asked) return;
  view.total = res.total;
  $('others-title').textContent = view.name;
  const first = view.page * OTHERS_PAGE;
  $('others-summary').textContent = res.total ? `${first + 1}–${first + res.cards.length} of ${res.total.toLocaleString()}` : 'No card matches';
  $('others-prev').disabled = view.page === 0;
  $('others-next').disabled = first + OTHERS_PAGE >= res.total;
  const el = $('others-cards');
  if (!res.cards.length) { el.innerHTML = '<div class="empty-state">Nothing here.</div>'; return; }
  el.innerHTML = `<table class="data-table"><thead><tr><th class="num">Has</th><th>Card</th><th>Printing</th><th class="num">Price</th><th class="num">Copies</th><th></th></tr></thead>
    <tbody>${res.cards.map((c) => `
      <tr data-orow="${c.row}" data-max="${c.quantity}" data-img="${esc(c.image_uri || '')}">
        <td class="num"><strong>${c.quantity}×</strong></td>
        <td><strong>${esc(c.name)}</strong></td>
        <td class="muted">${esc(cardWhere(c))}</td>
        <td class="num">${fmtMoney(c.price)}${c.quantity > 1 ? ' <span class="muted">each</span>' : ''}</td>
        <td class="num">${c.quantity > 1 ? `<input type="number" class="others-qty" min="1" max="${c.quantity}" value="1" style="width:60px" title="How many copies">` : '1'}</td>
        <td class="num"><button class="sm" data-oact="receive" title="Put it in a trade as a card you would receive">Receive</button>
          <button class="sm" data-oact="buy" title="Put it on the buy list">Buy</button></td>
      </tr>`).join('')}</tbody></table>`;
  el.querySelectorAll('tr[data-orow]').forEach((tr) => {
    if (tr.dataset.img) {
      tr.onmouseenter = (ev) => showHoverPreview(tr.dataset.img, ev);
      tr.onmouseleave = hideHoverPreview;
    }
  });
  el.querySelectorAll('[data-oact]').forEach((b) => { b.onclick = () => otherCardAction(b); });
}

async function otherCardAction(button) {
  const tr = button.closest('tr[data-orow]');
  const input = tr.querySelector('.others-qty');
  const copies = Math.max(1, Math.min(Number(input ? input.value : 1) || 1, Number(tr.dataset.max)));
  const items = [{ row: Number(tr.dataset.orow), quantity: copies }];
  const view = OTHERS.view;
  try {
    if (button.dataset.oact === 'buy') {
      await api(`/api/others/${view.id}/buy`, { method: 'POST', body: JSON.stringify({ items }) });
      toast('On the buy list');
      loadBuyList();
      return;
    }
    const open = TRADES.open.map((t) => t.name);
    const hint = open.length ? ` (open: ${open.join(', ')})` : '';
    const name = (prompt(`Receive in which trade?${hint}\nAn open trade's name, or a new one (who it is with):`, open.length === 1 ? open[0] : view.name) || '').trim();
    if (!name) return;
    const res = await api(`/api/others/${view.id}/receive`, { method: 'POST', body: JSON.stringify({ name, items }) });
    toast(res.cards ? `"${res.name}" now receives ${res.cards} from ${res.seller}` : `"${res.name}" already receives every copy ${res.seller} has`, !res.cards);
    loadTrades();
  } catch (e) { toast(e.message, true); }
}

async function loadBuyList() {
  try {
    const res = await api('/api/buy_list');
    OTHERS.buy = res.cards || [];
    renderBuyList();
  } catch (e) {
    toast(e.message, true);
    // A list never loaded: why, instead of its outline
    for (const id of ['buy-list']) if ($(id) && $(id).querySelector('.skeleton')) $(id).innerHTML = `<div class="empty-state">Could not load: ${esc(e.message)}</div>`;
  }
}

function renderBuyList() {
  const list = OTHERS.buy;
  const copies = list.reduce((a, c) => a + c.quantity, 0);
  const value = list.reduce((a, c) => a + (c.price || 0) * c.quantity, 0);
  setCount($('trades-buy-badge'), String(copies));
  $('buy-summary').textContent = list.length ? `· ${copies} card(s) · ${fmtMoney(value)}` : '';
  $('buy-export').innerHTML = `<option value="">Export…</option>${EXPORT_FORMATS.map(([id, label]) => `<option value="${id}">${esc(label)}</option>`).join('')}`;
  $('buy-export').hidden = !list.length;
  $('buy-clear').hidden = !list.length;
  const el = $('buy-list');
  if (!list.length) {
    el.innerHTML = '<div class="empty-state">Nothing on the buy list. Press <b>Buy</b> on a card of an imported collection (Others\' Collections).</div>';
    return;
  }
  const sellers = [...new Set(list.map((c) => c.seller))];
  el.innerHTML = sellers.map((seller) => {
    const cards = list.filter((c) => c.seller === seller);
    return `<div class="trade-card">
      <div class="trade-card-hdr">
        <div><strong>${esc(seller)}</strong> <span class="muted">${cards.reduce((a, c) => a + c.quantity, 0)} card(s) · ${fmtMoney(cards.reduce((a, c) => a + (c.price || 0) * c.quantity, 0))}</span></div>
        ${exportSelectHtml(`data-bseller="${esc(seller)}" title="Download only this seller's cards"`, 'Export…')}
      </div>
      <table class="data-table"><tbody>${cards.map((c) => `
        <tr>
          <td><strong>${esc(c.name)}</strong></td>
          <td class="muted">${esc(cardWhere(c))}</td>
          <td class="num"><div class="qty-stepper">
            <button data-bstep="${c.row}:${c.quantity}:-1" title="One copy less (at 1: take it off)">−</button>
            <span>${c.quantity}</span>
            <button data-bstep="${c.row}:${c.quantity}:1" ${c.quantity >= c.most ? 'disabled' : ''} title="One copy more (${esc(seller)} has ${c.most})">+</button>
          </div></td>
          <td class="num" style="color:var(--accent-ink);font-weight:700">${fmtMoney((c.price || 0) * c.quantity)}</td>
        </tr>`).join('')}</tbody></table>
    </div>`;
  }).join('');
  el.querySelectorAll('[data-bseller]').forEach((sel) => {
    sel.onchange = () => {
      if (sel.value) downloadUrl(`/api/buy_list/export/${encodeURIComponent(sel.value)}?seller=${encodeURIComponent(sel.dataset.bseller)}`);
      sel.value = '';
    };
  });
  el.querySelectorAll('[data-bstep]').forEach((b) => {
    b.onclick = async () => {
      const [row, cur, by] = b.dataset.bstep.split(':').map(Number);
      const quantity = by < 0 && cur <= 1 ? 0 : cur + by;
      try {
        await api(`/api/buy_list/${row}`, { method: 'PUT', body: JSON.stringify({ quantity }) });
        loadBuyList();
      } catch (e) { toast(e.message, true); }
    };
  });
}

if ($('btn-others-import')) {
  $('btn-others-import').onclick = () => $('others-file').click();
  $('others-file').onchange = (ev) => {
    const file = ev.target.files[0];
    ev.target.value = '';   // the same file can be chosen again
    importOther(file);
  };
  let typing = null;
  $('others-search').oninput = () => {
    clearTimeout(typing);
    typing = setTimeout(() => {
      if (!OTHERS.view) return;
      OTHERS.view.q = $('others-search').value;
      OTHERS.view.page = 0;
      loadOtherCards();
    }, 250);
  };
  $('others-sort').onchange = () => {
    if (!OTHERS.view) return;
    OTHERS.view.sort = $('others-sort').value;
    OTHERS.view.page = 0;
    loadOtherCards();
  };
  $('others-prev').onclick = () => { if (OTHERS.view && OTHERS.view.page > 0) { OTHERS.view.page--; loadOtherCards(); } };
  $('others-next').onclick = () => { if (OTHERS.view) { OTHERS.view.page++; loadOtherCards(); } };
  $('others-close').onclick = closeOthers;
  $('buy-export').onchange = (ev) => {
    if (ev.target.value) downloadUrl(`/api/buy_list/export/${encodeURIComponent(ev.target.value)}`);
    ev.target.value = '';
  };
  $('buy-clear').onclick = async () => {
    if (!confirm('Empty the buy list?\nEvery card on it is taken off. The imported collections are not touched.')) return;
    try {
      await api('/api/buy_list', { method: 'DELETE' });
      loadBuyList();
    } catch (e) { toast(e.message, true); }
  };
}

/* ---- Sale picture: a trade's cards, 3 × 3 with their names, drawn in the browser ----
   Port of legacy collection.js (openSalePicture, drawSalePicture). The scans come from this
   server; a card without one shows Scryfall's picture of its printing, marked "stock picture". */
const SALE_PER_PICTURE = 9, SALE_COLUMNS = 3;
const SALE_CARD_HEIGHT = 1200;                                   // px of one card as drawn
const SALE_CARD_WIDTH = Math.round(SALE_CARD_HEIGHT * 63 / 88);  // a card is 63 x 88 mm
const SALE_GAP = 48;                                             // px around and between the cards
const SALE_CAPTION = 150;                                        // px under each card: name, then set / number / finish
const SALE_SIZES = { facebook: 2048, full: 0 };
// [background, name, second line] for each choice of background
const SALE_COLOURS = { dark: ['#17171a', '#f4f4f5', '#a1a1aa'], light: ['#ffffff', '#111113', '#5b5b63'], grey: ['#d4d4d8', '#111113', '#3f3f46'] };

// The open dialog: {trade, tiles, page, layout, drawing}. A tile is one picture of one card:
// {card, url, thumb, scryfall, ticked, flipped, image (a promise of the loaded Image, or null)}
let SALE = null;

function loadSaleImage(url, fromElsewhere) {
  // A picture from another site (Scryfall) is asked for with CORS, or the canvas is "tainted"
  // and refuses to be saved; the scans come from this server
  return new Promise((resolve) => {
    if (!url) return resolve(null);
    const image = new Image();
    if (fromElsewhere) image.crossOrigin = 'anonymous';
    image.onload = () => resolve(image);
    image.onerror = () => resolve(null);   // drawn as a frame with the name
    image.src = url;
  });
}

function saleImage(tile) {
  // Loaded the first time the tile is drawn, never all at once (a big trade has hundreds)
  const owner = tile.source || tile;
  if (owner.image) return owner.image;
  if (tile.image) return tile.image;
  tile.image = loadSaleImage(owner.url, owner.scryfall);
  return tile.image;
}

function saleSecondLine(card, stock = false) {
  return [`${(card.set_code || '').toUpperCase()}${card.card_number ? ' #' + card.card_number : ''}`,
          card.finish && card.finish !== 'regular' ? card.finish : '',
          card.quantity > 1 ? `×${card.quantity}` : '', stock ? 'stock picture' : ''].filter(Boolean).join(' · ');
}

function openSalePicture(trade) {
  const tiles = [];
  for (const card of trade.cards) {
    const scans = card.captures || [];
    if (scans.length) {
      // One tile per scan of the entry, only the newest ticked: a card shows once (its caption
      // says how many copies); the other scans are there to pick a better one
      scans.forEach((file, i) => {
        const url = `/api/collection/captures/${encodeURIComponent(file)}`;
        tiles.push({ card, url, thumb: url, scryfall: false, ticked: i === 0 });
      });
    } else {
      // No scan: Scryfall's picture of the printing, its "large" size
      const picture = card.image_uri || '';
      tiles.push({ card, url: picture.replace('/normal/', '/large/'), thumb: picture, scryfall: true, ticked: true });
    }
  }
  tiles.forEach((t) => { t.flipped = false; t.image = null; });
  SALE = { trade, tiles, page: 0, layout: null, drawing: 0 };
  $('modal-root').innerHTML = `
    <div class="modal-backdrop" id="modal-bg">
      <div class="modal sale-modal">
        <div class="modal-hdr">
          <h2>Picture for a sale: ${esc(trade.name)}</h2>
          <button class="ghost" id="sale-close">&times; Close</button>
        </div>
        <p class="muted" style="font-size:0.84rem;margin-top:0">Tick the scans to show: nine cards a picture, more make several pictures. <b>A click on a card in the picture turns it upside down</b>. A card without a scan shows Scryfall's picture of its printing, marked "stock picture".</p>
        <div class="row" style="margin-bottom:0.6rem">
          <select id="sale-background" title="The colour around the cards">
            <option value="dark">Dark background</option><option value="light">White background</option><option value="grey">Grey background</option>
          </select>
          <select id="sale-size" title="How large the picture is">
            <option value="facebook">2048 px (what Facebook keeps)</option><option value="full">Full size (about 2770 × 4240 px)</option>
          </select>
          <span class="muted" id="sale-summary"></span>
          <span style="flex:1"></span>
          <button class="sm" id="sale-previous" title="Previous picture">&#8249;</button>
          <span class="muted" id="sale-page"></span>
          <button class="sm" id="sale-next" title="Next picture">&#8250;</button>
          <button class="sm primary" id="sale-download">Download</button>
          <button class="sm" id="sale-download-all" title="Every picture, one file each">Download all</button>
        </div>
        <div class="sale-layout">
          <div class="sale-tiles" id="sale-tiles"></div>
          <div class="sale-preview"><canvas id="sale-canvas" title="A click on a card turns it upside down"></canvas></div>
        </div>
      </div>
    </div>`;
  const close = () => { $('modal-root').innerHTML = ''; SALE = null; };
  $('sale-close').onclick = close;
  $('modal-bg').onclick = (ev) => { if (ev.target.id === 'modal-bg') close(); };
  $('sale-tiles').onchange = (ev) => {
    const label = ev.target.closest('[data-tile]');
    if (!label || !SALE) return;
    SALE.tiles[Number(label.dataset.tile)].ticked = ev.target.checked;
    renderSaleTiles();
    drawSalePreview();
  };
  $('sale-canvas').onclick = (ev) => {
    if (!SALE || !SALE.layout) return;
    const canvas = ev.currentTarget;
    // From the shrunk picture on screen to the canvas's full-size pixels
    const x = ev.offsetX * canvas.width / canvas.clientWidth / SALE.layout.scale;
    const y = ev.offsetY * canvas.height / canvas.clientHeight / SALE.layout.scale;
    const cell = SALE.layout.cells.find((c) => x >= c.x && x <= c.x + c.width && y >= c.y && y <= c.y + c.height);
    if (!cell) return;
    cell.tile.flipped = !cell.tile.flipped;
    drawSalePreview();
  };
  ['sale-background', 'sale-size'].forEach((id) => { $(id).onchange = () => SALE && drawSalePreview(); });
  $('sale-previous').onclick = () => { SALE.page--; drawSalePreview(); };
  $('sale-next').onclick = () => { SALE.page++; drawSalePreview(); };
  // A download never saves the preview's canvas (redrawn on every change, and a drawing still
  // waiting for its pictures can be overtaken): everything is taken when the button is pressed
  // and drawn on a canvas of the download's own
  $('sale-download').onclick = async () => {
    const current = SALE, pages = salePages();
    if (!current || !pages.length) return;
    await exportSalePicture(current, saleSnapshot(pages[current.page]), saleOptions(), current.page + 1, pages.length);
  };
  $('sale-download-all').onclick = async () => {
    const current = SALE, pages = salePages().map(saleSnapshot), options = saleOptions();
    for (let i = 0; i < pages.length; i++) {
      const saved = await exportSalePicture(current, pages[i], options, i + 1, pages.length);
      pages[i].forEach((t) => { t.image = null; });   // a saved page lets go of its pictures
      if (!saved) return;
    }
  };
  renderSaleTiles();
  drawSalePreview();
}

function salePages() {
  const ticked = SALE.tiles.filter((t) => t.ticked), pages = [];
  for (let i = 0; i < ticked.length; i += SALE_PER_PICTURE) pages.push(ticked.slice(i, i + SALE_PER_PICTURE));
  return pages;
}

function renderSaleTiles() {
  $('sale-tiles').innerHTML = SALE.tiles.map((t, i) => `
    <label class="sale-tile ${t.ticked ? 'is-ticked' : ''}" data-tile="${i}">
      <input type="checkbox" ${t.ticked ? 'checked' : ''}>
      ${t.thumb ? `<img src="${esc(t.thumb)}" alt="" loading="lazy">` : '<span class="muted">No picture</span>'}
      <span><strong>${esc(t.card.card_name)}</strong><br><span class="muted">${esc(saleSecondLine(t.card))}${t.scryfall ? ' · Scryfall' : ''}</span></span>
    </label>`).join('');
  const pages = salePages(), ticked = pages.reduce((a, p) => a + p.length, 0);
  $('sale-summary').textContent = ticked ? `${ticked} card(s) · ${pages.length} picture(s)` : 'Nothing ticked';
}

function fitText(ctx, text, maxWidth, size, weight) {
  // The font shrunk until the text fits (down to 60%), then cut with an ellipsis
  let fontSize = size;
  ctx.font = `${weight} ${fontSize}px sans-serif`;
  while (ctx.measureText(text).width > maxWidth && fontSize > size * 0.6) {
    fontSize -= 2;
    ctx.font = `${weight} ${fontSize}px sans-serif`;
  }
  if (ctx.measureText(text).width <= maxWidth) return text;
  while (text.length > 1 && ctx.measureText(text + '…').width > maxWidth) text = text.slice(0, -1);
  return text + '…';
}

function saleOptions() {
  return { longest: SALE_SIZES[$('sale-size').value] || 0, colours: SALE_COLOURS[$('sale-background').value] || SALE_COLOURS.dark };
}

function saleSnapshot(tiles) {
  // Copies (the loaded picture is shared): a card turned while a download is drawn doesn't turn in it
  return tiles.map((t) => ({ ...t, source: t }));
}

async function drawSalePicture(canvas, tiles, options, isCurrent = () => true) {
  // One picture: rows of three, each card fitted into a card-shaped cell with its name and
  // printing under it. Returns the layout (for the clicks), or null when a newer drawing took over
  const images = await Promise.all(tiles.map(saleImage));
  if (!isCurrent()) return null;
  const columns = Math.min(SALE_COLUMNS, tiles.length), rows = Math.ceil(tiles.length / SALE_COLUMNS);
  const cellHeight = SALE_CARD_HEIGHT + SALE_CAPTION;
  const width = SALE_GAP + columns * (SALE_CARD_WIDTH + SALE_GAP);
  const height = SALE_GAP + rows * (cellHeight + SALE_GAP);
  const { longest, colours } = options;
  const scale = longest ? Math.min(1, longest / Math.max(width, height)) : 1;   // never made larger
  const [background, nameColour, lineColour] = colours;
  canvas.width = Math.round(width * scale);
  canvas.height = Math.round(height * scale);
  const ctx = canvas.getContext('2d');
  ctx.setTransform(scale, 0, 0, scale, 0, 0);
  ctx.imageSmoothingEnabled = true;
  ctx.imageSmoothingQuality = 'high';
  ctx.fillStyle = background;
  ctx.fillRect(0, 0, width, height);
  const cells = [];
  tiles.forEach((tile, i) => {
    const x = SALE_GAP + (i % SALE_COLUMNS) * (SALE_CARD_WIDTH + SALE_GAP);
    const y = SALE_GAP + Math.floor(i / SALE_COLUMNS) * (cellHeight + SALE_GAP);
    cells.push({ x, y, width: SALE_CARD_WIDTH, height: SALE_CARD_HEIGHT, tile: tile.source || tile });
    const image = images[i];
    if (image) {
      // Fitted whole into the cell (a scan is not exactly 63:88), centred, turned when asked
      const fit = Math.min(SALE_CARD_WIDTH / image.naturalWidth, SALE_CARD_HEIGHT / image.naturalHeight);
      const w = image.naturalWidth * fit, h = image.naturalHeight * fit;
      ctx.save();
      ctx.translate(x + SALE_CARD_WIDTH / 2, y + SALE_CARD_HEIGHT / 2);
      if (tile.flipped) ctx.rotate(Math.PI);
      ctx.drawImage(image, -w / 2, -h / 2, w, h);
      ctx.restore();
    } else {
      // No picture to be had: a frame, so the card keeps its place and its name
      ctx.strokeStyle = lineColour;
      ctx.lineWidth = 6;
      ctx.strokeRect(x + 3, y + 3, SALE_CARD_WIDTH - 6, SALE_CARD_HEIGHT - 6);
    }
    ctx.textAlign = 'center';
    ctx.textBaseline = 'alphabetic';
    ctx.fillStyle = nameColour;
    ctx.fillText(fitText(ctx, tile.card.card_name, SALE_CARD_WIDTH, 60, 700), x + SALE_CARD_WIDTH / 2, y + SALE_CARD_HEIGHT + 72);
    ctx.fillStyle = lineColour;
    // A picture that is not the person's scan says so: a buyer must not take it for the card on offer
    ctx.fillText(fitText(ctx, saleSecondLine(tile.card, tile.scryfall), SALE_CARD_WIDTH, 40, 400), x + SALE_CARD_WIDTH / 2, y + SALE_CARD_HEIGHT + 128);
  });
  return { scale, cells };
}

async function drawSalePreview() {
  const pages = salePages();
  SALE.page = Math.max(0, Math.min(SALE.page, pages.length - 1));
  $('sale-page').textContent = pages.length ? `${SALE.page + 1} / ${pages.length}` : '';
  $('sale-previous').disabled = SALE.page <= 0;
  $('sale-next').disabled = SALE.page >= pages.length - 1;
  $('sale-download').disabled = $('sale-download-all').disabled = !pages.length;
  $('sale-download-all').hidden = pages.length < 2;
  const canvas = $('sale-canvas');
  canvas.hidden = !pages.length;
  if (!pages.length) return;
  const drawing = ++SALE.drawing, current = SALE;
  const layout = await drawSalePicture(canvas, pages[SALE.page], saleOptions(), () => SALE === current && current.drawing === drawing);
  if (!layout) return;
  SALE.layout = layout;
  // Only the pictures of the page shown are kept
  const shown = new Set(pages[SALE.page]);
  SALE.tiles.forEach((t) => { if (!shown.has(t)) t.image = null; });
}

function saveSalePicture(canvas, tradeName, number, count) {
  return new Promise((resolve) => canvas.toBlob((blob) => {
    if (!blob) { toast('The picture could not be made', true); return resolve(); }
    const name = tradeName.replace(/[^A-Za-z0-9_-]+/g, '_').replace(/^_+|_+$/g, '') || 'cards';
    const a = document.createElement('a');
    a.href = URL.createObjectURL(blob);
    a.download = `${name}${count > 1 ? '_' + number : ''}.jpg`;
    document.body.appendChild(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(a.href), 10000);
    resolve();
  }, 'image/jpeg', 0.92));
}

async function exportSalePicture(current, tiles, options, number, count) {
  // false when the dialog was closed while its pictures loaded: nothing is saved then
  const stillOpen = () => SALE === current;
  const canvas = document.createElement('canvas');
  if (!await drawSalePicture(canvas, tiles, options, stillOpen)) return false;
  await saveSalePicture(canvas, current.trade.name, number, count);
  return stillOpen();
}

/* ---- "What Can I Build?" (Precons & Archetypes Modal) ---- */
if ($('btn-deck-ideas')) {
  $('btn-deck-ideas').onclick = () => openDeckIdeasModal();
}

async function openDeckIdeasModal() {
  const root = $('modal-root');
  const defaultKind = S.deckKind === 'arena' ? 'arena' : 'paper';
  root.innerHTML = `
    <div class="modal-backdrop" id="modal-bg">
      <div class="modal">
        <div class="modal-hdr">
          <h2>What Can I Build?</h2>
          <button class="ghost" id="m-close">&times; Close</button>
        </div>
        <div class="segmented" id="ideas-tabs" style="margin-bottom:0.75rem">
          <button type="button" data-tab="precons" class="active">Precons &amp; Archetypes</button>
          <button type="button" data-tab="printed">Printed Precons</button>
          <button type="button" data-tab="commanders">Commanders I Can Build</button>
          <button type="button" data-tab="card">Decks With a Card</button>
        </div>
        <div id="ideas-run" hidden></div>
        <div id="ideas-printed" hidden></div>
        <div id="ideas-precons">
        <div class="row" style="margin-bottom:0.5rem">
          <select id="ideas-kind">
            <option value="paper" ${defaultKind === 'paper' ? 'selected' : ''}>Match Physical Collection</option>
            <option value="arena" ${defaultKind === 'arena' ? 'selected' : ''}>Match MTG Arena Collection</option>
          </select>
          <select id="ideas-fmt">
            <option value="all">All formats</option>
            <option value="commander">Commander</option>
            <option value="standard">Standard</option>
            <option value="modern">Modern</option>
            <option value="pauper">Pauper</option>
          </select>
          <input type="search" id="ideas-q" placeholder="Filter precon or theme..." style="flex:1;min-width:160px">
          <button class="sm primary" id="ideas-go">Match</button>
        </div>
        <div class="precon-grid" id="ideas-grid"><div class="muted">Scoring precons against your collection...</div></div>
        </div>
      </div>
    </div>`;
  const close = () => { root.innerHTML = ''; };
  document.querySelectorAll('#ideas-tabs button').forEach((b) => {
    b.onclick = () => {
      document.querySelectorAll('#ideas-tabs button').forEach((x) => x.classList.toggle('active', x === b));
      const tab = b.dataset.tab;
      $('ideas-precons').hidden = tab !== 'precons';
      $('ideas-printed').hidden = tab !== 'printed';
      $('ideas-run').hidden = tab === 'precons' || tab === 'printed';
      if (tab === 'printed') openPrintedPrecons(close);
      else if (tab !== 'precons') openIdeasRun(tab, defaultKind);
    };
  });
  $('m-close').onclick = close;
  $('modal-bg').onclick = (ev) => { if (ev.target.id === 'modal-bg') close(); };

  const loadIdeas = async () => {
    const kind = $('ideas-kind').value;
    const fmt = $('ideas-fmt').value;
    const q = $('ideas-q').value.trim();
    const params = new URLSearchParams({ kind, format: fmt });
    if (q) params.set('q', q);
    try {
      const res = await api('/api/decks/ideas?' + params.toString());
      const grid = $('ideas-grid');
      if (!res.ideas.length) { grid.innerHTML = '<div class="muted">No precons match that filter.</div>'; return; }
      grid.innerHTML = '';
      for (const p of res.ideas) {
        const pct = Math.round(p.owned_percent || 0);
        const wc = p.missing_wildcards || {};
        const costTxt = kind === 'arena'
          ? `Need WC: M:${wc.mythic || 0} R:${wc.rare || 0} U:${wc.uncommon || 0} C:${wc.common || 0}`
          : (p.missing_value_usd != null ? `Missing est: ${fmtMoney(p.missing_value_usd, '$')}` : '');
        const card = document.createElement('div');
        card.className = 'precon-card';
        card.innerHTML = `
          <div class="row-between">
            <strong style="font-size:0.95rem">${esc(p.name)}</strong>
            <span>${renderColorPips(p.colors)}</span>
          </div>
          <div class="row" style="gap:0.35rem">
            <span class="pill muted">${esc(p.format)}</span>
            <span class="pill muted">${esc(p.set_code)}</span>
            <span class="pill ${pct >= 60 ? '' : 'warn'}">${pct}% owned</span>
          </div>
          <div class="muted" style="font-size:0.8rem">${esc(p.description)}</div>
          <div class="progress-track"><div class="progress-fill" style="width:${pct}%"></div></div>
          <div class="row-between muted" style="font-size:0.78rem">
            <span>${p.owned_cards}/${p.total_cards} owned (${p.missing_cards} missing)</span>
            <span>${esc(costTxt)}</span>
          </div>
          <div class="row" style="margin-top:0.25rem">
            <button class="sm primary" data-build="${esc(p.id)}" style="width:100%">+ Build This Deck</button>
          </div>`;
        card.querySelector('[data-build]').onclick = async () => {
          try {
            const created = await api('/api/decks/from-precon', {
              method: 'POST',
              body: JSON.stringify({ precon_id: p.id, kind }),
            });
            toast(`Created deck "${created.deck.name}"`);
            close();
            await loadDecks();
            openDeck(created.deck.id);
          } catch (e) { toast(e.message, true); }
        };
        grid.appendChild(card);
      }
    } catch (e) { toast(e.message, true); }
  };
  $('ideas-go').onclick = loadIdeas;
  $('ideas-kind').onchange = loadIdeas;
  $('ideas-fmt').onchange = loadIdeas;
  $('ideas-q').onkeydown = (e) => { if (e.key === 'Enter') loadIdeas(); };
  loadIdeas();
}

/* Printed precons (MTGJSON's list): look one up, see what of it is owned, and "I own this
   precon" (its cards into the collection as one batch, and a deck of them) */
async function openPrintedPrecons(closeModal) {
  const host = $('ideas-printed');
  if (host.dataset.ready) return;
  host.dataset.ready = '1';
  host.innerHTML = `
    <div class="row" style="margin-bottom:0.5rem">
      <select id="pp-fmt">
        <option value="all">All formats</option><option value="commander">Commander</option>
        <option value="standard">Standard</option><option value="pioneer">Pioneer</option>
        <option value="modern">Modern</option><option value="legacy">Legacy</option>
      </select>
      <input type="search" id="pp-q" placeholder="Name, set code or kind (e.g. Commander Deck)" style="flex:1;min-width:160px">
      <button class="sm primary" id="pp-go">Search</button>
    </div>
    <div id="pp-body"><div class="muted">Loading MTGJSON's precons...</div></div>`;
  const body = $('pp-body');
  const list = async () => {
    const params = new URLSearchParams({ format: $('pp-fmt').value, limit: '80' });
    const q = $('pp-q').value.trim();
    if (q) params.set('q', q);
    body.innerHTML = `<div class="muted">Loading MTGJSON&rsquo;s precons...</div>${skeletonRows(6, 'Loading precons')}`;
    try {
      const res = await api('/api/precons?' + params.toString());
      if (!res.precons.length) { body.innerHTML = '<div class="muted">No precon matches.</div>'; return; }
      body.innerHTML = `<div class="muted" style="font-size:0.8rem;margin-bottom:0.3rem">${res.total > res.precons.length ? `Newest ${res.precons.length} of ${res.total}` : `${res.total} precon(s)`}</div>
        <div class="suggest-list">${res.precons.map((p) => `<div class="suggest-row">
          <div style="min-width:0"><strong>${esc(p.name)}</strong>
            <div class="muted" style="font-size:0.78rem">${esc(p.kind)} · ${esc(p.set)} · ${esc(p.released)} · ${esc(p.format)}</div></div>
          <button class="sm" data-pp="${esc(p.file)}">View</button></div>`).join('')}</div>`;
      body.querySelectorAll('[data-pp]').forEach((b) => { b.onclick = () => view(b.dataset.pp); });
    } catch (e) { body.innerHTML = `<div class="muted">${esc(e.message)}</div>`; }
  };
  const view = async (file) => {
    body.innerHTML = `<div class="muted">Loading the deck...</div>${skeletonRows(6, 'Loading the deck')}`;
    try {
      const res = await api(`/api/precons/${encodeURIComponent(file)}`);
      const p = res.precon;
      body.innerHTML = `
        <div class="row-between"><div><strong>${esc(p.name)}</strong>
          <div class="muted" style="font-size:0.8rem">${esc(p.kind)} · ${esc(p.set)} · ${esc(p.released)} · You own ${res.owned} of its ${res.total} cards</div></div>
          <button class="sm ghost" id="pp-back">&lsaquo; Back</button></div>
        ${res.unknown.length ? `<div class="muted" style="font-size:0.8rem">Not in the card data (left out): ${res.unknown.map(esc).join(', ')}</div>` : ''}
        <div class="form-grid" style="margin:0.6rem 0">
          <div class="field"><label>Deck name</label><input id="pp-name" value="${esc(p.name)}"></div>
          <div class="field"><label>Location of the cards</label><input id="pp-loc" value="${esc((p.name || '').slice(0, 60))}" placeholder="Defaults to deck name"></div>
        </div>
        <button class="primary" id="pp-own" title="Its cards go into your collection (Near Mint, the printings in the box) as one batch you can undo, and it becomes a deck">I Own This Precon</button>
        <div class="suggest-list" style="margin-top:0.6rem">${res.cards.map((c) => `<div class="suggest-row">
          <div style="min-width:0">${c.quantity > 1 ? `${c.quantity}× ` : ''}<strong>${esc(c.name)}</strong>
            <span class="muted" style="font-size:0.78rem">${esc((c.set || '').toUpperCase())} #${esc(c.number)}${c.finish !== 'regular' ? ' · ' + esc(c.finish) : ''}${c.board !== 'main' ? ' · ' + esc(c.board) : ''}</span></div>
          <span class="pill ${c.owned ? '' : 'muted'}">${c.owned ? `own ${c.owned}` : 'not owned'}</span></div>`).join('')}</div>`;
      $('pp-back').onclick = list;
      let locEdited = false;
      $('pp-loc').oninput = () => { locEdited = true; };
      $('pp-name').oninput = () => {
        if (!locEdited) $('pp-loc').value = $('pp-name').value.trim().slice(0, 60);
      };
      $('pp-own').onclick = async () => {
        $('pp-own').disabled = true;
        try {
          const deckName = $('pp-name').value.trim();
          const deckLoc = $('pp-loc').value.trim() || deckName.slice(0, 60);
          const made = await api(`/api/precons/${encodeURIComponent(file)}/own`, {
            method: 'POST',
            body: JSON.stringify({ name: deckName, location: deckLoc }),
          });
          toast(`${made.added} cards added to the collection; deck "${made.deck.name}" made`);
          closeModal();
          S.colLoaded = false;
          await loadDecks();
          openDeck(made.deck.id);
        } catch (e) { toast(e.message, true); $('pp-own').disabled = false; }
      };
    } catch (e) { body.innerHTML = `<div class="muted">${esc(e.message)}</div>`; }
  };
  $('pp-go').onclick = list;
  $('pp-fmt').onchange = list;
  $('pp-q').onkeydown = (e) => { if (e.key === 'Enter') list(); };
  list();
}

/* "What can I build?" runs: they ask a site per commander / deck, so they run on the server and
   the page polls them (one per kind per user; Stop keeps what was found) */
async function openIdeasRun(kind, defaultKind) {
  const host = $('ideas-run');
  const fmts = ['standard', 'pioneer', 'modern', 'legacy', 'vintage', 'pauper', 'commander'];
  host.innerHTML = `
    <div class="row" style="margin-bottom:0.5rem">
      <select id="run-coll">
        <option value="paper" ${defaultKind === 'paper' ? 'selected' : ''}>Physical collection</option>
        <option value="arena" ${defaultKind === 'arena' ? 'selected' : ''}>MTG Arena collection</option>
      </select>
      ${kind === 'card' ? `<select id="run-fmt" title="Format">${fmts.map((f) => `<option value="${f}">${f[0].toUpperCase() + f.slice(1)}</option>`).join('')}</select>
        <input type="search" id="run-card" placeholder="One of your cards…" style="flex:1;min-width:140px">
        <input type="search" id="run-type" placeholder="Type (creature elf)" style="min-width:120px">
        <label class="chip-toggle" title="Hide the cards that a deck already uses"><input type="checkbox" id="run-free"><span>Not in a deck</span></label>
        <label class="chip-toggle" title="Only the cards that can be a commander"><input type="checkbox" id="run-cmd"><span>Commanders only</span></label>` : ''}
      <button class="sm primary" id="run-go">${kind === 'commanders' ? 'Rank My Commanders' : 'Find Decks'}</button>
      <button class="sm" id="run-stop" hidden>Stop</button>
    </div>
    <div class="muted" id="run-status" style="margin-bottom:0.5rem">${kind === 'commanders'
      ? 'Your legendary creatures, by how much of what EDHREC sees played with each you own. One question to EDHREC per commander (cached afterwards).'
      : 'Public Archidekt decks playing a card, by the share of each you own.'}</div>
    ${kind === 'card' ? `<div class="around-cards"><div class="muted" id="around-title" style="font-weight:700;font-size:0.78rem;text-transform:uppercase;margin-bottom:0.25rem">Your cards</div>
      <div id="around-list" class="suggest-list around-list"></div>
      <div class="row" style="justify-content:center"><button class="sm" id="around-more" hidden>More</button></div></div>` : ''}
    <div class="precon-grid" id="run-grid"></div>`;
  /* Build around a card: the user's cards legal in the format, from the deck search; a click picks one */
  if (kind === 'card') {
    let mine = [];
    let seq = 0;
    const list = async (more = false) => {
      const n = ++seq;
      const coll = $('run-coll').value;
      const p = new URLSearchParams({ owned: '1', format: $('run-fmt').value, offset: more ? mine.length : 0, limit: 40 });
      if (coll === 'arena') p.set('kind', 'arena');
      const q = $('run-card').value.trim();
      const t = $('run-type').value.trim();
      if (q) p.set('q', q);
      if (t) p.set('type', t);
      if ($('run-free').checked) p.set('free', '1');
      if ($('run-cmd').checked) p.set('commander', '1');
      let res;
      try { res = await api('/api/cards/deck-search?' + p); } catch (e) { toast(e.message, true); return; }
      if (n !== seq || !$('around-list')) return;
      mine = more ? mine.concat(res.cards) : res.cards;
      $('around-title').textContent = `Your cards legal in ${$('run-fmt').value}${coll === 'arena' ? ' (Arena)' : ''}: click one`;
      $('around-list').innerHTML = mine.map((c, i) => deckSearchRow(c, i, { paper: coll !== 'arena', actions: () => '' })).join('')
        || '<div class="muted">None of your cards match.</div>';
      $('around-more').hidden = !res.more;
      $('around-list').querySelectorAll('.search-row').forEach((row) => {
        const c = mine[+row.dataset.i];
        row.classList.add('pickable');
        hoverPicture(row.querySelector('.deck-row-name > span'), c.image_uri);
        row.onclick = () => {
          $('run-card').value = c.name;
          $('around-list').querySelectorAll('.search-row').forEach((r) => r.classList.toggle('picked', r === row));
        };
      });
    };
    let timer = null;
    const soon = () => { clearTimeout(timer); timer = setTimeout(() => list(), 250); };
    $('run-card').oninput = soon;
    $('run-type').oninput = soon;
    ['run-fmt', 'run-coll', 'run-free', 'run-cmd'].forEach((id) => { $(id).onchange = () => list(); });
    $('around-more').onclick = () => list(true);
    list();
  }
  const draw = (st) => {
    if (!$('run-grid')) return false;
    $('run-stop').hidden = !st.running;
    $('run-go').disabled = !!st.running;
    if (st.started) {
      $('run-status').textContent = (st.running ? `Working: ${st.done} of ${st.total || '…'}` : `${st.stopped ? 'Stopped' : 'Done'}: ${st.done} of ${st.total} looked at`)
        + (st.error ? ` · ${st.error}` : '') + (st.collection === 'arena' ? ' · Arena collection' : '');
    }
    $('run-grid').innerHTML = (st.items || []).map((it, i) => kind === 'commanders' ? `
      <div class="precon-card">
        <div class="row-between"><strong style="font-size:0.95rem">${esc(it.name)}</strong><span>${renderColorPips(it.identity)}</span></div>
        <div class="row" style="gap:0.35rem"><span class="pill ${it.fit >= 40 ? '' : 'warn'}">${it.fit}% fit</span><span class="pill muted">${it.decks.toLocaleString()} decks</span></div>
        <div class="progress-track"><div class="progress-fill" style="width:${it.fit}%"></div></div>
        <div class="muted" style="font-size:0.8rem">You own ${it.owned} of the ${it.total} cards EDHREC lists.</div>
        <button class="sm primary" data-cmd="${i}" style="width:100%">+ New Deck Around It</button>
      </div>` : `
      <div class="precon-card">
        <div class="row-between"><strong style="font-size:0.95rem"><a href="${esc(it.url)}" target="_blank" rel="noopener">${esc(it.name)}</a></strong><span class="muted">${esc(it.source)}</span></div>
        <div class="row" style="gap:0.35rem"><span class="pill ${it.percent >= 60 ? '' : 'warn'}">${it.percent}% owned</span><span class="pill muted">${it.views.toLocaleString()} views</span></div>
        <div class="progress-track"><div class="progress-fill" style="width:${it.percent}%"></div></div>
        <div class="muted" style="font-size:0.8rem">${it.owned} of ${it.total} cards${it.author ? ' · by ' + esc(it.author) : ''}</div>
        <button class="sm primary" data-url="${i}" style="width:100%">+ New Deck From It</button>
      </div>`).join('') || (st.started && !st.running ? '<div class="muted">Nothing found.</div>' : '');
    const items = st.items || [];
    $('run-grid').querySelectorAll('[data-cmd]').forEach((b) => {
      b.onclick = async () => {
        const it = items[+b.dataset.cmd];
        try {
          const coll = st.collection === 'arena' ? 'arena' : 'paper';
          const r = await api('/api/decks', { method: 'POST', body: JSON.stringify({ name: it.name, format: coll === 'arena' ? 'brawl' : 'commander', kind: coll }) });
          await api(`/api/decks/${r.deck.id}/cards`, { method: 'POST', body: JSON.stringify({ card_name: it.name, quantity: 1, board: 'commander' }) });
          $('modal-root').innerHTML = '';
          await loadDecks();
          openDeck(r.deck.id);
        } catch (e) { toast(e.message, true); }
      };
    });
    $('run-grid').querySelectorAll('[data-url]').forEach((b) => {
      b.onclick = async () => {
        b.disabled = true;
        try { await deckFromUrl(items[+b.dataset.url].url, st.collection === 'arena' ? 'arena' : 'paper'); } catch (e) { toast(e.message, true); b.disabled = false; }
      };
    });
    return true;
  };
  const poll = async () => {
    try {
      const st = await api(`/api/decks/ideas/${kind}`);
      if (draw(st) && st.running) setTimeout(poll, 1000);
    } catch (e) { toast(e.message, true); }
  };
  $('run-go').onclick = async () => {
    const body = { collection: $('run-coll').value };
    if (kind === 'card') {
      body.card = $('run-card').value.trim();
      body.format = $('run-fmt').value;
      if (!body.card) { toast('Name a card', true); return; }
    }
    try { draw(await api(`/api/decks/ideas/${kind}`, { method: 'POST', body: JSON.stringify(body) })); setTimeout(poll, 500); }
    catch (e) { toast(e.message, true); }
  };
  $('run-stop').onclick = async () => {
    try { draw(await api(`/api/decks/ideas/${kind}`, { method: 'POST', body: JSON.stringify({ stop: true }) })); } catch (e) { toast(e.message, true); }
  };
  poll();
}

/* ---- AI Assistant (MCP) API Tokens ---- */
async function loadApiTokens() {
  try {
    const res = await api('/api/api-tokens');
    const el = $('api-tokens-list');
    if (!el) return;
    const active = (res.tokens || []).filter((t) => !t.revoked_at);
    if (!active.length) { el.innerHTML = '<div class="muted">No API tokens created yet.</div>'; return; }
    el.innerHTML = active.map((t) => {
      const dt = t.created_at ? new Date(t.created_at * 1000).toLocaleString() : '';
      return `<div class="row-between" style="padding:0.5rem 0;border-bottom:1px solid var(--border)">
        <div>
          <strong>${esc(t.label || 'MCP Assistant')}</strong>
          <span class="pill ${t.allow_writes ? 'warn' : ''}">${t.allow_writes ? 'Read + Deck Edits' : 'Read-Only'}</span>
          ${dt ? `<div class="muted" style="font-size:0.75rem">Created ${esc(dt)}</div>` : ''}
        </div>
        <button class="sm danger" data-rev-api="${esc(t.id)}">Revoke</button>
      </div>`;
    }).join('');
    el.querySelectorAll('[data-rev-api]').forEach((b) => {
      b.onclick = async () => {
        try {
          await api('/api/api-tokens/' + encodeURIComponent(b.dataset.revApi), { method: 'DELETE' });
          toast('API token revoked');
          loadApiTokens();
        } catch (e) { toast(e.message, true); }
      };
    });
  } catch (e) { toast(e.message, true); }
}

if ($('btn-create-api-token')) {
  $('btn-create-api-token').onclick = async () => {
    try {
      const label = $('api-tok-label').value.trim() || 'MCP Assistant';
      const allow_writes = $('api-tok-writes').checked;
      const res = await api('/api/api-tokens', {
        method: 'POST',
        body: JSON.stringify({ label, allow_writes }),
      });
      $('api-tok-label').value = '';
      const args = ['--server', location.origin];
      if (allow_writes) args.push('--allow-deck-writes');
      const snippet = JSON.stringify({
        mcpServers: {
          'card-scanner': {
            command: 'card-mcp',
            args,
            env: { CARD_SCANNER_TOKEN: res.token },
          },
        },
      }, null, 2);
      const box = $('api-tok-created');
      box.hidden = false;
      box.innerHTML = `
        <div style="margin-bottom:0.4rem"><strong>API Token created (shown once):</strong></div>
        <div class="row" style="gap:0.4rem">
          <input class="mono" id="api-tok-val" readonly value="${esc(res.token)}" style="flex:1">
          <button class="sm primary" id="api-tok-copy">Copy Token</button>
          <button class="sm" id="api-tok-copy-cfg">Copy MCP JSON</button>
          <button class="sm ghost" id="api-tok-hide">Done</button>
        </div>
        <pre class="code-snippet">${esc(snippet)}</pre>`;
      $('api-tok-val').onclick = (ev) => ev.target.select();
      $('api-tok-copy').onclick = async () => {
        const ok = await copyText(res.token);
        toast(ok ? 'API token copied' : 'Copy failed — select manually', !ok);
      };
      $('api-tok-copy-cfg').onclick = async () => {
        const ok = await copyText(snippet);
        toast(ok ? 'MCP config JSON copied' : 'Copy failed — select manually', !ok);
      };
      $('api-tok-hide').onclick = () => { box.hidden = true; };
      toast('API token created');
      loadApiTokens();
    } catch (e) { toast(e.message, true); }
  };
}

/* ---- Admin Price Sources & Auto-Schedules ---- */
let pricePollTimer = null;
async function loadAdminPrices() {
  try {
    const res = await api('/api/prices/source');
    const sel = $('admin-price-source');
    if (sel) {
      sel.innerHTML = (res.choices || []).map((c) =>
        `<option value="${esc(c.id)}" ${c.id === res.source.id ? 'selected' : ''}>${esc(c.label)} (${c.currency})</option>`
      ).join('');
    }
    $('price-source-status').textContent = `Active: ${res.source.label} — ${res.source.from}`;
    if ($('ov-price')) $('ov-price').textContent = `${res.source.label.split(' ')[0]} (${res.source.currency})`;
    const sh = res.shops || {};
    if ($('ov-shops')) {
      $('ov-shops').textContent = sh.available
        ? `${(sh.buylist_count || 0).toLocaleString()} buylist offers`
        : 'Shop/buylist DB not synced';
    }
    const sy = res.sync || {};
    const shopMsg = sy.running
      ? `Syncing MTGJSON shop prices: ${sy.phase}`
      : (sh.available
        ? `Shop prices DB: ${(sh.priced_count || 0).toLocaleString()} retail · ${(sh.buylist_count || 0).toLocaleString()} Card Kingdom buylist offers (updated ${sh.updated_at || '—'})`
        : 'Shop/buylist prices not downloaded yet — click "Update Shop & Buylist Prices" to fetch daily MTGJSON Card Kingdom & Mana Pool prices.');
    $('shop-prices-status').textContent = sy.error ? `${shopMsg} · Last error: ${sy.error}` : shopMsg;
    clearTimeout(pricePollTimer);
    if (sy.running && S.activeTab === 'admin') {
      pricePollTimer = setTimeout(loadAdminPrices, 2500);
    }
  } catch { /* ignore */ }
}

if ($('btn-save-price-source')) {
  $('btn-save-price-source').onclick = async () => {
    try {
      const source = $('admin-price-source').value;
      const res = await api('/api/admin/prices/source', { method: 'POST', body: JSON.stringify({ source }) });
      S.priceSource = res.source;
      S.priceSymbol = res.source.symbol || '$';
      S.colLoaded = false;
      toast(`Switched to ${res.source.label} (repriced ${res.repriced_entries} entries)`);
      loadAdminPrices();
    } catch (e) { toast(e.message, true); }
  };
}

if ($('btn-update-shop-prices')) {
  $('btn-update-shop-prices').onclick = async () => {
    try {
      await api('/api/admin/prices/update', { method: 'POST' });
      toast('MTGJSON shop & buylist price download started');
      loadAdminPrices();
    } catch (e) { toast(e.message, true); }
  };
}

async function loadAdminSchedules() {
  try {
    const res = await api('/api/admin/schedules');
    const sc = res.schedules || {};
    const setSel = (id, val) => {
      const sel = $(id);
      if (!sel) return;
      const v = String(val ?? 0);
      if (![...sel.options].some((o) => o.value === v)) sel.add(new Option(`Every ${v} hours`, v));
      sel.value = v;
    };
    setSel('sched-catalog', sc.catalog_every_hours ?? 0);
    setSel('sched-prices', sc.prices_every_hours ?? 0);
    setSel('sched-backup', sc.backup_every_hours ?? 0);
    if ($('ov-sched')) {
      const active = [
        sc.catalog_every_hours ? `Catalog ${sc.catalog_every_hours}h` : null,
        sc.prices_every_hours ? `Prices ${sc.prices_every_hours}h` : null,
        sc.backup_every_hours ? `Backup ${sc.backup_every_hours}h` : null,
      ].filter(Boolean);
      $('ov-sched').textContent = active.length ? `${active.length} active` : 'Manual only';
      if ($('ov-sched-sub')) $('ov-sched-sub').textContent = active.length ? active.join(' · ') : 'All scheduled jobs off';
    }
  } catch { /* ignore */ }
}

if ($('btn-save-schedules')) {
  $('btn-save-schedules').onclick = async () => {
    try {
      await api('/api/admin/schedules', {
        method: 'PATCH',
        body: JSON.stringify({
          catalog_every_hours: Number($('sched-catalog').value) || 0,
          prices_every_hours: Number($('sched-prices').value) || 0,
          backup_every_hours: Number($('sched-backup').value) || 0,
        }),
      });
      toast('Auto-schedules saved');
      loadAdminSchedules();
    } catch (e) { toast(e.message, true); }
  };
}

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
    const wantedTab = new URLSearchParams(location.search).get('tab');
    const allowedTabs = ['scanner', 'collection', 'decks', 'trades', 'sharing'];
    if (me.user.role === 'admin') allowedTabs.push('admin');
    switchTab(allowedTabs.includes(wantedTab) ? wantedTab : 'collection');
    checkSetup();
  } catch { location.href = '/login'; }
})();
