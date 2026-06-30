from __future__ import annotations

from collections import OrderedDict
import unittest

from algo_trading.signal_families.book import (
    get_midpoint_signal,
    get_pfn_signals,
    get_pfrq_signals,
)
from algo_trading.signals import Midpoint, PriceForNotional, PriceForRestingQuantity


class SignalFamiliesTests(unittest.TestCase):
    def test_get_midpoint_signal_returns_named_midpoint(self) -> None:
        signals = get_midpoint_signal("OKX.MONUSDT")

        self.assertIsInstance(signals, OrderedDict)
        self.assertEqual(list(signals), ["midpt_OKX.MONUSDT"])
        self.assertEqual(signals["midpt_OKX.MONUSDT"], Midpoint("OKX.MONUSDT"))

    def test_get_pfn_signals_returns_ordered_notional_options(self) -> None:
        signals = get_pfn_signals("OKX.MONUSDT")

        self.assertIsInstance(signals, OrderedDict)
        self.assertEqual(
            list(signals),
            [
                "pfn_100_OKX.MONUSDT",
                "pfn_1000_OKX.MONUSDT",
                "pfn_10000_OKX.MONUSDT",
                "pfn_50000_OKX.MONUSDT",
            ],
        )
        self.assertEqual(
            list(signals.values()),
            [
                PriceForNotional("OKX.MONUSDT", 100),
                PriceForNotional("OKX.MONUSDT", 1000),
                PriceForNotional("OKX.MONUSDT", 10000),
                PriceForNotional("OKX.MONUSDT", 50000),
            ],
        )

    def test_get_pfrq_signals_returns_ordered_metric_options(self) -> None:
        signals = get_pfrq_signals("OKX.MONUSDT", max_levels=3, metric="ask")

        self.assertIsInstance(signals, OrderedDict)
        self.assertEqual(
            list(signals),
            [
                "pfrq_ask_l1_OKX.MONUSDT",
                "pfrq_ask_l2_OKX.MONUSDT",
                "pfrq_ask_l3_OKX.MONUSDT",
            ],
        )
        self.assertEqual(
            list(signals.values()),
            [
                PriceForRestingQuantity("OKX.MONUSDT", metric="ask", levels=1),
                PriceForRestingQuantity("OKX.MONUSDT", metric="ask", levels=2),
                PriceForRestingQuantity("OKX.MONUSDT", metric="ask", levels=3),
            ],
        )
        with self.assertRaisesRegex(ValueError, "max_levels"):
            get_pfrq_signals("OKX.MONUSDT", max_levels=0)


if __name__ == "__main__":
    unittest.main()
