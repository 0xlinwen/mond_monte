from __future__ import annotations

from collections.abc import Sequence
from collections import OrderedDict

from algo_trading.signals import Constant, EMA, Expression, Signal, TradeAttrImpulse


def get_trade_ew_vwap_signals(
    instrument: str,
    lengths: Sequence[int | float] = (5,),
) -> OrderedDict[str, Signal]:
    if (
        isinstance(lengths, str | bytes | bytearray)
        or not isinstance(lengths, Sequence)
        or len(lengths) == 0
    ):
        raise ValueError("lengths must be a non-empty sequence of positive numbers")

    trade_price = TradeAttrImpulse(instrument, "price")
    trade_quantity = TradeAttrImpulse(instrument, "quantity")
    trade_clock = Expression("s0 != 0", [trade_quantity])
    trade_notional = Expression("s0 * s1", [trade_price, trade_quantity])

    signals: OrderedDict[str, Signal] = OrderedDict()
    for length in lengths:
        if (
            not isinstance(length, int | float)
            or isinstance(length, bool)
            or length <= 0
        ):
            raise ValueError("lengths must contain positive numbers")
        length_signal = Constant(length)
        ema_notional = EMA(input=trade_notional, clock=trade_clock, length=length_signal)
        ema_quantity = EMA(input=trade_quantity, clock=trade_clock, length=length_signal)
        average_price = Expression("s0 / s1", [ema_notional, ema_quantity])
        length_key = str(length)
        signals["trade_ew_vwap_l%s_%s" % (length_key, instrument)] = average_price

    return signals
