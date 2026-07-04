pub(crate) const INDEX_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Market Data Viewer</title>
<style>
:root {
  color-scheme: light;
  --bg: #f7f8fb;
  --panel: #ffffff;
  --line: #d9dee8;
  --soft-line: #edf0f5;
  --text: #1f2937;
  --muted: #697386;
  --bid: #2563eb;
  --bid-soft: rgba(37, 99, 235, 0.14);
  --ask: #b42318;
  --ask-soft: rgba(180, 35, 24, 0.14);
  --accent: #315c96;
  --accent-soft: #e8f0fb;
  --good: #0f766e;
  --warn: #a16207;
  --button-bg: #ffffff;
  --row-bg: #ffffff;
  --nav-bg: #f4f7fb;
  --shadow: rgba(17, 24, 39, 0.08);
  --level-height: 23px;
}
:root[data-theme="dark"] {
  color-scheme: dark;
  --bg: #0f172a;
  --panel: #111827;
  --line: #334155;
  --soft-line: #243247;
  --text: #e5e7eb;
  --muted: #94a3b8;
  --bid: #93c5fd;
  --bid-soft: rgba(147, 197, 253, 0.16);
  --ask: #fca5a5;
  --ask-soft: rgba(252, 165, 165, 0.16);
  --accent: #93c5fd;
  --accent-soft: #1e3a5f;
  --good: #5eead4;
  --warn: #fbbf24;
  --button-bg: #172033;
  --row-bg: #111827;
  --nav-bg: #172033;
  --shadow: rgba(0, 0, 0, 0.28);
}
* { box-sizing: border-box; }
body {
  margin: 0;
  background: var(--bg);
  color: var(--text);
  font: 13px/1.4 ui-sans-serif, system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
}
header {
  align-items: center;
  background: var(--panel);
  border-bottom: 1px solid var(--line);
  display: grid;
  gap: 12px;
  grid-template-columns: minmax(160px, 1fr) auto auto auto;
  padding: 10px 14px;
  position: sticky;
  top: 0;
  z-index: 4;
}
h1 {
  font-size: 15px;
  font-weight: 650;
  margin: 0;
}
button, input {
  font: inherit;
}
button {
  align-items: center;
  background: var(--button-bg);
  border: 1px solid var(--line);
  border-radius: 6px;
  color: var(--text);
  cursor: pointer;
  display: inline-flex;
  height: 32px;
  justify-content: center;
  min-width: 34px;
  padding: 0 10px;
}
button:hover { background: var(--accent-soft); border-color: var(--accent); }
input {
  background: var(--button-bg);
  border: 1px solid var(--line);
  border-radius: 6px;
  color: var(--text);
  height: 32px;
  min-width: 18ch;
  padding: 0 9px;
}
.levels-control {
  align-items: center;
  color: var(--muted);
  display: flex;
  gap: 7px;
  white-space: nowrap;
}
.levels-input {
  min-width: 0;
  text-align: right;
  width: 74px;
}
.add-form {
  align-items: center;
  display: flex;
  gap: 7px;
}
.status {
  align-items: center;
  color: var(--muted);
  display: flex;
  gap: 8px;
  justify-content: flex-end;
  min-width: 0;
}
.status-dot {
  background: var(--warn);
  border-radius: 999px;
  height: 8px;
  width: 8px;
}
.status-dot.connected { background: var(--good); }
.theme-toggle {
  font-size: 16px;
  font-weight: 700;
  width: 34px;
}
main {
  padding: 12px;
}
.available {
  display: grid;
  gap: 6px;
  margin-bottom: 12px;
}
.asset-selector, .feed-selector {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
.asset-chip {
  background: var(--button-bg);
  border: 1px solid var(--line);
  border-radius: 6px;
  color: var(--text);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
  font-weight: 750;
  height: 28px;
  min-width: 58px;
}
.asset-chip.selected {
  background: var(--accent-soft);
  border-color: var(--accent);
}
.feed-chip {
  background: var(--nav-bg);
  border: 1px solid var(--line);
  border-radius: 999px;
  color: var(--text);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 11px;
  height: 25px;
  padding: 0 9px;
}
.ladders {
  align-items: start;
  display: grid;
  gap: 12px;
  grid-template-columns: repeat(auto-fill, minmax(300px, 300px));
  overflow-x: auto;
}
.empty {
  align-items: center;
  border: 1px dashed var(--line);
  border-radius: 8px;
  color: var(--muted);
  display: flex;
  height: 120px;
  justify-content: center;
  max-width: 420px;
}
.ladder {
  background: var(--panel);
  border: 1px solid var(--line);
  border-radius: 8px;
  box-shadow: 0 1px 2px var(--shadow);
  min-width: 0;
  overflow: hidden;
  width: 100%;
}
.ladder-header {
  align-items: center;
  border-bottom: 1px solid var(--line);
  display: grid;
  gap: 8px;
  grid-template-columns: 1fr auto;
  padding: 9px 10px;
}
.instrument {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 13px;
  font-weight: 750;
  overflow-wrap: anywhere;
}
.ladder-meta {
  color: var(--muted);
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  grid-column: 1 / -1;
}
.remove {
  height: 26px;
  min-width: 28px;
  padding: 0;
}
.book-table {
  border-collapse: separate;
  border-spacing: 0;
  table-layout: fixed;
  width: 100%;
}
.book-table th {
  background: var(--nav-bg);
  color: var(--muted);
  font-size: 11px;
  font-weight: 650;
  height: 25px;
}
.book-table th, .book-table td {
  border-bottom: 1px solid var(--soft-line);
  font-variant-numeric: tabular-nums;
  overflow: hidden;
  padding: 2px 7px;
  text-align: right;
  white-space: nowrap;
}
.book-table td {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  height: var(--level-height);
}
.qty { width: 27.2%; }
.price { width: 27.2%; }
.depth { position: relative; width: 45.6%; }
.number {
  display: inline-grid;
  grid-template-columns: minmax(0, auto);
  justify-content: end;
  max-width: 100%;
}
.number-decimal {
  grid-template-columns: minmax(0, auto) 1.25ch var(--fraction-ch);
}
.number-int {
  overflow: hidden;
  text-align: right;
}
.number-dot,
.number-frac {
  text-align: left;
}
.number-placeholder {
  visibility: hidden;
}
.bar {
  bottom: 4px;
  opacity: 0.88;
  position: absolute;
  right: 7px;
  top: 4px;
}
.ask-row .bar { background: var(--ask-soft); }
.bid-row .bar { background: var(--bid-soft); }
.ask-row .price { color: var(--ask); }
.bid-row .price { color: var(--bid); }
.mid-row td {
  background: var(--nav-bg);
  color: var(--muted);
  font-family: ui-sans-serif, system-ui, sans-serif;
  font-size: 11px;
  height: 28px;
  text-align: center;
}
.waiting {
  color: var(--muted);
  padding: 24px 10px;
  text-align: center;
}
@media (max-width: 720px) {
  header {
    grid-template-columns: 1fr auto;
  }
  .add-form, .levels-control, .status {
    grid-column: 1 / -1;
    justify-content: flex-start;
  }
  .ladders {
    grid-template-columns: minmax(0, 1fr);
  }
  .ladder {
    width: 100%;
  }
}
</style>
</head>
<body>
<header>
  <h1>Market Data Viewer</h1>
  <form class="add-form" id="add-form">
    <input id="instrument-input" list="feed-options" autocomplete="off" placeholder="KURU.MONUSDC">
    <datalist id="feed-options"></datalist>
    <button type="submit" title="Add ladder" aria-label="Add ladder">+</button>
  </form>
  <label class="levels-control" title="Max book levels">
    Levels
    <input class="levels-input" id="levels-input" type="number" min="1" max="200" step="1" inputmode="numeric" aria-label="Max book levels">
  </label>
  <div class="status">
    <span class="status-dot" id="status-dot"></span>
    <span id="status-text">starting</span>
    <button class="theme-toggle" id="theme-toggle" title="Toggle dark mode" aria-label="Toggle dark mode">◐</button>
  </div>
</header>
<main>
  <div class="available" id="available"></div>
  <div class="ladders" id="ladders"></div>
</main>
<script>
const URL_PARAM_LEVELS = "levels";
const URL_PARAM_MARKETS = "markets";
const books = new Map();
const feeds = new Map();
const ladders = new Set(initialMarkets());
const MIN_LEVELS = 1;
const MAX_LEVELS = 200;
const DEFAULT_LEVELS = 15;
let latestStatus = { connection: "starting", message: "starting" };
let serverBookDepth = 50;
let maxLevels = initialMaxLevels();
let maxLevelsIsUserSet = urlHasParam(URL_PARAM_LEVELS);
let selectedAsset = "";
let renderedAvailableKey = "";
let renderedDatalistKey = "";
let pendingAvailableRender = false;
let emptyLaddersRendered = false;

const ASSET_GROUPS = [
  { key: "BTC", aliases: ["BTC"] },
  { key: "ETH", aliases: ["ETH", "WETH"] },
  { key: "MON", aliases: ["MON"] },
  { key: "GOLD", aliases: ["GOLD", "XAU", "XAUT", "XAUT0"] },
];

const els = {
  form: document.getElementById("add-form"),
  input: document.getElementById("instrument-input"),
  options: document.getElementById("feed-options"),
  levelsInput: document.getElementById("levels-input"),
  available: document.getElementById("available"),
  ladders: document.getElementById("ladders"),
  statusText: document.getElementById("status-text"),
  statusDot: document.getElementById("status-dot"),
  themeToggle: document.getElementById("theme-toggle"),
};

function applyTheme(theme) {
  document.documentElement.dataset.theme = theme;
}

els.themeToggle.addEventListener("click", () => {
  const current = document.documentElement.dataset.theme === "dark" ? "dark" : "light";
  applyTheme(current === "dark" ? "light" : "dark");
});
applyTheme("light");

els.levelsInput.value = String(maxLevels);

els.levelsInput.addEventListener("input", () => {
  maxLevels = parseMaxLevels(els.levelsInput.value) || MIN_LEVELS;
  maxLevelsIsUserSet = true;
  els.levelsInput.value = String(maxLevels);
  syncUrlParams();
  renderLadders();
});

els.form.addEventListener("submit", event => {
  event.preventDefault();
  const instrument = canonicalInstrument(els.input.value);
  if (!instrument) return;
  ladders.add(instrument);
  els.input.value = "";
  syncUrlParams();
  renderLadders();
});

els.input.addEventListener("blur", () => {
  if (pendingAvailableRender) {
    renderAvailable();
  }
});

els.available.addEventListener("click", event => {
  const assetButton = event.target.closest("button[data-asset]");
  if (assetButton) {
    selectedAsset = assetButton.dataset.asset;
    renderAvailable();
    return;
  }
  const button = event.target.closest("button[data-feed]");
  if (!button) return;
  ladders.add(button.dataset.feed);
  syncUrlParams();
  renderLadders();
});

els.ladders.addEventListener("pointerdown", event => {
  if (event.button !== 0) return;
  removeLadderFromEvent(event);
});

els.ladders.addEventListener("click", event => {
  removeLadderFromEvent(event);
});

function canonicalInstrument(value) {
  return String(value || "").trim().toUpperCase();
}

function applySnapshot(snapshot) {
  serverBookDepth = parseMaxLevels(snapshot.book_depth) || serverBookDepth;
  if (!maxLevelsIsUserSet) {
    maxLevels = Math.min(DEFAULT_LEVELS, serverBookDepth);
    els.levelsInput.value = String(maxLevels);
    if (ladders.size > 0 && !urlHasParam(URL_PARAM_LEVELS)) {
      syncUrlParams();
    }
  }
  latestStatus = snapshot.status || latestStatus;
  for (const feed of snapshot.feeds || []) {
    feeds.set(feed.instrument, feed);
  }
  for (const book of snapshot.books || []) {
    books.set(book.instrument, book);
    if (!feeds.has(book.instrument)) {
      feeds.set(book.instrument, { instrument: book.instrument, feed_id: book.instrument, channel: "default" });
    }
  }
  render();
}

function render() {
  renderStatus();
  renderAvailable();
  renderLadders();
}

function renderStatus() {
  const label = latestStatus.connection || "unknown";
  els.statusText.textContent = `${label}: ${latestStatus.message || ""}`;
  els.statusDot.classList.toggle("connected", label === "connected");
}

function renderAvailable() {
  const instruments = Array.from(feeds.keys()).sort();
  const feedListKey = instruments.join("\n");
  if (feedListKey !== renderedDatalistKey && document.activeElement === els.input) {
    pendingAvailableRender = true;
  } else if (feedListKey !== renderedDatalistKey) {
    els.options.innerHTML = instruments.map(instrument => `<option value="${escapeHtml(instrument)}"></option>`).join("");
    renderedDatalistKey = feedListKey;
    pendingAvailableRender = false;
  }

  const availableKey = `${selectedAsset}\n${feedListKey}`;
  if (availableKey === renderedAvailableKey) return;
  const group = ASSET_GROUPS.find(item => item.key === selectedAsset);
  const feedButtons = group
    ? instruments
        .filter(instrument => instrumentMatchesAsset(instrument, group))
        .map(instrument => `<button class="feed-chip" type="button" data-feed="${escapeHtml(instrument)}">${escapeHtml(instrument)}</button>`)
        .join("")
    : "";
  els.available.innerHTML = `<div class="asset-selector" aria-label="Asset">
    ${ASSET_GROUPS.map(item => {
      const selected = item.key === selectedAsset;
      return `<button class="asset-chip${selected ? " selected" : ""}" type="button" data-asset="${item.key}" aria-pressed="${selected}">${item.key}</button>`;
    }).join("")}
  </div><div class="feed-selector">${feedButtons}</div>`;
  renderedAvailableKey = availableKey;
}

function instrumentMatchesAsset(instrument, group) {
  const symbol = instrumentSymbol(instrument);
  return group.aliases.some(alias => symbol.startsWith(alias));
}

function instrumentSymbol(instrument) {
  const normalized = canonicalInstrument(instrument);
  const dot = normalized.indexOf(".");
  return dot >= 0 ? normalized.slice(dot + 1) : normalized;
}

function renderLadders() {
  const instruments = Array.from(ladders);
  if (instruments.length === 0) {
    if (!emptyLaddersRendered) {
      els.ladders.innerHTML = `<div class="empty">0 ladders</div>`;
      emptyLaddersRendered = true;
    }
    return;
  }
  emptyLaddersRendered = false;
  els.ladders.innerHTML = instruments.map(renderLadder).join("");
}

function removeLadderFromEvent(event) {
  const button = event.target.closest("button.remove[data-instrument]");
  if (!button) return;
  event.preventDefault();
  event.stopPropagation();
  ladders.delete(button.dataset.instrument);
  syncUrlParams();
  renderLadders();
}

function renderLadder(instrument) {
  const book = books.get(instrument);
  const feed = feeds.get(instrument) || {};
  const channel = (feed.channel || "").trim();
  const meta = [
    channel && channel.toLowerCase() !== "default" ? channel : null,
    book?.publisher_sequence != null ? `seq ${book.publisher_sequence}` : null,
    book?.spread_bps != null ? `${formatNumber(book.spread_bps, 2)} bps` : null,
    book?.mid != null ? `mid ${formatPrice(book.mid)}` : null,
  ].filter(Boolean).join(" · ");
  const body = book ? renderBookRows(book) : `<div class="waiting">waiting for data</div>`;
  return `<section class="ladder">
    <div class="ladder-header">
      <div class="instrument">${escapeHtml(instrument)}</div>
      <button class="remove" type="button" data-instrument="${escapeHtml(instrument)}" title="Remove ladder" aria-label="Remove ladder">×</button>
      <div class="ladder-meta">${escapeHtml(meta || feed.feed_id || "")}</div>
    </div>
    ${body}
  </section>`;
}

function renderBookRows(book) {
  const depth = maxLevels || serverBookDepth;
  const asks = (book.asks || []).slice(0, depth).reverse();
  const bids = (book.bids || []).slice(0, depth);
  const levels = [...asks, ...bids];
  const qtyFractionDigits = maxFractionDigits(levels, level => formatQuantity(level.quantity));
  const priceFractionDigits = maxFractionDigits(levels, level => formatPrice(level.price));
  const maxQty = Math.max(1, ...asks.map(l => l.quantity || 0), ...bids.map(l => l.quantity || 0));
  return `<table class="book-table">
    <thead><tr><th class="qty">Qty</th><th class="price">Price</th><th class="depth">Depth</th></tr></thead>
    <tbody>
      ${asks.map(level => renderLevel(level, maxQty, "ask-row", qtyFractionDigits, priceFractionDigits)).join("")}
      <tr class="mid-row"><td colspan="3">${midLabel(book)}</td></tr>
      ${bids.map(level => renderLevel(level, maxQty, "bid-row", qtyFractionDigits, priceFractionDigits)).join("")}
    </tbody>
  </table>`;
}

function renderLevel(level, maxQty, cls, qtyFractionDigits, priceFractionDigits) {
  const width = Math.max(2, Math.min(100, (Number(level.quantity || 0) / maxQty) * 100));
  return `<tr class="${cls}">
    <td class="qty">${renderAlignedNumber(formatQuantity(level.quantity), qtyFractionDigits)}</td>
    <td class="price">${renderAlignedNumber(formatPrice(level.price), priceFractionDigits)}</td>
    <td class="depth"><span class="bar" style="width:${width}%"></span></td>
  </tr>`;
}

function midLabel(book) {
  const parts = [];
  if (book.spread_bps != null) parts.push(`${formatNumber(book.spread_bps, 2)} bps`);
  if (book.mid != null) parts.push(`mid ${formatPrice(book.mid)}`);
  return escapeHtml(parts.join(" · ") || "spread");
}

function formatPrice(value) {
  return formatNumber(value, priceDecimals(value));
}

function formatQuantity(value) {
  return formatNumber(value, quantityDecimals(value));
}

function formatNumber(value, decimals) {
  if (!Number.isFinite(Number(value))) return "";
  return Number(value).toFixed(decimals).replace(/[.]?0+$/, "");
}

function maxFractionDigits(values, formatter) {
  return values.reduce((max, value) => {
    const formatted = formatter(value);
    const decimalIndex = formatted.indexOf(".");
    return Math.max(max, decimalIndex === -1 ? 0 : formatted.length - decimalIndex - 1);
  }, 0);
}

function renderAlignedNumber(formatted, fractionDigits) {
  if (!formatted) return "";
  const [integer, fraction = ""] = formatted.split(".");
  if (fractionDigits <= 0) {
    return `<span class="number"><span class="number-int">${escapeHtml(integer)}</span></span>`;
  }
  const dotClass = fraction ? "number-dot" : "number-dot number-placeholder";
  return `<span class="number number-decimal" style="--fraction-ch:${fractionDigits}ch"><span class="number-int">${escapeHtml(integer)}</span><span class="${dotClass}">.</span><span class="number-frac">${escapeHtml(fraction)}</span></span>`;
}

function priceDecimals(value) {
  const abs = Math.abs(Number(value));
  if (abs >= 1000) return 2;
  if (abs >= 1) return 5;
  return 8;
}

function quantityDecimals(value) {
  const abs = Math.abs(Number(value));
  if (abs >= 1000) return 1;
  if (abs >= 1) return 4;
  return 6;
}

function initialMaxLevels() {
  return parseMaxLevels(new URLSearchParams(window.location.search).get(URL_PARAM_LEVELS)) || DEFAULT_LEVELS;
}

function initialMarkets() {
  const params = new URLSearchParams(window.location.search);
  const rawMarkets = [
    params.get(URL_PARAM_MARKETS) || "",
    ...params.getAll("market"),
  ];
  return rawMarkets
    .flatMap(value => String(value).split(","))
    .map(canonicalInstrument)
    .filter(Boolean);
}

function parseMaxLevels(value) {
  const parsed = Number.parseInt(String(value ?? ""), 10);
  if (!Number.isFinite(parsed)) return null;
  return Math.max(MIN_LEVELS, Math.min(MAX_LEVELS, parsed));
}

function syncUrlParams() {
  const url = new URL(window.location.href);
  const levels = maxLevels || serverBookDepth;
  if (levels) {
    url.searchParams.set(URL_PARAM_LEVELS, String(levels));
  }
  const markets = Array.from(ladders);
  if (markets.length > 0) {
    url.searchParams.set(URL_PARAM_MARKETS, markets.join(","));
  } else {
    url.searchParams.delete(URL_PARAM_MARKETS);
  }
  url.searchParams.delete("market");
  if (url.href !== window.location.href) {
    window.history.replaceState(null, "", url);
  }
}

function urlHasParam(name) {
  return new URLSearchParams(window.location.search).has(name);
}

function escapeHtml(value) {
  return String(value ?? "").replace(/[&<>"']/g, ch => ({
    "&": "&amp;",
    "<": "&lt;",
    ">": "&gt;",
    "\"": "&quot;",
    "'": "&#39;",
  }[ch]));
}

const events = new EventSource("/events");
events.addEventListener("snapshot", event => applySnapshot(JSON.parse(event.data)));
events.addEventListener("books", event => applySnapshot(JSON.parse(event.data)));
events.addEventListener("status", event => applySnapshot(JSON.parse(event.data)));
events.onerror = () => {
  latestStatus = { connection: "disconnected", message: "event stream reconnecting" };
  renderStatus();
};
</script>
</body>
</html>
"#;
