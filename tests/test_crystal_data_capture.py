"""Real MON/USDC capture from the five minutes ending 2026-09-20 05:44:28 UTC."""

import csv
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from algo_trading.capture import (
    BookSampler, Capturer, ClockSampler, DataCaptureSpec, TradeSampler,
)
from algo_trading.signals import BookField, TradeAttrImpulse


FIXTURES = Path(__file__).parent / "fixtures"
STEM = "crystal_monusdc_2026-09-20_053928_054428"
INSTRUMENT = "CRYSTAL.MONUSDC"  # WMON/USDC uses the configured canonical symbol.


def capture_spec(output_path):
    fields = [
        BookField(INSTRUMENT, "bid", "price", 0),
        BookField(INSTRUMENT, "bid", "quantity", 0),
        BookField(INSTRUMENT, "ask", "quantity", 0),
        BookField(INSTRUMENT, "ask", "price", 0),
        TradeAttrImpulse(INSTRUMENT, "signed_quantity"),
        TradeAttrImpulse(INSTRUMENT, "price"),
    ]
    return DataCaptureSpec(
        signals=fields,
        capture_signals=fields,
        samplers=[
            ClockSampler(interval_ms=1000),
            BookSampler(instrument=INSTRUMENT, bbo_price_only=True),
            BookSampler(instrument=INSTRUMENT, bbo_quantity_only=True),
            TradeSampler(instrument=INSTRUMENT),
        ],
        start_ts="2026-09-20T05:39:28 GMT",
        end_ts="2026-09-20T05:44:28 GMT",
        output_path=str(output_path),
        output_format="csv",
    )


class CrystalDataCaptureTests(unittest.TestCase):
    def test_monusdc_bbo_and_trades_capture(self):
        with TemporaryDirectory() as tmpdir:
            output = Path(tmpdir) / "capture.csv"
            Capturer.capture_data(
                capture_spec(output),
                binary_path=os.environ.get("CRYSTAL_TEST_SIGNAL_DUMP_BINARY"),
                env={
                    "MARKET_DATA_ROOT": FIXTURES / "market_data",
                    "CRYSTAL_MARKET_DATA_CONFIG": (
                        Path(__file__).parents[1]
                        / "crates/market_data/config/crystal-market-data.json.example"
                    ),
                },
            )
            self.assertEqual(output.read_text(), (FIXTURES / f"{STEM}.csv").read_text())

    def test_expected_book_changes(self):
        with (FIXTURES / f"{STEM}.csv").open() as handle:
            rows = list(csv.DictReader(handle))
        self.assertEqual(len(rows), 302)
        states = []
        for row in rows:
            state = tuple(row[name] for name in (
                "best_bid_price_0", "best_bid_quantity_0",
                "best_ask_quantity_0", "best_ask_price_0",
            ))
            if not states or state != states[-1][1]:
                states.append((row["timestamp"], state))
            self.assertEqual(row["trade_signed_quantity"], "0.000000")
            self.assertEqual(row["trade_price"], "0.000000")
        self.assertEqual(states, [
            ("1789882769000000000", ("", "", "", "")),
            ("1789882831000000000", ("0.020000", "250.000000", "", "")),
            ("1789882984000000000", ("0.020000", "250.000000", "166.666667", "0.030000")),
            ("1789883028000000000", ("0.020000", "500.000000", "166.666667", "0.030000")),
        ])

    def test_capture_window_and_order_evidence(self):
        manifest = json.loads((FIXTURES / f"{STEM}.json").read_text())
        self.assertEqual(manifest["start_utc"], "2026-09-20T05:39:28Z")
        self.assertEqual(manifest["end_utc"], "2026-09-20T05:44:28Z")
        self.assertEqual(manifest["blocks"], manifest["end_block"] - manifest["start_block"] + 1)
        self.assertTrue((Path(__file__).parents[1] / manifest["archive"]).is_file())
        orders = []
        for log in manifest["logs"]:
            self.assertEqual(log["topics"][0],
                "0x7ebb55d14fb18179d0ee498ab0f21c070fad7368e44487d51cdac53d6f74812c")
            self.assertFalse(log["removed"])
            data = bytes.fromhex(log["data"][2:])
            self.assertEqual(int.from_bytes(data[:32], "big"), 32)
            self.assertEqual(int.from_bytes(data[32:64], "big"), 32)
            packed = int.from_bytes(data[64:], "big")
            orders.append((packed >> 252, (packed >> 168) & ((1 << 80) - 1), packed & ((1 << 112) - 1)))
        self.assertEqual(orders, [
            (2, 20_000_000, 5_000_000),
            (3, 30_000_000, 166_666_666_666_666_666_667),
            (2, 20_000_000, 5_000_000),
        ])


if __name__ == "__main__":
    unittest.main()
