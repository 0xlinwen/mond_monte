from __future__ import annotations

import gzip
import importlib.util
import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import unittest
from unittest import mock


REPO_ROOT = Path(__file__).resolve().parents[1]
COLLECTOR_PATH = REPO_ROOT / "research" / "regime_lab" / "ws_live" / "collector.py"
SPEC = importlib.util.spec_from_file_location("regime_ws_collector", COLLECTOR_PATH)
collector = importlib.util.module_from_spec(SPEC)
assert SPEC.loader is not None
SPEC.loader.exec_module(collector)


def sample_snapshot() -> dict:
    window = {
        "trades": 30,
        "volume_btc": 0.273,
        "volume_usd": 12367.68,
        "buy_btc": 0.012,
        "sell_btc": 0.261,
        "ofi": -0.91209,
        "large_buy_btc": 0.0,
        "large_sell_btc": 0.0,
        "large_imbalance": None,
        "ret_bps": -0.508,
        "mid_ret_bps": -0.508,
        "range_bps": 0.53,
        "path_bps": 0.552,
        "er": 0.92,
        "grid_fills": 0,
        "grid_net_drift": 0,
        "grid_purity": None,
        "trades_per_sec": 30.0,
    }
    return {
        "type": "snapshot",
        "server_ms": 1797949630988,
        "server_utc": "2026-12-22T14:27:10.988Z",
        "symbol": "BTCUSDT",
        "tick_age_ms": 428,
        "last_trade": {
            "price": 45300.9,
            "size": 0.002,
            "side": "sell",
            "event_ms": 1797949630477,
            "trade_ms": 1797949630477,
            "trade_id": 8566720959,
        },
        "book": {
            "bid": 45300.9,
            "ask": 45301.0,
            "mid": 45300.95,
            "microprice": 45300.9273,
            "microprice_bias_bps": -0.005,
            "spread_bps": 0.022,
            "imbalance_5": -0.46767,
            "imbalance_10": -0.38515,
            "imbalance_20": -0.40519,
            "bid_usd_5": 200094.06,
            "bid_usd_10": 246571.88,
            "bid_usd_20": 251509.49,
            "ask_usd_5": 551675.65,
            "ask_usd_10": 555481.04,
            "ask_usd_20": 594169.97,
            "bid_levels": [[45300.9, 4.37]],
            "ask_levels": [[45301.0, 11.652]],
        },
        "windows": {name: dict(window) for name in collector.WINDOWS},
        "grid": {"step_pct": 0.15, "p0": 45511.6, "anchor_lvl": -3},
        "alerts": ["large_trade_imbalance_5s"],
    }


class CollectorProtocolTests(unittest.TestCase):
    def test_validates_hello_and_snapshot(self) -> None:
        hello = {
            "type": "hello",
            "server_ms": 1,
            "symbols": ["BTCUSDT"],
            "push_ms": 500,
            "windows": ["1s", "5s", "15s", "60s"],
        }
        self.assertEqual(collector.validate_hello(hello), hello)
        snapshot = sample_snapshot()
        self.assertEqual(collector.validate_snapshot(snapshot), snapshot)

    def test_rejects_snapshot_missing_window_or_book_field(self) -> None:
        snapshot = sample_snapshot()
        del snapshot["windows"]["60s"]["er"]
        with self.assertRaisesRegex(collector.SnapshotValidationError, "windows.60s.er"):
            collector.validate_snapshot(snapshot)
        snapshot = sample_snapshot()
        del snapshot["book"]["microprice"]
        with self.assertRaisesRegex(collector.SnapshotValidationError, "book.microprice"):
            collector.validate_snapshot(snapshot)

    def test_summary_and_schema_are_small_and_credential_free(self) -> None:
        snapshot = sample_snapshot()
        summary = collector.snapshot_summary(snapshot, recv_ms=1234)
        self.assertEqual(summary["recv_ms"], 1234)
        self.assertEqual(summary["symbol"], "BTCUSDT")
        self.assertEqual(set(summary["windows"]), set(collector.WINDOWS))
        self.assertNotIn("token", json.dumps(summary).lower())
        schema = collector.describe_schema(snapshot)
        self.assertEqual(schema["windows"]["1s"]["er"], "number")
        self.assertEqual(schema["alerts"], ["string"])


class CollectorWriterTests(unittest.TestCase):
    def test_writes_gzip_jsonl_and_rotates(self) -> None:
        with TemporaryDirectory() as tmp:
            writer = collector.SnapshotWriter(Path(tmp), rotate_seconds=1)
            snapshot = sample_snapshot()
            for index in range(3):
                record = dict(snapshot)
                record["recv_ms"] = 1000 + index * 1000
                writer.write(record, now_ms=1000 + index * 1000)
            writer.close()
            stats = writer.stats()
            self.assertEqual(stats["snapshot_count"], 3)
            self.assertEqual(stats["file_count"], 3)
            self.assertGreater(stats["bytes"], 0)
            rows = []
            for name in stats["files"]:
                with gzip.open(Path(tmp) / name, "rt", encoding="utf-8") as handle:
                    rows.extend(json.loads(line) for line in handle if line.strip())
            self.assertEqual([row["recv_ms"] for row in rows], [1000, 2000, 3000])
            self.assertTrue(all(row["symbol"] == "BTCUSDT" for row in rows))
            self.assertTrue(all(row["server_ms"] == snapshot["server_ms"] for row in rows))


class CollectorTokenTests(unittest.TestCase):
    def test_prefers_environment_token_without_ssh(self) -> None:
        with mock.patch.object(subprocess, "run", side_effect=AssertionError("ssh should not run")):
            token = collector.resolve_token({"REGIME_WS_TOKEN": "  env-secret  "})
        self.assertEqual(token, "env-secret")

    def test_reads_server_token_over_ssh_without_token_in_argv(self) -> None:
        calls = []

        def fake_run(argv, **kwargs):
            calls.append(argv)
            return subprocess.CompletedProcess(argv, 0, "server-secret\n", "")

        with mock.patch.object(subprocess, "run", side_effect=fake_run):
            token = collector.resolve_token({})
        self.assertEqual(token, "server-secret")
        self.assertEqual(calls[0], list(collector.SERVER_TOKEN_COMMAND))
        self.assertNotIn("server-secret", " ".join(calls[0]))

    def test_connection_error_redacts_token(self) -> None:
        message = collector.redact_secret(
            "invalid handshake for ws://host/?token=super-secret-token", "super-secret-token"
        )
        self.assertNotIn("super-secret-token", message)
        self.assertIn("[redacted]", message)

    def test_ssh_failure_message_has_no_secret(self) -> None:
        def fake_run(argv, **kwargs):
            return subprocess.CompletedProcess(argv, 255, "", "permission denied")

        with mock.patch.object(subprocess, "run", side_effect=fake_run):
            with self.assertRaisesRegex(RuntimeError, "ssh exit 255") as error:
                collector.resolve_token({})
        self.assertNotIn("permission", str(error.exception))


if __name__ == "__main__":
    unittest.main()
