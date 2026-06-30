from __future__ import annotations

from dataclasses import dataclass, field
import hashlib
import json
from typing import Any, Mapping, Sequence

JsonObject = dict[str, Any]


def _json_value(value: Any, *, signal_refs: bool = True) -> Any:
    if isinstance(value, Signal):
        return value.id if signal_refs else value.to_json()
    if isinstance(value, Mapping):
        return {
            str(key): _json_value(item, signal_refs=signal_refs)
            for key, item in value.items()
        }
    if isinstance(value, Sequence) and not isinstance(value, str | bytes | bytearray):
        return [_json_value(item, signal_refs=signal_refs) for item in value]
    return value


@dataclass(frozen=True)
class Signal:
    """Generic Signal definition used to generate JSON specs."""

    name: str
    params: Mapping[str, Any] = field(default_factory=dict)

    @property
    def id(self) -> str:
        digest = hashlib.sha256(
            json.dumps(
                _json_value(self.params, signal_refs=True),
                sort_keys=True,
                separators=(",", ":"),
            ).encode("utf-8")
        ).hexdigest()[:16]
        return f"{self.name}:{digest}"

    def to_json(self) -> JsonObject:
        return {
            "id": self.id,
            "type": self.name,
            **_json_value(self.params, signal_refs=True),
        }

    def dependencies(self) -> list["Signal"]:
        deps: dict[str, Signal] = {}
        _collect_signal_dependencies(self.params, deps)
        return list(deps.values())

    def closure(self) -> list["Signal"]:
        signals: dict[str, Signal] = {}
        _collect_signal_closure(self, signals)
        return list(signals.values())

    @property
    def required_instruments(self) -> set[str]:
        return _find_instruments(self.params)

    def instruments(self) -> set[str]:
        return self.required_instruments


@dataclass(frozen=True)
class PriceForSize(Signal):
    def __init__(
        self,
        instrument: str,
        target_qty: int | float,
        metric: str = "mean",
        invalid_if_out_of_size: bool = True,
    ) -> None:
        if metric not in {"bid", "ask", "mean"}:
            raise ValueError("metric must be 'bid', 'ask', or 'mean'")
        if not isinstance(invalid_if_out_of_size, bool):
            raise ValueError("invalid_if_out_of_size must be a bool")
        super().__init__(
            name="PriceForSize",
            params={
                "instrument": instrument,
                "target_qty": target_qty,
                "metric": metric,
                "invalid_if_out_of_size": invalid_if_out_of_size,
            },
        )

    @property
    def instrument(self) -> str:
        return str(self.params["instrument"])

    @property
    def target_qty(self) -> int | float:
        return self.params["target_qty"]

    @property
    def metric(self) -> str:
        return str(self.params["metric"])

    @property
    def invalid_if_out_of_size(self) -> bool:
        return bool(self.params["invalid_if_out_of_size"])

    @property
    def required_instruments(self) -> set[str]:
        return {self.instrument}


@dataclass(frozen=True)
class PriceForNotional(Signal):
    def __init__(
        self,
        instrument: str,
        target_notional: int | float,
        metric: str = "mean",
        invalid_if_out_of_size: bool = True,
    ) -> None:
        if metric not in {"bid", "ask", "mean"}:
            raise ValueError("metric must be 'bid', 'ask', or 'mean'")
        if not isinstance(invalid_if_out_of_size, bool):
            raise ValueError("invalid_if_out_of_size must be a bool")
        super().__init__(
            name="PriceForNotional",
            params={
                "instrument": instrument,
                "target_notional": target_notional,
                "metric": metric,
                "invalid_if_out_of_size": invalid_if_out_of_size,
            },
        )

    @property
    def instrument(self) -> str:
        return str(self.params["instrument"])

    @property
    def target_notional(self) -> int | float:
        return self.params["target_notional"]

    @property
    def metric(self) -> str:
        return str(self.params["metric"])

    @property
    def invalid_if_out_of_size(self) -> bool:
        return bool(self.params["invalid_if_out_of_size"])

    @property
    def required_instruments(self) -> set[str]:
        return {self.instrument}


@dataclass(frozen=True)
class PriceForRestingQuantity(Signal):
    def __init__(
        self,
        instrument: str,
        metric: str = "mean",
        levels: int = 1,
    ) -> None:
        if metric not in {"bid", "ask", "mean"}:
            raise ValueError("metric must be 'bid', 'ask', or 'mean'")
        if not isinstance(levels, int) or isinstance(levels, bool) or levels <= 0:
            raise ValueError("levels must be a positive integer")
        super().__init__(
            name="PriceForRestingQuantity",
            params={
                "instrument": instrument,
                "metric": metric,
                "levels": levels,
            },
        )

    @property
    def instrument(self) -> str:
        return str(self.params["instrument"])

    @property
    def metric(self) -> str:
        return str(self.params["metric"])

    @property
    def levels(self) -> int:
        return int(self.params["levels"])

    @property
    def required_instruments(self) -> set[str]:
        return {self.instrument}


