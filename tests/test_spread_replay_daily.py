from __future__ import annotations

from contextlib import redirect_stderr
from datetime import date, datetime, timedelta, timezone
import hashlib
import io
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest import mock

import numpy as np

from monte.signal_sampling import SignalSamplingSpec
from monte.signals import Signal
from monte.spread_replay import config
from monte.spread_replay.archive import (
    ArchiveError,
    DayLayout,
    DaySeries,
    Window,
    archive_day_dir,
    day_start_ns,
    load_day,
    load_window,
    write_day_archive,
)
from monte.spread_replay.ingest import (
    InsufficientDiskSpace,
    ingest_day,
    plan_day,
)
from monte.spread_replay.universe import Instrument, Universe

DAY = date(2026, 12, 11)
NEXT_DAY = DAY + timedelta(days=1)
GRID_NS = 50_000_000
LAYOUT = DayLayout(chunks=2, samples_per_chunk=10, grid_ms=50)
ROWS = LAYOUT.rows


def iso(ts_ns: int) -> str:
    return datetime.fromtimestamp(ts_ns / 1_000_000_000, tz=timezone.utc).strftime(
        "%Y-%m-%dT%H:%M:%SZ"
    )


def make_series(value: float = 100.0) -> DaySeries:
    rows = np.arange(ROWS, dtype=np.float32)
    return DaySeries(
        pfn_bid=(value + rows).astype(np.float32),
        pfn_ask=(value + rows + 0.5).astype(np.float32),
        top_bid=(value + rows + 0.1).astype(np.float32),
        top_ask=(value + rows + 0.6).astype(np.float32),
        valid=np.ones(ROWS, dtype=np.uint8),
    )


def sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def make_universe() -> Universe:
    return Universe(
        coins=("BTC",),
        by_coin={
            "BTC": (
                Instrument(venue="binance", instrument_id="BINANCE.BTCUSDTP", divisor=1.0),
                Instrument(venue="okx", instrument_id="OKX.BTCUSDTP", divisor=1.0),
            )
        },
    )


def csv_column(signal: Signal) -> str:
    data = signal.to_json()
    if data.get("type") == "BookField":
        return f"best_{data['side']}_{data['field']}_{data['level']}"
    return signal.id


def write_universe_files(directory: Path) -> tuple[Path, Path]:
    pairs = directory / "pairs.json"
    coverage = directory / "coverage.json"
    pairs.write_text(
        json.dumps(
            {
                "pairs": [
                    {
                        "coin": "BTC",
                        "okx_inst_id": "BTC-USDT-SWAP",
                        "hl_coin": "btc",
                        "hl_price_divisor": 1.0,
                    },
                    {
                        "coin": "ETH",
                        "okx_inst_id": "ETH-USDT-SWAP",
                        "hl_coin": "eth",
                        "hl_price_divisor": 1.0,
                    },
                ]
            }
        ),
        encoding="utf-8",
    )
    coverage.write_text(
        json.dumps(
            {
                "coins": {
                    "BTC": {"binance": {"code": "BTCUSDT", "price_divisor": 1.0}},
                    "ETH": {"binance": {"code": "ETHUSDT", "price_divisor": 1.0}},
                }
            }
        ),
        encoding="utf-8",
    )
    return pairs, coverage


