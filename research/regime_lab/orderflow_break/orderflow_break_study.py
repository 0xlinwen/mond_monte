#!/usr/bin/env python3
"""Tick-aggregated orderflow/range features vs future range breakout.

Minimal executable slice: reads only the existing
`research/regime_lab/out/tick_grid_minute_bars.csv`, which was aggregated from
tick trades. No order-book snapshot or imbalance data is used yet.

All range boundaries and features at minute t use only bars <= t. Future labels
use bars t+1..t+H. Per venue, data is split 70/30 by time; train labels are
purged so their future window never crosses the split, and all bucket
thresholds are fitted on the train segment only.
"""
from __future__ import annotations

import json
import sys
from pathlib import Path

import numpy as np
import pandas as pd

ROOT = Path(__file__).resolve().parent
REGIME_LAB = ROOT.parent
INPUT = REGIME_LAB / "out" / "tick_grid_minute_bars.csv"
OUT = ROOT / "out"

VENUES = ("okx", "hyperliquid")
WINDOWS = (30, 60)
HORIZONS = (15, 60)
TRAIN_FRAC = 0.70
GRID_STEP_TAG = "015"

FEATURE_COLS = [
    "range_width_pct",
    "range_position",
    "dist_upper_bps",
    "dist_lower_bps",
    "trades_per_min",
    "volume_per_min",
    "imbalance_w",
    "trades_5_ratio",
    "volume_5_ratio",
    "imbalance_5",
    "grid_fills",
    "grid_purity",
    "grid_fills_per_1k_trades",
]

FEATURE_DESCRIPTIONS = {
    "range_width_pct": "past-W high/low range width / close * 100",
    "range_position": "(close - range_lower) / (range_upper - range_lower)",
    "dist_upper_bps": "(range_upper / close - 1) * 1e4",
    "dist_lower_bps": "(1 - range_lower / close) * 1e4",
    "trades_per_min": "mean trades per minute over past W",
    "volume_per_min": "mean volume per minute over past W",
    "imbalance_w": "(buy_volume - sell_volume) / volume over past W",
    "trades_5_ratio": "mean trades/min in last 5m / mean trades/min over past W",
    "volume_5_ratio": "mean volume/min in last 5m / mean volume/min over past W",
    "imbalance_5": "(buy_volume - sell_volume) / volume over last 5m",
    "grid_fills": "sum(up_015 + down_015) over past W",
    "grid_purity": "1 - |up_015 - down_015| / (up_015 + down_015) over past W; 1.0 when fills == 0",
    "grid_fills_per_1k_trades": "grid_fills / sum(trades) * 1000 over past W",
}


def fmt_minute(minute: int) -> str:
    return pd.Timestamp(int(minute), unit="m", tz="UTC").strftime("%Y-%m-%d %H:%M")


def _rolling_hl_features(df: pd.DataFrame, window: int) -> pd.DataFrame:
    def roll(s: pd.Series) -> pd.Series:
        return s.rolling(window, min_periods=window)

    high = roll(df["high"]).max()
    low = roll(df["low"]).min()
    close = df["close"]
    trades_sum = roll(df["trades"]).sum()
    volume_sum = roll(df["volume"]).sum()
    buy_sum = roll(df["buy_volume"]).sum()
    sell_sum = roll(df["sell_volume"]).sum()
    up_sum = roll(df[f"up_{GRID_STEP_TAG}"]).sum()
    down_sum = roll(df[f"down_{GRID_STEP_TAG}"]).sum()
    fills = up_sum + down_sum

    trades_5 = df["trades"].rolling(5, min_periods=5).mean()
    volume_5 = df["volume"].rolling(5, min_periods=5).mean()
    buy_5 = df["buy_volume"].rolling(5, min_periods=5).sum()
    sell_5 = df["sell_volume"].rolling(5, min_periods=5).sum()
    volume_5_sum = df["volume"].rolling(5, min_periods=5).sum()

    trades_per_min = trades_sum / window
    volume_per_min = volume_sum / window
    out = pd.DataFrame(index=df.index)
    out["range_upper"] = high
    out["range_lower"] = low
    width = high - low
    out["range_width_pct"] = width / close * 100.0
    out["range_position"] = (close - low) / width.replace(0.0, np.nan)
    out["dist_upper_bps"] = (high / close - 1.0) * 1e4
    out["dist_lower_bps"] = (1.0 - low / close) * 1e4
    out["trades_per_min"] = trades_per_min
    out["volume_per_min"] = volume_per_min
    out["imbalance_w"] = (buy_sum - sell_sum) / volume_sum.replace(0.0, np.nan)
    out["trades_5_ratio"] = trades_5 / trades_per_min.replace(0.0, np.nan)
    out["volume_5_ratio"] = volume_5 / volume_per_min.replace(0.0, np.nan)
    out["imbalance_5"] = (buy_5 - sell_5) / volume_5_sum.replace(0.0, np.nan)
    out["grid_fills"] = fills
    # No crossings means no one-sided grid drift; define purity=1.0 instead of NaN
    # so low-activity rows stay in the sample instead of being silently dropped.
    purity = 1.0 - (up_sum - down_sum).abs() / fills.where(fills > 0.0)
    out["grid_purity"] = purity.where(fills > 0.0, 1.0)
    out["grid_fills_per_1k_trades"] = fills / trades_sum.replace(0.0, np.nan) * 1000.0
    valid = high.notna() & low.notna() & close.notna() & (width > 0.0)
    out.loc[~valid, FEATURE_COLS] = np.nan
    return out


