from __future__ import annotations

from dataclasses import dataclass
from typing import ClassVar

from algo_trading.fit_signals.base import FitSignal
from algo_trading.signals import Midpoint, PriceForNotional, PriceForRestingQuantity


@dataclass(frozen=True)
class MidpointFitSignal(FitSignal):
    """Fit signal for the midpoint of one instrument."""

    instrument: str

    price_centered: ClassVar[bool] = True

    @property
    def name(self) -> str:
        return f"midpt_{self.instrument}"

    def get_signal(self) -> Midpoint:
        return Midpoint(self.instrument)


@dataclass(frozen=True)
class PriceForNotionalFitSignal(FitSignal):
    """Fit signal for a size-aware book price at a target notional."""

    instrument: str
    notional: int | float
    metric: str = "mean"
    invalid_if_out_of_size: bool = False

    price_centered: ClassVar[bool] = True

    @property
    def name(self) -> str:
        if self.metric == "mean":
            return f"pfn_{self.notional}_{self.instrument}"
        return f"pfn_{self.metric}_{self.notional}_{self.instrument}"

    def get_signal(self) -> PriceForNotional:
        return PriceForNotional(
            self.instrument,
            self.notional,
            self.metric,
            invalid_if_out_of_size=self.invalid_if_out_of_size,
        )


@dataclass(frozen=True)
class PriceForRestingQuantityFitSignal(FitSignal):
    """Fit signal for a resting-quantity book price across book levels."""

    instrument: str
    levels: int = 1
    metric: str = "mean"

    price_centered: ClassVar[bool] = True

    @property
    def name(self) -> str:
        return f"pfrq_{self.metric}_l{self.levels}_{self.instrument}"

    def get_signal(self) -> PriceForRestingQuantity:
        return PriceForRestingQuantity(
            self.instrument,
            metric=self.metric,
            levels=self.levels,
        )
