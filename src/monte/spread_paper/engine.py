"""Pure quote-driven state machine for the cross-venue spread paper engine."""

from __future__ import annotations

from dataclasses import dataclass
from typing import Iterable, Mapping, Sequence

SELL_B_BUY_A = "sell_b_buy_a"
SELL_A_BUY_B = "sell_a_buy_b"
DIRECTIONS = (SELL_B_BUY_A, SELL_A_BUY_B)

BOTH_NOW = "both_now"
BOTH_NEXT = "both_next"
ONE_LEG = "one_leg"
SCENARIOS = (BOTH_NOW, BOTH_NEXT, ONE_LEG)

CONVERGED = "converged"
TIME_STOP = "time_stop"
SPREAD_STOP = "spread_stop"
OPEN_AT_END = "open_at_end"

FILL_PRICE_VWAP = "vwap"
FILL_PRICE_TOP = "top"

Levels = tuple[tuple[float, float], ...]
LEVEL_COLUMNS = ("bids_a", "asks_a", "bids_b", "asks_b")

QUOTE_COLUMNS = (
    "ts",
    "coin",
    "venue_a",
    "bid_a",
    "ask_a",
    "bid_sz_usd_a",
    "ask_sz_usd_a",
    "fund_bph_a",
    "venue_b",
    "bid_b",
    "ask_b",
    "bid_sz_usd_b",
    "ask_sz_usd_b",
    "fund_bph_b",
    "bids_a",
    "asks_a",
    "bids_b",
    "asks_b",
)


def format_levels(levels: Sequence[tuple[float, float]]) -> str:
    """Serialize (price, usd) levels as 'px:usd;px:usd;...'."""
    return ";".join(f"{price}:{size_usd}" for price, size_usd in levels)


def parse_levels(text: str) -> Levels:
    """Parse 'px:usd;px:usd;...' levels; empty or malformed parts are dropped."""
    levels: list[tuple[float, float]] = []
    for part in text.split(";"):
        part = part.strip()
        if not part:
            continue
        try:
            price_text, size_text = part.split(":", 1)
            price = float(price_text)
            size_usd = float(size_text)
        except ValueError:
            continue
        if price > 0 and size_usd > 0:
            levels.append((price, size_usd))
    return tuple(levels)


@dataclass(frozen=True)
class Snapshot:
    """One paired book sample for a coin on venues a and b."""

    ts: int
    coin: str
    venue_a: str
    bid_a: float
    ask_a: float
    bid_sz_usd_a: float
    ask_sz_usd_a: float
    fund_bph_a: float
    venue_b: str
    bid_b: float
    ask_b: float
    bid_sz_usd_b: float
    ask_sz_usd_b: float
    fund_bph_b: float
    bids_a: Levels = ()
    asks_a: Levels = ()
    bids_b: Levels = ()
    asks_b: Levels = ()

    def to_csv_row(self) -> dict[str, object]:
        row = {column: getattr(self, column) for column in QUOTE_COLUMNS}
        for column in LEVEL_COLUMNS:
            row[column] = format_levels(getattr(self, column))
        return row


@dataclass(frozen=True)
class Trade:
    """One closed virtual round trip."""

    coin: str
    scenario: str
    enter_bps: float
    direction: str
    t_signal: int
    t_open: int
    t_close: int
    signal_bps: float
    open_bps: float
    close_bps: float
    exit_reason: str
    max_adverse_bps: float
    fee_bps: float
    funding_bps: float
    net_bps: float
    notional_usd: float
    net_usd: float
    depth_ok: bool
    fill_price: str

    def to_dict(self) -> dict[str, object]:
        return {
            "coin": self.coin,
            "scenario": self.scenario,
            "enter_bps": self.enter_bps,
            "direction": self.direction,
            "t_signal": self.t_signal,
            "t_open": self.t_open,
            "t_close": self.t_close,
            "signal_bps": self.signal_bps,
            "open_bps": self.open_bps,
            "close_bps": self.close_bps,
            "exit_reason": self.exit_reason,
            "max_adverse_bps": self.max_adverse_bps,
            "fee_bps": self.fee_bps,
            "funding_bps": self.funding_bps,
            "net_bps": self.net_bps,
            "notional_usd": self.notional_usd,
            "net_usd": self.net_usd,
            "depth_ok": self.depth_ok,
            "fill_price": self.fill_price,
        }


