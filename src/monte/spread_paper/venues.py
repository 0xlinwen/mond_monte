"""Public order-book venue adapters for the spread paper engine."""

from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from functools import partial
import json
import time
from typing import Any, Mapping, Protocol, Sequence
from urllib.error import URLError
from urllib.request import Request, urlopen

from monte.spread_paper.scanner import (
    parse_hl_all_mids,
    parse_hl_universe,
    parse_okx_swap_universe,
    parse_okx_tickers,
)

OKX_BOOKS_URL = "https://www.okx.com/api/v5/market/books?instId={inst_id}&sz={depth}"
OKX_INSTRUMENTS_URL = "https://www.okx.com/api/v5/public/instruments?instType=SWAP"
OKX_TICKERS_URL = "https://www.okx.com/api/v5/market/tickers?instType=SWAP"
OKX_FUNDING_URL = "https://www.okx.com/api/v5/public/funding-rate?instId={inst_id}"
HYPERLIQUID_INFO_URL = "https://api.hyperliquid.xyz/info"
USER_AGENT = "market-data-client/1.0"
FUNDING_CACHE_S = 600.0
DEFAULT_FUNDING_INTERVAL_H = 8.0
DEFAULT_DEPTH_LEVELS = 5
MAX_WORKERS = 8

Level = tuple[float, float]


@dataclass(frozen=True)
class Quote:
    """One venue's book depth and hourly funding rate.

    'bid'/'ask' are the top of book; 'bid_sz_usd'/'ask_sz_usd' are the top
    level's notional in USD. 'bids'/'asks' hold up to 'depth_levels'
    (price, usd) levels ordered best to worst. 'fund_bph' is the hourly
    funding rate in basis points; a positive value means longs pay shorts.
    """

    bid: float
    ask: float
    bid_sz_usd: float
    ask_sz_usd: float
    fund_bph: float
    bids: tuple[Level, ...] = ()
    asks: tuple[Level, ...] = ()


class VenueAdapter(Protocol):
    """Fetches quotes for a batch of venue-native symbols."""

    name: str
    skipped: int

    def fetch(self, coins: Sequence[str]) -> dict[str, Quote]: ...


def _get_json(url: str, timeout: float) -> Any:
    request = Request(url, headers={"User-Agent": USER_AGENT, "Accept": "application/json"})
    with urlopen(request, timeout=timeout) as response:
        return json.loads(response.read().decode("utf-8"))


def _post_json(url: str, payload: Mapping[str, Any], timeout: float) -> Any:
    body = json.dumps(payload).encode("utf-8")
    request = Request(
        url,
        data=body,
        headers={
            "User-Agent": USER_AGENT,
            "Content-Type": "application/json",
            "Accept": "application/json",
        },
        method="POST",
    )
    with urlopen(request, timeout=timeout) as response:
        return json.loads(response.read().decode("utf-8"))


def scale_quote(quote: Quote, price_divisor: float, size_multiplier: float) -> Quote:
    """Normalize a k-prefixed Hyperliquid book to the OKX base asset.

    Prices are divided and coin sizes multiplied, which leaves USD notional
    unchanged; the stored levels are already USD, so only their prices move.
    """
    if price_divisor == 1.0 and size_multiplier == 1.0:
        return quote
    return Quote(
        bid=quote.bid / price_divisor,
        ask=quote.ask / price_divisor,
        bid_sz_usd=quote.bid_sz_usd,
        ask_sz_usd=quote.ask_sz_usd,
        fund_bph=quote.fund_bph,
        bids=tuple((price / price_divisor, size_usd) for price, size_usd in quote.bids),
        asks=tuple((price / price_divisor, size_usd) for price, size_usd in quote.asks),
    )


def _parse_okx_side(
    rows: Any, ct_val: float, depth_levels: int
) -> tuple[Level, ...]:
    levels: list[Level] = []
    if not isinstance(rows, list):
        return ()
    for item in rows:
        try:
            price = float(item[0])
            size_contracts = float(item[1])
        except (IndexError, KeyError, TypeError, ValueError):
            continue
        if price <= 0 or size_contracts <= 0:
            continue
        levels.append((price, size_contracts * ct_val * price))
        if len(levels) >= depth_levels:
            break
    return tuple(levels)


