"""Regime Lab WebSocket snapshot collector.

Connects to the regime-lab-ws service on asia-server, validates hello/snapshot
messages, and appends gzip JSONL records under data/. The token is read only
from REGIME_WS_TOKEN or over SSH from the server's 600-mode token file; it is
never printed, logged, or written to disk.
"""

from __future__ import annotations

import argparse
import asyncio
import gzip
import json
import os
from pathlib import Path
import statistics
import subprocess
import sys
import time
from typing import Any

WS_URL = "ws://46.250.225.193:8788/"
SERVER_TOKEN_COMMAND = ("ssh", "-o", "BatchMode=yes", "asia-server", "cat /opt/regime_lab_ws/token")
SSH_TIMEOUT_SECONDS = 15
HELLO_TIMEOUT_SECONDS = 10
WINDOWS = ("1s", "5s", "15s", "60s")
REQUIRED_HELLO_KEYS = ("type", "server_ms", "symbols", "push_ms", "windows")
REQUIRED_TOP_KEYS = (
    "type",
    "server_ms",
    "server_utc",
    "symbol",
    "tick_age_ms",
    "last_trade",
    "book",
    "windows",
    "grid",
    "alerts",
)
REQUIRED_LAST_TRADE_KEYS = ("price", "size", "side", "event_ms", "trade_ms", "trade_id")
REQUIRED_BOOK_KEYS = (
    "bid",
    "ask",
    "mid",
    "microprice",
    "microprice_bias_bps",
    "spread_bps",
    "imbalance_5",
    "imbalance_10",
    "imbalance_20",
    "bid_usd_5",
    "bid_usd_10",
    "bid_usd_20",
    "ask_usd_5",
    "ask_usd_10",
    "ask_usd_20",
    "bid_levels",
    "ask_levels",
)
REQUIRED_WINDOW_KEYS = (
    "trades",
    "volume_btc",
    "volume_usd",
    "buy_btc",
    "sell_btc",
    "ofi",
    "large_buy_btc",
    "large_sell_btc",
    "large_imbalance",
    "ret_bps",
    "mid_ret_bps",
    "range_bps",
    "path_bps",
    "er",
    "grid_fills",
    "grid_net_drift",
    "grid_purity",
    "trades_per_sec",
)
REQUIRED_GRID_KEYS = ("step_pct", "p0", "anchor_lvl")
SUMMARY_WINDOW_KEYS = (
    "trades",
    "volume_btc",
    "ofi",
    "ret_bps",
    "range_bps",
    "er",
    "grid_fills",
    "grid_net_drift",
    "grid_purity",
    "trades_per_sec",
)
SUMMARY_BOOK_KEYS = (
    "bid",
    "ask",
    "mid",
    "microprice",
    "microprice_bias_bps",
    "spread_bps",
    "imbalance_5",
    "imbalance_10",
    "imbalance_20",
    "bid_usd_5",
    "ask_usd_5",
)


class SnapshotValidationError(ValueError):
    """A hello or snapshot message is missing required protocol fields."""


def redact_secret(text: str, token: str) -> str:
    """Remove any accidental token occurrence from text before displaying it."""
    if token:
        return text.replace(token, "[redacted]")
    return text


def resolve_token(environ: dict[str, str] | None = None) -> str:
    """Read the WS token from the environment or the server over SSH."""
    env = os.environ if environ is None else environ
    token = env.get("REGIME_WS_TOKEN", "").strip()
    if token:
        return token
    try:
        result = subprocess.run(
            list(SERVER_TOKEN_COMMAND),
            capture_output=True,
            text=True,
            timeout=SSH_TIMEOUT_SECONDS,
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired) as exc:
        raise RuntimeError(f"failed to read WS token from server: {type(exc).__name__}") from exc
    if result.returncode != 0:
        raise RuntimeError(f"failed to read WS token from server: ssh exit {result.returncode}")
    token = result.stdout.strip()
    if not token:
        raise RuntimeError("server WS token file is empty")
    return token


def _require_mapping(value: Any, name: str) -> dict[str, Any]:
    if not isinstance(value, dict):
        raise SnapshotValidationError(f"{name} must be an object")
    return value


