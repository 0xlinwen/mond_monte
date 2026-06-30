from __future__ import annotations

from collections import OrderedDict

from algo_trading.signals import (
    Constant,
    EMA,
    Expression,
    Hold,
    PriceForNotional,
    Signal,
    TimeClock,
)


def get_relative_price_signals(
    instrument: str,
    ref_instrument: str,
    traded_size: int | float,
    ref_size: int | float,
    short: int | float = 5,
    long: int | float = 20,
    tol: int | float = 0.00001,
    clock_interval_seconds: int | float = 0.1,
) -> OrderedDict[str, Signal]:
    """Return a relative price signal adjusted by the reference instrument trend."""
    for name, value in [
        ("traded_size", traded_size),
        ("ref_size", ref_size),
        ("short", short),
        ("long", long),
        ("tol", tol),
        ("clock_interval_seconds", clock_interval_seconds),
    ]:
        if not isinstance(value, int | float) or isinstance(value, bool) or value <= 0:
            raise ValueError("%s must be a positive number" % name)

    clock = TimeClock(clock_interval_seconds)
    short_length = Constant(short)
    long_length = Constant(long)

    ref_price = PriceForNotional(ref_instrument, ref_size, "mean")
    ref_short = EMA(input=ref_price, clock=clock, length=short_length)
    ref_long = EMA(input=ref_price, clock=clock, length=long_length)
    ref_delta = Expression("s0 - s1", [ref_short, ref_long])

    trade_price = PriceForNotional(instrument, traded_size, "mean")
    trade_short = EMA(input=trade_price, clock=clock, length=short_length)
    trade_long = EMA(input=trade_price, clock=clock, length=long_length)
    trade_delta = Expression("s0 - s1", [trade_short, trade_long])

    ratio = Expression("s0 / s1", [trade_delta, ref_delta])
    safe_ratio_update = Expression("abs(s0) > s1", [ref_delta, Constant(tol)])
    safe_ratio = Hold(ratio, safe_ratio_update)

    ref_move = Expression("s0 - s1", [ref_price, ref_short])
    relative_price = Expression("s0 + s1 * s2", [trade_short, safe_ratio, ref_move])

    return OrderedDict(
        [
            (
                "relative_price_%s_%s_vs_%s_%s"
                % (traded_size, instrument, ref_size, ref_instrument),
                relative_price,
            ),
        ]
    )
