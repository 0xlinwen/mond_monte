from __future__ import annotations

from pathlib import Path
import importlib.util
import unittest

import numpy as np
import pandas as pd


SCRIPT = Path(__file__).resolve().parents[1] / 'research' / 'regime_lab' / 'tick_orderflow_break' / 'tick_orderflow_break.py'


def load_study():
    spec = importlib.util.spec_from_file_location('tick_orderflow_break', SCRIPT)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class TickOrderflowBreakStudyTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.study = load_study()

    def test_split_purges_training_labels_by_horizon(self) -> None:
        idx = pd.Index(range(0, 3600, 10))
        split = 2000.0
        train, test = self.study.split_masks(idx, split, 15)
        train_idx = idx[train.to_numpy()]
        test_idx = idx[test.to_numpy()]
        self.assertGreater(test_idx.min(), split)
        self.assertLessEqual(train_idx.max() + 15 * 60, split)

    def test_merge_runs_crosses_bucket_boundary(self) -> None:
        a = {'n': 3, 'first_side': 1, 'first_run': 2, 'last_side': 1, 'last_run': 3, 'max_run': 3}
        b = {'n': 4, 'first_side': 1, 'first_run': 4, 'last_side': 2, 'last_run': 1, 'max_run': 4}
        merged = self.study.merge_runs_segment(a, b)
        self.assertEqual(merged['max_run'], 7)
        self.assertEqual(merged['first_run'], 2)
        self.assertEqual(merged['last_run'], 1)

    def test_features_and_labels_do_not_change_when_future_truncated(self) -> None:
        rng = np.random.default_rng(11)
        n = 720
        ts = np.arange(n) * 10 + 1000
        price = 100.0 * np.exp(np.cumsum(rng.normal(0, 0.0005, n)))
        bars = pd.DataFrame({
            'ts': ts,
            'n': rng.integers(0, 20, n),
            'buy_n': rng.integers(0, 10, n),
            'sell_n': rng.integers(0, 10, n),
            'buy_vol': rng.random(n),
            'sell_vol': rng.random(n),
            'vol': rng.random(n) + 0.1,
            'max_size': rng.random(n),
            'sum_size': rng.random(n),
            'large_n': rng.integers(0, 3, n),
            'large_vol': rng.random(n) * 0.2,
            'max_run': rng.integers(1, 8, n),
            'first_side': rng.integers(1, 3, n),
            'first_run': rng.integers(1, 4, n),
            'last_side': rng.integers(1, 3, n),
            'last_run': rng.integers(1, 4, n),
            'open': price,
            'high': price * 1.0005,
            'low': price * 0.9995,
            'close': price,
            'q50': 0.01,
            'q90': 0.05,
        })
        full = self.study.build_feature_frame(bars)
        short = self.study.build_feature_frame(bars.iloc[:700].copy())
        cols = self.study.SCORE_FEATURE_LIST
        a = full.iloc[600:700][cols].to_numpy(float)
        b = short.iloc[600:700][cols].to_numpy(float)
        np.testing.assert_allclose(a, b, equal_nan=True)
        labels_full = self.study.add_horizon_labels(full, 5)
        labels_short = self.study.add_horizon_labels(short, 5)
        t = short.index[650]
        self.assertAlmostEqual(
            float(labels_full.loc[t, 'fwd_std']),
            float(labels_short.loc[t, 'fwd_std']),
        )
        self.assertTrue(np.isfinite(labels_short.loc[t, 'fwd_std']))

    def test_risk_light_uses_given_train_quantiles(self) -> None:
        s = pd.Series([0.1, 0.2, 0.5, 0.9])
        lights = self.study.assign_risk_light(s, 0.2, 0.5)
        self.assertEqual(list(lights), ['green', 'green', 'yellow', 'red'])


if __name__ == '__main__':
    unittest.main()