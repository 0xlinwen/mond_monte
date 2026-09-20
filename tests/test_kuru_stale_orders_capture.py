"""Capture a real Kuru stale bid before and after crossing market evidence."""
from pathlib import Path
from tempfile import TemporaryDirectory
import csv
import unittest

from algo_trading.capture import BookSampler, Capturer, DataCaptureSpec, TradeSampler
from algo_trading.signals import BookField, TradeAttrImpulse

FIXTURES = Path(__file__).parent / 'fixtures'
EXPECTED = FIXTURES / 'kuru_monusdc_stale_bid_2026-08-06_132000_132900.csv'


def capture_stale_bid(output_path: Path) -> None:
    instrument = 'KURU.MONUSDC'
    fields = [
        BookField(instrument, 'bid', 'price', 0),
        BookField(instrument, 'bid', 'quantity', 0),
        BookField(instrument, 'ask', 'quantity', 0),
        BookField(instrument, 'ask', 'price', 0),
        TradeAttrImpulse(instrument, 'signed_quantity'),
        TradeAttrImpulse(instrument, 'price'),
    ]
    spec = DataCaptureSpec(
        signals=fields, capture_signals=fields,
        samplers=[BookSampler(instrument), TradeSampler(instrument)],
        init_ts='2026-08-06T13:16:00 GMT',
        start_ts='2026-08-06T13:20:00 GMT',
        end_ts='2026-08-06T13:29:00 GMT',
        output_path=str(output_path), output_format='csv',
    )
    Capturer.capture_data(spec, env={'MARKET_DATA_ROOT': FIXTURES / 'market_data'})


class KuruStaleOrdersCaptureTests(unittest.TestCase):
    def test_stale_bid_capture(self) -> None:
        with TemporaryDirectory() as tmpdir:
            output = Path(tmpdir) / 'capture.csv'
            capture_stale_bid(output)
            with output.open() as handle:
                self.assertGreaterEqual(len(list(csv.DictReader(handle))), 200)
            self.assertEqual(output.read_text(), EXPECTED.read_text())