def parse_okx_books(
    payload: Mapping[str, Any],
    ct_val: float,
    depth_levels: int = DEFAULT_DEPTH_LEVELS,
) -> tuple[tuple[Level, ...], tuple[Level, ...]]:
    """Return (bids, asks) USD levels from an OKX books response.

    OKX sizes are contracts; multiplying by 'ct_val' (base units per
    contract) and the level price gives USD notional.
    """
    data = payload.get("data") or []
    if not data:
        raise ValueError("empty OKX books response")
    row = data[0]
    if not isinstance(row, Mapping):
        raise ValueError("unexpected OKX books row")
    bids = _parse_okx_side(row.get("bids"), ct_val, depth_levels)
    asks = _parse_okx_side(row.get("asks"), ct_val, depth_levels)
    return bids, asks


def parse_okx_instruments(payload: Mapping[str, Any]) -> dict[str, float]:
    """Return instId -> contract value for OKX swaps."""
    result: dict[str, float] = {}
    for row in payload.get("data") or []:
        try:
            inst_id = str(row["instId"])
            ct_val = float(row["ctVal"])
        except (KeyError, TypeError, ValueError):
            continue
        if ct_val > 0:
            result[inst_id] = ct_val
    return result


def parse_okx_funding(payload: Mapping[str, Any]) -> float:
    """Return the hourly funding rate in bps from a funding-rate response."""
    data = payload.get("data") or []
    if not data:
        raise ValueError("empty OKX funding response")
    row = data[0]
    rate = float(row["fundingRate"])
    interval_h = DEFAULT_FUNDING_INTERVAL_H
    try:
        funding_time = int(row["fundingTime"])
        next_time = int(row["nextFundingTime"])
    except (KeyError, TypeError, ValueError):
        pass
    else:
        if next_time > funding_time > 0:
            interval_h = (next_time - funding_time) / 3_600_000.0
    if interval_h <= 0:
        interval_h = DEFAULT_FUNDING_INTERVAL_H
    return rate * 1e4 / interval_h


def _parse_hl_side(rows: Any, depth_levels: int) -> tuple[Level, ...]:
    levels: list[Level] = []
    if not isinstance(rows, list):
        return ()
    for item in rows:
        try:
            price = float(item["px"])
            size_coins = float(item["sz"])
        except (KeyError, TypeError, ValueError):
            continue
        if price <= 0 or size_coins <= 0:
            continue
        levels.append((price, size_coins * price))
        if len(levels) >= depth_levels:
            break
    return tuple(levels)


def parse_hl_l2_book(
    payload: Mapping[str, Any], depth_levels: int = DEFAULT_DEPTH_LEVELS
) -> tuple[tuple[Level, ...], tuple[Level, ...]]:
    """Return (bids, asks) USD levels from a Hyperliquid l2Book response.

    Levels are already best to worst; sizes are coins, so USD notional is
    size times the level price.
    """
    levels = payload.get("levels")
    if not isinstance(levels, list) or len(levels) < 2:
        raise ValueError("missing Hyperliquid l2Book levels")
    bids = _parse_hl_side(levels[0], depth_levels)
    asks = _parse_hl_side(levels[1], depth_levels)
    if not bids or not asks:
        raise ValueError("empty Hyperliquid l2Book side")
    return bids, asks


def parse_hl_meta_and_asset_ctxs(payload: Any) -> dict[str, float]:
    """Return coin -> hourly funding bps from metaAndAssetCtxs."""
    if not isinstance(payload, list) or len(payload) < 2:
        raise ValueError("unexpected Hyperliquid metaAndAssetCtxs response")
    meta, asset_ctxs = payload[0], payload[1]
    universe = meta.get("universe") if isinstance(meta, Mapping) else None
    if not isinstance(universe, list) or not isinstance(asset_ctxs, list):
        raise ValueError("missing Hyperliquid universe or asset contexts")
    result: dict[str, float] = {}
    for item, ctx in zip(universe, asset_ctxs):
        try:
            result[str(item["name"])] = float(ctx["funding"]) * 1e4
        except (KeyError, TypeError, ValueError):
            continue
    return result


