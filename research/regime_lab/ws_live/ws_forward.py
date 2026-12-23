#!/usr/bin/env python3
"""Causal WS forward predictions for the regime-lab live snapshot stream.

Connects to the regime-lab WS endpoint, records one prediction per fixed 60s
bucket from the single snapshot crossing that bucket, and evaluates predictions
once real future snapshots reach their fixed horizon (5m/15m/1h).

Token is read from REGIME_WS_TOKEN or via ssh from the server token file and is
only kept in memory / the Authorization header; it is never logged or written.
"""

from __future__ import annotations

import argparse
import bisect
import gzip
import json
import math
import os
import signal
import subprocess
import sys
import time
from pathlib import Path

WS_URL = "ws://46.250.225.193:8788/"
TOKEN_ENV = "REGIME_WS_TOKEN"
TOKEN_HOST = "asia-server"
TOKEN_PATH = "/opt/regime_lab_ws/token"

# Fixed horizon names -> seconds. The mapping is part of the stored record
# contract; do not change it without starting a new data directory.
HORIZON_SECONDS = {"5m": 300, "15m": 900, "1h": 3600}
DEFAULT_HORIZONS = ("5m", "15m", "1h")
PREDICTION_PERIOD_MS = 60_000
FEATURE_WINDOW = 240

# Transparent direction weights (sum = 1.0), fixed for v1.
DIRECTION_WEIGHTS = {
    "momentum": 0.25,
    "ofi": 0.20,
    "large": 0.10,
    "orderbook_imbalance": 0.30,
    "microprice": 0.15,
}

# Transparent risk weights (sum = 1.0), fixed for v1.
RISK_WEIGHTS = {
    "range_15s": 0.25,
    "spread_bps": 0.20,
    "depth_tightness": 0.20,
    "er_choppiness": 0.15,
    "grid_drift": 0.10,
    "grid_fills": 0.10,
}

# Lamp cutoffs are rolling-history percentiles / normalized z units, never
# fixed price/amount thresholds. Named once so they are easy to audit.
AVOID_RED_PERCENTILE = 0.80
AVOID_AMBER_PERCENTILE = 0.50
REGIME_TREND_QUANTILE = 0.75
REGIME_RANGE_QUANTILE = 0.25

FEATURE_NAMES = (
    "mid",
    "microprice",
    "spread_bps",
    "microprice_bias_bps",
    "imbalance_5",
    "imbalance_10",
    "imbalance_20",
    "depth_usd_5",
    "depth_usd_10",
    "depth_usd_20",
    "ret_1s",
    "ret_5s",
    "ret_15s",
    "ret_60s",
    "ofi_1s",
    "ofi_5s",
    "ofi_15s",
    "ofi_60s",
    "large_imb_5s",
    "large_imb_15s",
    "large_imb_60s",
    "range_5s",
    "range_15s",
    "range_60s",
    "er_5s",
    "er_15s",
    "er_60s",
    "grid_fills_60s",
    "grid_net_drift_60s",
    "grid_purity_60s",
    "trades_per_sec_5s",
    "trades_per_sec_60s",
    "trades_5s",
    "trades_60s",
    "volume_usd_5s",
    "volume_usd_60s",
    "alert_count",
)
FEATURE_INDEX = {name: idx for idx, name in enumerate(FEATURE_NAMES)}


def _num(value: object, default: float = 0.0) -> float:
    try:
        if value is None:
            return default
        return float(value)
    except (TypeError, ValueError):
        return default


def _dict(value: object) -> dict:
    return value if isinstance(value, dict) else {}


def _window(snapshot: dict, name: str) -> dict:
    return _dict(_dict(snapshot.get("windows")).get(name))


def _window_ret(window: dict) -> float:
    if window.get("mid_ret_bps") is not None:
        return _num(window.get("mid_ret_bps"))
    return _num(window.get("ret_bps"))


def _window_large_imb(window: dict) -> float:
    if window.get("large_imbalance") is not None:
        return _num(window.get("large_imbalance"))
    buy = _num(window.get("large_buy_btc"))
    sell = _num(window.get("large_sell_btc"))
    total = buy + sell
    return (buy - sell) / total if total > 0 else 0.0


