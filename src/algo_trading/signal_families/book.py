from __future__ import annotations

from collections.abc import Sequence
from collections import OrderedDict

from algo_trading.signals import Signal, Midpoint, PriceForNotional, PriceForRestingQuantity

PFN_NOTIONALS = (100, 1000, 10000, 50000)


def get_midpoint_signal(instrument: str) -> OrderedDict[str, Signal]:
    """Return the named midpoint signal for an instrument."""
    return OrderedDict([
        ("midpt_%s" % instrument, Midpoint(instrument)),
    ])


def get_pfn_signals(
    instrument: str,
    notionals: Sequence[int | float] = PFN_NOTIONALS,
) -> OrderedDict[str, Signal]:
    """Return PriceForNotional signals for the requested notional sizes."""
    if (
        isinstance(notionals, str | bytes | bytearray)
        or not isinstance(notionals, Sequence)
        or len(notionals) == 0
    ):
        raise ValueError("notionals must be a non-empty sequence of positive numbers")
    for notional in notionals:
        if (
            not isinstance(notional, int | float)
            or isinstance(notional, bool)
            or notional <= 0
        ):
            raise ValueError("notionals must contain positive numbers")
    return OrderedDict(
        [
            (
                "pfn_%s_%s" % (notional, instrument),
                PriceForNotional(
                    instrument,
                    notional,
                    invalid_if_out_of_size=False,
                ),
            )
            for notional in notionals
        ]
    )


def get_pfrq_signals(
    instrument: str,
    max_levels: int = 1,
    metric: str = "mean",
) -> OrderedDict[str, Signal]:
    """Return PriceForRestingQuantity signals for levels 1 through max_levels."""
    if not isinstance(max_levels, int) or isinstance(max_levels, bool) or max_levels <= 0:
        raise ValueError("max_levels must be a positive integer")
    return OrderedDict(
        [
            (
                "pfrq_%s_l%s_%s" % (metric, levels, instrument),
                PriceForRestingQuantity(instrument, metric=metric, levels=levels),
            )
            for levels in range(1, max_levels + 1)
        ]
    )