def _missing_keys(mapping: dict[str, Any], required: tuple[str, ...], name: str) -> list[str]:
    return [f"{name}.{key}" for key in required if key not in mapping]


def validate_hello(message: Any) -> dict[str, Any]:
    """Validate a hello message and return it."""
    hello = _require_mapping(message, "hello")
    if hello.get("type") != "hello":
        raise SnapshotValidationError("message is not a hello")
    missing = _missing_keys(hello, REQUIRED_HELLO_KEYS, "hello")
    if missing:
        raise SnapshotValidationError("missing fields: " + ", ".join(missing))
    if not isinstance(hello["symbols"], list) or not isinstance(hello["windows"], list):
        raise SnapshotValidationError("hello.symbols and hello.windows must be lists")
    return hello


def validate_snapshot(message: Any) -> dict[str, Any]:
    """Validate a snapshot message and return it."""
    snapshot = _require_mapping(message, "snapshot")
    if snapshot.get("type") != "snapshot":
        raise SnapshotValidationError("message is not a snapshot")
    missing = _missing_keys(snapshot, REQUIRED_TOP_KEYS, "snapshot")
    if missing:
        raise SnapshotValidationError("missing fields: " + ", ".join(missing))
    if not isinstance(snapshot["alerts"], list):
        raise SnapshotValidationError("snapshot.alerts must be a list")
    last_trade = _require_mapping(snapshot["last_trade"], "snapshot.last_trade")
    book = _require_mapping(snapshot["book"], "snapshot.book")
    grid = _require_mapping(snapshot["grid"], "snapshot.grid")
    windows = _require_mapping(snapshot["windows"], "snapshot.windows")
    missing = (
        _missing_keys(last_trade, REQUIRED_LAST_TRADE_KEYS, "last_trade")
        + _missing_keys(book, REQUIRED_BOOK_KEYS, "book")
        + _missing_keys(grid, REQUIRED_GRID_KEYS, "grid")
    )
    for window_name in WINDOWS:
        window = _require_mapping(windows.get(window_name), f"windows.{window_name}")
        missing += _missing_keys(window, REQUIRED_WINDOW_KEYS, f"windows.{window_name}")
    if missing:
        raise SnapshotValidationError("missing fields: " + ", ".join(missing))
    return snapshot


def snapshot_summary(snapshot: dict[str, Any], recv_ms: int) -> dict[str, Any]:
    """Return a small credential-free view of a snapshot for smoke artifacts."""
    book = {key: snapshot["book"][key] for key in SUMMARY_BOOK_KEYS}
    last_trade_keys = ("price", "size", "side", "event_ms", "trade_ms", "trade_id")
    last_trade = {key: snapshot["last_trade"][key] for key in last_trade_keys}
    windows = {
        name: {key: snapshot["windows"][name][key] for key in SUMMARY_WINDOW_KEYS}
        for name in WINDOWS
    }
    return {
        "recv_ms": recv_ms,
        "server_ms": snapshot["server_ms"],
        "server_utc": snapshot["server_utc"],
        "symbol": snapshot["symbol"],
        "tick_age_ms": snapshot["tick_age_ms"],
        "last_trade": last_trade,
        "book": book,
        "windows": windows,
        "grid": dict(snapshot["grid"]),
        "alerts": list(snapshot["alerts"]),
    }


def describe_schema(message: dict[str, Any]) -> dict[str, Any]:
    """Describe the observed field types of one snapshot."""

    def walk(value: Any) -> Any:
        if isinstance(value, dict):
            return {key: walk(item) for key, item in value.items()}
        if isinstance(value, list):
            return ["array"] if not value else [walk(value[0])]
        if value is None:
            return "null"
        if isinstance(value, bool):
            return "bool"
        if isinstance(value, (int, float)):
            return "number"
        if isinstance(value, str):
            return "string"
        return type(value).__name__

    return walk(message)


def _utc_stamp(ms: int) -> str:
    return time.strftime("%Y%m%dT%H%M%SZ", time.gmtime(ms / 1000))


