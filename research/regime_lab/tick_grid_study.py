#!/usr/bin/env python3
"""Tick-level hysteresis grid regime study on OKX / Hyperliquid BTC public trades.

The script reads raw Avro event files read-only from the 62 server
(/root/market_data) over ssh, reconstructs the virtual hysteresis grid from
received-clock (receivedTimestampNs) trade prices, aggregates 1-minute bars,
and evaluates W=15/30/60m x step=0.05/0.10/0.15/0.25/0.50% features against
ATR%/ER controls and strict 70/30 out-of-sample 5m/15m/1h/4h outcomes.

Usage:
  .venv/bin/python tick_grid_study.py
  .venv/bin/python tick_grid_study.py --reuse-minute-bars
  .venv/bin/python tick_grid_study.py --local-root /root/market_data
"""
from __future__ import annotations

from pathlib import Path
import argparse
import io
import subprocess
import sys

import numpy as np
import pandas as pd

ROOT = Path(__file__).resolve().parent
OUT = ROOT / "out"
OUT.mkdir(exist_ok=True)

VENUES = ["okx", "hyperliquid"]
WINDOWS = [15, 30, 60]
STEP_LABELS = [("005", 0.0005), ("010", 0.0010), ("015", 0.0015), ("025", 0.0025), ("050", 0.0050)]
HORIZONS = [("5m", 5), ("15m", 15), ("1h", 60), ("4h", 240)]
ATR_LEN = 14

WORKER = r'''
import math
import os
import struct
import subprocess
import sys

STEPS = [("005", 0.0005), ("010", 0.0010), ("015", 0.0015), ("025", 0.0025), ("050", 0.0050)]


def read_long(buf, pos):
    shift = 0
    res = 0
    while True:
        b = buf[pos]
        pos += 1
        res |= (b & 0x7f) << shift
        if not (b & 0x80):
            break
        shift += 7
    return (res >> 1) ^ -(res & 1), pos


def skip_string(buf, pos):
    n, pos = read_long(buf, pos)
    return pos + n


def skip_array(buf, pos, skip_item):
    while True:
        cnt, pos = read_long(buf, pos)
        if cnt == 0:
            return pos
        if cnt < 0:
            cnt = -cnt
            block_size, pos = read_long(buf, pos)
            pos += block_size
            continue
        for _ in range(cnt):
            pos = skip_item(buf, pos)


def skip_okx_level(buf, pos):
    return pos + 16


def skip_okx_l2(buf, pos):
    _, pos = read_long(buf, pos)
    return pos + 16


def skip_hl_level(buf, pos):
    pos += 16
    _, pos = read_long(buf, pos)
    return pos


def skip_hl_bbo(buf, pos):
    for _ in range(2):
        branch, pos = read_long(buf, pos)
        if branch:
            pos += 16
            _, pos = read_long(buf, pos)
    return pos


def read_ocf(path):
    data = open(path, "rb").read()
    if data[:4] != b"Obj\x01":
        raise ValueError("not an Avro OCF file: " + path)
    pos = 4
    meta = {}
    while True:
        n, pos = read_long(data, pos)
        if n == 0:
            break
        if n < 0:
            n = -n
            _, pos = read_long(data, pos)
        for _ in range(n):
            klen, pos = read_long(data, pos)
            key = data[pos:pos + klen].decode("utf-8")
            pos += klen
            vlen, pos = read_long(data, pos)
            meta[key] = data[pos:pos + vlen]
            pos += vlen
    pos += 16
    comps = []
    total = 0
    while pos < len(data):
        cnt, pos = read_long(data, pos)
        size, pos = read_long(data, pos)
        comps.append(data[pos:pos + size])
        pos += size
        if pos + 16 > len(data):
            raise ValueError("truncated Avro block/sync in " + path)
        pos += 16
        total += cnt
    raw = subprocess.run(
        ["zstd", "-d", "--stdout"],
        input=b"".join(comps),
        stdout=subprocess.PIPE,
        check=True,
    ).stdout
    return meta, raw, total


def decode_okx(path):
    meta, raw, nrec = read_ocf(path)
    pos = 0
    ev = [0, 0, 0, 0]
    trades = []
    for _ in range(nrec):
        et, pos = read_long(raw, pos)
        ev[et] += 1
        _, pos = read_long(raw, pos)
        sb, pos = read_long(raw, pos)
        if sb:
            _, pos = read_long(raw, pos)
        ts, pos = read_long(raw, pos)
        rts, pos = read_long(raw, pos)
        for _f in range(3):
            ln, pos = read_long(raw, pos)
            pos += ln
        pb, pos = read_long(raw, pos)
        if pb == 2:
            side, pos = read_long(raw, pos)
            price = struct.unpack_from("<d", raw, pos)[0]
            pos += 8
            size = struct.unpack_from("<d", raw, pos)[0]
            pos += 8
            ln, pos = read_long(raw, pos)
            pos += ln
            cb, pos = read_long(raw, pos)
            if cb:
                _, pos = read_long(raw, pos)
            trades.append((rts, ts, price, size, side))
        elif pb == 0:
            pos = skip_array(raw, pos, skip_okx_level)
            pos = skip_array(raw, pos, skip_okx_level)
        elif pb == 1:
            pos = skip_array(raw, pos, skip_okx_l2)
        else:
            raise ValueError("unexpected OKX payload branch %d in %s" % (pb, path))
    if pos != len(raw):
        raise ValueError("OKX decode ended at %d of %d in %s" % (pos, len(raw), path))
    return meta, nrec, ev, trades


def decode_hl(path):
    meta, raw, nrec = read_ocf(path)
    pos = 0
    ev = [0, 0, 0, 0]
    trades = []
    for _ in range(nrec):
        et, pos = read_long(raw, pos)
        ev[et] += 1
        _, pos = read_long(raw, pos)
        ts, pos = read_long(raw, pos)
        rts, pos = read_long(raw, pos)
        pb, pos = read_long(raw, pos)
        if pb == 2:
            side, pos = read_long(raw, pos)
            price = struct.unpack_from("<d", raw, pos)[0]
            pos += 8
            size = struct.unpack_from("<d", raw, pos)[0]
            pos += 8
            for _f in range(2):
                ln, pos = read_long(raw, pos)
                pos += ln
            pos = skip_array(raw, pos, skip_string)
            trades.append((rts, ts, price, size, side))
        elif pb == 0:
            pos = skip_array(raw, pos, skip_hl_level)
            pos = skip_array(raw, pos, skip_hl_level)
        elif pb == 1:
            pos = skip_hl_bbo(raw, pos)
        else:
            raise ValueError("unexpected HL payload branch %d in %s" % (pb, path))
    if pos != len(raw):
        raise ValueError("HL decode ended at %d of %d in %s" % (pos, len(raw), path))
    return meta, nrec, ev, trades


def main():
    args = sys.argv[1:]
    venue = None
    root = None
    i = 0
    while i < len(args):
        if args[i] == "--venue":
            venue = args[i + 1]
            i += 2
        elif args[i] == "--root":
            root = args[i + 1]
            i += 2
        else:
            raise SystemExit("unknown argument " + args[i])
    if venue == "okx":
        base = os.path.join(root, "okx", "swap", "events", "BTC-USDT-SWAP")
    elif venue == "hyperliquid":
        base = os.path.join(root, "hyperliquid", "events", "BTC")
    else:
        raise SystemExit("unknown venue " + str(venue))
    files = []
    for dirpath, _dirnames, filenames in os.walk(base):
        for name in filenames:
            if name.endswith(".avro"):
                files.append(os.path.join(dirpath, name))
    files.sort()
    labels = [lab for lab, _step in STEPS]
    log_steps = [math.log1p(step) for _lab, step in STEPS]
    anchors = [0] * len(STEPS)
    log_p0 = None
    prev_price = None
    buckets = {}
    for path in files:
        meta, nrec, ev, trades = decode_okx(path) if venue == "okx" else decode_hl(path)
        ws = int(meta.get("window_start_ns", b"0"))
        we = int(meta.get("window_end_ns", b"0"))
        dec = 0
        for j in range(1, len(trades)):
            if trades[j][0] < trades[j - 1][0]:
                dec += 1
        trades.sort(key=lambda t: (t[0], t[1]))
        first_rts = trades[0][0] if trades else 0
        last_rts = trades[-1][0] if trades else 0
        print(
            "#FILE\t%s\t%s\t%d\t%d\t%d\t%d\t%d\t%d\t%d\t%d\t%d\t%d\t%d"
            % (venue, path, ws, we, nrec, ev[1], ev[2], ev[3], ev[0], len(trades), first_rts, last_rts, dec),
            flush=True,
        )
        for rts, ts, price, size, side in trades:
            if log_p0 is None:
                log_p0 = math.log(price)
            minute = rts // 60000000000
            b = buckets.get(minute)
            if b is None:
                am = 0.0 if prev_price is None else abs(price - prev_price)
                b = [price, price, price, price, 1, size, size if side == 1 else 0.0,
                     size if side == 2 else 0.0, am] + [0] * (2 * len(STEPS))
                buckets[minute] = b
            else:
                if price > b[1]:
                    b[1] = price
                if price < b[2]:
                    b[2] = price
                b[3] = price
                b[4] += 1
                b[5] += size
                if side == 1:
                    b[6] += size
                elif side == 2:
                    b[7] += size
                b[8] += abs(price - prev_price)
            log_price = math.log(price)
            for j, log_step in enumerate(log_steps):
                posf = (log_price - log_p0) / log_step
                anc = anchors[j]
                if posf >= anc + 1:
                    k = int(math.floor(posf - anc))
                    b[9 + 2 * j] += k
                    anchors[j] = anc + k
                elif posf <= anc - 1:
                    k = int(math.floor(anc - posf))
                    b[10 + 2 * j] += k
                    anchors[j] = anc - k
            prev_price = price
    cols = ["minute", "open", "high", "low", "close", "trades", "volume",
            "buy_volume", "sell_volume", "abs_move"]
    for lab in labels:
        cols.append("up_" + lab)
        cols.append("down_" + lab)
    print("#COLUMNS\t" + ",".join(cols), flush=True)
    for minute in sorted(buckets):
        b = buckets[minute]
        vals = []
        for idx, v in enumerate(b):
            if idx in (0, 1, 2, 3, 5, 6, 7, 8):
                vals.append(format(float(v), ".12g"))
            else:
                vals.append(str(int(v)))
        print(str(minute) + "," + ",".join(vals), flush=True)


if __name__ == "__main__":
    main()
'''


