from __future__ import annotations

import csv
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from typing import Any
import unittest

from monte.spread_paper.engine import (
    BOTH_NEXT,
    BOTH_NOW,
    CONVERGED,
    ONE_LEG,
    QUOTE_COLUMNS,
    SPREAD_STOP,
    TIME_STOP,
    SCENARIOS,
    Snapshot,
    SpreadPaperEngine,
)
from monte.spread_paper.venues import (
    parse_hl_l2_book,
    parse_hl_meta_and_asset_ctxs,
    parse_okx_funding,
    parse_okx_instruments,
    parse_okx_tickers,
)
from monte.spread_paper.__main__ import load_config, run_replay

SIGNAL_BID_B = 101.0
SIGNAL_ASK_B = 101.01
SIGNAL_BID_A = 99.99
SIGNAL_ASK_A = 100.0
CLOSE_BID_A = 101.0
CLOSE_ASK_A = 101.01
CLOSE_BID_B = 100.99
CLOSE_ASK_B = 101.0


def snapshot(
    ts: int,
    *,
    coin: str = "TEST",
    bid_a: float = SIGNAL_BID_A,
    ask_a: float = SIGNAL_ASK_A,
    bid_b: float = SIGNAL_BID_B,
    ask_b: float = SIGNAL_ASK_B,
    size_a: float = 100_000.0,
    size_b: float = 100_000.0,
    fund_a: float = 0.0,
    fund_b: float = 0.0,
) -> Snapshot:
    return Snapshot(
        ts=ts,
        coin=coin,
        venue_a="OKX",
        bid_a=bid_a,
        ask_a=ask_a,
        bid_sz_usd_a=size_a,
        ask_sz_usd_a=size_a,
        fund_bph_a=fund_a,
        venue_b="HYPERLIQUID",
        bid_b=bid_b,
        ask_b=ask_b,
        bid_sz_usd_b=size_b,
        ask_sz_usd_b=size_b,
        fund_bph_b=fund_b,
    )


def close_snapshot(ts: int, *, coin: str = "TEST", fund_a: float = 0.0, fund_b: float = 0.0) -> Snapshot:
    return snapshot(
        ts,
        coin=coin,
        bid_a=CLOSE_BID_A,
        ask_a=CLOSE_ASK_A,
        bid_b=CLOSE_BID_B,
        ask_b=CLOSE_ASK_B,
        fund_a=fund_a,
        fund_b=fund_b,
    )


def engine(
    *,
    scenarios: tuple[str, ...] = SCENARIOS,
    enter_bps: tuple[float, ...] = (20.0,),
    **kwargs: Any,
) -> SpreadPaperEngine:
    return SpreadPaperEngine(
        coins=["TEST"],
        scenarios=scenarios,
        enter_bps=enter_bps,
        **kwargs,
    )