class SnapshotWriter:
    """Append gzip JSONL snapshot records with time-based rotation and flush."""

    def __init__(self, directory: Path, rotate_seconds: float) -> None:
        self.directory = Path(directory)
        self.directory.mkdir(parents=True, exist_ok=True)
        self.rotate_ms = int(rotate_seconds * 1000)
        self._file: Any = None
        self._path: Path | None = None
        self._opened_ms: int | None = None
        self.files: list[Path] = []
        self.snapshot_count = 0

    @property
    def current_path(self) -> Path | None:
        return self._path

    def _open(self, now_ms: int) -> None:
        stamp = _utc_stamp(now_ms)
        path = self.directory / f"snapshots_{stamp}.jsonl.gz"
        suffix = 1
        while path.exists() or path in self.files:
            path = self.directory / f"snapshots_{stamp}_{suffix}.jsonl.gz"
            suffix += 1
        self._file = gzip.open(path, "wt", encoding="utf-8")
        self._path = path
        self._opened_ms = now_ms
        self.files.append(path)

    def _close_current(self) -> None:
        if self._file is not None:
            self._file.flush()
            self._file.close()
        self._file = None
        self._path = None
        self._opened_ms = None

    def write(self, record: dict[str, Any], now_ms: int) -> None:
        if self._file is None or (
            self.rotate_ms > 0 and now_ms - (self._opened_ms or now_ms) >= self.rotate_ms
        ):
            self._close_current()
            self._open(now_ms)
        self._file.write(json.dumps(record, separators=(",", ":"), sort_keys=True) + "\n")
        self._file.flush()
        self.snapshot_count += 1

    def close(self) -> None:
        self._close_current()

    def stats(self) -> dict[str, Any]:
        closed = [path for path in self.files if path != self._path]
        paths = closed + ([self._path] if self._path is not None else [])
        return {
            "file_count": len(paths),
            "files": [path.name for path in paths],
            "bytes": sum(path.stat().st_size for path in paths if path.exists()),
            "snapshot_count": self.snapshot_count,
            "current_file": self._path.name if self._path is not None else None,
        }


def _stats(values: list[int]) -> dict[str, Any]:
    if not values:
        return {"count": 0}
    ordered = sorted(values)
    p95_index = min(len(ordered) - 1, int(round(0.95 * (len(ordered) - 1))))
    return {
        "count": len(values),
        "min": ordered[0],
        "median": statistics.median(ordered),
        "mean": round(statistics.mean(ordered), 2),
        "p95": ordered[p95_index],
        "max": ordered[-1],
    }


def _now_ms() -> int:
    return int(time.time() * 1000)


def _mono_ms() -> int:
    return int(time.monotonic() * 1000)


