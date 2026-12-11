from __future__ import annotations

import json
from pathlib import Path
from tempfile import TemporaryDirectory
from typing import Any, Sequence
import unittest

from monte.spread_paper.__main__ import _fetch_poll, _refresh_pool, load_config
from monte.spread_paper.scanner import (
    HotSet,
    aggregate_scan_minute,
    filter_pool,
    pair_universe,
    parse_hl_all_mids,
    parse_hl_universe,
    parse_okx_swap_universe,
    parse_okx_tickers,
    scan_bps,
    scan_spreads,
)
from monte.spread_paper.venues import Quote, scale_quote


class UniversePairingTests(unittest.TestCase):
    def test_k_prefix_pairs_with_base_coin_and_scales(self) -> None:
        pairs = pair_universe(
            ["PEPE-USDT-SWAP", "BTC-USDT-SWAP"],
            ["kPEPE", "BTC"],
        )
        by_coin = {pair.coin: pair for pair in pairs}
        self.assertEqual(set(by_coin), {"PEPE", "BTC"})
        self.assertEqual(by_coin["PEPE"].hl_coin, "kPEPE")
        self.assertEqual(by_coin["PEPE"].okx_inst_id, "PEPE-USDT-SWAP")
        self.assertEqual(by_coin["PEPE"].hl_price_divisor, 1_000.0)
        self.assertEqual(by_coin["PEPE"].hl_size_multiplier, 1_000.0)
        self.assertFalse(by_coin["BTC"].scaled)

        hl_quote = Quote(
            bid=0.0100,
            ask=0.0101,
            bid_sz_usd=5.0,
            ask_sz_usd=6.0,
            fund_bph=0.0,
            bids=((0.0100, 5.0),),
            asks=((0.0101, 6.0),),
        )
        scaled = scale_quote(hl_quote, 1_000.0, 1_000.0)
        self.assertAlmostEqual(scaled.bid, 0.00001)
        self.assertAlmostEqual(scaled.ask, 0.0000101)
        self.assertEqual(scaled.bids, ((0.00001, 5.0),))
        self.assertAlmostEqual(scaled.bid_sz_usd, 5.0)
        self.assertAlmostEqual(
            scan_bps(0.0000099, 0.00001, scaled.ask),
            100.0,
        )


class SuspectFilterTests(unittest.TestCase):
    def test_mid_difference_above_threshold_is_excluded(self) -> None:
        pairs = pair_universe(
            ["PEPE-USDT-SWAP", "BAD-USDT-SWAP", "MANUAL-USDT-SWAP"],
            ["PEPE", "BAD", "MANUAL"],
        )
        okx = {
            "PEPE-USDT-SWAP": (100.0, 100.02),
            "BAD-USDT-SWAP": (1.0, 1.0001),
            "MANUAL-USDT-SWAP": (2.0, 2.0002),
        }
        hl_mids = {"PEPE": 100.0, "BAD": 1.04, "MANUAL": 2.0}

        kept, suspects = filter_pool(pairs, okx, hl_mids, ["MANUAL"], 3.0)

        self.assertEqual([pair.coin for pair in kept], ["PEPE"])
        self.assertEqual([coin for coin, _ in suspects], ["BAD"])
        self.assertGreater(suspects[0][1], 3.0)

    def test_pair_missing_one_venue_is_not_kept(self) -> None:
        pairs = pair_universe(["PEPE-USDT-SWAP"], ["PEPE"])
        for okx_prices, hl_mids in (
            ({}, {}),
            ({"PEPE-USDT-SWAP": (1.0, 1.01)}, {}),
            ({}, {"PEPE": 1.0}),
        ):
            kept, suspects = filter_pool(pairs, okx_prices, hl_mids, [], 3.0)  # type: ignore[arg-type]
            self.assertEqual([pair.coin for pair in kept], [])
            self.assertEqual(suspects, [])

    def test_k_prefixed_pair_is_compared_after_scaling(self) -> None:
        pairs = pair_universe(
            ["PEPE-USDT-SWAP", "BAD-USDT-SWAP"],
            ["kPEPE", "kBAD"],
        )
        okx = {
            "PEPE-USDT-SWAP": (0.0000099, 0.00001),
            "BAD-USDT-SWAP": (1.0, 1.0001),
        }
        hl_mids = {"kPEPE": 0.0101, "kBAD": 0.01}

        kept, suspects = filter_pool(pairs, okx, hl_mids, [], 3.0)

        self.assertEqual([pair.coin for pair in kept], ["PEPE"])
        self.assertEqual([coin for coin, _ in suspects], ["BAD"])