def build_features(bars: pd.DataFrame, venue: str, windows=WINDOWS, horizons=HORIZONS) -> tuple[pd.DataFrame, dict]:
    """Build causal features at each minute t for one venue."""
    sub = bars[bars["venue"] == venue].copy()
    if sub.empty:
        raise ValueError(f"no minute bars for venue {venue}")
    sub["minute"] = sub["minute"].astype(int)
    if sub["minute"].duplicated().any():
        raise ValueError(f"duplicate minute bars for venue {venue}")
    start = int(sub["minute"].min())
    end = int(sub["minute"].max())
    full_idx = pd.RangeIndex(start, end + 1, name="minute")
    df = sub.set_index("minute").reindex(full_idx)
    df["t_idx"] = np.arange(len(df), dtype=int)
    df["close"] = df["close"].astype(float)
    split_idx = int(len(df) * TRAIN_FRAC)
    split_minute = start + split_idx
    meta = {
        "venue": venue,
        "minute_rows": int(len(sub)),
        "minute_start": start,
        "minute_end": end,
        "minute_start_utc": fmt_minute(start),
        "minute_end_utc": fmt_minute(end),
        "grid_minutes": int(len(df)),
        "missing_minutes": int(len(df) - len(sub)),
        "split_idx": split_idx,
        "split_minute": split_minute,
        "split_utc": fmt_minute(split_minute),
    }

    frames = []
    for window in windows:
        feat = _rolling_hl_features(df, window)
        frame = pd.DataFrame({
            "venue": venue,
            "minute": df.index.to_numpy(),
            "timestamp_utc": [fmt_minute(m) for m in df.index],
            "t_idx": df["t_idx"].to_numpy(),
            "window_min": window,
            "close": df["close"].to_numpy(),
            "range_upper": feat["range_upper"].to_numpy(),
            "range_lower": feat["range_lower"].to_numpy(),
        })
        for col in FEATURE_COLS:
            frame[col] = feat[col].to_numpy()
        feature_valid = feat[FEATURE_COLS].notna().all(axis=1).to_numpy()
        upper = feat["range_upper"].to_numpy()
        lower = feat["range_lower"].to_numpy()

        for horizon in horizons:
            # rolling(H).max().shift(-H) at t equals max(s[t+1..t+H]); NaN if the window is incomplete.
            fut_close_max = df["close"].rolling(horizon, min_periods=horizon).max().shift(-horizon).to_numpy()
            fut_close_min = df["close"].rolling(horizon, min_periods=horizon).min().shift(-horizon).to_numpy()
            fut_high_max = df["high"].rolling(horizon, min_periods=horizon).max().shift(-horizon).to_numpy()
            fut_low_min = df["low"].rolling(horizon, min_periods=horizon).min().shift(-horizon).to_numpy()
            label_valid = feature_valid & np.isfinite(fut_close_max) & np.isfinite(fut_close_min)
            brk_up = (fut_close_max > upper) & label_valid
            brk_down = (fut_close_min < lower) & label_valid
            brk = np.where(label_valid, (brk_up | brk_down).astype(float), np.nan)
            touch = np.where(
                label_valid,
                ((fut_high_max >= upper) | (fut_low_min <= lower)).astype(float),
                np.nan,
            )
            t_idx = df["t_idx"].to_numpy()
            is_train = label_valid & (t_idx + horizon < split_idx)
            is_test = label_valid & (t_idx >= split_idx)
            segment = np.where(is_train, "train", np.where(is_test, "test", "excluded"))
            frame[f"brk_{horizon}m"] = brk
            frame[f"brk_up_{horizon}m"] = np.where(label_valid, brk_up.astype(float), np.nan)
            frame[f"brk_down_{horizon}m"] = np.where(label_valid, brk_down.astype(float), np.nan)
            frame[f"touch_{horizon}m"] = touch
            frame[f"segment_{horizon}m"] = segment
        frames.append(frame)
    return pd.concat(frames, ignore_index=True), meta