def extract_snapshot(snapshot: dict) -> dict:
    """Extract the raw feature vector and anchor prices from one WS snapshot."""
    book = _dict(snapshot.get("book"))
    last_trade = _dict(snapshot.get("last_trade"))
    raw_alerts = snapshot.get("alerts")
    if isinstance(raw_alerts, dict):
        alerts = raw_alerts
    elif isinstance(raw_alerts, list):
        alerts = {str(item): True for item in raw_alerts}
    else:
        alerts = {}
    w1 = _window(snapshot, "1s")
    w5 = _window(snapshot, "5s")
    w15 = _window(snapshot, "15s")
    w60 = _window(snapshot, "60s")

    mid = _num(book.get("mid"), _num(book.get("microprice"), _num(last_trade.get("price"))))
    microprice = _num(book.get("microprice"), mid)
    bid_usd_5 = _num(book.get("bid_usd_5"))
    ask_usd_5 = _num(book.get("ask_usd_5"))
    bid_usd_10 = _num(book.get("bid_usd_10"))
    ask_usd_10 = _num(book.get("ask_usd_10"))
    bid_usd_20 = _num(book.get("bid_usd_20"))
    ask_usd_20 = _num(book.get("ask_usd_20"))
    alert_count = sum(1 for value in alerts.values() if bool(value))

    features = [
        mid,
        microprice,
        _num(book.get("spread_bps")),
        _num(book.get("microprice_bias_bps")),
        _num(book.get("imbalance_5")),
        _num(book.get("imbalance_10")),
        _num(book.get("imbalance_20")),
        bid_usd_5 + ask_usd_5,
        bid_usd_10 + ask_usd_10,
        bid_usd_20 + ask_usd_20,
        _window_ret(w1),
        _window_ret(w5),
        _window_ret(w15),
        _window_ret(w60),
        _num(w1.get("ofi")),
        _num(w5.get("ofi")),
        _num(w15.get("ofi")),
        _num(w60.get("ofi")),
        _window_large_imb(w5),
        _window_large_imb(w15),
        _window_large_imb(w60),
        _num(w5.get("range_bps")),
        _num(w15.get("range_bps")),
        _num(w60.get("range_bps")),
        _num(w5.get("er")),
        _num(w15.get("er")),
        _num(w60.get("er")),
        _num(w60.get("grid_fills")),
        _num(w60.get("grid_net_drift")),
        _num(w60.get("grid_purity")),
        _num(w5.get("trades_per_sec")),
        _num(w60.get("trades_per_sec")),
        _num(w5.get("trades")),
        _num(w60.get("trades")),
        _num(w5.get("volume_usd")),
        _num(w60.get("volume_usd")),
        float(alert_count),
    ]
    t_ms = int(_num(snapshot.get("server_ms")))
    return {
        "t_ms": t_ms,
        "symbol": str(snapshot.get("symbol") or "BTCUSDT"),
        "mid": mid,
        "microprice": microprice,
        "features": features,
        "alerts": alerts,
        "stale_trade_feed": bool(alerts.get("stale_trade_feed", False)),
    }


def _quantile(sorted_values: list[float], q: float) -> float:
    if not sorted_values:
        return 0.0
    if len(sorted_values) == 1:
        return sorted_values[0]
    pos = (len(sorted_values) - 1) * q
    lo = int(math.floor(pos))
    hi = int(math.ceil(pos))
    if lo == hi:
        return sorted_values[lo]
    return sorted_values[lo] + (sorted_values[hi] - sorted_values[lo]) * (pos - lo)


def _column_stats(values: list[float]) -> dict:
    ordered = sorted(values)
    median = _quantile(ordered, 0.5)
    q10 = _quantile(ordered, 0.10)
    q25 = _quantile(ordered, 0.25)
    q75 = _quantile(ordered, 0.75)
    q90 = _quantile(ordered, 0.90)
    mad = _quantile(sorted(abs(v - median) for v in values), 0.5)
    dispersion = max((q75 - q25) / 1.349, mad * 1.4826)
    return {
        "median": median,
        "dispersion": max(0.0, dispersion),
        "q10": q10,
        "q25": q25,
        "q75": q75,
        "q90": q90,
    }


def compute_rolling_stats(history: list[list[float]]) -> dict:
    """Median/IQR/MAD/quantiles for each feature using only the supplied history."""
    n = len(history)
    stats = {}
    for idx, name in enumerate(FEATURE_NAMES):
        column = [row[idx] for row in history]
        stats[name] = _column_stats(column)
    return {"n": n, "features": stats}


