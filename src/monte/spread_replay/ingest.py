"""Daily ingestion of 50 ms price tables into the spread replay archive."""

from __future__ import annotations

from dataclasses import dataclass
from datetime import date, datetime
import csv
import math
from pathlib import Path
import shutil
import tempfile
from typing import Any, Callable, Mapping, Sequence

import numpy as np

from monte.signal_sampling import ClockSampler, SignalSampling, SignalSamplingSpec
from monte.signals import BookField, PriceForNotional
from monte.spread_replay import config
from monte.spread_replay.archive import (
    PRICE_FIELDS,
    DayLayout,
    DaySeries,
    archive_day_dir,
    day_start_ns,
    parse_date,
    success_marker,
    write_day_archive,
)
from monte.spread_replay.universe import Universe


class InsufficientDiskSpace(RuntimeError):
    """The archive disk is too full to start a new day."""


@dataclass(frozen=True)
class CoinTask:
    coin: str
    instruments: Mapping[str, str]
    divisors: Mapping[str, float]


def plan_day(day: date | str | datetime, universe: Universe) -> list[CoinTask]:
    parse_date(day)
    tasks = []
    for coin in universe.coins:
        instruments = {item.venue: item.instrument_id for item in universe.by_coin[coin]}
        divisors = {item.venue: item.divisor for item in universe.by_coin[coin]}
        tasks.append(CoinTask(coin=coin, instruments=instruments, divisors=divisors))
    return tasks


def ingest_day(
    root: str | Path,
    day: date | str | datetime,
    universe: Universe,
    *,
    workers: int = 1,
    force: bool = False,
    sampler: Callable[..., Any] | None = None,
    market_data_root: str | Path = config.DEFAULT_MARKET_DATA_ROOT,
    layout: DayLayout | None = None,
    batch_size: int = config.COIN_BATCH_SIZE,
) -> Path:
    if workers != 1:
        raise ValueError("workers > 1 is the next task")
    layout = layout or DayLayout()
    day = parse_date(day)
    root = Path(root)
    free = _free_bytes(root)
    if free < config.ARCHIVE_MIN_FREE_BYTES:
        raise InsufficientDiskSpace(
            f"archive root {root} has {free / 1024**3:.1f} GiB free; "
            f"need at least {config.ARCHIVE_MIN_FREE_BYTES / 1024**3:.0f} GiB"
        )

    marker = success_marker(root, day)
    if marker.is_file() and not force:
        return marker

    sample = sampler if sampler is not None else SignalSampling.run
    tasks = plan_day(day, universe)
    day_path = archive_day_dir(root, day)
    day_path.mkdir(parents=True, exist_ok=True)
    build = Path(tempfile.mkdtemp(prefix=".build-", dir=day_path))
    try:
        for batch_index, offset in enumerate(range(0, len(tasks), batch_size)):
            batch = tasks[offset : offset + batch_size]
            signals, groups = _signals_for(batch)
            for chunk in range(layout.chunks):
                chunk_start = day_start_ns(day) + chunk * layout.chunk_ns
                chunk_end = chunk_start + layout.chunk_ns
                table = build / f"b{batch_index:02d}_c{chunk:03d}.csv"
                spec = SignalSamplingSpec(
                    signals=signals,
                    output_signals=signals,
                    samplers=[ClockSampler(layout.grid_ms)],
                    init_ts=chunk_start,
                    start_ts=chunk_start,
                    end_ts=chunk_end,
                    output_path=table,
                    output_format="csv",
                )
                sample(spec, env={"MARKET_DATA_ROOT": str(market_data_root)})
                if not table.is_file():
                    raise RuntimeError(f"sampler wrote no table for {day} chunk {chunk}")
                _consume_table(
                    table,
                    groups,
                    [_signal_column(signal) for signal in signals],
                    len(spec.samplers),
                    layout,
                    chunk_start,
                    build,
                )
                table.unlink()

        series = _read_build(build, tasks, layout)
        return write_day_archive(root, day, series, layout, force=force)
    finally:
        shutil.rmtree(build, ignore_errors=True)


def _signals_for(batch: Sequence[CoinTask]) -> tuple[list[Any], list[tuple[str, str, float, int]]]:
    signals: list[Any] = []
    groups: list[tuple[str, str, float, int]] = []
    for task in batch:
        for venue, instrument in task.instruments.items():
            base = len(signals)
            signals.extend(
                (
                    PriceForNotional(instrument, config.NOTIONAL_USD, metric="bid"),
                    PriceForNotional(instrument, config.NOTIONAL_USD, metric="ask"),
                    BookField(instrument, side="bid", field="price", level=0),
                    BookField(instrument, side="ask", field="price", level=0),
                )
            )
            groups.append((task.coin, venue, task.divisors[venue], base))
    return signals, groups