def fill_vwap(
    levels: Sequence[tuple[float, float]], notional_usd: float
) -> tuple[float, float]:
    """Walk levels best to worst; return (average price, USD filled).

    Stops once 'notional_usd' is filled. If the book side is too thin, the
    average is over the part that can fill and the second value says how
    much that was.
    """
    remaining = notional_usd
    cost = 0.0
    filled = 0.0
    for price, size_usd in levels:
        if remaining <= 0:
            break
        take = min(remaining, size_usd)
        if take <= 0:
            continue
        cost += take * price
        filled += take
        remaining -= take
    if filled <= 0:
        return 0.0, 0.0
    return cost / filled, filled


def _fill_price(
    levels: Levels,
    top_price: float,
    fill_price: str,
    notional_usd: float,
) -> float:
    if fill_price == FILL_PRICE_VWAP and levels:
        price, filled = fill_vwap(levels, notional_usd)
        if filled > 0 and price > 0:
            return price
    return top_price


def entry_spread_bps(
    direction: str,
    snapshot: Snapshot,
    *,
    fill_price: str = FILL_PRICE_VWAP,
    notional_usd: float = 1_000.0,
) -> float:
    """Executable entry spread in bps for a direction at this snapshot."""
    if direction == SELL_B_BUY_A:
        buy = _fill_price(snapshot.asks_a, snapshot.ask_a, fill_price, notional_usd)
        sell = _fill_price(snapshot.bids_b, snapshot.bid_b, fill_price, notional_usd)
        return (sell / buy - 1.0) * 1e4
    buy = _fill_price(snapshot.asks_b, snapshot.ask_b, fill_price, notional_usd)
    sell = _fill_price(snapshot.bids_a, snapshot.bid_a, fill_price, notional_usd)
    return (sell / buy - 1.0) * 1e4


def quote_width_bps(snapshot: Snapshot) -> float:
    """Sum of both venues' top-of-book widths in bps; inf if a mid is invalid."""
    mid_a = (snapshot.bid_a + snapshot.ask_a) / 2.0
    mid_b = (snapshot.bid_b + snapshot.ask_b) / 2.0
    if mid_a <= 0 or mid_b <= 0:
        return float("inf")
    return (
        (snapshot.ask_a - snapshot.bid_a) / mid_a
        + (snapshot.ask_b - snapshot.bid_b) / mid_b
    ) * 1e4


def exit_spread_bps(
    direction: str,
    snapshot: Snapshot,
    *,
    fill_price: str = FILL_PRICE_VWAP,
    notional_usd: float = 1_000.0,
) -> float:
    """Spread paid to unwind a position in bps at this snapshot."""
    if direction == SELL_B_BUY_A:
        buy = _fill_price(snapshot.asks_b, snapshot.ask_b, fill_price, notional_usd)
        sell = _fill_price(snapshot.bids_a, snapshot.bid_a, fill_price, notional_usd)
        return (buy / sell - 1.0) * 1e4
    buy = _fill_price(snapshot.asks_a, snapshot.ask_a, fill_price, notional_usd)
    sell = _fill_price(snapshot.bids_b, snapshot.bid_b, fill_price, notional_usd)
    return (buy / sell - 1.0) * 1e4


def funding_bps(direction: str, snapshot: Snapshot) -> float:
    """Hourly funding received by this position; short leg minus long leg."""
    if direction == SELL_B_BUY_A:
        return snapshot.fund_bph_b - snapshot.fund_bph_a
    return snapshot.fund_bph_a - snapshot.fund_bph_b


def _side_depth(levels: Levels, top_sz_usd: float) -> float:
    if levels:
        return sum(size_usd for _, size_usd in levels)
    return top_sz_usd