class SpreadPaperEngineTests(unittest.TestCase):
    def test_converged_all_scenarios_match_hand_calculation(self) -> None:
        subject = engine()
        self.assertEqual(subject.feed(snapshot(0)), [])
        self.assertEqual(subject.feed(snapshot(1)), [])
        trades = subject.feed(close_snapshot(2))

        self.assertEqual(len(trades), 3)
        self.assertEqual({trade.scenario for trade in trades}, set(SCENARIOS))
        for trade in trades:
            self.assertEqual(trade.exit_reason, CONVERGED)
            self.assertAlmostEqual(trade.signal_bps, 100.0)
            self.assertAlmostEqual(trade.open_bps, 100.0)
            self.assertAlmostEqual(trade.close_bps, 0.0)
            self.assertAlmostEqual(trade.fee_bps, 19.0)
            self.assertAlmostEqual(trade.funding_bps, 0.0)
            self.assertAlmostEqual(trade.net_bps, 81.0)
            self.assertAlmostEqual(trade.net_usd, 8.1)
            self.assertTrue(trade.depth_ok)

        by_scenario = {trade.scenario: trade for trade in trades}
        self.assertEqual(by_scenario[BOTH_NOW].t_open, 0)
        self.assertEqual(by_scenario[BOTH_NEXT].t_open, 1)
        self.assertEqual(by_scenario[ONE_LEG].t_open, 1)
        self.assertEqual(by_scenario[BOTH_NOW].t_close, 2)

    def test_time_stop_when_spread_does_not_converge(self) -> None:
        subject = engine(scenarios=(BOTH_NOW,))
        subject.feed(snapshot(0))
        trades = subject.feed(
            snapshot(
                14_400,
                bid_a=100.0,
                ask_a=100.01,
                bid_b=100.49,
                ask_b=100.5,
            )
        )

        self.assertEqual(len(trades), 1)
        trade = trades[0]
        self.assertEqual(trade.exit_reason, TIME_STOP)
        self.assertAlmostEqual(trade.close_bps, 50.0)
        self.assertAlmostEqual(trade.max_adverse_bps, 0.0)
        self.assertAlmostEqual(trade.net_bps, 31.0)

    def test_spread_stop_tracks_max_adverse(self) -> None:
        subject = engine(scenarios=(BOTH_NOW,))
        subject.feed(snapshot(0))
        trades = subject.feed(
            snapshot(
                10,
                bid_a=100.0,
                ask_a=100.01,
                bid_b=102.49,
                ask_b=102.5,
            )
        )

        self.assertEqual(len(trades), 1)
        trade = trades[0]
        self.assertEqual(trade.exit_reason, SPREAD_STOP)
        self.assertAlmostEqual(trade.close_bps, 250.0)
        self.assertAlmostEqual(trade.max_adverse_bps, 150.0)
        self.assertAlmostEqual(trade.net_bps, -169.0)

    def test_both_next_opens_on_next_sample_even_when_spread_is_gone(self) -> None:
        subject = engine(scenarios=(BOTH_NEXT,))
        self.assertEqual(subject.feed(snapshot(0)), [])
        self.assertEqual(subject.feed(snapshot(1, bid_a=99.99, ask_a=100.2, bid_b=100.0, ask_b=100.21)), [])
        self.assertEqual(subject.open_positions, 1)
        trades = subject.feed(close_snapshot(2))

        self.assertEqual(len(trades), 1)
        self.assertAlmostEqual(trades[0].open_bps, (100.0 / 100.2 - 1.0) * 1e4)
        self.assertLess(trades[0].open_bps, 0.0)
        self.assertEqual(trades[0].t_signal, 0)
        self.assertEqual(trades[0].t_open, 1)

    def test_one_leg_fills_b_on_signal_and_a_on_the_next_poll(self) -> None:
        subject = engine(scenarios=(ONE_LEG,))
        self.assertEqual(subject.feed(snapshot(0)), [])
        self.assertEqual(
            subject.feed(snapshot(1, bid_a=99.99, ask_a=100.5, bid_b=101.0, ask_b=101.01)),
            [],
        )
        self.assertEqual(subject.open_positions, 1)
        trades = subject.feed(close_snapshot(2))

        self.assertEqual(len(trades), 1)
        trade = trades[0]
        self.assertEqual(trade.t_open, 1)
        self.assertAlmostEqual(trade.open_bps, (101.0 / 100.5 - 1.0) * 1e4)
        self.assertAlmostEqual(trade.net_bps, (101.0 / 100.5 - 1.0) * 1e4 - 19.0)

    def test_depth_ok_false_when_book_side_is_too_thin(self) -> None:
        subject = engine(scenarios=(BOTH_NOW,))
        subject.feed(snapshot(0, size_b=500.0))
        trades = subject.feed(close_snapshot(1))

        self.assertEqual(len(trades), 1)
        self.assertFalse(trades[0].depth_ok)

    def test_funding_is_credited_to_short_leg_over_holding_period(self) -> None:
        subject = engine(scenarios=(BOTH_NOW,))
        subject.feed(snapshot(0, fund_a=0.5, fund_b=2.0))
        trades = subject.feed(close_snapshot(7_200, fund_a=0.5, fund_b=2.0))

        self.assertEqual(len(trades), 1)
        trade = trades[0]
        self.assertAlmostEqual(trade.funding_bps, 3.0)
        self.assertAlmostEqual(trade.net_bps, 84.0)
        self.assertAlmostEqual(trade.net_usd, 8.4)

    def test_open_position_is_closed_at_end(self) -> None:
        subject = engine(scenarios=(BOTH_NOW,))
        subject.feed(snapshot(0))
        subject.feed(snapshot(5))
        subject.feed(snapshot(6))
        trades = subject.finish()

        self.assertEqual(len(trades), 1)
        self.assertEqual(trades[0].exit_reason, "open_at_end")
        self.assertEqual(trades[0].t_close, 6)
        self.assertAlmostEqual(trades[0].close_bps, (SIGNAL_ASK_B / SIGNAL_BID_A - 1.0) * 1e4)


