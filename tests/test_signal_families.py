from __future__ import annotations

from collections import OrderedDict
import unittest

from algo_trading.signal_families.book import (
    get_midpoint_signal,
    get_pfn_signals,
    get_pfrq_signals,
)
from algo_trading.signal_families.relative_price import (
    get_relative_price_signals_auto_ratio,
    get_relative_price_signals_static_ratio,
)
from algo_trading.signal_families.trade_price import (
    get_event_weighted_ema_trade_price_signals,
    get_volume_clocked_ema_trade_price_signals,
)
from algo_trading.signals import (
    Constant,
    EMA,
    Expression,
    Hold,
    Midpoint,
    PriceForNotional,
    PriceForRestingQuantity,
    TimeClock,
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
                PriceForNotional("OKX.MONUSDT", 100, invalid_if_out_of_size=False),
                PriceForNotional("OKX.MONUSDT", 1000, invalid_if_out_of_size=False),
                PriceForNotional("OKX.MONUSDT", 10000, invalid_if_out_of_size=False),
                PriceForNotional("OKX.MONUSDT", 50000, invalid_if_out_of_size=False),
            ],
        )

    def test_get_pfn_signals_accepts_custom_notional_options(self) -> None:
        signals = get_pfn_signals("OKX.MONUSDT", notionals=[2500, 7500])

        self.assertEqual(
            list(signals),
            [
                "pfn_2500_OKX.MONUSDT",
                "pfn_7500_OKX.MONUSDT",
            ],
        )
        self.assertEqual(
            list(signals.values()),
            [
                PriceForNotional("OKX.MONUSDT", 2500, invalid_if_out_of_size=False),
                PriceForNotional("OKX.MONUSDT", 7500, invalid_if_out_of_size=False),
            ],
        )
        with self.assertRaisesRegex(ValueError, "notionals"):
            get_pfn_signals("OKX.MONUSDT", notionals=[])
        with self.assertRaisesRegex(ValueError, "notionals"):
            get_pfn_signals("OKX.MONUSDT", notionals=[0])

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

    def test_get_relative_price_signals_auto_ratio_returns_adjusted_relative_price_signal(
        self,
    ) -> None:
        signals = get_relative_price_signals_auto_ratio(
            instrument="BINANCE.MONUSDTP",
            ref_instrument="OKX.MONUSDT",
            traded_size=[1000, 2000],
            ref_size=[5000],
            ema_length=[5, 10],
            ema_length_benchmark=15,
        )

        def expected_signal(traded_size: int, ema_length: int) -> Expression:
            clock = TimeClock(0.1)
            short_length = Constant(ema_length)
            long_length = Constant(ema_length + 15)
            ref_price = PriceForNotional(
                "OKX.MONUSDT",
                5000,
                "mean",
                invalid_if_out_of_size=False,
            )
            ref_short = EMA(input=ref_price, clock=clock, length=short_length)
            ref_long = EMA(input=ref_price, clock=clock, length=long_length)
            ref_delta = Expression("s0 - s1", [ref_short, ref_long])
            trade_price = PriceForNotional(
                "BINANCE.MONUSDTP",
                traded_size,
                "mean",
                invalid_if_out_of_size=False,
            )
            trade_short = EMA(input=trade_price, clock=clock, length=short_length)
            trade_long = EMA(input=trade_price, clock=clock, length=long_length)
            trade_delta = Expression("s0 - s1", [trade_short, trade_long])
            ratio = Expression("s0 / s1", [trade_delta, ref_delta])
            safe_ratio_update = Expression("abs(s0) > s1", [ref_delta, Constant(0.00001)])
            safe_ratio = Hold(ratio, safe_ratio_update)
            return Expression(
                "s0 + s1 * (s2 - s3)",
                [trade_short, safe_ratio, ref_price, ref_short],
            )

        self.assertIsInstance(signals, OrderedDict)
        self.assertEqual(
            list(signals),
            [
                "rel_px_auto_BINANCE.MONUSDTP_1000_vs_OKX.MONUSDT_5000_ema5_b15",
                "rel_px_auto_BINANCE.MONUSDTP_1000_vs_OKX.MONUSDT_5000_ema10_b15",
                "rel_px_auto_BINANCE.MONUSDTP_2000_vs_OKX.MONUSDT_5000_ema5_b15",
                "rel_px_auto_BINANCE.MONUSDTP_2000_vs_OKX.MONUSDT_5000_ema10_b15",
            ],
        )
        self.assertEqual(
            list(signals.values()),
            [
                expected_signal(1000, 5),
                expected_signal(1000, 10),
                expected_signal(2000, 5),
                expected_signal(2000, 10),
            ],
        )
        relative_price = next(iter(signals.values()))
        self.assertEqual(
            relative_price.required_instruments,
            {"BINANCE.MONUSDTP", "OKX.MONUSDT"},
        )
        with self.assertRaisesRegex(ValueError, "traded_size"):
            get_relative_price_signals_auto_ratio(
                "BINANCE.MONUSDTP",
                "OKX.MONUSDT",
                [0],
                [5000],
                [5],
            )

    def test_get_relative_price_signals_static_ratio_uses_constant_ratio(
        self,
    ) -> None:
        signals = get_relative_price_signals_static_ratio(
            instrument="BINANCE.MONUSDTP",
            ref_instrument="OKX.MONUSDT",
            traded_size=[1000],
            ref_size=[5000],
            ema_length=[5],
        )

        clock = TimeClock(0.1)
        short_length = Constant(5)
        ref_price = PriceForNotional(
            "OKX.MONUSDT",
            5000,
            "mean",
            invalid_if_out_of_size=False,
        )
        ref_short = EMA(input=ref_price, clock=clock, length=short_length)
        trade_price = PriceForNotional(
            "BINANCE.MONUSDTP",
            1000,
            "mean",
            invalid_if_out_of_size=False,
        )
        trade_short = EMA(input=trade_price, clock=clock, length=short_length)
        relative_price = Expression(
            "s0 + s1 * (s2 - s3)",
            [trade_short, Constant(1), ref_price, ref_short],
        )

        self.assertIsInstance(signals, OrderedDict)
        self.assertEqual(
            list(signals),
            ["rel_px_fixed_BINANCE.MONUSDTP_1000_vs_OKX.MONUSDT_5000_ema5_ratio1"],
        )
        self.assertEqual(list(signals.values()), [relative_price])
        self.assertEqual(
            relative_price.required_instruments,
            {"BINANCE.MONUSDTP", "OKX.MONUSDT"},
        )
        custom_ratio_signals = get_relative_price_signals_static_ratio(
            "BINANCE.MONUSDTP",
            "OKX.MONUSDT",
            [1000],
            [5000],
            [5],
            ratio=2,
        )
        self.assertEqual(
            list(custom_ratio_signals),
            ["rel_px_fixed_BINANCE.MONUSDTP_1000_vs_OKX.MONUSDT_5000_ema5_ratio2"],
        )
        with self.assertRaisesRegex(ValueError, "ratio"):
            get_relative_price_signals_static_ratio(
                "BINANCE.MONUSDTP",
                "OKX.MONUSDT",
                [1000],
                [5000],
                [5],
                ratio=True,
            )


if __name__ == "__main__":
    unittest.main()