def auc_score(pos: np.ndarray, neg: np.ndarray) -> float:
    """Mann-Whitney AUC: P(feature_breakout > feature_contained)."""
    n_pos = len(pos)
    n_neg = len(neg)
    if n_pos == 0 or n_neg == 0:
        return float("nan")
    combined = np.concatenate([pos, neg])
    ranks = pd.Series(combined).rank(method="average").to_numpy()
    return float((ranks[:n_pos].sum() - n_pos * (n_pos + 1) / 2.0) / (n_pos * n_neg))


def summarize_features(features: pd.DataFrame) -> pd.DataFrame:
    rows = []
    for venue in VENUES:
        for window in WINDOWS:
            for horizon in HORIZONS:
                base = features[
                    (features["venue"] == venue)
                    & (features["window_min"] == window)
                ]
                for split in ("train", "test"):
                    sub = base[base[f"segment_{horizon}m"] == split].dropna(
                        subset=[f"brk_{horizon}m"]
                    )
                    b = sub[sub[f"brk_{horizon}m"] == 1.0]
                    c = sub[sub[f"brk_{horizon}m"] == 0.0]
                    for col in FEATURE_COLS:
                        xb = b[col].dropna().to_numpy(dtype=float)
                        xc = c[col].dropna().to_numpy(dtype=float)
                        mb = float(np.mean(xb)) if len(xb) else float("nan")
                        mc = float(np.mean(xc)) if len(xc) else float("nan")
                        rows.append({
                            "venue": venue,
                            "window_min": window,
                            "horizon_min": horizon,
                            "segment": split,
                            "feature": col,
                            "n_break": int(len(xb)),
                            "n_contain": int(len(xc)),
                            "n_zero_fills": int((sub["grid_fills"] == 0.0).sum()),
                            "break_rate": float(len(xb) / len(sub)) if len(sub) else float("nan"),
                            "mean_break": mb,
                            "mean_contain": mc,
                            "diff_mean": mb - mc if np.isfinite(mb) and np.isfinite(mc) else float("nan"),
                            "median_break": float(np.median(xb)) if len(xb) else float("nan"),
                            "median_contain": float(np.median(xc)) if len(xc) else float("nan"),
                            "auc": auc_score(xb, xc),
                        })
    return pd.DataFrame(rows)


def threshold_table(features: pd.DataFrame) -> pd.DataFrame:
    """Train-only tertile thresholds applied to the test segment."""
    rows = []
    for venue in VENUES:
        for window in WINDOWS:
            for horizon in HORIZONS:
                base = features[
                    (features["venue"] == venue)
                    & (features["window_min"] == window)
                ]
                train = base[base[f"segment_{horizon}m"] == "train"].dropna(
                    subset=[f"brk_{horizon}m"]
                )
                test = base[base[f"segment_{horizon}m"] == "test"].dropna(
                    subset=[f"brk_{horizon}m"]
                )
                for col in FEATURE_COLS:
                    tr_col = train[col].dropna()
                    te_col = test[col].dropna()
                    q_low, q_high = tr_col.quantile(1.0 / 3.0), tr_col.quantile(2.0 / 3.0)
                    low = test[test[col].notna() & (test[col] <= q_low)]
                    high = test[test[col].notna() & (test[col] >= q_high)]
                    rows.append({
                        "venue": venue,
                        "window_min": window,
                        "horizon_min": horizon,
                        "feature": col,
                        "train_q33": float(q_low),
                        "train_q67": float(q_high),
                        "test_low_n": int(len(low)),
                        "test_low_break_rate": float(low[f"brk_{horizon}m"].mean()) if len(low) else float("nan"),
                        "test_high_n": int(len(high)),
                        "test_high_break_rate": float(high[f"brk_{horizon}m"].mean()) if len(high) else float("nan"),
                        "high_minus_low_break_rate": (
                            float(high[f"brk_{horizon}m"].mean() - low[f"brk_{horizon}m"].mean())
                            if len(low) and len(high) else float("nan")
                        ),
                    })
    return pd.DataFrame(rows)


def _svg_scale(v: float, lo: float, hi: float, y0: float, y1: float) -> float:
    if hi <= lo:
        return (y0 + y1) / 2.0
    return y0 + (y1 - y0) * (hi - v) / (hi - lo)


