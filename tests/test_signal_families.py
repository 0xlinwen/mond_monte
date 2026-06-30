from __future__ import annotations

from collections import OrderedDict
import unittest

from algo_trading.signal_families.book import (
    get_midpoint_signal,
    get_pfn_signals,
    get_pfrq_signals,
)
from algo_trading.signal_families.trade import get_trade_ew_vwap_signals
from algo_trading.signals import (
    Constant,
    EMA,
    Expression,
    Midpoint,
    PriceForNotional,
    PriceForRestingQuantity,
    TradeAttrImpulse,
)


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

    def test_get_trade_ew_vwap_signals_returns_average_price_signals(self) -> None:
        signals = get_trade_ew_vwap_signals("BINANCE.MONUSDTP", lengths=[5, 20])

        trade_price = TradeAttrImpulse("BINANCE.MONUSDTP", "price")
        trade_quantity = TradeAttrImpulse("BINANCE.MONUSDTP", "quantity")
        trade_clock = Expression("s0 != 0", [trade_quantity])
        trade_notional = Expression("s0 * s1", [trade_price, trade_quantity])
        length_5 = Constant(5)
        ema_notional_5 = EMA(input=trade_notional, clock=trade_clock, length=length_5)
        ema_quantity_5 = EMA(input=trade_quantity, clock=trade_clock, length=length_5)
        average_price_5 = Expression("s0 / s1", [ema_notional_5, ema_quantity_5])
        length_20 = Constant(20)
        ema_notional_20 = EMA(input=trade_notional, clock=trade_clock, length=length_20)
        ema_quantity_20 = EMA(input=trade_quantity, clock=trade_clock, length=length_20)
        average_price_20 = Expression("s0 / s1", [ema_notional_20, ema_quantity_20])

        self.assertIsInstance(signals, OrderedDict)
        self.assertEqual(
            list(signals),
            [
                "trade_ew_vwap_l5_BINANCE.MONUSDTP",
                "trade_ew_vwap_l20_BINANCE.MONUSDTP",
            ],
        )
        self.assertEqual(
            list(signals.values()),
            [
                average_price_5,
                average_price_20,
            ],
        )
        self.assertEqual(average_price_5.required_instruments, {"BINANCE.MONUSDTP"})
        with self.assertRaisesRegex(ValueError, "lengths"):
            get_trade_ew_vwap_signals("BINANCE.MONUSDTP", lengths=[])
        with self.assertRaisesRegex(ValueError, "lengths"):
            get_trade_ew_vwap_signals("BINANCE.MONUSDTP", lengths=[0])


if __name__ == "__main__":
    unittest.main()
