import unittest
from algo_trading.market_data.catalog import MarketConfigIndex, UnresolvedMarketError, classify_partition


class MarketIdentityResolutionTests(unittest.TestCase):
    def test_every_config_mapping_requires_a_symbol(self):
        cases = [
            (('kuru', 'incremental', '0xabc'), 'kuru_by_address', '0xabc', 'MONUSDC'),
            (('perpl', 'order_events', '10'), 'perpl_by_id', '10', 'MONAUSDP'),
            (('drake', 'orderbook_snapshots', '1'), 'drake_by_id', '1', 'BTCAUSDP'),
            (('hyperliquid', 'events', '@107'), 'hyperliquid_by_coin', '@107', 'HYPEUSDC'),
            (('coinbase', 'events', 'MON-USD'), 'coinbase_by_product', 'MON-USD', 'MONUSD'),
            (('databento', 'events', 'SPY'), 'databento_by_raw_symbol', 'SPY', 'SPY'),
            (('okx', 'swap', 'events', 'MON-USDT-SWAP'), 'okx_by_category_inst_id', ('swap', 'MON-USDT-SWAP'), 'MONUSDTP'),
            (('lighter', 'perp', 'events', 'MON'), 'lighter_by_category_symbol', ('perp', 'MON'), 'MONUSDCP'),
        ]
        for prefix, attribute, identifier, symbol in cases:
            with self.subTest(exchange=prefix[0]):
                index = MarketConfigIndex()
                with self.assertRaisesRegex(UnresolvedMarketError, 'config paths:'):
                    classify_partition(prefix, index)
                getattr(index, attribute)[identifier] = symbol
                self.assertEqual(classify_partition(prefix, index)[0].instrument_id,
                                 prefix[0].upper() + '.' + symbol)

    def test_explicit_symbol_paths_do_not_need_a_mapping(self):
        for exchange in ('binance', 'bybit'):
            with self.subTest(exchange=exchange):
                key, _ = classify_partition((exchange, 'spot', 'events', 'MONUSDT'), MarketConfigIndex())
                self.assertEqual(key.instrument_id, exchange.upper() + '.MONUSDT')

    def test_unresolved_entries_stay_queued_and_recover_for_all_mapped_exchanges(self):
        import csv
        import json
        from pathlib import Path
        from tempfile import TemporaryDirectory
        from algo_trading.market_data.metadata_db import write_spool_segments_csv

        prefixes = [
            'kuru/incremental/0x065c9d28e428a0db40191a54d33d5b7c71a9c394',
            'perpl/order_events/10', 'drake/order_events/1',
            'hyperliquid/events/MON', 'coinbase/events/MON-USD',
            'okx/swap/events/MON-USDT-SWAP', 'lighter/perp/events/MON',
            'databento/events/SPY',
        ]
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            spool = root / 'spool'
            spool.mkdir()
            for index, prefix in enumerate(prefixes + ['binance/spot/events/MONUSDT']):
                path = root / prefix / '2026/09/20/100_200.avro'
                path.parent.mkdir(parents=True)
                path.write_bytes(b'closed')
                (spool / f'{index}.json').write_text(json.dumps({'local_path': str(path)}))
            options = dict(market_data_root=root, spool_root=spool, output_path=root / 'out.csv')
            with self.assertLogs('algo_trading.market_data.metadata_db', level='ERROR') as logs:
                batch = write_spool_segments_csv(**options, include_default_configs=False)
            self.assertEqual(batch.row_count, 1)
            self.assertEqual(batch.event_paths, (spool / '8.json',))
            self.assertEqual(len(logs.output), 8)
            self.assertTrue(all((spool / f'{i}.json').exists() for i in range(8)))
            batch = write_spool_segments_csv(**options, include_default_configs=True)
            self.assertEqual(batch.row_count, 9)
            with (root / 'out.csv').open() as handle:
                ids = {row['instrument_id'] for row in csv.DictReader(handle)}
            self.assertTrue({'PERPL.MONAUSDP', 'HYPERLIQUID.MONUSDCP', 'KURU.MONUSDC'} <= ids)