def svg_price_panel(features: pd.DataFrame, meta: dict, window: int, horizon: int, max_points: int = 360) -> str:
    sub = features[
        (features["venue"] == meta["venue"]) & (features["window_min"] == window)
    ].copy()
    test = sub[sub[f"segment_{horizon}m"] == "test"].reset_index(drop=True).head(max_points)
    width, height = 1100, 380
    left, right, top, bottom = 72, 20, 34, 42
    pw, ph = width - left - right, height - top - bottom
    closes = test["close"]
    y_all = np.concatenate([
        closes.to_numpy(dtype=float),
        test["range_upper"].to_numpy(dtype=float),
        test["range_lower"].to_numpy(dtype=float),
    ])
    lo, hi = float(np.nanmin(y_all)), float(np.nanmax(y_all))
    pad = (hi - lo) * 0.05 or 1.0
    lo, hi = lo - pad, hi + pad
    m = len(test)
    if m == 0:
        return f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}"/>'

    def x(i: int) -> float:
        return left + pw * i / max(m - 1, 1)

    def y(v: float) -> float:
        return _svg_scale(v, lo, hi, top, top + ph)

    parts = [
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">',
        f'<rect width="{width}" height="{height}" fill="white"/>',
        f'<text x="{left}" y="22" font-family="sans-serif" font-size="14">{meta["venue"]} test slice, W={window}m range, future {horizon}m close-breakout markers</text>',
    ]
    for frac in (0.0, 0.25, 0.5, 0.75, 1.0):
        v = lo + (hi - lo) * frac
        yy = y(v)
        parts.append(f'<line x1="{left}" y1="{yy:.1f}" x2="{width-right}" y2="{yy:.1f}" stroke="#e5e5e5"/>')
        parts.append(f'<text x="8" y="{yy+4:.1f}" font-family="sans-serif" font-size="10" fill="#555">{v:.1f}</text>')
    close_pts = " ".join(f"{x(i):.1f},{y(v):.1f}" for i, v in enumerate(closes))
    upper_pts = " ".join(f"{x(i):.1f},{y(v):.1f}" for i, v in enumerate(test["range_upper"]))
    lower_pts = " ".join(f"{x(i):.1f},{y(v):.1f}" for i, v in enumerate(test["range_lower"]))
    parts.append(f'<polyline points="{upper_pts}" fill="none" stroke="#1f77b4" stroke-width="1.2" stroke-dasharray="5,4"/>')
    parts.append(f'<polyline points="{lower_pts}" fill="none" stroke="#1f77b4" stroke-width="1.2" stroke-dasharray="5,4"/>')
    parts.append(f'<polyline points="{close_pts}" fill="none" stroke="#222" stroke-width="1.2"/>')
    b = test[test[f"brk_{horizon}m"] == 1.0]
    c = test[test[f"brk_{horizon}m"] == 0.0]
    for _, row in c.iterrows():
        i = int(row["t_idx"] - test["t_idx"].iloc[0])
        parts.append(f'<circle cx="{x(i):.1f}" cy="{y(row["close"]):.1f}" r="1.4" fill="#999"/>')
    for _, row in b.iterrows():
        i = int(row["t_idx"] - test["t_idx"].iloc[0])
        parts.append(f'<circle cx="{x(i):.1f}" cy="{y(row["close"]):.1f}" r="2.2" fill="#d62728"/>')
    lx = left + 10
    for label, color, dash in [("close", "#222", ""), (f"W={window}m upper/lower", "#1f77b4", "5,4"), (f"future {horizon}m breakout", "#d62728", ""), ("contained", "#999", "")]:
        da = f' stroke-dasharray="{dash}"' if dash else ""
        parts.append(f'<line x1="{lx}" y1="31" x2="{lx+18}" y2="31" stroke="{color}" stroke-width="2"{da}/>')
        parts.append(f'<text x="{lx+22}" y="35" font-family="sans-serif" font-size="10">{label}</text>')
        lx += 230
    parts.append(f'<text x="{left}" y="{height-12}" font-family="sans-serif" font-size="10" fill="#555">{test["timestamp_utc"].iloc[0]}Z -> {test["timestamp_utc"].iloc[-1]}Z (n={m})</text>')
    parts.append("</svg>")
    return "\n".join(parts)


