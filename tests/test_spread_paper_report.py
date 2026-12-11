from __future__ import annotations

from contextlib import redirect_stdout
from datetime import datetime, timezone
import io
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from monte.spread_paper.report import (
    Report,
    build_report,
    load_trades,
    main,
    render_json,
    render_text,
)

BASE = datetime(2026, 12, 10, tzinfo=timezone.utc).timestamp()


def trade(
    coin: str,
    scenario: str,
    enter_bps: float,
    *,
    day_offset: int,
    open_hour: float,
    net_usd: float,
    net_bps: float,
    fee_bps: float,
    funding_bps: float,
    hold_minutes: float,
    max_adverse_bps: float,
    exit_reason: str,
    depth_ok: bool,
) -> dict[str, object]:
    t_open = BASE + day_offset * 86_400 + open_hour * 3_600
    return {
        "coin": coin,
        "scenario": scenario,
        "enter_bps": enter_bps,
        "direction": "long",
        "t_signal": t_open - 60,
        "t_open": t_open,
        "t_close": t_open + hold_minutes * 60,
        "signal_bps": enter_bps,
        "open_bps": enter_bps,
        "close_bps": enter_bps + net_bps,
        "exit_reason": exit_reason,
        "max_adverse_bps": max_adverse_bps,
        "fee_bps": fee_bps,
        "funding_bps": funding_bps,
        "net_bps": net_bps,
        "notional_usd": 1_000.0,
        "net_usd": net_usd,
        "depth_ok": depth_ok,
    }


# Ten valid trades over two UTC days, two coins, three scenarios.
ROWS = [
    trade("BTC", "both_now", 5, day_offset=0, open_hour=1, net_usd=10, net_bps=10, fee_bps=2, funding_bps=1,
          hold_minutes=60, max_adverse_bps=20, exit_reason="converged", depth_ok=True),
    trade("BTC", "both_now", 5, day_offset=0, open_hour=3, net_usd=-5, net_bps=-5, fee_bps=2, funding_bps=0,
          hold_minutes=30, max_adverse_bps=40, exit_reason="time_stop", depth_ok=True),
    trade("ETH", "both_now", 5, day_offset=0, open_hour=5, net_usd=20, net_bps=20, fee_bps=3, funding_bps=1,
          hold_minutes=120, max_adverse_bps=10, exit_reason="converged", depth_ok=False),
    trade("BTC", "both_next", 10, day_offset=0, open_hour=7, net_usd=15, net_bps=15, fee_bps=4, funding_bps=2,
          hold_minutes=45, max_adverse_bps=25, exit_reason="converged", depth_ok=True),
    trade("ETH", "one_leg", 10, day_offset=0, open_hour=9, net_usd=-8, net_bps=-8, fee_bps=1, funding_bps=0,
          hold_minutes=10, max_adverse_bps=60, exit_reason="spread_stop", depth_ok=True),
    trade("BTC", "both_now", 5, day_offset=1, open_hour=1, net_usd=7, net_bps=7, fee_bps=2, funding_bps=1,
          hold_minutes=90, max_adverse_bps=15, exit_reason="converged", depth_ok=True),
    trade("ETH", "both_now", 5, day_offset=1, open_hour=3, net_usd=-2, net_bps=-2, fee_bps=3, funding_bps=0,
          hold_minutes=5, max_adverse_bps=30, exit_reason="open_at_end", depth_ok=True),
    trade("BTC", "both_next", 10, day_offset=1, open_hour=5, net_usd=12, net_bps=12, fee_bps=4, funding_bps=2,
          hold_minutes=75, max_adverse_bps=22, exit_reason="converged", depth_ok=True),
    trade("ETH", "one_leg", 10, day_offset=1, open_hour=7, net_usd=3, net_bps=3, fee_bps=1, funding_bps=0,
          hold_minutes=20, max_adverse_bps=12, exit_reason="converged", depth_ok=False),
    trade("BTC", "both_next", 10, day_offset=1, open_hour=9, net_usd=-4, net_bps=-4, fee_bps=4, funding_bps=2,
          hold_minutes=40, max_adverse_bps=35, exit_reason="time_stop", depth_ok=True),
]

