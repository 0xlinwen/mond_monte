"""Public best-bid/best-ask venue adapters for the spread paper engine."""

from __future__ import annotations

from dataclasses import dataclass
import json
import time
from typing import Any, Mapping, Protocol, Sequence
from urllib.error import URLError
from urllib.request import Request, urlopen

OKX_TICKERS_URL = "https://www.okx.com/api/v5/market/tickers?instType=SWAP"
OKX_INSTRUMENTS_URL = "https://www.okx.com/api/v5/public/instruments?instType=SWAP"
OKX_FUNDING_URL = "https://www.okx.com/api/v5/public/funding-rate?instId={inst_id}"
HYPERLIQUID_INFO_URL = "https://api.hyperliquid.xyz/info"
USER_AGENT = "market-data-client/1.0"
FUNDING_CACHE_S = 600.0
DEFAULT_FUNDING_INTERVAL_H = 8.0


@dataclass(frozen=True)
class Quote:
    """One venue's top of book and hourly funding rate.

    Sizes are notional in USD. 'fund_bph' is the hourly funding rate in
    basis points; a positive value means longs pay shorts.
    """

    bid: float
    ask: float
    bid_sz_usd: float
    ask_sz_usd: float
    fund_bph: float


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


def parse_okx_tickers(payload: Mapping[str, Any]) -> dict[str, tuple[float, float, float, float]]:
    """Return instId -> (bid, ask, bid_sz_contracts, ask_sz_contracts)."""
    result: dict[str, tuple[float, float, float, float]] = {}
    for row in payload.get("data") or []:
        try:
            inst_id = str(row["instId"])
            bid = float(row["bidPx"])
            ask = float(row["askPx"])
            bid_sz = float(row["bidSz"])
            ask_sz = float(row["askSz"])
        except (KeyError, TypeError, ValueError):
            continue
        result[inst_id] = (bid, ask, bid_sz, ask_sz)
    return result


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


def parse_hl_l2_book(payload: Mapping[str, Any]) -> tuple[float, float, float, float]:
    """Return (bid, ask, bid_sz_coins, ask_sz_coins) from an L2 book response."""
    levels = payload.get("levels")
    if not isinstance(levels, list) or len(levels) < 2:
        raise ValueError("missing Hyperliquid l2Book levels")
    bids, asks = levels[0], levels[1]
    if not bids or not asks:
        raise ValueError("empty Hyperliquid l2Book side")
    bid_level, ask_level = bids[0], asks[0]
    return (
        float(bid_level["px"]),
        float(ask_level["px"]),
        float(bid_level["sz"]),
        float(ask_level["sz"]),
    )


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

    def __init__(self, timeout: float = 10.0, funding_cache_s: float = FUNDING_CACHE_S) -> None:
        self._timeout = timeout
        self._funding_cache_s = funding_cache_s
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

    def fetch(self, coins: Sequence[str]) -> dict[str, Quote]:
        self.skipped = 0
        self.last_error = None
        try:
            payload = _get_json(OKX_TICKERS_URL, self._timeout)
        except (OSError, URLError, ValueError) as exc:
            self.last_error = f"OKX tickers: {exc}"
            self.skipped = len(coins)
            return {}
        tickers = parse_okx_tickers(payload)
        now = time.time()
        if not self._instruments or now - self._instruments_at >= self._funding_cache_s:
            self._load_instruments()
        result: dict[str, Quote] = {}
        for inst_id in coins:
            row = tickers.get(inst_id)
            ct_val = self._instruments.get(inst_id)
            if row is None or ct_val is None:
                self.skipped += 1
                continue
            bid, ask, bid_sz, ask_sz = row
            if bid <= 0 or ask <= 0 or bid >= ask:
                self.skipped += 1
                continue
            fund_bph = self._funding_bps(inst_id, now)
            if fund_bph is None:
                self.skipped += 1
                continue
            result[inst_id] = Quote(
                bid=bid,
                ask=ask,
                bid_sz_usd=bid_sz * ct_val * bid,
                ask_sz_usd=ask_sz * ct_val * ask,
                fund_bph=fund_bph,
            )
        return result


class HyperliquidAdapter:
    """Hyperliquid perpetual futures."""

    name = "HYPERLIQUID"

    def __init__(self, timeout: float = 10.0, funding_cache_s: float = FUNDING_CACHE_S) -> None:
        self._timeout = timeout
        self._funding_cache_s = funding_cache_s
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

    def fetch(self, coins: Sequence[str]) -> dict[str, Quote]:
        self.skipped = 0
        self.last_error = None
        now = time.time()
        funding = self._funding_rates(now)
        result: dict[str, Quote] = {}
        for coin in coins:
            fund_bph = funding.get(coin)
            if fund_bph is None:
                self.skipped += 1
                continue
            try:
                payload = _post_json(HYPERLIQUID_INFO_URL, {"type": "l2Book", "coin": coin}, self._timeout)
                bid, ask, bid_sz, ask_sz = parse_hl_l2_book(payload)
            except (OSError, URLError, KeyError, TypeError, ValueError) as exc:
                self.last_error = f"Hyperliquid l2Book {coin}: {exc}"
                self.skipped += 1
                continue
            if bid <= 0 or ask <= 0 or bid >= ask:
                self.skipped += 1
                continue
            result[coin] = Quote(
                bid=bid,
                ask=ask,
                bid_sz_usd=bid_sz * bid,
                ask_sz_usd=ask_sz * ask,
                fund_bph=fund_bph,
            )
        return result
