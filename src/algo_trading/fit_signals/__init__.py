"""Higher-level fit-signal concepts used to organize model features."""

from .base import FitSignal
from .book import (
    MidpointFitSignal,
    PriceForNotionalFitSignal,
    PriceForRestingQuantityFitSignal,
    PriceForSizeFitSignal,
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
from .trade_volume import CumulativeTradeVolumeFitSignal

__all__ = [
    "AutoRatioRelativePriceFitSignal",
    "CumulativeTradeVolumeFitSignal",
    "EventWeightedEMATradePriceFitSignal",
    "FitSignal",
    "MidpointFitSignal",
    "PriceForNotionalFitSignal",
    "PriceForRestingQuantityFitSignal",
    "PriceForSizeFitSignal",
    "StaticRatioRelativePriceFitSignal",
    "SpreadFilteredMidpointFitSignal",
    "VolumeClockedEMATradePriceFitSignal",
]
