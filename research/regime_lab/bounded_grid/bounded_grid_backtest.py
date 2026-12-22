#!/usr/bin/env python3
"""Bounded rolling-range grid backtest with 10x leverage and a 25% equity stop.

Research only; no production code touched. Uses 5m klines from research/regime_lab/data.
Range at bar i is built from the previous RANGE_LOOKBACK_BARS completed bars only
(no lookahead). Inside each episode grid levels are fixed. Fills are approximated on
the OHLC path of each 5m bar (open -> low/high -> close), not tick data.
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path

import numpy as np
import pandas as pd

HERE = Path(__file__).resolve().parent
REGIME_LAB = HERE.parent
DATA = REGIME_LAB / "data"
OUT = HERE / "out"

SYMBOLS = ["BTCUSDT", "NVDAUSDT"]
TF = "5m"

# --- Strategy and risk parameters (single definition; see report for rationale) ---
RANGE_LOOKBACK_BARS = 288      # prior 288 * 5m bars = 24h rolling high/low range
GRID_CELLS = 10                # 10 equal cells -> buy at levels[0..8]? buy 0..M-1, sell at next level
LEVERAGE = 10.0                # target max notional / episode starting equity
STOP_LOSS_PCT = 0.25           # account-equity stop: liquidate when equity <= 75% of episode principal
MAINT_MARGIN_RATE = 0.005      # 0.5% maintenance margin on notional; liquidation if equity <= this
TAKER_FEE_BPS = 5.0            # per-side taker fee, same as grid_strategy_study taker_0.05%
SLIPPAGE_BPS = 2.0             # per-side slippage, same as grid_strategy_study
FUNDING_RATE_8H = 0.0001       # assumed fixed 1bp per 8h, long pays (no funding history in data)
TRAIN_FRAC = 0.70              # chronological 70/30 split

FEE = TAKER_FEE_BPS / 1e4
SLIP = SLIPPAGE_BPS / 1e4


def load(symbol: str) -> pd.DataFrame:
    df = pd.read_csv(DATA / f"{symbol}_{TF}.csv")
    df["ts"] = pd.to_datetime(df["open_time"], unit="ms", utc=True)
    df = df.sort_values("ts").drop_duplicates("ts").reset_index(drop=True)
    return df


def build_ranges(df: pd.DataFrame, lookback: int = RANGE_LOOKBACK_BARS) -> tuple[np.ndarray, np.ndarray]:
    """Range at bar i uses bars [i-lookback, i-1]; known at bar i open."""
    lo = df["low"].rolling(lookback, min_periods=lookback).min().shift(1).to_numpy()
    hi = df["high"].rolling(lookback, min_periods=lookback).max().shift(1).to_numpy()
    return lo, hi


def simulate(df: pd.DataFrame, symbol: str, period: str, start: int, end: int,
             lower_arr: np.ndarray, upper_arr: np.ndarray) -> dict:
    o = df["open"].to_numpy(); h = df["high"].to_numpy()
    l = df["low"].to_numpy(); c = df["close"].to_numpy()
    ts = df["ts"].tolist()
    n_seg = end - start
    eq_curve = np.full(n_seg, np.nan)
    trades: list[dict] = []
    episodes: list[dict] = []
    cash = 1.0
    ep: dict | None = None
    ep_id = 0

    def open_lots(ep: dict) -> int:
        return sum(1 for x in ep["held"] if x is not None)

    def close_all(ep: dict, mark: float, reason: str, bar_i: int, is_last: bool = False) -> None:
        nonlocal cash
        for j, lot in enumerate(ep["held"]):
            if lot is None:
                continue
            # Forced exit is a taker sell with slippage; on a gap mark can be worse than stop level.
            exec_price = mark * (1 - SLIP)
            proceeds = lot["qty"] * exec_price
            fee_sell = proceeds * FEE
            ep["cash"] += proceeds - fee_sell
            fee_total = lot["fee_buy"] + fee_sell
            gross = lot["qty"] * (exec_price - lot["entry_exec"])
            net = gross - fee_total - lot["funding"]
            ep["fees_total"] += fee_sell
            trades.append({
                "symbol": symbol, "period": period, "episode_id": ep_id, "lot_level": j,
                "entry_bar": lot["entry_i"], "exit_bar": bar_i,
                "entry_time": str(ts[lot["entry_i"]]), "exit_time": str(ts[bar_i]),
                "entry_price": lot["entry_exec"], "exit_price": exec_price, "qty": lot["qty"],
                "notional_entry": lot["notional"], "gross_pnl": gross,
                "fee": fee_total, "funding": lot["funding"], "net_pnl": net,
                "pnl_pct_episode_equity": net / ep["equity0"] * 100.0,
                "pnl_pct_margin": net / (lot["notional"] / LEVERAGE) * 100.0,
                "exit_reason": reason, "bars_held": bar_i - lot["entry_i"],
            })
            ep["trade_ids"].append(len(trades) - 1)
            ep["held"][j] = None
        cash = ep["cash"]
        ep["exit_reason"] = reason
        ep["end_i"] = bar_i
        ep["final_equity"] = cash
        episodes.append({
            "symbol": symbol, "period": period, "episode_id": ep_id,
            "start_time": str(ts[ep["start_i"]]), "end_time": str(ts[bar_i]),
            "lower": ep["lower"], "upper": ep["upper"], "width_pct": ep["width_pct"],
            "equity0": ep["equity0"], "final_equity": cash,
            "net_pnl_pct": (cash / ep["equity0"] - 1.0) * 100.0,
            "n_trades": len(ep["trade_ids"]), "exit_reason": reason,
            "fees_total": ep["fees_total"], "funding_total": ep["funding_total"],
        })

    def trigger_prices(ep: dict) -> tuple[float | None, float | None]:
        qty = open_lots(ep) * ep["q"]
        if qty <= 0:
            return None, None
        p_stop = (ep["equity0"] * (1.0 - STOP_LOSS_PCT) - ep["cash"]) / qty
        # equity <= maint * notional -> cash + qty*p <= maint*qty*p
        p_liq = ep["cash"] / ((MAINT_MARGIN_RATE - 1.0) * qty) if ep["cash"] < 0 else None
        return p_stop, p_liq

    def check_at(ep: dict, mark: float, bar_i: int) -> bool:
        """Risk check at a known price point (bar open, grid level, path end)."""
        qty = open_lots(ep) * ep["q"]
        if qty <= 0:
            return False
        equity = ep["cash"] + qty * mark
        if equity <= ep["equity0"] * (1.0 - STOP_LOSS_PCT):
            close_all(ep, mark, "stop_loss", bar_i)
            return True
        if equity <= qty * mark * MAINT_MARGIN_RATE:
            close_all(ep, mark, "liquidation", bar_i)
            return True
        return False

    def check_down_barrier(ep: dict, prev: float, target: float, bar_i: int) -> bool:
        """While price falls prev -> target with fixed position, execute at exact stop trigger price."""
        if prev <= target:
            return False
        qty = open_lots(ep) * ep["q"]
        if qty <= 0:
            return False
        p_stop, p_liq = trigger_prices(ep)
        if p_stop is not None and p_stop >= target:
            close_all(ep, min(prev, p_stop), "stop_loss", bar_i)
            return True
        if p_liq is not None and p_liq >= target:
            close_all(ep, min(prev, p_liq), "liquidation", bar_i)
            return True
        return False

    def move_to(ep: dict, prev: float, price: float, bar_i: int) -> bool:
        """Process grid crossings on a monotone path segment prev -> price."""
        levels = ep["levels"]
        m = GRID_CELLS
        if price < prev:
            cur = prev
            for j in range(m - 1, -1, -1):
                lv = levels[j]
                if price <= lv < cur:
                    if check_down_barrier(ep, cur, lv, bar_i):
                        return True
                    if ep["held"][j] is None:
                        # Leveraged: cash may go negative (borrowed margin); total notional <= ~LEVERAGE * equity0.
                        exec_price = lv * (1 + SLIP)
                        notional = ep["q"] * exec_price
                        fee_buy = notional * FEE
                        ep["cash"] -= notional + fee_buy
                        ep["fees_total"] += fee_buy
                        ep["held"][j] = {
                            "entry_i": bar_i, "entry_exec": exec_price, "qty": ep["q"],
                            "notional": notional, "fee_buy": fee_buy, "funding": 0.0,
                        }
                        if check_at(ep, lv, bar_i):
                            return True
                    cur = lv
            return check_down_barrier(ep, cur, price, bar_i) or check_at(ep, price, bar_i)
        if price > prev:
            cur = prev
            for k in range(1, m + 1):
                lv = levels[k]
                j = k - 1
                if cur < lv <= price and ep["held"][j] is not None:
                    lot = ep["held"][j]
                    exec_price = lv * (1 - SLIP)
                    proceeds = lot["qty"] * exec_price
                    fee_sell = proceeds * FEE
                    ep["cash"] += proceeds - fee_sell
                    ep["fees_total"] += fee_sell
                    fee_total = lot["fee_buy"] + fee_sell
                    gross = lot["qty"] * (exec_price - lot["entry_exec"])
                    net = gross - fee_total - lot["funding"]
                    trades.append({
                        "symbol": symbol, "period": period, "episode_id": ep_id, "lot_level": j,
                        "entry_bar": lot["entry_i"], "exit_bar": bar_i,
                        "entry_time": str(ts[lot["entry_i"]]), "exit_time": str(ts[bar_i]),
                        "entry_price": lot["entry_exec"], "exit_price": exec_price, "qty": lot["qty"],
                        "notional_entry": lot["notional"], "gross_pnl": gross,
                        "fee": fee_total, "funding": lot["funding"], "net_pnl": net,
                        "pnl_pct_episode_equity": net / ep["equity0"] * 100.0,
                        "pnl_pct_margin": net / (lot["notional"] / LEVERAGE) * 100.0,
                        "exit_reason": "grid_take_profit", "bars_held": bar_i - lot["entry_i"],
                    })
                    ep["trade_ids"].append(len(trades) - 1)
                    ep["held"][j] = None
                    if check_at(ep, lv, bar_i):
                        return True
                if lv > cur and lv <= price:
                    cur = lv
            return check_at(ep, price, bar_i)
        return False

    for i in range(start, end):
        # Funding is charged at 00:00/08:00/16:00 UTC on the bar open, for lots carried in.
        if ep is not None and open_lots(ep) > 0 and ts[i].hour in (0, 8, 16) and ts[i].minute == 0:
            mark = o[i]
            lots_open = open_lots(ep)
            total_funding = lots_open * ep["q"] * mark * FUNDING_RATE_8H
            ep["cash"] -= total_funding
            per_lot = total_funding / lots_open
            for lot in ep["held"]:
                if lot is not None:
                    lot["funding"] += per_lot
            ep["funding_total"] += total_funding

        stopped_at_open = False
        if ep is not None and open_lots(ep) > 0:
            # Gap at bar open can jump straight through the stop / maintenance threshold.
            if check_at(ep, float(o[i]), i):
                ep = None
                stopped_at_open = True

        # Start a new episode at this bar open if flat and open is inside the known range.
        # Do not re-open on the same bar right after an open-gap stop.
        if ep is None and not stopped_at_open:
            lo = lower_arr[i]; hi = upper_arr[i]
            if np.isfinite(lo) and np.isfinite(hi) and hi > lo and lo < o[i] < hi:
                ep_id += 1
                levels = np.linspace(lo, hi, GRID_CELLS + 1)
                ep = {
                    "start_i": i, "lower": float(lo), "upper": float(hi),
                    "width_pct": float((hi / lo - 1.0) * 100.0),
                    "levels": levels, "equity0": cash, "cash": cash,
                    "q": cash * LEVERAGE / GRID_CELLS / o[i],
                    "held": [None] * GRID_CELLS, "fees_total": 0.0,
                    "funding_total": 0.0, "trade_ids": [],
                    "exit_reason": None, "end_i": None, "final_equity": None,
                }

        if ep is not None:
            # OHLC path assumption (same convention as grid_strategy_study.grid_events).
            seq = (o[i], l[i], h[i], c[i]) if c[i] >= o[i] else (o[i], h[i], l[i], c[i])
            stopped = False
            prev = seq[0]
            for px in seq[1:]:
                if move_to(ep, prev, float(px), i):
                    stopped = True
                    break
                prev = float(px)
            if stopped:
                ep = None
            else:
                # Bounded grid: close outside the range on bar close -> exit all.
                if c[i] < ep["lower"] or c[i] > ep["upper"]:
                    if open_lots(ep) > 0:
                        close_all(ep, float(c[i]), "range_break", i)
                    else:
                        ep["exit_reason"] = "range_break"
                        ep["end_i"] = i
                        ep["final_equity"] = ep["cash"]
                        cash = ep["cash"]
                        episodes.append({
                            "symbol": symbol, "period": period, "episode_id": ep_id,
                            "start_time": str(ts[ep["start_i"]]), "end_time": str(ts[i]),
                            "lower": ep["lower"], "upper": ep["upper"], "width_pct": ep["width_pct"],
                            "equity0": ep["equity0"], "final_equity": ep["cash"],
                            "net_pnl_pct": (ep["cash"] / ep["equity0"] - 1.0) * 100.0,
                            "n_trades": len(ep["trade_ids"]), "exit_reason": "range_break",
                            "fees_total": ep["fees_total"], "funding_total": ep["funding_total"],
                        })
                    ep = None
                else:
                    qty = open_lots(ep) * ep["q"]
                    cash = ep["cash"] + qty * c[i]
        if ep is not None:
            qty = open_lots(ep) * ep["q"]
            eq_curve[i - start] = ep["cash"] + qty * c[i]
        else:
            eq_curve[i - start] = cash

    if ep is not None:
        if open_lots(ep) > 0:
            close_all(ep, float(c[end - 1]), "period_end", end - 1)
        else:
            ep["exit_reason"] = "period_end"
            ep["end_i"] = end - 1
            ep["final_equity"] = ep["cash"]
            cash = ep["cash"]
            episodes.append({
                "symbol": symbol, "period": period, "episode_id": ep_id,
                "start_time": str(ts[ep["start_i"]]), "end_time": str(ts[end - 1]),
                "lower": ep["lower"], "upper": ep["upper"], "width_pct": ep["width_pct"],
                "equity0": ep["equity0"], "final_equity": ep["cash"],
                "net_pnl_pct": (ep["cash"] / ep["equity0"] - 1.0) * 100.0,
                "n_trades": len(ep["trade_ids"]), "exit_reason": "period_end",
                "fees_total": ep["fees_total"], "funding_total": ep["funding_total"],
            })
        ep = None
    # last bar after forced close at period end reflects exit costs
    eq_curve[-1] = cash
    return {"equity": eq_curve, "trades": trades, "episodes": episodes}


def buy_hold(df: pd.DataFrame, symbol: str, period: str, start: int, end: int) -> dict:
    o = df["open"].to_numpy(); c = df["close"].to_numpy()
    entry = o[start] * (1 + SLIP)
    qty = 1.0 / (entry * (1 + FEE))  # spend 1.0 incl. entry fee, 1x unlevered
    exit_price = c[end - 1] * (1 - SLIP)
    eq_curve = qty * c[start:end] * (1 - FEE)
    net = qty * exit_price * (1 - FEE) - 1.0
    fee_cost = qty * entry * FEE + qty * exit_price * FEE
    eq_peak = np.maximum.accumulate(eq_curve)
    mdd = float(np.max(1 - eq_curve / eq_peak)) * 100.0 if len(eq_curve) else np.nan
    return {
        "symbol": symbol, "period": period, "strategy": "buy_hold",
        "total_return_pct": net * 100.0, "max_drawdown_pct": mdd,
        "liquidations": 0, "stop_losses": 0, "range_breaks": 0, "n_episodes": 1,
        "n_trades": 1, "win_rate_pct": 100.0 if net > 0 else 0.0,
        "fee_pct_initial": fee_cost * 100.0, "funding_pct_initial": 0.0,
        "final_equity": 1.0 + net, "worst_trade_pct": net * 100.0,
        "worst3_sum_pct": net * 100.0, "avg_trade_pct": net * 100.0,
        "equity": eq_curve, "trades": [], "episodes": [],
    }


def summarize_grid(sim: dict, symbol: str, period: str) -> dict:
    eq = sim["equity"]
    trades = sim["trades"]
    episodes = sim["episodes"]
    peak = np.maximum.accumulate(eq)
    mdd = float(np.max(1 - eq / peak)) * 100.0 if len(eq) else np.nan
    wins = [t for t in trades if t["net_pnl"] > 0]
    losses = [t for t in trades if t["net_pnl"] <= 0]
    reasons = pd.Series([e["exit_reason"] for e in episodes]).value_counts().to_dict() if episodes else {}
    pcts = sorted([t["pnl_pct_episode_equity"] for t in trades])
    return {
        "symbol": symbol, "period": period, "strategy": "bounded_grid_10x",
        "total_return_pct": (eq[-1] - 1.0) * 100.0, "max_drawdown_pct": mdd,
        "liquidations": int(reasons.get("liquidation", 0)),
        "stop_losses": int(reasons.get("stop_loss", 0)),
        "range_breaks": int(reasons.get("range_break", 0)),
        "n_episodes": len(episodes), "n_trades": len(trades),
        "win_rate_pct": (len(wins) / len(trades) * 100.0) if trades else np.nan,
        "fee_pct_initial": sum(t["fee"] for t in trades) * 100.0,
        "funding_pct_initial": sum(t["funding"] for t in trades) * 100.0,
        "final_equity": float(eq[-1]),
        "worst_trade_pct": pcts[0] if pcts else np.nan,
        "worst3_sum_pct": sum(pcts[:3]) if pcts else np.nan,
        "avg_trade_pct": float(np.mean(pcts)) if pcts else np.nan,
        "equity": eq, "trades": trades, "episodes": episodes,
    }


def svg_chart(panels: list[dict], path: Path) -> None:
    width, panel_h, top, left, right, bottom = 1040, 230, 46, 78, 30, 46
    height = top + panel_h * len(panels) + bottom
    parts = [
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">',
        '<rect width="100%" height="100%" fill="#ffffff"/>',
        '<style>text{font-family:Menlo,monospace;font-size:12px;fill:#222}.title{font-size:15px;font-weight:bold}.lab{font-size:11px;fill:#555}</style>',
    ]
    for p_idx, panel in enumerate(panels):
        y0 = top + p_idx * panel_h
        series = panel["series"]  # list of (label, color, values)
        all_vals = np.concatenate([s[2] for s in series])
        vmin = float(np.min(all_vals)); vmax = float(np.max(all_vals))
        if vmax == vmin:
            vmax += 0.01; vmin -= 0.01
        pad = (vmax - vmin) * 0.08
        vmin -= pad; vmax += pad
        n = max(len(s[2]) for s in series)
        x0 = left; x1 = width - right; y_top = y0; y_bot = y0 + panel_h - 26
        def sx(i: int) -> float: return x0 + (x1 - x0) * (i / max(n - 1, 1))
        def sy(v: float) -> float: return y_bot - (v - vmin) / (vmax - vmin) * (y_bot - y_top)
        parts.append(f'<text class="title" x="{left}" y="{y0 - 18}">{panel["title"]}</text>')
        for t in range(5):
            v = vmin + (vmax - vmin) * t / 4
            yy = sy(v)
            parts.append(f'<line x1="{x0}" y1="{yy:.1f}" x2="{x1}" y2="{yy:.1f}" stroke="#e6e6e6"/>')
            parts.append(f'<text class="lab" x="{x0 - 8}" y="{yy + 4:.1f}" text-anchor="end">{v:.2f}</text>')
        for label, color, vals in series:
            pts = " ".join(f"{sx(i):.1f},{sy(float(v)):.1f}" for i, v in enumerate(vals))
            parts.append(f'<polyline fill="none" stroke="{color}" stroke-width="1.6" points="{pts}"/>')
        lx = x0 + 8
        for label, color, vals in series:
            final = float(vals[-1])
            parts.append(f'<line x1="{lx}" y1="{y0 - 2}" x2="{lx + 18}" y2="{y0 - 2}" stroke="{color}" stroke-width="2"/>')
            parts.append(f'<text class="lab" x="{lx + 23}" y="{y0 + 2}">{label} (final {final:.3f})</text>')
            lx += 235
        parts.append(f'<text class="lab" x="{x0}" y="{y_bot + 20}">{panel["x_start"]}</text>')
        parts.append(f'<text class="lab" x="{x1}" y="{y_bot + 20}" text-anchor="end">{panel["x_end"]}</text>')
        parts.append(f'<text class="lab" x="{x0 - 52}" y="{(y_top + y_bot)/2:.0f}" transform="rotate(-90 {x0 - 52} {(y_top + y_bot)/2:.0f})" text-anchor="middle">equity (start=1)</text>')
    parts.append("</svg>")
    path.write_text("\n".join(parts), encoding="utf-8")


def run_all() -> dict:
    runs = []
    panels = []
    for symbol in SYMBOLS:
        df = load(symbol)
        n = len(df)
        split = int(n * TRAIN_FRAC)
        lo, hi = build_ranges(df)
        test_series = []
        for period, start, end in [("train", RANGE_LOOKBACK_BARS, split), ("test", split, n)]:
            sim = simulate(df, symbol, period, start, end, lo, hi)
            grid_metrics = summarize_grid(sim, symbol, period)
            bh = buy_hold(df, symbol, period, start, end)
            # accounting invariant: all lots are closed, so final equity = 1 + sum(net pnl)
            trade_sum = sum(t["net_pnl"] for t in sim["trades"])
            assert abs(trade_sum - (sim["equity"][-1] - 1.0)) < 1e-9, (symbol, period, trade_sum, sim["equity"][-1])
            runs.append({"grid": grid_metrics, "buy_hold": bh, "n_bars": n, "split": split, "start": start, "end": end})
            if period == "test":
                test_series.append((
                    [
                        ("bounded_grid_10x", "#1f77b4", grid_metrics["equity"]),
                        ("buy_hold_1x", "#d62728", bh["equity"]),
                    ],
                    str(df["ts"].iloc[start]), str(df["ts"].iloc[end - 1]),
                ))
        panels.append({
            "title": f"{symbol} 5m test (last 30%) — bounded grid 10x vs Buy&Hold 1x",
            "series": test_series[0][0],
            "x_start": test_series[0][1], "x_end": test_series[0][2],
        })
    return {"runs": runs, "panels": panels}


def fmt_pct(v) -> str:
    return "n/a" if v is None or (isinstance(v, float) and np.isnan(v)) else f"{v:.2f}%"


def write_outputs(result: dict) -> None:
    OUT.mkdir(exist_ok=True)
    rows = []
    all_trades = []
    all_episodes = []
    worst_rows = []
    equity_rows = []
    for run in result["runs"]:
        for key in ("grid", "buy_hold"):
            m = {k: v for k, v in run[key].items() if k not in ("equity", "trades", "episodes")}
            rows.append(m)
        all_trades.extend(run["grid"]["trades"])
        all_episodes.extend(run["grid"]["episodes"])
        m = run["grid"]
        symbol, period = m["symbol"], m["period"]
        worst = sorted(m["trades"], key=lambda t: t["pnl_pct_episode_equity"])[:3]
        for rank, t in enumerate(worst, 1):
            worst_rows.append({"symbol": symbol, "period": period, "rank": rank, **t})
        if period == "test":
            eq_g = m["equity"]; eq_b = run["buy_hold"]["equity"]
            for i in range(len(eq_g)):
                equity_rows.append({"symbol": symbol, "period": period, "bar": i,
                                    "bounded_grid_10x": float(eq_g[i]), "buy_hold_1x": float(eq_b[i])})
    summary_df = pd.DataFrame(rows)
    trades_df = pd.DataFrame(all_trades)
    episodes_df = pd.DataFrame(all_episodes)
    worst_df = pd.DataFrame(worst_rows)
    equity_df = pd.DataFrame(equity_rows)
    summary_df.to_csv(OUT / "bounded_grid_summary.csv", index=False)
    trades_df.to_csv(OUT / "bounded_grid_trades.csv", index=False)
    episodes_df.to_csv(OUT / "bounded_grid_episodes.csv", index=False)
    worst_df.to_csv(OUT / "bounded_grid_worst3.csv", index=False)
    equity_df.to_csv(OUT / "bounded_grid_equity.csv", index=False)
    svg_chart(result["panels"], OUT / "bounded_grid_equity_test.svg")

    # --- Markdown report ---
    lines = []
    lines.append("# 有界网格回测：10x 杠杆与 25% 权益止损")
    lines.append("")
    lines.append("研究脚本：`research/regime_lab/bounded_grid/bounded_grid_backtest.py`；重跑：`research/regime_lab/.venv` 或仓库根 `.venv/bin/python research/regime_lab/bounded_grid/bounded_grid_backtest.py`。")
    lines.append("")
    lines.append("## 口径")
    lines.append("")
    lines.append(f"- 数据：`research/regime_lab/data/{{symbol}}_{TF}.csv`（BTCUSDT / NVDAUSDT 5m K 线，已收盘，按 `open_time` 去重排序）。")
    lines.append(f"- 区间只来自 t 及之前：在第 i 根 K 线开盘，用前 {RANGE_LOOKBACK_BARS} 根已收盘 5m K 线（约 24h）的最高价最大值 / 最低价最小值作为 `lower` / `upper`；`rolling(...).shift(1)` 确保不含第 i 根及未来数据。开盘价在区间内才开启一轮 episode，该轮期间上下界固定不再滚动。")
    lines.append(f"- 网格：区间等分 {GRID_CELLS} 格，`levels = linspace(lower, upper, {GRID_CELLS + 1})`；只做多。每个格子 1 份固定数量 `q = episode_start_equity * {LEVERAGE:.0f} / {GRID_CELLS} / open`（每格名义约本金的 {LEVERAGE / GRID_CELLS:.0f} 倍，满仓 {GRID_CELLS} 格名义约 {LEVERAGE:.0f} 倍本金）；价格下穿 `levels[j]` 买入第 j 格，上穿 `levels[j+1]` 卖出该格（止盈）。区间收盘跌破/涨破上下界则按收盘价全部平仓（`range_break`）。")
    lines.append(f"- 逐格成交：5m OHLC 路径近似（收阳按 open→low→high→close，收阴按 open→high→low→close），每穿一格按该格价格成交；**不是逐笔，K 线内路径不确定**。")
    lines.append(f"- 费用/滑点：每边 taker 手续费 {TAKER_FEE_BPS:.0f}bps + 滑点 {SLIPPAGE_BPS:.0f}bps（与 `grid_strategy_study.py` 的 `taker_0.05%` 口径一致）；买入价 = 格价×(1+滑点)，卖出/强平价 = 价×(1−滑点)，双边均计手续费。")
    lines.append(f"- 资金费：数据无资金费率历史，统一假设多头每 8 小时支付名义 {FUNDING_RATE_8H * 1e4:.0f}bp（UTC 00:00/08:00/16:00 按当时持仓名义扣减），忽略资金费率为负（空付多）的情形。")
    lines.append(f"- 杠杆与保证金：Episode 级账户口径（每轮独立核算，轮内各格共享本轮权益），Episode 起始权益记为 `equity0`；每格买入占用名义/杠杆的保证金，现金可为负（融资买入），账户权益 = 现金 + 持仓市值。维持保证金率 {MAINT_MARGIN_RATE * 100:.1f}%（名义），权益 ≤ 维持保证金时强平（`liquidation`）。")
    lines.append(f"- **25% 止损是账户权益止损，不是固定价格止损**：当 Episode 盯市权益 ≤ `equity0 × (1 − {STOP_LOSS_PCT:.2f})`（即亏掉本轮起始本金的 25%）时立刻全部平仓（`stop_loss`）；满仓 10x 时约对应反向 2.5% 价格变动（不含费用/资金费，仓位未满时价格触发点更远）。盘中按触发价成交并计滑点/手续费，跳空按开盘价，因此实际亏损可略超 25%。止损后下一根 K 线可重新按新滚动区间开新一轮 Episode。")
    lines.append(f"- 样本外：按时间前 {TRAIN_FRAC * 100:.0f}% 为 train、后 {(1 - TRAIN_FRAC) * 100:.0f}% 为 test；两段独立从权益 1.0 起跑（train 跳过前 {RANGE_LOOKBACK_BARS} 根预热），test 的区间仍只使用 test 起点之前的已收盘 K 线。")
    lines.append("- 对比基准 Buy&Hold：同一区间、1x 无杠杆、开盘价含滑点买入、收盘价含滑点卖出，双边手续费；不计资金费。")
    lines.append("")
    lines.append("## 结果（70/30 样本外）")
    lines.append("")
    lines.append("| 标的 | 分段 | 策略 | 总收益 | 最大回撤 | 爆仓 | 止损次数 | 交易次数 | 胜率 | 手续费/本金 | 资金费/本金 |")
    lines.append("| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |")
    for run in result["runs"]:
        for key in ("grid", "buy_hold"):
            m = run[key]
            name = "有界网格 10x" if key == "grid" else "Buy&Hold 1x"
            lines.append("| {sym} | {per} | {name} | {ret} | {mdd} | {liq} | {sl} | {nt} | {wr} | {fee} | {fund} |".format(
                sym=m["symbol"], per=m["period"], name=name, ret=fmt_pct(m["total_return_pct"]),
                mdd=fmt_pct(m["max_drawdown_pct"]), liq=m["liquidations"], sl=m["stop_losses"],
                nt=m["n_trades"], wr=fmt_pct(m["win_rate_pct"]),
                fee=fmt_pct(m["fee_pct_initial"]), fund=fmt_pct(m["funding_pct_initial"]),
            ))
    lines.append("")
    lines.append("补充：网格策略每一轮 Episode 的结束原因统计与最差 3 笔交易见下；`range_break` 次数见 `bounded_grid_episodes.csv`。")
    lines.append("")
    lines.append("| 标的 | 分段 | Episodes | stop_loss | liquidation | range_break | period_end |")
    lines.append("| --- | --- | ---: | ---: | ---: | ---: | ---: |")
    for run in result["runs"]:
        m = run["grid"]
        eps = m["episodes"]
        reasons = pd.Series([e["exit_reason"] for e in eps]).value_counts() if eps else pd.Series(dtype=int)
        lines.append(f"| {m['symbol']} | {m['period']} | {len(eps)} | {int(reasons.get('stop_loss', 0))} | {int(reasons.get('liquidation', 0))} | {int(reasons.get('range_break', 0))} | {int(reasons.get('period_end', 0))} |")
    lines.append("")
    lines.append("### 最差 3 笔交易（按占本轮起始本金 %）")
    lines.append("")
    lines.append("| 标的 | 分段 | 排名 | 入场时间 | 出场时间 | 入场价 | 出场价 | 净盈亏(USDT) | 净盈亏/本轮本金 | 净盈亏/保证金 | 出场原因 |")
    lines.append("| --- | --- | ---: | --- | --- | ---: | ---: | ---: | ---: | ---: | --- |")
    for row in sorted(worst_df.to_dict("records"), key=lambda r: (r["symbol"], r["period"], r["rank"])):
        lines.append("| {sym} | {per} | {rank} | {et} | {xt} | {ep:.2f} | {xp:.2f} | {pnl:.4f} | {pe:.2f}% | {pm:.2f}% | {rs} |".format(
            sym=row["symbol"], per=row["period"], rank=row["rank"], et=row["entry_time"][:19], xt=row["exit_time"][:19],
            ep=row["entry_price"], xp=row["exit_price"], pnl=row["net_pnl"],
            pe=row["pnl_pct_episode_equity"], pm=row["pnl_pct_margin"], rs=row["exit_reason"]))
    lines.append("")
    lines.append("### 示例图")
    lines.append("")
    lines.append("![test equity curve](bounded_grid_equity_test.svg)")
    lines.append("")
    lines.append("`bounded_grid_equity_test.svg`：测试段（后 30%）有界网格 10x 与 Buy&Hold 1x 的权益曲线（起点归一为 1）。")
    lines.append("")
    lines.append("## 产物")
    lines.append("")
    lines.append("- `out/bounded_grid_summary.csv` — 全部指标（标的 × 分段 × 策略）")
    lines.append("- `out/bounded_grid_trades.csv` — 网格逐笔平仓明细（含费用、资金费、净盈亏）")
    lines.append("- `out/bounded_grid_episodes.csv` — 每轮 Episode 区间、结束原因、净盈亏")
    lines.append("- `out/bounded_grid_worst3.csv` — 每个标的/分段最差 3 笔交易")
    lines.append("- `out/bounded_grid_equity.csv` — 测试段逐 bar 权益曲线")
    lines.append("- `out/bounded_grid_equity_test.svg` — 测试段权益对比图")
    lines.append("")
    lines.append("## 局限")
    lines.append("")
    lines.append("- 5m OHLC 无法确定 K 线内真实路径，逐格成交是路径近似；实际可能先打止损再反弹或先触及更多格，需用 1m/tick 逐笔复核。")
    lines.append("- 资金费使用固定 1bp/8h 多头支付假设，未使用历史资金费率；实际资金费可正可负，影响持仓较久的网格。")
    lines.append("- 固定 5bps 手续费 + 2bps 滑点未建模盘口深度、冲击成本、部分成交和交易所阶梯保证金；10x 下强平引擎细节（标记价格、维持保证金档位）也被简化。")
    lines.append("- 区间窗口、格数、杠杆、止损均为单组参数，未做训练段调参或参数敏感性扫描；样本仅约 76 天单一行情段，不能外推。")
    lines.append("- 收盘价突破区间才离场，盘中假突破后再收回仍按格成交；止损按触发时价格加滑点平仓，跳空时实际亏损可能超过 25%。")
    lines.append("- 网格只做多，未考虑做空/中性网格、初始底仓、动态调仓或手续费返佣。")
    total_stops = sum(r["grid"]["stop_losses"] for r in result["runs"])
    total_liq = sum(r["grid"]["liquidations"] for r in result["runs"])
    lines.append(f"- 强平（liquidation）在本口径下结构性先被 25% 权益止损拦住：10x 下权益跌到维持保证金（名义 0.5% ≈ 本金的 5%）之前，早已先触及亏 25% 本金的权益止损；本次样本累计爆仓/强平 {total_liq} 次、权益止损 {total_stops} 次（单轮亏损约 −25% 加上平仓滑点/手续费略超 25%），除非关闭止损或极端跳空直接穿仓。")
    lines.append("")
    (OUT / "bounded_grid_report.md").write_text("\n".join(lines), encoding="utf-8")


def self_check() -> None:
    """No-lookahead range check + re-run determinism/accounting check."""
    df = load(SYMBOLS[0])
    lo, hi = build_ranges(df)
    for idx in [RANGE_LOOKBACK_BARS, 1000, len(df) // 2, len(df) - 2]:
        # Perturb bar idx and all later bars: range at idx must not change.
        pert = df.copy()
        pert.loc[idx:, ["open", "high", "low", "close"]] *= 7.0
        lo_p, hi_p = build_ranges(pert)
        assert np.isclose(lo[idx], lo_p[idx], equal_nan=True), (idx, lo[idx], lo_p[idx])
        assert np.isclose(hi[idx], hi_p[idx], equal_nan=True), (idx, hi[idx], hi_p[idx])
        manual_lo = df["low"].iloc[idx - RANGE_LOOKBACK_BARS:idx].min()
        manual_hi = df["high"].iloc[idx - RANGE_LOOKBACK_BARS:idx].max()
        assert np.isclose(lo[idx], manual_lo) and np.isclose(hi[idx], manual_hi), idx
    # Synthetic risk check: a 1-lot-per-level dip through a 90..110 range must hit the 25% equity stop.
    syn = pd.DataFrame({
        "open": [109.0], "high": [109.5], "low": [85.0], "close": [86.0],
        "ts": [pd.Timestamp("2026-01-01", tz="UTC")],
    })
    syn_sim = simulate(syn, "SYN", "test", 0, 1, np.array([90.0]), np.array([110.0]))
    assert syn_sim["episodes"] and syn_sim["episodes"][0]["exit_reason"] == "stop_loss", syn_sim["episodes"]
    assert 0.60 < syn_sim["equity"][-1] < 0.75, syn_sim["equity"][-1]
    # Gap stop at bar open must not re-open a new episode on the same bar.
    syn2 = pd.DataFrame({
        "open": [109.0, 80.0], "high": [109.5, 85.0], "low": [107.5, 79.0], "close": [107.6, 84.0],
        "ts": [pd.Timestamp("2026-01-01", tz="UTC"), pd.Timestamp("2026-01-01 00:05", tz="UTC")],
    })
    syn2_sim = simulate(syn2, "SYN2", "test", 0, 2, np.array([90.0, 70.0]), np.array([110.0, 95.0]))
    assert len(syn2_sim["episodes"]) == 1 and syn2_sim["episodes"][0]["exit_reason"] == "stop_loss", syn2_sim["episodes"]
    assert syn2_sim["episodes"][0]["n_trades"] == len(syn2_sim["trades"]) == 1, syn2_sim["trades"]
    res = run_all()
    for run in res["runs"]:
        eps = run["grid"]["episodes"]
        trd = run["grid"]["trades"]
        for e in eps:
            et = [t for t in trd if t["episode_id"] == e["episode_id"]]
            assert len(et) == e["n_trades"], (e["symbol"], e["period"], e["episode_id"], len(et), e["n_trades"])
            assert abs(sum(t["net_pnl"] for t in et) - (e["final_equity"] - e["equity0"])) < 1e-9, e["episode_id"]
        worst_pct = sorted(t["pnl_pct_episode_equity"] for t in trd)[:3]
        assert abs(sum(worst_pct) - run["grid"]["worst3_sum_pct"]) < 1e-9
    out1 = json.dumps([{k: {kk: vv for kk, vv in r[k].items() if kk not in ("equity", "trades", "episodes")} for k in ("grid", "buy_hold")} for r in res["runs"]], sort_keys=True, default=str)
    res2 = run_all()
    out2 = json.dumps([{k: {kk: vv for kk, vv in r[k].items() if kk not in ("equity", "trades", "episodes")} for k in ("grid", "buy_hold")} for r in res2["runs"]], sort_keys=True, default=str)
    assert out1 == out2, "non-deterministic results"
    print("self-check OK: rolling range uses only bars [i-lookback, i-1], accounting balances, rerun deterministic")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--self-check", action="store_true", help="verify no-lookahead ranges and accounting invariants")
    args = parser.parse_args()
    if args.self_check:
        self_check()
        return
    result = run_all()
    write_outputs(result)
    summary = pd.DataFrame([{k: v for k, v in r[key].items() if k not in ("equity", "trades", "episodes")}
                            for r in result["runs"] for key in ("grid", "buy_hold")])
    cols = ["symbol", "period", "strategy", "total_return_pct", "max_drawdown_pct", "liquidations",
            "stop_losses", "range_breaks", "n_trades", "win_rate_pct", "fee_pct_initial",
            "funding_pct_initial"]
    print(summary[cols].round(3).to_string(index=False))
    print(f"wrote {OUT}")


if __name__ == "__main__":
    main()