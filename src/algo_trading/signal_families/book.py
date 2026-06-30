from __future__ import annotations

from collections import OrderedDict

from algo_trading.signals import Signal, Midpoint, PriceForNotional

PFN_NOTIONALS = (100, 1000, 10000, 50000)


def get_midpoint_signal(instrument: str) -> OrderedDict[str, Signal]:
    return OrderedDict([
        ("midpt_%s" % instrument, Midpoint(instrument)),
    ])


def get_pfn_signals(instrument: str) -> OrderedDict[str, Signal]:
    return OrderedDict(
        [
            ("pfn_%s_%s" % (notional, instrument), PriceForNotional(instrument, notional))
            for notional in PFN_NOTIONALS
        ]
    )