def svg_auc_panel(summary: pd.DataFrame, venue: str, window: int, horizon: int) -> str:
    sub = summary[
        (summary["venue"] == venue)
        & (summary["window_min"] == window)
        & (summary["horizon_min"] == horizon)
        & (summary["segment"] == "test")
    ].set_index("feature")
    features = [f for f in FEATURE_COLS if f in sub.index]
    width = 900
    row_h = 24
    height = 70 + row_h * len(features) + 20
    left, right, top = 210, 30, 42
    pw = width - left - right
    parts = [
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">',
        f'<rect width="{width}" height="{height}" fill="white"/>',
        f'<text x="16" y="24" font-family="sans-serif" font-size="14">{venue} test AUC (P(feature higher in breakout vs contained)), W={window}m, future {horizon}m</text>',
    ]
    x05 = left + pw * 0.5

    def xv(auc: float) -> float:
        return left + pw * max(0.0, min(1.0, auc))

    parts.append(f'<line x1="{left}" y1="{top-8}" x2="{left}" y2="{top+row_h*len(features)}" stroke="#ccc"/>')
    parts.append(f'<line x1="{x05:.1f}" y1="{top-8}" x2="{x05:.1f}" y2="{top+row_h*len(features)}" stroke="#888" stroke-dasharray="4,4"/>')
    parts.append(f'<text x="{x05:.1f}" y="{top-12}" font-family="sans-serif" font-size="10" text-anchor="middle" fill="#555">0.5</text>')
    for j, feat in enumerate(features):
        auc = float(sub.loc[feat, "auc"])
        yy = top + j * row_h
        parts.append(f'<text x="{left-8}" y="{yy+15}" font-family="sans-serif" font-size="10" text-anchor="end">{feat}</text>')
        if np.isfinite(auc):
            x_end = xv(auc)
            x_start = min(x05, x_end)
            w = abs(x_end - x05)
            color = "#d62728" if auc >= 0.5 else "#1f77b4"
            parts.append(f'<rect x="{x_start:.1f}" y="{yy+5}" width="{max(w, 1.0):.1f}" height="12" fill="{color}" opacity="0.8"/>')
            tx = max(x_end + 4, x05 + 4) if auc >= 0.5 else min(x_end - 4, x05 - 4)
            anchor = "start" if auc >= 0.5 else "end"
            parts.append(f'<text x="{tx:.1f}" y="{yy+15}" font-family="sans-serif" font-size="10" text-anchor="{anchor}">{auc:.3f}</text>')
    parts.append("</svg>")
    return "\n".join(parts)


def fmt(v, digits: int = 3) -> str:
    if v is None or not np.isfinite(v):
        return "n/a"
    return f"{v:.{digits}f}"


def pct(v) -> str:
    if v is None or not np.isfinite(v):
        return "n/a"
    return f"{v * 100:.1f}%"


