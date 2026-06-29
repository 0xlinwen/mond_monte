from __future__ import annotations

from dataclasses import dataclass, field
from typing import Any, Mapping

from algo_trading.capture._spec import JsonObject, find_instruments, json_value, lookahead_id
from algo_trading.signals import Signal


@dataclass(frozen=True)
class Lookahead:
    """Generic Lookahead definition used to generate DataCapture JSON specs."""

    type: str
    params: Mapping[str, Any] = field(default_factory=dict)

    @property
    def id(self) -> str:
        return lookahead_id(self.type, self.params)

    def to_json(self) -> JsonObject:
        return {
            "id": self.id,
            "type": self.type,
            **json_value(self.params, signal_refs=True),
        }

    @property
    def required_instruments(self) -> set[str]:
        return find_instruments(self.params)

    def instruments(self) -> set[str]:
        return self.required_instruments


@dataclass(frozen=True)
class TimeLookahead(Lookahead):
    def __init__(self, signal: Signal | Mapping[str, Any], seconds: int | float) -> None:
        if isinstance(seconds, bool) or seconds <= 0:
            raise ValueError("seconds must be positive")
        super().__init__(
            type="TimeLookahead",
            params={"signal": signal, "seconds": seconds},
        )

    @property
    def signal(self) -> Signal | Mapping[str, Any]:
        return self.params["signal"]

    @property
    def seconds(self) -> int | float:
        return self.params["seconds"]


@dataclass(frozen=True)
class MarketUpdateLookahead(Lookahead):
    def __init__(
        self,
        signal: Signal | Mapping[str, Any],
        length: int,
        *,
        trades: bool,
        bbo_updates: bool,
        book_updates: bool,
    ) -> None:
        if not isinstance(length, int) or isinstance(length, bool) or length <= 0:
            raise ValueError("length must be a positive integer")
        for field_name, value in {
            "trades": trades,
            "bbo_updates": bbo_updates,
            "book_updates": book_updates,
        }.items():
            if not isinstance(value, bool):
                raise ValueError(f"{field_name} must be a bool")
        if not any([trades, bbo_updates, book_updates]):
            raise ValueError(
                "at least one of trades, bbo_updates, or book_updates must be true"
            )
        super().__init__(
            type="MarketUpdateLookahead",
            params={
                "signal": signal,
                "length": length,
                "trades": trades,
                "bbo_updates": bbo_updates,
                "book_updates": book_updates,
            },
        )

    @property
    def signal(self) -> Signal | Mapping[str, Any]:
        return self.params["signal"]

    @property
    def length(self) -> int:
        return int(self.params["length"])

    @property
    def trades(self) -> bool:
        return bool(self.params["trades"])

    @property
    def bbo_updates(self) -> bool:
        return bool(self.params["bbo_updates"])

    @property
    def book_updates(self) -> bool:
        return bool(self.params["book_updates"])


@dataclass(frozen=True)
class VolumeLookahead(Lookahead):
    def __init__(
        self,
        signal: Signal | Mapping[str, Any],
        instrument: str,
        volume: int | float,
    ) -> None:
        if isinstance(volume, bool) or volume <= 0:
            raise ValueError("volume must be positive")
        super().__init__(
            type="VolumeLookahead",
            params={"signal": signal, "instrument": instrument, "volume": volume},
        )

    @property
    def signal(self) -> Signal | Mapping[str, Any]:
        return self.params["signal"]

    @property
    def instrument(self) -> str:
        return str(self.params["instrument"])

    @property
    def volume(self) -> int | float:
        return self.params["volume"]

    @property
    def required_instruments(self) -> set[str]:
        return find_instruments(self.params) | {self.instrument}


@dataclass(frozen=True)
class SignalLookahead(Lookahead):
    def __init__(
        self,
        observation_signal: Signal | Mapping[str, Any],
        clock_signal: Signal | Mapping[str, Any],
        threshold_signal: Signal | Mapping[str, Any],
    ) -> None:
        super().__init__(
            type="SignalLookahead",
            params={
                "observation_signal": observation_signal,
                "clock_signal": clock_signal,
                "threshold_signal": threshold_signal,
            },
        )

    @property
    def observation_signal(self) -> Signal | Mapping[str, Any]:
        return self.params["observation_signal"]

    @property
    def clock_signal(self) -> Signal | Mapping[str, Any]:
        return self.params["clock_signal"]

    @property
    def threshold_signal(self) -> Signal | Mapping[str, Any]:
        return self.params["threshold_signal"]
