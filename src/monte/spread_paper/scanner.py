"""Pure planning logic for the two-tier spread scanner.

Tier 1 uses two batch requests per poll to find spread candidates across the
whole shared universe. Tier 2 tracks only the hot coins level by level.
Nothing in this module performs I/O, so every rule here is unit testable.
"""

from __future__ import annotations

from dataclasses import dataclass
from statistics import median
from typing import AbstractSet, Any, Mapping, Sequence

K_PRICE_DIVISOR = 1_000.0
K_SIZE_MULTIPLIER = 1_000.0

SCAN_COLUMNS = (
    "minute_ts",
    "coin",
    "samples",
    "scan_bps_median",
    "scan_bps_max",
    "n_ge_10",
    "n_ge_20",
    "n_ge_30",
    "n_ge_50",
    "hot",
)
SCAN_THRESHOLDS = (10, 20, 30, 50)


@dataclass(frozen=True)
class PoolCoin:
    """One coin shared by both venues, with its Hyperliquid scale factors."""

    coin: str
    okx_inst_id: str
    hl_coin: str
    hl_price_divisor: float = 1.0
    hl_size_multiplier: float = 1.0

    @property
    def scaled(self) -> bool:
        return self.hl_price_divisor != 1.0 or self.hl_size_multiplier != 1.0


def okx_base_coin(inst_id: str) -> str:
    """Return the base symbol of an OKX instId such as 'PEPE-USDT-SWAP'."""
    return inst_id.split("-", 1)[0]


def parse_okx_swap_universe(payload: Mapping[str, Any]) -> list[str]:
    """Return live USDT-margined OKX swap instIds."""
    result: list[str] = []
    for row in payload.get("data") or []:
        if not isinstance(row, Mapping):
            continue
        if str(row.get("state", "")) != "live":
            continue
        inst_id = str(row.get("instId", ""))
        if not inst_id.endswith("-USDT-SWAP"):
            continue
        result.append(inst_id)
    return result


def parse_hl_universe(payload: Any) -> list[str]:
    """Return non-delisted Hyperliquid perp names from metaAndAssetCtxs."""
    if not isinstance(payload, list) or not payload:
        raise ValueError("unexpected Hyperliquid metaAndAssetCtxs response")
    meta = payload[0]
    universe = meta.get("universe") if isinstance(meta, Mapping) else None
    if not isinstance(universe, list):
        raise ValueError("missing Hyperliquid universe")
    result: list[str] = []
    for item in universe:
        if not isinstance(item, Mapping):
            continue
        if item.get("isDelisted"):
            continue
        name = str(item.get("name", ""))
        if name:
            result.append(name)
    return result


def parse_okx_tickers(payload: Mapping[str, Any]) -> dict[str, tuple[float, float]]:
    """Return instId -> (bidPx, askPx) from an OKX tickers response."""
    result: dict[str, tuple[float, float]] = {}
    for row in payload.get("data") or []:
        if not isinstance(row, Mapping):
            continue
        try:
            inst_id = str(row["instId"])
            bid = float(row["bidPx"])
            ask = float(row["askPx"])
        except (KeyError, TypeError, ValueError):
            continue
        if bid > 0 and ask > 0 and bid < ask:
            result[inst_id] = (bid, ask)
    return result


def parse_hl_all_mids(payload: Any) -> dict[str, float]:
    """Return coin -> mid price from a Hyperliquid allMids response.

    Keys starting with '#' or '@' are not spot/perp names and are ignored.
    """
    if not isinstance(payload, Mapping):
        raise ValueError("unexpected Hyperliquid allMids response")
    result: dict[str, float] = {}
    for key, value in payload.items():
        name = str(key)
        if name.startswith("#") or name.startswith("@"):
            continue
        try:
            price = float(value)
        except (TypeError, ValueError):
            continue
        if price > 0:
            result[name] = price
    return result