class OKXAdapter:
    """OKX USDT-margined perpetual swaps."""

    name = "OKX"

    def __init__(
        self,
        timeout: float = 10.0,
        funding_cache_s: float = FUNDING_CACHE_S,
        depth_levels: int = DEFAULT_DEPTH_LEVELS,
    ) -> None:
        self._timeout = timeout
        self._funding_cache_s = funding_cache_s
        self._depth_levels = depth_levels
        self._instruments: dict[str, float] = {}
        self._instruments_at = 0.0
        self._funding: dict[str, tuple[float, float]] = {}
        self.skipped = 0
        self.last_error: str | None = None

    def _load_instruments(self) -> None:
        self._instruments_at = time.time()
        try:
            payload = _get_json(OKX_INSTRUMENTS_URL, self._timeout)
        except (OSError, URLError, ValueError) as exc:
            self.last_error = f"OKX instruments: {exc}"
            return
        parsed = parse_okx_instruments(payload)
        if parsed:
            self._instruments.update(parsed)

    def _funding_bps(self, inst_id: str, now: float) -> float | None:
        cached = self._funding.get(inst_id)
        if cached is not None and now < cached[0]:
            return cached[1]
        try:
            payload = _get_json(OKX_FUNDING_URL.format(inst_id=inst_id), self._timeout)
            fund_bph = parse_okx_funding(payload)
        except (OSError, URLError, KeyError, TypeError, ValueError) as exc:
            self.last_error = f"OKX funding {inst_id}: {exc}"
            return None
        self._funding[inst_id] = (now + self._funding_cache_s, fund_bph)
        return fund_bph

    def _fetch_coin(self, inst_id: str, now: float) -> Quote | None:
        ct_val = self._instruments.get(inst_id)
        if ct_val is None:
            return None
        url = OKX_BOOKS_URL.format(inst_id=inst_id, depth=self._depth_levels)
        try:
            payload = _get_json(url, self._timeout)
            bids, asks = parse_okx_books(payload, ct_val, self._depth_levels)
        except (OSError, URLError, KeyError, TypeError, ValueError) as exc:
            self.last_error = f"OKX books {inst_id}: {exc}"
            return None
        if not bids or not asks:
            return None
        bid, bid_sz_usd = bids[0]
        ask, ask_sz_usd = asks[0]
        if bid <= 0 or ask <= 0 or bid >= ask:
            return None
        fund_bph = self._funding_bps(inst_id, now)
        if fund_bph is None:
            return None
        return Quote(
            bid=bid,
            ask=ask,
            bid_sz_usd=bid_sz_usd,
            ask_sz_usd=ask_sz_usd,
            fund_bph=fund_bph,
            bids=bids,
            asks=asks,
        )

    def fetch_bids_asks(self) -> dict[str, tuple[float, float]]:
        """Return instId -> (bidPx, askPx) from the batch tickers endpoint."""
        try:
            payload = _get_json(OKX_TICKERS_URL, self._timeout)
        except (OSError, URLError, ValueError) as exc:
            self.last_error = f"OKX tickers: {exc}"
            return {}
        return parse_okx_tickers(payload)

    def fetch_universe(self) -> list[str]:
        """Return live USDT-margined swap instIds for the scan universe."""
        try:
            payload = _get_json(OKX_INSTRUMENTS_URL, self._timeout)
        except (OSError, URLError, ValueError) as exc:
            self.last_error = f"OKX instruments: {exc}"
            return []
        return parse_okx_swap_universe(payload)

    def fetch(self, coins: Sequence[str]) -> dict[str, Quote]:
        self.skipped = 0
        self.last_error = None
        now = time.time()
        if not self._instruments or now - self._instruments_at >= self._funding_cache_s:
            self._load_instruments()
        if not self._instruments:
            self.skipped = len(coins)
            return {}
        workers = max(1, min(MAX_WORKERS, len(coins)))
        with ThreadPoolExecutor(max_workers=workers) as pool:
            quotes = list(pool.map(partial(self._fetch_coin, now=now), coins))
        result: dict[str, Quote] = {}
        for inst_id, quote in zip(coins, quotes):
            if quote is None:
                self.skipped += 1
                continue
            result[inst_id] = quote
        return result


