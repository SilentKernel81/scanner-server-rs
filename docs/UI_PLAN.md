# UI plan: five techniques (2026-12-20)

Scope: the web page (`web/app/app.js`, `app.css`, `crates/card-server/src/web/app_page.rs`) and one
server event. Every animation is short (150-300 ms), CSS-only where possible, and switched off under
`prefers-reduced-motion`. Each step is its own commit, tested in headless Chromium against a temp
server (and a test station where a capture is needed), then installed.

## 1. Answer within 0.4 s (Doherty threshold) - done 2026-12-20
- **Server:** in the capture upload (`routes/stations.rs`, after `enqueue_pending_capture`), emit
  `capture_received {station, capture_id, file}` to the target user. The capture file is already
  written then, so its URL works at once.
- **Page:** on `capture_received`, when the reading has not come within 250 ms, put a placeholder row at the top of Scanned Inventory: the capture
  thumbnail, "Reading…" and a soft shimmer. On `card_captured` with the same `capture_id`, replace it
  with the real row, or remove it when the card went to review (the review count pulses, see 3). A
  placeholder left for over 30 s says "Still waiting to be read"; after 10 min it is dropped.
- **Collection:** while it loads, show the table's outline (grey rows, the summary boxes) instead of
  an empty page. The same goes for a deck's list.

## 2. Bigger, closer targets (Fitts's law), review page first - done 2026-12-20
- A candidate is picked by clicking anywhere on its card picture (the whole tile), not only its button.
- Put **Add & Next** right under the chosen card, large: next to what you just looked at, not at the
  bottom of the page. Condition and location stay beside it.
- Make the finish choice (★ foil / • non-foil) two large buttons instead of a small select.
- Prev/Next/Delete stay as they are; the keys stay too.
- Done as: the decision (chosen card, finish, condition, location, Add) is a bar that stays at the
  bottom of the screen; a double-click on a candidate adds it, unless the finish is to be checked.
- **Scanner page:** Auto-Capture and Capture become large buttons, the most used controls, next to
  the live picture.

## 3. Pulse to confirm - done 2026-12-20
- A new row in Scanned Inventory pulses once (a short glow on its background).
- The review count and the queue pill pulse when they change.
- Review: the chosen candidate pulses when picked. After Add, the next item slides in, and the
  thumbnail strip pulses its count.
- Smaller confirmations: Lock Focus locked, a deck saved, a station setting applied (the button pulses
  instead of only a toast).
- One CSS class `.pulse`, restarted for each confirmation.
- Done as: `pulse(el)` / `pulse(el, 'row')`, `setCount()` for counts, and for the whole page the
  control last clicked pulses when a success toast follows within 6 s.

## 4. Stage the focus: what needs you now - done 2026-12-20
- A banner over the Scanner page for events that stop scanning: the dropper is empty (auto-capture
  off), a card back was seen, a station went offline, or a duplicate paused the run. The rest of the
  page dims slightly, and the banner offers the next step ("Refill, then Auto-Capture on", "Open
  review"). It stays until done or dismissed, unlike a toast.
- Done as: `showScanAlert()`; the server now tells the page `station_online` / `station_offline`.
- Review page: while one item is open, the strip and the search dim, and the capture, the candidates
  and Add are at full strength.

## 5. Expand the same element - done 2026-12-20 for scanning
- Collection, decks and Scanned Inventory: clicking a thumbnail opens the card's details window by
  growing the thumbnail into the large picture, which shrinks back when the window closes. The details
  window itself stays as it is.
- Review: Zoom grows the capture from where it is on the page.
- Done as `expandable()` / `expandPicture()` with the Web Animations API (works in every browser):
  Scanned Inventory's thumbnails and the review zoom. The Collection and decks' card window: with
  the whole-project pass.

## Order
1 → 3 → 2 → 4 → 5. Steps 1 and 3 change how a dropper run feels and are small. Step 2 is the biggest
change to a page you use. Steps 4 and 5 build on the CSS that 1 and 3 add.

## The whole project - done 2026-12-21 (A-E)
The same five over every other tab. One commit per item, each tested in headless Chromium against a
temp server with a collection and decks imported (never `~/.card-scanner` or the house server).

- **A. The card window grows out of the card (5), Collection and share pages.** A click on a grid tile,
  a list row or a Statistics tile opens the card window with its picture grown out of that
  card's picture, and shrunk back into it on close (looked up again by id: after an edit the list
  is drawn again; no movement when it is gone). The window fades in around it. Both windows (paper
  and Arena) and every way to close (Close, the backdrop, Esc - new for every window, after a save or
  a delete). The share page loads only app.css: its own small copy of the helper.
- **B. Decks: Visual Stacks (2, 5).** A click on a card no longer asks to remove a copy: it shows
  the card large, grown from it; − and + on the card's badge change the count.
- **C. Answer at once (1).** The + / − in a deck's list and in the Collection's list show the new
  count at once, the server after (put back, with the reason, if it refuses). The outline of a
  list while it loads the first time - the deck gallery, Open Trades, History, Buy List, Others'
  collections, Find Spare Cards - never on a refresh after an edit. The slow lookups on other sites
  (Suggestions, Popular Decks, What Can I Build?) show the outline with what they are asking.
- **D. Pulse (3).** A deck's row whose count changed, a collection row or tile after an edit in the card
  window; the Trades badges (Open, History, Buy List) and the bulk bar's count pulse when they change.
  The control clicked already pulses on success everywhere (step 3).
- **E. Targets and focus (2, 4).** The deck list's − / + and the Collection's pager get larger hit
  areas; the bulk bar (already sticky) is the one place to act while cards are selected: the list
  under it unchanged.

Sharing & Stations and Admin are forms: the click pulse (step 3) and Esc for their windows (A) are
enough there.

## Not in this plan
Hick's law (folding filters), icon crossfades, mask reveals, rubber band (see the conversation of
2026-12-20).
