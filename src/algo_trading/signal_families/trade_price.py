from __future__ import annotations

from collections.abc import Sequence
from collections import OrderedDict

from algo_trading.signals import (
    Constant,
    Expression,
    Signal,
    TradeAttrImpulse,
    VolumeClockedEMA,
    WeightedEMA,
)


def get_event_weighted_ema_trade_price_signals(
    instrument: str,
    lengths: Sequence[int | float] = (5,),
) -> OrderedDict[str, Signal]:
    """Return EMA trade price (event-clocked, notional-weighted) signals for the requested EMA lengths."""
    if (
        isinstance(lengths, str | bytes | bytearray)
        or not isinstance(lengths, Sequence)
        or len(lengths) == 0
    ):
        raise ValueError("lengths must be a non-empty sequence of positive numbers")

    trade_price = TradeAttrImpulse(instrument, "price")
    trade_quantity = TradeAttrImpulse(instrument, "quantity")
    trade_clock = Expression("s0 != 0", [trade_quantity])

    signals: OrderedDict[str, Signal] = OrderedDict()
    for length in lengths:
        if (
            not isinstance(length, int | float)
            or isinstance(length, bool)
            or length <= 0
        ):
            raise ValueError("lengths must contain positive numbers")
        length_signal = Constant(length)
        average_price = WeightedEMA(
            input=trade_price,
            weight=trade_quantity,
            clock=trade_clock,
            length=length_signal,
        )
        length_key = str(length)
        signals["trade_ew_vwap_l%s_%s" % (length_key, instrument)] = average_price

    return signals


def get_volume_clocked_ema_trade_price_signals(
    instrument: str,
    half_lives: Sequence[int | float] = (1000,),
) -> OrderedDict[str, Signal]:
    """Return EMA trade price (volume-clocked) for the requested half-lives."""
    if (
        isinstance(half_lives, str | bytes | bytearray)
        or not isinstance(half_lives, Sequence)
        or len(half_lives) == 0
    ):
        raise ValueError("half_lives must be a non-empty sequence of positive numbers")

    trade_price = TradeAttrImpulse(instrument, "price")
    trade_quantity = TradeAttrImpulse(instrument, "quantity")

    signals: OrderedDict[str, Signal] = OrderedDict()
    for half_life in half_lives:
        if (
            not isinstance(half_life, int | float)
            or isinstance(half_life, bool)
            or half_life <= 0
        ):
            raise ValueError("half_lives must contain positive numbers")
        half_life_signal = Constant(half_life)
        average_price = VolumeClockedEMA(
            input=trade_price,
            weight=trade_quantity,
            half_life=half_life_signal,
        )
        half_life_key = str(half_life)
        signals[
            "trade_volume_clocked_ema_hl%s_%s" % (half_life_key, instrument)
        ] = average_price

    return signals