class HyperliquidAdapter:
    """Hyperliquid perpetual futures."""

    name = "HYPERLIQUID"

    def __init__(
        self,
        timeout: float = 10.0,
        funding_cache_s: float = FUNDING_CACHE_S,
        depth_levels: int = DEFAULT_DEPTH_LEVELS,
    ) -> None:
        self._timeout = timeout
        self._funding_cache_s = funding_cache_s
        self._depth_levels = depth_levels
        self._funding: dict[str, float] = {}
        self._funding_at = 0.0
        self.skipped = 0
        self.last_error: str | None = None

    def _funding_rates(self, now: float) -> dict[str, float]:
        if self._funding and now - self._funding_at < self._funding_cache_s:
            return self._funding
        self._funding_at = now
        try:
            payload = _post_json(HYPERLIQUID_INFO_URL, {"type": "metaAndAssetCtxs"}, self._timeout)
            parsed = parse_hl_meta_and_asset_ctxs(payload)
        except (OSError, URLError, KeyError, TypeError, ValueError) as exc:
            self.last_error = f"Hyperliquid funding: {exc}"
            return {}
        if parsed:
            self._funding = parsed
        return self._funding

    def _fetch_coin(self, coin: str, funding: Mapping[str, float]) -> Quote | None:
        fund_bph = funding.get(coin)
        if fund_bph is None:
            return None
        try:
            payload = _post_json(
                HYPERLIQUID_INFO_URL, {"type": "l2Book", "coin": coin}, self._timeout
            )
            bids, asks = parse_hl_l2_book(payload, self._depth_levels)
        except (OSError, URLError, KeyError, TypeError, ValueError) as exc:
            self.last_error = f"Hyperliquid l2Book {coin}: {exc}"
            return None
        bid, bid_sz_usd = bids[0]
        ask, ask_sz_usd = asks[0]
        if bid <= 0 or ask <= 0 or bid >= ask:
            return None
        return Quote(
            bid=bid,
            ask=ask,
            bid_sz_usd=bid_sz_usd,
            ask_sz_usd=ask_sz_usd,
            fund_bph=fund_bph,
            bids=bids,
            asks=asks,
        )

    def fetch_all_mids(self) -> dict[str, float]:
        """Return coin -> mid price from the batch allMids endpoint."""
        try:
            payload = _post_json(HYPERLIQUID_INFO_URL, {"type": "allMids"}, self._timeout)
        except (OSError, URLError, ValueError) as exc:
            self.last_error = f"Hyperliquid allMids: {exc}"
            return {}
        try:
            return parse_hl_all_mids(payload)
        except ValueError as exc:
            self.last_error = f"Hyperliquid allMids: {exc}"
            return {}

    def fetch_universe(self) -> list[str]:
        """Return non-delisted Hyperliquid perp names for the scan universe."""
        try:
            payload = _post_json(HYPERLIQUID_INFO_URL, {"type": "metaAndAssetCtxs"}, self._timeout)
        except (OSError, URLError, ValueError) as exc:
            self.last_error = f"Hyperliquid universe: {exc}"
            return []
        try:
            return parse_hl_universe(payload)
        except ValueError as exc:
            self.last_error = f"Hyperliquid universe: {exc}"
            return []

    def fetch(self, coins: Sequence[str]) -> dict[str, Quote]:
        self.skipped = 0
        self.last_error = None
        now = time.time()
        funding = self._funding_rates(now)
        if not funding:
            self.skipped = len(coins)
            return {}
        workers = max(1, min(MAX_WORKERS, len(coins)))
        with ThreadPoolExecutor(max_workers=workers) as pool:
            quotes = list(pool.map(partial(self._fetch_coin, funding=funding), coins))
        result: dict[str, Quote] = {}
        for coin, quote in zip(coins, quotes):
            if quote is None:
                self.skipped += 1
                continue
            result[coin] = quote
        return result
