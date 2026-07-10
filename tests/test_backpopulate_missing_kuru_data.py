from __future__ import annotations

import contextlib
import io
import importlib.util
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
import unittest


SCRIPT_PATH = (
    Path(__file__).resolve().parents[1]
    / "scripts/market_data/backpopulate_missing_kuru_data.py"
)
SPEC = importlib.util.spec_from_file_location("backpopulate_missing_kuru_data", SCRIPT_PATH)
assert SPEC is not None
backpopulate = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = backpopulate
assert SPEC.loader is not None
SPEC.loader.exec_module(backpopulate)


class FakeHistory(backpopulate.ChainHistoryClient):
    def __init__(self, has_logs: bool) -> None:
        super().__init__()
        self.has_logs = has_logs

    def block_number(self) -> int:
        return 20_000

    def fetch_block_timestamp_ns(self, block_number: int) -> int:
        return block_number * backpopulate.SECOND_NS

    def has_kuru_logs(self, address: str, from_block: int, to_block: int) -> bool:
        return self.has_logs


class BackpopulateMissingKuruDataTests(unittest.TestCase):
    def test_incremental_partition_missing_only_when_history_has_logs(self) -> None:
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            market = backpopulate.Market(
                "MON/USDC",
                "0x065c9d28e428a0db40191a54d33d5b7c71a9c394",
            )
            snapshot = backpopulate.partition_path(
                root, "snapshot", market.address, 0
            )
            snapshot.parent.mkdir(parents=True)
            snapshot.write_bytes(b"snapshot")

            with contextlib.redirect_stdout(io.StringIO()):
                quiet = backpopulate.find_missing_partitions(
                    root,
                    [market],
                    0,
                    backpopulate.WINDOW_NS,
                    FakeHistory(has_logs=False),
                    20_000,
                )
                active = backpopulate.find_missing_partitions(
                    root,
                    [market],
                    0,
                    backpopulate.WINDOW_NS,
                    FakeHistory(has_logs=True),
                    20_000,
                )

            self.assertEqual(quiet, [])
            self.assertEqual(len(active), 1)
            self.assertEqual(active[0].dataset, "incremental")


if __name__ == "__main__":
    unittest.main()
