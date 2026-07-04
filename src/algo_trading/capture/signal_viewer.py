from __future__ import annotations

from bisect import bisect_left
from collections.abc import Mapping, Sequence
import csv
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
    actions_csv: str | Path | None = None,
    fills_csv: str | Path | None = None,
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
        _annotate_viewer_trace(
            trace_path,
            signals,
            actions_csv=actions_csv,
            fills_csv=fills_csv,
        )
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


_SIMULATION_ACTION_REQUIRED_COLUMNS = {"timestamp", "action_type", "instrument"}
_SIMULATION_ACTION_NUMERIC_COLUMNS = {
    "best_ask_price",
    "best_ask_quantity",
    "best_bid_price",
    "best_bid_quantity",
    "fair_value",
    "position_instr",
    "price",
    "quantity",
    "strategy_position",
}
_SIMULATION_ACTION_BOOL_COLUMNS = {"fair_value_is_valid"}
_SIMULATION_FILL_REQUIRED_COLUMNS = {
    "timestamp",
    "client_order_id",
    "instrument",
    "side",
    "price",
    "quantity",
}
_SIMULATION_FILL_NUMERIC_COLUMNS = {
    "best_ask_price",
    "best_ask_quantity",
    "best_bid_price",
    "best_bid_quantity",
    "fair_value",
    "fee_quote",
    "fill_edge_bps",
    "price",
    "quantity",
    "remaining_quantity",
    "strategy_position_after_fill",
}
_SIMULATION_FILL_BOOL_COLUMNS = {"fair_value_is_valid"}


def _annotate_viewer_trace(
    trace_path: Path,
    signals: Sequence[Signal],
    *,
    actions_csv: str | Path | None = None,
    fills_csv: str | Path | None = None,
) -> None:
    trace = json.loads(trace_path.read_text(encoding="utf-8"))
    trace["top_level_signals"] = [
        {"id": signal.id, "label": signal.readable_str()} for signal in signals
    ]
    trace["signal_tree"] = [_signal_tree(signal) for signal in signals]
    trace["simulation_actions"] = []
    trace["simulation_fills"] = []
    if actions_csv is not None:
        action_path = Path(actions_csv)
        actions = _simulation_actions_from_csv(action_path)
        _attach_simulation_records_to_trace(trace, actions)
        trace["simulation_actions_source"] = str(action_path)
        trace["simulation_actions"] = actions
        fills_path = _simulation_fills_path(fills_csv, action_path)
        if fills_path is not None:
            fills = _simulation_fills_from_csv(fills_path)
            _attach_simulation_records_to_trace(trace, fills)
            trace["simulation_fills_source"] = str(fills_path)
            trace["simulation_fills"] = fills
    elif fills_csv is not None:
        fills_path = Path(fills_csv)
        fills = _simulation_fills_from_csv(fills_path)
        _attach_simulation_records_to_trace(trace, fills)
        trace["simulation_fills_source"] = str(fills_path)
        trace["simulation_fills"] = fills
    trace_path.write_text(f"{json.dumps(trace, indent=2)}\n", encoding="utf-8")


def _simulation_fills_path(
    fills_csv: str | Path | None,
    actions_csv: Path,
) -> Path | None:
    if fills_csv is not None:
        return Path(fills_csv)
    responses_sibling = actions_csv.with_name("responses.csv")
    if responses_sibling.is_file():
        return responses_sibling
    fills_sibling = actions_csv.with_name("fills.csv")
    return fills_sibling if fills_sibling.is_file() else None


def _simulation_actions_from_csv(path: Path) -> list[JsonObject]:
    with path.open(newline="", encoding="utf-8") as handle:
        reader = csv.DictReader(handle)
        fieldnames = set(reader.fieldnames or [])
        missing = sorted(_SIMULATION_ACTION_REQUIRED_COLUMNS - fieldnames)
        if missing:
            missing_text = ", ".join(missing)
            raise ValueError(f"simulation actions CSV missing columns: {missing_text}")

        actions: list[JsonObject] = []
        for row_number, row in enumerate(reader, start=2):
            if not any(
                (value or "").strip()
                for value in row.values()
                if value is not None
            ):
                continue
            timestamp_ns = _parse_simulation_action_timestamp(
                row.get("timestamp"),
                path=path,
                row_number=row_number,
            )
            action: JsonObject = {
                "record_index": len(actions),
                "timestamp_ns": timestamp_ns,
                "timestamp": _format_timestamp_ns(timestamp_ns),
            }
            for column, raw_value in row.items():
                if column is None or column == "timestamp":
                    continue
                action[column] = _parse_simulation_action_value(
                    column,
                    raw_value,
                    path=path,
                    row_number=row_number,
                )
            actions.append(action)
    return actions


def _simulation_fills_from_csv(path: Path) -> list[JsonObject]:
    with path.open(newline="", encoding="utf-8") as handle:
        reader = csv.DictReader(handle)
        fieldnames = set(reader.fieldnames or [])
        missing = sorted(_SIMULATION_FILL_REQUIRED_COLUMNS - fieldnames)
        if missing:
            missing_text = ", ".join(missing)
            raise ValueError(f"simulation fills CSV missing columns: {missing_text}")

        fills: list[JsonObject] = []
        for row_number, row in enumerate(reader, start=2):
            if not any(
                (value or "").strip()
                for value in row.values()
                if value is not None
            ):
                continue
            response_type = (row.get("response_type") or "").strip()
            if response_type and response_type != "fill":
                continue
            timestamp_ns = _parse_simulation_action_timestamp(
                row.get("timestamp"),
                path=path,
                row_number=row_number,
            )
            fill: JsonObject = {
                "record_index": len(fills),
                "timestamp_ns": timestamp_ns,
                "timestamp": _format_timestamp_ns(timestamp_ns),
            }
            for column, raw_value in row.items():
                if column is None or column == "timestamp":
                    continue
                fill[column] = _parse_simulation_fill_value(
                    column,
                    raw_value,
                    path=path,
                    row_number=row_number,
                )
            fills.append(fill)
    return fills


def _parse_simulation_action_timestamp(
    raw_value: str | None,
    *,
    path: Path,
    row_number: int,
) -> int:
    raw = (raw_value or "").strip()
    if not raw:
        raise ValueError(f"{path}:{row_number}: simulation action timestamp is required")
    try:
        return int(raw)
    except ValueError as exc:
        raise ValueError(
            f"{path}:{row_number}: invalid simulation action timestamp {raw!r}"
        ) from exc


def _parse_simulation_action_value(
    column: str,
    raw_value: str | None,
    *,
    path: Path,
    row_number: int,
) -> str | int | float | bool | None:
    raw = (raw_value or "").strip()
    if raw == "":
        return None
    if column in _SIMULATION_ACTION_NUMERIC_COLUMNS:
        try:
            return float(raw)
        except ValueError as exc:
            raise ValueError(
                f"{path}:{row_number}: invalid {column} value {raw!r}"
            ) from exc
    if column in _SIMULATION_ACTION_BOOL_COLUMNS:
        lowered = raw.lower()
        if lowered == "true":
            return True
        if lowered == "false":
            return False
        raise ValueError(f"{path}:{row_number}: invalid {column} value {raw!r}")
    return raw


def _parse_simulation_fill_value(
    column: str,
    raw_value: str | None,
    *,
    path: Path,
    row_number: int,
) -> str | int | float | bool | None:
    raw = (raw_value or "").strip()
    if raw == "":
        return None
    if column in _SIMULATION_FILL_NUMERIC_COLUMNS:
        try:
            return float(raw)
        except ValueError as exc:
            raise ValueError(
                f"{path}:{row_number}: invalid {column} value {raw!r}"
            ) from exc
    if column in _SIMULATION_FILL_BOOL_COLUMNS:
        lowered = raw.lower()
        if lowered == "true":
            return True
        if lowered == "false":
            return False
        raise ValueError(f"{path}:{row_number}: invalid {column} value {raw!r}")
    return raw


def _format_timestamp_ns(timestamp_ns: int) -> str:
    seconds, nanoseconds = divmod(timestamp_ns, 1_000_000_000)
    timestamp = datetime.fromtimestamp(seconds, tz=timezone.utc)
    return f"{timestamp:%Y-%m-%dT%H:%M:%S}.{nanoseconds:09d}Z"


def _attach_simulation_records_to_trace(
    trace: JsonObject,
    records: list[JsonObject],
) -> None:
    eop_entries = _end_of_packet_entries(trace)
    if not eop_entries:
        for record in records:
            record["frame_index"] = None
            record["packet_index"] = None
        return

    timestamps = [entry[0] for entry in eop_entries]
    start_ns, end_ns = _trace_timestamp_bounds(trace, timestamps)
    for record in records:
        record["frame_index"] = None
        record["packet_index"] = None
        timestamp_ns = record.get("timestamp_ns")
        if not isinstance(timestamp_ns, int):
            continue
        if timestamp_ns < start_ns or timestamp_ns > end_ns:
            continue
        _, frame_index, packet_index = _nearest_eop_entry(
            timestamp_ns,
            eop_entries,
            timestamps,
        )
        record["frame_index"] = frame_index
        record["packet_index"] = packet_index


def _end_of_packet_entries(trace: JsonObject) -> list[tuple[int, int, int | None]]:
    frames = trace.get("frames")
    if not isinstance(frames, list):
        return []
    entries: list[tuple[int, int, int | None]] = []
    for fallback_index, frame in enumerate(frames):
        if not isinstance(frame, dict) or frame.get("kind") != "end_of_packet":
            continue
        timestamp_ns = frame.get("timestamp_ns")
        if not isinstance(timestamp_ns, int):
            continue
        frame_index = frame.get("index")
        if not isinstance(frame_index, int):
            frame_index = fallback_index
        packet_index = frame.get("packet_index")
        entries.append(
            (
                timestamp_ns,
                frame_index,
                packet_index if isinstance(packet_index, int) else None,
            )
        )
    entries.sort(key=lambda entry: entry[0])
    return entries


def _trace_timestamp_bounds(
    trace: JsonObject,
    eop_timestamps: Sequence[int],
) -> tuple[int, int]:
    start_ns = trace.get("start_ns")
    end_ns = trace.get("end_ns")
    start = start_ns if isinstance(start_ns, int) else eop_timestamps[0]
    end = end_ns if isinstance(end_ns, int) else eop_timestamps[-1]
    return start, end


