"""Map spread replay coins to the venue instruments the old scripts used."""

from __future__ import annotations

from dataclasses import dataclass
import json
from pathlib import Path
from typing import Any, Mapping

from monte.spread_replay import config


@dataclass(frozen=True)
class Instrument:
    venue: str
    instrument_id: str
    divisor: float


@dataclass(frozen=True)
class Universe:
    coins: tuple[str, ...]
    by_coin: Mapping[str, tuple[Instrument, ...]]

    def venues_for(self, coin: str) -> tuple[str, ...]:
        return tuple(instrument.venue for instrument in self.by_coin[coin])

    @classmethod
    def from_files(cls, pairs_json: str | Path, coverage_json: str | Path) -> "Universe":
        pairs = _read_json(pairs_json)
        coverage = _read_json(coverage_json)
        pairs_by_coin = {pair["coin"]: pair for pair in pairs["pairs"]}
        coins_by_venue = coverage["coins"]
        coins = tuple(sorted(pairs_by_coin))
        by_coin: dict[str, tuple[Instrument, ...]] = {}
        for coin in coins:
            pair = pairs_by_coin[coin]
            instruments = []
            for venue in config.VENUES:
                if venue not in {"okx", "hl"} and venue not in coins_by_venue.get(coin, {}):
                    continue
                instruments.append(
                    Instrument(
                        venue=venue,
                        instrument_id=_instrument(venue, coin, pair, coins_by_venue),
                        divisor=_divisor(venue, coin, pair, coins_by_venue),
                    )
                )
            by_coin[coin] = tuple(instruments)
        return cls(coins=coins, by_coin=by_coin)


def _read_json(path: str | Path) -> Mapping[str, Any]:
    data = json.loads(Path(path).read_text(encoding="utf-8"))
    if not isinstance(data, Mapping):
        raise ValueError(f"{path} must contain a JSON object")
    return data


def _instrument(venue: str, coin: str, pair: Mapping[str, Any], coverage: Mapping[str, Any]) -> str:
    if venue == "okx":
        return "OKX." + str(pair["okx_inst_id"]).split("-", 1)[0] + "USDTP"
    if venue == "hl":
        return "HYPERLIQUID." + str(pair["hl_coin"]).upper() + "USDCP"
    if venue == "binance":
        return "BINANCE." + coin + "USDTP"
    code = _code(venue, coin, coverage)
    if venue in {"bybit", "bitget"}:
        return venue.upper() + "." + code.replace("USDT", "USDTP")
    if venue == "gate":
        return "GATE." + code.replace("_USDT", "USDTP")
    if venue == "kucoin":
        return "KUCOIN." + code.replace("XBT", "BTC").replace("USDTM", "USDTP")
    if venue == "lighter":
        return "LIGHTER." + coin + "USDCP"
    if venue == "cdc":
        return "CDC." + code.replace("USD-PERP", "USDP")
    raise KeyError(venue)


def _divisor(venue: str, coin: str, pair: Mapping[str, Any], coverage: Mapping[str, Any]) -> float:
    if venue == "hl":
        return float(pair["hl_price_divisor"])
    if venue == "okx":
        return 1.0
    return float(coverage[coin][venue]["price_divisor"])


def _code(venue: str, coin: str, coverage: Mapping[str, Any]) -> str:
    try:
        return str(coverage[coin][venue]["code"])
    except KeyError as exc:
        raise KeyError(f"{coin} has no {venue} coverage entry") from exc
