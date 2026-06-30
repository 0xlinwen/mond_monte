from __future__ import annotations

from dataclasses import dataclass
from typing import Any, Mapping, Sequence

from .signal import Signal, _find_instruments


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
class TimeClock(Signal):
    def __init__(self, interval_seconds: int | float) -> None:
        super().__init__(
            name="TimeClock",
            params={"interval_seconds": interval_seconds},
        )

    @property
    def interval_seconds(self) -> int | float:
        return self.params["interval_seconds"]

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
class WeightedEMA(Signal):
    def __init__(
        self,
        input: Signal | Mapping[str, Any],
        weight: Signal | Mapping[str, Any],
        clock: Signal | Mapping[str, Any],
        length: Signal | Mapping[str, Any],
    ) -> None:
        super().__init__(
            name="WeightedEMA",
            params={
                "input": input,
                "weight": weight,
                "clock": clock,
                "length": length,
            },
        )

    @property
    def input(self) -> Signal:
        return self.params["input"]

    @property
    def weight(self) -> Signal:
        return self.params["weight"]

    @property
    def clock(self) -> Signal:
        return self.params["clock"]

    @property
    def length(self) -> Signal:
        return self.params["length"]

    @property
    def required_instruments(self) -> set[str]:
        return set.union(
            *[
                signal.required_instruments
                for signal in [self.input, self.weight, self.clock, self.length]
            ]
        )


@dataclass(frozen=True)
class VolumeClockedEMA(Signal):
    def __init__(
        self,
        input: Signal | Mapping[str, Any],
        weight: Signal | Mapping[str, Any],
        half_life: Signal | Mapping[str, Any],
    ) -> None:
        super().__init__(
            name="VolumeClockedEMA",
            params={
                "input": input,
                "weight": weight,
                "half_life": half_life,
            },
        )

    @property
    def input(self) -> Signal:
        return self.params["input"]

    @property
    def weight(self) -> Signal:
        return self.params["weight"]

    @property
    def half_life(self) -> Signal:
        return self.params["half_life"]

    @property
    def required_instruments(self) -> set[str]:
        return set.union(
            *[
                signal.required_instruments
                for signal in [self.input, self.weight, self.half_life]
            ]
        )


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


__all__ = [
    "Accumulator",
    "Cond",
    "Constant",
    "EMA",
    "Expression",
    "Hold",
    "LinearCombination",
    "TimeClock",
    "VolumeClockedEMA",
    "WeightedEMA",
]
