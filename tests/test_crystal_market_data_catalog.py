import unittest

from algo_trading.market_data.catalog import MarketConfigIndex, classify_partition


class CrystalMarketDataCatalogTests(unittest.TestCase):
    def test_crystal_archive_partition(self) -> None:
        result = classify_partition(("crystal", "MONUSDC"), MarketConfigIndex())
        self.assertIsNotNone(result)
        key, stream = result
        self.assertEqual(key.instrument_id, "CRYSTAL.MONUSDC")
        self.assertEqual(key.channel, "default")
        self.assertEqual(stream, "events")

    def test_incomplete_or_extra_partition_components_are_rejected(self) -> None:
        for prefix in (("crystal",), ("crystal", "MONUSDC", "unexpected")):
            with self.subTest(prefix=prefix):
                self.assertIsNone(classify_partition(prefix, MarketConfigIndex()))


class DatabentoMarketDataCatalogTests(unittest.TestCase):
    def test_databento_events_partition(self) -> None:
        result = classify_partition(("databento", "events", "SPY"), MarketConfigIndex())
        self.assertIsNotNone(result)
        key, stream = result
        self.assertEqual(key.instrument_id, "DATABENTO.SPY")
        self.assertEqual(key.channel, "default")
        self.assertEqual(stream, "events")
