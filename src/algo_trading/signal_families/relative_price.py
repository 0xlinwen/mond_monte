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


def get_relative_price_signals_static_ratio(
    instrument: str,
    ref_instrument: str,
    traded_size: list[int | float],
    ref_size: list[int | float],
    ema_length: list[int | float],
    ratio: int | float = 1,
    clock_interval_seconds: int | float = 0.1,
) -> OrderedDict[str, Signal]:
    """Return relative price signals adjusted by a static reference-instrument ratio."""
    traded_sizes = _positive_number_list("traded_size", traded_size)
    ref_sizes = _positive_number_list("ref_size", ref_size)
    ema_lengths = _positive_number_list("ema_length", ema_length)
    _validate_number("ratio", ratio)
    _validate_positive_number("clock_interval_seconds", clock_interval_seconds)

    clock = TimeClock(clock_interval_seconds)
    ratio_signal = Constant(ratio)
    signals: OrderedDict[str, Signal] = OrderedDict()
    for traded_size_value in traded_sizes:
        for ref_size_value in ref_sizes:
            for ema_length_value in ema_lengths:
                short_length = Constant(ema_length_value)

                ref_price = PriceForNotional(
                    ref_instrument,
                    ref_size_value,
                    "mean",
                    invalid_if_out_of_size=False,
                )
                ref_short = EMA(input=ref_price, clock=clock, length=short_length)

                trade_price = PriceForNotional(
                    instrument,
                    traded_size_value,
                    "mean",
                    invalid_if_out_of_size=False,
                )
                trade_short = EMA(input=trade_price, clock=clock, length=short_length)

                relative_price = Expression(
                    "s0 + s1 * (s2 - s3)",
                    [trade_short, ratio_signal, ref_price, ref_short],
                )

                signals[
                    "rel_px_fixed_%s_%s_vs_%s_%s_ema%s_ratio%s"
                    % (
                        instrument,
                        traded_size_value,
                        ref_instrument,
                        ref_size_value,
                        ema_length_value,
                        ratio,
                    )
                ] = relative_price

    return signals


def get_relative_price_signals_auto_ratio(
    instrument: str,
    ref_instrument: str,
    traded_size: list[int | float],
    ref_size: list[int | float],
    ema_length: list[int | float],
    ema_length_benchmark: int | float = 100,
    tol: int | float = 0.00001,
    clock_interval_seconds: int | float = 0.1,
) -> OrderedDict[str, Signal]:
    """Return relative price signals adjusted by the reference instrument trend."""
    traded_sizes = _positive_number_list("traded_size", traded_size)
    ref_sizes = _positive_number_list("ref_size", ref_size)
    ema_lengths = _positive_number_list("ema_length", ema_length)
    for name, value in [
        ("ema_length_benchmark", ema_length_benchmark),
        ("tol", tol),
        ("clock_interval_seconds", clock_interval_seconds),
    ]:
        _validate_positive_number(name, value)

    clock = TimeClock(clock_interval_seconds)
    signals: OrderedDict[str, Signal] = OrderedDict()
    for traded_size_value in traded_sizes:
        for ref_size_value in ref_sizes:
            for ema_length_value in ema_lengths:
                short_length = Constant(ema_length_value)
                long_length = Constant(ema_length_value + ema_length_benchmark)

                ref_price = PriceForNotional(
                    ref_instrument,
                    ref_size_value,
                    "mean",
                    invalid_if_out_of_size=False,
                )
                ref_short = EMA(input=ref_price, clock=clock, length=short_length)
                ref_long = EMA(input=ref_price, clock=clock, length=long_length)
                ref_delta = Expression("s0 - s1", [ref_short, ref_long])

                trade_price = PriceForNotional(
                    instrument,
                    traded_size_value,
                    "mean",
                    invalid_if_out_of_size=False,
                )
                trade_short = EMA(input=trade_price, clock=clock, length=short_length)
                trade_long = EMA(input=trade_price, clock=clock, length=long_length)
                trade_delta = Expression("s0 - s1", [trade_short, trade_long])

                ratio = Expression("s0 / s1", [trade_delta, ref_delta])
                safe_ratio_update = Expression("abs(s0) > s1", [ref_delta, Constant(tol)])
                safe_ratio = Hold(ratio, safe_ratio_update)

                relative_price = Expression(
                    "s0 + s1 * (s2 - s3)",
                    [trade_short, safe_ratio, ref_price, ref_short],
                )

                signals[
                    "rel_px_auto_%s_%s_vs_%s_%s_ema%s_b%s"
                    % (
                        instrument,
                        traded_size_value,
                        ref_instrument,
                        ref_size_value,
                        ema_length_value,
                        ema_length_benchmark,
                    )
                ] = relative_price

    return signals


def _positive_number_list(name: str, values: list[int | float]) -> list[int | float]:
    if not isinstance(values, list) or len(values) == 0:
        raise ValueError("%s must be a non-empty list of positive numbers" % name)
    for value in values:
        try:
            _validate_positive_number(name, value)
        except ValueError as exc:
            raise ValueError("%s must contain positive numbers" % name) from exc
    return values


def _validate_number(name: str, value: int | float) -> None:
    if not isinstance(value, int | float) or isinstance(value, bool):
        raise ValueError("%s must be a number" % name)


def _validate_positive_number(name: str, value: int | float) -> None:
    _validate_number(name, value)
    if value <= 0:
        raise ValueError("%s must be a positive number" % name)