def write_report(meta: dict, features: pd.DataFrame, summary: pd.DataFrame, thresholds: pd.DataFrame) -> None:
    lines: list[str] = []
    a = lines.append
    a("# 逐笔高频活动能否预警区间破位（最小切片）")
    a("")
    a("脚本：`research/regime_lab/orderflow_break/orderflow_break_study.py`（可重跑；输出本报告、CSV、JSON 与 SVG 示例图）。")
    a("")
    a("## 数据边界与局限（先说明）")
    a("")
    a("- 输入只用现有 `research/regime_lab/out/tick_grid_minute_bars.csv` 的真实逐笔聚合 1m 桶（venue/minute/OHLC/volume/trades/buy_volume/sell_volume/up/down 穿格计数）。")
    a("- **盘口快照与盘口不平衡尚未接入，留待后续**；本轮所谓“不平衡”只是逐笔主动买/卖成交量差（`buy_volume - sell_volume`），不是订单簿挂单不平衡。")
    a("- 不重写 Avro 解码、不重新扫描原始逐笔；数据覆盖约 3 天的 BTC 行情，结论是描述性样本外统计，不构成可直接上线的参数。")
    a("")
    a("| venue | 1m 行数 | 起（UTC） | 止（UTC） | 完整分钟轴 | 缺失分钟 | 70/30 切分点（UTC） |")
    a("| --- | ---: | --- | --- | ---: | ---: | --- |")
    for venue in VENUES:
        m = meta[venue]
        a(f"| {venue} | {m['minute_rows']} | {m['minute_start_utc']} | {m['minute_end_utc']} | {m['grid_minutes']} | {m['missing_minutes']} | {m['split_utc']} |")
    a("")
    a("## 定义（无未来函数）")
    a("")
    a("- 区间：对窗口 `W=30/60m`，`range_upper = max(high[t-W+1..t])`、`range_lower = min(low[t-W+1..t])`；只用 t 及之前的分钟桶，缺失分钟不填充。")
    a("- 未来标签：只用 `t+1..t+H`（`H=15/60m`），要求窗口内分钟完整。`brk` = 任一未来分钟 `close > range_upper` 或 `close < range_lower`（收盘破位）；`contain` = 未来 H 分钟收盘全部落在 `[range_lower, range_upper]` 内。`touch`（影线触及）另存于 CSV。")
    a("- 切分：每个 venue 按完整分钟轴 70/30；训练样本要求 `t + H < split_idx`，测试样本 `t >= split_idx`，跨切分点的标签窗口剔除（purged）。")
    a("- 样本与缺失：只剔除 W 窗口或未来 H 窗口不完整的分钟；`grid_fills == 0` 的行**不会**因 `grid_purity` 被剔除，它们保留在所有特征的样本/均值/AUC/阈值分桶中。无穿格时按约定 `grid_purity = 1.0`（没有单向穿格漂移），并在下表单列零穿格行数。")
    a("- 阈值：所有三分位阈值只在对应 `venue×W×H` 的训练段拟合，再应用到测试段；特征差异表分别给出训练/测试（报告正文展示测试段，完整训练+测试见 CSV）。")
    a("")
    a("### 特征")
    a("")
    a("| 特征 | 定义 |")
    a("| --- | --- |")
    for col in FEATURE_COLS:
        a(f"| `{col}` | {FEATURE_DESCRIPTIONS[col]} |")
    a("")
    a("## 破位 vs 未破位：样本与基线比例")
    a("")
    a("| venue | W | H | 段 | n | 其中零穿格 n | 破位 n | 破位率 | 上破率 | 下破率 | 影线触及率 |")
    a("| --- | ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |")
    for venue in VENUES:
        for window in WINDOWS:
            for horizon in HORIZONS:
                base = features[(features["venue"] == venue) & (features["window_min"] == window)]
                for split in ("train", "test"):
                    sub = base[base[f"segment_{horizon}m"] == split].dropna(subset=[f"brk_{horizon}m"])
                    nb = int(sub[f"brk_{horizon}m"].sum()) if len(sub) else 0
                    up = sub[f"brk_up_{horizon}m"].mean() if len(sub) else float("nan")
                    dn = sub[f"brk_down_{horizon}m"].mean() if len(sub) else float("nan")
                    touch = sub[f"touch_{horizon}m"].mean() if len(sub) else float("nan")
                    rate = nb / len(sub) if len(sub) else float("nan")
                    n_zero = int((sub["grid_fills"] == 0.0).sum()) if len(sub) else 0
                    a(f"| {venue} | {window} | {horizon}m | {split} | {len(sub)} | {n_zero} | {nb} | {pct(rate)} | {pct(up)} | {pct(dn)} | {pct(touch)} |")
    a("")
    a("## 特征差异（测试段，均值与 AUC）")
    a("")
    a("`auc` 为 Mann-Whitney：`P(破位样本特征 > 未破位样本特征)`；0.5 表示无区分度，越偏离 0.5 区分越强。完整训练+测试明细见 `out/orderflow_break_summary.csv`。")
    a("")
    for venue in VENUES:
        for window in WINDOWS:
            for horizon in HORIZONS:
                sub = summary[
                    (summary["venue"] == venue)
                    & (summary["window_min"] == window)
                    & (summary["horizon_min"] == horizon)
                    & (summary["segment"] == "test")
                ].copy()
                if sub.empty:
                    continue
                n_break = int(sub["n_break"].iloc[0])
                n_contain = int(sub["n_contain"].iloc[0])
                rate = sub["break_rate"].iloc[0]
                a(f"### {venue} · W={window}m · H={horizon}m（测试 n_break={n_break} / n_contain={n_contain}，破位率 {pct(rate)}）")
                a("")
                a("| 特征 | 破位均值 | 未破位均值 | 均值差 | AUC |")
                a("| --- | ---: | ---: | ---: | ---: |")
                for _, row in sub.iterrows():
                    a(f"| `{row['feature']}` | {fmt(row['mean_break'])} | {fmt(row['mean_contain'])} | {fmt(row['diff_mean'])} | {fmt(row['auc'])} |")
                a("")
    a("## 训练阈值分桶 → 测试破位率（阈值只用训练段）")
    a("")
    a("下表列出每个 `venue×W×H` 在测试段按训练段 Q33/Q67 分组的破位率，只保留区分度较高（`|AUC-0.5|>=0.05`）的测试特征；完整表见 `out/orderflow_break_thresholds.csv`。")
    a("")
    a("| venue | W | H | 特征 | 训练Q33 | 训练Q67 | 测试低桶n | 测试低桶破位率 | 测试高桶n | 测试高桶破位率 | 高-低 |")
    a("| --- | ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |")
    for venue in VENUES:
        for window in WINDOWS:
            for horizon in HORIZONS:
                ys = summary[
                    (summary["venue"] == venue)
                    & (summary["window_min"] == window)
                    & (summary["horizon_min"] == horizon)
                    & (summary["segment"] == "test")
                ].set_index("feature")
                ts = thresholds[
                    (thresholds["venue"] == venue)
                    & (thresholds["window_min"] == window)
                    & (thresholds["horizon_min"] == horizon)
                ].set_index("feature")
                for col in FEATURE_COLS:
                    auc = float(ys.loc[col, "auc"]) if col in ys.index else float("nan")
                    if not np.isfinite(auc) or abs(auc - 0.5) < 0.05:
                        continue
                    row = ts.loc[col]
                    a(f"| {venue} | {window} | {horizon}m | `{col}` | {fmt(row['train_q33'])} | {fmt(row['train_q67'])} | {int(row['test_low_n'])} | {pct(row['test_low_break_rate'])} | {int(row['test_high_n'])} | {pct(row['test_high_break_rate'])} | {pct(row['high_minus_low_break_rate'])} |")
    a("")
    a("## 结论摘要（按实测表生成）")
    a("")
    test_summary = summary[summary["segment"] == "test"].copy()
    for venue in VENUES:
        a(f"### {venue}")
        a("")
        sub = test_summary[test_summary["venue"] == venue]
        for window in WINDOWS:
            for horizon in HORIZONS:
                g = sub[(sub["window_min"] == window) & (sub["horizon_min"] == horizon)].copy()
                if g.empty:
                    continue
                g["abs_dev"] = (g["auc"] - 0.5).abs()
                top = g.sort_values("abs_dev", ascending=False).head(3)
                top_txt = "；".join(
                    f"{r['feature']} AUC={r['auc']:.3f}（均值差 {r['diff_mean']:.3g}）"
                    for _, r in top.iterrows()
                )
                mech = ["range_width_pct", "range_position", "dist_upper_bps", "dist_lower_bps"]
                act = g[~g["feature"].isin(mech)].sort_values("abs_dev", ascending=False).head(2)
                act_txt = "；".join(
                    f"{r['feature']} AUC={r['auc']:.3f}（均值差 {r['diff_mean']:.3g}）"
                    for _, r in act.iterrows()
                )
                rate = g["break_rate"].iloc[0]
                a(f"- W={window}m / H={horizon}m（测试破位率 {pct(rate)}）：区分最强 {top_txt}。活动/不平衡类最强 {act_txt}。")
        a("")
    a("- 注意：区间宽度、距离边界与区间位置是破位的机械决定因素；逐笔活动/不平衡特征即使有差异，也需要与这些区间几何特征对照后才有增量意义，本轮只做单变量差异与分桶，未做多变量增量回归。")
    a("")
    a("## 示例图")
    a("")
    for venue in VENUES:
        a(f"- `out/orderflow_break_example_{venue}.svg`：{venue} 测试段前 360 分钟，W=30m 区间上下界、收盘价，红点=未来 60m 收盘破位样本，灰点=未破位样本。")
        a(f"- `out/orderflow_break_auc_{venue}.svg`：{venue} 测试段 W=30m / H=60m 各特征 AUC 条形图。")
    a("")
    a("## 产物")
    a("")
    a("- `out/orderflow_break_features.csv` — 每个 venue×minute×W 的因果特征、未来 15m/60m 标签与 train/test/excluded 分段")
    a("- `out/orderflow_break_summary.csv` — 各 venue×W×H×split 下破位 vs 未破位的样本数、均值/中位数、均值差、AUC")
    a("- `out/orderflow_break_thresholds.csv` — 训练段 Q33/Q67 阈值及测试段高低桶破位率")
    a("- `out/orderflow_break_meta.json` — 数据范围、切分点、特征说明与自检状态")
    a("- `out/orderflow_break_report.md` — 本报告")
    a("")
    a("## 运行与自检")
    a("")
    a("```bash")
    a("cd research/regime_lab")
    a("../../.venv/bin/python orderflow_break/orderflow_break_study.py")
    a("../../.venv/bin/python orderflow_break/orderflow_break_study.py --self-check")
    a("```")
    a("")
    a("- `--self-check` 用截断历史重算特征/标签并与全量结果逐值比对，验证特征与标签只用 t 及之前数据、未来标签不泄漏，且切分/purge 边界无重叠。")
    a("")
    a("## 后续")
    a("")
    a("- 接入盘口快照/订单簿不平衡（挂单与撤单、买卖盘深度、主动成交方向）后再评估增量预警能力；本轮结论只覆盖逐笔成交聚合活动。")
    a("")
    (OUT / "orderflow_break_report.md").write_text("\n".join(lines), encoding="utf-8")