def pair_universe(okx_inst_ids: Sequence[str], hl_names: Sequence[str]) -> list[PoolCoin]:
    """Pair OKX USDT swaps with Hyperliquid perps by coin name.

    A Hyperliquid 'k' prefix (for example kPEPE) maps to the same OKX coin
    without the prefix, with a 1000x contract-size difference.
    """
    by_base: dict[str, str] = {}
    for inst_id in okx_inst_ids:
        by_base.setdefault(okx_base_coin(inst_id), inst_id)
    pairs: list[PoolCoin] = []
    used: set[str] = set()
    for name in hl_names:
        if name in by_base and name not in used:
            pairs.append(PoolCoin(coin=name, okx_inst_id=by_base[name], hl_coin=name))
            used.add(name)
        elif name.startswith("k") and name[1:] in by_base and name[1:] not in used:
            base = name[1:]
            pairs.append(
                PoolCoin(
                    coin=base,
                    okx_inst_id=by_base[base],
                    hl_coin=name,
                    hl_price_divisor=K_PRICE_DIVISOR,
                    hl_size_multiplier=K_SIZE_MULTIPLIER,
                )
            )
            used.add(base)
    return pairs


def scan_bps(okx_bid: float, okx_ask: float, hl_mid: float) -> float:
    """Optimistic spread from OKX top of book and the Hyperliquid mid."""
    return max(hl_mid / okx_ask - 1.0, okx_bid / hl_mid - 1.0) * 1e4


def scan_spreads(
    pairs: Sequence[PoolCoin],
    okx_prices: Mapping[str, tuple[float, float]],
    hl_mids: Mapping[str, float],
) -> dict[str, float]:
    """Return coin -> scan_bps for pairs quoted on both venues."""
    result: dict[str, float] = {}
    for pair in pairs:
        prices = okx_prices.get(pair.okx_inst_id)
        hl_mid = hl_mids.get(pair.hl_coin)
        if prices is None or hl_mid is None:
            continue
        bid, ask = prices
        result[pair.coin] = scan_bps(bid, ask, hl_mid / pair.hl_price_divisor)
    return result


def mid_diff_pct(okx_bid: float, okx_ask: float, hl_mid: float) -> float:
    """Absolute difference between venue mids, in percent."""
    okx_mid = (okx_bid + okx_ask) / 2.0
    if okx_mid <= 0 or hl_mid <= 0:
        return 0.0
    return abs(hl_mid / okx_mid - 1.0) * 100.0


def filter_pool(
    pairs: Sequence[PoolCoin],
    okx_prices: Mapping[str, tuple[float, float]],
    hl_mids: Mapping[str, float],
    exclude: Sequence[str],
    suspect_pct: float,
) -> tuple[list[PoolCoin], list[tuple[str, float]]]:
    """Drop excluded coins and same-name pairs whose mids differ too much.

    Returns (kept, suspects); suspects holds (coin, difference percent) for
    the log. A pair missing either venue's batch price cannot be screened and
    is not kept, so a refresh with incomplete quotes never widens the pool.
    """
    excluded = set(exclude)
    kept: list[PoolCoin] = []
    suspects: list[tuple[str, float]] = []
    for pair in pairs:
        if pair.coin in excluded or pair.hl_coin in excluded:
            continue
        prices = okx_prices.get(pair.okx_inst_id)
        hl_mid = hl_mids.get(pair.hl_coin)
        if prices is None or hl_mid is None:
            continue
        difference = mid_diff_pct(prices[0], prices[1], hl_mid / pair.hl_price_divisor)
        if difference > suspect_pct:
            suspects.append((pair.coin, difference))
            continue
        kept.append(pair)
    return kept, suspects