def depth_ok(direction: str, snapshot: Snapshot, notional_usd: float) -> bool:
    """Whether both legs' consumed book side depth covers the notional."""
    if direction == SELL_B_BUY_A:
        return (
            _side_depth(snapshot.bids_b, snapshot.bid_sz_usd_b) >= notional_usd
            and _side_depth(snapshot.asks_a, snapshot.ask_sz_usd_a) >= notional_usd
        )
    return (
        _side_depth(snapshot.bids_a, snapshot.bid_sz_usd_a) >= notional_usd
        and _side_depth(snapshot.asks_b, snapshot.ask_sz_usd_b) >= notional_usd
    )


def _signal(snapshot: Snapshot, fill_price: str, notional_usd: float) -> tuple[str, float]:
    b_buy_a = entry_spread_bps(
        SELL_B_BUY_A, snapshot, fill_price=fill_price, notional_usd=notional_usd
    )
    a_buy_b = entry_spread_bps(
        SELL_A_BUY_B, snapshot, fill_price=fill_price, notional_usd=notional_usd
    )
    if b_buy_a >= a_buy_b:
        return SELL_B_BUY_A, b_buy_a
    return SELL_A_BUY_B, a_buy_b


@dataclass
class _Pending:
    scenario: str
    enter_bps: float
    direction: str
    t_signal: int
    signal_bps: float
    depth_ok: bool
    b_fill_price: float
    remaining_polls: int


@dataclass
class _Position:
    scenario: str
    enter_bps: float
    direction: str
    t_signal: int
    t_open: int
    signal_bps: float
    open_bps: float
    depth_ok: bool
    last_ts: int
    funding_bps: float = 0.0
    max_adverse_bps: float = 0.0


PositionKey = tuple[str, str, float]


