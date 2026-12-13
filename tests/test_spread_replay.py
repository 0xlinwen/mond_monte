from __future__ import annotations

from dataclasses import replace
from datetime import datetime, timezone
import math
from pathlib import Path
import re
from types import SimpleNamespace
import unittest

import numpy as np

from monte.spread_replay import analytics
from monte.spread_replay.analytics import ReplayConfig
from monte.spread_replay.report import RankRow, build_report, rank_rows, render_text

BASE_NS = 1_700_000_000_000_000_000


def make_series(
    pfn_bid,
    pfn_ask,
    *,
    top_bid=None,
    top_ask=None,
    valid=None,
) -> dict[str, np.ndarray]:
    bid = np.asarray(pfn_bid, dtype=np.float32)
    ask = np.asarray(pfn_ask, dtype=np.float32)
    n = bid.size
    return {
        "pfn_bid": bid,
        "pfn_ask": ask,
        "top_bid": bid.copy() if top_bid is None else np.asarray(top_bid, dtype=np.float32),
        "top_ask": ask.copy() if top_ask is None else np.asarray(top_ask, dtype=np.float32),
        "valid": np.ones(n, dtype=np.uint8) if valid is None else np.asarray(valid, dtype=np.uint8),
    }


def pair_window(
    s_values,
    *,
    direction: int = 1,
    valid_a=None,
    valid_b=None,
    venues: tuple[str, str] = ("a", "b"),
    coin: str = "X",
    start_ns: int = BASE_NS,
    grid_ms: int = 50,
    top_a=None,
    top_b=None,
) -> SimpleNamespace:
    s = np.asarray(s_values, dtype=np.float64)
    n = s.size
    hundred = np.full(n, 100.0)
    if direction == 1:
        a_bid, a_ask = hundred, hundred
        b_bid = hundred * (1.0 + s / 1e4)
        b_ask = hundred * (1.0 + s / 1e4)
    else:
        b_bid, b_ask = hundred, hundred
        a_bid = hundred * (1.0 + s / 1e4)
        a_ask = hundred * (1.0 + s / 1e4)
    a = make_series(a_bid, a_ask, valid=valid_a)
    b = make_series(b_bid, b_ask, valid=valid_b)
    if top_a is not None:
        a["top_bid"], a["top_ask"] = (np.asarray(item, dtype=np.float32) for item in top_a)
    if top_b is not None:
        b["top_bid"], b["top_ask"] = (np.asarray(item, dtype=np.float32) for item in top_b)
    ts_ns = start_ns + np.arange(n, dtype=np.int64) * grid_ms * 1_000_000
    return SimpleNamespace(
        grid_ms=grid_ms,
        ts_ns=ts_ns,
        series={(venues[0], coin): a, (venues[1], coin): b},
    )


def config(**overrides) -> ReplayConfig:
    values = {
        "venues": ("a", "b"),
        "min_common_coins": 1,
        "taker_bps": {"a": 5.0, "b": 5.0},
        "latency_ms": {"a": 100.0, "b": 100.0},
    }
    values.update(overrides)
    return ReplayConfig(**values)


def prepare(window, cfg: ReplayConfig):
    return analytics.prepare_pair(window, "X", "a", "b", cfg)


def runs_for(pair, cfg: ReplayConfig):
    return analytics.event_runs(analytics.entry_condition(pair, cfg.entry_bps), pair.x, pair.y)


