from __future__ import annotations

from dataclasses import dataclass
import json
from typing import Any, Mapping, Sequence

from algo_trading.signals import Signal

from .actors import Actor

JsonObject = dict[str, Any]


@dataclass(frozen=True)
class Strategy:
    actors: Sequence[Actor]
    pnl_monitor_params: Mapping[str, int | float]
    starting_position: int | float = 0
    max_short_position: int | float | None = None
    feeds: Sequence[Mapping[str, Any]] | None = None
    pnl_valuation: Signal | str | None = None

    def to_dict(self) -> JsonObject:
        signal_objects = self._signal_closure()
        payload: JsonObject = {
            "actors": [actor.to_json() for actor in self.actors],
            "signals": [signal.to_json() for signal in signal_objects],
            "feeds": list(self.feeds) if self.feeds is not None else self._infer_feeds(signal_objects),
            "starting_position": self.starting_position,
            "pnl_monitor_params": dict(self.pnl_monitor_params),
        }
        if self.max_short_position is not None:
            payload["max_short_position"] = self.max_short_position
        if self.pnl_valuation is not None:
            payload["pnl_valuation"] = (
                self.pnl_valuation.id
                if isinstance(self.pnl_valuation, Signal)
                else self.pnl_valuation
            )
        return payload

    def to_json(self, *, indent: int | None = 2) -> str:
        return json.dumps(self.to_dict(), indent=indent)

    def _signal_closure(self) -> list[Signal]:
        signals: dict[str, Signal] = {}
        for actor in self.actors:
            for signal in actor.signal_closure():
                signals.setdefault(signal.id, signal)
        if isinstance(self.pnl_valuation, Signal):
            for signal in self.pnl_valuation.closure():
                signals.setdefault(signal.id, signal)
        return list(signals.values())

    def _infer_feeds(self, signals: Sequence[Signal]) -> list[JsonObject]:
        instruments = {actor.instrument for actor in self.actors}
        for signal in signals:
            instruments.update(signal.required_instruments)
        return [{"instrument": instrument} for instrument in sorted(instruments)]


@dataclass(frozen=True)
class StrategyRun:
    strategy: Strategy
    start_ts: int | str
    end_ts: int | str
    init_ts: int | str | None = None

    def to_dict(self) -> JsonObject:
        payload: JsonObject = {
            "strategy": self.strategy.to_dict(),
            "start_ts": self.start_ts,
            "end_ts": self.end_ts,
        }
        if self.init_ts is not None:
            payload["init_ts"] = self.init_ts
        return payload

    def to_json(self, *, indent: int | None = 2) -> str:
        return json.dumps(self.to_dict(), indent=indent)
