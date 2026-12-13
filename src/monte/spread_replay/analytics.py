"""Spread-replay analytics: spreads, events, simulated trades, norms, frequency.

The input is the in-memory sample table from the daily archive: a duck-typed
object with grid_ms (int), ts_ns (int64 array, one row per sample) and
series mapping (venue, coin) to a dict of float32 arrays pfn_bid, pfn_ask,
top_bid, top_ask plus a uint8 valid array. This module does not import the
archive module; tests build the same object with types.SimpleNamespace.

All spreads are basis points (bps). Fees and thresholds are parameters of
ReplayConfig; the defaults follow the approved replay plan.
"""

from __future__ import annotations

from dataclasses import dataclass, field
from datetime import datetime, timezone
from itertools import combinations
from typing import Any, Mapping, Sequence
import numpy as np

GRID_MS = 50
VENUES = (
    "binance",
    "bybit",
    "bitget",
    "gate",
    "kucoin",
    "lighter",
    "cdc",
    "okx",
    "hl",
)
LABELS = {
    "binance": "BINANCE",
    "bybit": "BYBIT",
    "bitget": "BITGET",
    "gate": "GATE",
    "kucoin": "KUCOIN",
    "lighter": "LIGHTER",
    "cdc": "CDC",
    "okx": "OKX",
    "hl": "HL",
}
# Taker fees in bps, matching the perpetual rows of default_fee_bps in
# crates/venues/src/fees.rs (binance 5, bybit 5.5, okx 5, bitget 6, gate 5,
# kucoin 6, hl 4.5, lighter 2.8, cdc 4). Changing one place means changing the
# other; tests/test_spread_replay.py parses fees.rs and fails when they drift.
TAKER_BPS = {
    "okx": 5.0,
    "hl": 4.5,
    "binance": 5.0,
    "bybit": 5.5,
    "bitget": 6.0,
    "gate": 5.0,
    "kucoin": 6.0,
    "lighter": 2.8,
    "cdc": 4.0,
}
LATENCY_MS = {
    "binance": 86.7,
    "bybit": 91.4,
    "bitget": 118.85,
    "gate": 77.8,
    "kucoin": 90.95,
    "lighter": 102.7,
    "cdc": 105.05,
    "okx": 97.2,
    "hl": 500.0,
}
EXCLUDED_COINS = frozenset({"ZETA"})
NS_PER_DAY = 86_400_000_000_000


@dataclass(frozen=True)
class ReplayConfig:
    """Knobs of the replay calculation; defaults mirror the CLD-0042 rules."""

    venues: tuple[str, ...] = VENUES
    exclude_coins: frozenset[str] = EXCLUDED_COINS
    min_common_coins: int = 10
    notional_usd: float = 1000.0
    fee_tiers_bps: tuple[float, float, float] = (19.0, 12.0, 6.0)
    taker_bps: Mapping[str, float] = field(default_factory=lambda: dict(TAKER_BPS))
    latency_ms: Mapping[str, float] = field(default_factory=lambda: dict(LATENCY_MS))
    width_bps: float = 20.0
    entry_bps: float = 20.0
    trade_start_ns: int | None = None
    take_profit_bps: float = 20.0
    stop_loss_bps: float = -100.0
    cooldown_s: float = 600.0
    e12_bps: float = 12.0
    g12_bps: float = 12.0
    roll_bucket_ms: float = 60_000.0
    roll_lookback_minutes: int = 60
    roll_min_minutes: int = 10
    freq_bps: tuple[float, float] = (10.0, 20.0)


@dataclass(frozen=True)
class PreparedPair:
    coin: str
    a: str
    b: str
    grid_ms: int
    ts_ns: np.ndarray
    a_pfn_bid: np.ndarray
    a_pfn_ask: np.ndarray
    b_pfn_bid: np.ndarray
    b_pfn_ask: np.ndarray
    a_top_bid: np.ndarray
    a_top_ask: np.ndarray
    b_top_bid: np.ndarray
    b_top_ask: np.ndarray
    a_valid: np.ndarray
    b_valid: np.ndarray
    x: np.ndarray
    y: np.ndarray
    s: np.ndarray
    vv: np.ndarray
    fl: np.ndarray
    direction: np.ndarray
    exit_1: np.ndarray
    exit_2: np.ndarray