def _z_scores(vector: list[float], stats: dict) -> dict:
    z = {}
    for idx, name in enumerate(FEATURE_NAMES):
        stat = stats["features"][name]
        disp = stat["dispersion"]
        z[name] = (vector[idx] - stat["median"]) / disp if disp > 0 else 0.0
    return z


def _risk_from_z(z: dict) -> float:
    return (
        RISK_WEIGHTS["range_15s"] * z["range_15s"]
        + RISK_WEIGHTS["spread_bps"] * z["spread_bps"]
        + RISK_WEIGHTS["depth_tightness"] * (-z["depth_usd_20"])
        + RISK_WEIGHTS["er_choppiness"] * (-z["er_15s"])
        + RISK_WEIGHTS["grid_drift"] * abs(z["grid_net_drift_60s"])
        + RISK_WEIGHTS["grid_fills"] * abs(z["grid_fills_60s"])
    )


def score_snapshot(vector: list[float], history: list[list[float]], stale_trade_feed: bool) -> dict:
    """Compute causal standardized features, candidate scores and lamps.

    history must contain only snapshots at or before the current one, with the
    current vector as its last element.
    """
    stats = compute_rolling_stats(history)
    z = _z_scores(vector, stats)

    candidates = {
        "momentum": math.tanh((0.6 * z["ret_5s"] + 0.4 * z["ret_15s"]) / 2.0),
        "ofi": math.tanh((0.7 * z["ofi_5s"] + 0.3 * z["ofi_15s"]) / 2.0),
        "large": math.tanh((0.6 * z["large_imb_5s"] + 0.4 * z["large_imb_15s"]) / 2.0),
        "orderbook_imbalance": math.tanh((0.6 * z["imbalance_5"] + 0.4 * z["imbalance_10"]) / 2.0),
        "microprice": math.tanh(z["microprice_bias_bps"] / 2.0),
    }
    direction_skew = sum(DIRECTION_WEIGHTS[name] * candidates[name] for name in DIRECTION_WEIGHTS)
    if direction_skew > 0:
        direction = "up"
    elif direction_skew < 0:
        direction = "down"
    else:
        direction = "flat"

    risk_z = _risk_from_z(z)
    risk_score = 0.5 + 0.5 * math.tanh(risk_z / 2.0)
    hist_risk = [_risk_from_z(_z_scores(row, stats)) for row in history]
    if len(hist_risk) <= 1:
        risk_percentile = 0.5
    else:
        less = sum(1 for value in hist_risk if value < risk_z)
        equal = sum(1 for value in hist_risk if value == risk_z)
        risk_percentile = (less + 0.5 * equal) / len(hist_risk)

    avoid_lamp = "green"
    if risk_percentile >= AVOID_RED_PERCENTILE or stale_trade_feed:
        avoid_lamp = "red"
    elif risk_percentile > AVOID_AMBER_PERCENTILE:
        avoid_lamp = "amber"

    er_stat = stats["features"]["er_15s"]
    er_15s = vector[FEATURE_INDEX["er_15s"]]
    if er_15s >= er_stat["q75"]:
        regime_lamp = "trend"
    elif er_15s <= er_stat["q25"]:
        regime_lamp = "range"
    else:
        regime_lamp = "mixed"

    range_baseline_bps = {}
    for horizon, seconds in HORIZON_SECONDS.items():
        baseline = stats["features"]["range_15s"]["median"] * math.sqrt(seconds / 15.0)
        range_baseline_bps[horizon] = baseline if baseline > 0 else None

    return {
        "rolling_stats": stats,
        "z_scores": z,
        "candidates": candidates,
        "direction_skew": direction_skew,
        "direction": direction,
        "risk_z": risk_z,
        "risk_score": risk_score,
        "risk_percentile": risk_percentile,
        "regime_lamp": regime_lamp,
        "avoid_lamp": avoid_lamp,
        "range_baseline_bps": range_baseline_bps,
    }


