from __future__ import annotations

from dataclasses import dataclass

from .signal import Signal


@dataclass(frozen=True)
class TradeAttrImpulse(Signal):
    """Impulse signal that emits one selected attribute for each trade."""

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

    def _readable_str(self) -> str:
        return f"TradeAttrImpulse({self.instrument}, {self.attr})"

    @property
    def required_instruments(self) -> set[str]:
        return {self.instrument}


@dataclass(frozen=True)
class TradePacketAccumulatorImpulse(Signal):
    """Impulse signal that emits a packet-level aggregate over trades."""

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

    def _readable_str(self) -> str:
        return f"TradePacketAccumulatorImpulse({self.instrument}, {self.attr})"

    @property
    def required_instruments(self) -> set[str]:
        return {self.instrument}


__all__ = [
    "TradeAttrImpulse",
    "TradePacketAccumulatorImpulse",
]
