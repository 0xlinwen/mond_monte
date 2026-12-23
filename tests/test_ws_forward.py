import importlib.util
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MODULE_PATH = ROOT / "research" / "regime_lab" / "ws_live" / "ws_forward.py"


def load_module():
    spec = importlib.util.spec_from_file_location("ws_forward", MODULE_PATH)
    module = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    spec.loader.exec_module(module)
    return module


ws_forward = load_module()


class WsForwardTests(unittest.TestCase):
    def test_self_check_causal_truncation_and_restart(self):
        result = ws_forward.self_check()
        self.assertTrue(result["ok"])
        self.assertGreaterEqual(result["prefix_predictions"], 2)
        self.assertGreaterEqual(result["checked_evaluations"], 1)

    def test_prediction_and_maturity_values_use_only_past_and_future_snapshot(self):
        period = ws_forward.PREDICTION_PERIOD_MS
        base = (1_700_000_040_000 // period) * period
        with tempfile.TemporaryDirectory() as tmp:
            runner = ws_forward.ForwardRunner(tmp, ("5m",))
            # 2 snapshots in bucket 0, then snapshots reaching 5m due.
            snaps = [
                ws_forward._synthetic_snapshot(0, base),
                ws_forward._synthetic_snapshot(1, base + 500),
                ws_forward._synthetic_snapshot(2, base + 60_000),
                ws_forward._synthetic_snapshot(3, base + 300_000),
                ws_forward._synthetic_snapshot(4, base + 300_500),
            ]
            for snap in snaps:
                runner.feed(snap)
            preds = list(runner.predictions.values())
            self.assertEqual(len(preds), 3)
            first = preds[0]
            self.assertEqual(len(first["feature_vector"]), len(ws_forward.FEATURE_NAMES))
            self.assertIn("direction_skew", first)
            self.assertIn("risk_score", first)
            self.assertIn(first["avoid_lamp"], {"green", "amber", "red"})
            self.assertEqual(len(runner.evaluated), 1)
            ev = runner.evaluated_records()[("BTCUSDT-" + str(base), "5m")]
            self.assertEqual(ev["due_ms"], base + 300_000)
            self.assertEqual(ev["evaluated_t_ms"], base + 300_000)
            self.assertAlmostEqual(
                ev["future_ret_bps"],
                (snaps[3]["book"]["mid"] - first["mid"]) / first["mid"] * 10000.0,
            )

    def test_restart_resumes_pending_without_duplicates(self):
        period = ws_forward.PREDICTION_PERIOD_MS
        base = (1_700_000_040_000 // period) * period
        with tempfile.TemporaryDirectory() as tmp:
            first = ws_forward.ForwardRunner(tmp, ("5m",))
            first.feed(ws_forward._synthetic_snapshot(0, base))
            self.assertEqual(first.summary()["pending_predictions"], 1)
            self.assertEqual(first.summary()["evaluations"], 0)

            second = ws_forward.ForwardRunner(tmp, ("5m",))
            self.assertEqual(second.summary()["pending_predictions"], 1)
            second.feed(ws_forward._synthetic_snapshot(9, base + 300_000))
            self.assertEqual(second.summary()["evaluations"], 1)
            # The due snapshot opens a new 60s bucket, so its new prediction stays pending.
            self.assertEqual(second.summary()["pending_predictions"], 1)
            self.assertEqual(second.summary()["predictions"], 2)

            third = ws_forward.ForwardRunner(tmp, ("5m",))
            self.assertEqual(third.summary()["evaluations"], 1)
            self.assertEqual(third.summary()["pending_predictions"], 1)
            self.assertEqual(third.summary()["predictions"], 2)

    def test_token_never_in_url_or_payload(self):
        token = "super-secret-token-value"
        self.assertNotIn(token, ws_forward.WS_URL)
        redacted = ws_forward._redact(f"boom {token} end", token)
        self.assertNotIn(token, redacted)
        with tempfile.TemporaryDirectory() as tmp:
            runner = ws_forward.ForwardRunner(tmp, ("5m",))
            base = (1_700_000_040_000 // ws_forward.PREDICTION_PERIOD_MS) * ws_forward.PREDICTION_PERIOD_MS
            runner.feed(ws_forward._synthetic_snapshot(0, base))
            for name in ("snapshots.jsonl.gz", "predictions.jsonl.gz"):
                path = Path(tmp) / name
                if path.exists():
                    import gzip

                    with gzip.open(path, "rt", encoding="utf-8") as handle:
                        text = handle.read()
                    self.assertNotIn(token, text)
                    self.assertNotIn("token", text.lower())

    def test_extract_snapshot_handles_real_schema_fields(self):
        snapshot = ws_forward._synthetic_snapshot(3, 1_700_000_040_000)
        row = ws_forward.extract_snapshot(snapshot)
        self.assertEqual(row["t_ms"], 1_700_000_040_000)
        self.assertEqual(row["symbol"], "BTCUSDT")
        self.assertEqual(row["mid"], snapshot["book"]["mid"])
        self.assertEqual(len(row["features"]), len(ws_forward.FEATURE_NAMES))
        self.assertGreater(row["features"][ws_forward.FEATURE_INDEX["depth_usd_20"]], 0)


if __name__ == "__main__":
    unittest.main()