class ScanBpsTests(unittest.TestCase):
    def test_scan_bps_matches_hand_calculation(self) -> None:
        self.assertAlmostEqual(scan_bps(99.9, 100.0, 100.2), 20.0)
        self.assertAlmostEqual(scan_bps(102.0, 103.0, 100.0), 200.0)

    def test_scan_spreads_scales_k_prefixed_mid(self) -> None:
        pairs = pair_universe(["PEPE-USDT-SWAP"], ["kPEPE"])
        values = scan_spreads(
            pairs,
            {"PEPE-USDT-SWAP": (0.0000099, 0.00001)},
            {"kPEPE": 0.0101},
        )
        self.assertAlmostEqual(values["PEPE"], scan_bps(0.0000099, 0.00001, 0.0000101))


class HotSetTests(unittest.TestCase):
    def test_promote_then_remove_after_cooldown(self) -> None:
        hot = HotSet(
            enter_bps=10.0,
            max_hot=12,
            cooldown_s=600.0,
            confirm_rounds=1,
            min_hot_s=0.0,
        )
        self.assertEqual(hot.update(0, {"A": 15.0}, set()), ("A",))
        self.assertEqual(hot.promotions, 1)
        self.assertEqual(hot.update(300, {"A": 5.0}, set()), ("A",))
        self.assertEqual(hot.update(600, {"A": 5.0}, set()), ())
        self.assertEqual(hot.promotions, 1)
        self.assertEqual(hot.update(1_200, {"A": 20.0}, set()), ("A",))
        self.assertEqual(hot.promotions, 2)

    def test_locked_coin_is_never_removed(self) -> None:
        hot = HotSet(
            enter_bps=10.0,
            max_hot=12,
            cooldown_s=600.0,
            confirm_rounds=1,
            min_hot_s=0.0,
        )
        hot.update(0, {"A": 20.0}, set())
        self.assertEqual(hot.update(10_000, {"A": 1.0}, {"A"}), ("A",))

    def test_max_hot_keeps_locked_and_highest_spreads(self) -> None:
        hot = HotSet(
            enter_bps=10.0,
            max_hot=2,
            cooldown_s=600.0,
            confirm_rounds=1,
            min_hot_s=0.0,
        )
        values = {"A": 50.0, "B": 40.0, "C": 30.0}
        self.assertEqual(hot.update(0, values, set()), ("A", "B"))
        self.assertEqual(hot.update(1, values, {"C"}), ("A", "C"))

    def test_resident_coins_are_always_hot(self) -> None:
        hot = HotSet(
            enter_bps=10.0,
            max_hot=1,
            cooldown_s=600.0,
            confirm_rounds=1,
            resident=["R"],
        )
        self.assertEqual(hot.update(0, {"R": 0.0, "A": 50.0}, set()), ("R",))

    def test_two_consecutive_rounds_are_required_to_promote(self) -> None:
        hot = HotSet(enter_bps=10.0, max_hot=12, cooldown_s=600.0)
        self.assertEqual(hot.update(0, {"A": 15.0}, set()), ())
        self.assertEqual(hot.update(2, {"A": 15.0}, set()), ("A",))
        self.assertEqual(hot.promotions, 1)

        reset = HotSet(enter_bps=10.0, max_hot=12, cooldown_s=1.0)
        self.assertEqual(reset.update(0, {"B": 15.0}, set()), ())
        self.assertEqual(reset.update(2, {"B": 5.0}, set()), ())
        self.assertEqual(reset.update(4, {"B": 15.0}, set()), ())
        self.assertEqual(reset.update(6, {"B": 15.0}, set()), ("B",))

    def test_new_hot_coin_keeps_its_slot_for_min_hot_s(self) -> None:
        hot = HotSet(
            enter_bps=10.0,
            max_hot=2,
            cooldown_s=600.0,
            confirm_rounds=1,
            min_hot_s=120.0,
        )
        self.assertEqual(hot.update(0, {"A": 20.0, "B": 11.0}, set()), ("A", "B"))
        self.assertEqual(hot.update(10, {"A": 20.0, "B": 11.0, "C": 100.0}, set()), ("A", "B"))
        self.assertEqual(hot.update(120, {"A": 20.0, "B": 11.0, "C": 100.0}, set()), ("A", "C"))


