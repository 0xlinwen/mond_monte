from __future__ import annotations

from collections.abc import Mapping, Sequence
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
    capture_signals = _viewer_capture_signals(signals)

    spec = DataCaptureSpec(
        signals=list(signals),
        samplers=[],
        capture_signals=capture_signals,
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
    try:
        _annotate_viewer_trace(trace_path, signals)
    except Exception:
        temp_dir.cleanup()
        raise

    server = SignalViewerServer(
        temp_dir=temp_dir,
        trace_path=trace_path,
        host=host,
        port=port,
        title=_viewer_title(viewer_instruments, signals),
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


def _viewer_capture_signals(signals: Sequence[Signal]) -> list[Signal]:
    capture_signals: dict[str, Signal] = {}
    for signal in signals:
        for closure_signal in signal.closure():
            capture_signals.setdefault(closure_signal.id, closure_signal)
    return list(capture_signals.values())


def _viewer_title(viewer_instruments: Sequence[str], signals: Sequence[Signal]) -> str:
    instruments = ", ".join(viewer_instruments)
    signal_labels = ", ".join(signal.readable_str() for signal in signals)
    return f"Signal viewer: {instruments} {signal_labels}"


def _annotate_viewer_trace(trace_path: Path, signals: Sequence[Signal]) -> None:
    trace = json.loads(trace_path.read_text(encoding="utf-8"))
    trace["top_level_signals"] = [
        {"id": signal.id, "label": signal.readable_str()} for signal in signals
    ]
    trace["signal_tree"] = [_signal_tree(signal) for signal in signals]
    trace_path.write_text(f"{json.dumps(trace, indent=2)}\n", encoding="utf-8")


def _signal_tree(signal: Signal) -> JsonObject:
    return {
        "id": signal.id,
        "label": signal.readable_str(),
        "children": [
            _signal_tree_child(role, dependency)
            for role, dependency in _signal_dependency_roles(signal)
        ],
    }


def _signal_tree_child(role: str, signal: Signal) -> JsonObject:
    node = _signal_tree(signal)
    node["role"] = role
    return node


def _signal_dependency_roles(signal: Signal) -> list[tuple[str, Signal]]:
    roles: list[tuple[str, Signal]] = []
    for key, value in signal.params.items():
        roles.extend(_signal_roles_in_value(str(key), value))
    return roles


def _signal_roles_in_value(role: str, value: Any) -> list[tuple[str, Signal]]:
    if isinstance(value, Signal):
        return [(role, value)]
    if isinstance(value, Mapping):
        roles: list[tuple[str, Signal]] = []
        for key, item in value.items():
            roles.extend(_signal_roles_in_value(f"{role}.{key}", item))
        return roles
    if isinstance(value, Sequence) and not isinstance(value, str | bytes | bytearray):
        roles = []
        for index, item in enumerate(value):
            item_role = f"s{index}" if role == "signals" else f"{role}[{index}]"
            roles.extend(_signal_roles_in_value(item_role, item))
        return roles
    return []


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
  --button-bg: #ffffff;
  --chart-bg: #ffffff;
  --changed-bg: #e8f0fb;
  --grid: #c7d0df;
  --nav-bg: #f4f7fb;
  --nav-line: #d7deea;
  --nav-shadow: rgba(17, 24, 39, 0.08);
  --row-bg: #ffffff;
  --soft-line: #edf0f5;
  --signal-key-bg: #f8fafc;
  --signal-key-line: #dbe2ee;
  --updating-bg: #fffdf0;
  --updating-line: #d6b84f;
  --updating-shadow: rgba(214, 184, 79, 0.24);
  --book-header-height: 28px;
  --book-level-height: 24px;
  --book-visible-levels: 30;
  --book-viewport-height: calc(var(--book-header-height) + (var(--book-level-height) * var(--book-visible-levels)));
}}
:root[data-theme="dark"] {{
  color-scheme: dark;
  --bg: #0f172a;
  --panel: #111827;
  --line: #334155;
  --text: #e5e7eb;
  --muted: #94a3b8;
  --bid: #5eead4;
  --ask: #fca5a5;
  --accent: #93c5fd;
  --accent-soft: #1e3a5f;
  --button-bg: #172033;
  --chart-bg: #0f172a;
  --changed-bg: #1e3a5f;
  --grid: #64748b;
  --nav-bg: #172033;
  --nav-line: #334155;
  --nav-shadow: rgba(0, 0, 0, 0.28);
  --row-bg: #111827;
  --soft-line: #243247;
  --signal-key-bg: #0f172a;
  --signal-key-line: #334155;
  --updating-bg: #3b3112;
  --updating-line: #a88722;
  --updating-shadow: rgba(168, 135, 34, 0.24);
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
  background: var(--button-bg);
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
  gap: 10px;
}}
.packet-navigator {{
  background: var(--nav-bg);
  border: 1px solid var(--nav-line);
  border-radius: 8px;
  box-shadow: 0 1px 2px var(--nav-shadow);
  padding: 8px 10px;
}}
.packet-navigator button {{
  border-color: var(--grid);
  font-size: 20px;
  font-weight: 750;
  height: 38px;
  width: 46px;
}}
.packet-navigator .update-step {{
  font-size: 18px;
  height: 30px;
  width: 38px;
}}
.nav-stack {{
  display: grid;
  gap: 4px;
}}
.status {{ color: var(--muted); white-space: nowrap; }}
.header-actions {{
  align-items: center;
  display: flex;
  gap: 10px;
  justify-content: flex-end;
}}
.theme-toggle {{
  align-items: center;
  background: var(--nav-bg);
  border: 1px solid var(--nav-line);
  border-radius: 6px;
  color: var(--muted);
  display: inline-flex;
  cursor: pointer;
  height: 30px;
  justify-content: center;
  padding: 0;
  position: relative;
  width: 34px;
}}
.theme-toggle:hover {{ border-color: var(--accent); background: var(--accent-soft); }}
.theme-toggle input {{
  cursor: pointer;
  inset: 0;
  margin: 0;
  opacity: 0;
  position: absolute;
}}
.moon-icon {{
  background: var(--muted);
  border-radius: 999px;
  display: inline-block;
  height: 14px;
  position: relative;
  width: 14px;
}}
.moon-icon::after {{
  background: var(--nav-bg);
  border-radius: 999px;
  content: "";
  height: 13px;
  left: 5px;
  position: absolute;
  top: -1px;
  width: 13px;
}}
.theme-toggle input:checked + .moon-icon {{ background: var(--accent); }}
.theme-toggle input:focus-visible + .moon-icon {{ outline: 2px solid var(--accent); outline-offset: 3px; }}
.frame-meta {{
  display: flex;
  align-items: center;
  gap: 8px;
  margin-top: 2px;
}}
main {{
  display: grid;
  grid-template-columns: max-content minmax(360px, 1fr);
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
  grid-auto-flow: column;
  grid-auto-columns: max-content;
  gap: 12px;
  grid-row: 1 / span 2;
  align-items: flex-start;
  overflow-x: auto;
  max-width: calc(100vw - 24px);
  padding-bottom: 2px;
}}
.order-books.aligned-books .book-scroll.shared-scroll-follower {{
  overflow: hidden;
  scrollbar-width: none;
}}
.order-books.aligned-books .book-scroll.shared-scroll-follower::-webkit-scrollbar {{
  display: none;
}}
.order-book-panel {{
  width: calc(var(--book-panel-width, 40ch) + 46px);
  overflow: hidden;
  transition: background 120ms ease, border-color 120ms ease, box-shadow 120ms ease;
}}
.order-book-panel.updating {{
  background: var(--updating-bg);
  border-color: var(--updating-line);
  box-shadow: 0 0 0 2px var(--updating-shadow) inset;
}}
.order-book-panel.updating th {{ background: var(--updating-bg); }}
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
.collapse-toggle {{
  border-radius: 4px;
  pointer-events: none;
  font-size: 13px;
  height: 22px;
  line-height: 1;
  width: 24px;
}}
.collapsible-panel > .section-title {{
  cursor: pointer;
}}
.collapsible-panel.collapsed .content {{
  display: none;
}}
.collapsible-panel.collapsed .section-title {{
  border-bottom: 0;
}}
.content {{ padding: 10px; }}
.label {{ color: var(--muted); font-size: 11px; }}
.value {{ font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; overflow-wrap: anywhere; }}
.progress {{
  display: grid;
  gap: 1px;
  color: var(--text);
  font-weight: 650;
  min-width: 148px;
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
  overflow: auto;
  padding: 0 10px 10px;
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
  width: max-content;
  min-width: 100%;
  border-collapse: separate;
  border-spacing: 0;
  table-layout: auto;
}}
.book-col-qty {{ width: var(--book-qty-width, 12ch); }}
.book-col-price {{ width: var(--book-price-width, 10ch); }}
th, td {{
  border-bottom: 1px solid var(--soft-line);
  height: var(--book-level-height);
  line-height: 16px;
  padding: 3px 4px;
  text-align: right;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}}