class SpreadDirectionTest(unittest.TestCase):
    def test_both_directions_and_direction_flag(self) -> None:
        a = make_series([100.0, 101.0], [100.0, 101.0])
        b = make_series([101.0, 100.0], [101.0, 100.0])
        ts_ns = BASE_NS + np.arange(2, dtype=np.int64) * 50_000_000
        window = SimpleNamespace(
            grid_ms=50,
            ts_ns=ts_ns,
            series={("a", "X"): a, ("b", "X"): b},
        )
        pair = prepare(window, config())

        self.assertAlmostEqual(float(pair.x[0]), 100.0, places=4)
        self.assertAlmostEqual(float(pair.y[0]), (100.0 / 101.0 - 1.0) * 1e4, places=4)
        self.assertAlmostEqual(float(pair.s[0]), 100.0, places=4)
        self.assertEqual(int(pair.direction[0]), 1)
        self.assertAlmostEqual(float(pair.x[1]), (100.0 / 101.0 - 1.0) * 1e4, places=4)
        self.assertAlmostEqual(float(pair.y[1]), 100.0, places=4)
        self.assertAlmostEqual(float(pair.s[1]), 100.0, places=4)
        self.assertEqual(int(pair.direction[1]), 2)

    def test_invalid_leg_makes_spread_unusable(self) -> None:
        window = pair_window([100.0, 100.0], valid_b=[1, 0])
        pair = prepare(window, config())

        self.assertTrue(bool(pair.vv[0]))
        self.assertFalse(bool(pair.vv[1]))
        self.assertTrue(math.isnan(float(pair.s[1])))


class FilterAndEventTest(unittest.TestCase):
    def test_width_sum_twenty_kept_and_more_dropped(self) -> None:
        window = pair_window([100.0, 100.0])
        pair0 = prepare(window, config())
        a_top_bid = np.full(2, 100.0 * (1.0 - 5e-4))
        a_top_ask = np.full(2, 100.0 * (1.0 + 5e-4))
        b_mid = (pair0.b_pfn_bid + pair0.b_pfn_ask) / 2.0
        window.series[("a", "X")]["top_bid"] = a_top_bid.astype(np.float32)
        window.series[("a", "X")]["top_ask"] = a_top_ask.astype(np.float32)
        window.series[("b", "X")]["top_bid"] = (b_mid * (1.0 - 5e-4)).astype(np.float32)
        window.series[("b", "X")]["top_ask"] = (b_mid * (1.0 + 5e-4)).astype(np.float32)
        pair = prepare(window, config())
        width = float(
            (pair.a_top_ask[0] - pair.a_top_bid[0]) / ((pair.a_top_ask[0] + pair.a_top_bid[0]) * 0.5) * 1e4
            + (pair.b_top_ask[0] - pair.b_top_bid[0]) / ((pair.b_top_ask[0] + pair.b_top_bid[0]) * 0.5) * 1e4
        )
        self.assertAlmostEqual(width, 20.0, places=3)
        self.assertTrue(bool(prepare(window, replace(config(), width_bps=width)).fl[0]))
        self.assertFalse(bool(prepare(window, replace(config(), width_bps=width - 1e-9)).fl[0]))

    def test_events_break_on_invalid_point_and_direction_change(self) -> None:
        x = np.array([100.0, 100.0, 100.0, 90.0, 90.0])
        y = np.array([0.0, 0.0, 0.0, 100.0, 100.0])
        changed = analytics.event_runs(np.ones(5, dtype=bool), x, y)
        self.assertEqual(changed.starts.tolist(), [0, 3])
        self.assertEqual(changed.lengths.tolist(), [3, 2])
        self.assertEqual(changed.directions.tolist(), [1, 2])

        broken = analytics.event_runs(np.array([True, True, False, True, True]), x, np.zeros(5))
        self.assertEqual(broken.starts.tolist(), [0, 3])
        self.assertEqual(broken.lengths.tolist(), [2, 2])

    def test_entry_threshold_includes_equality(self) -> None:
        pair = prepare(pair_window([100.0, 99.0, 100.0]), config())
        cond = analytics.entry_condition(pair, 100.0)
        self.assertEqual(cond.tolist(), [True, False, True])

    def test_entry_uses_later_leg_delay(self) -> None:
        window = pair_window([100.0] * 30)
        cfg = config(latency_ms={"a": 100.0, "b": 500.0})
        pair = prepare(window, cfg)
        runs = runs_for(pair, cfg)
        trades = analytics.simulate(pair, runs.starts, runs.directions, cfg)

        self.assertEqual(len(trades), 1)
        self.assertEqual(trades[0].entry_index, 10)
        self.assertAlmostEqual(trades[0].entry_bps, 100.0, places=4)

    def test_fill_index_forward_then_backward(self) -> None:
        forward = np.array([True, False, False, False, True])
        self.assertEqual(analytics.fill_index(forward, 1, 5), 4)
        backward = np.array([True, False, False])
        self.assertEqual(analytics.fill_index(backward, 1, 3), 0)
        clipped = np.array([True, True])
        self.assertEqual(analytics.fill_index(clipped, 10, 2), 1)
        self.assertEqual(analytics.fill_index(np.zeros(3, dtype=bool), 1, 3), -1)


