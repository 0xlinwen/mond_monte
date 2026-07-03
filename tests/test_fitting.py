from __future__ import annotations

from collections import OrderedDict
from datetime import datetime, timezone
import unittest

from algo_trading.fitting import (
    RegressionFeatureSpec,
    build_regression_features,
    build_target_columns,
    fitted_delta_signal,
    signal_dump_timestamp,
)
from algo_trading.fit_signals import MidpointFitSignal, PriceForNotionalFitSignal
from algo_trading.signals import Constant, LinearCombination, Midpoint, PriceForNotional


class FittingHelperTests(unittest.TestCase):
    def test_signal_dump_timestamp_formats_utc_without_pandas_requirement(self) -> None:
        self.assertEqual(
            signal_dump_timestamp(datetime(2026, 6, 24, 13, 15, tzinfo=timezone.utc)),
            "2026-06-24T13:15:00 GMT",
        )

    def test_build_target_columns_derives_selected_columns(self) -> None:
        columns = build_target_columns(
            "cbs",
            {1.0: "1s", 4.0: "4s"},
            selected_seconds=4.0,
        )

        self.assertEqual(columns.source_col, "cbs_midpoint")
        self.assertEqual(columns.selected_future_col, "cbs_midpoint_lookahead_4s")
        self.assertEqual(columns.selected_target_col, "cbs_price_change_4s")
        self.assertEqual(
            columns.preview_cols(),
            [
                "datetime_utc",
                "cbs_midpoint",
                "cbs_midpoint_lookahead_1s",
                "cbs_price_change_1s",
                "cbs_midpoint_lookahead_4s",
                "cbs_price_change_4s",
            ],
        )

    def test_build_regression_features_uses_fit_signal_centering_metadata(self) -> None:
        try:
            import pandas as pd
        except ImportError:
            self.skipTest("pandas is required for regression feature DataFrame tests")
        signals_by_label = {
            "cbs_midpoint": Midpoint("COINBASE.MONUSD"),
            "cbs_pfn_1000": PriceForNotional(
                "COINBASE.MONUSD",
                1_000,
                invalid_if_out_of_size=False,
            ),
        }
        fit_signals_by_label = {
            "cbs_midpoint": MidpointFitSignal("COINBASE.MONUSD"),
            "cbs_pfn_1000": PriceForNotionalFitSignal(
                "COINBASE.MONUSD",
                1_000,
            ),
        }
        model_df = pd.DataFrame(
            {
                "timestamp": [1, 2, 3],
                "datetime_utc": pd.date_range("2026-01-01", periods=3),
                "target": [0.1, 0.2, 0.3],
                "cbs_midpoint": [10.0, 11.0, 12.0],
                "cbs_pfn_1000": [10.5, 11.5, 12.5],
            }
        )

        features = build_regression_features(
            model_df,
            signal_columns=["cbs_pfn_1000"],
            target_cols=["target"],
            target_source_col="cbs_midpoint",
            signals_by_label=signals_by_label,
            fit_signals_by_label=fit_signals_by_label,
        )

        self.assertEqual(features.feature_columns, ["cbs_pfn_1000_minus_cbs_midpoint"])
        self.assertEqual(
            features.feature_specs["cbs_pfn_1000_minus_cbs_midpoint"].subtracted_signal,
            "cbs_midpoint",
        )

    def test_fitted_delta_signal_flattens_subtractions_and_filters_zeros(self) -> None:
        base = Midpoint("COINBASE.MONUSD")
        source_a = Constant(10.0)
        source_b = Constant(20.0)
        impulse = Constant(30.0)
        signals_by_label = {
            "base": base,
            "a": source_a,
            "b": source_b,
            "impulse": impulse,
        }
        feature_specs = OrderedDict(
            [
                (
                    "a_minus_base",
                    RegressionFeatureSpec(
                        source_signal="a",
                        subtracted_signal="base",
                        transform="a - base",
                    ),
                ),
                (
                    "b_minus_base",
                    RegressionFeatureSpec(
                        source_signal="b",
                        subtracted_signal="base",
                        transform="b - base",
                    ),
                ),
                (
                    "impulse",
                    RegressionFeatureSpec(
                        source_signal="impulse",
                        subtracted_signal=None,
                        transform="impulse",
                    ),
                ),
                (
                    "zero_minus_base",
                    RegressionFeatureSpec(
                        source_signal="a",
                        subtracted_signal="base",
                        transform="a - base",
                    ),
                ),
            ]
        )
        fit_result = {
            "intercept": 0.0,
            "weights": {
                "a_minus_base": 1.25,
                "b_minus_base": 2.0,
                "impulse": 0.5,
                "zero_minus_base": 0.0,
            },
        }

        signal = fitted_delta_signal(
            fit_result,
            feature_columns=list(feature_specs),
            feature_specs=feature_specs,
            signals_by_label=signals_by_label,
        )

        self.assertIsInstance(signal, LinearCombination)
        self.assertEqual(signal.weights, [1.25, 2.0, 0.5, -3.25])
        self.assertEqual(signal.signals, [source_a, source_b, impulse, base])

    def test_fitted_delta_signal_rejects_nonzero_intercept(self) -> None:
        with self.assertRaisesRegex(ValueError, "zero-intercept"):
            fitted_delta_signal(
                {"intercept": 0.1, "weights": {}},
                feature_columns=[],
                feature_specs={},
                signals_by_label={},
            )


if __name__ == "__main__":
    unittest.main()
