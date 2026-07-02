from __future__ import annotations

from dataclasses import dataclass
from typing import Any, Mapping, Sequence

from .signal import Signal, _find_instruments, _readable_value


def _readable_ref(value: Any) -> str:
    if isinstance(value, Signal):
        if value.name == "Constant" and "value" in value.params:
            return _readable_value(value.params["value"])
        if value.name == "TimeClock":
            return value.readable_str()
        return value.name
    if isinstance(value, Sequence) and not isinstance(value, str | bytes | bytearray):
        return "[" + ", ".join(_readable_ref(item) for item in value) + "]"
    if isinstance(value, Mapping):
        items = ", ".join(
            f"{key}: {_readable_ref(item)}" for key, item in value.items()
        )
        return f"{{{items}}}"
    return _readable_value(value)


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

    def readable_str(self) -> str:
        label = (
            "Accumulator("
            f"input={_readable_ref(self.input_signal)}, "
            f"snap={_readable_ref(self.snap_signal)}"
        )
        if self.reset_signal is not None:
            label += f", reset={_readable_ref(self.reset_signal)}"
        return f"{label})"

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

    def readable_str(self) -> str:
        return (
            "Hold("
            f"input={_readable_ref(self.input_signal)}, "
            f"update={_readable_ref(self.update_signal)}"
            ")"
        )

    @property
    def required_instruments(self) -> set[str]:
        return _find_instruments(self.params)


@dataclass(frozen=True)
class PreviousPacket(Signal):
    def __init__(self, input_signal: Signal | Mapping[str, Any]) -> None:
        super().__init__(
            name="PreviousPacket",
            params={"input_signal": input_signal},
        )

    @property
    def input_signal(self) -> Signal | Mapping[str, Any]:
        return self.params["input_signal"]

    def readable_str(self) -> str:
        return f"PreviousPacket(input={_readable_ref(self.input_signal)})"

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

    def readable_str(self) -> str:
        return f"Constant({self.value})"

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

    def readable_str(self) -> str:
        return f"TimeClock({self.interval_seconds}s)"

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

    def readable_str(self) -> str:
        return (
            "Cond("
            f"condition={_readable_ref(self.condition)}, "
            f"true={_readable_ref(self.signal_if_true)}, "
            f"false={_readable_ref(self.signal_if_false)}"
            ")"
        )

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

    def readable_str(self) -> str:
        return f"Expression({self.expression})"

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

    def readable_str(self) -> str:
        return (
            "EMA("
            f"input={_readable_ref(self.input)}, "
            f"length={_readable_ref(self.length)}, "
            f"clock={_readable_ref(self.clock)}"
            ")"
        )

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

    def readable_str(self) -> str:
        return (
            "WeightedEMA("
            f"input={_readable_ref(self.input)}, "
            f"weight={_readable_ref(self.weight)}, "
            f"length={_readable_ref(self.length)}, "
            f"clock={_readable_ref(self.clock)}"
            ")"
        )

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

    def readable_str(self) -> str:
        return (
            "VolumeClockedEMA("
            f"input={_readable_ref(self.input)}, "
            f"weight={_readable_ref(self.weight)}, "
            f"half_life={_readable_ref(self.half_life)}"
            ")"
        )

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

    def readable_str(self) -> str:
        return (
            "LinearCombination("
            f"weights={_readable_value(self.weights)}, "
            f"signals={_readable_ref(self.signals)}"
            ")"
        )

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
    "PreviousPacket",
    "TimeClock",
    "VolumeClockedEMA",
    "WeightedEMA",
]