@dataclass(frozen=True)
class EventRuns:
    starts: np.ndarray
    lengths: np.ndarray
    directions: np.ndarray


@dataclass(frozen=True)
class Trade:
    coin: str
    direction: int
    entry_bps: float
    exit_bps: float
    cap_bps: float
    kind: str
    hold_s: float
    entry_index: int
    exit_index: int
    day: str


@dataclass(frozen=True)
class EventFrequency:
    threshold_bps: float
    filtered: bool
    events: int
    events_per_hour: float
    median_duration_ms: float
    starts: np.ndarray
    lengths: np.ndarray


def combo_label(a: str, b: str) -> str:
    return f"{LABELS.get(a, a.upper())}-{LABELS.get(b, b.upper())}"


def utc_day(ts_ns: int) -> str:
    return datetime.fromtimestamp(int(ts_ns) // 1_000_000_000, tz=timezone.utc).strftime("%Y-%m-%d")


def window_hours(window: Any, start_index: int = 0) -> float:
    n = int(np.asarray(window.ts_ns).size) - start_index
    return n * float(window.grid_ms) / 1000.0 / 3600.0


def trade_start_index(window: Any, config: ReplayConfig) -> int:
    """First row that may trade; earlier rows are roll-norm preamble only."""
    if config.trade_start_ns is None:
        return 0
    ts = np.asarray(window.ts_ns, dtype=np.int64)
    return min(int(np.searchsorted(ts, config.trade_start_ns, side="left")), ts.size)


def combo_fee_bps(config: ReplayConfig, a: str, b: str) -> float:
    return 2.0 * (config.taker_bps[a] + config.taker_bps[b])


def latency_steps(config: ReplayConfig, venue: str, grid_ms: int) -> int:
    return int(round(config.latency_ms[venue] / grid_ms))


def prepare_pair(window: Any, coin: str, a: str, b: str, config: ReplayConfig) -> PreparedPair:
    """Compute both spread directions, validity and the first-level width filter."""
    series = window.series
    a_series = series[(a, coin)]
    b_series = series[(b, coin)]
    a_bid = np.asarray(a_series["pfn_bid"], dtype=np.float64)
    a_ask = np.asarray(a_series["pfn_ask"], dtype=np.float64)
    b_bid = np.asarray(b_series["pfn_bid"], dtype=np.float64)
    b_ask = np.asarray(b_series["pfn_ask"], dtype=np.float64)
    a_top_bid = np.asarray(a_series["top_bid"], dtype=np.float64)
    a_top_ask = np.asarray(a_series["top_ask"], dtype=np.float64)
    b_top_bid = np.asarray(b_series["top_bid"], dtype=np.float64)
    b_top_ask = np.asarray(b_series["top_ask"], dtype=np.float64)
    a_valid = np.asarray(a_series["valid"]).astype(bool)
    b_valid = np.asarray(b_series["valid"]).astype(bool)

    with np.errstate(divide="ignore", invalid="ignore"):
        x = (b_bid / a_ask - 1.0) * 1e4
        y = (a_bid / b_ask - 1.0) * 1e4
        a_width = (a_top_ask - a_top_bid) / ((a_top_ask + a_top_bid) * 0.5) * 1e4
        b_width = (b_top_ask - b_top_bid) / ((b_top_ask + b_top_bid) * 0.5) * 1e4
        # Fills use two-leg PriceForNotional, like a real taker fill; the
        # first level only feeds the width filter above.
        exit_1 = (b_ask / a_bid - 1.0) * 1e4
        exit_2 = (a_ask / b_bid - 1.0) * 1e4

    usable = (
        a_valid
        & b_valid
        & (a_bid > 0)
        & (a_ask > 0)
        & (b_bid > 0)
        & (b_ask > 0)
    )
    vv = usable & np.isfinite(x) & np.isfinite(y)
    x = np.where(vv, x, np.nan)
    y = np.where(vv, y, np.nan)
    s = np.where(vv, np.maximum(x, y), np.nan)
    fl = vv & np.isfinite(a_width) & np.isfinite(b_width) & (a_width + b_width <= config.width_bps)
    direction = np.where(x >= y, 1, 2).astype(np.int8)
    return PreparedPair(
        coin=coin,
        a=a,
        b=b,
        grid_ms=int(window.grid_ms),
        ts_ns=np.asarray(window.ts_ns, dtype=np.int64),
        a_pfn_bid=a_bid,
        a_pfn_ask=a_ask,
        b_pfn_bid=b_bid,
        b_pfn_ask=b_ask,
        a_top_bid=a_top_bid,
        a_top_ask=a_top_ask,
        b_top_bid=b_top_bid,
        b_top_ask=b_top_ask,
        a_valid=a_valid,
        b_valid=b_valid,
        x=x,
        y=y,
        s=s,
        vv=vv,
        fl=fl,
        direction=direction,
        exit_1=exit_1,
        exit_2=exit_2,
    )


def entry_condition(
    pair: PreparedPair,
    entry_bps: float,
    norm: float | np.ndarray | None = None,
) -> np.ndarray:
    target = pair.s if norm is None else pair.s - norm
    return pair.fl & np.isfinite(target) & (target >= entry_bps)


def event_runs(cond: np.ndarray, x: np.ndarray, y: np.ndarray) -> EventRuns:
    """Split a condition into runs, breaking on gaps and direction changes."""
    idx = np.flatnonzero(cond)
    if idx.size == 0:
        empty = np.empty(0, dtype=np.int64)
        return EventRuns(empty, empty, np.empty(0, dtype=np.int8))
    gaps = np.diff(idx)
    directions = np.where(x[idx] >= y[idx], 1, 2).astype(np.int8)
    breaks = np.empty(idx.size, dtype=bool)
    breaks[0] = True
    breaks[1:] = (gaps > 1) | (directions[1:] != directions[:-1])
    pos = np.flatnonzero(breaks)
    starts = idx[pos]
    ends = np.concatenate((idx[pos[1:] - 1], [idx[-1]]))
    return EventRuns(starts, ends - starts + 1, directions[pos])


def threshold_runs(cond: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    """Split a condition into contiguous runs without a direction break."""
    idx = np.flatnonzero(cond)
    if idx.size == 0:
        empty = np.empty(0, dtype=np.int64)
        return empty, empty
    gaps = np.diff(idx)
    starts = np.concatenate(([idx[0]], idx[1:][gaps > 1]))
    ends = np.concatenate((idx[:-1][gaps > 1], [idx[-1]]))
    return starts, ends - starts + 1


def fill_index(valid: np.ndarray, target: int, n: int, search: int = 20) -> int:
    """Old fill rule: clip, look up to 20 rows forward, then any row backward."""
    if target >= n:
        target = n - 1
    if target < 0:
        return 0
    for j in range(target, min(target + search, n)):
        if valid[j]:
            return j
    for j in range(target - 1, -1, -1):
        if valid[j]:
            return j
    return -1


def simulate(
    pair: PreparedPair,
    starts: np.ndarray,
    directions: np.ndarray,
    config: ReplayConfig,
    *,
    take_profit_bps: float | None = None,
) -> list[Trade]:
    """Simulate one position at a time, entering at the later leg's delayed row."""
    take_profit = config.take_profit_bps if take_profit_bps is None else take_profit_bps
    n = pair.fl.size
    oi = latency_steps(config, pair.a, pair.grid_ms)
    oj = latency_steps(config, pair.b, pair.grid_ms)
    cooldown_steps = int(round(config.cooldown_s * 1000.0 / pair.grid_ms))
    cooldown = -1
    pos_exit = -1
    trades: list[Trade] = []
    for start, direction in zip(starts, directions):
        sig = int(start)
        direction = int(direction)
        ei = sig + oi
        ej = sig + oj
        ent = max(ei, ej)
        if ent >= n or ent < cooldown or ent <= pos_exit:
            continue
        if not pair.fl[ent] or not pair.a_valid[ei] or not pair.b_valid[ej]:
            continue
        # Both legs fill at the delayed row's PriceForNotional.
        if direction == 1:
            entry = (pair.b_pfn_bid[ej] / pair.a_pfn_ask[ei] - 1.0) * 1e4
        else:
            entry = (pair.a_pfn_bid[ei] / pair.b_pfn_ask[ej] - 1.0) * 1e4
        if not np.isfinite(entry):
            continue
        seg = pair.exit_1[ent:] if direction == 1 else pair.exit_2[ent:]
        cap = entry - seg
        hit = pair.fl[ent:] & ((cap >= take_profit) | (cap <= config.stop_loss_bps))
        j = int(np.argmax(hit))
        if hit[j]:
            trig = ent + j
            kind = "TP" if cap[j] >= take_profit else "SL"
        else:
            valid_after = np.flatnonzero(pair.fl[ent:])
            trig = ent + int(valid_after[-1]) if valid_after.size else ent
            kind = "HOLD"
        xi = fill_index(pair.a_valid, trig + oi, n)
        xj = fill_index(pair.b_valid, trig + oj, n)
        if xi < 0 or xj < 0:
            continue
        # Exit on the opposite side of the same two PriceForNotional legs.
        if direction == 1:
            exit_bps = (pair.b_pfn_ask[xj] / pair.a_pfn_bid[xi] - 1.0) * 1e4
        else:
            exit_bps = (pair.a_pfn_ask[xi] / pair.b_pfn_bid[xj] - 1.0) * 1e4
        trades.append(
            Trade(
                coin=pair.coin,
                direction=direction,
                entry_bps=float(entry),
                exit_bps=float(exit_bps),
                cap_bps=float(entry - exit_bps),
                kind=kind,
                hold_s=float((trig - ent) * pair.grid_ms / 1000.0),
                entry_index=ent,
                exit_index=int(max(xi, xj)),
                day=utc_day(int(pair.ts_ns[ent])),
            )
        )
        pos_exit = int(max(xi, xj))
        if kind == "SL":
            cooldown = pos_exit + cooldown_steps
    return trades


def net_usd(caps: Sequence[float], fee_bps: float, notional_usd: float) -> float:
    return float(sum((cap - fee_bps) * notional_usd / 10_000.0 for cap in caps))


def static_norm(pair: PreparedPair, start_index: int = 0) -> float:
    values = pair.s[start_index:][pair.vv[start_index:]]
    if values.size == 0:
        return float("nan")
    return float(np.median(values))


def _bucket_medians(s: np.ndarray, vv: np.ndarray, bucket_points: int) -> tuple[np.ndarray, np.ndarray, int]:
    n = s.size
    bucket = np.arange(n, dtype=np.int64) // bucket_points
    count = int(bucket[-1]) + 1 if n else 0
    bounds = np.searchsorted(bucket, np.arange(count + 1))
    medians = np.full(count, np.nan)
    for index in range(count):
        lo = bounds[index]
        hi = bounds[index + 1]
        values = s[lo:hi]
        values = values[vv[lo:hi]]
        if values.size:
            medians[index] = np.median(values)
    return bucket, medians, count


def roll_norm(pair: PreparedPair, config: ReplayConfig) -> np.ndarray:
    """Rolling norm: median of the previous 60 one-minute medians, 10 min warmup."""
    bucket_points = max(1, int(round(config.roll_bucket_ms / pair.grid_ms)))
    bucket, medians, count = _bucket_medians(pair.s, pair.vv, bucket_points)
    rolling = np.full(count, np.nan)
    for index in range(count):
        lo = max(0, index - config.roll_lookback_minutes)
        history = medians[lo:index]
        history = history[~np.isnan(history)]
        if history.size >= config.roll_min_minutes:
            rolling[index] = np.median(history)
    return rolling[bucket] if count else np.empty(0, dtype=np.float64)


def frequency(
    pair: PreparedPair,
    config: ReplayConfig,
    threshold_bps: float,
    *,
    filtered: bool,
) -> EventFrequency:
    base = pair.fl if filtered else pair.vv
    starts, lengths = threshold_runs(base & (pair.s >= threshold_bps))
    hours = pair.s.size * pair.grid_ms / 1000.0 / 3600.0
    durations = lengths * pair.grid_ms
    return EventFrequency(
        threshold_bps=float(threshold_bps),
        filtered=filtered,
        events=int(starts.size),
        events_per_hour=float(starts.size / hours) if hours > 0 else 0.0,
        median_duration_ms=float(np.median(durations)) if durations.size else float("nan"),
        starts=starts,
        lengths=lengths,
    )


def venue_combinations(config: ReplayConfig) -> list[tuple[str, str]]:
    return list(combinations(config.venues, 2))