class SimulationTest(unittest.TestCase):
    def test_take_profit_stop_loss_and_cooldown(self) -> None:
        cfg = config()
        take_profit_window = pair_window([100.0] * 20 + [70.0] * 10)
        pair = prepare(take_profit_window, cfg)
        runs = runs_for(pair, cfg)
        trades = analytics.simulate(pair, runs.starts, runs.directions, cfg)
        self.assertEqual(len(trades), 1)
        self.assertEqual(trades[0].kind, "TP")
        self.assertEqual(trades[0].entry_index, 2)
        self.assertEqual(trades[0].exit_index, 22)

        stop_window = pair_window([100.0] * 20 + [220.0] * 10)
        pair = prepare(stop_window, cfg)
        runs = runs_for(pair, cfg)
        trades = analytics.simulate(pair, runs.starts, runs.directions, cfg)
        self.assertEqual(len(trades), 1)
        self.assertEqual(trades[0].kind, "SL")
        self.assertLessEqual(trades[0].cap_bps, -100.0)

        cooldown_window = pair_window([100.0] * 20 + [220.0] * 12080)
        pair = prepare(cooldown_window, cfg)
        starts = np.array([0, 100, 12030], dtype=np.int64)
        directions = np.ones(3, dtype=np.int8)
        trades = analytics.simulate(pair, starts, directions, cfg)
        self.assertEqual([trade.kind for trade in trades], ["SL", "HOLD"])
        self.assertEqual(trades[1].entry_index, 12032)

    def test_window_end_hold_marks_last_book(self) -> None:
        cfg = config()
        window = pair_window([100.0] * 30)
        pair = prepare(window, cfg)
        runs = runs_for(pair, cfg)
        trades = analytics.simulate(pair, runs.starts, runs.directions, cfg)

        self.assertEqual(len(trades), 1)
        self.assertEqual(trades[0].kind, "HOLD")
        self.assertEqual(trades[0].exit_index, 29)
        self.assertAlmostEqual(trades[0].cap_bps, 0.0, places=4)
        self.assertAlmostEqual(trades[0].hold_s, (29 - 2) * 0.05, places=6)

    def test_fill_columns_use_two_leg_pfn(self) -> None:
        # Top prices differ from PriceForNotional on purpose: entry, exit and
        # the current spread used for TP/SL must all use the two PFN legs.
        a = make_series([99.99] * 3, [100.05] * 3, top_bid=[100.0] * 3, top_ask=[100.01] * 3)
        b = make_series([100.30] * 3, [100.45] * 3, top_bid=[100.40] * 3, top_ask=[100.41] * 3)
        window = SimpleNamespace(
            grid_ms=50,
            ts_ns=BASE_NS + np.arange(3, dtype=np.int64) * 50_000_000,
            series={("a", "X"): a, ("b", "X"): b},
        )
        cfg = config(latency_ms={"a": 100.0, "b": 100.0})
        pair = prepare(window, cfg)
        trades = analytics.simulate(pair, np.array([0]), np.array([1], dtype=np.int8), cfg)
        self.assertEqual(len(trades), 1)
        self.assertAlmostEqual(
            trades[0].entry_bps,
            (float(pair.b_pfn_bid[2]) / float(pair.a_pfn_ask[2]) - 1.0) * 1e4,
            places=6,
        )
        self.assertAlmostEqual(
            trades[0].exit_bps,
            (float(pair.b_pfn_ask[2]) / float(pair.a_pfn_bid[2]) - 1.0) * 1e4,
            places=6,
        )
        self.assertAlmostEqual(
            float(pair.exit_1[2]),
            (float(pair.b_pfn_ask[2]) / float(pair.a_pfn_bid[2]) - 1.0) * 1e4,
            places=6,
        )

        a2 = make_series([100.30] * 3, [100.45] * 3, top_bid=[100.40] * 3, top_ask=[100.41] * 3)
        b2 = make_series([99.99] * 3, [100.05] * 3, top_bid=[100.0] * 3, top_ask=[100.01] * 3)
        window2 = SimpleNamespace(
            grid_ms=50,
            ts_ns=BASE_NS + np.arange(3, dtype=np.int64) * 50_000_000,
            series={("a", "X"): a2, ("b", "X"): b2},
        )
        pair2 = prepare(window2, cfg)
        trades2 = analytics.simulate(pair2, np.array([0]), np.array([2], dtype=np.int8), cfg)
        self.assertEqual(len(trades2), 1)
        self.assertAlmostEqual(
            trades2[0].entry_bps,
            (float(pair2.a_pfn_bid[2]) / float(pair2.b_pfn_ask[2]) - 1.0) * 1e4,
            places=6,
        )
        self.assertAlmostEqual(
            trades2[0].exit_bps,
            (float(pair2.a_pfn_ask[2]) / float(pair2.b_pfn_bid[2]) - 1.0) * 1e4,
            places=6,
        )
        self.assertAlmostEqual(
            float(pair2.exit_2[2]),
            (float(pair2.a_pfn_ask[2]) / float(pair2.b_pfn_bid[2]) - 1.0) * 1e4,
            places=6,
        )

    def test_fee_tiers_and_notional(self) -> None:
        caps = [100.0, 50.0]
        self.assertAlmostEqual(analytics.net_usd(caps, 19.0, 1000.0), 11.2, places=6)
        self.assertAlmostEqual(analytics.net_usd(caps, 12.0, 1000.0), 12.6, places=6)
        self.assertAlmostEqual(analytics.net_usd(caps, 6.0, 1000.0), 13.8, places=6)
        self.assertAlmostEqual(analytics.net_usd([100.0], 19.0, 1000.0), 8.1, places=6)
        cfg = config(taker_bps={"okx": 5.0, "hl": 4.5})
        self.assertAlmostEqual(analytics.combo_fee_bps(cfg, "okx", "hl"), 19.0, places=6)