class VenueParserTests(unittest.TestCase):
    def test_parse_okx_tickers_and_instruments(self) -> None:
        tickers = json.loads(
            """
            {
              "code": "0",
              "data": [
                {"instId": "INIT-USDT-SWAP", "bidPx": "1.5", "askPx": "1.6", "bidSz": "10", "askSz": "20"},
                {"instId": "BROKEN-USDT-SWAP", "bidPx": "1.5"}
              ]
            }
            """
        )
        self.assertEqual(parse_okx_tickers(tickers), {"INIT-USDT-SWAP": (1.5, 1.6, 10.0, 20.0)})

        instruments = json.loads(
            """
            {"data": [
              {"instId": "INIT-USDT-SWAP", "ctVal": "100"},
              {"instId": "ZERO-USDT-SWAP", "ctVal": "0"}
            ]}
            """
        )
        self.assertEqual(parse_okx_instruments(instruments), {"INIT-USDT-SWAP": 100.0})

    def test_parse_okx_funding_uses_settlement_interval(self) -> None:
        eight_hour = json.loads(
            """
            {"data": [{
              "fundingRate": "0.0001",
              "fundingTime": "1700000000000",
              "nextFundingTime": "1700028800000"
            }]}
            """
        )
        self.assertAlmostEqual(parse_okx_funding(eight_hour), 0.125)

        four_hour = json.loads(
            """
            {"data": [{
              "fundingRate": "0.0001",
              "fundingTime": "1700000000000",
              "nextFundingTime": "1700014400000"
            }]}
            """
        )
        self.assertAlmostEqual(parse_okx_funding(four_hour), 0.25)

    def test_parse_hyperliquid_book_and_funding(self) -> None:
        book = json.loads(
            """
            {
              "coin": "INIT",
              "levels": [
                [{"px": "1.50", "sz": "100", "n": 1}],
                [{"px": "1.51", "sz": "200", "n": 2}]
              ]
            }
            """
        )
        self.assertEqual(parse_hl_l2_book(book), (1.5, 1.51, 100.0, 200.0))

        contexts = json.loads(
            """
            [
              {"universe": [{"name": "INIT"}, {"name": "ZETA"}]},
              [{"funding": "0.0000125"}, {"funding": "-0.00001"}]
            ]
            """
        )
        self.assertEqual(
            parse_hl_meta_and_asset_ctxs(contexts),
            {"INIT": 0.125, "ZETA": -0.1},
        )

    def test_parse_hyperliquid_book_rejects_empty_side(self) -> None:
        with self.assertRaises(ValueError):
            parse_hl_l2_book({"levels": [[], [{"px": "1", "sz": "1"}]]})


class ReplayTests(unittest.TestCase):
    def _write_quotes(self, quotes_dir: Path) -> None:
        quotes_dir.mkdir(parents=True)
        rows = [
            snapshot(0),
            snapshot(1),
            close_snapshot(2),
        ]
        with (quotes_dir / "2026-12-11.csv").open("w", encoding="utf-8", newline="") as handle:
            writer = csv.DictWriter(handle, fieldnames=QUOTE_COLUMNS)
            writer.writeheader()
            for row in rows:
                writer.writerow(row.to_csv_row())

    def test_replay_is_deterministic_and_uses_trade_interface(self) -> None:
        expected_fields = {
            "coin",
            "scenario",
            "enter_bps",
            "direction",
            "t_signal",
            "t_open",
            "t_close",
            "signal_bps",
            "open_bps",
            "close_bps",
            "exit_reason",
            "max_adverse_bps",
            "fee_bps",
            "funding_bps",
            "net_bps",
            "notional_usd",
            "net_usd",
            "depth_ok",
        }
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            quotes_dir = root / "quotes"
            self._write_quotes(quotes_dir)
            config_path = root / "config.json"
            config_path.write_text(
                json.dumps(
                    {
                        "coins": [{"coin": "TEST", "okx_inst_id": "TEST-USDT-SWAP", "hl_coin": "TEST"}],
                        "enter_bps": [20],
                        "out": str(root / "unused"),
                    }
                ),
                encoding="utf-8",
            )
            config = load_config(config_path)

            out_one = root / "out-one"
            out_two = root / "out-two"
            run_replay(config, quotes_dir, out_one)
            run_replay(config, quotes_dir, out_two)

            first = (out_one / "trades.jsonl").read_bytes()
            second = (out_two / "trades.jsonl").read_bytes()
            self.assertEqual(first, second)
            run_replay(config, quotes_dir, out_one)
            self.assertEqual(first, (out_one / "trades.jsonl").read_bytes())
            trades = [json.loads(line) for line in first.decode("utf-8").splitlines()]
            self.assertEqual(len(trades), 3)
            for trade in trades:
                self.assertEqual(set(trade), expected_fields)
                self.assertEqual(trade["exit_reason"], CONVERGED)
            self.assertEqual(
                sorted(trade["scenario"] for trade in trades),
                sorted(SCENARIOS),
            )
            first_quotes = sorted((out_one / "quotes").glob("*.csv"))
            second_quotes = sorted((out_two / "quotes").glob("*.csv"))
            self.assertEqual([path.name for path in first_quotes], [path.name for path in second_quotes])
            self.assertEqual(
                [path.read_bytes() for path in first_quotes],
                [path.read_bytes() for path in second_quotes],
            )


if __name__ == "__main__":
    unittest.main()