class ArchiveTests(unittest.TestCase):
    def test_write_marks_complete_and_writes_marker_last(self) -> None:
        with TemporaryDirectory() as temporary:
            root = Path(temporary)
            marker = write_day_archive(root, DAY, {("binance", "BTC"): make_series()}, LAYOUT)
            payload = json.loads(marker.read_text(encoding="utf-8"))
            self.assertEqual(payload["date"], DAY.isoformat())
            self.assertEqual(payload["rows"], ROWS)
            self.assertEqual(payload["layout"], LAYOUT.to_mapping())
            table = archive_day_dir(root, DAY) / "binance/BTC.npz"
            self.assertTrue(table.is_file())
            self.assertGreaterEqual(marker.stat().st_mtime_ns, table.stat().st_mtime_ns)

    def test_second_write_is_skipped_and_keeps_mtimes(self) -> None:
        with TemporaryDirectory() as temporary:
            root = Path(temporary)
            series = {("binance", "BTC"): make_series()}
            marker = write_day_archive(root, DAY, series, LAYOUT)
            table = archive_day_dir(root, DAY) / "binance/BTC.npz"
            before = (marker.stat().st_mtime_ns, table.stat().st_mtime_ns)
            self.assertEqual(write_day_archive(root, DAY, series, LAYOUT), marker)
            after = (marker.stat().st_mtime_ns, table.stat().st_mtime_ns)
            self.assertEqual(before, after)

    def test_force_rebuild_keeps_file_sha256(self) -> None:
        with TemporaryDirectory() as temporary:
            root = Path(temporary)
            series = {("binance", "BTC"): make_series(), ("okx", "BTC"): make_series(200.0)}
            write_day_archive(root, DAY, series, LAYOUT)
            tables = sorted((archive_day_dir(root, DAY)).glob("*/*.npz"))
            before = {path: sha256(path) for path in tables}
            write_day_archive(root, DAY, series, LAYOUT, force=True)
            after = {path: sha256(path) for path in sorted((archive_day_dir(root, DAY)).glob("*/*.npz"))}
            self.assertEqual(before, after)

    def test_failed_write_leaves_no_marker_and_next_run_rebuilds(self) -> None:
        with TemporaryDirectory() as temporary:
            root = Path(temporary)
            series = {("binance", "BTC"): make_series(), ("okx", "BTC"): make_series()}
            from monte.spread_replay import archive

            original = archive._write_npz
            calls = 0

            def flaky(path: Path, item: DaySeries) -> None:
                nonlocal calls
                calls += 1
                if calls == 2:
                    raise OSError("disk full")
                original(path, item)

            with mock.patch.object(archive, "_write_npz", side_effect=flaky):
                with self.assertRaises(OSError):
                    archive.write_day_archive(root, DAY, series, LAYOUT)
            self.assertFalse((archive_day_dir(root, DAY) / "_SUCCESS.json").exists())
            self.assertEqual(list(archive_day_dir(root, DAY).glob(".build-*")), [])
            marker = write_day_archive(root, DAY, series, LAYOUT)
            self.assertTrue(marker.is_file())

    def test_load_window_stitches_only_needed_days(self) -> None:
        with TemporaryDirectory() as temporary:
            root = Path(temporary)
            write_day_archive(root, DAY, {("binance", "BTC"): make_series(100.0)}, LAYOUT)
            write_day_archive(root, NEXT_DAY, {("binance", "BTC"): make_series(200.0)}, LAYOUT)
            start = day_start_ns(DAY) + GRID_NS
            end = day_start_ns(NEXT_DAY) + 5 * GRID_NS
            from monte.spread_replay import archive

            with mock.patch.object(
                archive, "_read_npz", wraps=archive._read_npz
            ) as read, mock.patch(
                "monte.spread_replay.ingest.SignalSampling.run"
            ) as sampler:
                window = load_window(root, start, end, LAYOUT, venues={"binance"}, coins={"BTC"})
                self.assertEqual(read.call_count, 0)
                self.assertEqual(len(window), (end - start) // GRID_NS + 1)
                values = window.series[("binance", "BTC")]["pfn_bid"]
            self.assertEqual(read.call_count, 2)
            sampler.assert_not_called()
            self.assertEqual(values[0], np.float32(100.0))
            self.assertEqual(values[-1], np.float32(204.0))

    def test_lazy_window_matches_materialized_report(self) -> None:
        from monte.spread_replay import archive
        from monte.spread_replay.analytics import ReplayConfig
        from monte.spread_replay.report import build_report

        with TemporaryDirectory() as temporary:
            root = Path(temporary)
            for day, base in ((DAY, 100.0), (NEXT_DAY, 300.0)):
                write_day_archive(
                    root,
                    day,
                    {
                        ("binance", "BTC"): make_series(base),
                        ("binance", "ETH"): make_series(base + 10.0),
                        ("okx", "BTC"): make_series(base + 100.0),
                        ("okx", "ETH"): make_series(base + 110.0),
                        ("okx", "SOL"): make_series(base + 120.0),
                    },
                    LAYOUT,
                )
            start = day_start_ns(DAY) + GRID_NS
            end = day_start_ns(NEXT_DAY) + 5 * GRID_NS
            window = load_window(root, start, end, LAYOUT)
            replay_config = ReplayConfig(
                venues=("binance", "okx"),
                min_common_coins=1,
                taker_bps={"binance": 5.0, "okx": 5.0},
                latency_ms={"binance": 100.0, "okx": 100.0},
            )
            lazy = window.series
            eager = Window(
                grid_ms=window.grid_ms,
                ts_ns=window.ts_ns,
                series={key: lazy[key] for key in lazy},
            )
            self.assertEqual(len(lazy), 5)
            self.assertIn(("okx", "SOL"), lazy)
            self.assertNotIn(("hl", "BTC"), lazy)
            self.assertEqual(
                build_report(window, replay_config).as_dict(),
                build_report(eager, replay_config).as_dict(),
            )
            self.assertGreater(archive.WINDOW_CACHE_BYTES, 0)

    def test_small_cache_evicts_entries_and_still_reads_correctly(self) -> None:
        from monte.spread_replay import archive

        with TemporaryDirectory() as temporary:
            root = Path(temporary)
            write_day_archive(
                root,
                DAY,
                {
                    ("binance", "BTC"): make_series(100.0),
                    ("binance", "ETH"): make_series(200.0),
                },
                LAYOUT,
            )
            start = day_start_ns(DAY) + GRID_NS
            end = start + 5 * GRID_NS
            window = load_window(root, start, end, LAYOUT, cache_bytes=1)
            series = window.series
            self.assertEqual(series[("binance", "BTC")]["pfn_bid"][0], np.float32(100.0))
            self.assertEqual(series[("binance", "ETH")]["pfn_bid"][0], np.float32(200.0))
            with mock.patch.object(
                archive, "_read_npz", wraps=archive._read_npz
            ) as read:
                self.assertEqual(series[("binance", "BTC")]["pfn_bid"][0], np.float32(100.0))
            self.assertEqual(read.call_count, 1)

    def test_unaligned_window_pads_nan_at_edges_and_chunk_gap(self) -> None:
        with TemporaryDirectory() as temporary:
            root = Path(temporary)
            write_day_archive(root, DAY, {("binance", "BTC"): make_series()}, LAYOUT)
            start = day_start_ns(DAY)
            window = load_window(root, start, start + 13 * GRID_NS, LAYOUT)
            self.assertEqual(int(window.ts_ns[0]), start)
            values = window.series[("binance", "BTC")]["pfn_bid"]
            valid = window.series[("binance", "BTC")]["valid"]
            self.assertTrue(np.isnan(values[0]))
            self.assertEqual(valid[0], 0)
            gap = int((LAYOUT.chunk_ns) // GRID_NS)
            self.assertTrue(np.isnan(values[gap]))
            self.assertEqual(valid[gap], 0)
            self.assertTrue(np.isfinite(values[gap + 1]))
            self.assertEqual(valid[gap + 1], 1)

    def test_missing_day_or_file_names_the_problem(self) -> None:
        with TemporaryDirectory() as temporary:
            root = Path(temporary)
            with self.assertRaises(ArchiveError) as missing_day:
                load_day(root, DAY, LAYOUT)
            self.assertIn(DAY.isoformat(), str(missing_day.exception))

            write_day_archive(root, DAY, {("binance", "BTC"): make_series()}, LAYOUT)
            marker = archive_day_dir(root, DAY) / "_SUCCESS.json"
            marker.unlink()
            with self.assertRaises(ArchiveError) as missing_marker:
                load_day(root, DAY, LAYOUT)
            self.assertIn("_SUCCESS.json", str(missing_marker.exception))
            write_day_archive(root, DAY, {("binance", "BTC"): make_series()}, LAYOUT)
            table = archive_day_dir(root, DAY) / "binance/BTC.npz"
            table.unlink()
            with self.assertRaises(ArchiveError) as missing_file:
                load_day(root, DAY, LAYOUT)
            self.assertIn("binance/BTC", str(missing_file.exception))

    def test_small_layout_roundtrip_keeps_float32_and_valid(self) -> None:
        with TemporaryDirectory() as temporary:
            root = Path(temporary)
            series = make_series()
            write_day_archive(root, DAY, {("binance", "BTC"): series}, LAYOUT)
            loaded = load_day(root, DAY, LAYOUT)[("binance", "BTC")]
            self.assertEqual(loaded.pfn_bid.dtype, np.float32)
            self.assertEqual(loaded.valid.dtype, np.uint8)
            for name in ("pfn_bid", "pfn_ask", "top_bid", "top_ask"):
                np.testing.assert_array_equal(getattr(loaded, name), getattr(series, name))
            np.testing.assert_array_equal(loaded.valid, series.valid)


class UniverseAndIngestTests(unittest.TestCase):
    def test_plan_day_splits_by_coin(self) -> None:
        with TemporaryDirectory() as temporary:
            pairs, coverage = write_universe_files(Path(temporary))
            universe = Universe.from_files(pairs, coverage)
        tasks = plan_day(DAY, universe)
        self.assertEqual({task.coin for task in tasks}, {"BTC", "ETH"})
        self.assertEqual(len(tasks), 2)
        self.assertEqual(tasks[0].instruments["binance"], "BINANCE.BTCUSDTP")
        self.assertEqual(tasks[0].instruments["okx"], "OKX.BTCUSDTP")
        self.assertEqual(tasks[0].instruments["hl"], "HYPERLIQUID.BTCUSDCP")

    def test_low_disk_refuses_before_sampling(self) -> None:
        with TemporaryDirectory() as temporary:
            root = Path(temporary)
            calls = []

            def sampler(spec: SignalSamplingSpec, *, env: object) -> None:
                calls.append(spec)

            with mock.patch(
                "monte.spread_replay.ingest._free_bytes",
                return_value=config.ARCHIVE_MIN_FREE_BYTES - 1,
            ):
                with self.assertRaises(InsufficientDiskSpace):
                    ingest_day(root, DAY, make_universe(), layout=LAYOUT, sampler=sampler)
            self.assertEqual(calls, [])

    def test_cli_low_disk_prints_free_space_and_exits_nonzero(self) -> None:
        with TemporaryDirectory() as temporary:
            directory = Path(temporary)
            pairs, coverage = write_universe_files(directory)
            stderr = io.StringIO()
            with mock.patch(
                "monte.spread_replay.ingest._free_bytes",
                return_value=config.ARCHIVE_MIN_FREE_BYTES - 1,
            ), mock.patch(
                "monte.spread_replay.ingest.SignalSampling.run",
                side_effect=AssertionError("sampling must not run when disk is low"),
            ):
                from monte.spread_replay.__main__ import main

                with redirect_stderr(stderr):
                    code = main(
                        [
                            "ingest",
                            "--date",
                            DAY.isoformat(),
                            "--root",
                            str(directory / "archive"),
                            "--pairs-json",
                            str(pairs),
                            "--coverage-json",
                            str(coverage),
                        ]
                    )
            self.assertEqual(code, 1)
            self.assertIn("GiB", stderr.getvalue())

    def test_ingest_with_fake_sampler_is_idempotent(self) -> None:
        with TemporaryDirectory() as temporary:
            root = Path(temporary)
            calls = []

            def sampler(spec: SignalSamplingSpec, *, env: object) -> None:
                calls.append(spec)
                table = Path(spec.output_path)
                table.parent.mkdir(parents=True, exist_ok=True)
                header = ",".join(
                    ["timestamp"]
                    + [sampler.id for sampler in spec.samplers]
                    + [csv_column(signal) for signal in spec.signals]
                )
                values = [str(10 + index) for index in range(len(spec.signals))]
                with table.open("w", encoding="utf-8") as handle:
                    handle.write(header + "\n")
                    for index in range(LAYOUT.samples_per_chunk):
                        timestamp = int(spec.start_ts) + (index + 1) * GRID_NS
                        fired = ",".join(["1"] * len(spec.samplers))
                        handle.write(str(timestamp) + "," + fired + "," + ",".join(values) + "\n")

            marker = ingest_day(root, DAY, make_universe(), layout=LAYOUT, sampler=sampler)
            self.assertTrue(marker.is_file())
            self.assertEqual(len(calls), LAYOUT.chunks)
            day = load_day(root, DAY, LAYOUT)
            loaded = day[("binance", "BTC")]
            self.assertEqual(len(loaded), ROWS)
            np.testing.assert_allclose(loaded.pfn_bid, np.full(ROWS, 10.0, dtype=np.float32))
            np.testing.assert_allclose(loaded.pfn_ask, np.full(ROWS, 11.0, dtype=np.float32))
            np.testing.assert_allclose(loaded.top_bid, np.full(ROWS, 12.0, dtype=np.float32))
            np.testing.assert_allclose(loaded.top_ask, np.full(ROWS, 13.0, dtype=np.float32))
            np.testing.assert_array_equal(loaded.valid, np.ones(ROWS, dtype=np.uint8))
            other = day[("okx", "BTC")]
            np.testing.assert_allclose(other.pfn_bid, np.full(ROWS, 14.0, dtype=np.float32))
            np.testing.assert_allclose(other.pfn_ask, np.full(ROWS, 15.0, dtype=np.float32))
            np.testing.assert_allclose(other.top_bid, np.full(ROWS, 16.0, dtype=np.float32))
            np.testing.assert_allclose(other.top_ask, np.full(ROWS, 17.0, dtype=np.float32))

            def forbidden(spec: SignalSamplingSpec, *, env: object) -> None:
                raise AssertionError("sampler must not run for a complete day")

            self.assertEqual(
                ingest_day(root, DAY, make_universe(), layout=LAYOUT, sampler=forbidden), marker
            )


class ReportCommandTests(unittest.TestCase):
    def _write_two_days(self, root: Path) -> None:
        write_day_archive(
            root,
            DAY,
            {
                ("binance", "BTC"): make_series(100.0),
                ("okx", "BTC"): make_series(200.0),
            },
            LAYOUT,
        )
        write_day_archive(
            root,
            NEXT_DAY,
            {
                ("binance", "BTC"): make_series(300.0),
                ("okx", "BTC"): make_series(400.0),
            },
            LAYOUT,
        )

    def test_report_command_writes_text_and_json_without_sampling(self) -> None:
        with TemporaryDirectory() as temporary:
            root = Path(temporary)
            self._write_two_days(root)
            out = root / "reports" / "report.txt"
            json_path = root / "reports" / "report.json"
            start = day_start_ns(DAY)
            end = start + ROWS * LAYOUT.grid_ns
            from monte.spread_replay.__main__ import main

            with mock.patch(
                "monte.spread_replay.__main__.DayLayout", return_value=LAYOUT
            ), mock.patch("monte.spread_replay.ingest.SignalSampling.run") as sampler:
                code = main(
                    [
                        "report",
                        "--start",
                        iso(start),
                        "--end",
                        iso(end),
                        "--root",
                        str(root),
                        "--out",
                        str(out),
                        "--json",
                        str(json_path),
                    ]
                )
            self.assertEqual(code, 0)
            sampler.assert_not_called()
            self.assertIn("表1", out.read_text(encoding="utf-8"))
            payload = json.loads(json_path.read_text(encoding="utf-8"))
            self.assertIn("coverage", payload)
            self.assertEqual(payload["coverage"]["warmup_rows"], 0)

    def test_report_reads_previous_day_for_roll_warmup(self) -> None:
        with TemporaryDirectory() as temporary:
            root = Path(temporary)
            self._write_two_days(root)
            out = root / "report.txt"
            start = day_start_ns(NEXT_DAY) + 3600 * 1_000_000_000
            end = start + 10 * LAYOUT.grid_ns
            from monte.spread_replay.__main__ import main

            with mock.patch(
                "monte.spread_replay.__main__.DayLayout", return_value=LAYOUT
            ), mock.patch(
                "monte.spread_replay.__main__.load_window", wraps=load_window
            ) as loader:
                code = main(
                    [
                        "report",
                        "--start",
                        iso(start),
                        "--end",
                        iso(end),
                        "--root",
                        str(root),
                        "--out",
                        str(out),
                    ]
                )
            self.assertEqual(code, 0)
            self.assertEqual(loader.call_args.args[1], start - 70 * 60 * 1_000_000_000)
            self.assertIn("预热 84000 点", out.read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()