def evaluate_prediction(
    pred: dict,
    horizon: str,
    due_ms: int,
    end_t_ms: int,
    end_mid: float,
    path_mids: list[float],
) -> dict:
    """Score one prediction using mid snapshots up to and including the due end."""
    start_mid = _num(pred.get("mid"))
    if start_mid <= 0 or not path_mids:
        raise ValueError(f"cannot evaluate prediction {pred.get('prediction_id')} with non-positive mid")
    mids = [start_mid] + list(path_mids)
    future_ret_bps = (end_mid - start_mid) / start_mid * 10000.0
    max_mid = max(mids)
    min_mid = min(mids)
    max_runup_bps = (max_mid - start_mid) / start_mid * 10000.0
    max_drawdown_bps = (min_mid - start_mid) / start_mid * 10000.0
    realized_range_bps = (max_mid - min_mid) / start_mid * 10000.0

    direction = pred.get("direction")
    if direction == "up":
        favorable = max_runup_bps
        adverse = -max_drawdown_bps
        direction_hit = future_ret_bps > 0
    elif direction == "down":
        favorable = -max_drawdown_bps
        adverse = max_runup_bps
        direction_hit = future_ret_bps < 0
    else:
        favorable = None
        adverse = None
        direction_hit = None

    ref_sigma_bps = _num(_dict(_dict(pred.get("rolling_stats")).get("features")).get("ret_5s", {}).get("dispersion"))
    ret_over_sigma = future_ret_bps / ref_sigma_bps if ref_sigma_bps > 0 else None

    step_returns = []
    for prev, cur in zip(mids, mids[1:]):
        if prev > 0:
            step_returns.append((cur - prev) / prev * 10000.0)
    if step_returns:
        mean_ret = sum(step_returns) / len(step_returns)
        variance = sum((value - mean_ret) ** 2 for value in step_returns) / len(step_returns)
        future_realized_sigma_bps = math.sqrt(variance) * math.sqrt(len(step_returns))
    else:
        future_realized_sigma_bps = 0.0

    baseline = _dict(pred.get("range_baseline_bps")).get(horizon)
    range_ratio = realized_range_bps / baseline if baseline and baseline > 0 else None
    return {
        "prediction_id": pred.get("prediction_id"),
        "horizon": horizon,
        "due_ms": due_ms,
        "evaluated_t_ms": end_t_ms,
        "start_mid": start_mid,
        "end_mid": end_mid,
        "future_ret_bps": future_ret_bps,
        "ref_sigma_bps": ref_sigma_bps if ref_sigma_bps > 0 else None,
        "ret_over_sigma": ret_over_sigma,
        "future_realized_sigma_bps": future_realized_sigma_bps,
        "max_runup_bps": max_runup_bps,
        "max_drawdown_bps": max_drawdown_bps,
        "directional_favorable_bps": favorable,
        "directional_adverse_bps": adverse,
        "realized_range_bps": realized_range_bps,
        "range_baseline_bps": baseline,
        "range_ratio": range_ratio,
        "direction_hit": direction_hit,
        "elapsed_ms": end_t_ms - int(_num(pred.get("t_ms"))),
    }


def _append_jsonl(path: Path, record: dict) -> None:
    with gzip.open(path, "at", encoding="utf-8") as handle:
        handle.write(json.dumps(record, separators=(",", ":"), ensure_ascii=True) + "\n")


def _read_jsonl(path: Path) -> list[dict]:
    if not path.exists():
        return []
    records = []
    with gzip.open(path, "rt", encoding="utf-8") as handle:
        for line in handle:
            line = line.strip()
            if line:
                records.append(json.loads(line))
    return records


