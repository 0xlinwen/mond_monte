from __future__ import annotations

from bisect import bisect_left
from collections.abc import Sequence
import csv
from datetime import datetime, timezone
import json
from pathlib import Path

from algo_trading.signals import Signal

from ._signals import _signal_tree
from ._types import JsonObject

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
_SIMULATION_RESPONSE_TYPES = {"accepted", "cancel_accepted"}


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
    trace["simulation_responses"] = []
    trace["simulation_fills"] = []
    if actions_csv is not None:
        action_path = Path(actions_csv)
        actions = _simulation_actions_from_csv(action_path)
        _attach_simulation_records_to_trace(trace, actions)
        trace["simulation_actions_source"] = str(action_path)
        trace["simulation_actions"] = actions
        fills_path = _simulation_fills_path(fills_csv, action_path)
        if fills_path is not None:
            responses = _simulation_responses_from_csv(fills_path)
            _attach_simulation_records_to_trace(trace, responses)
            trace["simulation_responses_source"] = str(fills_path)
            trace["simulation_responses"] = responses
            fills = _simulation_fills_from_csv(fills_path)
            _attach_simulation_records_to_trace(trace, fills)
            trace["simulation_fills_source"] = str(fills_path)
            trace["simulation_fills"] = fills
    elif fills_csv is not None:
        fills_path = Path(fills_csv)
        responses = _simulation_responses_from_csv(fills_path)
        _attach_simulation_records_to_trace(trace, responses)
        trace["simulation_responses_source"] = str(fills_path)
        trace["simulation_responses"] = responses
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


def _simulation_responses_from_csv(path: Path) -> list[JsonObject]:
    with path.open(newline="", encoding="utf-8") as handle:
        reader = csv.DictReader(handle)
        fieldnames = set(reader.fieldnames or [])
        if "response_type" not in fieldnames:
            return []
        missing = sorted(_SIMULATION_FILL_REQUIRED_COLUMNS - fieldnames)
        if missing:
            missing_text = ", ".join(missing)
            raise ValueError(f"simulation responses CSV missing columns: {missing_text}")

        responses: list[JsonObject] = []
        for row_number, row in enumerate(reader, start=2):
            if not any(
                (value or "").strip()
                for value in row.values()
                if value is not None
            ):
                continue
            response_type = (row.get("response_type") or "").strip()
            if response_type not in _SIMULATION_RESPONSE_TYPES:
                continue
            timestamp_ns = _parse_simulation_action_timestamp(
                row.get("timestamp"),
                path=path,
                row_number=row_number,
            )
            response: JsonObject = {
                "record_index": len(responses),
                "timestamp_ns": timestamp_ns,
                "timestamp": _format_timestamp_ns(timestamp_ns),
            }
            for column, raw_value in row.items():
                if column is None or column == "timestamp":
                    continue
                response[column] = _parse_simulation_fill_value(
                    column,
                    raw_value,
                    path=path,
                    row_number=row_number,
                )
            responses.append(response)
    return responses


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