def self_check(bars: pd.DataFrame) -> None:
    """Truncated-history check for causal features/labels and split purge."""
    checked_rows = 0
    for venue in VENUES:
        full_feat, full_meta = build_features(bars, venue)
        venue_bars = bars[bars["venue"] == venue].copy()
        venue_bars["minute"] = venue_bars["minute"].astype(int)
        span = int(venue_bars["minute"].max() - venue_bars["minute"].min() + 1)
        cutoff = int(venue_bars["minute"].min() + int(span * 0.5))
        trunc_bars = venue_bars[venue_bars["minute"] <= cutoff]
        trunc_feat, _ = build_features(trunc_bars, venue)
        merged = full_feat.merge(
            trunc_feat,
            on=["venue", "minute", "window_min"],
            suffixes=("_full", "_trunc"),
            how="inner",
        )
        if merged.empty:
            raise AssertionError("self-check merge is empty")
        for col in FEATURE_COLS:
            av = merged[f"{col}_full"].to_numpy(dtype=float)
            bv = merged[f"{col}_trunc"].to_numpy(dtype=float)
            if not np.allclose(av, bv, rtol=0.0, atol=1e-12, equal_nan=True):
                raise AssertionError(f"causal feature mismatch: {venue} {col}")
        if not (full_feat["grid_purity"].isna() == full_feat["grid_fills"].isna()).all():
            raise AssertionError(f"grid_purity missingness differs from grid_fills: {venue}")
        zero_rows = full_feat[full_feat["grid_fills"] == 0.0]
        if not (zero_rows["grid_purity"] == 1.0).all():
            raise AssertionError(f"zero-fill grid_purity is not 1.0: {venue}")
        if full_feat.dropna(subset=["grid_fills"])[FEATURE_COLS].isna().any().any():
            raise AssertionError(f"valid grid rows have missing features: {venue}")
        for horizon in HORIZONS:
            safe = merged[merged["minute"] + horizon <= cutoff]
            for col in (f"brk_{horizon}m", f"brk_up_{horizon}m", f"brk_down_{horizon}m", f"touch_{horizon}m"):
                av = safe[f"{col}_full"].to_numpy(dtype=float)
                bv = safe[f"{col}_trunc"].to_numpy(dtype=float)
                if not np.allclose(av, bv, rtol=0.0, atol=1e-12, equal_nan=True):
                    raise AssertionError(f"label mismatch before cutoff: {venue} {col}")
            unsafe = merged[merged["minute"] + horizon > cutoff]
            if unsafe[f"brk_{horizon}m_trunc"].notna().any():
                raise AssertionError(f"future label leaked past truncated history: {venue} H={horizon}")
            for window in WINDOWS:
                f = full_feat[full_feat["window_min"] == window]
                train = f[f[f"segment_{horizon}m"] == "train"]
                test = f[f[f"segment_{horizon}m"] == "test"]
                if len(train):
                    assert int(train["t_idx"].max()) + horizon < full_meta["split_idx"]
                if len(test):
                    assert int(test["t_idx"].min()) >= full_meta["split_idx"]
        checked_rows += len(merged)
    print(f"SELF_CHECK_OK venues={len(VENUES)} merged_rows={checked_rows}")