BAD_LINES = ["{not json", json.dumps({"coin": "BTC", "scenario": "both_now"})]


class SpreadPaperReportTests(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.path = Path(self._tmp.name) / "trades.jsonl"
        self._write(ROWS, BAD_LINES)

    def _write(self, rows: list[dict[str, object]], bad_lines: list[str] | None = None) -> None:
        lines = [json.dumps(row) for row in rows]
        lines.extend(bad_lines or [])
        self.path.write_text("\n".join(lines) + "\n", encoding="utf-8")

    def _report(self) -> tuple[Report, int]:
        trades, skipped = load_trades(self.path)
        return build_report(trades, skipped_lines=skipped), skipped

    def test_by_day_and_by_coin_totals_match_hand_calculation(self) -> None:
        report, skipped = self._report()
        self.assertEqual(skipped, 2)
        self.assertEqual(report.sample_days, 2)
        self.assertEqual(len(report.by_day), 6)

        day = {(row.day, row.scenario, row.enter_bps): row.summary for row in report.by_day}
        both_now = day[("2026-12-10", "both_now", 5)]
        self.assertEqual(both_now.trades, 3)
        self.assertAlmostEqual(both_now.win_rate, 2 / 3)
        self.assertAlmostEqual(both_now.avg_net_bps, 25 / 3)
        self.assertAlmostEqual(both_now.total_net_usd, 25)
        self.assertAlmostEqual(both_now.avg_hold_minutes, 70)
        self.assertAlmostEqual(both_now.max_adverse_bps, 40)
        self.assertEqual(both_now.exit_reasons, {"converged": 2, "time_stop": 1})
        self.assertAlmostEqual(both_now.depth_ok_ratio, 2 / 3)
        self.assertAlmostEqual(both_now.fee_usd, 0.7)
        self.assertAlmostEqual(both_now.funding_usd, 0.2)

        day2_one_leg = day[("2026-12-11", "one_leg", 10)]
        self.assertEqual(day2_one_leg.trades, 1)
        self.assertAlmostEqual(day2_one_leg.total_net_usd, 3)
        self.assertAlmostEqual(day2_one_leg.depth_ok_ratio, 0.0)

        day2_both_now = day[("2026-12-11", "both_now", 5)]
        self.assertEqual(day2_both_now.trades, 2)
        self.assertAlmostEqual(day2_both_now.win_rate, 0.5)
        self.assertAlmostEqual(day2_both_now.total_net_usd, 5)
        self.assertAlmostEqual(day2_both_now.avg_hold_minutes, 47.5)
        self.assertEqual(day2_both_now.exit_reasons, {"converged": 1, "open_at_end": 1})

        day2_both_next = day[("2026-12-11", "both_next", 10)]
        self.assertEqual(day2_both_next.trades, 2)
        self.assertAlmostEqual(day2_both_next.win_rate, 0.5)
        self.assertAlmostEqual(day2_both_next.avg_net_bps, 4)
        self.assertAlmostEqual(day2_both_next.total_net_usd, 8)
        self.assertAlmostEqual(day2_both_next.avg_hold_minutes, 57.5)
        self.assertAlmostEqual(day2_both_next.fee_usd, 0.8)
        self.assertAlmostEqual(day2_both_next.funding_usd, 0.4)

        self.assertEqual(
            [row.coin for row in report.by_coin],
            ["BTC", "ETH", "BTC", "ETH"],
        )
        coin = {(row.coin, row.scenario, row.enter_bps): row.summary for row in report.by_coin}
        btc_next = coin[("BTC", "both_next", 10)]
        self.assertEqual(btc_next.trades, 3)
        self.assertAlmostEqual(btc_next.win_rate, 2 / 3)
        self.assertAlmostEqual(btc_next.avg_net_bps, 23 / 3)
        self.assertAlmostEqual(btc_next.total_net_usd, 23)
        self.assertAlmostEqual(btc_next.avg_hold_minutes, 160 / 3)
        self.assertAlmostEqual(btc_next.fee_usd, 1.2)
        self.assertAlmostEqual(btc_next.funding_usd, 0.6)
        self.assertEqual([row.summary.total_net_usd for row in report.by_coin], [23, 18, 12, -5])

        daily = {(row.scenario, row.enter_bps): row for row in report.daily}
        self.assertEqual(set(daily), {("both_now", 5), ("both_next", 10), ("one_leg", 10)})
        self.assertAlmostEqual(daily[("both_now", 5)].trades_per_day, 2.5)
        self.assertAlmostEqual(daily[("both_now", 5)].net_usd_per_day, 15)
        self.assertAlmostEqual(daily[("both_next", 10)].trades_per_day, 1.5)
        self.assertAlmostEqual(daily[("both_next", 10)].net_usd_per_day, 11.5)
        self.assertAlmostEqual(daily[("one_leg", 10)].trades_per_day, 1)
        self.assertAlmostEqual(daily[("one_leg", 10)].net_usd_per_day, -2.5)

    def test_day_filter_only_reports_requested_day(self) -> None:
        out = io.StringIO()
        with redirect_stdout(out):
            self.assertEqual(main(["--trades", str(self.path), "--day", "2026-12-10"]), 0)
        text = out.getvalue()
        self.assertIn("2026-12-10", text)
        self.assertNotIn("2026-12-11", text)
        self.assertIn("样本 1 天", text)
        self.assertIn("跳过了 2 行", text)

    def test_depth_ok_only_filters_trades(self) -> None:
        out = io.StringIO()
        with redirect_stdout(out):
            self.assertEqual(
                main(["--trades", str(self.path), "--depth-ok-only", "--format", "json"]),
                0,
            )
        data = json.loads(out.getvalue())
        self.assertEqual(len(data["by_day"]), 5)
        self.assertTrue(all(row["depth_ok_ratio"] == 1.0 for row in data["by_day"]))
        eth_now = [
            row
            for row in data["by_coin"]
            if (row["coin"], row["scenario"], row["enter_bps"]) == ("ETH", "both_now", 5)
        ][0]
        self.assertEqual(eth_now["trades"], 1)
        self.assertEqual(eth_now["total_net_usd"], -2)

    def test_empty_input_and_day_without_trades_exit_zero(self) -> None:
        empty = Path(self._tmp.name) / "empty.jsonl"
        empty.write_text("", encoding="utf-8")
        out = io.StringIO()
        with redirect_stdout(out):
            self.assertEqual(main(["--trades", str(empty)]), 0)
        self.assertIn("没有交易", out.getvalue())

        out = io.StringIO()
        with redirect_stdout(out):
            self.assertEqual(main(["--trades", str(self.path), "--day", "2030-01-01"]), 0)
        self.assertIn("没有交易", out.getvalue())

    def test_bad_lines_are_skipped_and_counted(self) -> None:
        report, skipped = self._report()
        self.assertEqual(skipped, 2)
        self.assertEqual(sum(row.summary.trades for row in report.by_day), 10)
        text = render_text(report)
        self.assertIn("跳过了 2 行", text)
        self.assertEqual(json.loads(render_json(report))["skipped_lines"], 2)

    def test_json_and_text_report_the_same_numbers(self) -> None:
        report, _ = self._report()
        data = json.loads(render_json(report))
        text = render_text(report)
        self.assertEqual(data["sample_days"], report.sample_days)
        for row in data["by_day"] + data["by_coin"]:
            self.assertIn(f"{row['total_net_usd']:.2f}", text)
            self.assertIn(f"{row['avg_net_bps']:.2f}", text)
            self.assertIn(f"{row['win_rate'] * 100:.1f}%", text)
        for row in data["daily"]:
            self.assertIn(f"{row['trades_per_day']:.1f}", text)
            self.assertIn(f"{row['net_usd_per_day']:.2f}", text)


if __name__ == "__main__":
    unittest.main()
