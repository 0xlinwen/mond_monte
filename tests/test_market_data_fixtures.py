from __future__ import annotations

from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from algo_trading.market_data.fixtures import (
    DEFAULT_END_PADDING_SECONDS,
    DEFAULT_REPLAY_LOOKBACK_SECONDS,
    DEFAULT_SEGMENT_SECONDS,
    DEFAULT_START_PADDING_SECONDS,
    FixtureRequest,
    build_fixture_plan,
)

NS_PER_SECOND = 1_000_000_000


class MarketDataFixtureTests(unittest.TestCase):
    def test_fixture_plan_expands_requested_window_for_replay_seed(self) -> None:
        start_ns = 1_782_694_800_000_000_000
        end_ns = 1_782_695_697_083_282_205
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            request = FixtureRequest(
                exchange="kuru",
                start_ns=start_ns,
                end_ns=end_ns,
                market_data_root=root / "fixtures" / "market_data",
                staging_root=root / "staging",
                repo_root=Path("/repo"),
                binary_dir=Path("/repo/target/release"),
                replay_start_block=100,
                end_block=200,
                avro_codec="null",
                skip_catalog=True,
            )

            plan = build_fixture_plan(request)

            expected_start = start_ns - (
                DEFAULT_REPLAY_LOOKBACK_SECONDS + DEFAULT_START_PADDING_SECONDS
            ) * NS_PER_SECOND
            expected_end = end_ns + DEFAULT_END_PADDING_SECONDS * NS_PER_SECOND
            self.assertEqual(plan.backfill_plan.request.write_start_ns, expected_start)
            self.assertEqual(plan.backfill_plan.request.write_end_ns, expected_end)
            self.assertEqual(
                plan.backfill_plan.writer_env["WRITE_START_NS"],
                str(expected_start),
            )
            self.assertEqual(
                plan.backfill_plan.writer_env["WRITE_END_NS"],
                str(expected_end),
            )
            self.assertEqual(
                plan.backfill_plan.writer_env["SEGMENT_SECONDS"],
                str(DEFAULT_SEGMENT_SECONDS),
            )
            self.assertEqual(plan.to_dict()["requested_start_ns"], start_ns)
            self.assertEqual(plan.to_dict()["requested_end_ns"], end_ns)

    def test_fixture_plan_requires_warmup_source(self) -> None:
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            request = FixtureRequest(
                exchange="perpl",
                start_ns=1_000_000_000,
                end_ns=2_000_000_000,
                market_data_root=root / "fixtures" / "market_data",
                staging_root=root / "staging",
                repo_root=Path("/repo"),
                end_block=200,
                skip_catalog=True,
            )

            with self.assertRaisesRegex(ValueError, "seed-checkpoint or --replay-start-block"):
                build_fixture_plan(request)

    def test_fixture_plan_allows_explicit_smaller_padding(self) -> None:
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            request = FixtureRequest(
                exchange="kuru",
                start_ns=10_000_000_000,
                end_ns=20_000_000_000,
                market_data_root=root / "fixtures" / "market_data",
                staging_root=root / "staging",
                repo_root=Path("/repo"),
                replay_start_block=100,
                end_block=200,
                replay_lookback_seconds=5,
                start_padding_seconds=1,
                end_padding_seconds=2,
                segment_seconds=60,
                skip_catalog=True,
            )

            plan = build_fixture_plan(request)

            self.assertEqual(plan.backfill_plan.request.write_start_ns, 4_000_000_000)
            self.assertEqual(plan.backfill_plan.request.write_end_ns, 22_000_000_000)
            self.assertEqual(plan.backfill_plan.writer_env["SEGMENT_SECONDS"], "60")


if __name__ == "__main__":
    unittest.main()
