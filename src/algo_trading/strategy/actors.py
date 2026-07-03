from __future__ import annotations

from dataclasses import dataclass
import hashlib
import json
from typing import Any, Mapping, Sequence

from algo_trading.signals import Signal

JsonObject = dict[str, Any]


def _json_value(value: Any) -> Any:
    if isinstance(value, Signal):
        return value.id
    if isinstance(value, Mapping):
        return {str(key): _json_value(item) for key, item in value.items()}
    if isinstance(value, Sequence) and not isinstance(value, str | bytes | bytearray):
        return [_json_value(item) for item in value]
    return value


@dataclass(frozen=True)
class Actor:
    """Generic Strategy Actor definition used to generate Strategy JSON specs."""

    type: str
    valuation: Signal | str
    instrument: str
    quantity: int | float
    max_position: int | float
    baseline_edge_bps: int | float
    prop_skew_entry: int | float
    prop_skew_exit: int | float

    @property
    def id(self) -> str:
        digest = hashlib.sha256(
            json.dumps(
                self._params_for_hash(),
                sort_keys=True,
                separators=(",", ":"),
            ).encode("utf-8")
        ).hexdigest()[:16]
        return f"{self.type}:{digest}"

    def to_json(self) -> JsonObject:
        return {"id": self.id, "type": self.type, **self._params_for_hash()}

    def signal_closure(self) -> list[Signal]:
        if isinstance(self.valuation, Signal):
            return self.valuation.closure()
        return []

    def _params_for_hash(self) -> JsonObject:
        return {
            "valuation": _json_value(self.valuation),
            "instrument": self.instrument,
            "quantity": self.quantity,
            "max_position": self.max_position,
            "baseline_edge_bps": self.baseline_edge_bps,
            "prop_skew_entry": self.prop_skew_entry,
            "prop_skew_exit": self.prop_skew_exit,
        }


@dataclass(frozen=True)
class Quoter(Actor):
    prop_maintain: int | float
    price_change_mode: str

    def __init__(
        self,
        valuation: Signal | str,
        instrument: str,
        quantity: int | float,
        max_position: int | float,
        baseline_edge_bps: int | float,
        prop_skew_entry: int | float,
        prop_skew_exit: int | float,
        prop_maintain: int | float,
        price_change_mode: str = "cancel_and_submit",
    ) -> None:
        object.__setattr__(self, "type", "Quoter")
        object.__setattr__(self, "valuation", valuation)
        object.__setattr__(self, "instrument", instrument)
        object.__setattr__(self, "quantity", quantity)
        object.__setattr__(self, "max_position", max_position)
        object.__setattr__(self, "baseline_edge_bps", baseline_edge_bps)
        object.__setattr__(self, "prop_skew_entry", prop_skew_entry)
        object.__setattr__(self, "prop_skew_exit", prop_skew_exit)
        object.__setattr__(self, "prop_maintain", prop_maintain)
        object.__setattr__(self, "price_change_mode", price_change_mode)

    def _params_for_hash(self) -> JsonObject:
        return {
            **super()._params_for_hash(),
            "prop_maintain": self.prop_maintain,
            "price_change_mode": self.price_change_mode,
        }


@dataclass(frozen=True)
class Aggressor(Actor):
    def __init__(
        self,
        valuation: Signal | str,
        instrument: str,
        quantity: int | float,
        max_position: int | float,
        baseline_edge_bps: int | float,
        prop_skew_entry: int | float,
        prop_skew_exit: int | float,
    ) -> None:
        object.__setattr__(self, "type", "Aggressor")
        object.__setattr__(self, "valuation", valuation)
        object.__setattr__(self, "instrument", instrument)
        object.__setattr__(self, "quantity", quantity)
        object.__setattr__(self, "max_position", max_position)
        object.__setattr__(self, "baseline_edge_bps", baseline_edge_bps)
        object.__setattr__(self, "prop_skew_entry", prop_skew_entry)
        object.__setattr__(self, "prop_skew_exit", prop_skew_exit)