def fmt_minute(m) -> str:
    return pd.Timestamp(int(m), unit="m", tz="UTC").strftime("%Y-%m-%d %H:%M")


def fmt_ns(value) -> str:
    if value is None or not np.isfinite(float(value)) or float(value) == 0:
        return ""
    return pd.Timestamp(int(value), unit="ns", tz="UTC").strftime("%Y-%m-%d %H:%M:%S")


def run_worker(venue: str, args: argparse.Namespace) -> str:
    if args.local_root:
        cmd = [sys.executable, "-", "--venue", venue, "--root", args.local_root]
        proc = subprocess.run(cmd, input=WORKER.encode(), stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE, check=False)
    else:
        remote_cmd = "python3 - --venue %s --root %s" % (venue, args.remote_root)
        cmd = ["ssh", "-o", "BatchMode=yes", args.ssh_host, remote_cmd]
        proc = subprocess.run(cmd, input=WORKER.encode(), stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE, check=False)
    if proc.returncode != 0:
        raise RuntimeError("worker failed for %s: %s" % (venue, proc.stderr.decode()[-2000:]))
    return proc.stdout.decode()


def extract_all(args: argparse.Namespace) -> None:
    all_bars = []
    file_rows = []
    for venue in VENUES:
        text = run_worker(venue, args)
        file_meta = []
        csv_lines = []
        saw_columns = False
        for line in text.splitlines():
            if line.startswith("#FILE\t"):
                file_meta.append(line.split("\t"))
            elif line.startswith("#COLUMNS\t"):
                csv_lines.append(line.split("\t", 1)[1])
                saw_columns = True
            elif line and saw_columns:
                csv_lines.append(line)
        if not csv_lines:
            raise RuntimeError("no minute data for " + venue)
        bars = pd.read_csv(io.StringIO("\n".join(csv_lines)))
        bars.insert(0, "venue", venue)
        all_bars.append(bars)
        for parts in file_meta:
            file_rows.append({
                "venue": parts[1],
                "path": parts[2],
                "window_start_ns": int(parts[3]),
                "window_end_ns": int(parts[4]),
                "total_rows": int(parts[5]),
                "snapshot_rows": int(parts[6]),
                "book_rows": int(parts[7]),
                "trade_rows": int(parts[8]),
                "reserved_rows": int(parts[9]),
                "trades": int(parts[10]),
                "first_rts_ns": int(parts[11]),
                "last_rts_ns": int(parts[12]),
                "rts_decreases": int(parts[13]),
            })
        print("extracted %s: %d files, %d minute rows" % (venue, len(file_meta), len(bars)), flush=True)
    bars_df = pd.concat(all_bars, ignore_index=True)
    bars_df = bars_df.sort_values(["venue", "minute"]).reset_index(drop=True)
    bars_df.to_csv(OUT / "tick_grid_minute_bars.csv", index=False)
    files_df = pd.DataFrame(file_rows)
    build_inventory_and_gaps(bars_df, files_df)