class SpreadPaperEngine:
    """Turns paired quote snapshots into virtual round trips."""

    def __init__(
        self,
        *,
        coins: Sequence[str],
        enter_bps: Sequence[float] = (20.0, 30.0, 50.0),
        scenarios: Sequence[str] = SCENARIOS,
        exit_bps: float = 5.0,
        time_stop_s: float = 14_400.0,
        spread_stop_bps: float = 100.0,
        max_quote_width_bps: float = 20.0,
        stop_cooldown_s: float = 600.0,
        one_leg_delay_polls: int = 1,
        notional_usd: float = 1_000.0,
        fill_price: str = FILL_PRICE_VWAP,
        fees: Mapping[str, Mapping[str, float]] | None = None,
    ) -> None:
        self._coins = tuple(coins)
        self._enter_bps = tuple(float(value) for value in enter_bps)
        self._scenarios = tuple(scenarios)
        self._exit_bps = float(exit_bps)
        self._time_stop_s = float(time_stop_s)
        self._spread_stop_bps = float(spread_stop_bps)
        self._max_quote_width_bps = float(max_quote_width_bps)
        self._stop_cooldown_s = float(stop_cooldown_s)
        self._one_leg_delay_polls = int(one_leg_delay_polls)
        self._notional_usd = float(notional_usd)
        self._fill_price = fill_price
        fees = fees or {}
        taker_a = float(fees.get("OKX", {}).get("taker_bps", 5.0))
        taker_b = float(fees.get("HYPERLIQUID", {}).get("taker_bps", 4.5))
        self._fee_bps = 2.0 * (taker_a + taker_b)
        self._positions: dict[PositionKey, _Position] = {}
        self._pending: dict[PositionKey, _Pending] = {}
        self._last_snapshot: dict[str, Snapshot] = {}
        self._last_spread_stop: dict[str, int] = {}

    @property
    def open_positions(self) -> int:
        return len(self._positions)

    def coins_with_open_or_pending(self) -> frozenset[str]:
        """Coins that must stay hot: any open position or pending leg."""
        return frozenset(key[0] for key in (*self._positions, *self._pending))

    def add_coins(self, coins: Sequence[str]) -> None:
        """Extend the accepted coin set without touching existing state."""
        self._coins = tuple(dict.fromkeys((*self._coins, *coins)))

    def feed(self, snapshot: Snapshot) -> list[Trade]:
        """Process one snapshot and return trades closed by it."""
        if snapshot.coin not in self._coins:
            return []
        trades = self._update_positions(snapshot)
        trades.extend(self._fill_pending(snapshot))
        self._last_snapshot[snapshot.coin] = snapshot
        trades.extend(self._detect_signals(snapshot))
        return trades

    def finish(self) -> list[Trade]:
        """Close every open position at the latest snapshot for its coin."""
        trades: list[Trade] = []
        for key, position in list(self._positions.items()):
            snapshot = self._last_snapshot[key[0]]
            close_bps = exit_spread_bps(
                position.direction,
                snapshot,
                fill_price=self._fill_price,
                notional_usd=self._notional_usd,
            )
            adverse = close_bps - position.open_bps
            position.max_adverse_bps = max(position.max_adverse_bps, adverse, 0.0)
            trades.append(self._close(key, position, snapshot.ts, close_bps, OPEN_AT_END))
        self._pending.clear()
        return trades

    def _update_positions(self, snapshot: Snapshot) -> list[Trade]:
        trades: list[Trade] = []
        for key, position in list(self._positions.items()):
            if key[0] != snapshot.coin:
                continue
            close_bps = exit_spread_bps(
                position.direction,
                snapshot,
                fill_price=self._fill_price,
                notional_usd=self._notional_usd,
            )
            adverse = close_bps - position.open_bps
            position.max_adverse_bps = max(position.max_adverse_bps, adverse, 0.0)
            hours = (snapshot.ts - position.last_ts) / 3600.0
            position.funding_bps += funding_bps(position.direction, snapshot) * hours
            position.last_ts = snapshot.ts
            if close_bps <= self._exit_bps:
                reason = CONVERGED
            elif snapshot.ts - position.t_open >= self._time_stop_s:
                reason = TIME_STOP
            elif adverse >= self._spread_stop_bps:
                reason = SPREAD_STOP
            else:
                continue
            if reason == SPREAD_STOP:
                self._last_spread_stop[snapshot.coin] = snapshot.ts
            trades.append(self._close(key, position, snapshot.ts, close_bps, reason))
        return trades

    def _fill_pending(self, snapshot: Snapshot) -> list[Trade]:
        trades: list[Trade] = []
        for key, pending in list(self._pending.items()):
            if key[0] != snapshot.coin:
                continue
            if pending.scenario == BOTH_NEXT:
                open_bps = entry_spread_bps(
                    pending.direction,
                    snapshot,
                    fill_price=self._fill_price,
                    notional_usd=self._notional_usd,
                )
            else:
                pending.remaining_polls -= 1
                if pending.remaining_polls > 0:
                    continue
                if pending.direction == SELL_B_BUY_A:
                    a_fill = _fill_price(
                        snapshot.asks_a,
                        snapshot.ask_a,
                        self._fill_price,
                        self._notional_usd,
                    )
                    open_bps = (pending.b_fill_price / a_fill - 1.0) * 1e4
                else:
                    a_fill = _fill_price(
                        snapshot.bids_a,
                        snapshot.bid_a,
                        self._fill_price,
                        self._notional_usd,
                    )
                    open_bps = (a_fill / pending.b_fill_price - 1.0) * 1e4
            del self._pending[key]
            self._positions[key] = _Position(
                scenario=pending.scenario,
                enter_bps=pending.enter_bps,
                direction=pending.direction,
                t_signal=pending.t_signal,
                t_open=snapshot.ts,
                signal_bps=pending.signal_bps,
                open_bps=open_bps,
                depth_ok=pending.depth_ok,
                last_ts=snapshot.ts,
            )
        return trades

    def _detect_signals(self, snapshot: Snapshot) -> list[Trade]:
        trades: list[Trade] = []
        if quote_width_bps(snapshot) > self._max_quote_width_bps:
            return trades
        last_stop = self._last_spread_stop.get(snapshot.coin)
        if last_stop is not None and snapshot.ts - last_stop < self._stop_cooldown_s:
            return trades
        direction, signal = _signal(snapshot, self._fill_price, self._notional_usd)
        for scenario in self._scenarios:
            for threshold in self._enter_bps:
                key: PositionKey = (snapshot.coin, scenario, threshold)
                if key in self._positions or key in self._pending:
                    continue
                if signal < threshold:
                    continue
                ok = depth_ok(direction, snapshot, self._notional_usd)
                if scenario == BOTH_NOW:
                    self._positions[key] = _Position(
                        scenario=scenario,
                        enter_bps=threshold,
                        direction=direction,
                        t_signal=snapshot.ts,
                        t_open=snapshot.ts,
                        signal_bps=signal,
                        open_bps=signal,
                        depth_ok=ok,
                        last_ts=snapshot.ts,
                    )
                    continue
                if direction == SELL_B_BUY_A:
                    b_fill_price = _fill_price(
                        snapshot.bids_b,
                        snapshot.bid_b,
                        self._fill_price,
                        self._notional_usd,
                    )
                else:
                    b_fill_price = _fill_price(
                        snapshot.asks_b,
                        snapshot.ask_b,
                        self._fill_price,
                        self._notional_usd,
                    )
                self._pending[key] = _Pending(
                    scenario=scenario,
                    enter_bps=threshold,
                    direction=direction,
                    t_signal=snapshot.ts,
                    signal_bps=signal,
                    depth_ok=ok,
                    b_fill_price=b_fill_price,
                    remaining_polls=self._one_leg_delay_polls,
                )
        return trades

    def _close(
        self,
        key: PositionKey,
        position: _Position,
        t_close: int,
        close_bps: float,
        reason: str,
    ) -> Trade:
        del self._positions[key]
        gross_bps = position.open_bps - close_bps
        net_bps = gross_bps - self._fee_bps + position.funding_bps
        return Trade(
            coin=key[0],
            scenario=position.scenario,
            enter_bps=position.enter_bps,
            direction=position.direction,
            t_signal=position.t_signal,
            t_open=position.t_open,
            t_close=t_close,
            signal_bps=position.signal_bps,
            open_bps=position.open_bps,
            close_bps=close_bps,
            exit_reason=reason,
            max_adverse_bps=position.max_adverse_bps,
            fee_bps=self._fee_bps,
            funding_bps=position.funding_bps,
            net_bps=net_bps,
            notional_usd=self._notional_usd,
            net_usd=net_bps / 1e4 * self._notional_usd,
            depth_ok=position.depth_ok,
            fill_price=self._fill_price,
        )


