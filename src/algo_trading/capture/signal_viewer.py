from __future__ import annotations

from collections.abc import Sequence
from dataclasses import dataclass
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import html
import json
from pathlib import Path
import subprocess
import tempfile
import threading
from typing import Any
from urllib.parse import urlparse
import webbrowser

from algo_trading.capture.cloud_prefetch import (
    Runner,
    instruments_from_spec,
    object_store_from_env,
    prefetch_market_data,
    runner_with_env,
)
from algo_trading.capture.data_capture import (
    DataCaptureSpec,
    _capture_command,
    _capture_env,
    _repo_root,
)
from algo_trading.signals import Signal


JsonObject = dict[str, Any]


def build_signal_viewer(
    instrument: str | Sequence[str],
    signals: Sequence[Signal],
    starttime: int | str | datetime,
    endtime: int | str | datetime,
    *,
    init_time: int | str | datetime | None = None,
    market_data_root: str | Path | None = None,
    market_data_config_path: str | Path | None = None,
    binary_path: str | Path | Sequence[str | Path] | None = None,
    book_depth: int = 50,
    source_from_cloud: bool = False,
    remote: str | None = None,
    catalog_root: str | Path | None = None,
    data_prefix: str | None = None,
    catalog_prefix: str | None = None,
    channel: str = "default",
    refresh_manifest: bool = False,
    rclone_bin: str = "rclone",
    rclone_config_path: str | Path | None = None,
    fetch_runner: Runner | None = None,
    host: str = "127.0.0.1",
    port: int = 0,
    open_browser: bool = True,
    block: bool = True,
) -> "SignalViewerServer":
    """Build a packet-level signal trace and serve it in a local browser UI."""

    if book_depth <= 0:
        raise ValueError("book_depth must be positive")
    if not signals:
        raise ValueError("signals must include at least one signal")
    viewer_instruments = _viewer_instruments(instrument)

    spec = DataCaptureSpec(
        signals=list(signals),
        samplers=[],
        capture_signals=list(signals),
        init_ts=_viewer_timestamp(init_time) if init_time is not None else None,
        start_ts=_viewer_timestamp(starttime),
        end_ts=_viewer_timestamp(endtime),
    )
    env: dict[str, str | Path] = {}
    if market_data_root is not None:
        env["MARKET_DATA_ROOT"] = market_data_root
    if market_data_config_path is not None:
        env["MARKET_DATA_CONFIG"] = market_data_config_path
    trace_env = _capture_env(env)
    spec_payload = spec.to_dict()

    temp_dir = tempfile.TemporaryDirectory(prefix="algo-mm-signal-viewer-")
    root = Path(temp_dir.name)
    spec_path = root / "spec.json"
    trace_path = root / "trace.json"
    try:
        if source_from_cloud or remote is not None:
            _prefetch_viewer_market_data(
                spec_payload,
                start=spec_payload.get("init_ts") or spec_payload["start_ts"],
                end=spec_payload["end_ts"],
                env=trace_env,
                temp_root=root,
                remote=remote,
                catalog_root=catalog_root,
                data_prefix=data_prefix,
                catalog_prefix=catalog_prefix,
                channel=channel,
                refresh_manifest=refresh_manifest,
                rclone_bin=rclone_bin,
                rclone_config_path=rclone_config_path,
                runner=fetch_runner,
            )
        spec_path.write_text(
            f"{json.dumps(spec_payload, indent=2)}\n",
            encoding="utf-8",
        )
    except Exception:
        temp_dir.cleanup()
        raise

    command = [
        *_capture_command(binary_path),
        "--trace-json",
        "--book-depth",
        str(book_depth),
        "--spec",
        str(spec_path),
        "--output-path",
        str(trace_path),
    ]
    for viewer_instrument in viewer_instruments:
        command.extend(["--viewer-instrument", viewer_instrument])
    result = subprocess.run(
        command,
        text=True,
        capture_output=True,
        check=False,
        cwd=_repo_root(),
        env=trace_env,
    )
    if result.returncode != 0:
        temp_dir.cleanup()
        raise RuntimeError(
            "signal viewer trace failed\n"
            f"command: {' '.join(command)}\n"
            f"stdout:\n{result.stdout}\n"
            f"stderr:\n{result.stderr}"
        )
    if not trace_path.is_file():
        temp_dir.cleanup()
        raise FileNotFoundError(f"signal viewer trace was not written: {trace_path}")

    server = SignalViewerServer(
        temp_dir=temp_dir,
        trace_path=trace_path,
        host=host,
        port=port,
        title=f"{', '.join(viewer_instruments)} signal viewer",
    )
    server.start(background=not block)
    if open_browser:
        webbrowser.open(server.url)
    print(f"signal viewer: {server.url}")
    if block:
        try:
            server.serve_forever()
        except KeyboardInterrupt:
            pass
        finally:
            server.shutdown()
    return server