def main() -> None:
    bars = pd.read_csv(INPUT)
    required = {
        "venue", "minute", "open", "high", "low", "close", "trades", "volume",
        "buy_volume", "sell_volume", f"up_{GRID_STEP_TAG}", f"down_{GRID_STEP_TAG}",
    }
    missing = required - set(bars.columns)
    if missing:
        raise ValueError(f"{INPUT} missing columns: {sorted(missing)}")
    if "--self-check" in sys.argv:
        self_check(bars)
        return

    OUT.mkdir(parents=True, exist_ok=True)
    feature_frames = []
    meta = {}
    for venue in VENUES:
        feat, venue_meta = build_features(bars, venue)
        feature_frames.append(feat)
        meta[venue] = venue_meta
    features = pd.concat(feature_frames, ignore_index=True)
    features.to_csv(OUT / "orderflow_break_features.csv", index=False)

    summary = summarize_features(features)
    summary.to_csv(OUT / "orderflow_break_summary.csv", index=False)
    thresholds = threshold_table(features)
    thresholds.to_csv(OUT / "orderflow_break_thresholds.csv", index=False)

    for venue in VENUES:
        (OUT / f"orderflow_break_example_{venue}.svg").write_text(
            svg_price_panel(features, meta[venue], window=30, horizon=60), encoding="utf-8"
        )
        (OUT / f"orderflow_break_auc_{venue}.svg").write_text(
            svg_auc_panel(summary, venue, window=30, horizon=60), encoding="utf-8"
        )

    meta_payload = {
        "input": str(INPUT.relative_to(REGIME_LAB)),
        "source_note": "tick_grid_minute_bars.csv only (tick-trade aggregated 1m bars); order-book snapshots/imbalance not included",
        "grid_step_pct": 0.15,
        "windows": list(WINDOWS),
        "horizons": list(HORIZONS),
        "train_frac": TRAIN_FRAC,
        "missing_policy": "exclude only incomplete W/future-H windows; grid_fills==0 rows are retained with grid_purity=1.0",
        "features": FEATURE_DESCRIPTIONS,
        "venues": meta,
        "self_check": "run --self-check",
    }
    (OUT / "orderflow_break_meta.json").write_text(
        json.dumps(meta_payload, indent=2, ensure_ascii=False), encoding="utf-8"
    )
    write_report(meta, features, summary, thresholds)
    print(f"wrote features={len(features)} summary={len(summary)} thresholds={len(thresholds)} report={OUT / 'orderflow_break_report.md'}")


if __name__ == "__main__":
    main()