class HotSet:
    """Tracks which coins tier 2 should poll level by level.

    A coin becomes hot only after 'confirm_rounds' consecutive scans at or
    above 'enter_bps', so a single noisy scan does not start level-by-level
    tracking. Coins with an open position or a pending leg are never removed.
    Hot coins without either are removed once they have been continuously
    below 'enter_bps' for 'cooldown_s'. A coin that entered the hot set less
    than 'min_hot_s' ago is not displaced by ranking, so each promotion gets
    tracked for a while. When 'max_hot' is full, a new coin can only take the
    slot of a hot coin that has already served 'min_hot_s', has no open or
    pending state, and has a lower recent scan score. Resident coins (the
    configured list) are always hot.
    """

    def __init__(
        self,
        *,
        enter_bps: float = 10.0,
        max_hot: int = 12,
        cooldown_s: float = 600.0,
        confirm_rounds: int = 2,
        min_hot_s: float = 120.0,
        resident: Sequence[str] = (),
    ) -> None:
        self._enter_bps = float(enter_bps)
        self._max_hot = int(max_hot)
        self._cooldown_s = float(cooldown_s)
        self._confirm_rounds = max(1, int(confirm_rounds))
        self._min_hot_s = float(min_hot_s)
        self._resident = frozenset(resident)
        self._hot: set[str] = set(self._resident)
        self._entered: dict[str, float] = {}
        self._above_rounds: dict[str, int] = {}
        self._last_above: dict[str, float] = {}
        self._promotions = 0

    @property
    def coins(self) -> tuple[str, ...]:
        return tuple(sorted(self._hot))

    @property
    def promotions(self) -> int:
        return self._promotions

    def update(
        self,
        ts: float,
        scan_bps: Mapping[str, float],
        locked: AbstractSet[str],
    ) -> tuple[str, ...]:
        """Apply one scan round and return the new hot coin names."""
        for coin in self._above_rounds:
            if coin not in scan_bps:
                self._above_rounds[coin] = 0
        for coin, value in scan_bps.items():
            if value >= self._enter_bps:
                self._last_above[coin] = ts
                self._above_rounds[coin] = self._above_rounds.get(coin, 0) + 1
            else:
                self._above_rounds[coin] = 0

        for coin in sorted(self._hot):
            if coin in self._resident or coin in locked:
                continue
            last = self._last_above.get(coin)
            current = scan_bps.get(coin)
            if current is not None and current >= self._enter_bps:
                continue
            if last is None or ts - last >= self._cooldown_s:
                self._hot.discard(coin)
                self._entered.pop(coin, None)

        must_keep = set(self._resident) | set(locked)
        for coin in self._hot:
            if coin in must_keep:
                continue
            if ts - self._entered.get(coin, ts) < self._min_hot_s:
                must_keep.add(coin)
        newcomers = {
            coin
            for coin, rounds in self._above_rounds.items()
            if rounds >= self._confirm_rounds and coin not in self._hot
        }
        candidates = (self._hot - must_keep) | newcomers
        capacity = max(0, self._max_hot - len(must_keep))
        ranked = sorted(
            candidates,
            key=lambda coin: (-scan_bps.get(coin, float("-inf")), coin),
        )
        new_hot = must_keep | set(ranked[:capacity])
        self._promotions += len(new_hot - self._hot - must_keep)
        for coin in new_hot - self._hot:
            self._entered[coin] = ts
        self._hot = new_hot
        return self.coins


def aggregate_scan_minute(
    minute_ts: int,
    samples: Mapping[str, Sequence[float]],
    hot: AbstractSet[str],
) -> list[dict[str, object]]:
    """Aggregate one minute of scan samples into one row per coin."""
    rows: list[dict[str, object]] = []
    for coin in sorted(samples):
        values = list(samples[coin])
        if not values:
            continue
        row: dict[str, object] = {
            "minute_ts": minute_ts,
            "coin": coin,
            "samples": len(values),
            "scan_bps_median": median(values),
            "scan_bps_max": max(values),
        }
        for threshold in SCAN_THRESHOLDS:
            row[f"n_ge_{threshold}"] = sum(1 for value in values if value >= threshold)
        row["hot"] = 1 if coin in hot else 0
        rows.append(row)
    return rows