def snapshot_from_csv_row(row: Mapping[str, str]) -> Snapshot:
    """Parse one quotes CSV row into a snapshot; level columns may be absent."""
    return Snapshot(
        ts=int(float(row["ts"])),
        coin=row["coin"],
        venue_a=row["venue_a"],
        bid_a=float(row["bid_a"]),
        ask_a=float(row["ask_a"]),
        bid_sz_usd_a=float(row["bid_sz_usd_a"]),
        ask_sz_usd_a=float(row["ask_sz_usd_a"]),
        fund_bph_a=float(row["fund_bph_a"]),
        venue_b=row["venue_b"],
        bid_b=float(row["bid_b"]),
        ask_b=float(row["ask_b"]),
        bid_sz_usd_b=float(row["bid_sz_usd_b"]),
        ask_sz_usd_b=float(row["ask_sz_usd_b"]),
        fund_bph_b=float(row["fund_bph_b"]),
        bids_a=parse_levels(row.get("bids_a") or ""),
        asks_a=parse_levels(row.get("asks_a") or ""),
        bids_b=parse_levels(row.get("bids_b") or ""),
        asks_b=parse_levels(row.get("asks_b") or ""),
    )


def sort_snapshots(snapshots: Iterable[Snapshot]) -> list[Snapshot]:
    """Stable chronological order used by replay."""
    return sorted(snapshots, key=lambda snapshot: snapshot.ts)
