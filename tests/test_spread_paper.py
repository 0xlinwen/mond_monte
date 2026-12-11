from __future__ import annotations

import csv
import gzip
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from typing import Any, Sequence
import unittest

from monte.spread_paper import report as report_module
from monte.spread_paper.engine import (
    BOTH_NEXT,
    BOTH_NOW,
    CONVERGED,
    FILL_PRICE_TOP,
    FILL_PRICE_VWAP,
    ONE_LEG,
    QUOTE_COLUMNS,
    SELL_B_BUY_A,
    SPREAD_STOP,
    TIME_STOP,
    SCENARIOS,
    Snapshot,
    SpreadPaperEngine,
    depth_ok,
    entry_spread_bps,
    fill_vwap,
    snapshot_from_csv_row,
)
from monte.spread_paper.venues import (
    parse_hl_l2_book,
    parse_hl_meta_and_asset_ctxs,
    parse_okx_books,
    parse_okx_funding,
    parse_okx_instruments,
)
from monte.spread_paper.__main__ import QuoteWriter, load_config, load_quote_dir, run_replay

SIGNAL_BID_B = 101.0
SIGNAL_ASK_B = 101.01
SIGNAL_BID_A = 99.99
SIGNAL_ASK_A = 100.0
CLOSE_BID_A = 101.0
CLOSE_ASK_A = 101.01
CLOSE_BID_B = 100.99
CLOSE_ASK_B = 101.0

LEGACY_QUOTE_COLUMNS = QUOTE_COLUMNS[:14]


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
    bids_a: tuple[tuple[float, float], ...] = (),
    asks_a: tuple[tuple[float, float], ...] = (),
    bids_b: tuple[tuple[float, float], ...] = (),
    asks_b: tuple[tuple[float, float], ...] = (),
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
        bids_a=bids_a,
        asks_a=asks_a,
        bids_b=bids_b,
        asks_b=asks_b,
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
            self.assertEqual(trade.fill_price, FILL_PRICE_VWAP)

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

    def test_wide_top_of_book_blocks_entry(self) -> None:
        subject = engine(scenarios=(BOTH_NOW,), max_quote_width_bps=20.0)
        wide = snapshot(0, bid_a=99.0, ask_a=101.0, bid_b=104.0, ask_b=104.02)
        self.assertEqual(subject.feed(wide), [])
        self.assertEqual(subject.open_positions, 0)

        self.assertEqual(subject.feed(snapshot(1)), [])
        self.assertEqual(subject.open_positions, 1)

    def test_spread_stop_blocks_new_entry_for_stop_cooldown(self) -> None:
        subject = engine(scenarios=(BOTH_NOW,), stop_cooldown_s=600.0)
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
        self.assertEqual([trade.exit_reason for trade in trades], [SPREAD_STOP])
        self.assertEqual(subject.open_positions, 0)

        subject.feed(snapshot(11))
        self.assertEqual(subject.open_positions, 0)
        subject.feed(snapshot(610))
        self.assertEqual(subject.open_positions, 1)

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

    def test_depth_ok_uses_sum_of_all_stored_levels(self) -> None:
        enough = snapshot(
            0,
            asks_a=((100.0, 300.0), (100.1, 800.0)),
            bids_b=((101.0, 1_000.0),),
            size_a=300.0,
        )
        thin = snapshot(
            0,
            asks_a=((100.0, 300.0), (100.1, 600.0)),
            bids_b=((101.0, 1_000.0),),
            size_a=300.0,
        )
        self.assertTrue(depth_ok(SELL_B_BUY_A, enough, 1_000.0))
        self.assertFalse(depth_ok(SELL_B_BUY_A, thin, 1_000.0))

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


