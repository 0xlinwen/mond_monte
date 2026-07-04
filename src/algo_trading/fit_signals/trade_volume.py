from __future__ import annotations

from dataclasses import dataclass
from typing import ClassVar

from algo_trading.fit_signals.base import FitSignal
from algo_trading.signals import Accumulator, TradePacketAccumulatorImpulse


@dataclass(frozen=True)
class CumulativeTradeVolumeFitSignal(FitSignal):
    """Fit signal for monotonic cumulative traded quantity in one instrument."""

    instrument: str

    price_centered: ClassVar[bool] = False

    @property
    def name(self) -> str:
        return f"trade_cumulative_volume_{self.instrument}"

    def get_signal(self) -> Accumulator:
        packet_quantity = TradePacketAccumulatorImpulse(self.instrument, "quantity")
        return Accumulator(input_signal=packet_quantity, snap_signal=packet_quantity)