class FeeScheduleTest(unittest.TestCase):
    def test_taker_bps_match_fees_rs_perpetuals(self) -> None:
        fees_rs = (Path(__file__).resolve().parents[1] / "crates/venues/src/fees.rs").read_text()
        perps = dict(
            re.findall(
                r"^\s*(\w+)::VENUE if perp => bps\([0-9.]+, ([0-9.]+)\)",
                fees_rs,
                re.MULTILINE,
            )
        )
        lighter = re.search(r"^\s*lighter::VENUE => bps\([0-9.]+, ([0-9.]+)\)", fees_rs, re.MULTILINE)
        hyperliquid = re.search(
            r"^\s*\(true, false\) => bps\([0-9.]+, ([0-9.]+)\)", fees_rs, re.MULTILINE
        )
        self.assertIsNotNone(lighter)
        self.assertIsNotNone(hyperliquid)
        perps["lighter"] = lighter.group(1)
        perps["hl"] = hyperliquid.group(1)
        self.assertEqual(
            {venue: float(bps) for venue, bps in perps.items()},
            dict(analytics.TAKER_BPS),
        )


class NormalSpreadTest(unittest.TestCase):
    def test_static_norm_uses_valid_spreads_only(self) -> None:
        window = pair_window([10.0, 30.0, 20.0, 999.0], valid_b=[1, 1, 1, 0])
        pair = prepare(window, config())
        self.assertAlmostEqual(analytics.static_norm(pair), 20.0, places=3)

    def test_roll_norm_warmup_and_minimum_minutes(self) -> None:
        n = 13 * 1200
        values = np.repeat(np.arange(13, dtype=np.float64) * 10.0, 1200)
        pair = prepare(pair_window(values), config())
        rolling = analytics.roll_norm(pair, config())
        self.assertTrue(math.isnan(float(rolling[9 * 1200])))
        self.assertAlmostEqual(float(rolling[10 * 1200]), 45.0, places=3)
        self.assertAlmostEqual(float(rolling[11 * 1200]), 50.0, places=3)

        valid_b = np.ones(n, dtype=np.uint8)
        valid_b[5 * 1200 : 6 * 1200] = 0
        pair = prepare(pair_window(values, valid_b=valid_b), config())
        rolling = analytics.roll_norm(pair, config())
        self.assertTrue(math.isnan(float(rolling[10 * 1200])))
        self.assertAlmostEqual(float(rolling[11 * 1200]), 50.0, places=3)

    def test_roll_norm_crosses_midnight_using_previous_day(self) -> None:
        start_ns = int(datetime(2026, 12, 11, 23, 50, tzinfo=timezone.utc).timestamp() * 1e9)
        values = np.repeat(np.arange(20, dtype=np.float64) * 10.0, 1200)
        window = pair_window(values, start_ns=start_ns)
        pair = prepare(window, config())
        rolling = analytics.roll_norm(pair, config())

        self.assertTrue(math.isnan(float(rolling[5 * 1200])))
        self.assertAlmostEqual(float(rolling[10 * 1200]), 45.0, places=3)
        self.assertEqual(analytics.utc_day(int(window.ts_ns[9 * 1200])), "2026-12-11")
        self.assertEqual(analytics.utc_day(int(window.ts_ns[10 * 1200])), "2026-12-12")