def _viewer_instruments(instrument: str | Sequence[str]) -> list[str]:
    if isinstance(instrument, str):
        instruments = [instrument]
    else:
        instruments = [str(item) for item in instrument]
    if not instruments:
        raise ValueError("instrument must include at least one instrument")
    if any(not item for item in instruments):
        raise ValueError("instrument entries must be non-empty")
    return instruments


def _prefetch_viewer_market_data(
    spec: JsonObject,
    *,
    start: int | str,
    end: int | str,
    env: dict[str, str],
    temp_root: Path,
    remote: str | None,
    catalog_root: str | Path | None,
    data_prefix: str | None,
    catalog_prefix: str | None,
    channel: str,
    refresh_manifest: bool,
    rclone_bin: str,
    rclone_config_path: str | Path | None,
    runner: Runner | None,
) -> None:
    market_data_root = env.get("MARKET_DATA_ROOT")
    if not market_data_root:
        raise ValueError(
            "source_from_cloud requires market_data_root or MARKET_DATA_ROOT"
        )
    catalog_root = Path(
        catalog_root
        or env.get("MARKET_DATA_CATALOG_ROOT")
        or Path(market_data_root).parent / "algo-mm-catalog"
    )
    store, fetch_env, _ = object_store_from_env(
        env=env,
        remote=remote,
        data_prefix=data_prefix,
        catalog_prefix=catalog_prefix,
        rclone_config_path=rclone_config_path,
        temp_root=temp_root,
    )
    prefetch_market_data(
        instruments=instruments_from_spec(spec),
        start=start,
        end=end,
        market_data_root=market_data_root,
        catalog_root=catalog_root,
        store=store,
        channel=channel,
        execute=True,
        refresh_manifest=refresh_manifest,
        rclone_bin=rclone_bin,
        runner=runner
        or runner_with_env(fetch_env, error_label="signal viewer cloud fetch"),
        segment_window_start=start,
        segment_window_end=end,
    )


@dataclass
class SignalViewerServer:
    temp_dir: tempfile.TemporaryDirectory[str]
    trace_path: Path
    host: str
    port: int
    title: str
    _httpd: ThreadingHTTPServer | None = None
    _thread: threading.Thread | None = None

    @property
    def url(self) -> str:
        if self._httpd is None:
            return f"http://{self.host}:{self.port}/"
        host, port = self._httpd.server_address[:2]
        return f"http://{host}:{port}/"

    def start(self, *, background: bool = True) -> None:
        if self._httpd is not None:
            if background and self._thread is None:
                self._start_background_thread()
            return
        handler = _viewer_handler(self.trace_path, self.title)
        self._httpd = ThreadingHTTPServer((self.host, self.port), handler)
        self._httpd.daemon_threads = True
        if background:
            self._start_background_thread()

    def serve_forever(self) -> None:
        if self._httpd is None:
            self.start(background=False)
        assert self._httpd is not None
        self._httpd.serve_forever()

    def shutdown(self) -> None:
        if self._httpd is not None:
            if self._thread is not None:
                self._httpd.shutdown()
            self._httpd.server_close()
            self._httpd = None
        if self._thread is not None:
            self._thread.join(timeout=1)
            self._thread = None
        self.temp_dir.cleanup()

    def _start_background_thread(self) -> None:
        assert self._httpd is not None
        self._thread = threading.Thread(
            target=self._httpd.serve_forever,
            name="algo-trading-signal-viewer",
            daemon=True,
        )
        self._thread.start()

def _viewer_timestamp(value: int | str | datetime) -> int | str:
    if isinstance(value, int):
        return value
    if isinstance(value, datetime):
        timestamp = value
        if timestamp.tzinfo is None:
            timestamp = timestamp.replace(tzinfo=timezone.utc)
        return timestamp.astimezone(timezone.utc).isoformat().replace("+00:00", "Z")

    raw = str(value).strip()
    if "T" not in raw and " " in raw:
        head, tail = raw.split(" ", 1)
        raw = f"{head}T{tail}"
    if raw.endswith("Z"):
        raw = f"{raw[:-1]}+00:00"
    parsed = datetime.fromisoformat(raw)
    if parsed.tzinfo is None:
        parsed = parsed.replace(tzinfo=timezone.utc)
    return parsed.astimezone(timezone.utc).isoformat().replace("+00:00", "Z")