@dataclass(frozen=True)
class Midpoint(Signal):
    def __init__(self, instrument: str) -> None:
        super().__init__(name="Midpoint", params={"instrument": instrument})

    @property
    def instrument(self) -> str:
        return str(self.params["instrument"])

    @property
    def required_instruments(self) -> set[str]:
        return {self.instrument}



@dataclass(frozen=True)
class BookField(Signal):
    def __init__(
        self,
        instrument: str,
        side: str,
        field: str,
        level: int = 0,
    ) -> None:
        if side not in {"bid", "ask"}:
            raise ValueError("side must be 'bid' or 'ask'")
        if field not in {"price", "quantity"}:
            raise ValueError("field must be 'price' or 'quantity'")
        if level < 0:
            raise ValueError("level must be non-negative")
        super().__init__(
            name="BookField",
            params={
                "instrument": instrument,
                "side": side,
                "field": field,
                "level": level,
            },
        )

    @property
    def instrument(self) -> str:
        return str(self.params["instrument"])

    @property
    def side(self) -> str:
        return str(self.params["side"])

    @property
    def field(self) -> str:
        return str(self.params["field"])

    @property
    def level(self) -> int:
        return int(self.params["level"])

    @property
    def required_instruments(self) -> set[str]:
        return {self.instrument}


@dataclass(frozen=True)
class BlockchainAttr(Signal):
    def __init__(self, instrument: str, attr: str) -> None:
        if attr not in {
            "BlockNumber",
            "TransactionIndex",
            "LogIndex",
            "TransactionHash",
        }:
            raise ValueError(
                "attr must be 'BlockNumber', 'TransactionIndex', 'LogIndex', or 'TransactionHash'"
            )
        super().__init__(
            name="BlockchainAttr",
            params={"instrument": instrument, "attr": attr},
        )

    @property
    def instrument(self) -> str:
        return str(self.params["instrument"])

    @property
    def attr(self) -> str:
        return str(self.params["attr"])

    @property
    def required_instruments(self) -> set[str]:
        return {self.instrument}


@dataclass(frozen=True)
class TradeAttrImpulse(Signal):
    def __init__(self, instrument: str, attr: str) -> None:
        if attr not in {"side", "price", "quantity", "signed_quantity"}:
            raise ValueError(
                "attr must be 'side', 'price', 'quantity', or 'signed_quantity'"
            )
        super().__init__(
            name="TradeAttrImpulse",
            params={"instrument": instrument, "attr": attr},
        )

    @property
    def instrument(self) -> str:
        return str(self.params["instrument"])

    @property
    def attr(self) -> str:
        return str(self.params["attr"])

    @property
    def required_instruments(self) -> set[str]:
        return {self.instrument}


@dataclass(frozen=True)
class TradePacketAccumulatorImpulse(Signal):
    def __init__(self, instrument: str, attr: str) -> None:
        if attr not in {"count", "quantity", "signed_quantity", "average_price"}:
            raise ValueError(
                "attr must be 'count', 'quantity', 'signed_quantity', or 'average_price'"
            )
        super().__init__(
            name="TradePacketAccumulatorImpulse",
            params={"instrument": instrument, "attr": attr},
        )

    @property
    def instrument(self) -> str:
        return str(self.params["instrument"])

    @property
    def attr(self) -> str:
        return str(self.params["attr"])

    @property
    def required_instruments(self) -> set[str]:
        return {self.instrument}


@dataclass(frozen=True)
class Accumulator(Signal):
    def __init__(
        self,
        input_signal: Signal | Mapping[str, Any],
        snap_signal: Signal | Mapping[str, Any],
        reset_signal: Signal | Mapping[str, Any] | None = None,
    ) -> None:
        super().__init__(
            name="Accumulator",
            params={
                "input_signal": input_signal,
                "snap_signal": snap_signal,
                "reset_signal": reset_signal,
            },
        )

    @property
    def input_signal(self) -> Signal | Mapping[str, Any]:
        return self.params["input_signal"]

    @property
    def snap_signal(self) -> Signal | Mapping[str, Any]:
        return self.params["snap_signal"]

    @property
    def reset_signal(self) -> Signal | Mapping[str, Any] | None:
        return self.params["reset_signal"]

    @property
    def required_instruments(self) -> set[str]:
        return _find_instruments(self.params)


@dataclass(frozen=True)
class Hold(Signal):
    def __init__(
        self,
        input_signal: Signal | Mapping[str, Any],
        update_signal: Signal | Mapping[str, Any],
    ) -> None:
        super().__init__(
            name="Hold",
            params={
                "input_signal": input_signal,
                "update_signal": update_signal,
            },
        )

    @property
    def input_signal(self) -> Signal | Mapping[str, Any]:
        return self.params["input_signal"]

    @property
    def update_signal(self) -> Signal | Mapping[str, Any]:
        return self.params["update_signal"]

    @property
    def required_instruments(self) -> set[str]:
        return _find_instruments(self.params)


