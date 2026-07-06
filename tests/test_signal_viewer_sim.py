from __future__ import annotations

import json
from pathlib import Path
import unittest

from algo_trading.capture.signal_viewer_sim import (
    DEFAULT_CACHE_ROOT,
    build_simulation_viewer_request,
    request_summary,
    resolve_simulation_run,
    simulation_trace_cache_path,
)


class SignalViewerSimTests(unittest.TestCase):
    REPO_ROOT = Path(__file__).resolve().parents[1]
    SIM_RUN = REPO_ROOT / "tests/fixtures/simulations/kuru_monusdc_20260628"

    def test_resolves_fixture_name(self) -> None:
        self.assertEqual(
            resolve_simulation_run("kuru_monusdc_20260628", repo_root=self.REPO_ROOT),
            self.SIM_RUN,
        )

    def test_build_request_infers_simulation_viewer_inputs(self) -> None:
        request = build_simulation_viewer_request(
            "kuru_monusdc_20260628",
            repo_root=self.REPO_ROOT,
            prefer_prebuilt_binary=False,
        )

        self.assertEqual(request.run_dir, self.SIM_RUN)
        self.assertEqual(request.start, 1_782_658_800_000_000_000)
        self.assertEqual(request.end, 1_782_658_920_000_000_000)
        self.assertEqual(request.signal.id, "LinearCombination:1d31ebfac90b6b4e")
        self.assertEqual(request.traded_instrument, "KURU.MONUSDC")
        self.assertEqual(
            request.viewer_instruments,
            (
                "KURU.MONUSDC",
                "BINANCE.MONUSDTP",
                "BYBIT.MONUSDT",
                "BYBIT.MONUSDTP",
                "COINBASE.MONUSD",
            ),
        )
        self.assertEqual(
            request.actions_csv,
            self.SIM_RUN / "actions.csv",
        )
        self.assertEqual(
            request.market_data_root,
            self.REPO_ROOT / "tests/fixtures/market_data",
        )
        self.assertIsNone(request.binary_path)

    def test_request_accepts_instrument_override_and_printable_summary(self) -> None:
        request = build_simulation_viewer_request(
            self.SIM_RUN,
            repo_root=self.REPO_ROOT,
            viewer_instruments=["KURU.MONUSDC", "COINBASE.MONUSD"],
            start="2026-06-28T15:00:30Z",
            end="2026-06-28T15:01:00Z",
            prefer_prebuilt_binary=False,
        )

        self.assertEqual(request.viewer_instruments, ("KURU.MONUSDC", "COINBASE.MONUSD"))
        self.assertEqual(request.start, "2026-06-28T15:00:30Z")
        self.assertEqual(request.end, "2026-06-28T15:01:00Z")
        summary = request_summary(request)
        self.assertEqual(summary["signal_id"], "LinearCombination:1d31ebfac90b6b4e")
        self.assertEqual(
            summary["viewer_instruments"],
            ["KURU.MONUSDC", "COINBASE.MONUSD"],
        )

    def test_cache_path_changes_with_viewer_inputs(self) -> None:
        request = build_simulation_viewer_request(
            self.SIM_RUN,
            repo_root=self.REPO_ROOT,
            prefer_prebuilt_binary=False,
        )
        smaller = build_simulation_viewer_request(
            self.SIM_RUN,
            repo_root=self.REPO_ROOT,
            viewer_instruments=["KURU.MONUSDC"],
            prefer_prebuilt_binary=False,
        )

        cache_path = simulation_trace_cache_path(request, cache_root=DEFAULT_CACHE_ROOT)
        smaller_path = simulation_trace_cache_path(smaller, cache_root=DEFAULT_CACHE_ROOT)

        self.assertEqual(cache_path.parent, self.REPO_ROOT / DEFAULT_CACHE_ROOT)
        self.assertNotEqual(cache_path, smaller_path)
        self.assertTrue(cache_path.name.startswith("kuru_monusdc_20260628-"))
        self.assertTrue(cache_path.name.endswith(".trace.json"))

    def test_print_config_payload_is_json_serializable(self) -> None:
        request = build_simulation_viewer_request(
            self.SIM_RUN,
            repo_root=self.REPO_ROOT,
            prefer_prebuilt_binary=False,
        )

        json.dumps(request_summary(request), sort_keys=True)


if __name__ == "__main__":
    unittest.main()
