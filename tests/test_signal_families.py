from __future__ import annotations

from collections import OrderedDict
import unittest

from algo_trading.signal_families.book import (
    get_midpoint_signal,
    get_pfn_signals,
    get_pfrq_signals,
)
from algo_trading.signal_families.trade import (
    get_event_weighted_ema_trade_price_signals,
    get_volume_clocked_ema_trade_price_signals,
)
from algo_trading.signals import (
    Constant,
    Expression,
    Midpoint,
    PriceForNotional,
    PriceForRestingQuantity,
    TradeAttrImpulse,
    VolumeClockedEMA,
    WeightedEMA,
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

    def test_get_event_weighted_ema_trade_price_signals_returns_average_price_signals(
        self,
    ) -> None:
        signals = get_event_weighted_ema_trade_price_signals(
            "BINANCE.MONUSDTP",
            lengths=[5, 20],
        )

        trade_price = TradeAttrImpulse("BINANCE.MONUSDTP", "price")
        trade_quantity = TradeAttrImpulse("BINANCE.MONUSDTP", "quantity")
        trade_clock = Expression("s0 != 0", [trade_quantity])
        length_5 = Constant(5)
        average_price_5 = WeightedEMA(
            input=trade_price,
            weight=trade_quantity,
            clock=trade_clock,
            length=length_5,
        )
        length_20 = Constant(20)
        average_price_20 = WeightedEMA(
            input=trade_price,
            weight=trade_quantity,
            clock=trade_clock,
            length=length_20,
        )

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
            get_event_weighted_ema_trade_price_signals(
                "BINANCE.MONUSDTP",
                lengths=[],
            )
        with self.assertRaisesRegex(ValueError, "lengths"):
            get_event_weighted_ema_trade_price_signals(
                "BINANCE.MONUSDTP",
                lengths=[0],
            )

    def test_get_volume_clocked_ema_trade_price_signals_returns_average_price_signals(
        self,
    ) -> None:
        signals = get_volume_clocked_ema_trade_price_signals(
            "BINANCE.MONUSDTP",
            half_lives=[1000, 10000],
        )

        trade_price = TradeAttrImpulse("BINANCE.MONUSDTP", "price")
        trade_quantity = TradeAttrImpulse("BINANCE.MONUSDTP", "quantity")
        half_life_1000 = Constant(1000)
        average_price_1000 = VolumeClockedEMA(
            input=trade_price,
            weight=trade_quantity,
            half_life=half_life_1000,
        )
        half_life_10000 = Constant(10000)
        average_price_10000 = VolumeClockedEMA(
            input=trade_price,
            weight=trade_quantity,
            half_life=half_life_10000,
        )

        self.assertIsInstance(signals, OrderedDict)
        self.assertEqual(
            list(signals),
            [
                "trade_volume_clocked_ema_hl1000_BINANCE.MONUSDTP",
                "trade_volume_clocked_ema_hl10000_BINANCE.MONUSDTP",
            ],
        )
        self.assertEqual(
            list(signals.values()),
            [
                average_price_1000,
                average_price_10000,
            ],
        )
        self.assertEqual(average_price_1000.required_instruments, {"BINANCE.MONUSDTP"})
        with self.assertRaisesRegex(ValueError, "half_lives"):
            get_volume_clocked_ema_trade_price_signals(
                "BINANCE.MONUSDTP",
                half_lives=[],
            )
        with self.assertRaisesRegex(ValueError, "half_lives"):
            get_volume_clocked_ema_trade_price_signals(
                "BINANCE.MONUSDTP",
                half_lives=[0],
            )


if __name__ == "__main__":
    unittest.main()
