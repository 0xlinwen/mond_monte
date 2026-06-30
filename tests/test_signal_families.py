from __future__ import annotations

from collections import OrderedDict
import unittest

from algo_trading.signal_families.book import get_midpoint_signal, get_pfn_signals
from algo_trading.signals import Midpoint, PriceForNotional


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


if __name__ == "__main__":
    unittest.main()
