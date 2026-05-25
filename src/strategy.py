from __future__ import annotations

from dataclasses import dataclass
import json
from typing import Any, Mapping, Sequence

from actors import Actor

JsonObject = dict[str, Any]


@dataclass(frozen=True)
class Strategy:
    actors: Sequence[Actor]
    pnl_monitor_params: Mapping[str, int | float]

    def to_dict(self) -> JsonObject:
        signal_objects = self._signal_closure()
        return {
            "actors": [actor.to_json() for actor in self.actors],
            "signals": [signal.to_json() for signal in signal_objects],
            "pnl_monitor_params": dict(self.pnl_monitor_params),
        }

    def to_json(self, *, indent: int | None = 2) -> str:
        return json.dumps(self.to_dict(), indent=indent)

    def _signal_closure(self) -> list[Signal]:
        from signals import Signal

        signals: dict[str, Signal] = {}
        for actor in self.actors:
            for signal in actor.signal_closure():
                signals.setdefault(signal.id, signal)
        return list(signals.values())