class ScanParserTests(unittest.TestCase):
    def test_okx_universe_and_tickers(self) -> None:
        instruments = json.loads(
            """
            {"data": [
              {"instId": "PEPE-USDT-SWAP", "state": "live"},
              {"instId": "BTC-USDT-SWAP", "state": "live"},
              {"instId": "OLD-USDT-SWAP", "state": "suspend"},
              {"instId": "BTC-USD-SWAP", "state": "live"}
            ]}
            """
        )
        self.assertEqual(
            parse_okx_swap_universe(instruments),
            ["PEPE-USDT-SWAP", "BTC-USDT-SWAP"],
        )

        tickers = json.loads(
            """
            {"data": [
              {"instId": "PEPE-USDT-SWAP", "bidPx": "0.0000099", "askPx": "0.00001"},
              {"instId": "EMPTY-USDT-SWAP", "bidPx": "", "askPx": "1"}
            ]}
            """
        )
        self.assertEqual(
            parse_okx_tickers(tickers),
            {"PEPE-USDT-SWAP": (0.0000099, 0.00001)},
        )

    def test_hyperliquid_universe_and_all_mids(self) -> None:
        contexts = json.loads(
            """
            [{"universe": [
              {"name": "PEPE"},
              {"name": "OLD", "isDelisted": true},
              {"name": "BTC"}
            ]}, []]
            """
        )
        self.assertEqual(parse_hl_universe(contexts), ["PEPE", "BTC"])

        mids = json.loads(
            """
            {"PEPE": "0.0000101", "#123": "1", "@1": "2", "ZERO": "0"}
            """
        )
        self.assertEqual(parse_hl_all_mids(mids), {"PEPE": 0.0000101})


class ScanAggregationTests(unittest.TestCase):
    def test_minute_rows_match_hand_calculation(self) -> None:
        rows = aggregate_scan_minute(
            120,
            {"A": [5.0, 15.0, 25.0, 55.0], "B": [1.0, 2.0]},
            {"A"},
        )
        self.assertEqual([row["coin"] for row in rows], ["A", "B"])
        a = rows[0]
        self.assertEqual(a["minute_ts"], 120)
        self.assertEqual(a["samples"], 4)
        self.assertAlmostEqual(float(a["scan_bps_median"]), 20.0)
        self.assertAlmostEqual(float(a["scan_bps_max"]), 55.0)
        self.assertEqual(a["n_ge_10"], 3)
        self.assertEqual(a["n_ge_20"], 2)
        self.assertEqual(a["n_ge_30"], 1)
        self.assertEqual(a["n_ge_50"], 1)
        self.assertEqual(a["hot"], 1)
        b = rows[1]
        self.assertAlmostEqual(float(b["scan_bps_median"]), 1.5)
        self.assertEqual(b["n_ge_10"], 0)
        self.assertEqual(b["hot"], 0)


class _FakeAdapter:
    name = "FAKE"
    skipped = 0
    last_error: str | None = None

    def __init__(self) -> None:
        self.calls: list[list[str]] = []
        self.universe_calls = 0

    def fetch(self, coins: Sequence[str]) -> dict[str, Quote]:
        self.calls.append(list(coins))
        return {}

    def fetch_bids_asks(self) -> dict[str, tuple[float, float]]:
        raise AssertionError("configured universe must not scan")

    def fetch_all_mids(self) -> dict[str, float]:
        raise AssertionError("configured universe must not scan")

    def fetch_universe(self) -> list[str]:
        self.universe_calls += 1
        return []


class PoolRefreshTests(unittest.TestCase):
    def test_refresh_is_skipped_when_either_batch_quote_is_empty(self) -> None:
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "config.json"
            path.write_text(
                json.dumps(
                    {
                        "coins": [],
                        "universe": "auto",
                        "out": str(Path(tmp) / "unused"),
                    }
                ),
                encoding="utf-8",
            )
            config = load_config(path)

        for okx_prices, hl_mids in (
            ({}, {"PEPE": 1.0}),
            ({"PEPE-USDT-SWAP": (1.0, 1.01)}, {}),
            ({}, {}),
        ):
            okx = _FakeAdapter()
            hyperliquid = _FakeAdapter()
            result = _refresh_pool(  # type: ignore[arg-type]
                config, okx, hyperliquid, okx_prices, hl_mids
            )
            self.assertIsNone(result)
            self.assertEqual(okx.universe_calls, 0)
            self.assertEqual(hyperliquid.universe_calls, 0)


class ConfiguredUniverseTests(unittest.TestCase):
    def test_configured_poll_only_touches_configured_coins(self) -> None:
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "config.json"
            payload: dict[str, Any] = {
                "coins": [
                    {"coin": "TEST", "okx_inst_id": "TEST-USDT-SWAP", "hl_coin": "TEST"}
                ],
                "out": str(Path(tmp) / "unused"),
            }
            path.write_text(json.dumps(payload), encoding="utf-8")
            config = load_config(path)

        self.assertEqual(config.universe, "configured")
        okx = _FakeAdapter()
        hyperliquid = _FakeAdapter()
        self.assertEqual(_fetch_poll(config.coins, okx, hyperliquid, 0), [])  # type: ignore[arg-type]
        self.assertEqual(okx.calls, [["TEST-USDT-SWAP"]])
        self.assertEqual(hyperliquid.calls, [["TEST"]])


if __name__ == "__main__":
    unittest.main()
