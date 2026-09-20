"""Capture the two fills whose residual orders caused crossed Perpl snapshots."""
import csv
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from algo_trading.capture import Capturer, ClockSampler, DataCaptureSpec, TradeSampler
from algo_trading.signals import BookField, TradeAttrImpulse

ROOT = Path(__file__).parent / 'fixtures' / 'perpl_position_closed'
CASES = {
    'bid_close': ('2026-07-15T00:00:00 GMT', '2026-07-15T00:00:20 GMT'),
    'ask_close': ('2026-08-04T19:03:30 GMT', '2026-08-04T19:03:50 GMT'),
}


def capture_case(name, output):
    instrument = 'PERPL.MONAUSDP'
    signals = [BookField(instrument, side, field, 0)
               for side, field in [('bid', 'price'), ('bid', 'quantity'),
                                   ('ask', 'quantity'), ('ask', 'price')]]
    signals += [TradeAttrImpulse(instrument, 'signed_quantity'),
                TradeAttrImpulse(instrument, 'price')]
    start, end = CASES[name]
    spec = DataCaptureSpec(signals=signals, capture_signals=signals,
                           samplers=[ClockSampler(50), TradeSampler(instrument, intra_packet=True)],
                           start_ts=start, end_ts=end, output_path=str(output), output_format='csv')
    Capturer.capture_data(spec, binary_path=os.environ.get('PERPL_TEST_SIGNAL_DUMP_BINARY'),
                          env={'MARKET_DATA_ROOT': ROOT / 'market_data'})


class PerplPositionClosedCaptureTests(unittest.TestCase):
    def test_closing_fills(self):
        for name in CASES:
            with self.subTest(case=name), TemporaryDirectory() as tmp:
                output = Path(tmp) / 'capture.csv'
                capture_case(name, output)
                with output.open() as handle:
                    rows = list(csv.DictReader(handle))
                self.assertGreaterEqual(len(rows), 200)
                self.assertEqual(output.read_text(), (ROOT / f'{name}.csv').read_text())


if __name__ == '__main__':
    unittest.main()