def _signal_column(signal: Any) -> str:
    data = signal.to_json()
    if data.get("type") == "BookField":
        side = data.get("side")
        field = data.get("field")
        level = data.get("level")
        if side is not None and field is not None and level is not None:
            return f"best_{side}_{field}_{level}"
    return str(data.get("id") or signal.id)


def _consume_table(
    path: Path,
    groups: Sequence[tuple[str, str, float, int]],
    signal_columns: Sequence[str],
    sampler_count: int,
    layout: DayLayout,
    chunk_start: int,
    build: Path,
) -> None:
    samples = layout.samples_per_chunk
    arrays: dict[tuple[str, str], dict[str, np.ndarray]] = {}
    for coin, venue, _, _ in groups:
        arrays[(venue, coin)] = {
            name: np.empty(samples, dtype=np.float32) for name in PRICE_FIELDS
        }
        arrays[(venue, coin)]["valid"] = np.empty(samples, dtype=np.uint8)

    with path.open(newline="", encoding="utf-8") as handle:
        reader = csv.reader(handle)
        header = next(reader)
        expected_columns = 1 + sampler_count + len(signal_columns)
        if len(header) != expected_columns:
            raise ValueError(
                f"{path.name} has {len(header)} columns, expected {expected_columns} "
                f"(timestamp + {sampler_count} samplers + {len(signal_columns)} signals)"
            )
        if header[0] != "timestamp":
            raise ValueError(f"{path.name} first column is {header[0]!r}, expected 'timestamp'")
        if len(signal_columns) != 4 * len(groups):
            raise ValueError(f"{path.name} has {len(signal_columns)} signal columns for {len(groups)} groups")
        for index, expected in enumerate(signal_columns):
            position = 1 + sampler_count + index
            if header[position] != expected:
                raise ValueError(
                    f"{path.name} column {position} is {header[position]!r}, expected {expected!r}"
                )
        row_index = 0
        for row in reader:
            if row_index >= samples:
                raise ValueError(f"{path.name} has more than {samples} rows")
            expected_ts = chunk_start + (row_index + 1) * layout.grid_ns
            if int(row[0]) != expected_ts:
                raise ValueError(
                    f"{path.name} row {row_index} has timestamp {row[0]}, expected {expected_ts}"
                )
            for coin, venue, divisor, base in groups:
                values = arrays[(venue, coin)]
                pfn_bid = _number(row[1 + sampler_count + base])
                pfn_ask = _number(row[1 + sampler_count + base + 1])
                top_bid = _number(row[1 + sampler_count + base + 2])
                top_ask = _number(row[1 + sampler_count + base + 3])
                values["pfn_bid"][row_index] = pfn_bid / divisor
                values["pfn_ask"][row_index] = pfn_ask / divisor
                values["top_bid"][row_index] = top_bid / divisor
                values["top_ask"][row_index] = top_ask / divisor
                valid = (
                    not math.isnan(pfn_bid)
                    and not math.isnan(pfn_ask)
                    and pfn_bid > 0
                    and pfn_ask > 0
                )
                values["valid"][row_index] = 1 if valid else 0
            row_index += 1
        if row_index != samples:
            raise ValueError(f"{path.name} has {row_index} rows, expected {samples}")

    for (venue, coin), values in arrays.items():
        for name in PRICE_FIELDS:
            _append(build, venue, coin, name, values[name])
        _append(build, venue, coin, "valid", values["valid"])


def _number(text: str) -> float:
    if not text:
        return math.nan
    try:
        return float(text)
    except ValueError as error:
        raise ValueError(f"invalid price {text!r}") from error


def _append(build: Path, venue: str, coin: str, name: str, values: np.ndarray) -> None:
    path = build / "raw" / venue / coin / f"{name}.bin"
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("ab") as handle:
        values.tofile(handle)


def _read_build(
    build: Path, tasks: Sequence[CoinTask], layout: DayLayout
) -> dict[tuple[str, str], DaySeries]:
    series: dict[tuple[str, str], DaySeries] = {}
    for task in tasks:
        for venue in task.instruments:
            arrays = {}
            for name in (*PRICE_FIELDS, "valid"):
                dtype = np.uint8 if name == "valid" else np.float32
                path = build / "raw" / venue / task.coin / f"{name}.bin"
                expected = layout.rows * np.dtype(dtype).itemsize
                if not path.is_file() or path.stat().st_size != expected:
                    raise RuntimeError(
                        f"incomplete raw table for {venue}/{task.coin}/{name}"
                    )
                arrays[name] = np.memmap(path, dtype=dtype, mode="r")
            series[(venue, task.coin)] = DaySeries(**arrays)
    return series


def _free_bytes(root: Path) -> int:
    path = root
    while not path.exists():
        if path.parent == path:
            break
        path = path.parent
    return shutil.disk_usage(path).free
