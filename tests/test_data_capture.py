from __future__ import annotations

import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from data_capture import (
    BookSampler,
    BookSnapshotEvent,
    ClockSampler,
    DataCaptureSpec,
    TradeSampler,
    capture_book_fields_to_csv,
)
from signals import BookField, LinearCombination, Midpoint, PriceForSize, Signal


class DataCaptureSpecTests(unittest.TestCase):
    FIXTURES = Path(__file__).parent / "fixtures"

    def test_signal_to_json_matches_dict_form_from_spec(self) -> None:
        signal = PriceForSize(instrument="COINBASE.MONUSD", target_qty=1000)

        payload = signal.to_json()

        self.assertEqual(payload["id"], signal.id)
        self.assertTrue(payload["id"].startswith("PriceForSize:"))
        self.assertEqual(payload["type"], "PriceForSize")
        self.assertEqual(payload["instrument"], "COINBASE.MONUSD")
        self.assertEqual(payload["target_qty"], 1000)

    def test_signal_id_is_deterministic_for_same_params(self) -> None:
        first = Signal(
            name="PriceForSize",
            params={"instrument": "COINBASE.MONUSD", "target_qty": 1000},
        )
        second = Signal(
            name="PriceForSize",
            params={"target_qty": 1000, "instrument": "COINBASE.MONUSD"},
        )
        different = Signal(
            name="PriceForSize",
            params={"instrument": "COINBASE.MONUSD", "target_qty": 5000},
        )

        self.assertEqual(first.id, second.id)
        self.assertNotEqual(first.id, different.id)
        self.assertTrue(first.id.startswith("PriceForSize:"))

    def test_signal_dependencies_are_referenced_by_id(self) -> None:
        coinbase = PriceForSize("COINBASE.MONUSD", 10000)
        okx = Midpoint("OKX.MONUSDT")
        fair_value = LinearCombination(weights=[0.75, 0.25], signals=[coinbase, okx])

        payload = fair_value.to_json()

        self.assertEqual(payload["signals"], [coinbase.id, okx.id])
        self.assertEqual(fair_value.dependencies(), [coinbase, okx])

    def test_generates_data_capture_json_from_objects(self) -> None:
        sizes = [1000, 5000, 10000]
        signals = [
            PriceForSize(instrument="COINBASE.MONUSD", target_qty=size)
            for size in sizes
        ]
        samplers = [
            BookSampler(instrument="COINBASE.MONUSD", bbo_only=True),
            TradeSampler(instrument="COINBASE.MONUSD", min_quantity=1000),
            ClockSampler(interval_ms=500),
        ]

        spec = DataCaptureSpec(
            signals=signals,
            samplers=samplers,
            start_ts=1_700_000_000,
            end_ts=1_700_003_600,
        )

        self.assertEqual(
            json.loads(spec.to_json()),
            {
                "samplers": [
                    {
                        "type": "BookSampler",
                        "instrument": "COINBASE.MONUSD",
                        "bbo_only": True,
                    },
                    {
                        "type": "TradeSampler",
                        "instrument": "COINBASE.MONUSD",
                        "min_quantity": 1000,
                    },
                    {"type": "ClockSampler", "interval_ms": 500},
                ],
                "signals": [
                    {
                        "id": signals[0].id,
                        "type": "PriceForSize",
                        "instrument": "COINBASE.MONUSD",
                        "target_qty": 1000,
                    },
                    {
                        "id": signals[1].id,
                        "type": "PriceForSize",
                        "instrument": "COINBASE.MONUSD",
                        "target_qty": 5000,
                    },
                    {
                        "id": signals[2].id,
                        "type": "PriceForSize",
                        "instrument": "COINBASE.MONUSD",
                        "target_qty": 10000,
                    },
                ],
                "feeds": [{"instrument": "COINBASE.MONUSD"}],
                "start_ts": 1_700_000_000,
                "end_ts": 1_700_003_600,
            },
        )

    def test_accepts_literal_dicts_like_the_strategy_doc_script(self) -> None:
        signals = [
            {
                "type": "PriceForSize",
                "instrument": "COINBASE.MONUSD",
                "target_qty": size,
            }
            for size in [1000, 5000, 10000]
        ]
        samplers = [
            {
                "type": "BookSampler",
                "instrument": "COINBASE.MONUSD",
                "bbo_only": True,
            },
            {
                "type": "TradeSampler",
                "instrument": "COINBASE.MONUSD",
                "min_quantity": 1000,
            },
        ]

        spec = DataCaptureSpec(signals=signals, samplers=samplers)
        payload = json.loads(spec.to_json())

        self.assertEqual(payload["signals"], signals)
        self.assertEqual(payload["samplers"], samplers)
        self.assertEqual(payload["feeds"], [{"instrument": "COINBASE.MONUSD"}])

    def test_generic_signal_and_nested_signal_serialize(self) -> None:
        okx = Midpoint("OKX.MONUSDT")
        coinbase = PriceForSize("COINBASE.MONUSD", 10000)
        kuru = Midpoint("KURU.MONUSDC")
        linear = LinearCombination(
            weights=[0.75, 0.25],
            signals=[coinbase, kuru],
        )
        custom = Signal(
            name="WeightedFairValue",
            params={"signals": [okx, linear]},
        )

        self.assertEqual(
            custom.instruments(),
            {"OKX.MONUSDT", "COINBASE.MONUSD", "KURU.MONUSDC"},
        )
        self.assertEqual(custom.to_json()["signals"], [okx.id, linear.id])

    def test_data_capture_expands_nested_signal_dependencies_once(self) -> None:
        coinbase = PriceForSize("COINBASE.MONUSD", 10000)
        okx = Midpoint("OKX.MONUSDT")
        fair_value = LinearCombination(weights=[0.8, 0.2], signals=[coinbase, okx])

        payload = DataCaptureSpec(
            signals=[fair_value, coinbase],
            samplers=[ClockSampler(interval_ms=1000)],
        ).to_dict()

        signal_ids = [signal["id"] for signal in payload["signals"]]
        self.assertEqual(signal_ids, [coinbase.id, okx.id, fair_value.id])
        self.assertEqual(payload["signals"][2]["signals"], [coinbase.id, okx.id])

    def test_kuru_monusdc_bbo_csv_data_capture_regression(self) -> None:
        instrument = "KURU.MONUSDC"
        fields = [
            BookField(instrument, "bid", "price", 0),
            BookField(instrument, "bid", "quantity", 0),
            BookField(instrument, "ask", "price", 0),
            BookField(instrument, "ask", "quantity", 0),
        ]
        spec = DataCaptureSpec(
            signals=fields,
            samplers=[BookSampler(instrument=instrument, bbo_only=True)],
            start_ts="2026-05-06T00:00:00 GMT",
            end_ts="2026-05-06T00:00:05 GMT",
            output_path="tests/fixtures/kuru_monusdc_bbo_2026-05-06_000000_000005.csv",
            output_format="csv",
        )
        events = [
            BookSnapshotEvent.from_json(event)
            for event in json.loads(
                (self.FIXTURES / "kuru_monusdc_bbo_2026-05-06_000000_000005.json").read_text()
            )
        ]

        self.assertEqual(spec.to_dict()["output_format"], "csv")
        with TemporaryDirectory() as tmpdir:
            output_path = Path(tmpdir) / "capture.csv"

            capture_book_fields_to_csv(
                spec=spec,
                events=events,
                output_path=output_path,
            )

            self.assertEqual(
                output_path.read_text(),
                (self.FIXTURES / "kuru_monusdc_bbo_2026-05-06_000000_000005.csv").read_text(),
            )


if __name__ == "__main__":
    unittest.main()