def build_inventory_and_gaps(bars_df: pd.DataFrame, files_df: pd.DataFrame) -> None:
    inv_rows = []
    gap_rows = []
    for venue in VENUES:
        sub = bars_df[bars_df.venue == venue].sort_values("minute")
        ven_files = files_df[files_df.venue == venue].sort_values("window_start_ns")
        if sub.empty:
            continue
        start = int(sub.minute.min())
        end = int(sub.minute.max())
        active = set(sub.minute.astype(int))
        missing = [m for m in range(start, end + 1) if m not in active]
        run = []
        for m in missing + [None]:
            if m is not None and run and m == run[-1] + 1:
                run.append(m)
            else:
                if run:
                    gap_rows.append({
                        "venue": venue,
                        "kind": "no_trades_minutes",
                        "start_utc": fmt_minute(run[0]),
                        "end_utc": fmt_minute(run[-1]),
                        "minutes": len(run),
                    })
                run = [m] if m is not None else []
        if len(ven_files) > 0:
            intervals = sorted(zip(ven_files.window_start_ns, ven_files.window_end_ns))
            cur_end = intervals[0][1]
            for ws, we in intervals[1:]:
                if ws > cur_end and ws - cur_end >= 1_000_000_000:
                    gap_rows.append({
                        "venue": venue,
                        "kind": "uncovered_files",
                        "start_utc": fmt_ns(ws),
                        "end_utc": fmt_ns(cur_end),
                        "minutes": (ws - cur_end) / 60e9,
                    })
                if we > cur_end:
                    cur_end = we
        path = ven_files.path.iloc[0] if len(ven_files) else ""
        base_path = path.rsplit("/2026/", 1)[0] if "/2026/" in path else path
        inv_rows.append({
            "venue": venue,
            "source_path": base_path,
            "files": len(ven_files),
            "event_rows": int(ven_files.total_rows.sum()),
            "snapshot_rows": int(ven_files.snapshot_rows.sum()),
            "book_rows": int(ven_files.book_rows.sum()),
            "trade_rows": int(ven_files.trade_rows.sum()),
            "reserved_rows": int(ven_files.reserved_rows.sum()),
            "trades": int(ven_files.trades.sum()),
            "rts_order_decreases": int(ven_files.rts_decreases.sum()),
            "window_start_ns": int(ven_files.window_start_ns.min()),
            "window_end_ns": int(ven_files.window_end_ns.max()),
            "trade_first_ns": int(ven_files.first_rts_ns.min()),
            "trade_last_ns": int(ven_files.last_rts_ns.max()),
            "first_minute_utc": fmt_minute(start),
            "last_minute_utc": fmt_minute(end),
            "covered_minutes": len(range(start, end + 1)),
            "active_minutes": len(active),
            "missing_minutes": len(missing),
            "gap_count": len(missing),
        })
    inv_df = pd.DataFrame(inv_rows)
    inv_df.to_csv(OUT / "tick_grid_inventory.csv", index=False)
    gaps_df = pd.DataFrame(gap_rows, columns=["venue", "kind", "start_utc", "end_utc", "minutes"])
    gaps_df.to_csv(OUT / "tick_grid_gaps.csv", index=False)


def spearman_ic(x: pd.Series, y: pd.Series, mask: pd.Series) -> float:
    a = x[mask]
    b = y[mask]
    ok = a.notna() & b.notna() & np.isfinite(a.astype(float)) & np.isfinite(b.astype(float))
    a = a[ok]
    b = b[ok]
    if len(a) < 20 or a.nunique() < 2 or b.nunique() < 2:
        return np.nan
    return float(a.rank(method="average").corr(b.rank(method="average")))


def r2_linear(features: pd.DataFrame, target: pd.Series, train: pd.Series, test: pd.Series) -> float:
    ok_tr = train & target.notna() & np.isfinite(target.astype(float))
    ok_te = test & target.notna() & np.isfinite(target.astype(float))
    for col in features.columns:
        ok_tr &= np.isfinite(features[col].astype(float))
        ok_te &= np.isfinite(features[col].astype(float))
    if ok_tr.sum() < 30 or ok_te.sum() < 20:
        return np.nan
    x_tr = features.loc[ok_tr].to_numpy(float)
    x_te = features.loc[ok_te].to_numpy(float)
    y_tr = target.loc[ok_tr].to_numpy(float)
    y_te = target.loc[ok_te].to_numpy(float)
    mu = x_tr.mean(axis=0)
    sd = x_tr.std(axis=0)
    sd[sd == 0] = 1.0
    xtr = np.column_stack([np.ones(len(x_tr)), (x_tr - mu) / sd])
    xte = np.column_stack([np.ones(len(x_te)), (x_te - mu) / sd])
    coef, *_ = np.linalg.lstsq(xtr, y_tr, rcond=None)
    pred = xte @ coef
    sse = float(np.sum((y_te - pred) ** 2))
    sst = float(np.sum((y_te - y_te.mean()) ** 2))
    if sst <= 0:
        return np.nan
    return 1.0 - sse / sst


def build_venue_frame(bars: pd.DataFrame, venue: str):
    sub = bars[bars.venue == venue].sort_values("minute")
    start = int(sub.minute.min())
    end = int(sub.minute.max())
    idx = pd.RangeIndex(start, end + 1, name="minute")
    sub = sub.set_index("minute").reindex(idx)
    has_trade = sub["trades"].fillna(0) > 0
    close = sub["close"]
    high = sub["high"]
    low = sub["low"]
    prev_close = close.shift(1)
    tr = pd.concat([high - low, (high - prev_close).abs(), (low - prev_close).abs()], axis=1).max(axis=1)
    valid14 = has_trade.astype(float).rolling(ATR_LEN, min_periods=ATR_LEN).min() == 1
    atr = tr.ewm(alpha=1.0 / ATR_LEN, adjust=False, min_periods=ATR_LEN).mean().where(valid14)
    atr_pct = atr / close * 100.0
    frame = pd.DataFrame(index=idx)
    frame["has_trade"] = has_trade
    frame["open"] = sub["open"]
    frame["high"] = high
    frame["low"] = low
    frame["close"] = close
    frame["trades"] = sub["trades"].fillna(0)
    frame["abs_move"] = sub["abs_move"]
    frame["atr_pct"] = atr_pct
    for lab, _step in STEP_LABELS:
        frame["up_" + lab] = sub["up_" + lab].fillna(0)
        frame["down_" + lab] = sub["down_" + lab].fillna(0)
    split_min = int(start + 0.7 * (end - start))
    return frame, start, split_min


def train_label_mask(index, split_min: int, horizon_min: int) -> pd.Series:
    """Training samples whose full future label window ends at/before split_min."""
    return pd.Series(index <= split_min - horizon_min, index=index)