td {{ font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; }}
thead tr {{ height: var(--book-header-height); }}
tbody tr {{ height: var(--book-level-height); }}
th {{
  color: var(--muted);
  font-weight: 600;
  height: var(--book-header-height);
  position: sticky;
  top: 0;
  z-index: 4;
  background: var(--panel);
  box-shadow: 0 1px 0 var(--soft-line);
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
  border-bottom: 1px solid var(--soft-line);
  padding: 5px 6px;
  text-align: left;
  overflow-wrap: anywhere;
}}
.update-key {{ color: var(--muted); }}
.signals {{
  display: grid;
  gap: 8px;
}}
.timeline-panel .content {{
  padding: 6px 0;
}}
.timeline-legend {{
  align-items: center;
  color: var(--muted);
  display: flex;
  flex-wrap: wrap;
  gap: 12px;
  font-size: 12px;
  margin-bottom: 6px;
  padding: 0 6px;
}}
.timeline-legend-item {{
  align-items: center;
  display: inline-flex;
  gap: 5px;
}}
.timeline-swatch {{
  border-radius: 999px;
  display: inline-block;
  height: 3px;
  width: 18px;
}}
.timeline-svg {{
  background: var(--chart-bg);
  border: 1px solid var(--soft-line);
  border-radius: 6px;
  cursor: zoom-in;
  display: block;
  height: 190px;
  touch-action: none;
  width: 100%;
}}
.timeline-empty {{
  color: var(--muted);
  padding: 10px 0;
}}
.signal-tree {{
  display: grid;
  gap: 5px;
}}
.signal-node {{
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  align-items: center;
  gap: 8px;
  border: 1px solid var(--line);
  border-radius: 6px;
  padding: 5px 8px 5px calc(8px + var(--signal-depth, 0) * 16px);
  background: var(--row-bg);
}}
.signal-node.top-level {{
  border-left: 4px solid var(--signal-color);
}}
.signal-node.child {{
  border-left: 2px solid var(--signal-key-line);
}}
.signal-node.changed {{
  border-color: var(--accent);
  background: var(--changed-bg);
}}
.signal-label {{
  flex: 1 1 auto;
  font-weight: 650;
  line-height: 1.25;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}}