class FillVwapTests(unittest.TestCase):
    def test_first_level_is_enough(self) -> None:
        price, filled = fill_vwap(((100.0, 2_000.0), (101.0, 5_000.0)), 1_000.0)
        self.assertAlmostEqual(price, 100.0)
        self.assertAlmostEqual(filled, 1_000.0)

    def test_second_level_completes_the_fill(self) -> None:
        levels = ((100.0, 300.0), (100.5, 1_000.0))
        price, filled = fill_vwap(levels, 1_000.0)
        expected = (300.0 * 100.0 + 700.0 * 100.5) / 1_000.0
        self.assertAlmostEqual(price, expected)
        self.assertAlmostEqual(filled, 1_000.0)

    def test_thin_book_returns_the_partial_fill(self) -> None:
        price, filled = fill_vwap(((100.0, 300.0),), 1_000.0)
        self.assertAlmostEqual(price, 100.0)
        self.assertAlmostEqual(filled, 300.0)

    def test_vwap_entry_is_more_conservative_than_top(self) -> None:
        quote = snapshot(
            0,
            asks_a=((100.0, 300.0), (100.1, 10_000.0)),
            bids_b=((101.0, 10_000.0),),
        )
        top_open = entry_spread_bps(SELL_B_BUY_A, quote, fill_price=FILL_PRICE_TOP)
        vwap_open = entry_spread_bps(SELL_B_BUY_A, quote, fill_price=FILL_PRICE_VWAP)
        buy_vwap = (300.0 * 100.0 + 700.0 * 100.1) / 1_000.0
        expected = (101.0 / buy_vwap - 1.0) * 1e4

        self.assertAlmostEqual(top_open, 100.0)
        self.assertAlmostEqual(vwap_open, expected)
        self.assertLess(vwap_open, top_open)

        subject = engine(scenarios=(BOTH_NOW,))
        subject.feed(quote)
        trades = subject.feed(close_snapshot(1))
        self.assertEqual(len(trades), 1)
        self.assertAlmostEqual(trades[0].open_bps, expected)

    def test_old_snapshot_without_levels_falls_back_to_top(self) -> None:
        quote = snapshot(0)
        for fill_price in (FILL_PRICE_VWAP, FILL_PRICE_TOP):
            self.assertAlmostEqual(
                entry_spread_bps(SELL_B_BUY_A, quote, fill_price=fill_price),
                (SIGNAL_BID_B / SIGNAL_ASK_A - 1.0) * 1e4,
            )