def _viewer_handler(trace_path: Path, title: str) -> type[BaseHTTPRequestHandler]:
    page = _viewer_html(title)

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self) -> None:  # noqa: N802
            route = urlparse(self.path).path
            if route in {"", "/"}:
                self._send(200, "text/html; charset=utf-8", page.encode("utf-8"))
                return
            if route == "/trace.json":
                self._send(
                    200,
                    "application/json; charset=utf-8",
                    trace_path.read_bytes(),
                )
                return
            self._send(404, "text/plain; charset=utf-8", b"not found\n")

        def log_message(self, format: str, *args: object) -> None:
            return

        def _send(self, status: int, content_type: str, body: bytes) -> None:
            self.send_response(status)
            self.send_header("Content-Type", content_type)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    return Handler


def _viewer_html(title: str) -> str:
    title_html = html.escape(title)
    title_json = json.dumps(title)
    return f"""<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title_html}</title>
<style>
:root {{
  color-scheme: light;
  --bg: #f7f8fb;
  --panel: #ffffff;
  --line: #d9dee8;
  --text: #1f2937;
  --muted: #697386;
  --bid: #0f766e;
  --ask: #b42318;
  --accent: #315c96;
  --accent-soft: #e8f0fb;
  --book-header-height: 30px;
  --book-level-height: 28px;
  --book-visible-levels: 30;
  --book-viewport-height: calc(var(--book-header-height) + (var(--book-level-height) * var(--book-visible-levels)));
}}
* {{ box-sizing: border-box; }}
body {{
  margin: 0;
  background: var(--bg);
  color: var(--text);
  font: 13px/1.4 ui-sans-serif, system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
}}
header {{
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 10px 14px;
  border-bottom: 1px solid var(--line);
  background: var(--panel);
  position: sticky;
  top: 0;
  z-index: 2;
}}
h1 {{
  margin: 0;
  font-size: 15px;
  font-weight: 650;
}}
button {{
  width: 34px;
  height: 30px;
  border: 1px solid var(--line);
  background: #fff;
  color: var(--text);
  border-radius: 6px;
  font-size: 16px;
  cursor: pointer;
}}
button:hover {{ border-color: var(--accent); background: var(--accent-soft); }}
button:disabled {{ opacity: 0.35; cursor: default; }}
.toolbar {{
  display: grid;
  grid-template-columns: auto auto auto;
  align-items: center;
  gap: 8px;
}}
.nav-stack {{
  display: grid;
  gap: 4px;
}}
.status {{ color: var(--muted); white-space: nowrap; }}
.frame-meta {{
  display: flex;
  align-items: center;
  gap: 8px;
  margin-top: 2px;
}}
main {{
  display: grid;
  grid-template-columns: minmax(760px, 1.6fr) minmax(360px, 0.8fr);
  gap: 12px;
  padding: 12px;
  align-items: start;
}}
section {{
  background: var(--panel);
  border: 1px solid var(--line);
  border-radius: 8px;
  min-width: 0;
}}
.order-books {{
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(360px, 1fr));
  gap: 12px;
  grid-row: 1 / span 2;
}}
.order-book-panel {{
  overflow: hidden;
  transition: background 120ms ease, border-color 120ms ease, box-shadow 120ms ease;
}}
.order-book-panel.updating {{
  background: #fffdf0;
  border-color: #d6b84f;
  box-shadow: 0 0 0 2px rgba(214, 184, 79, 0.24) inset;
}}
.order-book-panel.updating th {{ background: #fffdf0; }}
.book-instrument {{ overflow-wrap: anywhere; }}
.section-title {{
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 9px 10px;
  border-bottom: 1px solid var(--line);
  font-weight: 650;
}}
.content {{ padding: 10px; }}
.label {{ color: var(--muted); font-size: 11px; }}
.value {{ font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; overflow-wrap: anywhere; }}
.progress {{
  display: grid;
  gap: 1px;
  min-width: 116px;
  text-align: center;
}}
.book-controls {{
  display: flex;
  align-items: center;
  gap: 8px;
  color: var(--muted);
  font-size: 12px;
  font-weight: 500;
}}
.global-book-controls {{ margin-top: 4px; }}
.toggle {{
  display: inline-flex;
  align-items: center;
  gap: 5px;
  white-space: nowrap;
}}
.toggle input {{
  margin: 0;
}}
.book-scroll {{
  height: var(--book-viewport-height);
  max-height: var(--book-viewport-height);
  overflow-y: auto;
  position: relative;
}}
.book-marker-layer {{
  position: absolute;
  left: 10px;
  right: 10px;
  top: 0;
  pointer-events: none;
  z-index: 2;
}}
.signal-marker {{
  position: absolute;
  left: 0;
  right: 0;
  border-top: 2px solid var(--signal-color);
}}
table {{
  width: 100%;
  border-collapse: collapse;
  table-layout: fixed;
}}
th, td {{
  border-bottom: 1px solid #edf0f5;
  height: var(--book-level-height);
  line-height: 16px;
  padding: 4px 6px;
  text-align: right;
  font-variant-numeric: tabular-nums;
}}
td {{ font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; }}
thead tr {{ height: var(--book-header-height); }}
tbody tr {{ height: var(--book-level-height); }}
th {{
  color: var(--muted);
  font-weight: 600;
  position: sticky;
  top: 0;
  z-index: 1;
  background: var(--panel);
}}
.bid {{ color: var(--bid); }}
.ask {{ color: var(--ask); }}
.book-bid-start td {{ border-top: 1px solid var(--line); }}
.update-grid {{
  display: grid;
  grid-template-columns: minmax(130px, 0.34fr) minmax(0, 1fr);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
}}
.update-key,
.update-value {{
  border-bottom: 1px solid #edf0f5;
  padding: 5px 6px;
  text-align: left;
  overflow-wrap: anywhere;
}}
.update-key {{ color: var(--muted); }}
.signals {{
  display: grid;
  gap: 8px;
}}
.signal-row {{
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  gap: 10px;
  border: 1px solid var(--line);
  border-left: 4px solid var(--signal-color);
  border-radius: 6px;
  padding: 8px;
}}
.signal-row.changed {{
  border-color: var(--accent);
  border-left-color: var(--signal-color);
  background: var(--accent-soft);
}}
.detail-column {{
  display: grid;
  gap: 12px;
  align-self: start;
}}
.signals-panel .content {{
  min-height: 76px;
}}
.pill {{
  border: 1px solid var(--line);
  border-radius: 999px;
  padding: 2px 7px;
  color: var(--muted);
  font-size: 11px;
}}
.keyboard-hint {{
  color: var(--muted);
  font-size: 12px;
  padding: 0 24px 18px;
  text-align: center;
}}
pre {{
  margin: 0;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  font: 12px/1.4 ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
}}
@media (max-width: 1180px) {{
  header {{ align-items: flex-start; flex-direction: column; }}
  main {{ grid-template-columns: 1fr; }}
  .order-books {{ grid-row: auto; }}
  .progress {{ text-align: left; }}
  .update-grid {{ grid-template-columns: minmax(100px, 0.42fr) minmax(0, 1fr); }}
}}
</style>
</head>
<body>
<header>
  <div>
    <h1 id="title"></h1>
    <div class="status" id="range"></div>
    <div class="status frame-meta"><span id="frame-title"></span><span class="pill" id="frame-kind"></span></div>
    <div class="book-controls global-book-controls">
      <label class="toggle"><input id="hide-empty-levels" type="checkbox">Hide empty levels</label>
    </div>
  </div>
  <div class="toolbar">
    <div class="nav-stack">
      <button id="prev-eop" title="Previous end-of-packet">&laquo;</button>
      <button id="prev-update" title="Previous market update">&lsaquo;</button>
    </div>
    <span class="status progress" id="position"></span>
    <div class="nav-stack">
      <button id="next-eop" title="Next end-of-packet">&raquo;</button>
      <button id="next-update" title="Next market update">&rsaquo;</button>
    </div>
  </div>
</header>
<main>
  <div class="order-books" id="order-books"></div>
  <div class="detail-column">
    <section class="signals-panel">
      <div class="section-title">Signals</div>
      <div class="content"><div class="signals" id="signals"></div></div>
    </section>
    <section class="update-panel">
      <div class="section-title">Update</div>
      <div class="content"><div class="update-grid" id="update"></div></div>
    </section>
  </div>
</main>
<footer class="keyboard-hint">Use down arrow to advance to the next packet, right arrow to advance to the next update.</footer>
<script>
const pageTitle = {title_json};
let trace = null;
let index = 0;
let packetOrdinalByIndex = new Map();
let hideEmptyLevels = false;
const PRICE_SCALE = 100000000;
const DENSE_LEVEL_LIMIT = 50;
const signalPalette = ["#315c96", "#b42318", "#0f766e", "#7c3aed", "#b45309", "#0e7490", "#be185d", "#4d7c0f"];

const bookFmt = new Intl.NumberFormat(undefined, {{
  minimumFractionDigits: 8,
  maximumFractionDigits: 8,
  useGrouping: false,
}});
const $ = (id) => document.getElementById(id);

function findFrame(start, dir, predicate) {{
  for (let i = start + dir; i >= 0 && i < trace.frames.length; i += dir) {{
    if (predicate(trace.frames[i])) return i;
  }}
  return start;
}}

function move(delta) {{
  index = Math.max(0, Math.min(trace.frames.length - 1, index + delta));
  render();
}}

function moveEop(dir) {{
  index = findFrame(index, dir, frame => frame.kind === "end_of_packet");
  render();
}}

function buildPacketOrdinals() {{
  packetOrdinalByIndex = new Map();
  for (const frame of trace.frames) {{
    if (!packetOrdinalByIndex.has(frame.packet_index)) {{
      packetOrdinalByIndex.set(frame.packet_index, packetOrdinalByIndex.size);
    }}
  }}
}}

function packetPosition(frame) {{
  return packetOrdinalByIndex.get(frame.packet_index) ?? frame.packet_index;
}}

function lastPacketPosition() {{
  return Math.max(0, packetOrdinalByIndex.size - 1);
}}

function signalColor(index) {{
  return signalPalette[index % signalPalette.length];
}}

function updatePosition(frame) {{
  if (frame.kind === "market_update" && frame.packet_update_index !== null && frame.packet_update_index !== undefined) {{
    return frame.packet_update_index;
  }}
  return frame.packet_update_count || 0;
}}

function frameIndexFromUrl() {{
  const params = new URLSearchParams(window.location.search);
  if (!params.has("packet") || !params.has("update")) return 0;
  const packet = Number(params.get("packet"));
  const update = Number(params.get("update"));
  if (!Number.isInteger(packet) || !Number.isInteger(update)) return 0;
  const found = trace.frames.findIndex(frame => (
    packetPosition(frame) === packet && updatePosition(frame) === update
  ));
  return found >= 0 ? found : 0;
}}

function updateUrl(frame) {{
  const url = new URL(window.location.href);
  url.searchParams.set("packet", String(packetPosition(frame)));
  url.searchParams.set("update", String(updatePosition(frame)));
  window.history.replaceState(null, "", url);
}}

function frameTimestamp(frame) {{
  if (frame.timestamp_ns === null || frame.timestamp_ns === undefined) return frame.timestamp;
  return `${{frame.timestamp_ns}} [${{frame.timestamp}}]`;
}}

function priceInt(price) {{
  return Number.isFinite(price) ? Math.round(price * PRICE_SCALE) : null;
}}

function priceFromInt(price) {{
  return price / PRICE_SCALE;
}}

function cell(value, cls = "") {{
  const shown = value === undefined || value === null ? "" : bookFmt.format(value);
  return `<td class="${{cls}}">${{shown}}</td>`;
}}

function priceCellClass(bidQuantity, askQuantity, impliedSide = "") {{
  if (bidQuantity !== null && bidQuantity !== undefined && askQuantity !== null && askQuantity !== undefined) return "";
  if (askQuantity !== null && askQuantity !== undefined) return "ask";
  if (bidQuantity !== null && bidQuantity !== undefined) return "bid";
  return impliedSide;
}}

function bookRow(bidQuantity, price, askQuantity, rowClass = "", priceKey = null, impliedSide = "") {{
  const attrs = priceKey === null ? "" : ` data-price-int="${{priceKey}}"`;
  const priceClass = priceCellClass(bidQuantity, askQuantity, impliedSide);
  return `<tr class="${{rowClass}}"${{attrs}}>${{cell(bidQuantity, "bid")}}${{cell(price, priceClass)}}${{cell(askQuantity, "ask")}}</tr>`;
}}

function sideMap(levels) {{
  const levelsByPrice = new Map();
  for (const level of levels) {{
    const key = priceInt(level.price);
    if (key !== null) levelsByPrice.set(key, level);
  }}
  return levelsByPrice;
}}

function minMapKey(map) {{
  return map.size ? Math.min(...map.keys()) : null;
}}

function maxMapKey(map) {{
  return map.size ? Math.max(...map.keys()) : null;
}}

function gcd(left, right) {{
  let a = Math.abs(left);
  let b = Math.abs(right);
  while (b) {{
    const next = a % b;
    a = b;
    b = next;
  }}
  return a;
}}

function inferredBookStep(book) {{
  const prices = [...book.bids, ...book.asks]
    .map(level => priceInt(level.price))
    .filter(value => value !== null)
    .sort((a, b) => a - b);
  let step = null;
  for (let i = 1; i < prices.length; i++) {{
    const diff = prices[i] - prices[i - 1];
    if (diff > 0) step = step === null ? diff : gcd(step, diff);
  }}
  return step || PRICE_SCALE;
}}

function denseBookWindow(prices, step, bestBid, bestAsk) {{
  const highest = Math.max(...prices);
  const lowest = Math.min(...prices);
  const maxRows = Math.floor((highest - lowest) / step) + 1;
  const rowCount = Math.min(DENSE_LEVEL_LIMIT, maxRows);
  const midpoint = bestBid !== null && bestAsk !== null
    ? Math.round((bestBid + bestAsk) / 2)
    : Math.round((highest + lowest) / 2);
  const centerOffset = Math.round((highest - midpoint) / step);
  const maxStartOffset = Math.max(0, maxRows - rowCount);
  const startOffset = Math.min(
    Math.max(0, centerOffset - Math.floor((rowCount - 1) / 2)),
    maxStartOffset,
  );
  return {{
    top: highest - startOffset * step,
    rowCount,
  }};
}}

function renderCompactBook(book) {{
  const rows = [];
  const depth = Math.max(book.bids.length, book.asks.length, trace.book_depth || 0);
  const asks = book.asks.slice(0, depth).reverse();
  const bids = book.bids.slice(0, depth);
  for (const ask of asks) {{
    rows.push(bookRow(null, ask.price, ask.quantity, "", priceInt(ask.price)));
  }}
  for (let i = 0; i < bids.length; i++) {{
    const rowClass = i === 0 && asks.length ? "book-bid-start" : "";
    rows.push(bookRow(bids[i].quantity, bids[i].price, null, rowClass, priceInt(bids[i].price)));
  }}
  return rows;
}}

function renderDenseBook(book) {{
  const bidLevels = sideMap(book.bids);
  const askLevels = sideMap(book.asks);
  const prices = [...bidLevels.keys(), ...askLevels.keys()];
  if (!prices.length) return [];

  const step = inferredBookStep(book);
  const bestBid = book.best_bid ? priceInt(book.best_bid.price) : maxMapKey(bidLevels);
  const bestAsk = book.best_ask ? priceInt(book.best_ask.price) : minMapKey(askLevels);
  const {{ top, rowCount }} = denseBookWindow(prices, step, bestBid, bestAsk);
  const rows = [];
  let addedBidStart = false;
  for (let i = 0; i < rowCount; i++) {{
    const price = top - i * step;
    const bid = bidLevels.get(price);
    const ask = askLevels.get(price);
    const side = ask
      ? "ask"
      : bid
        ? "bid"
        : bestAsk !== null && price >= bestAsk
          ? "ask"
          : bestBid !== null && price <= bestBid
            ? "bid"
            : "";
    const rowClass = !addedBidStart && bestBid !== null && bestAsk !== null && price <= bestBid ? "book-bid-start" : "";
    if (rowClass) addedBidStart = true;
    rows.push(bookRow(bid?.quantity ?? null, priceFromInt(price), ask?.quantity ?? null, rowClass, price, side));
  }}
  return rows;
}}

function frameBooks(frame) {{
  if (Array.isArray(frame.books) && frame.books.length) return frame.books;
  return frame.book ? [frame.book] : [];
}}

function viewerInstruments() {{
  if (Array.isArray(trace.viewer_instruments) && trace.viewer_instruments.length) {{
    return trace.viewer_instruments;
  }}
  return trace.viewer_instrument ? [trace.viewer_instrument] : [];
}}

function frameUpdatedInstruments(frame) {{
  const update = frame.update || {{}};
  const instruments = new Set();
  if (update.instrument) instruments.add(update.instrument);
  if (Array.isArray(update.packet_instruments)) {{
    for (const instrument of update.packet_instruments) {{
      if (instrument) instruments.add(instrument);
    }}
  }}
  return instruments;
}}

function orderBookPanelHtml(book, bookIndex, isUpdating) {{
  const cls = isUpdating ? "order-book-panel updating" : "order-book-panel";
  const instrument = book.instrument || "";
  return `<section class="${{cls}}" data-book-index="${{bookIndex}}" data-instrument="${{escapeHtml(instrument)}}">
    <div class="section-title">
      <span>Order Book</span>
      <span class="pill book-instrument">${{escapeHtml(instrument)}}</span>
    </div>
    <div class="content book-scroll">
      <table>
        <thead><tr><th class="bid">Bid Qty</th><th>Price</th><th class="ask">Ask Qty</th></tr></thead>
        <tbody class="book"></tbody>
      </table>
      <div class="book-marker-layer"></div>
    </div>
  </section>`;
}}

function centerBookAtMidpoint(book, panel) {{
  if (hideEmptyLevels || !book.best_bid || !book.best_ask) return;
  const midpoint = Math.round((priceInt(book.best_bid.price) + priceInt(book.best_ask.price)) / 2);
  const scroll = panel.querySelector(".book-scroll");
  if (!scroll) return;
  const rows = Array.from(scroll.querySelectorAll("tbody tr[data-price-int]"));
  let target = null;
  let bestDistance = Infinity;
  for (const row of rows) {{
    const distance = Math.abs(Number(row.dataset.priceInt) - midpoint);
    if (distance < bestDistance) {{
      target = row;
      bestDistance = distance;
    }}
  }}
  if (!target) return;
  requestAnimationFrame(() => {{
    scroll.scrollTop = target.offsetTop - scroll.clientHeight / 2 + target.offsetHeight / 2;
  }});
}}

function scrollBookToTop() {{
  const scrolls = Array.from(document.querySelectorAll(".book-scroll"));
  for (const scroll of scrolls) {{
    scroll.scrollTop = 0;
  }}
  requestAnimationFrame(() => {{
    for (const scroll of scrolls) {{
      scroll.scrollTop = 0;
    }}
  }});
}}

function signalPriceValue(snapshot) {{
  if (!snapshot || !snapshot.is_valid) return null;
  if (typeof snapshot.value === "number" && Number.isFinite(snapshot.value)) return snapshot.value;
  const value = Number(snapshot.value);
  return Number.isFinite(value) ? value : null;
}}

function signalMarkerTop(price, panel) {{
  const scroll = panel.querySelector(".book-scroll");
  if (!scroll) return null;
  const rows = Array.from(scroll.querySelectorAll("tbody tr[data-price-int]"));
  if (!rows.length) return null;
  const signalPrice = priceInt(price);
  if (signalPrice === null) return null;
  const topPrice = Number(rows[0].dataset.priceInt);
  const bottomPrice = Number(rows[rows.length - 1].dataset.priceInt);
  if (signalPrice > topPrice || signalPrice < bottomPrice) return null;

  const scrollRect = scroll.getBoundingClientRect();
  const firstRect = rows[0].getBoundingClientRect();
  const firstCenter = firstRect.top - scrollRect.top + scroll.scrollTop + firstRect.height / 2;
  if (rows.length === 1) return firstCenter;

  const secondRect = rows[1].getBoundingClientRect();
  const secondCenter = secondRect.top - scrollRect.top + scroll.scrollTop + secondRect.height / 2;
  const step = topPrice - Number(rows[1].dataset.priceInt);
  if (step <= 0) return firstCenter;
  return firstCenter + ((topPrice - signalPrice) / step) * (secondCenter - firstCenter);
}}

function renderSignalMarkers(frame, panel) {{
  const layer = panel.querySelector(".book-marker-layer");
  const scroll = panel.querySelector(".book-scroll");
  if (!layer || !scroll) return;
  layer.innerHTML = "";
  if (hideEmptyLevels) return;

  layer.style.height = `${{scroll.scrollHeight}}px`;
  const markers = [];
  trace.signals.forEach((signal, signalIndex) => {{
    const price = signalPriceValue(frame.signals[signal.id]);
    const top = price === null ? null : signalMarkerTop(price, panel);
    if (top === null) return;
    const color = signalColor(signalIndex);
    markers.push(
      `<div class="signal-marker" style="--signal-color:${{color}}; top:${{top}}px"></div>`
    );
  }});
  layer.innerHTML = markers.join("");
}}

function renderBook(book, frame, panel) {{
  const rows = hideEmptyLevels ? renderCompactBook(book) : renderDenseBook(book);
  const tbody = panel.querySelector(".book");
  if (!tbody) return;
  tbody.innerHTML = rows.join("");
  centerBookAtMidpoint(book, panel);
  renderSignalMarkers(frame, panel);
}}

function renderOrderBooks(frame) {{
  const books = frameBooks(frame);
  const updated = frameUpdatedInstruments(frame);
  if (!books.length) {{
    $("order-books").innerHTML = `<section class="order-book-panel"><div class="section-title">Order Book</div><div class="content">No order books</div></section>`;
    return;
  }}
  $("order-books").innerHTML = books.map((book, bookIndex) => (
    orderBookPanelHtml(book, bookIndex, updated.has(book.instrument))
  )).join("");
  for (const panel of $("order-books").querySelectorAll(".order-book-panel")) {{
    const book = books[Number(panel.dataset.bookIndex)];
    if (book) renderBook(book, frame, panel);
  }}
}}

function updatePayload(frame) {{
  if (frame.update) return frame.update;
  return {{ kind: frame.kind, notifications: frame.notifications || [] }};
}}

function formatUpdateValue(value) {{
  if (value === null || value === undefined) return "";
  if (typeof value === "object") return JSON.stringify(value);
  return String(value);
}}

function renderUpdate(frame) {{
  const rows = Object.entries(updatePayload(frame)).filter(([, value]) => value !== null && value !== undefined);
  $("update").innerHTML = rows.map(([key, value]) => (
    `<div class="update-key">${{escapeHtml(key)}}</div><div class="update-value">${{escapeHtml(formatUpdateValue(value))}}</div>`
  )).join("");
}}

function renderSignals(frame) {{
  const changed = new Set((frame.notifications || []).map(n => n.id));
  $("signals").innerHTML = trace.signals.map((signal, signalIndex) => {{
    const snapshot = frame.signals[signal.id] || {{ is_valid: false, formatted: "" }};
    const value = snapshot.is_valid ? snapshot.formatted : "invalid";
    const cls = changed.has(signal.id) ? "signal-row changed" : "signal-row";
    return `<div class="${{cls}}" style="--signal-color:${{signalColor(signalIndex)}}"><div><div class="label">${{escapeHtml(signal.id)}}</div><div>${{escapeHtml(signal.label)}}</div></div><div class="value">${{escapeHtml(value)}}</div></div>`;
  }}).join("");
}}

function render() {{
  const frame = trace.frames[index];
  const packetOrdinal = packetPosition(frame);
  $("title").textContent = pageTitle;
  $("range").textContent = `${{viewerInstruments().join(", ")}} | ${{trace.start}} -> ${{trace.end}}`;
  $("position").innerHTML = `<span>packet ${{packetOrdinal}} of ${{lastPacketPosition()}}</span><span>update ${{updatePosition(frame)}} of ${{frame.packet_update_count}}</span>`;
  $("frame-title").textContent = frameTimestamp(frame);
  $("frame-kind").textContent = frame.kind.replaceAll("_", " ");
  updateUrl(frame);
  renderOrderBooks(frame);
  renderSignals(frame);
  renderUpdate(frame);
  $("prev-update").disabled = index === 0;
  $("next-update").disabled = index >= trace.frames.length - 1;
  $("prev-eop").disabled = !trace.frames.slice(0, index).some(frame => frame.kind === "end_of_packet");
  $("next-eop").disabled = !trace.frames.slice(index + 1).some(frame => frame.kind === "end_of_packet");
}}

function escapeHtml(value) {{
  return value.replace(/[&<>"']/g, char => ({{"&":"&amp;","<":"&lt;",">":"&gt;",'"':"&quot;","'":"&#39;"}}[char]));
}}

async function boot() {{
  trace = await fetch("/trace.json").then(response => response.json());
  if (!trace.frames.length) throw new Error("trace has no frames");
  buildPacketOrdinals();
  index = frameIndexFromUrl();
  $("prev-update").onclick = () => move(-1);
  $("next-update").onclick = () => move(1);
  $("prev-eop").onclick = () => moveEop(-1);
  $("next-eop").onclick = () => moveEop(1);
  $("hide-empty-levels").onchange = event => {{
    hideEmptyLevels = event.target.checked;
    render();
    if (hideEmptyLevels) {{
      scrollBookToTop();
    }}
  }};
  window.addEventListener("keydown", event => {{
    if (event.key === "ArrowLeft") move(-1);
    if (event.key === "ArrowRight") move(1);
    if (event.key === "ArrowUp") moveEop(-1);
    if (event.key === "ArrowDown") moveEop(1);
  }});
  render();
}}

boot().catch(error => {{
  document.body.innerHTML = `<pre>${{escapeHtml(error.stack || String(error))}}</pre>`;
}});
</script>
</body>
</html>
"""
