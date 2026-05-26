from __future__ import annotations

from dataclasses import dataclass, field
import csv
from datetime import datetime, timezone
from decimal import Decimal
import json
import subprocess
from pathlib import Path
from typing import Any, Iterable, Mapping, Sequence

from signals import Signal

JsonObject = dict[str, Any]


def _json_value(value: Any) -> Any:
    if isinstance(value, Signal):
        return value.to_json()
    if hasattr(value, "to_json"):
        return value.to_json()
    if isinstance(value, Mapping):
        return {str(key): _json_value(item) for key, item in value.items()}
    if isinstance(value, Sequence) and not isinstance(value, str | bytes | bytearray):
        return [_json_value(item) for item in value]
    return value


def _find_instruments(value: Any) -> set[str]:
    instruments: set[str] = set()
    if isinstance(value, Mapping):
        instrument = value.get("instrument")
        if isinstance(instrument, str):
            instruments.add(instrument)
        for item in value.values():
            instruments.update(_find_instruments(item))
    elif isinstance(value, Sequence) and not isinstance(value, str | bytes | bytearray):
        for item in value:
            instruments.update(_find_instruments(item))
    return instruments


@dataclass(frozen=True)
class Sampler:
    """Generic Sampler definition used to generate DataCapture JSON specs."""

    type: str
    params: Mapping[str, Any] = field(default_factory=dict)

    def to_json(self) -> JsonObject:
        return {"type": self.type, **_json_value(self.params)}

    def instruments(self) -> set[str]:
        return _find_instruments(self.to_json())


@dataclass(frozen=True)
class BookSampler(Sampler):
    def __init__(self, instrument: str, bbo_only: bool = False) -> None:
        super().__init__(
            type="BookSampler",
            params={"instrument": instrument, "bbo_only": bbo_only},
        )


@dataclass(frozen=True)
class TradeSampler(Sampler):
    def __init__(self, instrument: str, min_quantity: int | float = 0) -> None:
        super().__init__(
            type="TradeSampler",
            params={"instrument": instrument, "min_quantity": min_quantity},
        )


@dataclass(frozen=True)
class ClockSampler(Sampler):
    def __init__(self, interval_ms: int) -> None:
        if interval_ms <= 0:
            raise ValueError("interval_ms must be positive")
        super().__init__(type="ClockSampler", params={"interval_ms": interval_ms})


@dataclass(frozen=True)
class DataCaptureSpec:
    signals: Sequence[Any]
    samplers: Sequence[Any]
    feeds: Sequence[Mapping[str, Any]] | None = None
    start_ts: int | str | None = None
    end_ts: int | str | None = None
    output_path: str | None = None
    output_format: str | None = None

    def to_dict(self) -> JsonObject:
        signal_objects = self._signal_closure(self.signals)
        literal_signals = [
            _json_value(signal)
            for signal in self.signals
            if not isinstance(signal, Signal)
        ]
        signals = [signal.to_json() for signal in signal_objects] + literal_signals
        samplers = [_json_value(sampler) for sampler in self.samplers]

        spec: JsonObject = {
            "samplers": samplers,
            "signals": signals,
            "feeds": list(self.feeds) if self.feeds is not None else self._infer_feeds(signals, samplers),
        }
        if self.start_ts is not None:
            spec["start_ts"] = self.start_ts
        if self.end_ts is not None:
            spec["end_ts"] = self.end_ts
        if self.output_path is not None:
            spec["output_path"] = self.output_path
        if self.output_format is not None:
            spec["output_format"] = self.output_format
        return spec

    def to_json(self, *, indent: int | None = 2) -> str:
        return json.dumps(self.to_dict(), indent=indent)

    @staticmethod
    def _infer_feeds(signals: Sequence[Any], samplers: Sequence[Any]) -> list[JsonObject]:
        instruments = sorted(_find_instruments({"signals": signals, "samplers": samplers}))
        return [{"instrument": instrument} for instrument in instruments]

    @staticmethod
    def _signal_closure(values: Sequence[Any]) -> list[Signal]:
        signals: dict[str, Signal] = {}
        for value in values:
            if isinstance(value, Signal):
                for signal in value.closure():
                    signals.setdefault(signal.id, signal)
        return list(signals.values())