def analyze(args: argparse.Namespace) -> None:
    bars = pd.read_csv(OUT / "tick_grid_minute_bars.csv")
    inv = pd.read_csv(OUT / "tick_grid_inventory.csv")
    gaps = pd.read_csv(OUT / "tick_grid_gaps.csv") if (OUT / "tick_grid_gaps.csv").exists() else pd.DataFrame(
        columns=["venue", "kind", "start_utc", "end_utc", "minutes"])
    sensitivity_rows = []
    state_rows = []
    baseline_rows = []
    forward_rows = []
    for venue in VENUES:
        if venue not in set(bars.venue):
            continue
        frame, start, split_min = build_venue_frame(bars, venue)
        split_utc = fmt_minute(split_min)
        hv = frame["has_trade"].astype(float)
        for W in WINDOWS:
            valid_feat = (
                (hv.rolling(W, min_periods=W).min() == 1)
                & frame["close"].shift(W).notna()
                & frame["close"].notna()
            )
            train_time = pd.Series(frame.index <= split_min, index=frame.index)
            test_time = ~train_time
            abs_move_sum = frame["abs_move"].rolling(W, min_periods=W).sum()
            er = (frame["close"] - frame["close"].shift(W)).abs() / abs_move_sum.replace(0, np.nan)
            past_dir = np.sign(frame["close"] - frame["close"].shift(W))
            er_q30 = float(er[train_time & valid_feat].quantile(0.30))
            er_q70 = float(er[train_time & valid_feat].quantile(0.70))
            atr_series = frame["atr_pct"]
            atr_q30 = float(atr_series[train_time & valid_feat].quantile(0.30))
            atr_q70 = float(atr_series[train_time & valid_feat].quantile(0.70))
            valid_all = valid_feat & atr_series.notna() & er.notna()
            for name, H in HORIZONS:
                close_fwd = frame["close"].shift(-H)
                max_fwd = frame["high"].rolling(H, min_periods=H).max().shift(-H)
                min_fwd = frame["low"].rolling(H, min_periods=H).min().shift(-H)
                future_valid = hv.rolling(H, min_periods=H).min().shift(-H) == 1
                ret_bps = (close_fwd / frame["close"] - 1.0) * 1e4
                rng_pct = (max_fwd - min_fwd) / frame["close"] * 100.0
                future_dir = np.sign(ret_bps)
                ok_dir = (past_dir != 0) & (future_dir != 0) & ret_bps.notna()
                cont = pd.Series(np.where(ok_dir, (future_dir == past_dir).astype(float), np.nan),
                                 index=frame.index)
                valid_h = valid_all & future_valid & ret_bps.notna() & rng_pct.notna()
                tr_h = valid_h & train_label_mask(frame.index, split_min, H)
                te_h = valid_h & test_time
                for period, mask in [("train", tr_h), ("test", te_h)]:
                    if mask.sum() > 0:
                        r = ret_bps[mask]
                        g = rng_pct[mask]
                        d = cont[mask]
                        forward_rows.append({
                            "venue": venue,
                            "window_min": W,
                            "horizon": name,
                            "period": period,
                            "n": int(mask.sum()),
                            "ret_mean_bps": float(r.mean()),
                            "ret_median_bps": float(r.median()),
                            "ret_q10_bps": float(r.quantile(0.10)),
                            "ret_q90_bps": float(r.quantile(0.90)),
                            "range_mean_pct": float(g.mean()),
                            "range_median_pct": float(g.median()),
                            "range_q10_pct": float(g.quantile(0.10)),
                            "range_q90_pct": float(g.quantile(0.90)),
                            "dir_cont": float(d.mean()) if d.notna().any() else np.nan,
                            "dir_cont_up": float(cont[mask & (past_dir > 0)].mean()) if (mask & (past_dir > 0)).any() else np.nan,
                            "dir_cont_down": float(cont[mask & (past_dir < 0)].mean()) if (mask & (past_dir < 0)).any() else np.nan,
                        })
            for lab, step in STEP_LABELS:
                up = frame["up_" + lab].rolling(W, min_periods=W).sum()
                down = frame["down_" + lab].rolling(W, min_periods=W).sum()
                fills = up + down
                drift = (up - down).abs()
                pairs = (fills - drift) / 2.0
                purity = (2.0 * pairs / fills.where(fills > 0))
                grid_dir = np.sign(up - down)
                feat = pd.DataFrame(index=frame.index)
                feat["grid_fills"] = fills
                feat["grid_net_drift"] = drift
                feat["grid_pairs"] = pairs
                feat["grid_chop_purity"] = purity
                feat["atr_pct"] = atr_series
                feat["er"] = er
                base_mask = valid_feat & fills.notna() & drift.notna() & purity.notna()
                fills_q30 = float(fills[base_mask & train_time].quantile(0.30))
                fills_q70 = float(fills[base_mask & train_time].quantile(0.70))
                drift_q70 = float(drift[base_mask & train_time].quantile(0.70))
                purity_q70 = float(purity[base_mask & train_time].quantile(0.70))
                for name, H in HORIZONS:
                    close_fwd = frame["close"].shift(-H)
                    max_fwd = frame["high"].rolling(H, min_periods=H).max().shift(-H)
                    min_fwd = frame["low"].rolling(H, min_periods=H).min().shift(-H)
                    future_valid = hv.rolling(H, min_periods=H).min().shift(-H) == 1
                    ret_bps = (close_fwd / frame["close"] - 1.0) * 1e4
                    rng_pct = (max_fwd - min_fwd) / frame["close"] * 100.0
                    future_dir = np.sign(ret_bps)
                    ok_dir = (past_dir != 0) & (future_dir != 0) & ret_bps.notna()
                    cont = pd.Series(np.where(ok_dir, (future_dir == past_dir).astype(float), np.nan),
                                     index=frame.index)
                    ok_gdir = (grid_dir != 0) & (future_dir != 0) & ret_bps.notna()
                    grid_cont = pd.Series(np.where(ok_gdir, (future_dir == grid_dir).astype(float), np.nan),
                                          index=frame.index)
                    valid_h = base_mask & future_valid & ret_bps.notna() & rng_pct.notna()
                    tr_h = valid_h & train_label_mask(frame.index, split_min, H)
                    te_h = valid_h & test_time
                    high_mask = fills >= fills_q70
                    low_mask = fills <= fills_q30
                    dir_te = cont[te_h].mean() if cont[te_h].notna().any() else np.nan
                    gdir_te = grid_cont[te_h].mean() if grid_cont[te_h].notna().any() else np.nan
                    sensitivity_rows.append({
                        "venue": venue,
                        "window_min": W,
                        "step_pct": step,
                        "horizon": name,
                        "split_utc": split_utc,
                        "n_train": int(tr_h.sum()),
                        "n_test": int(te_h.sum()),
                        "mean_fills_train": float(fills[tr_h].mean()),
                        "mean_fills_test": float(fills[te_h].mean()),
                        "mean_drift_test": float(drift[te_h].mean()),
                        "mean_pairs_test": float(pairs[te_h].mean()),
                        "mean_purity_test": float(purity[te_h].mean()),
                        "ic_fills_range_train": spearman_ic(fills, rng_pct, tr_h),
                        "ic_fills_range_test": spearman_ic(fills, rng_pct, te_h),
                        "ic_fills_ret_train": spearman_ic(fills, ret_bps, tr_h),
                        "ic_fills_ret_test": spearman_ic(fills, ret_bps, te_h),
                        "ic_purity_range_train": spearman_ic(purity, rng_pct, tr_h),
                        "ic_purity_range_test": spearman_ic(purity, rng_pct, te_h),
                        "ic_drift_range_test": spearman_ic(drift, rng_pct, te_h),
                        "ic_purity_ret_test": spearman_ic(purity, ret_bps, te_h),
                        "ic_drift_ret_test": spearman_ic(drift, ret_bps, te_h),
                        "dir_cont_train": float(cont[tr_h].mean()),
                        "dir_cont_test": float(dir_te),
                        "grid_dir_cont_test": float(gdir_te),
                        "fills_high_low_range_test": float(rng_pct[te_h & high_mask].mean() - rng_pct[te_h & low_mask].mean()),
                        "fills_high_low_ret_test": float(ret_bps[te_h & high_mask].mean() - ret_bps[te_h & low_mask].mean()),
                        "fills_high_dir_cont_test": float(cont[te_h & high_mask].mean()),
                        "fills_low_dir_cont_test": float(cont[te_h & low_mask].mean()),
                    })
                    states = [
                        ("fills_low", base_mask & (fills <= fills_q30)),
                        ("fills_high", base_mask & (fills >= fills_q70)),
                        ("drift_high", base_mask & (drift >= drift_q70)),
                        ("purity_high", base_mask & (purity >= purity_q70)),
                        ("er_low", valid_feat & (er <= er_q30)),
                        ("er_high", valid_feat & (er >= er_q70)),
                        ("atr_low", valid_feat & atr_series.notna() & (atr_series <= atr_q30)),
                        ("atr_high", valid_feat & atr_series.notna() & (atr_series >= atr_q70)),
                    ]
                    train_H = train_label_mask(frame.index, split_min, H)
                    for state_name, smask in states:
                        for period, tmask in [("train", train_H), ("test", test_time)]:
                            mask = smask & tmask & future_valid & ret_bps.notna() & rng_pct.notna()
                            if state_name not in ("er_low", "er_high", "atr_low", "atr_high"):
                                mask &= base_mask
                            if mask.sum() == 0:
                                continue
                            r = ret_bps[mask]
                            g = rng_pct[mask]
                            d = cont[mask]
                            gd = grid_cont[mask]
                            state_rows.append({
                                "venue": venue,
                                "window_min": W,
                                "step_pct": step,
                                "horizon": name,
                                "period": period,
                                "state": state_name,
                                "n": int(mask.sum()),
                                "ret_mean_bps": float(r.mean()),
                                "ret_median_bps": float(r.median()),
                                "ret_q10_bps": float(r.quantile(0.10)),
                                "ret_q90_bps": float(r.quantile(0.90)),
                                "range_mean_pct": float(g.mean()),
                                "dir_cont": float(d.mean()) if d.notna().any() else np.nan,
                                "grid_dir_cont": float(gd.mean()) if gd.notna().any() else np.nan,
                            })
                    common = valid_feat & fills.notna() & drift.notna() & purity.notna() & atr_series.notna() & er.notna() & future_valid & ret_bps.notna() & rng_pct.notna()
                    tr_c = common & train_label_mask(frame.index, split_min, H)
                    te_c = common & test_time
                    fdf = pd.DataFrame(index=frame.index)
                    fdf["atr_pct"] = atr_series
                    fdf["er"] = er
                    fdf["grid_fills"] = fills.fillna(0.0)
                    fdf["grid_net_drift"] = drift.fillna(0.0)
                    fdf["grid_chop_purity"] = purity.fillna(0.0)
                    cols = {
                        "atr": ["atr_pct"],
                        "er": ["er"],
                        "fills": ["grid_fills"],
                        "grid": ["grid_fills", "grid_net_drift", "grid_chop_purity"],
                        "atr_fills": ["atr_pct", "grid_fills"],
                        "atr_grid": ["atr_pct", "grid_fills", "grid_net_drift", "grid_chop_purity"],
                        "atr_er_grid": ["atr_pct", "er", "grid_fills", "grid_net_drift", "grid_chop_purity"],
                    }
                    r2_range = {k: r2_linear(fdf[v], rng_pct, tr_c, te_c) for k, v in cols.items()}
                    r2_range_tr = {k: r2_linear(fdf[v], rng_pct, tr_c, tr_c) for k, v in cols.items()}
                    r2_ret = {k: r2_linear(fdf[v], ret_bps, tr_c, te_c) for k, v in cols.items()}
                    r2_atr_er = r2_linear(fdf[["atr_pct", "er"]], rng_pct, tr_c, te_c)
                    baseline_rows.append({
                        "venue": venue, "window_min": W, "step_pct": step, "horizon": name,
                        "n_train_baseline": int(tr_c.sum()), "n_test_baseline": int(te_c.sum()),
                        "corr_fills_atr_train": float(fills[tr_c].rank().corr(atr_series[tr_c].rank())),
                        "corr_purity_inv_er_train": float(purity[tr_c].rank().corr((1.0 - er[tr_c]).rank())),
                        "ic_grid_fills_range_train": spearman_ic(fills, rng_pct, tr_c),
                        "ic_grid_fills_range_test": spearman_ic(fills, rng_pct, te_c),
                        "ic_grid_purity_range_test": spearman_ic(purity, rng_pct, te_c),
                        "ic_atr_range_train": spearman_ic(atr_series, rng_pct, tr_c),
                        "ic_atr_range_test": spearman_ic(atr_series, rng_pct, te_c),
                        "ic_er_range_train": spearman_ic(er, rng_pct, tr_c),
                        "ic_er_range_test": spearman_ic(er, rng_pct, te_c),
                        "ic_grid_fills_ret_test": spearman_ic(fills, ret_bps, te_c),
                        "ic_atr_ret_test": spearman_ic(atr_series, ret_bps, te_c),
                        "ic_er_ret_test": spearman_ic(er, ret_bps, te_c),
                        "r2_range_atr_test": r2_range["atr"],
                        "r2_range_er_test": r2_range["er"],
                        "r2_range_fills_test": r2_range["fills"],
                        "r2_range_grid_test": r2_range["grid"],
                        "r2_range_atr_fills_test": r2_range["atr_fills"],
                        "r2_range_atr_grid_test": r2_range["atr_grid"],
                        "r2_range_atr_er_grid_test": r2_range["atr_er_grid"],
                        "delta_r2_range_atr_fills_minus_atr_test": r2_range["atr_fills"] - r2_range["atr"],
                        "delta_r2_range_atr_grid_minus_atr_test": r2_range["atr_grid"] - r2_range["atr"],
                        "delta_r2_range_atr_er_grid_minus_atr_er_test": r2_range["atr_er_grid"] - r2_atr_er,
                        "delta_r2_range_atr_fills_minus_atr_train": r2_range_tr["atr_fills"] - r2_range_tr["atr"],
                        "delta_r2_range_atr_grid_minus_atr_train": r2_range_tr["atr_grid"] - r2_range_tr["atr"],
                        "r2_ret_atr_test": r2_ret["atr"],
                        "r2_ret_fills_test": r2_ret["fills"],
                        "r2_ret_grid_test": r2_ret["grid"],
                        "r2_ret_atr_fills_test": r2_ret["atr_fills"],
                        "r2_ret_atr_grid_test": r2_ret["atr_grid"],
                        "delta_r2_ret_atr_fills_minus_atr_test": r2_ret["atr_fills"] - r2_ret["atr"],
                        "delta_r2_ret_atr_grid_minus_atr_test": r2_ret["atr_grid"] - r2_ret["atr"],
                    })
    sens_df = pd.DataFrame(sensitivity_rows)
    state_df = pd.DataFrame(state_rows)
    base_df = pd.DataFrame(baseline_rows)
    fwd_df = pd.DataFrame(forward_rows)
    sens_df.to_csv(OUT / "tick_grid_sensitivity.csv", index=False)
    state_df.to_csv(OUT / "tick_grid_state_buckets.csv", index=False)
    base_df.to_csv(OUT / "tick_grid_baseline_compare.csv", index=False)
    fwd_df.to_csv(OUT / "tick_grid_forward_stats.csv", index=False)
    write_report(inv, gaps, sens_df, state_df, base_df, fwd_df)


