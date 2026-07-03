"""Higher-level fit-signal concepts used to organize model features."""

from .base import FitSignal
from .book import (
    MidpointFitSignal,
    PriceForNotionalFitSignal,
    PriceForRestingQuantityFitSignal,
    SpreadFilteredMidpointFitSignal,
)
from .relative_price import (
    AutoRatioRelativePriceFitSignal,
    StaticRatioRelativePriceFitSignal,
)
from .trade_price import (
    EventWeightedEMATradePriceFitSignal,
    VolumeClockedEMATradePriceFitSignal,
)

__all__ = [
    "AutoRatioRelativePriceFitSignal",
    "EventWeightedEMATradePriceFitSignal",
    "FitSignal",
    "MidpointFitSignal",
    "PriceForNotionalFitSignal",
    "PriceForRestingQuantityFitSignal",
    "StaticRatioRelativePriceFitSignal",
    "SpreadFilteredMidpointFitSignal",
    "VolumeClockedEMATradePriceFitSignal",
]
