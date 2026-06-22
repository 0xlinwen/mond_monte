from __future__ import annotations

from datetime import date
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from hourly_market_stats import (
    SPREAD_EXPRESSION,
    MarketStatsColumns,
    MarketStatsSamplers,
    aggregate_capture_csv,
    arg_parser,
    compute_daily_hourly_market_stats,
    market_stats_signal_dump_spec,
    market_stats_signals,
    parse_lot_size_overrides,
    remote_hourly_market_stats_command,
    render_csv,
)
from data_capture import BookSampler, ClockSampler, TradeSampler


class HourlyMarketStatsTests(unittest.TestCase):
    def test_compute_daily_hourly_market_stats_runs_signal_dump_and_aggregates_table(self) -> None:
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            fake_signal_dump = root / "fake_signal_dump.py"
            captured_spec = root / "captured_spec.json"
            fake_signal_dump.write_text(
                "\n".join(
                    [
                        "#!/usr/bin/env python3",
                        "import json",
                        "import pathlib",
                        "import sys",
                        "spec = json.loads(sys.stdin.read())",
                        f"pathlib.Path({str(captured_spec)!r}).write_text(json.dumps(spec), encoding='utf-8')",
                        "out = pathlib.Path(spec['output_path'])",
                        "samplers = {s['type']: s['id'] for s in spec['samplers']}",
                        "capture = spec['capture_signals']",
                        "bbo, lot, packets, updates = capture[2], capture[3], capture[4], capture[5]",
                        "header = f\"timestamp,{samplers['BookSampler']},{samplers['TradeSampler']},{samplers['ClockSampler']},trade_quantity,trade_price,{bbo},{lot},{packets},{updates}\"",
                        "out.write_text('\\n'.join([",
                        "  header,",
                        "  '1782000001000000000,1,0,1,0,0,0.001,0.002,1,1',",
                        "  '1782000061000000000,1,1,1,2,3,0.003,0.004,2,3',",
                        "  '1782001800000000000,1,1,0,1.5,4,,,5,8',",
                        "  '1782003601000000000,1,0,1,0,0,0.020,0.030,7,10',",
                        "]) + '\\n', encoding='utf-8')",
                    ]
                ),
                encoding="utf-8",
            )
            fake_signal_dump.chmod(0o755)

            result = compute_daily_hourly_market_stats(
                day=date(2026, 6, 21),
                instruments=["KURU.MONUSDC"],
                market_data_root=root / "market_data",
                catalog_root=root / "catalog",
                signal_dump_binary_path=fake_signal_dump,
            )

            spec = json.loads(captured_spec.read_text(encoding="utf-8"))
            self.assertEqual(spec["start_ts"], 1782000000000000000)
            self.assertEqual(spec["end_ts"], 1782086400000000000)
            self.assertEqual(
                [sampler["type"] for sampler in spec["samplers"]],
                ["BookSampler", "TradeSampler", "ClockSampler"],
            )
            self.assertIn("MarketDataCounter", [signal["type"] for signal in spec["signals"]])
            counters = [
                signal for signal in spec["signals"] if signal["type"] == "MarketDataCounter"
            ]
            self.assertEqual([signal["mode"] for signal in counters], ["packets", "updates"])
            price_for_size = [
                signal for signal in spec["signals"] if signal["type"] == "PriceForSize"
            ]
            self.assertEqual([signal["metric"] for signal in price_for_size], ["bid", "ask"])
            self.assertEqual(price_for_size[0]["target_qty"], 10000)
            expressions = [
                signal for signal in spec["signals"] if signal["type"] == "Expression"
            ]
            self.assertEqual([signal["expression"] for signal in expressions], [SPREAD_EXPRESSION, SPREAD_EXPRESSION])

            self.assertEqual(len(result.rows), 24)
            first = result.rows[0]
            self.assertEqual(first.instrument, "KURU.MONUSDC")
            self.assertEqual(first.date, date(2026, 6, 21))
            self.assertEqual(first.hour, 0)
            self.assertEqual(first.trade_count, 2)
            self.assertEqual(first.base_volume, 3.5)
            self.assertEqual(first.notional, 12.0)
            self.assertAlmostEqual(first.avg_spread_bbo or 0.0, 0.002)
            self.assertEqual(first.x, 10000)
            self.assertAlmostEqual(first.avg_spread_bps_x or 0.0, 30.0)
            self.assertEqual(first.min_trade_price, 3.0)
            self.assertEqual(first.max_trade_price, 4.0)
            self.assertEqual(first.packet_count, 5)
            self.assertEqual(first.update_count, 8)

            second = result.rows[1]
            self.assertEqual(second.trade_count, 0)
            self.assertAlmostEqual(second.avg_spread_bbo or 0.0, 0.02)
            self.assertAlmostEqual(second.avg_spread_bps_x or 0.0, 300.0)
            self.assertEqual(second.packet_count, 2)
            self.assertEqual(second.update_count, 2)

    def test_market_stats_signal_dump_spec_includes_capture_signals(self) -> None:
        signals = market_stats_signals(instrument="KURU.MONUSDC", lot_size=5000)
        spec = market_stats_signal_dump_spec(
            start_ns=1,
            end_ns=2,
            output_path="/tmp/stats.csv",
            signals=signals,
            samplers=MarketStatsSamplers(
                book=BookSampler("KURU.MONUSDC"),
                trade=TradeSampler("KURU.MONUSDC"),
                clock=ClockSampler(60_000),
            ),
        ).to_dict()

        self.assertEqual(spec["capture_signals"][2], signals.bbo_spread.id)
        self.assertEqual(spec["capture_signals"][3], signals.lot_spread.id)
        self.assertEqual(spec["capture_signals"][4], signals.packet_counter.id)
        self.assertEqual(spec["capture_signals"][5], signals.update_counter.id)
        self.assertEqual(spec["feeds"], [{"instrument": "KURU.MONUSDC"}])

    def test_aggregate_capture_csv_handles_empty_hours_and_invalid_samples(self) -> None:
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "capture.csv"
            columns = MarketStatsColumns(
                trade_sampler="TradeSampler:any",
                clock_sampler="ClockSampler:any",
                bbo_spread="Expression:bbo",
                lot_spread="Expression:lot",
                packet_counter="MarketDataCounter:packets",
                update_counter="MarketDataCounter:updates",
            )
            path.write_text(
                "\n".join(
                    [
                        "timestamp,TradeSampler:any,ClockSampler:any,trade_quantity,trade_price,Expression:bbo,Expression:lot,MarketDataCounter:packets,MarketDataCounter:updates",
                        "1782000001000000000,0,1,0,0,,0.004,1,2",
                        "1782003601000000000,0,1,0,0,0.010,,3,4",
                    ]
                )
                + "\n",
                encoding="utf-8",
            )

            rows = aggregate_capture_csv(
                path,
                instrument="KURU.MONUSDC",
                day=date(2026, 6, 21),
                start_ns=1782000000000000000,
                lot_size=10000,
                columns=columns,
            )

            self.assertEqual(rows[0].trade_count, 0)
            self.assertIsNone(rows[0].avg_spread_bbo)
            self.assertEqual(rows[0].avg_spread_bps_x, 40.0)
            self.assertEqual(rows[0].packet_count, 1)
            self.assertEqual(rows[0].update_count, 2)
            self.assertEqual(rows[1].avg_spread_bbo, 0.01)
            self.assertIsNone(rows[1].avg_spread_bps_x)
            self.assertEqual(rows[1].packet_count, 2)
            self.assertEqual(rows[1].update_count, 2)

    def test_rendering_uses_requested_columns_and_rounding(self) -> None:
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            fake_signal_dump = root / "fake_signal_dump.py"
            fake_signal_dump.write_text(
                "\n".join(
                    [
                        "#!/usr/bin/env python3",
                        "import json",
                        "import pathlib",
                        "import sys",
                        "spec = json.loads(sys.stdin.read())",
                        "out = pathlib.Path(spec['output_path'])",
                        "samplers = {s['type']: s['id'] for s in spec['samplers']}",
                        "capture = spec['capture_signals']",
                        "header = f\"timestamp,{samplers['BookSampler']},{samplers['TradeSampler']},{samplers['ClockSampler']},trade_quantity,trade_price,{capture[2]},{capture[3]},{capture[4]},{capture[5]}\"",
                        "out.write_text('\\n'.join([",
                        "  header,",
                        "  '1782000001000000000,1,1,1,2.4,3.51,0.001234567,0.002345678,1,2',",
                        "]) + '\\n', encoding='utf-8')",
                    ]
                ),
                encoding="utf-8",
            )
            fake_signal_dump.chmod(0o755)

            result = compute_daily_hourly_market_stats(
                day=date(2026, 6, 21),
                instruments=["COINBASE.MONUSD"],
                market_data_root=root / "market_data",
                signal_dump_binary_path=fake_signal_dump,
            )

            text = render_csv(
                result,
                volume_decimals=0,
                spread_decimals=4,
                bps_decimals=2,
                price_decimals=3,
            )
            self.assertTrue(
                text.startswith(
                    "instrument,date,hour,trade_count,base_volume,notional,avg_spread_bbo,X,avg_spread_bps_X,min_trade_price,max_trade_price,packet_count,update_count\n"
                )
            )
            self.assertIn(
                "COINBASE.MONUSD,2026-06-21,0,1,2,8,0.0012,10000,23.46,3.510,3.510,1,2",
                text,
            )

    def test_lot_size_overrides_are_normalized(self) -> None:
        self.assertEqual(
            parse_lot_size_overrides(["kuru.monusdc=10000", "coinbase.monusd=2500.5"]),
            {"KURU.MONUSDC": 10000, "COINBASE.MONUSD": 2500.5},
        )

    def test_remote_command_runs_hourly_market_stats_on_ssh_host(self) -> None:
        args = arg_parser().parse_args(
            [
                "--remote-host",
                "hetzner",
                "--date",
                "2026-06-21",
                "--instrument",
                "KURU.MONUSDC",
                "--instrument-lot-size",
                "KURU.MONUSDC=10000",
                "--format",
                "csv",
            ]
        )

        command = remote_hourly_market_stats_command(args, date(2026, 6, 21))

        self.assertEqual(command[:2], ["ssh", "hetzner"])
        remote = command[-1]
        self.assertIn("cd /srv/algo-mm", remote)
        self.assertIn("PYTHONPATH=src python3 scripts/hourly_market_stats.py", remote)
        self.assertIn("--market-data-root /data/market_data", remote)
        self.assertIn("--catalog-root /data/algo-mm-catalog", remote)
        self.assertIn("--signal-dump-binary target/release/signal_dump", remote)
        self.assertIn("--instrument KURU.MONUSDC", remote)
        self.assertIn("--instrument-lot-size KURU.MONUSDC=10000", remote)
        self.assertIn("--format csv", remote)


if __name__ == "__main__":
    unittest.main()