def md_table(df: pd.DataFrame, floatfmt: str = "{:.3f}") -> str:
    if df.empty:
        return "（无数据）"
    cols = list(df.columns)
    lines = ["| " + " | ".join(str(c) for c in cols) + " |",
             "| " + " | ".join(["---"] * len(cols)) + " |"]
    for _, row in df.iterrows():
        vals = []
        for c in cols:
            v = row[c]
            if isinstance(v, (float, np.floating)):
                if not np.isfinite(v):
                    vals.append("NaN")
                else:
                    vals.append(floatfmt.format(float(v)))
            else:
                vals.append(str(v))
        lines.append("| " + " | ".join(vals) + " |")
    return "\n".join(lines)


def write_report(inv, gaps, sens, states, base, fwd) -> None:
    lines = []
    lines.append("# Tick 级迟滞网格状态识别与预测力验证（OKX / Hyperliquid BTC）")
    lines.append("")
    lines.append("数据快照：%s UTC。全部逐笔来自 62 服务器 `/root/market_data` 原始 Avro（只读），回放时钟使用 `receivedTimestampNs`，不使用任何 OHLC 路径假设。" % pd.Timestamp.utcnow().strftime("%Y-%m-%d %H:%M"))
    lines.append("")
    lines.append("## 结论")
    lines.append("")
    conclusion_idx = len(lines)
    lines.append("__CONCLUSION__")
    lines.append("")
    lines.append("## 1. 数据来源、范围、行数与缺口")
    lines.append("")
    lines.append("原始路径：")
    lines.append("")
    for _, row in inv.iterrows():
        lines.append("- `%s` 下的 BTC 事件文件（`*.avro`），通过 `ssh asia-server` 只读扫描。" % row["source_path"])
    lines.append("")
    show = pd.DataFrame({
        "venue": inv["venue"],
        "files": inv["files"],
        "event_rows": inv["event_rows"],
        "snapshot/book/trade": inv["snapshot_rows"].astype(str) + "/" + inv["book_rows"].astype(str) + "/" + inv["trade_rows"].astype(str),
        "trades": inv["trades"],
        "trade_range_utc": [fmt_ns(a) + " → " + fmt_ns(b) for a, b in zip(inv["trade_first_ns"], inv["trade_last_ns"])],
        "covered_min": inv["covered_minutes"],
        "active_min": inv["active_minutes"],
        "missing_min": inv["missing_minutes"],
        "rts_order_decreases": inv["rts_order_decreases"],
    })
    lines.append(md_table(show, "{:.0f}"))
    lines.append("")
    lines.append("字段说明：OKX `snapshot/book/trade` 对应 Snapshot/L2Update/Trade；Hyperliquid 对应 L2Book/Bbo/Trade。每个 15 分钟事件窗口文件按文件名排序，文件内逐笔按 `receivedTimestampNs` 排序后重放。")
    lines.append("")
    if gaps.empty:
        lines.append("缺口：按分钟统计无逐笔分钟为 0，事件文件窗口也无未覆盖区间。")
    else:
        lines.append("缺口（`out/tick_grid_gaps.csv`）：")
        lines.append("")
        lines.append(md_table(gaps, "{:.1f}"))
        lines.append("")
        lines.append("（事件文件 finalize 边界的亚秒级窗口抖动不计为缺口；以上为分钟级无成交区间和 >=1s 的文件覆盖缺口。）")
    lines.append("")
    lines.append("## 2. 定义与无未来函数检查")
    lines.append("")
    lines.append("- 样本时间轴：逐笔按 `receivedTimestampNs` 分到 UTC 1 分钟桶；`close[t]` 为该分钟最后一笔成交价，`high/low` 为该分钟逐笔最高/最低价。")
    lines.append("- 迟滞网格：每笔成交价 `px`、步长 `step`（0.05/0.10/0.15/0.25/0.50%）、首笔价 `p0`，`pos=log(px/p0)/log(1+step)`；维护整数锚位 `anchor`，仅当 `pos>=anchor+1` 或 `pos<=anchor-1` 时触发穿越并更新 `anchor`，触发次数按分钟累加。")
    lines.append("- 窗口 `W=15/30/60m`：`fills=up+down`，`net_drift=|up-down|`，`pairs=(fills-net_drift)/2`，`chop_purity=2*pairs/fills`。")
    lines.append("- 对照：`ATR%(14)` 用 1m 逐笔 OHLC 的 Wilder ATR/close；`ER_W` 用同一 `W` 分钟逐笔路径 `|close[t]-close[t-W]| / sum|逐笔价格变化|`。")
    lines.append("- 未来标签：只用 `t+1..t+H` 分钟（`H=5/15/60/240`）：`ret=(close[t+H]/close[t]-1)*1e4`，`range=(max high - min low)/close[t]*100`，方向延续 `sign(ret)==sign(close[t]-close[t-W])`。")
    lines.append("- 训练/测试：每品种按完整分钟时间轴 70/30 切分；训练样本要求完整未来标签窗口落在切分点前（`t+H <= split_min`，按 horizon purge H 分钟），测试样本从 `t > split_min` 开始，训练/测试标签窗口不重叠；所有分位阈值和回归系数只用训练段，测试段只做样本外评估。")
    lines.append("")
    split_df = sens.drop_duplicates("venue")[["venue", "split_utc"]]
    lines.append("切分时间点：" + "；".join("%s = %s UTC" % (r["venue"], r["split_utc"]) for _, r in split_df.iterrows()) + "。")
    lines.append("")
    lines.append("## 3. 未来 5m/15m/1h/4h 总体分布")
    lines.append("")
    fshow = fwd[(fwd.period == "test") & (fwd.window_min == 30)].copy()
    fshow = fshow[["venue", "horizon", "n", "ret_mean_bps", "ret_median_bps", "ret_q10_bps", "ret_q90_bps", "range_mean_pct", "dir_cont"]]
    lines.append("样本口径：`W=30m` 测试段；完整 `train/test` 与 `W=15/60m` 见 `out/tick_grid_forward_stats.csv`。")
    lines.append("")
    lines.append(md_table(fshow, "{:.2f}"))
    lines.append("")
    lines.append("## 4. step × W 敏感性（测试集）")
    lines.append("")
    lines.append("完整 120 行明细（含 4 个 horizon、train/test 对照）见 `out/tick_grid_sensitivity.csv`。下表列出各 `venue×W×step` 在 `15m` 与 `1h` 的样本外结果；`fills_range_lift` 为训练 q70 高 fills 桶减 q30 低 fills 桶的未来振幅均值差（百分点）。")
    lines.append("")
    sshow = sens[["venue", "window_min", "step_pct", "horizon", "n_test", "mean_fills_test", "mean_purity_test",
                  "ic_fills_range_train", "ic_fills_range_test", "ic_fills_ret_test", "fills_high_low_range_test",
                  "dir_cont_test", "grid_dir_cont_test"]].copy()
    sshow = sshow[(sshow.horizon == "15m") | (sshow.horizon == "1h")]
    lines.append(md_table(sshow, "{:.3f}"))
    lines.append("")
    lines.append("## 5. ATR% / ER 对照与增量预测力")
    lines.append("")
    lines.append("完整 `venue×W×step×horizon` 见 `out/tick_grid_baseline_compare.csv`。下表固定 `step=0.15%`，列出测试集 Spearman IC 与线性模型样本外 R²（目标为未来振幅和未来收益）；ΔR² 为正表示网格特征在 ATR%/ER 之上带来样本外增量。")
    lines.append("")
    bshow = base[(base.step_pct == 0.0015) & (base.horizon.isin(["15m", "1h"]))].copy()
    bshow = bshow[["venue", "window_min", "horizon", "n_train_baseline", "n_test_baseline",
                   "corr_fills_atr_train", "ic_grid_fills_range_test", "ic_atr_range_test", "ic_er_range_test",
                   "r2_range_atr_test", "r2_range_fills_test", "r2_range_atr_fills_test",
                   "delta_r2_range_atr_fills_minus_atr_test", "delta_r2_range_atr_grid_minus_atr_test",
                   "delta_r2_range_atr_er_grid_minus_atr_er_test", "ic_grid_fills_ret_test", "ic_atr_ret_test",
                   "delta_r2_ret_atr_grid_minus_atr_test"]]
    lines.append(md_table(bshow, "{:.4f}"))
    lines.append("")
    lines.append("不同 step 的增量稳定性（测试集 ΔR² 范围）：")
    lines.append("")
    agg_rows = []
    for (venue, W, horizon), g in base[base.horizon.isin(["15m", "1h"])].groupby(["venue", "window_min", "horizon"]):
        agg_rows.append({
            "venue": venue,
            "window_min": W,
            "horizon": horizon,
            "delta_atr_fills_range_min": float(g["delta_r2_range_atr_fills_minus_atr_test"].min()),
            "delta_atr_fills_range_max": float(g["delta_r2_range_atr_fills_minus_atr_test"].max()),
            "delta_atr_grid_range_min": float(g["delta_r2_range_atr_grid_minus_atr_test"].min()),
            "delta_atr_grid_range_max": float(g["delta_r2_range_atr_grid_minus_atr_test"].max()),
            "delta_atr_er_grid_range_min": float(g["delta_r2_range_atr_er_grid_minus_atr_er_test"].min()),
            "delta_atr_er_grid_range_max": float(g["delta_r2_range_atr_er_grid_minus_atr_er_test"].max()),
        })
    lines.append(md_table(pd.DataFrame(agg_rows), "{:.4f}"))
    lines.append("")
    lines.append("## 6. 状态桶与方向延续（测试集，step=0.15%）")
    lines.append("")
    st = states[(states.step_pct == 0.0015) & (states.period == "test") & (states.horizon.isin(["15m", "1h"]))]
    st = st[["venue", "window_min", "horizon", "state", "n", "ret_mean_bps", "range_mean_pct", "dir_cont", "grid_dir_cont"]]
    lines.append(md_table(st, "{:.3f}"))
    lines.append("")
    lines.append("## 7. 产物")
    lines.append("")
    lines.append("- `out/tick_grid_inventory.csv` — 各品种文件数、事件/逐笔行数、覆盖分钟与缺口统计")
    lines.append("- `out/tick_grid_gaps.csv` — 缺口区间")
    lines.append("- `out/tick_grid_minute_bars.csv` — 由逐笔接收时钟聚合的 1m 桶（OHLC、成交量、每档 step 穿格计数）")
    lines.append("- `out/tick_grid_forward_stats.csv` — 未来 5m/15m/1h/4h 振幅/收益/方向延续分布")
    lines.append("- `out/tick_grid_sensitivity.csv` — step×W×horizon 全量敏感性")
    lines.append("- `out/tick_grid_state_buckets.csv` — 状态桶明细（fills/drift/purity/ER/ATR，train/test）")
    lines.append("- `out/tick_grid_baseline_compare.csv` — 网格 vs ATR%/ER 的 IC 与样本外 R² 增量")
    lines.append("")
    lines.append("## 8. 局限")
    lines.append("")
    lines.append("- 逐笔只含公开成交，不含盘口/订单流；成交价穿越网格是理想化假设，未计挂单队列、手续费、滑点和部分成交。")
    lines.append("- 数据覆盖约 3 天，70/30 后测试段约 1 天；所有结论受短样本和单一 BTC 行情段限制。")
    lines.append("- 1 分钟采样窗口对 5m 未来标签只有约 30 个训练分钟；4h 未来标签需要长前瞻，边界样本被剔除。")
    lines.append("- ATR%/ER 对照只在可由逐笔重建的 1m OHLC 与逐笔路径上计算，和既有 5m K 线基线口径不完全相同。")
    lines.append("")
    conc = []
    step15 = base[base.step_pct == 0.0015]
    for horizon in ["5m", "15m", "1h", "4h"]:
        h = step15[step15.horizon == horizon]
        if h.empty:
            continue
        dg = h["delta_r2_range_atr_grid_minus_atr_test"]
        dr = h["delta_r2_ret_atr_grid_minus_atr_test"]
        conc.append(
            f"- 未来 {horizon}：样本外振幅 IC `grid_fills` {h['ic_grid_fills_range_test'].median():.3f} vs `ATR%` {h['ic_atr_range_test'].median():.3f} vs `ER` {h['ic_er_range_test'].median():.3f}；"
            f"在 ATR% 上加网格的测试集 ΔR² 中位 {dg.median():.4f}（{int((dg > 0).sum())}/{len(dg)} 组合为正，最大 {dg.max():.4f}）；"
            f"未来收益 IC `grid_fills` {h['ic_grid_fills_ret_test'].median():.3f}，其测试集 ΔR² 正 {int((dr > 0).sum())}/{len(dr)}。"
        )
    fills_atr = sens.dropna(subset=["ic_fills_range_test"])
    corr_med = base[base.horizon.isin(["5m", "15m", "1h"])]["corr_fills_atr_train"].median()
    pur_er_med = base[base.horizon.isin(["5m", "15m", "1h"])]["corr_purity_inv_er_train"].median()
    conc.append(
        f"- 与 ATR%/ER 的关系：训练集 `grid_fills` 与 `ATR%` 的 Spearman 中位 {corr_med:.3f}，`chop_purity` 与 `1-ER` 的中位 {pur_er_med:.3f}；"
        f"网格状态主要复述波动率/路径噪声，未来振幅预测力与 ATR% 同量级但没有稳定超过 ATR%。"
    )
    dir_vals = sens
    conc.append(
        f"- 方向延续：测试集 `dir_cont` 中位 {dir_vals['dir_cont_test'].median():.3f}（范围 {dir_vals['dir_cont_test'].min():.3f}–{dir_vals['dir_cont_test'].max():.3f}），"
        f"`grid_dir_cont` 中位 {dir_vals['grid_dir_cont_test'].median():.3f}（范围 {dir_vals['grid_dir_cont_test'].min():.3f}–{dir_vals['grid_dir_cont_test'].max():.3f}），"
        "贴近 0.5 且训练→测试不稳定；没有发现可交易的方向延续优势。"
    )
    conc.append(
        "- step×W 敏感性：W 越长 fills 越多、purity 越高，但振幅样本外 IC 通常随 W 增长而下降；小 step 触发更多 fills，IC 量级相近。"
        "综合结论：tick 迟滞网格能作为高频波动/震荡状态描述量，但本轮没有稳定增量预测力，不能单独作为方向开关或 alpha 信号。"
    )
    inv_line = "; ".join(
        f"{r['venue']} {int(r['trades']):,} 笔/{int(r['active_minutes'])} 分钟" for _, r in inv.iterrows()
    )
    conc.append(f"- 样本量：{inv_line}；70/30 后测试段各 horizon 约 1.2–1.4k 个 1m 样本（见第 3 节）。局限见第 8 节。")
    lines[conclusion_idx:conclusion_idx + 1] = conc
    text = "\n".join(lines).rstrip() + "\n"
    text = text.replace("`", chr(96))
    (OUT / "tick_grid_report.md").write_text(text, encoding="utf-8")