def _nearest_eop_entry(
    timestamp_ns: int,
    entries: Sequence[tuple[int, int, int | None]],
    timestamps: Sequence[int],
) -> tuple[int, int, int | None]:
    position = bisect_left(timestamps, timestamp_ns)
    if position <= 0:
        return entries[0]
    if position >= len(entries):
        return entries[-1]
    before = entries[position - 1]
    after = entries[position]
    return (
        before
        if timestamp_ns - before[0] <= after[0] - timestamp_ns
        else after
    )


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
  --bid: #2563eb;
  --ask: #b42318;
  --accent: #315c96;
  --accent-soft: #e8f0fb;
  --action-submit: #7c3aed;
  --action-cancel: #b45309;
  --action-ioc-submit: #0e7490;
  --fill: #9333ea;
  --event-bid: #2563eb;
  --event-bid-soft: rgba(37, 99, 235, 0.12);
  --event-bid-muted: rgba(37, 99, 235, 0.56);
  --event-bid-muted-soft: rgba(37, 99, 235, 0.07);
  --event-ask: #dc2626;
  --event-ask-soft: rgba(220, 38, 38, 0.12);
  --event-ask-muted: rgba(220, 38, 38, 0.56);
  --event-ask-muted-soft: rgba(220, 38, 38, 0.07);
  --event-fill-buy: #16a34a;
  --event-fill-buy-soft: rgba(22, 163, 74, 0.12);
  --event-fill-sell: #9333ea;
  --event-fill-sell-soft: rgba(147, 51, 234, 0.12);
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
  --selected-update-bg: #fff9df;
  --selected-update-line: #d7b85b;
  --selected-update-shadow: rgba(215, 184, 91, 0.16);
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
  --bid: #93c5fd;
  --ask: #fca5a5;
  --accent: #93c5fd;
  --accent-soft: #1e3a5f;
  --action-submit: #c4b5fd;
  --action-cancel: #fbbf24;
  --action-ioc-submit: #67e8f9;
  --fill: #c084fc;
  --event-bid: #60a5fa;
  --event-bid-soft: rgba(96, 165, 250, 0.16);
  --event-bid-muted: rgba(96, 165, 250, 0.58);
  --event-bid-muted-soft: rgba(96, 165, 250, 0.09);
  --event-ask: #f87171;
  --event-ask-soft: rgba(248, 113, 113, 0.16);
  --event-ask-muted: rgba(248, 113, 113, 0.58);
  --event-ask-muted-soft: rgba(248, 113, 113, 0.09);
  --event-fill-buy: #4ade80;
  --event-fill-buy-soft: rgba(74, 222, 128, 0.14);
  --event-fill-sell: #c084fc;
  --event-fill-sell-soft: rgba(192, 132, 252, 0.15);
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
  --selected-update-bg: #2f2a1a;
  --selected-update-line: #a98b2e;
  --selected-update-shadow: rgba(169, 139, 46, 0.16);
  --updating-bg: #3b3112;
  --updating-line: #a88722;
  --updating-shadow: rgba(168, 135, 34, 0.24);
}}
* {{ box-sizing: border-box; }}
body {{
  margin: 0;
  background: var(--bg);
  color: var(--text);
  display: flex;
  flex-direction: column;
  font: 13px/1.4 ui-sans-serif, system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
  height: 100vh;
  overflow: hidden;
}}
header {{
  flex: 0 0 auto;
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
  flex-wrap: wrap;
  margin-top: 6px;
}}
.frame-timestamp {{
  background: var(--signal-key-bg);
  border: 1px solid var(--signal-key-line);
  border-radius: 6px;
  color: var(--text);
  display: inline-flex;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 16px;
  font-weight: 650;
  line-height: 1.25;
  max-width: 100%;
  overflow-wrap: anywhere;
  padding: 5px 8px;
  white-space: normal;
}}
main {{
  flex: 1 1 auto;
  display: grid;
  grid-template-columns: minmax(320px, max-content) minmax(520px, 1fr);
  gap: 12px;
  min-height: 0;
  overflow: hidden;
  padding: 12px;
  align-items: stretch;
}}
section {{
  background: var(--panel);
  border: 1px solid var(--line);
  border-radius: 8px;
  min-width: 0;
}}
section[hidden] {{ display: none; }}
.order-books {{
  display: grid;
  grid-auto-flow: column;
  grid-auto-columns: max-content;
  gap: 12px;
  align-items: flex-start;
  min-height: 0;
  overflow: auto;
  max-width: min(48vw, calc(100vw - 24px));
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
.strategy-position {{
  background: var(--signal-key-bg);
  border: 1px solid var(--signal-key-line);
  border-radius: 999px;
  color: var(--text);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 11px;
  font-weight: 700;
  margin-left: auto;
  padding: 2px 7px;
  white-space: nowrap;
}}
.strategy-position[hidden] {{ display: none; }}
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
.action-marker {{
  position: absolute;
  left: 0;
  right: 0;
  border-top: 2px dashed var(--action-color);
}}
.action-marker-label {{
  background: var(--panel);
  border: 1px solid var(--line);
  border-radius: 4px;
  color: var(--text);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 10px;
  line-height: 1.2;
  max-width: calc(100% - 8px);
  overflow: hidden;
  padding: 1px 4px;
  position: absolute;
  right: 4px;
  text-overflow: ellipsis;
  top: 0;
  transform: translateY(-50%);
  white-space: nowrap;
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
.book-col-orders {{ width: var(--book-order-width, 10ch); }}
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
.orders-cell {{
  min-width: var(--book-order-width, 10ch);
  text-align: center;
  vertical-align: middle;
}}
.order-stack {{
  align-items: center;
  display: inline-flex;
  flex-direction: column;
  gap: 2px;
}}
.order-size-box,
.order-fill-box {{
  border: 1px solid var(--order-color);
  border-radius: 4px;
  color: var(--order-color);
  display: inline-block;
  font-size: 10px;
  font-weight: 700;
  line-height: 1.15;
  min-width: 32px;
  padding: 1px 4px;
  text-align: center;
}}
.order-fill-box {{
  background: color-mix(in srgb, var(--order-color) 12%, transparent);
}}
.quantity-value {{
  display: inline-grid;
  grid-template-columns:
    var(--book-qty-int-width, auto)
    var(--book-qty-dot-width, 0ch)
    var(--book-qty-frac-width, 0ch);
  justify-content: end;
  width: var(--book-qty-width, auto);
}}
.quantity-int {{ text-align: right; }}
.quantity-dot {{ text-align: center; }}
.quantity-dot.empty {{ visibility: hidden; }}
.quantity-frac {{ text-align: left; }}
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
.market-update-list {{
  display: grid;
  gap: 8px;
}}
.market-update-row {{
  background: var(--row-bg);
  border: 1px solid var(--soft-line);
  border-radius: 6px;
  color: var(--text);
  cursor: pointer;
  display: grid;
  font-size: 11px;
  gap: 4px;
  height: auto;
  padding: 6px;
  text-align: left;
  width: 100%;
}}
.market-update-row:hover {{
  border-color: var(--accent);
  background: var(--accent-soft);
}}
.market-update-row.selected {{
  background: var(--selected-update-bg);
  border-color: var(--selected-update-line);
  box-shadow: 0 0 0 2px var(--selected-update-shadow) inset;
}}
.market-update-row-header {{
  align-items: center;
  display: flex;
  gap: 7px;
  min-width: 0;
}}
.market-update-row-title {{
  font-weight: 650;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}}
.market-update-detail {{
  background: color-mix(in srgb, var(--panel) 78%, transparent);
  border-top: 1px solid var(--soft-line);
  padding-top: 4px;
}}
.market-update-detail .update-grid {{
  font-size: 10px;
  line-height: 1.3;
}}
.market-update-empty {{
  color: var(--muted);
  padding: 8px 0;
}}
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
  cursor: crosshair;
  display: block;
  height: 238px;
  touch-action: none;
  width: 100%;
}}
.timeline-overview-bg {{ cursor: pointer; }}
.timeline-overview-window {{ cursor: grab; }}
.timeline-overview-handle {{ cursor: ew-resize; }}
.timeline-empty {{
  color: var(--muted);
  padding: 10px 0;
}}
.action-list {{
  display: grid;
  gap: 6px;
}}
.action-row {{
  align-items: center;
  background: var(--row-bg);
  border: 1px solid var(--soft-line);
  border-radius: 6px;
  display: grid;
  gap: 8px;
  grid-template-columns: auto minmax(0, 1fr) auto;
  padding: 6px 8px;
}}
.action-badge {{
  background: var(--panel);
  border: 1px solid var(--line);
  border-radius: 999px;
  font-size: 11px;
  font-weight: 700;
  padding: 2px 7px;
  text-transform: uppercase;
}}
.action-badge.submit {{ color: var(--action-submit); }}
.action-badge.cancel {{ color: var(--action-cancel); }}
.action-badge.ioc_submit {{ color: var(--action-ioc-submit); }}
.action-badge.fill {{ color: var(--fill); }}
.action-badge.bid.submit,
.action-badge.bid.ioc_submit {{
  background: var(--event-bid-soft);
  border-color: var(--event-bid);
  color: var(--event-bid);
}}
.action-badge.bid.cancel {{
  background: var(--event-bid-muted-soft);
  border-color: var(--event-bid-muted);
  color: var(--event-bid-muted);
}}
.action-badge.ask.submit,
.action-badge.ask.ioc_submit {{
  background: var(--event-ask-soft);
  border-color: var(--event-ask);
  color: var(--event-ask);
}}
.action-badge.ask.cancel {{
  background: var(--event-ask-muted-soft);
  border-color: var(--event-ask-muted);
  color: var(--event-ask-muted);
}}
.action-badge.buy.fill {{
  background: var(--event-fill-buy-soft);
  border-color: var(--event-fill-buy);
  color: var(--event-fill-buy);
}}
.action-badge.sell.fill {{
  background: var(--event-fill-sell-soft);
  border-color: var(--event-fill-sell);
  color: var(--event-fill-sell);
}}
.action-main {{
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}}
.action-meta {{
  color: var(--muted);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 11px;
  white-space: nowrap;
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
.everything-pane {{
  display: grid;
  gap: 12px;
  grid-template-rows: auto minmax(0, 1fr);
  min-height: 0;
  min-width: 0;
}}
.everything-else-1 {{
  display: grid;
  gap: 12px;
  grid-template-columns: minmax(260px, 1fr) minmax(380px, 2fr);
  min-height: 0;
  min-width: 0;
}}
.everything-else-2 {{
  display: grid;
  gap: 12px;
  grid-template-rows: auto minmax(0, 1fr);
  min-height: 0;
  min-width: 0;
  overflow-y: auto;
  padding-right: 2px;
}}
.timeline-panel,
.update-panel,
.actions-panel,
.signals-panel {{
  min-height: 0;
}}
.update-panel {{
  display: flex;
  flex-direction: column;
  overflow: hidden;
}}
.update-panel > .content {{
  flex: 1 1 auto;
  min-height: 0;
  overflow-y: auto;
}}
.signals-panel .content {{
  min-height: 76px;
}}
.section-heading {{
  align-items: center;
  display: inline-flex;
  flex-wrap: wrap;
  gap: 8px;
  min-width: 0;
}}
.section-meta {{
  color: var(--muted);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 11px;
  font-weight: 500;
  overflow-wrap: anywhere;
}}
.pill {{
  border: 1px solid var(--line);
  border-radius: 999px;
  padding: 2px 7px;
  color: var(--muted);
  font-size: 11px;
}}
.page-footer {{
  color: var(--muted);
  flex: 0 0 auto;
  font-size: 12px;
  padding: 0 24px 18px;
  text-align: center;
}}
.run-range {{
  margin-top: 6px;
  overflow-wrap: anywhere;
  white-space: normal;
}}
pre {{
  margin: 0;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  font: 12px/1.4 ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
}}
@media (max-width: 1180px) {{
  body {{ height: auto; overflow: auto; }}
  header {{ align-items: flex-start; flex-direction: column; }}
  main {{ grid-template-columns: 1fr; overflow: visible; }}
  .order-books {{ max-width: calc(100vw - 24px); overflow: auto; }}
  .everything-pane,
  .everything-else-1,
  .everything-else-2 {{ grid-template-columns: 1fr; max-height: none; overflow: visible; padding-right: 0; }}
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
    <div class="status frame-meta"><span class="frame-timestamp" id="frame-title"></span><span class="pill" id="frame-kind"></span></div>
    <div class="book-controls global-book-controls">
      <label class="toggle"><input id="hide-empty-levels" type="checkbox">Hide empty levels</label>
    </div>
  </div>
  <div class="header-actions">
    <div class="packet-navigator" aria-label="Packet navigation">
      <div class="toolbar">
        <div class="nav-stack">
          <button class="packet-jump" id="prev-eop" title="Previous packet">&laquo;</button>
          <button class="update-step" id="prev-update" title="Previous MarketUpdate in packet">&uarr;</button>
        </div>
        <span class="status progress" id="position"></span>
        <div class="nav-stack">
          <button class="packet-jump" id="next-eop" title="Next packet">&raquo;</button>
          <button class="update-step" id="next-update" title="Next MarketUpdate in packet">&darr;</button>
        </div>
      </div>
    </div>
    <label class="theme-toggle" title="Toggle dark mode"><input id="dark-mode-toggle" type="checkbox" aria-label="Toggle dark mode"><span class="moon-icon" aria-hidden="true"></span></label>
  </div>
</header>
<main>
  <div class="order-books" id="order-books"></div>
  <div class="everything-pane">
    <section class="timeline-panel collapsible-panel" data-panel="timeline">
      <div class="section-title" onclick="togglePanel('timeline')"><span>Timeline</span><button class="collapse-toggle" type="button" aria-expanded="true" title="Collapse Timeline">-</button></div>
      <div class="content"><div id="timeline"></div></div>
    </section>
    <div class="everything-else-1">
      <section class="update-panel collapsible-panel" data-panel="update">
        <div class="section-title" onclick="togglePanel('update')"><span class="section-heading"><span>MarketUpdates</span><span class="section-meta" id="market-updates-timestamp"></span></span><button class="collapse-toggle" type="button" aria-expanded="true" title="Collapse MarketUpdates">-</button></div>
        <div class="content"><div id="update"></div></div>
      </section>
      <div class="everything-else-2">
        <section class="actions-panel collapsible-panel" data-panel="actions" hidden>
          <div class="section-title" onclick="togglePanel('actions')"><span>Simulation Events</span><button class="collapse-toggle" type="button" aria-expanded="true" title="Collapse Actions">-</button></div>
          <div class="content"><div id="actions"></div></div>
        </section>
        <section class="signals-panel collapsible-panel" data-panel="signals">
          <div class="section-title" onclick="togglePanel('signals')"><span>Signals</span><button class="collapse-toggle" type="button" aria-expanded="true" title="Collapse Signals">-</button></div>
          <div class="content">
            <div class="signals" id="signals"></div>
            <div class="signal-note"><span class="changed-swatch"></span>Blue signal rows changed on this packet.</div>
          </div>
        </section>
      </div>
    </div>
  </div>
</main>
<footer class="page-footer">
  <div class="keyboard-hint">Use left/right arrows to move between packets; up/down arrows move within the current packet.</div>
  <div class="status run-range" id="range"></div>
</footer>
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
let timelineDrag = null;
let timelineSuppressClick = false;
let timelineResizeTimer = null;
let timelineResizeObserver = null;
let timelineSvgWidth = 720;
const PRICE_SCALE = 100000000;
const DENSE_LEVEL_LIMIT = 50;
const ALIGNED_BOOK_MIDPOINT_TOLERANCE = 0.05;
const TIMELINE_WIDTH_FALLBACK = 720;
const TIMELINE_MIN_WIDTH = 320;
const TIMELINE_HEIGHT = 238;
const TIMELINE_PAD = {{ left: 8, right: 8, top: 10, bottom: 44 }};
const TIMELINE_OVERVIEW_TOP = 202;
const TIMELINE_OVERVIEW_HEIGHT = 28;
const TIMELINE_OVERVIEW_HANDLE_WIDTH = 8;
const TIMELINE_DRAG_THRESHOLD_PX = 3;
const TIMELINE_MIN_SPAN = 8;
const TIMELINE_ZOOM_IN_FACTOR = 0.9;
const TIMELINE_ZOOM_OUT_FACTOR = 1.12;
const TIMELINE_BID_COLOR = "#2563eb";
const TIMELINE_ASK_COLOR = "#b42318";
const TIMELINE_VALUATION_COLOR = "#0f766e";
const TIMELINE_ACTION_SUBMIT_COLOR = "#7c3aed";
const TIMELINE_ACTION_CANCEL_COLOR = "#b45309";
const TIMELINE_ACTION_IOC_SUBMIT_COLOR = "#0e7490";
const TIMELINE_FILL_COLOR = "#9333ea";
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

function marketUpdateFrameEntriesInPacket(packetIndex) {{
  return trace.frames
    .map((frame, frameIndex) => ({{ frame, frameIndex }}))
    .filter(entry => entry.frame.packet_index === packetIndex && (
      entry.frame.kind === "market_update" || entry.frame.kind === "end_of_packet"
    ));
}}

function marketUpdateFrameInCurrentPacket(dir) {{
  const packetIndex = trace.frames[index].packet_index;
  const entries = marketUpdateFrameEntriesInPacket(packetIndex);
  if (!entries.length) return index;
  const currentPosition = entries.findIndex(entry => entry.frameIndex === index);
  const nextPosition = currentPosition >= 0
    ? currentPosition + dir
    : dir < 0 ? entries.length - 1 : 0;
  if (nextPosition < 0 || nextPosition >= entries.length) return index;
  return entries[nextPosition].frameIndex;
}}

function hasUpdateInCurrentPacket(dir) {{
  const packetIndex = trace.frames[index].packet_index;
  const entries = marketUpdateFrameEntriesInPacket(packetIndex);
  if (!entries.length) return false;
  const currentPosition = entries.findIndex(entry => entry.frameIndex === index);
  if (currentPosition < 0) return true;
  const nextPosition = currentPosition + dir;
  return nextPosition >= 0 && nextPosition < entries.length;
}}

function hasPacket(dir) {{
  const target = packetPosition(trace.frames[index]) + dir;
  return target >= 0 && target <= lastPacketPosition();
}}

function moveUpdateInPacket(dir) {{
  index = marketUpdateFrameInCurrentPacket(dir);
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

function frameIndexForTimestamp(timestampNs) {{
  if (!Number.isFinite(timestampNs)) return defaultFrameIndex();
  let bestIndex = -1;
  let bestDistance = Infinity;
  for (let frameIndex = 0; frameIndex < trace.frames.length; frameIndex++) {{
    const frame = trace.frames[frameIndex];
    if (frame.timestamp_ns === null || frame.timestamp_ns === undefined) continue;
    const distance = Math.abs(Number(frame.timestamp_ns) - timestampNs);
    if (distance < bestDistance || (
      distance === bestDistance &&
      frame.kind === "end_of_packet" &&
      trace.frames[bestIndex]?.timestamp_ns === frame.timestamp_ns
    )) {{
      bestDistance = distance;
      bestIndex = frameIndex;
    }}
  }}
  return bestIndex >= 0 ? bestIndex : defaultFrameIndex();
}}

function frameIndexFromUrl() {{
  const params = new URLSearchParams(window.location.search);
  if (params.has("ts")) {{
    const timestampNs = Number(params.get("ts"));
    if (Number.isFinite(timestampNs)) return frameIndexForTimestamp(timestampNs);
  }}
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
  url.searchParams.delete("ts");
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

function quantityDecimalPlaces(value) {{
  if (!Number.isFinite(value)) return 0;
  const tolerance = Math.max(1e-9, Math.abs(value) * 1e-12);
  for (let decimals = 0; decimals <= 12; decimals++) {{
    const rounded = Number(value.toFixed(decimals));
    if (Math.abs(value - rounded) <= tolerance) return decimals;
  }}
  return Math.min(12, decimalPlaces(value));
}}

function formatBookNumber(value, decimals) {{
  if (value === undefined || value === null || !Number.isFinite(value)) return "";
  return Number(value).toFixed(decimals);
}}

function formatBookQuantity(value, decimals) {{
  const shown = formatBookNumber(value, decimals);
  const trimmed = shown.includes(".") ? shown.replace(/[.]?0+$/, "") : shown;
  return trimmed === "" && Number(value) === 0 ? "0" : trimmed;
}}

function bookQuantityParts(value, decimals) {{
  const shown = formatBookQuantity(value, decimals);
  const [integer, fraction = ""] = shown.split(".");
  return {{ integer, fraction, hasDecimal: shown.includes(".") }};
}}

function updateBookStats(stats, value, kind) {{
  if (!Number.isFinite(value)) return;
  const decimalKey = kind === "price" ? "priceDecimals" : "quantityDecimals";
  const valuesKey = kind === "price" ? "priceValues" : "quantityValues";
  const decimals = kind === "price" ? decimalPlaces(value) : quantityDecimalPlaces(value);
  stats[decimalKey] = Math.max(stats[decimalKey], decimals);
  stats[valuesKey].push(value);
}}

function emptyBookStats(instrument) {{
  return {{
    instrument,
    priceDecimals: 0,
    quantityDecimals: 0,
    priceValues: [],
    quantityValues: [],
    quantityIntegerWidthCh: 0,
    quantityFractionWidthCh: 0,
    priceWidthCh: "Price".length,
    quantityWidthCh: "Qty".length,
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
    const parts = bookQuantityParts(value, stats.quantityDecimals);
    stats.quantityIntegerWidthCh = Math.max(stats.quantityIntegerWidthCh, parts.integer.length);
    stats.quantityFractionWidthCh = Math.max(stats.quantityFractionWidthCh, parts.fraction.length);
  }}
  const quantityDotWidthCh = stats.quantityFractionWidthCh > 0 ? 1 : 0;
  const quantityNumberWidthCh = stats.quantityIntegerWidthCh + quantityDotWidthCh + stats.quantityFractionWidthCh;
  stats.quantityWidthCh = Math.max(stats.quantityWidthCh, quantityNumberWidthCh);
  stats.quantityWidthCh = Math.max(stats.quantityWidthCh, "Qty".length);
  stats.priceWidthCh = Math.max(stats.priceWidthCh, "Price".length);
  stats.panelWidthCh = stats.quantityWidthCh + stats.priceWidthCh + 4;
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

function bookPanelStyle(meta, hasOrderColumn = false) {{
  const orderWidthCh = hasOrderColumn ? Math.max(10, "Orders".length) : 0;
  const panelWidthCh = meta.panelWidthCh + (hasOrderColumn ? orderWidthCh + 2 : 0);
  return [
    `--book-qty-width:${{meta.quantityWidthCh}}ch`,
    `--book-qty-int-width:${{meta.quantityIntegerWidthCh}}ch`,
    `--book-qty-dot-width:${{meta.quantityFractionWidthCh > 0 ? 1 : 0}}ch`,
    `--book-qty-frac-width:${{meta.quantityFractionWidthCh}}ch`,
    `--book-price-width:${{meta.priceWidthCh}}ch`,
    `--book-order-width:${{orderWidthCh}}ch`,
    `--book-panel-width:${{panelWidthCh}}ch`,
  ].join(";");
}}

function quantityCell(value, cls, meta) {{
  if (value === undefined || value === null || !Number.isFinite(value)) {{
    return `<td class="${{cls}} quantity"></td>`;
  }}
  const parts = bookQuantityParts(value, meta.quantityDecimals);
  const dotClass = parts.hasDecimal ? "quantity-dot" : "quantity-dot empty";
  return `<td class="${{cls}} quantity"><span class="quantity-value"><span class="quantity-int">${{parts.integer}}</span><span class="${{dotClass}}">.</span><span class="quantity-frac">${{parts.fraction}}</span></span></td>`;
}}

function bookQuantityCell(bidQuantity, askQuantity, meta, impliedSide = "") {{
  if (askQuantity !== undefined && askQuantity !== null && Number.isFinite(askQuantity)) {{
    return quantityCell(askQuantity, "ask", meta);
  }}
  if (bidQuantity !== undefined && bidQuantity !== null && Number.isFinite(bidQuantity)) {{
    return quantityCell(bidQuantity, "bid", meta);
  }}
  return `<td class="${{impliedSide}} quantity"></td>`;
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

function bookRow(bidQuantity, price, askQuantity, meta, rowClass = "", priceKey = null, impliedSide = "", orderCellsByPrice = null) {{
  const attrs = priceKey === null ? "" : ` data-price-int="${{priceKey}}"`;
  const priceClass = priceCellClass(bidQuantity, askQuantity, impliedSide);
  return `<tr class="${{rowClass}}"${{attrs}}>${{bookQuantityCell(bidQuantity, askQuantity, meta, impliedSide)}}${{cell(price, priceClass, meta.priceDecimals)}}${{orderBookCell(priceKey, orderCellsByPrice)}}</tr>`;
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

function orderPriceKeys(orderCellsByPrice) {{
  return orderCellsByPrice ? Array.from(orderCellsByPrice.keys()) : [];
}}

function bookMarketPriceKeys(book) {{
  return [...book.bids, ...book.asks]
    .map(level => priceInt(level.price))
    .filter(value => value !== null);
}}

function inferredBookStep(book, extraPrices = []) {{
  const prices = [...bookMarketPriceKeys(book), ...extraPrices]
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

function sharedAlignedBookStep(books, orderCellsByInstrument = new Map()) {{
  const steps = [];
  for (const book of books) {{
    const bookStep = inferredBookStep(book, orderPriceKeys(orderCellsByInstrument.get(book.instrument || "")));
    if (bookStep <= 0) return null;
    steps.push(bookStep);
  }}
  if (!steps.length) return null;
  return steps.every(step => step === steps[0]) ? steps[0] : null;
}}

function expandWindowForPrices(window, forcePrices, step) {{
  if (!forcePrices.length || step <= 0) return window;
  let top = window.top;
  let bottom = top - (window.rowCount - 1) * step;
  for (const price of forcePrices) {{
    if (!Number.isFinite(price)) continue;
    if (price > top) top = price;
    if (price < bottom) bottom = price;
  }}
  return {{
    ...window,
    top,
    rowCount: Math.floor((top - bottom) / step) + 1,
  }};
}}

function alignedBookLayout(books, orderCellsByInstrument = new Map()) {{
  if (hideEmptyLevels || books.length < 2) return null;
  const midpoints = books.map(bookMidpointInt);
  if (midpoints.some(value => value === null) || !closeBookMidpoints(midpoints)) return null;
  const step = sharedAlignedBookStep(books, orderCellsByInstrument);
  if (step === null) return null;

  const allPrices = [];
  const forcePrices = [];
  for (const book of books) {{
    allPrices.push(...bookMarketPriceKeys(book));
    const bookOrderPrices = orderPriceKeys(orderCellsByInstrument.get(book.instrument || ""));
    allPrices.push(...bookOrderPrices);
    forcePrices.push(...bookOrderPrices);
  }}
  if (!allPrices.length) return null;

  const lowestGrid = floorToStep(Math.min(...allPrices), step);
  const highestGrid = ceilToStep(Math.max(...allPrices), step);
  const maxRows = Math.floor((highestGrid - lowestGrid) / step) + 1;
  const rowCount = Math.min(DENSE_LEVEL_LIMIT, maxRows);
  const averageMidpoint = midpoints.reduce((sum, value) => sum + value, 0) / midpoints.length;
  const center = Math.round(averageMidpoint / step) * step;
  const desiredTop = center + Math.floor((rowCount - 1) / 2) * step;
  const minTop = lowestGrid + (rowCount - 1) * step;
  const maxTop = highestGrid;
  return expandWindowForPrices({{
    step,
    top: Math.min(Math.max(desiredTop, minTop), maxTop),
    rowCount,
    midpoint: center,
  }}, forcePrices, step);
}}

function denseBookAnchorPrice(bestBid, bestAsk, highest, lowest) {{
  if (bestBid !== null && bestAsk !== null) return Math.round((bestBid + bestAsk) / 2);
  if (bestBid !== null) return bestBid;
  if (bestAsk !== null) return bestAsk;
  return Math.round((highest + lowest) / 2);
}}

function denseBookWindow(prices, step, bestBid, bestAsk, forcePrices = []) {{
  const highest = Math.max(...prices);
  const lowest = Math.min(...prices);
  const maxRows = Math.floor((highest - lowest) / step) + 1;
  const rowCount = Math.min(DENSE_LEVEL_LIMIT, maxRows);
  const midpoint = denseBookAnchorPrice(bestBid, bestAsk, highest, lowest);
  const centerOffset = Math.round((highest - midpoint) / step);
  const maxStartOffset = Math.max(0, maxRows - rowCount);
  const startOffset = Math.min(
    Math.max(0, centerOffset - Math.floor((rowCount - 1) / 2)),
    maxStartOffset,
  );
  return expandWindowForPrices({{
    top: highest - startOffset * step,
    rowCount,
  }}, forcePrices, step);
}}

function renderCompactBook(book, meta, orderCellsByPrice = null) {{
  const depth = Math.max(book.bids.length, book.asks.length, trace.book_depth || 0);
  const asks = compactSideRows(book, "ask", depth, meta, orderCellsByPrice);
  const bids = compactSideRows(book, "bid", depth, meta, orderCellsByPrice, asks.length ? "book-bid-start" : "");
  return [...asks, ...bids];
}}

function orderSideForCompactRow(entries, priceKey, bestBid, bestAsk) {{
  if (entries.some(entry => String(entry.side || "").toLowerCase() === "sell")) return "ask";
  if (entries.some(entry => String(entry.side || "").toLowerCase() === "ask")) return "ask";
  if (entries.some(entry => String(entry.side || "").toLowerCase() === "buy")) return "bid";
  if (entries.some(entry => String(entry.side || "").toLowerCase() === "bid")) return "bid";
  if (bestAsk !== null && priceKey >= bestAsk) return "ask";
  if (bestBid !== null && priceKey <= bestBid) return "bid";
  return "bid";
}}

function compactSideRows(book, side, depth, meta, orderCellsByPrice = null, firstRowClass = "") {{
  const levels = sideMap((side === "ask" ? book.asks : book.bids).slice(0, depth));
  const bestBid = book.best_bid ? priceInt(book.best_bid.price) : maxMapKey(sideMap(book.bids));
  const bestAsk = book.best_ask ? priceInt(book.best_ask.price) : minMapKey(sideMap(book.asks));
  if (orderCellsByPrice) {{
    for (const [priceKey, entries] of orderCellsByPrice.entries()) {{
      if (levels.has(priceKey)) continue;
      if (orderSideForCompactRow(entries, priceKey, bestBid, bestAsk) === side) {{
        levels.set(priceKey, null);
      }}
    }}
  }}
  return Array.from(levels.keys())
    .sort((a, b) => b - a)
    .map((priceKey, rowIndex) => {{
      const level = levels.get(priceKey);
      const quantity = level?.quantity ?? null;
      const rowClass = rowIndex === 0 ? firstRowClass : "";
      return side === "ask"
        ? bookRow(null, priceFromInt(priceKey), quantity, meta, rowClass, priceKey, "ask", orderCellsByPrice)
        : bookRow(quantity, priceFromInt(priceKey), null, meta, rowClass, priceKey, "bid", orderCellsByPrice);
    }});
}}

function renderDenseBook(book, meta, layout = null, orderCellsByPrice = null) {{
  const bidLevels = sideMap(book.bids);
  const askLevels = sideMap(book.asks);
  const orderPrices = orderPriceKeys(orderCellsByPrice);
  const prices = [...new Set([...bidLevels.keys(), ...askLevels.keys(), ...orderPrices])];
  if (!prices.length) return [];

  const step = layout?.step ?? inferredBookStep(book, orderPrices);
  const bestBid = book.best_bid ? priceInt(book.best_bid.price) : maxMapKey(bidLevels);
  const bestAsk = book.best_ask ? priceInt(book.best_ask.price) : minMapKey(askLevels);
  const {{ top, rowCount }} = layout ?? denseBookWindow(prices, step, bestBid, bestAsk, orderPrices);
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
    rows.push(bookRow(bid?.quantity ?? null, priceFromInt(price), ask?.quantity ?? null, meta, rowClass, price, side, orderCellsByPrice));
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
  const instrument = book.instrument || "";
  const hasOrderColumn = simulationHasOrdersForInstrument(instrument);
  const cls = ["order-book-panel", isUpdating ? "updating" : "", hasOrderColumn ? "has-orders" : ""].filter(Boolean).join(" ");
  const meta = bookMeta(book);
  const orderCol = hasOrderColumn ? `<col class="book-col-orders">` : "";
  const orderHeader = hasOrderColumn ? `<th>Orders</th>` : "";
  return `<section class="${{cls}}" data-book-index="${{bookIndex}}" data-instrument="${{escapeHtml(instrument)}}" style="${{bookPanelStyle(meta, hasOrderColumn)}}">
    <div class="section-title">
      <span class="pill book-instrument">${{escapeHtml(instrument)}}</span>
      <span class="strategy-position" data-strategy-position hidden title="Current strategy position"></span>
    </div>
    <div class="content book-scroll">
      <table>
        <colgroup><col class="book-col-qty"><col class="book-col-price">${{orderCol}}</colgroup>
        <thead><tr><th>Qty</th><th>Price</th>${{orderHeader}}</tr></thead>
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

function currentBookScrollTops() {{
  const scrollTops = new Map();
  if (hideEmptyLevels) return scrollTops;
  for (const panel of document.querySelectorAll(".order-book-panel")) {{
    const scroll = panel.querySelector(".book-scroll");
    if (scroll) scrollTops.set(panel.dataset.instrument || "", scroll.scrollTop);
  }}
  return scrollTops;
}}

function currentSharedBookScrollTop() {{
  if (hideEmptyLevels) return null;
  const scroll = document.querySelector(".order-book-panel .book-scroll");
  return scroll ? scroll.scrollTop : null;
}}

function clampScrollTop(scroll, scrollTop) {{
  const maxScrollTop = Math.max(0, scroll.scrollHeight - scroll.clientHeight);
  return Math.max(0, Math.min(scrollTop, maxScrollTop));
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

function restoreBookScrollOrCenter(book, panel, scrollTop = null) {{
  if (hideEmptyLevels) return;
  const scroll = panel.querySelector(".book-scroll");
  if (scroll && Number.isFinite(scrollTop)) {{
    requestAnimationFrame(() => {{
      scroll.scrollTop = clampScrollTop(scroll, scrollTop);
    }});
    return;
  }}
  centerBookAtMidpoint(book, panel);
}}

function centerAlignedBooks(layout) {{
  const firstPanel = document.querySelector(".order-book-panel");
  if (!firstPanel) return;
  const scrollTop = scrollTopForPrice(firstPanel, layout.midpoint);
  if (scrollTop === null) return;
  requestAnimationFrame(() => setSharedBookScrollTop(scrollTop));
}}

function restoreAlignedBookScrollOrCenter(layout, scrollTop = null) {{
  if (hideEmptyLevels) return;
  const scroll = document.querySelector(".order-book-panel .book-scroll");
  if (scroll && Number.isFinite(scrollTop)) {{
    requestAnimationFrame(() => setSharedBookScrollTop(clampScrollTop(scroll, scrollTop)));
    return;
  }}
  centerAlignedBooks(layout);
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

function finiteNumber(value) {{
  if (value === null || value === undefined || value === "") return null;
  const number = Number(value);
  return Number.isFinite(number) ? number : null;
}}

function signalPriceValue(snapshot) {{
  if (!snapshot || !snapshot.is_valid) return null;
  return finiteNumber(snapshot.value);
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

function simulationActions() {{
  return Array.isArray(trace?.simulation_actions) ? trace.simulation_actions : [];
}}

function simulationFills() {{
  return Array.isArray(trace?.simulation_fills) ? trace.simulation_fills : [];
}}

function simulationHasEvents() {{
  return simulationActions().length > 0 || simulationFills().length > 0;
}}

function simulationHasOrdersForInstrument(instrument) {{
  if (!instrument) return false;
  return simulationActions().some(action => action.instrument === instrument)
    || simulationFills().some(fill => fill.instrument === instrument);
}}

function actionTypeClass(action) {{
  return String(action?.action_type || "action").replace(/[^a-z0-9_-]/gi, "-");
}}

function actionSideClass(action) {{
  const side = String(action?.side || "").toLowerCase();
  if (side === "buy" || side === "bid") return "bid";
  if (side === "sell" || side === "ask") return "ask";
  return "";
}}

function fillSideClass(fill) {{
  const side = String(fill?.side || "").toLowerCase();
  if (side === "buy" || side === "bid") return "buy";
  if (side === "sell" || side === "ask") return "sell";
  return "";
}}

function actionBadgeClass(action) {{
  return ["action-badge", actionTypeClass(action), actionSideClass(action)].filter(Boolean).join(" ");
}}

function fillBadgeClass(fill) {{
  return ["action-badge", "fill", fillSideClass(fill)].filter(Boolean).join(" ");
}}

function displayActionType(action) {{
  return String(action?.action_type || "action").replaceAll("_", " ");
}}

function actionColor(action) {{
  const actionType = String(action?.action_type || "");
  if (actionType === "cancel") return TIMELINE_ACTION_CANCEL_COLOR;
  if (actionType === "ioc_submit") return TIMELINE_ACTION_IOC_SUBMIT_COLOR;
  return TIMELINE_ACTION_SUBMIT_COLOR;
}}

function sideColor(side) {{
  return String(side || "").toLowerCase() === "sell" ? TIMELINE_ASK_COLOR : TIMELINE_BID_COLOR;
}}

function actionsForPacketIndex(packetIndex) {{
  return simulationActions().filter(action => action.packet_index === packetIndex);
}}

function actionsForFrame(frame) {{
  const packetActions = actionsForPacketIndex(frame.packet_index);
  if (packetActions.length) return packetActions;
  return simulationActions().filter(action => action.frame_index === frame.index);
}}

function fillsForPacketIndex(packetIndex) {{
  return simulationFills().filter(fill => fill.packet_index === packetIndex);
}}

function fillsForFrame(frame) {{
  const packetFills = fillsForPacketIndex(frame.packet_index);
  if (packetFills.length) return packetFills;
  return simulationFills().filter(fill => fill.frame_index === frame.index);
}}

function formatActionNumber(value) {{
  const number = finiteNumber(value);
  return number === null ? "" : formatTimelineValue(number);
}}

function actionMainText(action) {{
  const pieces = [];
  if (action.instrument) pieces.push(String(action.instrument));
  const orderStyle = actionOrderStyle(action);
  if (orderStyle) pieces.push(orderStyle);
  if (action.side) pieces.push(String(action.side));
  const quantity = formatActionNumber(action.quantity);
  const price = formatActionNumber(action.price);
  if (quantity) pieces.push(`qty ${{quantity}}`);
  if (price) pieces.push(`@ ${{price}}`);
  return pieces.join(" ");
}}

function actionOrderStyle(action) {{
  const actionType = String(action?.action_type || "").toLowerCase();
  const timeInForce = String(action?.time_in_force || "").toLowerCase();
  if (actionType === "ioc_submit" || timeInForce === "ioc") return "IOC";
  return action?.order_type ? String(action.order_type).toUpperCase() : "";
}}

function actionMetaText(action) {{
  const pieces = [];
  const clientOrderId = clientOrderText(action);
  const fairValue = formatActionNumber(action.fair_value);
  if (action.actor_id) pieces.push(String(action.actor_id));
  if (clientOrderId) pieces.push(clientOrderId);
  if (fairValue) pieces.push(`fv ${{fairValue}}`);
  return pieces.join(" | ");
}}

function actionSummary(action) {{
  return `${{displayActionType(action)}} ${{actionMainText(action)}}`.trim();
}}

function fillMainText(fill) {{
  const pieces = [];
  if (fill.instrument) pieces.push(String(fill.instrument));
  const liquidity = fillLiquidityText(fill);
  if (liquidity) pieces.push(liquidity);
  if (fill.side) pieces.push(String(fill.side));
  const quantity = formatActionNumber(fill.quantity);
  const price = formatActionNumber(fill.price);
  if (quantity) pieces.push(`qty ${{quantity}}`);
  if (price) pieces.push(`@ ${{price}}`);
  return pieces.join(" ");
}}

function fillSummary(fill) {{
  return `fill ${{fillMainText(fill)}}`.trim();
}}

function fillLiquidityText(fill) {{
  return String(fill?.actor_type || "").toLowerCase() === "aggressor" ? "AGGR" : "PASS";
}}

function fillMetaText(fill) {{
  const pieces = [];
  const clientOrderId = clientOrderText(fill);
  const edge = formatActionNumber(fill.fill_edge_bps);
  if (clientOrderId) pieces.push(clientOrderId);
  if (edge) pieces.push(`edge ${{edge}} bps`);
  return pieces.join(" | ");
}}

function clientOrderText(record) {{
  const clientOrderId = record?.client_order_id;
  return clientOrderId === null || clientOrderId === undefined || clientOrderId === ""
    ? ""
    : String(clientOrderId);
}}

function renderSimulationEventRow(event) {{
  if (event.kind === "fill") return renderFillRow(event.record);
  return renderActionRow(event.record);
}}

function renderActionRow(action) {{
  const mainText = actionMainText(action);
  const metaText = actionMetaText(action);
  return `<div class="action-row"><span class="${{escapeHtml(actionBadgeClass(action))}}">${{escapeHtml(displayActionType(action))}}</span><div class="action-main" title="${{escapeHtml(mainText)}}">${{escapeHtml(mainText)}}</div><div class="action-meta" title="${{escapeHtml(metaText)}}">${{escapeHtml(metaText)}}</div></div>`;
}}

function renderFillRow(fill) {{
  const mainText = fillMainText(fill);
  const metaText = fillMetaText(fill);
  return `<div class="action-row"><span class="${{escapeHtml(fillBadgeClass(fill))}}">fill</span><div class="action-main" title="${{escapeHtml(mainText)}}">${{escapeHtml(mainText)}}</div><div class="action-meta" title="${{escapeHtml(metaText)}}">${{escapeHtml(metaText)}}</div></div>`;
}}

function simulationEventRank(event) {{
  if (event.kind === "fill") return 1;
  const actionType = String(event.record?.action_type || "");
  if (actionType === "cancel") return 2;
  return 0;
}}

function simulationEventTimestamp(event) {{
  return finiteNumber(event.record?.timestamp_ns) ?? 0;
}}

function simulationEventRecordIndex(event) {{
  return finiteNumber(event.record?.record_index) ?? 0;
}}

function compareSimulationEvents(left, right) {{
  return (
    simulationEventTimestamp(left) - simulationEventTimestamp(right)
    || simulationEventRank(left) - simulationEventRank(right)
    || simulationEventRecordIndex(left) - simulationEventRecordIndex(right)
  );
}}

function currentSimulationEvents(frame) {{
  return [
    ...actionsForFrame(frame).map(record => ({{ kind: "action", record }})),
    ...fillsForFrame(frame).map(record => ({{ kind: "fill", record }})),
  ].sort(compareSimulationEvents);
}}

function renderActions(frame) {{
  const panel = document.querySelector(`[data-panel="actions"]`);
  if (!panel) return;
  panel.hidden = !simulationHasEvents();
  if (!simulationHasEvents()) return;
  const events = currentSimulationEvents(frame);
  $("actions").innerHTML = events.length
    ? `<div class="action-list">${{events.map(renderSimulationEventRow).join("")}}</div>`
    : `<div class="timeline-empty">No simulation events for this packet</div>`;
}}

function simulationEventsThroughPacket(packetIndex) {{
  const currentPacket = finiteNumber(packetIndex);
  if (currentPacket === null) return [];
  return [
    ...simulationActions().map(record => ({{ kind: "action", record }})),
    ...simulationFills().map(record => ({{ kind: "fill", record }})),
  ].filter(event => {{
    const eventPacket = finiteNumber(event.record?.packet_index);
    return eventPacket !== null && eventPacket <= currentPacket;
  }}).sort(compareSimulationEvents);
}}

function simulationPositionValue(event) {{
  const record = event.record || {{}};
  if (event.kind === "fill") return finiteNumber(record.strategy_position_after_fill);
  return finiteNumber(record.strategy_position ?? record.position_instr);
}}

function simulationPositionsThroughPacket(packetIndex) {{
  const positions = new Map();
  for (const event of simulationEventsThroughPacket(packetIndex)) {{
    const instrument = event.record?.instrument;
    const position = simulationPositionValue(event);
    if (instrument && position !== null) positions.set(instrument, position);
  }}
  return positions;
}}

function orderFromAction(action) {{
  const clientOrderId = action.client_order_id || null;
  const price = finiteNumber(action.price);
  const quantity = finiteNumber(action.quantity);
  if (!clientOrderId || price === null || quantity === null || quantity <= 0) return null;
  return {{
    actor_id: action.actor_id || null,
    actor_type: action.actor_type || null,
    client_order_id: clientOrderId,
    instrument: action.instrument || null,
    order_type: action.order_type || null,
    price,
    quantity,
    remaining_quantity: quantity,
    side: action.side || null,
    submitted_packet_index: action.packet_index,
    time_in_force: action.time_in_force || null,
  }};
}}

function applyFillToOrder(order, fill) {{
  const remaining = finiteNumber(fill.remaining_quantity);
  if (remaining !== null) {{
    order.remaining_quantity = remaining;
    return;
  }}
  const quantity = finiteNumber(fill.quantity);
  if (quantity !== null) {{
    order.remaining_quantity = Math.max(0, (finiteNumber(order.remaining_quantity) ?? 0) - quantity);
  }}
}}

function simulationOrderState(frame) {{
  const packetIndex = frame.packet_index;
  const activeOrders = new Map();
  const packetFills = [];
  for (const event of simulationEventsThroughPacket(packetIndex)) {{
    const record = event.record;
    const isCurrentPacket = record.packet_index === packetIndex;
    if (event.kind === "fill") {{
      if (isCurrentPacket) packetFills.push(record);
      const order = activeOrders.get(record.client_order_id);
      if (order) {{
        applyFillToOrder(order, record);
        if ((finiteNumber(order.remaining_quantity) ?? 0) <= 0) {{
          activeOrders.delete(record.client_order_id);
        }}
      }}
      continue;
    }}

    const actionType = String(record.action_type || "");
    if (actionType === "submit" || actionType === "ioc_submit") {{
      const order = orderFromAction(record);
      if (order && actionType !== "ioc_submit" && record.time_in_force !== "ioc") {{
        activeOrders.set(order.client_order_id, order);
      }}
      continue;
    }}
    if (actionType === "cancel") {{
      if (record.client_order_id) activeOrders.delete(record.client_order_id);
    }}
  }}

  return {{
    activeOrders: Array.from(activeOrders.values()),
    fills: packetFills,
  }};
}}

function orderCellEntryFromOrder(order) {{
  const price = finiteNumber(order.price);
  const remainingQuantity = finiteNumber(order.remaining_quantity ?? order.quantity);
  if (price === null || remainingQuantity === null) return null;
  return {{
    client_order_id: clientOrderText(order),
    fillQuantity: 0,
    price,
    remainingQuantity: Math.max(0, remainingQuantity),
    side: order.side || null,
  }};
}}

function addOrderEntry(entriesByPrice, entry) {{
  const priceKey = priceInt(entry.price);
  if (priceKey === null) return;
  if (!entriesByPrice.has(priceKey)) entriesByPrice.set(priceKey, []);
  entriesByPrice.get(priceKey).push(entry);
}}

function bookOrderCellsByPrice(frame, instrument) {{
  if (!instrument) return null;
  const state = simulationOrderState(frame);
  const entriesByOrder = new Map();
  for (const order of state.activeOrders) {{
    if (order.instrument !== instrument) continue;
    const entry = orderCellEntryFromOrder(order);
    if (!entry) continue;
    entriesByOrder.set(entry.client_order_id, entry);
  }}
  for (const fill of state.fills) {{
    if (fill.instrument !== instrument) continue;
    const clientOrderId = clientOrderText(fill);
    if (!clientOrderId) continue;
    const fillQuantity = finiteNumber(fill.quantity) ?? 0;
    const fillPrice = finiteNumber(fill.price);
    const fillRemaining = finiteNumber(fill.remaining_quantity);
    let entry = entriesByOrder.get(clientOrderId);
    if (!entry) {{
      if (fillPrice === null) continue;
      entry = {{
        client_order_id: clientOrderId,
        fillQuantity: 0,
        price: fillPrice,
        remainingQuantity: fillRemaining ?? 0,
        side: fill.side || null,
      }};
      entriesByOrder.set(clientOrderId, entry);
    }} else {{
      if (fillPrice !== null) entry.price = fillPrice;
      if (fillRemaining !== null) entry.remainingQuantity = Math.max(0, fillRemaining);
      if (!entry.side && fill.side) entry.side = fill.side;
    }}
    entry.fillQuantity += Math.max(0, fillQuantity);
  }}

  const entriesByPrice = new Map();
  for (const entry of entriesByOrder.values()) {{
    if (entry.remainingQuantity <= 0 && entry.fillQuantity <= 0) continue;
    addOrderEntry(entriesByPrice, entry);
  }}
  return entriesByPrice;
}}

function renderBookOrderEntry(entry) {{
  const color = sideColor(entry.side);
  const sizeText = formatActionNumber(entry.remainingQuantity);
  const fillQuantity = finiteNumber(entry.fillQuantity) ?? 0;
  const fillText = fillQuantity > 0 ? formatActionNumber(fillQuantity) : "";
  const title = entry.client_order_id ? `client order ${{entry.client_order_id}}` : "";
  const fillHtml = fillText ? `<span class="order-fill-box">F ${{escapeHtml(fillText)}}</span>` : "";
  return `<span class="order-stack" style="--order-color:${{color}}" title="${{escapeHtml(title)}}"><span class="order-size-box">${{escapeHtml(sizeText)}}</span>${{fillHtml}}</span>`;
}}

function orderBookCell(priceKey, orderCellsByPrice) {{
  if (!orderCellsByPrice) return "";
  const entries = priceKey === null ? [] : (orderCellsByPrice.get(priceKey) || []);
  return `<td class="orders-cell">${{entries.map(renderBookOrderEntry).join("")}}</td>`;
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

function timelineOverviewBottom() {{
  return TIMELINE_OVERVIEW_TOP + TIMELINE_OVERVIEW_HEIGHT;
}}

function timelineOverviewX(sampleIndex) {{
  const maxSpan = timelineMaxSpan();
  const width = timelinePlotWidth();
  if (maxSpan <= 0) return TIMELINE_PAD.left + width / 2;
  return TIMELINE_PAD.left + (sampleIndex / maxSpan) * width;
}}

function timelineOverviewY(value) {{
  if (!Number.isFinite(value)) return TIMELINE_OVERVIEW_TOP + TIMELINE_OVERVIEW_HEIGHT / 2;
  const minValue = timelineModel?.minValue ?? 0;
  const maxValue = timelineModel?.maxValue ?? 1;
  if (maxValue <= minValue) return TIMELINE_OVERVIEW_TOP + TIMELINE_OVERVIEW_HEIGHT / 2;
  return TIMELINE_OVERVIEW_TOP + 3 + ((maxValue - value) / (maxValue - minValue)) * (TIMELINE_OVERVIEW_HEIGHT - 6);
}}

function timelineOverviewSelection() {{
  const view = currentTimelineView();
  return {{
    startX: timelineOverviewX(view.start),
    endX: timelineOverviewX(view.end),
  }};
}}

function timelineSvgPoint(event) {{
  const svg = event.currentTarget?.classList?.contains("timeline-svg")
    ? event.currentTarget
    : document.querySelector(".timeline-svg");
  if (!svg) return {{ x: 0, y: 0 }};
  const rect = svg.getBoundingClientRect();
  return {{
    x: ((event.clientX - rect.left) / Math.max(rect.width, 1)) * timelineSvgWidth,
    y: ((event.clientY - rect.top) / Math.max(rect.height, 1)) * TIMELINE_HEIGHT,
  }};
}}

function timelineOverviewSampleForPoint(point) {{
  const ratio = Math.max(0, Math.min(1, (point.x - TIMELINE_PAD.left) / timelinePlotWidth()));
  return ratio * timelineMaxSpan();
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
  for (const item of timelineModel.fillSamples || []) {{
    if (item.sampleIndex < firstSample || item.sampleIndex > lastSample) continue;
    const price = finiteNumber(item.fill.price);
    if (price !== null) values.push(price);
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

function timelineEventSampleIndex(record, samples, sampleIndexByFrame) {{
  const frameIndex = finiteNumber(record.frame_index);
  if (frameIndex !== null && sampleIndexByFrame.has(frameIndex)) {{
    return sampleIndexByFrame.get(frameIndex);
  }}
  const packetIndex = finiteNumber(record.packet_index);
  if (packetIndex !== null) {{
    const sampleIndex = samples.findIndex(sample => sample.packetIndex === packetIndex);
    if (sampleIndex >= 0) return sampleIndex;
  }}
  return null;
}}

function buildTimelineActionSamples(samples) {{
  const sampleIndexByFrame = new Map(samples.map((sample, sampleIndex) => [sample.frameIndex, sampleIndex]));
  return simulationActions().map((action, actionIndex) => {{
    const sampleIndex = timelineEventSampleIndex(action, samples, sampleIndexByFrame);
    if (!Number.isFinite(sampleIndex)) return null;
    return {{ action, actionIndex, sampleIndex }};
  }}).filter(Boolean);
}}

function buildTimelineFillSamples(samples) {{
  const sampleIndexByFrame = new Map(samples.map((sample, sampleIndex) => [sample.frameIndex, sampleIndex]));
  return simulationFills().map((fill, fillIndex) => {{
    const sampleIndex = timelineEventSampleIndex(fill, samples, sampleIndexByFrame);
    if (!Number.isFinite(sampleIndex)) return null;
    return {{ fill, fillIndex, sampleIndex }};
  }}).filter(Boolean);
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
      packetIndex: frame.packet_index,
      timestampNs: frame.timestamp_ns,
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
    actionSamples: buildTimelineActionSamples(samples),
    fillSamples: buildTimelineFillSamples(samples),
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

function keepTimelineIndexInView(sampleIndex) {{
  if (!timelineModel?.samples?.length || !Number.isFinite(sampleIndex) || sampleIndex < 0) return;
  const view = currentTimelineView();
  if (sampleIndex >= view.start && sampleIndex <= view.end) return;
  const span = view.end - view.start;
  if (sampleIndex < view.start) {{
    timelineView = normalizedTimelineView({{ start: sampleIndex, end: sampleIndex + span }});
  }} else {{
    timelineView = normalizedTimelineView({{ start: sampleIndex - span, end: sampleIndex }});
  }}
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
  const actionCount = actionsForPacketIndex(sample.packetIndex).length;
  const fillCount = fillsForPacketIndex(sample.packetIndex).length;
  const actionText = actionCount ? ` | actions ${{actionCount}}` : "";
  const fillText = fillCount ? ` | fills ${{fillCount}}` : "";
  return `target packet ${{sample.packetOrdinal}} | valuation ${{formatTimelineValue(sample.valuation)}}${{actionText}}${{fillText}} | ${{readableTimelineTimestamp(sample)}}`;
}}

function timelineIndicator(sample, sampleIndex, color, range, dash = "") {{
  if (!sample || !timelineIndexInView(sampleIndex)) return "";
  const x = timelineX(sampleIndex).toFixed(2);
  const dashAttr = dash ? ` stroke-dasharray="${{dash}}"` : "";
  const radius = dash ? 3.5 : 4.5;
  return `<line x1="${{x}}" y1="${{TIMELINE_PAD.top}}" x2="${{x}}" y2="${{timelinePlotBottom()}}" stroke="${{color}}" stroke-width="1.2"${{dashAttr}}></line>${{timelinePointCircles(sample, sampleIndex, range, radius)}}`;
}}

function timelineCurrentPacketMarker(sample, sampleIndex) {{
  if (!sample || !timelineIndexInView(sampleIndex)) return "";
  const x = timelineX(sampleIndex).toFixed(2);
  const title = escapeHtml(`current packet ${{sample.packetOrdinal}} | ${{readableTimelineTimestamp(sample)}}`);
  return `<g class="timeline-current-packet"><title>${{title}}</title><line x1="${{x}}" y1="${{TIMELINE_PAD.top}}" x2="${{x}}" y2="${{timelinePlotBottom()}}" stroke="var(--muted)" stroke-width="1.6" stroke-dasharray="1 4" stroke-linecap="round" opacity="0.95"></line></g>`;
}}

function timelineTrianglePath(x, y, direction, size) {{
  if (direction === "down") {{
    return `M${{x}} ${{y + size}} L${{x - size}} ${{y - size}} L${{x + size}} ${{y - size}} Z`;
  }}
  return `M${{x}} ${{y - size}} L${{x - size}} ${{y + size}} L${{x + size}} ${{y + size}} Z`;
}}

function timelineOrderLane(action) {{
  const side = String(action.side || "").toLowerCase();
  return side === "sell"
    ? {{ y: TIMELINE_PAD.top + 9, direction: "down" }}
    : {{ y: timelinePlotBottom() - 9, direction: "up" }};
}}

function timelineActionMarkers() {{
  const items = (timelineModel?.actionSamples || []).filter(item => timelineIndexInView(item.sampleIndex));
  if (!items.length) return "";
  return items.map((item, visibleIndex) => {{
    const action = item.action;
    const lane = timelineOrderLane(action);
    const offset = ((visibleIndex % 3) - 1) * 4;
    const x = timelineX(item.sampleIndex) + offset;
    const color = sideColor(action.side);
    const title = escapeHtml(actionSummary(action));
    if (String(action.action_type || "") === "cancel") {{
      const size = 8;
      return `<g><title>${{title}}</title><rect x="${{(x - size / 2).toFixed(2)}}" y="${{(lane.y - size / 2).toFixed(2)}}" width="${{size}}" height="${{size}}" fill="${{color}}" stroke="var(--chart-bg)" stroke-width="1.2" opacity="0.82"></rect></g>`;
    }}
    const path = timelineTrianglePath(x, lane.y, lane.direction, 6);
    return `<g><title>${{title}}</title><path d="${{path}}" fill="${{color}}" stroke="var(--chart-bg)" stroke-width="1.2"></path></g>`;
  }}).join("");
}}

function timelineFillMarkers(range) {{
  const items = (timelineModel?.fillSamples || []).filter(item => timelineIndexInView(item.sampleIndex));
  if (!items.length) return "";
  return items.map((item, visibleIndex) => {{
    const fill = item.fill;
    const price = finiteNumber(fill.price);
    if (price === null) return "";
    const x = timelineX(item.sampleIndex) + ((visibleIndex % 3) - 1) * 4;
    const y = timelineY(price, range.minValue, range.maxValue);
    const direction = String(fill.side || "").toLowerCase() === "sell" ? "down" : "up";
    const title = escapeHtml(fillSummary(fill));
    const path = timelineTrianglePath(x, y, direction, 6);
    return `<g><title>${{title}}</title><path d="${{path}}" fill="${{TIMELINE_FILL_COLOR}}" stroke="var(--chart-bg)" stroke-width="1.2"></path></g>`;
  }}).join("");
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

function timelineOverviewPath(samples, key) {{
  const pieces = [];
  for (let sampleIndex = 0; sampleIndex < samples.length; sampleIndex++) {{
    const value = samples[sampleIndex][key];
    if (!Number.isFinite(value)) continue;
    const x = timelineOverviewX(sampleIndex).toFixed(2);
    const y = timelineOverviewY(value).toFixed(2);
    pieces.push(`${{pieces.length ? "L" : "M"}}${{x}} ${{y}}`);
  }}
  return pieces.join(" ");
}}

function timelineOverviewGrid() {{
  if (!timelineModel?.samples?.length) return "";
  const ticks = 4;
  const lines = [];
  for (let i = 1; i < ticks; i++) {{
    const x = TIMELINE_PAD.left + (timelinePlotWidth() * i) / ticks;
    lines.push(`<line x1="${{x.toFixed(2)}}" y1="${{TIMELINE_OVERVIEW_TOP}}" x2="${{x.toFixed(2)}}" y2="${{timelineOverviewBottom()}}" stroke="var(--soft-line)" stroke-width="1"></line>`);
  }}
  return lines.join("");
}}

function timelineZoomPane() {{
  if (!timelineModel?.samples?.length || timelineModel.samples.length < 2) return "";
  const {{ startX, endX }} = timelineOverviewSelection();
  const left = TIMELINE_PAD.left;
  const right = timelineSvgWidth - TIMELINE_PAD.right;
  const top = TIMELINE_OVERVIEW_TOP;
  const bottom = timelineOverviewBottom();
  const width = Math.max(1, endX - startX);
  const zoomRatio = (currentTimelineView().end - currentTimelineView().start) / timelineMaxSpan();
  const label = `${{Math.max(1, Math.round(100 / Math.max(zoomRatio, 0.000001)))}}x`;
  const handleY = top + 3;
  const handleHeight = TIMELINE_OVERVIEW_HEIGHT - 6;
  const leftHandleX = startX - TIMELINE_OVERVIEW_HANDLE_WIDTH / 2;
  const rightHandleX = endX - TIMELINE_OVERVIEW_HANDLE_WIDTH / 2;
  return `<g class="timeline-overview" aria-label="Timeline overview zoom pane">
    <title>Timeline overview. Drag the highlighted window or its handles to pan or resize the visible range.</title>
    <rect class="timeline-overview-bg" x="${{left}}" y="${{top}}" width="${{right - left}}" height="${{TIMELINE_OVERVIEW_HEIGHT}}" rx="3" fill="var(--panel)" stroke="var(--line)" stroke-width="1"></rect>
    ${{timelineOverviewGrid()}}
    <path d="${{timelineOverviewPath(timelineModel.samples, "bid")}}" fill="none" stroke="${{TIMELINE_BID_COLOR}}" stroke-width="1" opacity="0.65"></path>
    <path d="${{timelineOverviewPath(timelineModel.samples, "ask")}}" fill="none" stroke="${{TIMELINE_ASK_COLOR}}" stroke-width="1" opacity="0.55"></path>
    <path d="${{timelineOverviewPath(timelineModel.samples, "valuation")}}" fill="none" stroke="${{TIMELINE_VALUATION_COLOR}}" stroke-width="1.2" opacity="0.72"></path>
    <rect x="${{left}}" y="${{top}}" width="${{Math.max(0, startX - left).toFixed(2)}}" height="${{TIMELINE_OVERVIEW_HEIGHT}}" fill="var(--text)" opacity="0.08"></rect>
    <rect x="${{endX.toFixed(2)}}" y="${{top}}" width="${{Math.max(0, right - endX).toFixed(2)}}" height="${{TIMELINE_OVERVIEW_HEIGHT}}" fill="var(--text)" opacity="0.08"></rect>
    <rect class="timeline-overview-window" x="${{startX.toFixed(2)}}" y="${{top}}" width="${{width.toFixed(2)}}" height="${{TIMELINE_OVERVIEW_HEIGHT}}" fill="var(--accent-soft)" opacity="0.48" stroke="var(--accent)" stroke-width="1.4"></rect>
    <rect class="timeline-overview-handle" x="${{leftHandleX.toFixed(2)}}" y="${{handleY}}" width="${{TIMELINE_OVERVIEW_HANDLE_WIDTH}}" height="${{handleHeight}}" rx="2" fill="var(--panel)" stroke="var(--accent)" stroke-width="1.2"></rect>
    <rect class="timeline-overview-handle" x="${{rightHandleX.toFixed(2)}}" y="${{handleY}}" width="${{TIMELINE_OVERVIEW_HANDLE_WIDTH}}" height="${{handleHeight}}" rx="2" fill="var(--panel)" stroke="var(--accent)" stroke-width="1.2"></rect>
    <text x="${{(startX + width / 2).toFixed(2)}}" y="${{bottom - 3}}" text-anchor="middle" fill="var(--muted)" font-size="10">|||</text>
    <text x="${{right}}" y="${{top - 4}}" text-anchor="end" fill="var(--muted)" font-size="10">${{label}}</text>
  </g>`;
}}

function renderTimeline(frame) {{
  if (!timelineModel || !timelineModel.samples.length) {{
    $("timeline").innerHTML = `<div class="timeline-empty">No end-of-packet timeline data</div>`;
    return;
  }}
  timelineSvgWidth = measureTimelineWidth();
  const selectedIndex = selectedTimelineIndex(frame);
  keepTimelineIndexInView(selectedIndex);
  const yRange = timelineVisibleValueRange();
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
    <svg class="timeline-svg" viewBox="0 0 ${{timelineSvgWidth}} ${{TIMELINE_HEIGHT}}" role="img" aria-label="Best bid, best ask, valuation, current packet, and zoom overview over end-of-packet frames" onclick="timelineClick(event)" onmousedown="timelineMouseDown(event)" onmousemove="timelineHover(event)" onmouseleave="timelineHoverLeave()">
      ${{timelineYGrid(yRange)}}
      <path d="${{timelinePath(timelineModel.samples, "bid", yRange.minValue, yRange.maxValue)}}" fill="none" stroke="${{TIMELINE_BID_COLOR}}" stroke-width="1.8"></path>
      <path d="${{timelinePath(timelineModel.samples, "ask", yRange.minValue, yRange.maxValue)}}" fill="none" stroke="${{TIMELINE_ASK_COLOR}}" stroke-width="1.8"></path>
      <path d="${{timelinePath(timelineModel.samples, "valuation", yRange.minValue, yRange.maxValue)}}" fill="none" stroke="${{TIMELINE_VALUATION_COLOR}}" stroke-width="1.8"></path>
      ${{timelineActionMarkers()}}
      ${{timelineFillMarkers(yRange)}}
      ${{timelineCurrentPacketMarker(selectedSample, selectedIndex)}}
      ${{timelineIndicator(targetSample, targetIndex, "var(--text)", yRange)}}
      ${{timelineValuationLabel(labelSample, labelIndex, yRange)}}
      ${{timelineZoomPane()}}
    </svg>`;
  setupTimelineWheel();
}}

function timelineSampleIndexForEvent(event) {{
  const point = timelineSvgPoint(event);
  const svgX = point.x;
  const left = TIMELINE_PAD.left;
  const width = timelineSvgWidth - TIMELINE_PAD.left - TIMELINE_PAD.right;
  const ratio = Math.max(0, Math.min(1, (svgX - left) / width));
  const view = currentTimelineView();
  return view.start + ratio * (view.end - view.start);
}}

function timelineOverviewDragMode(point) {{
  const {{ startX, endX }} = timelineOverviewSelection();
  if (Math.abs(point.x - startX) <= TIMELINE_OVERVIEW_HANDLE_WIDTH) return "resize-start";
  if (Math.abs(point.x - endX) <= TIMELINE_OVERVIEW_HANDLE_WIDTH) return "resize-end";
  if (point.x >= startX && point.x <= endX) return "overview-pan";
  return "overview-recenter";
}}

function centeredTimelineView(center, span) {{
  return normalizedTimelineView({{ start: center - span / 2, end: center + span / 2 }});
}}

function timelineMouseDown(event) {{
  if (!timelineModel?.samples?.length || timelineModel.samples.length < 2 || event.button !== 0) return;
  const point = timelineSvgPoint(event);
  const view = currentTimelineView();
  const span = view.end - view.start;
  if (span <= 0) return;
  const inOverview = point.y >= TIMELINE_OVERVIEW_TOP && point.y <= timelineOverviewBottom();
  const inMainPlot = point.y >= TIMELINE_PAD.top && point.y <= timelinePlotBottom();
  if (!inOverview && !inMainPlot) return;

  let mode = inOverview ? timelineOverviewDragMode(point) : "chart-pan";
  let startView = view;
  if (mode === "overview-recenter") {{
    startView = centeredTimelineView(timelineOverviewSampleForPoint(point), span);
    timelineView = startView;
    mode = "overview-pan";
    timelineSuppressClick = true;
    renderTimeline(trace.frames[index]);
  }}

  timelineDrag = {{
    mode,
    startX: point.x,
    startClientX: event.clientX,
    startView,
    moved: false,
  }};
  event.preventDefault();
}}

function updateTimelineDrag(event) {{
  if (!timelineDrag || !timelineModel?.samples?.length) return false;
  const point = timelineSvgPoint(event);
  const dx = point.x - timelineDrag.startX;
  const clientDx = event.clientX - timelineDrag.startClientX;
  if (Math.abs(clientDx) >= TIMELINE_DRAG_THRESHOLD_PX) timelineDrag.moved = true;

  const start = timelineDrag.startView.start;
  const end = timelineDrag.startView.end;
  const span = end - start;
  const maxSpan = timelineMaxSpan();
  const minSpan = timelineMinSpan();
  const fullDelta = (dx / Math.max(timelinePlotWidth(), 1)) * maxSpan;
  if (timelineDrag.mode === "resize-start") {{
    const nextStart = Math.max(0, Math.min(end - minSpan, start + fullDelta));
    timelineView = normalizedTimelineView({{ start: nextStart, end }});
  }} else if (timelineDrag.mode === "resize-end") {{
    const nextEnd = Math.min(maxSpan, Math.max(start + minSpan, end + fullDelta));
    timelineView = normalizedTimelineView({{ start, end: nextEnd }});
  }} else if (timelineDrag.mode === "overview-pan") {{
    timelineView = normalizedTimelineView({{ start: start + fullDelta, end: end + fullDelta }});
  }} else {{
    const viewDelta = (dx / Math.max(timelinePlotWidth(), 1)) * span;
    timelineView = normalizedTimelineView({{ start: start - viewDelta, end: end - viewDelta }});
  }}

  if (timelineDrag.moved) timelineSuppressClick = true;
  renderTimeline(trace.frames[index]);
  event.preventDefault();
  event.stopPropagation();
  return true;
}}

function timelineMouseUp() {{
  if (!timelineDrag) return;
  if (timelineDrag.moved) timelineSuppressClick = true;
  timelineDrag = null;
}}

function timelineClick(event) {{
  if (!timelineModel?.samples?.length) return;
  if (timelineSuppressClick) {{
    timelineSuppressClick = false;
    return;
  }}
  const point = timelineSvgPoint(event);
  if (point.y > timelinePlotBottom()) return;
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
  if (updateTimelineDrag(event)) return;
  if (!timelineModel?.samples?.length) return;
  const point = timelineSvgPoint(event);
  if (point.y > timelinePlotBottom()) {{
    if (timelineHoverIndex !== null) {{
      timelineHoverIndex = null;
      renderTimeline(trace.frames[index]);
    }}
    return;
  }}
  const nextIndex = Math.max(0, Math.min(
    timelineModel.samples.length - 1,
    Math.round(timelineSampleIndexForEvent(event)),
  ));
  if (timelineHoverIndex === nextIndex) return;
  timelineHoverIndex = nextIndex;
  renderTimeline(trace.frames[index]);
}}

function timelineHoverLeave() {{
  if (timelineDrag) return;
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

function setupTimelineDragEvents() {{
  window.addEventListener("mousemove", event => updateTimelineDrag(event));
  window.addEventListener("mouseup", timelineMouseUp);
  window.addEventListener("blur", () => {{
    timelineDrag = null;
  }});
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

function renderStrategyPosition(frame, book, panel) {{
  const badge = panel.querySelector("[data-strategy-position]");
  if (!badge) return;
  const instrument = book.instrument || "";
  const position = simulationPositionsThroughPacket(frame.packet_index).get(instrument);
  if (position === undefined) {{
    badge.hidden = true;
    badge.textContent = "";
    return;
  }}
  const shown = formatActionNumber(position);
  badge.hidden = false;
  badge.textContent = `pos ${{shown}}`;
  badge.title = `Current strategy position for ${{instrument || "this order book"}}`;
  badge.setAttribute("aria-label", `Current strategy position: ${{shown}}`);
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

function renderBook(book, frame, panel, layout = null, orderCellsByPrice = null, scrollTop = null) {{
  const meta = bookMeta(book);
  const visibleOrderCellsByPrice = panel.classList.contains("has-orders")
    ? orderCellsByPrice ?? bookOrderCellsByPrice(frame, book.instrument || "")
    : null;
  const rows = hideEmptyLevels
    ? renderCompactBook(book, meta, visibleOrderCellsByPrice)
    : renderDenseBook(book, meta, layout, visibleOrderCellsByPrice);
  const tbody = panel.querySelector(".book");
  if (!tbody) return;
  tbody.innerHTML = rows.join("");
  renderStrategyPosition(frame, book, panel);
  if (!layout) restoreBookScrollOrCenter(book, panel, scrollTop);
  renderSignalMarkers(frame, panel);
}}

function orderCellsByInstrumentForBooks(frame, books) {{
  const cells = new Map();
  for (const book of books) {{
    const instrument = book.instrument || "";
    if (simulationHasOrdersForInstrument(instrument)) {{
      cells.set(instrument, bookOrderCellsByPrice(frame, instrument));
    }}
  }}
  return cells;
}}

function renderOrderBooks(frame) {{
  const books = frameBooks(frame);
  const updated = frameUpdatedInstruments(frame);
  const orderBooks = $("order-books");
  const scrollTops = currentBookScrollTops();
  const sharedScrollTop = currentSharedBookScrollTop();
  if (!books.length) {{
    orderBooks.classList.remove("aligned-books");
    orderBooks.innerHTML = `<section class="order-book-panel"><div class="content">No order books</div></section>`;
    return;
  }}
  const orderCellsByInstrument = orderCellsByInstrumentForBooks(frame, books);
  const layout = alignedBookLayout(books, orderCellsByInstrument);
  orderBooks.classList.toggle("aligned-books", Boolean(layout));
  orderBooks.innerHTML = books.map((book, bookIndex) => (
    orderBookPanelHtml(book, bookIndex, updated.has(book.instrument))
  )).join("");
  for (const panel of orderBooks.querySelectorAll(".order-book-panel")) {{
    const book = books[Number(panel.dataset.bookIndex)];
    const instrument = book?.instrument || "";
    if (book) renderBook(
      book,
      frame,
      panel,
      layout,
      orderCellsByInstrument.get(instrument),
      scrollTops.get(instrument),
    );
  }}
  setupSharedBookScroll(layout);
  if (layout) restoreAlignedBookScrollOrCenter(layout, sharedScrollTop);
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

function packetMarketUpdateEntries(frame) {{
  return marketUpdateFrameEntriesInPacket(frame.packet_index);
}}

function updateTitle(frame) {{
  const update = updatePayload(frame);
  const kind = update.update_type || update.kind || frame.kind;
  return String(kind);
}}

function updateFieldRows(frame) {{
  const rows = Object.entries(updatePayload(frame)).filter(([, value]) => value !== null && value !== undefined);
  if (!rows.length) return `<div class="market-update-empty">No update payload</div>`;
  return `<div class="update-grid">${{rows.map(([key, value]) => (
    `<div class="update-key">${{escapeHtml(key)}}</div><div class="update-value">${{escapeHtml(formatUpdateValue(value))}}</div>`
  )).join("")}}</div>`;
}}

function selectedMarketUpdateFrameIndex(frame, entries) {{
  if (entries.some(entry => entry.frameIndex === index)) return index;
  if (!entries.length) return null;
  return entries[entries.length - 1].frameIndex;
}}

function updateOrdinalLabel(frame) {{
  return frame.kind === "end_of_packet" ? "EOP" : `#${{updatePosition(frame)}}`;
}}

function renderMarketUpdateRow(entry, selectedFrameIndex = index) {{
  const frame = entry.frame;
  const selected = entry.frameIndex === selectedFrameIndex ? " selected" : "";
  const title = updateTitle(frame);
  return `<button type="button" class="market-update-row${{selected}}" data-frame-index="${{entry.frameIndex}}" onclick="selectMarketUpdate(${{entry.frameIndex}})">
    <div class="market-update-row-header">
      <span class="pill">${{updateOrdinalLabel(frame)}}</span>
      <span class="market-update-row-title">${{escapeHtml(title)}}</span>
    </div>
    <div class="market-update-detail">${{updateFieldRows(frame)}}</div>
  </button>`;
}}

function renderMarketUpdatesTimestamp(frame, updates) {{
  const target = $("market-updates-timestamp");
  if (!target) return;
  const timestampFrame = updates.length ? updates[0].frame : frame;
  target.textContent = frameTimestamp(timestampFrame);
}}

function syncSelectedMarketUpdate() {{
  const selected = document.querySelector(".market-update-row.selected");
  if (selected) selected.scrollIntoView({{ block: "nearest" }});
}}

function selectMarketUpdate(frameIndex) {{
  const nextFrame = trace.frames[frameIndex];
  if (!nextFrame || (nextFrame.kind !== "market_update" && nextFrame.kind !== "end_of_packet")) return;
  index = frameIndex;
  render();
}}

function renderUpdate(frame) {{
  const updates = packetMarketUpdateEntries(frame);
  renderMarketUpdatesTimestamp(frame, updates);
  if (!updates.length) {{
    $("update").innerHTML = updateFieldRows(frame);
    return;
  }}
  const selectedFrameIndex = selectedMarketUpdateFrameIndex(frame, updates);
  $("update").innerHTML = `<div class="market-update-list">${{updates.map(entry => renderMarketUpdateRow(entry, selectedFrameIndex)).join("")}}</div>`;
  syncSelectedMarketUpdate();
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
  renderActions(frame);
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
  setupTimelineDragEvents();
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