.signal-line {{
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}}
.signal-role {{
  border: 1px solid var(--signal-key-line);
  border-radius: 4px;
  color: var(--muted);
  flex: 0 0 auto;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 11px;
  font-weight: 600;
  padding: 0 4px;
}}
.signal-id {{
  background: var(--signal-key-bg);
  border: 1px solid var(--signal-key-line);
  border-radius: 4px;
  color: var(--muted);
  flex: 0 1 auto;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 11px;
  line-height: 1.2;
  margin-left: auto;
  max-width: 42%;
  overflow: hidden;
  padding: 1px 4px;
  text-align: right;
  text-overflow: ellipsis;
  white-space: nowrap;
}}
.signal-note {{
  align-items: center;
  color: var(--muted);
  display: flex;
  font-size: 12px;
  gap: 7px;
  margin-top: 9px;
}}
.changed-swatch {{
  background: var(--changed-bg);
  border: 1px solid var(--accent);
  border-radius: 3px;
  display: inline-block;
  height: 12px;
  width: 18px;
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
  .header-actions {{ justify-content: flex-end; width: 100%; }}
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
  <div class="header-actions">
    <div class="packet-navigator" aria-label="Packet navigation">
      <div class="toolbar">
        <div class="nav-stack">
          <button class="packet-jump" id="prev-eop" title="Previous packet">&laquo;</button>
          <button class="update-step" id="prev-update" title="Previous update in packet">&lsaquo;</button>
        </div>
        <span class="status progress" id="position"></span>
        <div class="nav-stack">
          <button class="packet-jump" id="next-eop" title="Next packet">&raquo;</button>
          <button class="update-step" id="next-update" title="Next update in packet">&rsaquo;</button>
        </div>
      </div>
    </div>
    <label class="theme-toggle" title="Toggle dark mode"><input id="dark-mode-toggle" type="checkbox" aria-label="Toggle dark mode"><span class="moon-icon" aria-hidden="true"></span></label>
  </div>
</header>
<main>
  <div class="order-books" id="order-books"></div>
  <div class="detail-column">
    <section class="timeline-panel collapsible-panel" data-panel="timeline">
      <div class="section-title" onclick="togglePanel('timeline')"><span>Timeline</span><button class="collapse-toggle" type="button" aria-expanded="true" title="Collapse Timeline">-</button></div>
      <div class="content"><div id="timeline"></div></div>
    </section>
    <section class="signals-panel collapsible-panel" data-panel="signals">
      <div class="section-title" onclick="togglePanel('signals')"><span>Signals</span><button class="collapse-toggle" type="button" aria-expanded="true" title="Collapse Signals">-</button></div>
      <div class="content">
        <div class="signals" id="signals"></div>
        <div class="signal-note"><span class="changed-swatch"></span>Blue signal rows changed on this packet.</div>
      </div>
    </section>
    <section class="update-panel collapsible-panel" data-panel="update">
      <div class="section-title" onclick="togglePanel('update')"><span>Update</span><button class="collapse-toggle" type="button" aria-expanded="true" title="Collapse Update">-</button></div>
      <div class="content"><div class="update-grid" id="update"></div></div>
    </section>
  </div>
</main>
<footer class="keyboard-hint">Use left/right arrows to move between packets; up/down arrows move within the current packet.</footer>
<script>
const pageTitle = {title_json};
let trace = null;
let index = 0;
let packetOrdinalByIndex = new Map();
let hideEmptyLevels = false;
let bookDisplayMeta = new Map();
let syncingBookScroll = false;
let timelineModel = null;
let timelineView = null;
let timelineHoverIndex = null;
let timelineResizeTimer = null;
let timelineResizeObserver = null;
let timelineSvgWidth = 720;
const PRICE_SCALE = 100000000;
const DENSE_LEVEL_LIMIT = 50;
const ALIGNED_BOOK_MIDPOINT_TOLERANCE = 0.05;
const TIMELINE_WIDTH_FALLBACK = 720;
const TIMELINE_MIN_WIDTH = 320;
const TIMELINE_HEIGHT = 190;
const TIMELINE_PAD = {{ left: 8, right: 8, top: 10, bottom: 44 }};
const TIMELINE_MIN_SPAN = 8;
const TIMELINE_ZOOM_IN_FACTOR = 0.9;
const TIMELINE_ZOOM_OUT_FACTOR = 1.12;
const TIMELINE_BID_COLOR = "#2563eb";
const TIMELINE_ASK_COLOR = "#b42318";
const TIMELINE_VALUATION_COLOR = "#0f766e";
const signalPalette = ["#315c96", "#b42318", "#0f766e", "#7c3aed", "#b45309", "#0e7490", "#be185d", "#4d7c0f"];

const $ = (id) => document.getElementById(id);

function applyTheme(theme) {{
  const next = theme === "dark" ? "dark" : "light";
  document.documentElement.dataset.theme = next;
  const toggle = $("dark-mode-toggle");
  if (toggle) toggle.checked = next === "dark";
}}

function setupThemeToggle() {{
  applyTheme("light");
  const toggle = $("dark-mode-toggle");
  if (!toggle) return;
  toggle.onchange = event => {{
    const theme = event.target.checked ? "dark" : "light";
    applyTheme(theme);
  }};
}}

function findFrame(start, dir, predicate) {{
  for (let i = start + dir; i >= 0 && i < trace.frames.length; i += dir) {{
    if (predicate(trace.frames[i])) return i;
  }}
  return start;
}}

function defaultFrameIndex() {{
  const found = trace.frames.findIndex(frame => (
    packetPosition(frame) === 0 && frame.kind === "end_of_packet"
  ));
  return found >= 0 ? found : 0;
}}

function packetFrameIndex(packetOrdinal) {{
  const eop = trace.frames.findIndex(frame => (
    packetPosition(frame) === packetOrdinal && frame.kind === "end_of_packet"
  ));
  if (eop >= 0) return eop;
  const firstInPacket = trace.frames.findIndex(frame => packetPosition(frame) === packetOrdinal);
  return firstInPacket >= 0 ? firstInPacket : index;
}}

function frameInCurrentPacket(dir) {{
  const packetIndex = trace.frames[index].packet_index;
  return findFrame(index, dir, frame => frame.packet_index === packetIndex);
}}

function hasUpdateInCurrentPacket(dir) {{
  return frameInCurrentPacket(dir) !== index;
}}

function hasPacket(dir) {{
  const target = packetPosition(trace.frames[index]) + dir;
  return target >= 0 && target <= lastPacketPosition();
}}

function moveUpdateInPacket(dir) {{
  index = frameInCurrentPacket(dir);
  render();
}}

function movePacket(dir) {{
  if (!hasPacket(dir)) return;
  index = packetFrameIndex(packetPosition(trace.frames[index]) + dir);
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
  if (!params.has("packet") || !params.has("update")) return defaultFrameIndex();
  const packet = Number(params.get("packet"));
  const update = Number(params.get("update"));
  if (!Number.isInteger(packet) || !Number.isInteger(update)) return defaultFrameIndex();
  const found = trace.frames.findIndex(frame => (
    packetPosition(frame) === packet && updatePosition(frame) === update
  ));
  return found >= 0 ? found : defaultFrameIndex();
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

function decimalPlaces(value) {{
  if (!Number.isFinite(value)) return 0;
  const text = String(value);
  if (!text.includes("e")) {{
    const decimals = text.split(".")[1] || "";
    return decimals.replace(/0+$/, "").length;
  }}
  const [coefficient, exponentText] = text.split("e");
  const exponent = Number(exponentText);
  const coefficientDecimals = (coefficient.split(".")[1] || "").length;
  return Math.max(0, coefficientDecimals - exponent);
}}

function formatBookNumber(value, decimals) {{
  if (value === undefined || value === null || !Number.isFinite(value)) return "";
  return Number(value).toFixed(decimals);
}}

function updateBookStats(stats, value, kind) {{
  if (!Number.isFinite(value)) return;
  const decimalKey = kind === "price" ? "priceDecimals" : "quantityDecimals";
  const valuesKey = kind === "price" ? "priceValues" : "quantityValues";
  stats[decimalKey] = Math.max(stats[decimalKey], decimalPlaces(value));
  stats[valuesKey].push(value);
}}

function emptyBookStats(instrument) {{
  return {{
    instrument,
    priceDecimals: 0,
    quantityDecimals: 0,
    priceValues: [],
    quantityValues: [],
    priceWidthCh: "Price".length,
    quantityWidthCh: "Bid Qty".length,
    panelWidthCh: 40,
  }};
}}

function statsForInstrument(statsByInstrument, instrument) {{
  const key = instrument || "";
  if (!statsByInstrument.has(key)) {{
    statsByInstrument.set(key, emptyBookStats(key));
  }}
  return statsByInstrument.get(key);
}}

function updateStatsFromBook(statsByInstrument, book) {{
  const stats = statsForInstrument(statsByInstrument, book.instrument || "");
  for (const level of [...(book.bids || []), ...(book.asks || [])]) {{
    updateBookStats(stats, level.price, "price");
    updateBookStats(stats, level.quantity, "quantity");
  }}
  if (book.best_bid) {{
    updateBookStats(stats, book.best_bid.price, "price");
    updateBookStats(stats, book.best_bid.quantity, "quantity");
  }}
  if (book.best_ask) {{
    updateBookStats(stats, book.best_ask.price, "price");
    updateBookStats(stats, book.best_ask.quantity, "quantity");
  }}
}}

function finalizeBookStats(stats) {{
  for (const value of stats.priceValues) {{
    stats.priceWidthCh = Math.max(stats.priceWidthCh, formatBookNumber(value, stats.priceDecimals).length);
  }}
  for (const value of stats.quantityValues) {{
    stats.quantityWidthCh = Math.max(stats.quantityWidthCh, formatBookNumber(value, stats.quantityDecimals).length);
  }}
  stats.quantityWidthCh = Math.max(stats.quantityWidthCh, "Ask Qty".length);
  stats.priceWidthCh = Math.max(stats.priceWidthCh, "Price".length);
  stats.panelWidthCh = stats.quantityWidthCh * 2 + stats.priceWidthCh + 6;
  delete stats.priceValues;
  delete stats.quantityValues;
  return stats;
}}

function inferBookDisplayMeta(frames) {{
  const statsByInstrument = new Map();
  for (const frame of frames) {{
    for (const book of frameBooks(frame)) {{
      updateStatsFromBook(statsByInstrument, book);
    }}
  }}
  for (const [instrument, stats] of statsByInstrument) {{
    statsByInstrument.set(instrument, finalizeBookStats(stats));
  }}
  return statsByInstrument;
}}

function bookMeta(book) {{
  return bookDisplayMeta.get(book.instrument || "") || finalizeBookStats(emptyBookStats(book.instrument || ""));
}}

function bookPanelStyle(meta) {{
  return [
    `--book-qty-width:${{meta.quantityWidthCh}}ch`,
    `--book-price-width:${{meta.priceWidthCh}}ch`,
    `--book-panel-width:${{meta.panelWidthCh}}ch`,
  ].join(";");
}}

function cell(value, cls = "", decimals = 0) {{
  const shown = formatBookNumber(value, decimals);
  return `<td class="${{cls}}">${{shown}}</td>`;
}}

function priceCellClass(bidQuantity, askQuantity, impliedSide = "") {{
  if (bidQuantity !== null && bidQuantity !== undefined && askQuantity !== null && askQuantity !== undefined) return "";
  if (askQuantity !== null && askQuantity !== undefined) return "ask";
  if (bidQuantity !== null && bidQuantity !== undefined) return "bid";
  return impliedSide;
}}

function bookRow(bidQuantity, price, askQuantity, meta, rowClass = "", priceKey = null, impliedSide = "") {{
  const attrs = priceKey === null ? "" : ` data-price-int="${{priceKey}}"`;
  const priceClass = priceCellClass(bidQuantity, askQuantity, impliedSide);
  return `<tr class="${{rowClass}}"${{attrs}}>${{cell(bidQuantity, "bid", meta.quantityDecimals)}}${{cell(price, priceClass, meta.priceDecimals)}}${{cell(askQuantity, "ask", meta.quantityDecimals)}}</tr>`;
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

function bookMidpointInt(book) {{
  if (!book.best_bid || !book.best_ask) return null;
  const bid = priceInt(book.best_bid.price);
  const ask = priceInt(book.best_ask.price);
  if (bid === null || ask === null) return null;
  return Math.round((bid + ask) / 2);
}}

function closeBookMidpoints(midpoints) {{
  if (midpoints.length < 2) return false;
  const lowest = Math.min(...midpoints);
  const highest = Math.max(...midpoints);
  const average = midpoints.reduce((sum, value) => sum + Math.abs(value), 0) / midpoints.length;
  if (average === 0) return highest === lowest;
  return (highest - lowest) / average <= ALIGNED_BOOK_MIDPOINT_TOLERANCE;
}}

function floorToStep(value, step) {{
  return Math.floor(value / step) * step;
}}

function ceilToStep(value, step) {{
  return Math.ceil(value / step) * step;
}}

function alignedBookStep(books) {{
  let step = null;
  for (const book of books) {{
    const bookStep = inferredBookStep(book);
    if (bookStep <= 0) continue;
    step = step === null ? bookStep : gcd(step, bookStep);
  }}
  return step || PRICE_SCALE;
}}

function alignedBookLayout(books) {{
  if (hideEmptyLevels || books.length < 2) return null;
  const midpoints = books.map(bookMidpointInt);
  if (midpoints.some(value => value === null) || !closeBookMidpoints(midpoints)) return null;

  const allPrices = [];
  for (const book of books) {{
    for (const level of [...(book.bids || []), ...(book.asks || [])]) {{
      const key = priceInt(level.price);
      if (key !== null) allPrices.push(key);
    }}
  }}
  if (!allPrices.length) return null;

  const step = alignedBookStep(books);
  const lowestGrid = floorToStep(Math.min(...allPrices), step);
  const highestGrid = ceilToStep(Math.max(...allPrices), step);
  const maxRows = Math.floor((highestGrid - lowestGrid) / step) + 1;
  const rowCount = Math.min(DENSE_LEVEL_LIMIT, maxRows);
  const averageMidpoint = midpoints.reduce((sum, value) => sum + value, 0) / midpoints.length;
  const center = Math.round(averageMidpoint / step) * step;
  const desiredTop = center + Math.floor((rowCount - 1) / 2) * step;
  const minTop = lowestGrid + (rowCount - 1) * step;
  const maxTop = highestGrid;
  return {{
    step,
    top: Math.min(Math.max(desiredTop, minTop), maxTop),
    rowCount,
    midpoint: center,
  }};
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

function renderCompactBook(book, meta) {{
  const rows = [];
  const depth = Math.max(book.bids.length, book.asks.length, trace.book_depth || 0);
  const asks = book.asks.slice(0, depth).reverse();
  const bids = book.bids.slice(0, depth);
  for (const ask of asks) {{
    rows.push(bookRow(null, ask.price, ask.quantity, meta, "", priceInt(ask.price)));
  }}
  for (let i = 0; i < bids.length; i++) {{
    const rowClass = i === 0 && asks.length ? "book-bid-start" : "";
    rows.push(bookRow(bids[i].quantity, bids[i].price, null, meta, rowClass, priceInt(bids[i].price)));
  }}
  return rows;
}}

function renderDenseBook(book, meta, layout = null) {{
  const bidLevels = sideMap(book.bids);
  const askLevels = sideMap(book.asks);
  const prices = [...bidLevels.keys(), ...askLevels.keys()];
  if (!prices.length) return [];

  const step = layout?.step ?? inferredBookStep(book);
  const bestBid = book.best_bid ? priceInt(book.best_bid.price) : maxMapKey(bidLevels);
  const bestAsk = book.best_ask ? priceInt(book.best_ask.price) : minMapKey(askLevels);
  const {{ top, rowCount }} = layout ?? denseBookWindow(prices, step, bestBid, bestAsk);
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
    rows.push(bookRow(bid?.quantity ?? null, priceFromInt(price), ask?.quantity ?? null, meta, rowClass, price, side));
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
  const meta = bookMeta(book);
  return `<section class="${{cls}}" data-book-index="${{bookIndex}}" data-instrument="${{escapeHtml(instrument)}}" style="${{bookPanelStyle(meta)}}">
    <div class="section-title">
      <span class="pill book-instrument">${{escapeHtml(instrument)}}</span>
    </div>
    <div class="content book-scroll">
      <table>
        <colgroup><col class="book-col-qty"><col class="book-col-price"><col class="book-col-qty"></colgroup>
        <thead><tr><th class="bid">Bid Qty</th><th>Price</th><th class="ask">Ask Qty</th></tr></thead>
        <tbody class="book"></tbody>
      </table>
      <div class="book-marker-layer"></div>
    </div>
  </section>`;
}}

function scrollTopForPrice(panel, price) {{
  const scroll = panel.querySelector(".book-scroll");
  if (!scroll) return null;
  const rows = Array.from(scroll.querySelectorAll("tbody tr[data-price-int]"));
  let target = null;
  let bestDistance = Infinity;
  for (const row of rows) {{
    const distance = Math.abs(Number(row.dataset.priceInt) - price);
    if (distance < bestDistance) {{
      target = row;
      bestDistance = distance;
    }}
  }}
  if (!target) return null;
  return target.offsetTop - scroll.clientHeight / 2 + target.offsetHeight / 2;
}}

function setSharedBookScrollTop(scrollTop) {{
  syncingBookScroll = true;
  for (const scroll of document.querySelectorAll(".book-scroll")) {{
    scroll.scrollTop = scrollTop;
  }}
  syncingBookScroll = false;
}}

function centerBookAtMidpoint(book, panel) {{
  if (hideEmptyLevels || !book.best_bid || !book.best_ask) return;
  const midpoint = Math.round((priceInt(book.best_bid.price) + priceInt(book.best_ask.price)) / 2);
  const scrollTop = scrollTopForPrice(panel, midpoint);
  if (scrollTop === null) return;
  const scroll = panel.querySelector(".book-scroll");
  requestAnimationFrame(() => {{
    scroll.scrollTop = scrollTop;
  }});
}}

function centerAlignedBooks(layout) {{
  const firstPanel = document.querySelector(".order-book-panel");
  if (!firstPanel) return;
  const scrollTop = scrollTopForPrice(firstPanel, layout.midpoint);
  if (scrollTop === null) return;
  requestAnimationFrame(() => setSharedBookScrollTop(scrollTop));
}}

function syncBookScroll(source) {{
  if (syncingBookScroll) return;
  syncingBookScroll = true;
  for (const scroll of document.querySelectorAll(".book-scroll")) {{
    if (scroll !== source) scroll.scrollTop = source.scrollTop;
  }}
  syncingBookScroll = false;
}}

function setupSharedBookScroll(aligned) {{
  const scrolls = Array.from(document.querySelectorAll(".book-scroll"));
  for (const [index, scroll] of scrolls.entries()) {{
    scroll.classList.toggle("shared-scroll-primary", Boolean(aligned) && index === 0);
    scroll.classList.toggle("shared-scroll-follower", Boolean(aligned) && index !== 0);
    scroll.onscroll = aligned ? () => syncBookScroll(scroll) : null;
    scroll.onwheel = aligned && index !== 0
      ? event => {{
          event.preventDefault();
          scrolls[0].scrollTop += event.deltaY;
          syncBookScroll(scrolls[0]);
        }}
      : null;
  }}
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

function topLevelSignals() {{
  if (Array.isArray(trace.top_level_signals) && trace.top_level_signals.length) {{
    return trace.top_level_signals;
  }}
  return trace.signals;
}}

function signalTree() {{
  if (Array.isArray(trace.signal_tree) && trace.signal_tree.length) return trace.signal_tree;
  return topLevelSignals().map(signal => ({{ id: signal.id, children: [] }}));
}}

function signalInfoById() {{
  return new Map(trace.signals.map(signal => [signal.id, signal]));
}}

function signalInfo(signalId, byId = signalInfoById()) {{
  return byId.get(signalId) || {{ id: signalId, label: signalId }};
}}

function signalValueText(frame, signalId) {{
  const snapshot = frame.signals[signalId] || {{ is_valid: false, formatted: "" }};
  return snapshot.is_valid ? snapshot.formatted : "invalid";
}}

function togglePanel(panelName) {{
  const panel = document.querySelector(`[data-panel="${{panelName}}"]`);
  if (!panel) return;
  const collapsed = !panel.classList.contains("collapsed");
  panel.classList.toggle("collapsed", collapsed);
  const button = panel.querySelector(".collapse-toggle");
  if (button) {{
    button.textContent = collapsed ? "+" : "-";
    button.setAttribute("aria-expanded", String(!collapsed));
    button.title = `${{collapsed ? "Expand" : "Collapse"}} ${{panelName[0].toUpperCase() + panelName.slice(1)}}`;
  }}
}}

function timelinePrice(book, side) {{
  const level = side === "bid" ? book?.best_bid : book?.best_ask;
  if (!level) return null;
  const price = Number(level.price);
  return Number.isFinite(price) ? price : null;
}}

function fullTimelineView(sampleCount) {{
  return {{ start: 0, end: Math.max(0, sampleCount - 1) }};
}}

function timelineMaxSpan() {{
  return Math.max(1, (timelineModel?.samples?.length || 1) - 1);
}}

function timelineMinSpan() {{
  return Math.min(TIMELINE_MIN_SPAN, timelineMaxSpan());
}}

function normalizedTimelineView(view) {{
  const maxSpan = timelineMaxSpan();
  const minSpan = timelineMinSpan();
  let start = Number.isFinite(view?.start) ? view.start : 0;
  let end = Number.isFinite(view?.end) ? view.end : maxSpan;
  let span = Math.max(minSpan, Math.min(maxSpan, end - start));
  if (span >= maxSpan) return {{ start: 0, end: maxSpan }};
  start = Math.max(0, Math.min(maxSpan - span, start));
  end = start + span;
  return {{ start, end }};
}}

function currentTimelineView() {{
  if (!timelineModel?.samples?.length) return {{ start: 0, end: 0 }};
  timelineView = normalizedTimelineView(timelineView || fullTimelineView(timelineModel.samples.length));
  return timelineView;
}}

function measureTimelineWidth() {{
  const timeline = $("timeline");
  const content = timeline?.closest(".content") || timeline;
  const measured = Math.floor(content?.getBoundingClientRect().width || timeline?.getBoundingClientRect().width || TIMELINE_WIDTH_FALLBACK);
  return Math.max(TIMELINE_MIN_WIDTH, measured);
}}

function timelineX(sampleIndex) {{
  const view = currentTimelineView();
  const width = timelineSvgWidth - TIMELINE_PAD.left - TIMELINE_PAD.right;
  if (view.end <= view.start) return TIMELINE_PAD.left + width / 2;
  return TIMELINE_PAD.left + ((sampleIndex - view.start) / (view.end - view.start)) * width;
}}

function timelineY(value, minValue, maxValue) {{
  const height = TIMELINE_HEIGHT - TIMELINE_PAD.top - TIMELINE_PAD.bottom;
  return TIMELINE_PAD.top + ((maxValue - value) / (maxValue - minValue)) * height;
}}

function timelinePlotBottom() {{
  return TIMELINE_HEIGHT - TIMELINE_PAD.bottom;
}}

function timelinePlotWidth() {{
  return timelineSvgWidth - TIMELINE_PAD.left - TIMELINE_PAD.right;
}}

function timelineVisibleValueRange() {{
  if (!timelineModel?.samples?.length) return {{ minValue: 0, maxValue: 1 }};
  const view = currentTimelineView();
  const firstSample = Math.max(0, Math.floor(view.start) - 1);
  const lastSample = Math.min(timelineModel.samples.length - 1, Math.ceil(view.end) + 1);
  const values = [];
  for (let sampleIndex = firstSample; sampleIndex <= lastSample; sampleIndex++) {{
    const sample = timelineModel.samples[sampleIndex];
    values.push(sample.bid, sample.ask, sample.valuation);
  }}
  const finiteValues = values.filter(value => Number.isFinite(value));
  if (!finiteValues.length) return {{ minValue: timelineModel.minValue, maxValue: timelineModel.maxValue }};
  let minValue = Math.min(...finiteValues);
  let maxValue = Math.max(...finiteValues);
  if (minValue === maxValue) {{
    const bump = timelineBasePriceTickSize();
    minValue -= bump;
    maxValue += bump;
  }}
  return {{ minValue, maxValue }};
}}

function timelinePriceDecimals() {{
  return Math.max(0, Math.min(8, timelineModel?.priceDecimals ?? 8));
}}

function timelineBasePriceTickSize() {{
  return Math.pow(10, -timelinePriceDecimals());
}}

function niceTimelineTickMultiple(rawMultiple) {{
  if (rawMultiple <= 1) return 1;
  const exponent = Math.floor(Math.log10(rawMultiple));
  const base = Math.pow(10, exponent);
  const normalized = rawMultiple / base;
  if (normalized <= 1) return base;
  if (normalized <= 2) return 2 * base;
  if (normalized <= 5) return 5 * base;
  return 10 * base;
}}

function timelineYTickStep(range) {{
  const base = timelineBasePriceTickSize();
  const span = Math.max(base, range.maxValue - range.minValue);
  const rawMultiple = Math.ceil(span / (base * 10));
  return base * niceTimelineTickMultiple(rawMultiple);
}}

function timelineYTicks(range) {{
  const step = timelineYTickStep(range);
  const decimals = Math.max(timelinePriceDecimals(), decimalPlaces(step));
  const fuzz = step / 1000;
  const start = Math.ceil((range.minValue - fuzz) / step) * step;
  const end = Math.floor((range.maxValue + fuzz) / step) * step;
  const ticks = [];
  for (let value = start; value <= end + fuzz; value += step) {{
    ticks.push(Number(value.toFixed(decimals)));
  }}
  return ticks;
}}

function formatTimelineYTick(value) {{
  return Number.isFinite(value) ? value.toFixed(timelinePriceDecimals()) : "";
}}

function timelineYGrid(range) {{
  return timelineYTicks(range).map(value => {{
    const y = timelineY(value, range.minValue, range.maxValue).toFixed(2);
    const labelY = Math.max(TIMELINE_PAD.top + 10, Math.min(timelinePlotBottom() - 3, Number(y) - 3));
    const right = timelineSvgWidth - TIMELINE_PAD.right;
    const label = escapeHtml(formatTimelineYTick(value));
    return `<line x1="${{TIMELINE_PAD.left}}" y1="${{y}}" x2="${{right}}" y2="${{y}}" stroke="var(--grid)" stroke-width="1.1" stroke-dasharray="3 4"></line><line x1="${{TIMELINE_PAD.left}}" y1="${{y}}" x2="${{TIMELINE_PAD.left + 5}}" y2="${{y}}" stroke="var(--muted)" stroke-width="1.2"></line><text x="${{TIMELINE_PAD.left + 7}}" y="${{labelY.toFixed(2)}}" text-anchor="start" fill="var(--muted)" stroke="var(--chart-bg)" stroke-width="3" paint-order="stroke" font-size="10">${{label}}</text>`;
  }}).join("");
}}

function timelinePath(samples, key, minValue, maxValue) {{
  const pieces = [];
  const view = currentTimelineView();
  const firstSample = Math.max(0, Math.floor(view.start) - 1);
  const lastSample = Math.min(samples.length - 1, Math.ceil(view.end) + 1);
  let previous = null;
  for (let sampleIndex = firstSample; sampleIndex <= lastSample; sampleIndex++) {{
    const value = samples[sampleIndex][key];
    if (!Number.isFinite(value)) continue;
    const x = timelineX(sampleIndex).toFixed(2);
    const y = timelineY(value, minValue, maxValue).toFixed(2);
    if (!previous) {{
      pieces.push(`M${{x}} ${{y}}`);
    }} else {{
      pieces.push(`H${{x}}V${{y}}`);
    }}
    previous = {{ x, y }};
  }}
  return pieces.join(" ");
}}

function formatTimelineValue(value) {{
  if (!Number.isFinite(value)) return "";
  const decimals = Math.abs(value) >= 1 ? 4 : 8;
  return value.toFixed(decimals).replace(/0+$/, "").replace(/\\.$/, "");
}}

function buildTimelineModel() {{
  const valuationSignal = topLevelSignals()[0] || null;
  const samples = [];
  let priceDecimals = 0;
  trace.frames.forEach((frame, frameIndex) => {{
    if (frame.kind !== "end_of_packet") return;
    const book = frameBooks(frame)[0] || null;
    if (book) priceDecimals = Math.max(priceDecimals, bookMeta(book).priceDecimals || 0);
    const valuation = valuationSignal
      ? signalPriceValue(frame.signals[valuationSignal.id])
      : null;
    samples.push({{
      frameIndex,
      packetOrdinal: packetPosition(frame),
      timestamp: frame.timestamp,
      bid: timelinePrice(book, "bid"),
      ask: timelinePrice(book, "ask"),
      valuation,
    }});
  }});
  const values = samples.flatMap(sample => [sample.bid, sample.ask, sample.valuation])
    .filter(value => Number.isFinite(value));
  if (!samples.length || !values.length) return {{ samples: [] }};
  let minValue = Math.min(...values);
  let maxValue = Math.max(...values);
  if (minValue === maxValue) {{
    const bump = Math.max(Math.abs(minValue) * 0.001, 0.000001);
    minValue -= bump;
    maxValue += bump;
  }}
  return {{
    samples,
    minValue,
    maxValue,
    priceDecimals,
    valuationLabel: valuationSignal?.label || valuationSignal?.id || "Valuation",
  }};
}}

function selectedTimelineIndex(frame) {{
  if (!timelineModel?.samples?.length) return -1;
  const exact = timelineModel.samples.findIndex(sample => sample.frameIndex === index);
  if (exact >= 0) return exact;
  const packetOrdinal = packetPosition(frame);
  return timelineModel.samples.findIndex(sample => sample.packetOrdinal === packetOrdinal);
}}

function validTimelineHoverIndex() {{
  if (!timelineModel?.samples?.length) return -1;
  if (!Number.isInteger(timelineHoverIndex)) return -1;
  if (timelineHoverIndex < 0 || timelineHoverIndex >= timelineModel.samples.length) return -1;
  return timelineHoverIndex;
}}

function timelineIndexInView(sampleIndex) {{
  const view = currentTimelineView();
  return sampleIndex >= view.start && sampleIndex <= view.end;
}}

function timelinePointCircles(sample, sampleIndex, range, radius = 3.5) {{
  if (!sample || !timelineIndexInView(sampleIndex)) return "";
  const x = timelineX(sampleIndex).toFixed(2);
  return [
    ["bid", TIMELINE_BID_COLOR],
    ["ask", TIMELINE_ASK_COLOR],
    ["valuation", TIMELINE_VALUATION_COLOR],
  ].map(([key, color]) => {{
    const value = sample[key];
    if (!Number.isFinite(value)) return "";
    const y = timelineY(value, range.minValue, range.maxValue).toFixed(2);
    return `<circle cx="${{x}}" cy="${{y}}" r="${{radius}}" fill="${{color}}" stroke="var(--chart-bg)" stroke-width="1.5"></circle>`;
  }}).join("");
}}

function readableTimelineTimestamp(sample) {{
  const raw = String(sample?.timestamp || "");
  if (!raw) return "";
  const normalized = raw.replace(/\\.(\\d{{3}})\\d+Z$/, ".$1Z");
  const parsed = new Date(normalized);
  if (!Number.isNaN(parsed.getTime())) {{
    return parsed.toISOString().replace("T", " ").replace(".000Z", " UTC");
  }}
  return raw.replace("T", " ").replace("Z", " UTC");
}}

function timelineTargetText(sample) {{
  if (!sample) return "Hover timeline to preview click target";
  return `target packet ${{sample.packetOrdinal}} | valuation ${{formatTimelineValue(sample.valuation)}} | ${{readableTimelineTimestamp(sample)}}`;
}}

function timelineIndicator(sample, sampleIndex, color, range, dash = "") {{
  if (!sample || !timelineIndexInView(sampleIndex)) return "";
  const x = timelineX(sampleIndex).toFixed(2);
  const dashAttr = dash ? ` stroke-dasharray="${{dash}}"` : "";
  const radius = dash ? 3.5 : 4.5;
  return `<line x1="${{x}}" y1="${{TIMELINE_PAD.top}}" x2="${{x}}" y2="${{timelinePlotBottom()}}" stroke="${{color}}" stroke-width="1.2"${{dashAttr}}></line>${{timelinePointCircles(sample, sampleIndex, range, radius)}}`;
}}

function timelineValuationLabel(sample, sampleIndex, range) {{
  if (!sample || !timelineIndexInView(sampleIndex) || !Number.isFinite(sample.valuation)) return "";
  const text = formatTimelineValue(sample.valuation);
  if (!text) return "";
  const x = timelineX(sampleIndex);
  const y = timelineY(sample.valuation, range.minValue, range.maxValue);
  const width = text.length * 6;
  const placeLeft = x + width + 12 > timelineSvgWidth - TIMELINE_PAD.right;
  const labelX = placeLeft ? x - width - 8 : x + 8;
  const textY = Math.max(TIMELINE_PAD.top + 10, Math.min(timelinePlotBottom() - 3, y - 6));
  return `<text x="${{labelX.toFixed(2)}}" y="${{textY.toFixed(2)}}" fill="${{TIMELINE_VALUATION_COLOR}}" stroke="var(--chart-bg)" stroke-width="3" paint-order="stroke" font-size="10" font-weight="600">${{escapeHtml(text)}}</text>`;
}}

function timelineZoomIndicator() {{
  if (!timelineModel?.samples?.length || timelineModel.samples.length < 2) return "";
  const view = currentTimelineView();
  const maxSpan = timelineMaxSpan();
  const y = TIMELINE_HEIGHT - 16;
  const left = TIMELINE_PAD.left;
  const width = timelinePlotWidth();
  const startX = left + (view.start / maxSpan) * width;
  const endX = left + (view.end / maxSpan) * width;
  const zoomRatio = maxSpan > 0 ? (view.end - view.start) / maxSpan : 1;
  const label = `${{Math.max(1, Math.round(100 / Math.max(zoomRatio, 0.000001)))}}x`;
  return `<line x1="${{left}}" y1="${{y}}" x2="${{timelineSvgWidth - TIMELINE_PAD.right}}" y2="${{y}}" stroke="var(--line)" stroke-width="4" stroke-linecap="round"></line><line x1="${{startX.toFixed(2)}}" y1="${{y}}" x2="${{endX.toFixed(2)}}" y2="${{y}}" stroke="var(--accent)" stroke-width="5" stroke-linecap="round"></line><text x="${{timelineSvgWidth - TIMELINE_PAD.right}}" y="${{TIMELINE_HEIGHT - 4}}" text-anchor="end" fill="var(--muted)" font-size="10">${{label}}</text>`;
}}

function renderTimeline(frame) {{
  if (!timelineModel || !timelineModel.samples.length) {{
    $("timeline").innerHTML = `<div class="timeline-empty">No end-of-packet timeline data</div>`;
    return;
  }}
  timelineSvgWidth = measureTimelineWidth();
  currentTimelineView();
  const yRange = timelineVisibleValueRange();
  const selectedIndex = selectedTimelineIndex(frame);
  const selectedSample = selectedIndex >= 0 ? timelineModel.samples[selectedIndex] : null;
  const targetIndex = validTimelineHoverIndex();
  const targetSample = targetIndex >= 0 ? timelineModel.samples[targetIndex] : null;
  const labelIndex = targetSample ? targetIndex : selectedIndex;
  const labelSample = targetSample || selectedSample;
  const targetText = timelineTargetText(targetSample);
  $("timeline").innerHTML = `
    <div class="timeline-legend">
      <span class="timeline-legend-item"><span class="timeline-swatch" style="background:${{TIMELINE_BID_COLOR}}"></span>Best bid</span>
      <span class="timeline-legend-item"><span class="timeline-swatch" style="background:${{TIMELINE_ASK_COLOR}}"></span>Best ask</span>
      <span class="timeline-legend-item"><span class="timeline-swatch" style="background:${{TIMELINE_VALUATION_COLOR}}"></span>Valuation</span>
      <span class="status">${{escapeHtml(targetText)}}</span>
    </div>
    <svg class="timeline-svg" viewBox="0 0 ${{timelineSvgWidth}} ${{TIMELINE_HEIGHT}}" role="img" aria-label="Best bid, best ask, and valuation over end-of-packet frames" onclick="timelineClick(event)" onmousemove="timelineHover(event)" onmouseleave="timelineHoverLeave()">
      ${{timelineYGrid(yRange)}}
      <path d="${{timelinePath(timelineModel.samples, "bid", yRange.minValue, yRange.maxValue)}}" fill="none" stroke="${{TIMELINE_BID_COLOR}}" stroke-width="1.8"></path>
      <path d="${{timelinePath(timelineModel.samples, "ask", yRange.minValue, yRange.maxValue)}}" fill="none" stroke="${{TIMELINE_ASK_COLOR}}" stroke-width="1.8"></path>
      <path d="${{timelinePath(timelineModel.samples, "valuation", yRange.minValue, yRange.maxValue)}}" fill="none" stroke="${{TIMELINE_VALUATION_COLOR}}" stroke-width="1.8"></path>
      ${{timelineIndicator(selectedSample, selectedIndex, "var(--muted)", yRange, "3 3")}}
      ${{timelineIndicator(targetSample, targetIndex, "var(--text)", yRange)}}
      ${{timelineValuationLabel(labelSample, labelIndex, yRange)}}
      ${{timelineZoomIndicator()}}
    </svg>`;
  setupTimelineWheel();
}}

function timelineSampleIndexForEvent(event) {{
  const rect = event.currentTarget.getBoundingClientRect();
  const svgX = ((event.clientX - rect.left) / rect.width) * timelineSvgWidth;
  const left = TIMELINE_PAD.left;
  const width = timelineSvgWidth - TIMELINE_PAD.left - TIMELINE_PAD.right;
  const ratio = Math.max(0, Math.min(1, (svgX - left) / width));
  const view = currentTimelineView();
  return view.start + ratio * (view.end - view.start);
}}

function timelineClick(event) {{
  if (!timelineModel?.samples?.length) return;
  const hovered = validTimelineHoverIndex();
  const sampleIndex = hovered >= 0 ? hovered : Math.max(0, Math.min(
    timelineModel.samples.length - 1,
    Math.round(timelineSampleIndexForEvent(event)),
  ));
  const sample = timelineModel.samples[sampleIndex];
  if (!sample) return;
  index = sample.frameIndex;
  render();
}}

function timelineHover(event) {{
  if (!timelineModel?.samples?.length) return;
  const nextIndex = Math.max(0, Math.min(
    timelineModel.samples.length - 1,
    Math.round(timelineSampleIndexForEvent(event)),
  ));
  if (timelineHoverIndex === nextIndex) return;
  timelineHoverIndex = nextIndex;
  renderTimeline(trace.frames[index]);
}}

function timelineHoverLeave() {{
  if (timelineHoverIndex === null) return;
  timelineHoverIndex = null;
  renderTimeline(trace.frames[index]);
}}

function timelineWheel(event) {{
  if (!timelineModel?.samples?.length || timelineModel.samples.length < 2) return;
  event.preventDefault();
  const view = currentTimelineView();
  const span = view.end - view.start;
  if (span <= 0) return;
  if (Math.abs(event.deltaX) > Math.abs(event.deltaY)) {{
    const rect = event.currentTarget.getBoundingClientRect();
    const pan = (event.deltaX / Math.max(rect.width, 1)) * span;
    timelineView = normalizedTimelineView({{ start: view.start + pan, end: view.end + pan }});
    renderTimeline(trace.frames[index]);
    return;
  }}
  const anchor = timelineSampleIndexForEvent(event);
  const ratio = (anchor - view.start) / span;
  const zoom = event.deltaY > 0 ? TIMELINE_ZOOM_OUT_FACTOR : TIMELINE_ZOOM_IN_FACTOR;
  const nextSpan = span * zoom;
  timelineView = normalizedTimelineView({{
    start: anchor - ratio * nextSpan,
    end: anchor + (1 - ratio) * nextSpan,
  }});
  renderTimeline(trace.frames[index]);
}}

function setupTimelineWheel() {{
  const svg = document.querySelector(".timeline-svg");
  if (svg) svg.addEventListener("wheel", timelineWheel, {{ passive: false }});
}}

function scheduleTimelineResizeRender() {{
  if (timelineResizeTimer !== null) window.clearTimeout(timelineResizeTimer);
  timelineResizeTimer = window.setTimeout(() => {{
    timelineResizeTimer = null;
    if (trace?.frames?.length) renderTimeline(trace.frames[index]);
  }}, 150);
}}

function setupTimelineResize() {{
  window.addEventListener("resize", scheduleTimelineResizeRender);
  const timeline = $("timeline");
  const target = timeline?.closest(".content") || timeline;
  if (window.ResizeObserver && target && !timelineResizeObserver) {{
    timelineResizeObserver = new ResizeObserver(scheduleTimelineResizeRender);
    timelineResizeObserver.observe(target);
  }}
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
  topLevelSignals().forEach((signal, signalIndex) => {{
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

function renderBook(book, frame, panel, layout = null) {{
  const meta = bookMeta(book);
  const rows = hideEmptyLevels ? renderCompactBook(book, meta) : renderDenseBook(book, meta, layout);
  const tbody = panel.querySelector(".book");
  if (!tbody) return;
  tbody.innerHTML = rows.join("");
  if (!layout) centerBookAtMidpoint(book, panel);
  renderSignalMarkers(frame, panel);
}}

function renderOrderBooks(frame) {{
  const books = frameBooks(frame);
  const updated = frameUpdatedInstruments(frame);
  const orderBooks = $("order-books");
  if (!books.length) {{
    orderBooks.classList.remove("aligned-books");
    orderBooks.innerHTML = `<section class="order-book-panel"><div class="content">No order books</div></section>`;
    return;
  }}
  const layout = alignedBookLayout(books);
  orderBooks.classList.toggle("aligned-books", Boolean(layout));
  orderBooks.innerHTML = books.map((book, bookIndex) => (
    orderBookPanelHtml(book, bookIndex, updated.has(book.instrument))
  )).join("");
  for (const panel of orderBooks.querySelectorAll(".order-book-panel")) {{
    const book = books[Number(panel.dataset.bookIndex)];
    if (book) renderBook(book, frame, panel, layout);
  }}
  setupSharedBookScroll(layout);
  if (layout) centerAlignedBooks(layout);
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
  const byId = signalInfoById();
  $("signals").innerHTML = `<div class="signal-tree">${{signalTree().map((node, signalIndex) => (
    renderSignalNode(node, frame, changed, byId, 0, signalIndex)
  )).join("")}}</div>`;
}}

function renderSignalNode(node, frame, changed, byId, depth, signalIndex) {{
  const info = signalInfo(node.id, byId);
  const label = node.label || info.readable_label || info.label || info.id;
  const role = node.role ? `<span class="signal-role">${{escapeHtml(String(node.role))}}</span>` : "";
  const value = signalValueText(frame, node.id);
  const classes = [
    "signal-node",
    depth === 0 ? "top-level" : "child",
    changed.has(node.id) ? "changed" : "",
  ].filter(Boolean).join(" ");
  const children = Array.isArray(node.children) ? node.children : [];
  return `<div class="${{classes}}" style="--signal-color:${{signalColor(signalIndex)}}; --signal-depth:${{depth}}"><div class="signal-line">${{role}}<span class="signal-label" title="${{escapeHtml(String(label))}}">${{escapeHtml(String(label))}}</span><span class="signal-id" title="${{escapeHtml(info.id)}}">${{escapeHtml(info.id)}}</span></div><div class="value">${{escapeHtml(value)}}</div></div>${{children.map(child => renderSignalNode(child, frame, changed, byId, depth + 1, signalIndex)).join("")}}`;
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
  renderTimeline(frame);
  renderSignals(frame);
  renderUpdate(frame);
  $("prev-update").disabled = !hasUpdateInCurrentPacket(-1);
  $("next-update").disabled = !hasUpdateInCurrentPacket(1);
  $("prev-eop").disabled = !hasPacket(-1);
  $("next-eop").disabled = !hasPacket(1);
}}

function escapeHtml(value) {{
  return value.replace(/[&<>"']/g, char => ({{"&":"&amp;","<":"&lt;",">":"&gt;",'"':"&quot;","'":"&#39;"}}[char]));
}}

async function boot() {{
  setupThemeToggle();
  trace = await fetch("/trace.json").then(response => response.json());
  if (!trace.frames.length) throw new Error("trace has no frames");
  bookDisplayMeta = inferBookDisplayMeta(trace.frames);
  buildPacketOrdinals();
  timelineModel = buildTimelineModel();
  timelineView = timelineModel?.samples?.length ? fullTimelineView(timelineModel.samples.length) : null;
  setupTimelineResize();
  index = frameIndexFromUrl();
  $("prev-update").onclick = () => moveUpdateInPacket(-1);
  $("next-update").onclick = () => moveUpdateInPacket(1);
  $("prev-eop").onclick = () => movePacket(-1);
  $("next-eop").onclick = () => movePacket(1);
  $("hide-empty-levels").onchange = event => {{
    hideEmptyLevels = event.target.checked;
    render();
    if (hideEmptyLevels) {{
      scrollBookToTop();
    }}
  }};
  window.addEventListener("keydown", event => {{
    if (!["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"].includes(event.key)) return;
    event.preventDefault();
    if (event.key === "ArrowLeft") movePacket(-1);
    if (event.key === "ArrowRight") movePacket(1);
    if (event.key === "ArrowUp") moveUpdateInPacket(-1);
    if (event.key === "ArrowDown") moveUpdateInPacket(1);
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