def self_check() -> None:
    """Verify no future leakage: truncated history reproduces features and labels."""
    bars = pd.read_csv(OUT / "tick_grid_minute_bars.csv")
    checked = 0
    for venue in VENUES:
        if venue not in set(bars.venue):
            continue
        frame, start, split_min = build_venue_frame(bars, venue)
        train_idx = frame.index[frame.index <= split_min]
        test_idx = frame.index[frame.index > split_min]
        if len(train_idx) == 0 or len(test_idx) == 0 or train_idx.max() >= test_idx.min():
            raise AssertionError("bad chronological split for " + venue)
        for _name, H in HORIZONS:
            tr_purged = frame.index[frame.index + H <= split_min]
            if len(tr_purged) == 0 or tr_purged.max() + H > split_min or tr_purged.max() >= test_idx.min():
                raise AssertionError(f"bad purged split for {venue} H={H}")
        cutoff = split_min
        trunc_bars = bars[(bars.venue == venue) & (bars.minute <= cutoff)]
        frame2, _, _ = build_venue_frame(trunc_bars, venue)
        common = frame2.index
        for lab, _step in STEP_LABELS:
            for side in ("up_", "down_"):
                for W in WINDOWS:
                    a = frame.loc[common, side + lab].rolling(W, min_periods=W).sum()
                    b = frame2[side + lab].rolling(W, min_periods=W).sum()
                    if not np.allclose(a.to_numpy(), b.to_numpy(), equal_nan=True):
                        raise AssertionError(f"feature leak {venue} {side}{lab} W={W}")
        for W in WINDOWS:
            abs_a = frame.loc[common, "abs_move"].rolling(W, min_periods=W).sum()
            abs_b = frame2["abs_move"].rolling(W, min_periods=W).sum()
            if not np.allclose(abs_a.to_numpy(), abs_b.to_numpy(), equal_nan=True):
                raise AssertionError(f"ER denominator leak {venue} W={W}")
        if not np.allclose(frame.loc[common, "atr_pct"].to_numpy(), frame2["atr_pct"].to_numpy(), equal_nan=True):
            raise AssertionError("ATR leak " + venue)
        for _name, H in HORIZONS:
            limit = frame2.index <= cutoff - H
            ret_a = ((frame.loc[common, "close"].shift(-H) / frame.loc[common, "close"] - 1.0) * 1e4).loc[limit]
            ret_b = ((frame2["close"].shift(-H) / frame2["close"] - 1.0) * 1e4).loc[limit]
            if not np.allclose(ret_a.to_numpy(), ret_b.to_numpy(), equal_nan=True):
                raise AssertionError(f"forward return leak {venue} H={H}")
            rng_a = ((frame.loc[common, "high"].rolling(H, min_periods=H).max().shift(-H)
                      - frame.loc[common, "low"].rolling(H, min_periods=H).min().shift(-H))
                     / frame.loc[common, "close"] * 100.0).loc[limit]
            rng_b = ((frame2["high"].rolling(H, min_periods=H).max().shift(-H)
                      - frame2["low"].rolling(H, min_periods=H).min().shift(-H))
                     / frame2["close"] * 100.0).loc[limit]
            if not np.allclose(rng_a.to_numpy(), rng_b.to_numpy(), equal_nan=True):
                raise AssertionError(f"forward range leak {venue} H={H}")
        sens_path = OUT / "tick_grid_sensitivity.csv"
        if sens_path.exists():
            sens = pd.read_csv(sens_path)
            hv = frame["has_trade"].astype(float)
            W0 = 30
            lab0 = "015"
            valid_feat = (
                (hv.rolling(W0, min_periods=W0).min() == 1)
                & frame["close"].shift(W0).notna()
                & frame["close"].notna()
            )
            up = frame["up_" + lab0].rolling(W0, min_periods=W0).sum()
            down = frame["down_" + lab0].rolling(W0, min_periods=W0).sum()
            fills = up + down
            drift = (up - down).abs()
            pairs = (fills - drift) / 2.0
            purity = 2.0 * pairs / fills.where(fills > 0)
            base_mask = valid_feat & fills.notna() & drift.notna() & purity.notna()
            for name, H in HORIZONS:
                close_fwd = frame["close"].shift(-H)
                max_fwd = frame["high"].rolling(H, min_periods=H).max().shift(-H)
                min_fwd = frame["low"].rolling(H, min_periods=H).min().shift(-H)
                future_valid = hv.rolling(H, min_periods=H).min().shift(-H) == 1
                ret_bps = (close_fwd / frame["close"] - 1.0) * 1e4
                rng_pct = (max_fwd - min_fwd) / frame["close"] * 100.0
                valid_h = base_mask & future_valid & ret_bps.notna() & rng_pct.notna()
                expected = int((valid_h & train_label_mask(frame.index, split_min, H)).sum())
                old_style = int((valid_h & (frame.index <= split_min)).sum())
                row = sens[
                    (sens["venue"] == venue) & (sens["window_min"] == W0)
                    & (sens["horizon"] == name) & ((sens["step_pct"] - 0.0015).abs() < 1e-12)
                ]
                if len(row) != 1:
                    raise AssertionError(f"missing sensitivity row {venue} {name}")
                if int(row["n_train"].iloc[0]) != expected:
                    raise AssertionError(f"purged training count mismatch {venue} {name}: csv={int(row['n_train'].iloc[0])} expected={expected}")
                if old_style <= expected:
                    raise AssertionError(f"purge boundary has no excluded samples {venue} {name}: old={old_style} expected={expected}")
        checked += 1
    print(f"SELF_CHECK_OK venues={checked} minute_rows={len(bars)}")
def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--ssh-host", default="asia-server")
    parser.add_argument("--remote-root", default="/root/market_data")
    parser.add_argument("--local-root", default=None)
    parser.add_argument("--reuse-minute-bars", action="store_true")
    parser.add_argument("--self-check", action="store_true")
    args = parser.parse_args()
    if args.self_check:
        self_check()
        return
    if not args.reuse_minute_bars:
        extract_all(args)
    analyze(args)


if __name__ == "__main__":
    main()