class Capturer:
    """Thin wrapper for the future Rust DataCapture binary."""

    @staticmethod
    def capture_data(
        spec: DataCaptureSpec,
        *,
        binary_path: str | Path = "data-capture",
    ) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [str(binary_path)],
            input=spec.to_json(indent=None),
            text=True,
            capture_output=True,
            check=True,
        )


@dataclass(frozen=True)
class BookSnapshotEvent:
    timestamp: str
    instrument: str
    bids: Sequence[Sequence[str]]
    asks: Sequence[Sequence[str]]

    @staticmethod
    def from_json(payload: Mapping[str, Any]) -> "BookSnapshotEvent":
        return BookSnapshotEvent(
            timestamp=str(payload["timestamp"]),
            instrument=str(payload["instrument"]),
            bids=payload["bids"],
            asks=payload["asks"],
        )


def capture_book_fields_to_csv(
    *,
    spec: DataCaptureSpec,
    events: Iterable[BookSnapshotEvent],
    output_path: str | Path,
) -> None:
    payload = spec.to_dict()
    signals = payload["signals"]
    start_ns = _timestamp_to_ns(payload["start_ts"])
    end_ns = _timestamp_to_ns(payload["end_ts"])
    samplers = payload["samplers"]
    bbo_instruments = {
        sampler["instrument"]
        for sampler in samplers
        if sampler.get("type") == "BookSampler" and sampler.get("bbo_only") is True
    }

    rows: list[dict[str, str]] = []
    last_bbo_by_instrument: dict[str, tuple[str | None, str | None, str | None, str | None]] = {}
    for event in events:
        timestamp_ns = _timestamp_to_ns(event.timestamp)
        if timestamp_ns < start_ns or timestamp_ns >= end_ns:
            continue
        if event.instrument not in bbo_instruments:
            continue

        snapshot = _book_snapshot(event)
        bbo = (
            snapshot.get(("bid", "price", 0)),
            snapshot.get(("bid", "quantity", 0)),
            snapshot.get(("ask", "price", 0)),
            snapshot.get(("ask", "quantity", 0)),
        )
        if bbo == last_bbo_by_instrument.get(event.instrument):
            continue
        last_bbo_by_instrument[event.instrument] = bbo

        row = {"timestamp": _canonical_timestamp(event.timestamp)}
        for signal in signals:
            column = _book_field_column(signal)
            row[column] = snapshot.get(
                (signal["side"], signal["field"], int(signal["level"])),
                "",
            )
        rows.append(row)

    columns = ["timestamp", *[_book_field_column(signal) for signal in signals]]
    with Path(output_path).open("w", newline="") as handle:
        writer = csv.DictWriter(handle, fieldnames=columns, lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


def _book_snapshot(event: BookSnapshotEvent) -> dict[tuple[str, str, int], str]:
    bids = sorted(event.bids, key=lambda level: Decimal(level[0]), reverse=True)
    asks = sorted(event.asks, key=lambda level: Decimal(level[0]))
    values: dict[tuple[str, str, int], str] = {}
    for side, levels in [("bid", bids), ("ask", asks)]:
        for index, level in enumerate(levels):
            values[(side, "price", index)] = str(level[0])
            values[(side, "quantity", index)] = str(level[1])
    return values


def _book_field_column(signal: Mapping[str, Any]) -> str:
    if signal.get("type") != "BookField":
        raise ValueError(f"unsupported signal for CSV book capture: {signal.get('type')}")
    return f"best_{signal['side']}_{signal['field']}_{signal['level']}"


def _timestamp_to_ns(value: int | str) -> int:
    if isinstance(value, int):
        return value
    return int(_parse_timestamp(value).timestamp() * 1_000_000_000)


def _canonical_timestamp(value: str) -> str:
    return _parse_timestamp(value).isoformat().replace("+00:00", "Z")


def _parse_timestamp(value: str) -> datetime:
    normalized = value.replace(" GMT", "Z")
    if normalized.endswith("Z"):
        normalized = normalized[:-1] + "+00:00"
    parsed = datetime.fromisoformat(normalized)
    if parsed.tzinfo is None:
        parsed = parsed.replace(tzinfo=timezone.utc)
    return parsed.astimezone(timezone.utc)