class ForwardRunner:
    """Append-only causal recorder/evaluator backed by gzip JSONL files."""

    def __init__(self, out_dir: str | Path, horizons: tuple[str, ...] = DEFAULT_HORIZONS, feature_window: int = FEATURE_WINDOW):
        self.out_dir = Path(out_dir)
        self.out_dir.mkdir(parents=True, exist_ok=True)
        self.snapshots_path = self.out_dir / "snapshots.jsonl.gz"
        self.predictions_path = self.out_dir / "predictions.jsonl.gz"
        self.evaluations_path = self.out_dir / "evaluations.jsonl.gz"
        for name in horizons:
            if name not in HORIZON_SECONDS:
                raise ValueError(f"unknown horizon {name!r}; expected one of {sorted(HORIZON_SECONDS)}")
        self.horizons = tuple(horizons)
        self.feature_window = feature_window

        self.snapshot_rows: list[dict] = _read_jsonl(self.snapshots_path)
        self.predictions: dict[str, dict] = {}
        self.predicted_buckets: set[int] = set()
        for pred in _read_jsonl(self.predictions_path):
            self.predictions[pred["prediction_id"]] = pred
            self.predicted_buckets.add(int(pred["anchor_ms"]))
        self.evaluated: set[tuple[str, str]] = set()
        self.evaluation_records: dict[tuple[str, str], dict] = {}
        for ev in _read_jsonl(self.evaluations_path):
            key = (ev["prediction_id"], ev["horizon"])
            self.evaluated.add(key)
            self.evaluation_records[key] = ev

        self.history: list[list[float]] = [row["features"] for row in self.snapshot_rows[-feature_window:]]
        self.ser_t: list[int] = [int(row["t_ms"]) for row in self.snapshot_rows]
        self.ser_mid: list[float] = [_num(row["mid"]) for row in self.snapshot_rows]
        self._pending_ids: set[str] = set()
        for pid, pred in self.predictions.items():
            if any((pid, horizon) not in self.evaluated for horizon in pred.get("horizons", [])):
                self._pending_ids.add(pid)
        self.new_predictions = 0
        self.new_evaluations = 0
        self._evaluate_pending()

    def _make_prediction(self, row: dict, bucket_ms: int) -> dict:
        score = score_snapshot(row["features"], self.history, row["stale_trade_feed"])
        return {
            "prediction_id": f"{row['symbol']}-{bucket_ms}",
            "symbol": row["symbol"],
            "anchor_ms": bucket_ms,
            "t_ms": row["t_ms"],
            "mid": row["mid"],
            "microprice": row["microprice"],
            "feature_names": list(FEATURE_NAMES),
            "feature_vector": list(row["features"]),
            "features": dict(zip(FEATURE_NAMES, row["features"])),
            "rolling_n": score["rolling_stats"]["n"],
            "rolling_stats": score["rolling_stats"],
            "z_scores": score["z_scores"],
            "candidates": score["candidates"],
            "direction_weights": dict(DIRECTION_WEIGHTS),
            "direction_skew": score["direction_skew"],
            "direction": score["direction"],
            "risk_z": score["risk_z"],
            "risk_score": score["risk_score"],
            "risk_percentile": score["risk_percentile"],
            "regime_lamp": score["regime_lamp"],
            "avoid_lamp": score["avoid_lamp"],
            "stale_trade_feed": row["stale_trade_feed"],
            "alerts": row["alerts"],
            "range_baseline_bps": score["range_baseline_bps"],
            "horizons": list(self.horizons),
        }

    def _evaluate_pending(self) -> list[dict]:
        created = []
        for pid in list(self._pending_ids):
            pred = self.predictions[pid]
            pred_t = int(pred["t_ms"])
            pred_horizons = pred.get("horizons", [])
            for horizon in pred_horizons:
                if (pid, horizon) in self.evaluated:
                    continue
                due_ms = pred_t + HORIZON_SECONDS[horizon] * 1000
                idx = bisect.bisect_left(self.ser_t, due_ms)
                if idx >= len(self.ser_t):
                    continue
                end_t = self.ser_t[idx]
                end_mid = self.ser_mid[idx]
                start_idx = bisect.bisect_right(self.ser_t, pred_t)
                path_mids = self.ser_mid[start_idx:idx + 1]
                if not path_mids:
                    path_mids = [end_mid]
                ev = evaluate_prediction(pred, horizon, due_ms, end_t, end_mid, path_mids)
                _append_jsonl(self.evaluations_path, ev)
                key = (pid, horizon)
                self.evaluated.add(key)
                self.evaluation_records[key] = ev
                self.new_evaluations += 1
                created.append(ev)
            if all((pid, horizon) in self.evaluated for horizon in pred_horizons):
                self._pending_ids.discard(pid)
        return created

    def feed(self, snapshot: dict) -> dict:
        row = extract_snapshot(snapshot)
        record = {
            "t_ms": row["t_ms"],
            "symbol": row["symbol"],
            "mid": row["mid"],
            "microprice": row["microprice"],
            "features": row["features"],
        }
        _append_jsonl(self.snapshots_path, record)
        self.snapshot_rows.append(record)
        self.ser_t.append(row["t_ms"])
        self.ser_mid.append(row["mid"])
        self.history.append(row["features"])
        if len(self.history) > self.feature_window:
            self.history = self.history[-self.feature_window:]

        evaluations = self._evaluate_pending()
        predictions = []
        bucket_ms = (row["t_ms"] // PREDICTION_PERIOD_MS) * PREDICTION_PERIOD_MS
        if row["t_ms"] > 0 and bucket_ms not in self.predicted_buckets:
            pred = self._make_prediction(row, bucket_ms)
            _append_jsonl(self.predictions_path, pred)
            self.predictions[pred["prediction_id"]] = pred
            self.predicted_buckets.add(bucket_ms)
            self._pending_ids.add(pred["prediction_id"])
            self.new_predictions += 1
            predictions.append(pred)
        return {"predictions": predictions, "evaluations": evaluations}

    def summary(self) -> dict:
        pending_predictions = len(self._pending_ids)
        pending_horizons = 0
        for pid in self._pending_ids:
            pred = self.predictions[pid]
            for horizon in pred.get("horizons", []):
                if (pid, horizon) not in self.evaluated:
                    pending_horizons += 1
        return {
            "predictions": len(self.predictions),
            "evaluations": len(self.evaluated),
            "pending_predictions": pending_predictions,
            "pending_horizon_evals": pending_horizons,
            "snapshots": len(self.snapshot_rows),
        }

    def evaluated_records(self) -> dict[tuple[str, str], dict]:
        return dict(self.evaluation_records)


def load_token() -> str:
    """Read the WS token without logging or persisting it."""
    env_token = os.environ.get(TOKEN_ENV, "").strip()
    if env_token:
        return env_token
    result = subprocess.run(
        ["ssh", "-o", "BatchMode=yes", TOKEN_HOST, "cat", TOKEN_PATH],
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode != 0:
        raise RuntimeError(f"cannot read WS token from {TOKEN_HOST}:{TOKEN_PATH} (ssh exit {result.returncode})")
    token = result.stdout.strip()
    if not token:
        raise RuntimeError(f"empty WS token from {TOKEN_HOST}:{TOKEN_PATH}")
    return token


def _connect(token: str):
    try:
        from websockets.sync.client import connect
    except ImportError as exc:
        raise RuntimeError("python websockets package is required for live mode") from exc
    return connect(WS_URL, additional_headers={"Authorization": f"Bearer {token}"}, open_timeout=10)


def _redact(text: str, token: str) -> str:
    if token:
        return text.replace(token, "***")
    return text


def _synthetic_snapshot(i: int, t_ms: int, future_shift: float = 0.0) -> dict:
    price = 100000.0 + 40.0 * math.sin(i / 17.0) + 0.05 * i + future_shift
    wave = math.sin(i / 11.0)
    wave2 = math.cos(i / 23.0)
    mid = price

    def window(ret: float, range_mul: float, er: float, ofi: float, large: float) -> dict:
        return {
            "trades": 10.0 + abs(wave) * 20.0,
            "volume_btc": 0.5 + abs(wave) * 0.3,
            "volume_usd": (0.5 + abs(wave) * 0.3) * mid,
            "buy_btc": 0.25,
            "sell_btc": 0.25,
            "ofi": ofi,
            "large_buy_btc": max(large, 0.0) * 0.2,
            "large_sell_btc": max(-large, 0.0) * 0.2,
            "large_imbalance": large,
            "ret_bps": ret,
            "mid_ret_bps": ret,
            "range_bps": (2.0 + abs(ret) * 0.5) * range_mul,
            "path_bps": (2.5 + abs(ret) * 0.5) * range_mul,
            "er": er,
            "grid_fills": 1.0 + abs(wave) * 3.0,
            "grid_net_drift": 0.4 * wave2,
            "grid_purity": 0.5 + 0.2 * wave,
            "trades_per_sec": 3.0 + abs(wave),
        }

    spread = 0.5 + 0.1 * abs(wave2)
    bid = mid - spread / 2.0
    ask = mid + spread / 2.0
    microprice = mid + 0.3 * wave
    depth_wave = 1.0 + 0.15 * wave2
    return {
        "type": "snapshot",
        "server_ms": t_ms,
        "server_utc": "2026-01-01T00:00:00Z",
        "symbol": "BTCUSDT",
        "tick_age_ms": 120,
        "last_trade": {"price": mid, "size": 0.01, "side": "buy" if wave >= 0 else "sell"},
        "book": {
            "bid": bid,
            "ask": ask,
            "mid": mid,
            "microprice": microprice,
            "microprice_bias_bps": (microprice - mid) / mid * 10000.0,
            "spread_bps": (ask - bid) / mid * 10000.0,
            "imbalance_5": 0.5 * wave,
            "imbalance_10": 0.4 * wave,
            "imbalance_20": 0.3 * wave,
            "bid_usd_5": 1_000_000.0 * depth_wave,
            "ask_usd_5": 980_000.0 * depth_wave,
            "bid_usd_10": 2_000_000.0 * depth_wave,
            "ask_usd_10": 1_950_000.0 * depth_wave,
            "bid_usd_20": 3_000_000.0 * depth_wave,
            "ask_usd_20": 2_900_000.0 * depth_wave,
        },
        "windows": {
            "1s": window(4.0 * wave, 0.5, 0.5 + 0.2 * wave, 0.4 * wave, 0.3 * wave2),
            "5s": window(4.0 * wave, 1.0, 0.5 + 0.2 * wave2, 0.5 * wave, 0.4 * wave2),
            "15s": window(6.0 * wave2, 1.5, 0.45 + 0.25 * wave, 0.4 * wave2, 0.3 * wave),
            "60s": window(8.0 * wave, 2.0, 0.4 + 0.2 * wave2, 0.3 * wave, 0.2 * wave2),
        },
        "grid": {"step_pct": 0.15, "p0": mid, "anchor_lvl": 0},
        "alerts": {
            "move_5s_30bps": False,
            "move_15s_60bps": False,
            "move_60s_100bps": False,
            "ofi_5s_extreme": False,
            "large_trade_imbalance_5s": False,
            "book_imbalance_5lvl": False,
            "stale_trade_feed": False,
        },
    }


def self_check() -> dict:
    """Synthetic/truncation checks proving predictions use no future data."""
    import tempfile

    base = (1_700_000_040_000 // PREDICTION_PERIOD_MS) * PREDICTION_PERIOD_MS
    total = 760
    snapshots = [_synthetic_snapshot(i, base + i * 500) for i in range(total)]
    cut_idx = 240
    cut_t = snapshots[cut_idx]["server_ms"]

    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        prefix_dir = root / "prefix"
        full_dir = root / "full"
        shorter_dir = root / "shorter"
        perturbed_dir = root / "perturbed"

        prefix = ForwardRunner(prefix_dir, DEFAULT_HORIZONS)
        for snap in snapshots[:cut_idx + 1]:
            prefix.feed(snap)

        full = ForwardRunner(full_dir, DEFAULT_HORIZONS)
        for snap in snapshots:
            full.feed(snap)

        shorter = ForwardRunner(shorter_dir, DEFAULT_HORIZONS)
        for snap in snapshots[:610]:  # just past the first 5m due
            shorter.feed(snap)

        perturbed = ForwardRunner(perturbed_dir, DEFAULT_HORIZONS)
        for i, snap in enumerate(snapshots):
            if i <= cut_idx:
                perturbed.feed(snap)
            else:
                shifted = _synthetic_snapshot(i, snap["server_ms"], future_shift=50000.0)
                perturbed.feed(shifted)

        prefix_preds = {pid: pred for pid, pred in prefix.predictions.items() if pred["t_ms"] <= cut_t}
        if len(prefix_preds) < 2:
            raise AssertionError("self-check expected at least two predictions before cutoff")
        for pid, pred in prefix_preds.items():
            if full.predictions.get(pid) != pred:
                raise AssertionError(f"full future changed prediction {pid}")
            if perturbed.predictions.get(pid) != pred:
                raise AssertionError(f"perturbed future changed prediction {pid}")

        if prefix.evaluated:
            raise AssertionError("truncated prefix should have only pending predictions")

        checked_evals = 0
        for key, ev in shorter.evaluated_records().items():
            if key not in full.evaluated:
                raise AssertionError(f"short run evaluation missing in full run: {key}")
            if full.evaluated_records()[key] != ev:
                raise AssertionError(f"later snapshots changed evaluation {key}")
            pred = full.predictions[ev["prediction_id"]]
            if ev["evaluated_t_ms"] < ev["due_ms"]:
                raise AssertionError("evaluation happened before due time")
            if ev["due_ms"] != pred["t_ms"] + HORIZON_SECONDS[ev["horizon"]] * 1000:
                raise AssertionError("evaluation due time mismatch")
            checked_evals += 1
        if checked_evals == 0:
            raise AssertionError("self-check expected at least one due evaluation")

        # Restart must rebuild pending predictions without duplicating work.
        restarted = ForwardRunner(full_dir, DEFAULT_HORIZONS)
        if restarted.predictions != full.predictions:
            raise AssertionError("restart changed stored predictions")
        if len(restarted.evaluated) != len(full.evaluated):
            raise AssertionError("restart duplicated or lost evaluations")
        if restarted.summary()["snapshots"] != total:
            raise AssertionError("restart snapshot count mismatch")

        return {
            "ok": True,
            "prefix_predictions": len(prefix_preds),
            "full_predictions": len(full.predictions),
            "checked_evaluations": checked_evals,
            "full_summary": full.summary(),
        }


def parse_horizons(raw: str) -> tuple[str, ...]:
    items = [item.strip() for item in raw.split(",") if item.strip()]
    if not items:
        raise ValueError("at least one horizon is required")
    seen = []
    for item in items:
        if item not in HORIZON_SECONDS:
            raise ValueError(f"unknown horizon {item!r}; expected one of {sorted(HORIZON_SECONDS)}")
        if item not in seen:
            seen.append(item)
    return tuple(seen)


def _print_event(event: str, payload: dict) -> None:
    print(json.dumps({"event": event, **payload}, ensure_ascii=True), flush=True)


def run_live(args: argparse.Namespace) -> int:
    horizons = parse_horizons(args.horizons)
    token = load_token()
    runner = ForwardRunner(args.out_dir, horizons)
    _print_event("start", {"out_dir": str(args.out_dir), "horizons": list(horizons), **runner.summary()})
    started = time.monotonic()
    run_predictions = 0
    stop_requested = False

    def _handle_signal(_signum: int, _frame: object) -> None:
        nonlocal stop_requested
        stop_requested = True

    signal.signal(signal.SIGINT, _handle_signal)
    signal.signal(signal.SIGTERM, _handle_signal)

    def should_stop() -> bool:
        if stop_requested:
            return True
        if args.duration and time.monotonic() - started >= args.duration:
            return True
        return bool(args.max_predictions and run_predictions >= args.max_predictions)

    try:
        while not should_stop():
            try:
                with _connect(token) as connection:
                    while not should_stop():
                        try:
                            raw = connection.recv(timeout=1.0)
                        except TimeoutError:
                            continue
                        message = json.loads(raw)
                        msg_type = message.get("type")
                        if msg_type == "snapshot":
                            result = runner.feed(message)
                            for pred in result["predictions"]:
                                run_predictions += 1
                                _print_event(
                                    "prediction",
                                    {
                                        "prediction_id": pred["prediction_id"],
                                        "t_ms": pred["t_ms"],
                                        "mid": pred["mid"],
                                        "microprice": pred["microprice"],
                                        "direction": pred["direction"],
                                        "direction_skew": round(pred["direction_skew"], 6),
                                        "risk_score": round(pred["risk_score"], 6),
                                        "regime_lamp": pred["regime_lamp"],
                                        "avoid_lamp": pred["avoid_lamp"],
                                    },
                                )
                            for ev in result["evaluations"]:
                                _print_event(
                                    "evaluation",
                                    {
                                        "prediction_id": ev["prediction_id"],
                                        "horizon": ev["horizon"],
                                        "future_ret_bps": round(ev["future_ret_bps"], 6),
                                        "direction_hit": ev["direction_hit"],
                                    },
                                )
                        elif msg_type == "error":
                            raise RuntimeError(f"WS error: {message}")
            except (KeyboardInterrupt, SystemExit):
                break
            except Exception as exc:  # reconnect on transient feed errors
                if should_stop():
                    break
                message = _redact(str(exc), token)
                _print_event("reconnect", {"error_type": type(exc).__name__, "error": message})
                deadline = time.monotonic() + 1.0
                while time.monotonic() < deadline and not should_stop():
                    time.sleep(0.05)
    except KeyboardInterrupt:
        pass
    _print_event("summary", runner.summary())
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Causal WS forward prediction and maturity scoring")
    parser.add_argument("--out-dir", default="research/regime_lab/ws_live/data")
    parser.add_argument("--duration", type=float, default=0.0, help="seconds to run; 0 means run continuously")
    parser.add_argument("--max-predictions", type=int, default=0, help="stop after N new predictions; 0 means no limit")
    parser.add_argument("--horizons", default=",".join(DEFAULT_HORIZONS), help="comma list from 5m,15m,1h")
    parser.add_argument("--self-check", action="store_true", help="run synthetic truncation/no-future check")
    args = parser.parse_args(argv)
    if args.self_check:
        result = self_check()
        print(json.dumps(result, ensure_ascii=True))
        return 0
    return run_live(args)


if __name__ == "__main__":
    sys.exit(main())