class VenueParserTests(unittest.TestCase):
    def assert_levels(self, actual: Sequence[tuple[float, float]], expected: Sequence[tuple[float, float]]) -> None:
        self.assertEqual(len(actual), len(expected))
        for (actual_px, actual_usd), (expected_px, expected_usd) in zip(actual, expected):
            self.assertAlmostEqual(actual_px, expected_px)
            self.assertAlmostEqual(actual_usd, expected_usd)

    def test_parse_okx_books_and_instruments(self) -> None:
        books = json.loads(
            """
            {
              "code": "0",
              "data": [{
                "asks": [
                  ["100.1", "10", "0", "2"],
                  ["100.2", "5", "0", "1"],
                  ["100.3", "1", "0", "1"]
                ],
                "bids": [
                  ["100.0", "8", "0", "3"],
                  ["99.9", "4", "0", "1"]
                ]
              }]
            }
            """
        )
        bids, asks = parse_okx_books(books, ct_val=2.0, depth_levels=2)
        self.assert_levels(bids, ((100.0, 1_600.0), (99.9, 799.2)))
        self.assert_levels(asks, ((100.1, 2_002.0), (100.2, 1_002.0)))
        self.assertEqual(len(asks), 2)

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
                [
                  {"px": "1.50", "sz": "100", "n": 1},
                  {"px": "1.49", "sz": "200", "n": 2}
                ],
                [
                  {"px": "1.51", "sz": "200", "n": 2},
                  {"px": "1.52", "sz": "300", "n": 3}
                ]
              ]
            }
            """
        )
        bids, asks = parse_hl_l2_book(book, depth_levels=2)
        self.assert_levels(bids, ((1.5, 150.0), (1.49, 298.0)))
        self.assert_levels(asks, ((1.51, 302.0), (1.52, 456.0)))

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

    def _write_legacy_quotes(self, quotes_dir: Path) -> None:
        quotes_dir.mkdir(parents=True)
        rows = [
            snapshot(0),
            snapshot(1),
            close_snapshot(2),
        ]
        with (quotes_dir / "2026-12-11.csv").open("w", encoding="utf-8", newline="") as handle:
            writer = csv.DictWriter(handle, fieldnames=LEGACY_QUOTE_COLUMNS)
            writer.writeheader()
            for row in rows:
                data = row.to_csv_row()
                writer.writerow({column: data[column] for column in LEGACY_QUOTE_COLUMNS})

    def _config(self, root: Path, **overrides: Any) -> Any:
        config_path = root / "config.json"
        payload = {
            "coins": [{"coin": "TEST", "okx_inst_id": "TEST-USDT-SWAP", "hl_coin": "TEST"}],
            "enter_bps": [20],
            "out": str(root / "unused"),
        }
        payload.update(overrides)
        config_path.write_text(json.dumps(payload), encoding="utf-8")
        return load_config(config_path)

    def _load_trades(self, path: Path) -> list[dict[str, Any]]:
        return [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines()]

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
            "fill_price",
        }
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            quotes_dir = root / "quotes"
            self._write_quotes(quotes_dir)
            config = self._config(root)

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
                self.assertEqual(trade["fill_price"], FILL_PRICE_VWAP)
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

    def test_legacy_csv_without_level_columns_matches_top(self) -> None:
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            quotes_dir = root / "quotes"
            self._write_legacy_quotes(quotes_dir)

            vwap_out = root / "vwap"
            top_out = root / "top"
            run_replay(self._config(root), quotes_dir, vwap_out)
            run_replay(self._config(root, fill_price=FILL_PRICE_TOP), quotes_dir, top_out)

            vwap_trades = self._load_trades(vwap_out / "trades.jsonl")
            top_trades = self._load_trades(top_out / "trades.jsonl")
            self.assertEqual(len(vwap_trades), 3)
            for trade in vwap_trades:
                self.assertEqual(trade["fill_price"], FILL_PRICE_VWAP)
            for trade in vwap_trades:
                trade.pop("fill_price")
            for trade in top_trades:
                trade.pop("fill_price")
            self.assertEqual(vwap_trades, top_trades)

    def test_gzip_quotes_are_read_back_with_levels(self) -> None:
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            quotes_dir = root / "quotes"
            quotes_dir.mkdir(parents=True)
            rows = [
                snapshot(
                    0,
                    asks_a=((100.0, 300.0), (100.1, 900.0)),
                    bids_b=((101.0, 1_200.0),),
                ),
                close_snapshot(2),
            ]
            with gzip.open(
                quotes_dir / "1970-01-01.csv.gz", mode="wt", encoding="utf-8", newline=""
            ) as handle:
                writer = csv.DictWriter(handle, fieldnames=QUOTE_COLUMNS)
                writer.writeheader()
                for row in rows:
                    writer.writerow(row.to_csv_row())

            loaded = load_quote_dir(quotes_dir)
            self.assertEqual([item.ts for item in loaded], [0, 2])
            self.assertEqual(loaded[0].asks_a, ((100.0, 300.0), (100.1, 900.0)))
            self.assertEqual(loaded[0].bids_b, ((101.0, 1_200.0),))
            self.assertEqual(loaded[1].asks_a, ())

    def test_quote_writer_compresses_previous_day(self) -> None:
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            writer = QuoteWriter(root, append=False)
            writer.write(snapshot(0))
            writer.write(snapshot(86_400))
            writer.close()

            quotes_dir = root / "quotes"
            self.assertFalse((quotes_dir / "1970-01-01.csv").exists())
            self.assertTrue((quotes_dir / "1970-01-01.csv.gz").exists())
            self.assertTrue((quotes_dir / "1970-01-02.csv").exists())
            self.assertEqual([item.ts for item in load_quote_dir(quotes_dir)], [0, 86_400])

    def test_report_reads_trades_with_fill_price(self) -> None:
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            subject = engine(scenarios=(BOTH_NOW,))
            subject.feed(snapshot(0))
            trades = subject.feed(close_snapshot(1))
            path = root / "trades.jsonl"
            path.write_text(
                "\n".join(json.dumps(trade.to_dict()) for trade in trades) + "\n",
                encoding="utf-8",
            )

            loaded, skipped = report_module.load_trades(path)
            report = report_module.build_report(loaded)
            self.assertEqual(skipped, 0)
            self.assertEqual(
                sum(row.summary.trades for row in report.by_day),
                len(trades),
            )
            self.assertIn("笔数", report_module.render_text(report))


class QuoteRoundTripTests(unittest.TestCase):
    def test_csv_row_round_trips_levels(self) -> None:
        original = snapshot(
            0,
            bids_a=((99.99, 2_500.0),),
            asks_a=((100.0, 300.0), (100.1, 900.0)),
            bids_b=((101.0, 1_200.0),),
            asks_b=((101.01, 500.0), (101.02, 600.0)),
        )
        row = {key: str(value) for key, value in original.to_csv_row().items()}
        parsed = snapshot_from_csv_row(row)
        self.assertEqual(parsed.bids_a, original.bids_a)
        self.assertEqual(parsed.asks_a, original.asks_a)
        self.assertEqual(parsed.bids_b, original.bids_b)
        self.assertEqual(parsed.asks_b, original.asks_b)


if __name__ == "__main__":
    unittest.main()