class FrequencyTest(unittest.TestCase):
    def test_event_count_rate_and_duration_median(self) -> None:
        n = 72_000
        values = np.zeros(n)
        values[0:10] = 30.0
        values[1000:1005] = 15.0
        values[2000:2003] = 30.0
        pair = prepare(pair_window(values), config())

        above_20 = analytics.frequency(pair, config(), 20.0, filtered=False)
        self.assertEqual(above_20.events, 2)
        self.assertAlmostEqual(above_20.events_per_hour, 2.0, places=6)
        self.assertAlmostEqual(above_20.median_duration_ms, 325.0, places=6)

        above_10 = analytics.frequency(pair, config(), 10.0, filtered=False)
        self.assertEqual(above_10.events, 3)
        self.assertAlmostEqual(above_10.events_per_hour, 3.0, places=6)
        self.assertAlmostEqual(above_10.median_duration_ms, 250.0, places=6)


class ReportTest(unittest.TestCase):
    def test_trades_belong_to_entry_utc_day(self) -> None:
        start_ns = int(datetime(2026, 12, 11, 23, 59, 59, tzinfo=timezone.utc).timestamp() * 1e9)
        values = np.zeros(40)
        values[0:5] = 100.0
        values[5:10] = 70.0
        values[20:25] = 100.0
        values[25:35] = 70.0
        window = pair_window(values, start_ns=start_ns)
        cfg = config()
        report = build_report(window, cfg)

        self.assertEqual([(row.day, row.opens, row.take_profit) for row in report.daily], [
            ("2026-12-11", 1, 1),
            ("2026-12-12", 1, 1),
        ])
        for row in report.daily:
            self.assertAlmostEqual(row.net_usd_base, 1.0, places=3)
            self.assertAlmostEqual(row.net_usd_12, 1.8, places=3)
            self.assertAlmostEqual(row.net_usd_6, 2.4, places=3)

    def test_render_freq_shows_zero_for_day_without_filtered_events(self) -> None:
        start_ns = int(datetime(2026, 12, 11, 23, 59, tzinfo=timezone.utc).timestamp() * 1e9)
        values = np.zeros(2400)
        values[:1200] = 100.0
        wide_top = (np.full(2400, 100.0), np.full(2400, 300.0))
        window = pair_window(values, start_ns=start_ns, top_a=wide_top)

        text = render_text(build_report(window, config()))

        lines = text.splitlines()
        start = lines.index("按 UTC 日：")
        day_line = next(line for line in lines[start + 1 :] if "2026-12-11" in line)
        self.assertEqual(day_line.split()[-4:], ["0", "0", "1", "1"])

    def test_zeta_and_thin_common_coin_combos_are_removed(self) -> None:
        cfg = config(min_common_coins=10)
        coins = [f"C{index}" for index in range(9)] + ["ZETA"]
        series = {}
        for coin in coins:
            series[("a", coin)] = make_series([100.0] * 4, [100.0] * 4)
            series[("b", coin)] = make_series([100.0] * 4, [100.0] * 4)
        ts_ns = BASE_NS + np.arange(4, dtype=np.int64) * 50_000_000
        window = SimpleNamespace(grid_ms=50, ts_ns=ts_ns, series=series)
        report = build_report(window, cfg)

        self.assertEqual(report.rank, [])
        self.assertEqual(len(report.coverage.excluded), 1)
        self.assertEqual(report.coverage.excluded[0].n_coins, 9)
        self.assertNotIn("ZETA", report.coverage.coins)

        series[("a", "C9")] = make_series([100.0] * 4, [100.0] * 4)
        series[("b", "C9")] = make_series([100.0] * 4, [100.0] * 4)
        report = build_report(window, cfg)
        self.assertEqual(len(report.rank), 1)
        self.assertEqual(report.rank[0].n_coins, 10)

    def test_warmup_rows_only_feed_roll_norm(self) -> None:
        n = 20 * 1200
        values = np.zeros(n)
        values[: 10 * 1200] = 1000.0
        start_ns = BASE_NS + 10 * 1200 * 50 * 1_000_000
        window = pair_window(values)
        cfg = config(trade_start_ns=start_ns)
        rolling = analytics.roll_norm(prepare(window, cfg), cfg)
        self.assertAlmostEqual(float(rolling[10 * 1200]), 1000.0, places=3)

        report = build_report(window, cfg)
        self.assertEqual(report.coverage.warmup_rows, 12000)
        self.assertEqual(report.coverage.n_rows, 12000)
        self.assertAlmostEqual(report.coverage.window_hours, 12000 * 0.05 / 3600.0, places=6)
        self.assertEqual(
            [(row.opens, row.take_profit, row.stop_loss, row.hold) for row in report.rank],
            [(0, 0, 0, 0)],
        )
        full_freq = [row for row in report.freq if row.day is None]
        self.assertEqual(len(full_freq), 4)
        self.assertTrue(all(row.events == 0 for row in full_freq))
        self.assertTrue(report.daily)
        self.assertTrue(all(row.opens == 0 for row in report.daily))

    def test_rank_is_descending_and_stable_on_ties(self) -> None:
        def row(combo: str, net: float) -> RankRow:
            a, b = combo.lower().split("-")
            return RankRow(0, combo, a, b, 1, 0, 0, 0, 0, net, net, net, 0.0)

        ordered = rank_rows([row("A-B", 1.0), row("A-C", 2.0), row("B-C", 1.0)])
        self.assertEqual([item.combo for item in ordered], ["A-C", "A-B", "B-C"])
        self.assertEqual([item.rank for item in ordered], [1, 2, 3])

    def test_build_report_is_deterministic(self) -> None:
        start_ns = int(datetime(2026, 12, 11, 23, 59, 59, tzinfo=timezone.utc).timestamp() * 1e9)
        values = np.zeros(40)
        values[0:5] = 100.0
        values[5:10] = 70.0
        values[20:25] = 100.0
        values[25:35] = 70.0
        window = pair_window(values, start_ns=start_ns)
        cfg = config()
        first = build_report(window, cfg)
        second = build_report(window, cfg)

        self.assertEqual(first.to_json(), second.to_json())
        self.assertIn("表1", render_text(first))


if __name__ == "__main__":
    unittest.main()