@dataclass(frozen=True)
class MarketDataCounter(Signal):
    def __init__(self, instrument: str, mode: str) -> None:
        if mode not in {"packets", "updates"}:
            raise ValueError("mode must be 'packets' or 'updates'")
        super().__init__(
            name="MarketDataCounter",
            params={"instrument": instrument, "mode": mode},
        )

    @property
    def instrument(self) -> str:
        return str(self.params["instrument"])

    @property
    def mode(self) -> str:
        return str(self.params["mode"])

    @property
    def required_instruments(self) -> set[str]:
        return {self.instrument}


@dataclass(frozen=True)
class Constant(Signal):
    def __init__(self, value: int | float) -> None:
        super().__init__(name="Constant", params={"value": value})

    @property
    def value(self) -> int | float:
        return self.params["value"]

    @property
    def required_instruments(self) -> set[str]:
        return set()


@dataclass(frozen=True)
class Cond(Signal):
    def __init__(
        self,
        condition: Signal | Mapping[str, Any],
        signal_if_true: Signal | Mapping[str, Any],
        signal_if_false: Signal | Mapping[str, Any],
    ) -> None:
        super().__init__(
            name="Cond",
            params={
                "condition": condition,
                "signal_if_true": signal_if_true,
                "signal_if_false": signal_if_false,
            },
        )

    @property
    def condition(self) -> Signal:
        return self.params["condition"]

    @property
    def signal_if_true(self) -> Signal:
        return self.params["signal_if_true"]

    @property
    def signal_if_false(self) -> Signal:
        return self.params["signal_if_false"]

    @property
    def required_instruments(self) -> set[str]:
        return (
            self.condition.required_instruments
            | self.signal_if_true.required_instruments
            | self.signal_if_false.required_instruments
        )


@dataclass(frozen=True)
class Expression(Signal):
    def __init__(
        self,
        expression: str,
        signals: Sequence[Signal | Mapping[str, Any]],
    ) -> None:
        super().__init__(
            name="Expression",
            params={"expression": expression, "signals": list(signals)},
        )

    @property
    def expression(self) -> str:
        return str(self.params["expression"])

    @property
    def signals(self) -> list[Signal]:
        return self.params["signals"]

    @property
    def required_instruments(self) -> set[str]:
        return set.union(*[signal.required_instruments for signal in self.signals])


@dataclass(frozen=True)
class EMA(Signal):
    def __init__(
        self,
        input: Signal | Mapping[str, Any],
        clock: Signal | Mapping[str, Any],
        length: Signal | Mapping[str, Any],
    ) -> None:
        super().__init__(
            name="EMA",
            params={"input": input, "clock": clock, "length": length},
        )

    @property
    def input(self) -> Signal:
        return self.params["input"]

    @property
    def clock(self) -> Signal:
        return self.params["clock"]

    @property
    def length(self) -> Signal:
        return self.params["length"]

    @property
    def required_instruments(self) -> set[str]:
        return set.union(*[signal.required_instruments for signal in [self.input, self.clock, self.length]])


@dataclass(frozen=True)
class LinearCombination(Signal):
    def __init__(
        self,
        weights: Sequence[int | float],
        signals: Sequence[Signal | Mapping[str, Any]],
    ) -> None:
        if len(weights) != len(signals):
            raise ValueError("weights and signals must have the same length")
        super().__init__(
            name="LinearCombination",
            params={"weights": list(weights), "signals": list(signals)},
        )

    @property
    def weights(self) -> list[int | float]:
        return self.params["weights"]

    @property
    def signals(self) -> list[Signal]:
        return self.params["signals"]

    @property
    def required_instruments(self) -> set[str]:
        return set.union(*[signal.required_instruments for signal in self.signals])


def _find_instruments(value: Any) -> set[str]:
    instruments: set[str] = set()
    if isinstance(value, Signal):
        return value.required_instruments
    if isinstance(value, Mapping):
        instrument = value.get("instrument")
        if isinstance(instrument, str):
            instruments.add(instrument)
        for item in value.values():
            instruments.update(_find_instruments(item))
    elif isinstance(value, Sequence) and not isinstance(value, str | bytes | bytearray):
        for item in value:
            instruments.update(_find_instruments(item))
    return instruments


def _collect_signal_dependencies(value: Any, deps: dict[str, Signal]) -> None:
    if isinstance(value, Signal):
        deps.setdefault(value.id, value)
        return
    if isinstance(value, Mapping):
        for item in value.values():
            _collect_signal_dependencies(item, deps)
        return
    if isinstance(value, Sequence) and not isinstance(value, str | bytes | bytearray):
        for item in value:
            _collect_signal_dependencies(item, deps)


def _collect_signal_closure(signal: Signal, signals: dict[str, Signal]) -> None:
    for dep in signal.dependencies():
        _collect_signal_closure(dep, signals)
    signals.setdefault(signal.id, signal)