async def collect(args: argparse.Namespace, token: str) -> dict[str, Any]:
    """Run the collector until duration/max-messages is reached or interrupted."""
    try:
        import websockets
    except ImportError as exc:  # pragma: no cover - environment dependency
        raise RuntimeError("Python package 'websockets' is required to connect") from exc

    writer = SnapshotWriter(Path(args.data_dir), args.rotate_seconds)
    started_ms = _now_ms()
    started_mono = _mono_ms()
    deadline_mono = started_mono + int(args.duration * 1000) if args.duration > 0 else None
    headers = {"Authorization": f"Bearer {token}"}
    summary: dict[str, Any] = {
        "url": WS_URL,
        "duration_seconds": args.duration,
        "max_messages": args.max_messages,
        "stale_ms": args.stale_ms,
        "ping_seconds": args.ping_seconds,
        "rotate_seconds": args.rotate_seconds,
        "hello": None,
        "hello_count": 0,
        "snapshot_count": 0,
        "invalid_count": 0,
        "pongs": 0,
        "pings_sent": 0,
        "connections": 0,
        "reconnects": 0,
        "connection_errors": [],
        "stale_reconnects": 0,
        "stale_tick_snapshots": 0,
        "stale_alert_snapshots": 0,
        "max_tick_age_ms": 0,
        "first_snapshot_recv_ms": None,
        "last_snapshot_recv_ms": None,
        "intervals_ms": [],
        "samples": [],
        "snapshot_schema": None,
    }

    backoff = args.backoff_base
    stopping = False
    try:
        while not stopping:
            if deadline_mono is not None and _mono_ms() >= deadline_mono:
                break
            if args.max_messages > 0 and summary["snapshot_count"] >= args.max_messages:
                break
            conn_hello = False
            last_recv_mono = _mono_ms()
            last_ping_mono = _mono_ms()
            last_snapshot_mono: int | None = None
            try:
                async with websockets.connect(
                    WS_URL,
                    additional_headers=headers,
                    open_timeout=args.connect_timeout,
                ) as ws:
                    summary["connections"] += 1
                    hello_raw = await asyncio.wait_for(ws.recv(), timeout=HELLO_TIMEOUT_SECONDS)
                    hello_msg = json.loads(hello_raw)
                    if isinstance(hello_msg, dict) and hello_msg.get("type") == "error":
                        raise ConnectionError("server error: " + str(hello_msg.get("error", "unknown")))
                    hello = validate_hello(hello_msg)
                    conn_hello = True
                    last_recv_mono = _mono_ms()
                    last_ping_mono = last_recv_mono
                    summary["hello_count"] += 1
                    if summary["hello"] is None:
                        summary["hello"] = hello
                    print(
                        f"hello symbols={hello['symbols']} push_ms={hello['push_ms']} windows={hello['windows']}",
                        file=sys.stderr,
                    )
                    backoff = args.backoff_base
                    while not stopping:
                        if deadline_mono is not None and _mono_ms() >= deadline_mono:
                            stopping = True
                            break
                        if args.max_messages > 0 and summary["snapshot_count"] >= args.max_messages:
                            stopping = True
                            break
                        now_mono = _mono_ms()
                        if now_mono - last_recv_mono > args.stale_ms:
                            summary["stale_reconnects"] += 1
                            print(
                                f"stale stream: no message for {now_mono - last_recv_mono}ms, reconnecting",
                                file=sys.stderr,
                            )
                            break
                        wait_ms = args.stale_ms - (now_mono - last_recv_mono)
                        if args.ping_seconds > 0:
                            if now_mono - last_ping_mono >= int(args.ping_seconds * 1000):
                                await ws.send(json.dumps({"type": "ping"}))
                                summary["pings_sent"] += 1
                                last_ping_mono = now_mono
                            wait_ms = min(
                                wait_ms,
                                int(args.ping_seconds * 1000) - (now_mono - last_ping_mono),
                            )
                        if deadline_mono is not None:
                            wait_ms = min(wait_ms, deadline_mono - now_mono)
                        if wait_ms <= 0:
                            continue
                        try:
                            raw = await asyncio.wait_for(ws.recv(), timeout=wait_ms / 1000)
                        except asyncio.TimeoutError:
                            continue
                        recv_ms = _now_ms()
                        recv_mono = _mono_ms()
                        last_recv_mono = recv_mono
                        try:
                            message = json.loads(raw)
                        except json.JSONDecodeError:
                            summary["invalid_count"] += 1
                            print("invalid JSON message skipped", file=sys.stderr)
                            continue
                        msg_type = message.get("type") if isinstance(message, dict) else None
                        if msg_type == "pong":
                            summary["pongs"] += 1
                            continue
                        if msg_type == "hello":
                            validate_hello(message)
                            summary["hello_count"] += 1
                            continue
                        if msg_type == "error":
                            raise ConnectionError(
                                "server error: " + str(message.get("error", "unknown"))
                            )
                        try:
                            snapshot = validate_snapshot(message)
                        except SnapshotValidationError as exc:
                            summary["invalid_count"] += 1
                            print(f"invalid message skipped: {str(exc)[:200]}", file=sys.stderr)
                            continue
                        if summary["snapshot_schema"] is None:
                            summary["snapshot_schema"] = describe_schema(snapshot)
                        record = dict(snapshot)
                        record["recv_ms"] = recv_ms
                        record["recv_utc"] = time.strftime(
                            "%Y-%m-%dT%H:%M:%S", time.gmtime(recv_ms / 1000)
                        ) + f".{recv_ms % 1000:03d}Z"
                        writer.write(record, recv_ms)
                        summary["snapshot_count"] += 1
                        if summary["first_snapshot_recv_ms"] is None:
                            summary["first_snapshot_recv_ms"] = recv_ms
                        summary["last_snapshot_recv_ms"] = recv_ms
                        if last_snapshot_mono is not None:
                            summary["intervals_ms"].append(recv_mono - last_snapshot_mono)
                        last_snapshot_mono = recv_mono
                        tick_age = snapshot["tick_age_ms"]
                        if isinstance(tick_age, (int, float)):
                            summary["max_tick_age_ms"] = max(summary["max_tick_age_ms"], int(tick_age))
                            if tick_age > args.stale_ms:
                                summary["stale_tick_snapshots"] += 1
                        if "stale_trade_feed" in snapshot["alerts"]:
                            summary["stale_alert_snapshots"] += 1
                        if len(summary["samples"]) < 2:
                            summary["samples"].append(snapshot_summary(snapshot, recv_ms))
                        if summary["snapshot_count"] == 1 or summary["snapshot_count"] % 20 == 0:
                            print(
                                f"snapshots={summary['snapshot_count']} server_ms={snapshot['server_ms']} "
                                f"tick_age_ms={tick_age}",
                                file=sys.stderr,
                            )
            except (OSError, asyncio.TimeoutError, json.JSONDecodeError, SnapshotValidationError,
                    ConnectionError, Exception) as exc:
                if not conn_hello and not (deadline_mono is not None and _mono_ms() >= deadline_mono):
                    message = redact_secret(f"{type(exc).__name__}: {exc}", token)
                    summary["connection_errors"].append(message[:300])
                    print(f"connection error: {message[:300]}", file=sys.stderr)
            if stopping:
                break
            if deadline_mono is not None and _mono_ms() >= deadline_mono:
                break
            if args.max_messages > 0 and summary["snapshot_count"] >= args.max_messages:
                break
            summary["reconnects"] += 1
            sleep_seconds = backoff
            if deadline_mono is not None:
                remaining = max(0.0, (deadline_mono - _mono_ms()) / 1000)
                if remaining <= 0:
                    break
                sleep_seconds = min(sleep_seconds, remaining)
            print(f"reconnecting in {sleep_seconds:.1f}s", file=sys.stderr)
            await asyncio.sleep(sleep_seconds)
            backoff = min(args.backoff_max, backoff * 2)
    finally:
        writer.close()

    summary["files"] = writer.stats()
    summary["intervals"] = _stats(summary.pop("intervals_ms"))
    summary["elapsed_seconds"] = round((_mono_ms() - started_mono) / 1000, 2)
    summary["started_ms"] = started_ms
    return summary


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    default_data = Path(__file__).resolve().parent / "data"
    parser = argparse.ArgumentParser(description="Collect regime-lab WS snapshots as gzip JSONL")
    parser.add_argument("--duration", type=float, default=0, help="seconds to run; 0 runs until interrupted")
    parser.add_argument("--max-messages", type=int, default=0, help="stop after this many valid snapshots; 0 unlimited")
    parser.add_argument("--data-dir", type=Path, default=default_data, help="directory for gzip JSONL files")
    parser.add_argument("--rotate-seconds", type=float, default=900, help="rotate output file after this many seconds")
    parser.add_argument("--ping-seconds", type=float, default=10, help="send a ping at this interval; 0 disables")
    parser.add_argument("--stale-ms", type=int, default=5000, help="reconnect after no message for this long")
    parser.add_argument("--connect-timeout", type=float, default=10, help="websocket open timeout in seconds")
    parser.add_argument("--backoff-base", type=float, default=1.0, help="initial reconnect backoff seconds")
    parser.add_argument("--backoff-max", type=float, default=30.0, help="maximum reconnect backoff seconds")
    parser.add_argument("--summary-json", type=Path, default=None, help="optional path for the final summary")
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    try:
        token = resolve_token()
    except RuntimeError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2
    try:
        summary = asyncio.run(collect(args, token))
    except KeyboardInterrupt:
        print("interrupted", file=sys.stderr)
        return 130
    except Exception as exc:
        print(f"error: {redact_secret(f'{type(exc).__name__}: {exc}', token)[:300]}", file=sys.stderr)
        return 1
    text = json.dumps(summary, indent=2, sort_keys=True)
    if args.summary_json is not None:
        args.summary_json.parent.mkdir(parents=True, exist_ok=True)
        args.summary_json.write_text(text + "\n", encoding="utf-8")
    print(text)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
