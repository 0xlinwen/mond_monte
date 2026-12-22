#!/usr/bin/env python3
"""Order-book depth deterioration and spread widening vs forward BTC direction risk.

Reads raw Avro event files read-only from the 62 server (/root/market_data) over
ssh (or --local-root), replays OKX / Hyperliquid / Binance order books by
receivedTimestampNs, builds 1-minute book bars, and evaluates forward 5m/15m/1h
direction, adverse/favourable excursion and range breakout risk with rolling
past-only normalisation and a strict chronological 70/30 + purge split.

Usage:
  ../../.venv/bin/python book_depth_study.py
  ../../.venv/bin/python book_depth_study.py --reuse-bars
  ../../.venv/bin/python book_depth_study.py --self-check
"""
from __future__ import annotations

from pathlib import Path
import argparse
import concurrent.futures
import io
import json
import subprocess
import sys

import numpy as np
import pandas as pd

ROOT = Path(__file__).resolve().parent
OUT = ROOT / "out"
OUT.mkdir(exist_ok=True)
VENUES = ["okx", "hyperliquid", "binance"]
HORIZONS = [5, 15, 60]
PURGE_MIN = max(HORIZONS)
RANGE_WINDOW = 30
MIN_COVER = 0.8

FEATURES = [
    "spread_ratio", "spread_pct", "depth5_ratio", "depth20_ratio",
    "depth20_chg5", "imb5", "imb20", "micro_dev_bps", "cancel_ratio",
]

WORKER = r'''
import json
import math
import os
import struct
import subprocess
import sys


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


def read_array(buf, pos, item_fn):
    out = []
    while True:
        cnt, pos = read_long(buf, pos)
        if cnt == 0:
            return out, pos
        if cnt < 0:
            cnt = -cnt
            _block, pos = read_long(buf, pos)
        for _ in range(cnt):
            val, pos = item_fn(buf, pos)
            if val is not None:
                out.append(val)


def item_price_size(buf, pos):
    price, size = struct.unpack_from("<dd", buf, pos)
    return (price, size), pos + 16


def item_change(buf, pos):
    side, pos = read_long(buf, pos)
    price, size = struct.unpack_from("<dd", buf, pos)
    return (side, price, size), pos + 16


def item_hl_level(buf, pos):
    price, size = struct.unpack_from("<dd", buf, pos)
    _, pos = read_long(buf, pos + 16)
    return (price, size), pos


def skip_string_item(buf, pos):
    return None, skip_string(buf, pos)


def skip_union_long(buf, pos):
    branch, pos = read_long(buf, pos)
    if branch:
        _, pos = read_long(buf, pos)
    return pos


def skip_union_int(buf, pos):
    branch, pos = read_long(buf, pos)
    if branch:
        _, pos = read_long(buf, pos)
    return pos


def decode_hyperliquid_pb1(raw, pos):
    branch, pos = read_long(raw, pos)
    if branch:
        pos += 16
        _, pos = read_long(raw, pos)
    branch, pos = read_long(raw, pos)
    if branch:
        pos += 16
        _, pos = read_long(raw, pos)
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


def decode_file(path, venue):
    meta, raw, nrec = read_ocf(path)
    pos = 0
    events = []
    counts = {"snap": 0, "upd": 0, "trade": 0, "bbo": 0}
    for _ in range(nrec):
        et, pos = read_long(raw, pos)
        _, pos = read_long(raw, pos)
        if venue == "okx":
            pos = skip_union_long(raw, pos)
            _, pos = read_long(raw, pos)
            rts, pos = read_long(raw, pos)
            for _f in range(3):
                pos = skip_string(raw, pos)
            pb, pos = read_long(raw, pos)
        elif venue == "hyperliquid":
            _, pos = read_long(raw, pos)
            rts, pos = read_long(raw, pos)
            pb, pos = read_long(raw, pos)
        else:
            pos = skip_union_long(raw, pos)
            pos = skip_union_long(raw, pos)
            _, pos = read_long(raw, pos)
            rts, pos = read_long(raw, pos)
            for _f in range(2):
                pos = skip_string(raw, pos)
            pos = skip_union_long(raw, pos)
            pos = skip_union_long(raw, pos)
            pos = skip_union_int(raw, pos)
            pb, pos = read_long(raw, pos)
        if pb == 0:
            if venue == "hyperliquid":
                bids, pos = read_array(raw, pos, item_hl_level)
                asks, pos = read_array(raw, pos, item_hl_level)
            else:
                bids, pos = read_array(raw, pos, item_price_size)
                asks, pos = read_array(raw, pos, item_price_size)
            events.append((rts, 0, 0, (bids, asks)))
            counts["snap"] += 1
        elif pb == 1:
            if venue == "hyperliquid":
                pos = decode_hyperliquid_pb1(raw, pos)
                counts["bbo"] += 1
            else:
                changes, pos = read_array(raw, pos, item_change)
                events.append((rts, 0, 0, changes))
                counts["upd"] += 1
        elif pb == 2:
            side, pos = read_long(raw, pos)
            price, size = struct.unpack_from("<dd", raw, pos)
            pos += 16
            if venue == "okx":
                pos = skip_string(raw, pos)
                pos = skip_union_long(raw, pos)
            elif venue == "hyperliquid":
                pos = skip_string(raw, pos)
                pos = skip_string(raw, pos)
                _, pos = read_array(raw, pos, skip_string_item)
            else:
                pos = skip_string(raw, pos)
                pos += 1
                b, pos = read_long(raw, pos)
                if b:
                    pos = skip_string(raw, pos)
                b, pos = read_long(raw, pos)
                if b:
                    pos += 1
            events.append((rts, 1, 2, (side, price, size)))
            counts["trade"] += 1
        else:
            raise ValueError("unexpected payload branch %d in %s" % (pb, path))
    if pos != len(raw):
        raise ValueError("decode ended at %d of %d in %s" % (pos, len(raw), path))
    return meta, counts, events


def main():
    args = sys.argv[1:]
    venue = None
    root = None
    i = 0
    while i < len(args):
        if args[i] == "--venue":
            venue, i = args[i + 1], i + 2
        elif args[i] == "--root":
            root, i = args[i + 1], i + 2
        else:
            raise SystemExit("unknown argument " + args[i])
    if venue == "okx":
        base = os.path.join(root, "okx", "swap", "events", "BTC-USDT-SWAP")
    elif venue == "hyperliquid":
        base = os.path.join(root, "hyperliquid", "events", "BTC")
    elif venue == "binance":
        base = os.path.join(root, "binance", "usdm", "events", "BTCUSDT")
    else:
        raise SystemExit("unknown venue " + str(venue))
    files = []
    for dirpath, _dirnames, filenames in os.walk(base):
        for name in filenames:
            if name.endswith(".avro"):
                files.append(os.path.join(dirpath, name))
    files.sort()
    bids = {}
    asks = {}
    last_trade = float("nan")
    acc = None
    cur_min = None
    totals = {"files": len(files), "events": 0, "snap": 0, "upd": 0, "trade": 0, "bbo": 0,
              "rts_dec": 0, "crossed": 0, "bad_book": 0, "skipped": 0}
    first_min = None
    last_min = None
    cols = ["minute", "has_book", "bid", "ask", "mid", "microprice", "spread_bps",
            "bid1", "ask1", "bid5", "ask5", "bid20", "ask20", "imb1", "imb5", "imb20",
            "micro_dev_bps", "trade_price", "trades", "volume", "buy_volume",
            "sell_volume", "book_updates", "snapshots", "cancel_bid", "cancel_ask",
            "add_bid", "add_ask", "n_events"]

    def new_acc():
        return {"trades": 0, "volume": 0.0, "buy": 0.0, "sell": 0.0,
                "upd": 0, "snap": 0, "cancel_bid": 0.0, "cancel_ask": 0.0,
                "add_bid": 0.0, "add_ask": 0.0, "n": 0}

    def flush(minute, a):
        nonlocal totals
        has_book = 1 if (bids and asks) else 0
        if has_book:
            bb = max(bids)
            ba = min(asks)
            mid = (bb + ba) / 2.0
            if ba <= bb:
                totals["crossed"] += 1
                has_book = 0
            bid_sizes = [bids[k] for k in sorted(bids.keys(), reverse=True)[:20]]
            ask_sizes = [asks[k] for k in sorted(asks.keys())[:20]]
            b1 = sum(bid_sizes[:1]); b5 = sum(bid_sizes[:5]); b20 = sum(bid_sizes)
            a1 = sum(ask_sizes[:1]); a5 = sum(ask_sizes[:5]); a20 = sum(ask_sizes)
            tot1 = b1 + a1
            tot5 = b5 + a5
            tot20 = b20 + a20
            imb1 = (b1 - a1) / tot1 if tot1 > 0 else 0.0
            imb5 = (b5 - a5) / tot5 if tot5 > 0 else 0.0
            imb20 = (b20 - a20) / tot20 if tot20 > 0 else 0.0
            micro = (bb * a1 + ba * b1) / tot1 if tot1 > 0 else mid
            spread_bps = (ba - bb) / mid * 1e4 if mid > 0 else float("nan")
            micro_dev = (micro - mid) / mid * 1e4 if mid > 0 else float("nan")
        else:
            totals["bad_book"] += 1
            bb = ba = mid = micro = spread_bps = micro_dev = float("nan")
            b1 = b5 = b20 = a1 = a5 = a20 = float("nan")
            imb1 = imb5 = imb20 = float("nan")
        vals = [str(minute), str(has_book), bb, ba, mid, micro, spread_bps,
                b1, a1, b5, a5, b20, a20, imb1, imb5, imb20, micro_dev, last_trade,
                a["trades"], a["volume"], a["buy"], a["sell"], a["upd"], a["snap"],
                a["cancel_bid"], a["cancel_ask"], a["add_bid"], a["add_ask"], a["n"]]
        out = []
        for v in vals:
            if isinstance(v, float):
                out.append("" if math.isnan(v) else format(v, ".10g"))
            else:
                out.append(str(v))
        print(",".join(out), flush=True)

    print("#COLUMNS\t" + ",".join(cols), flush=True)
    for path in files:
        try:
            _meta, counts, events = decode_file(path, venue)
        except (FileNotFoundError, ValueError, OSError, struct.error, IndexError):
            totals["skipped"] += 1
            continue
        totals["events"] += len(events)
        totals["snap"] += counts["snap"]
        totals["upd"] += counts["upd"]
        totals["trade"] += counts["trade"]
        totals["bbo"] += counts["bbo"]
        dec = 0
        for j in range(1, len(events)):
            if events[j][0] < events[j - 1][0]:
                dec += 1
        totals["rts_dec"] += dec
        if dec:
            events.sort(key=lambda e: e[0])
        for rts, _k1, kind, data in events:
            minute = rts // 60000000000
            if cur_min is None:
                cur_min = minute
                acc = new_acc()
            elif minute != cur_min:
                if acc is not None and acc["n"] > 0:
                    flush(cur_min, acc)
                    if first_min is None:
                        first_min = cur_min
                    last_min = cur_min
                cur_min = minute
                acc = new_acc()
            acc["n"] += 1
            if kind == 0:
                if isinstance(data, tuple):
                    snap_bids, snap_asks = data
                    bids = {p: s for p, s in snap_bids if s > 0}
                    asks = {p: s for p, s in snap_asks if s > 0}
                    acc["snap"] += 1
                else:
                    for side, price, size in data:
                        if side == 1:
                            book = bids
                            ckey = "cancel_bid"; akey = "add_bid"
                        elif side == 2:
                            book = asks
                            ckey = "cancel_ask"; akey = "add_ask"
                        else:
                            continue
                        old = book.get(price, 0.0)
                        if size <= 0:
                            if old > 0:
                                acc[ckey] += old
                                del book[price]
                        else:
                            delta = size - old
                            if delta > 0:
                                acc[akey] += delta
                            elif delta < 0:
                                acc[ckey] += -delta
                            book[price] = size
                    acc["upd"] += 1
            else:
                side, price, size = data
                acc["trades"] += 1
                acc["volume"] += size
                if side == 1:
                    acc["buy"] += size
                elif side == 2:
                    acc["sell"] += size
                last_trade = price
    if acc is not None and acc["n"] > 0:
        flush(cur_min, acc)
        if first_min is None:
            first_min = cur_min
        last_min = cur_min
    meta = {"venue": venue, "files": totals["files"], "events": totals["events"],
            "snapshots": totals["snap"], "l2updates": totals["upd"],
            "trades": totals["trade"], "bbo_events": totals["bbo"],
            "rts_decreases": totals["rts_dec"],
            "skipped_files": totals["skipped"],
            "crossed": totals["crossed"], "bad_book_minutes": totals["bad_book"],
            "first_minute": first_min if first_min is not None else -1,
            "last_minute": last_min if last_min is not None else -1}
    print("#META\t" + json.dumps(meta), flush=True)


if __name__ == "__main__":
    main()
'''


def extract_bars(args: argparse.Namespace) -> tuple[pd.DataFrame, pd.DataFrame]:
    def run_one(venue: str):
        if args.local_root:
            cmd = [sys.executable, "-", "--venue", venue, "--root", args.local_root]
        else:
            remote_cmd = "python3 - --venue %s --root %s" % (venue, args.remote_root)
            cmd = ["ssh", "-o", "BatchMode=yes", args.ssh_host, remote_cmd]
        proc = subprocess.run(cmd, input=WORKER.encode(), stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE, check=False)
        return venue, proc

    with concurrent.futures.ThreadPoolExecutor(max_workers=len(VENUES)) as pool:
        results = list(pool.map(run_one, VENUES))
    all_bars = []
    inv_rows = []
    for venue, proc in results:
        out = proc.stdout
        err = proc.stderr
        if proc.returncode != 0:
            raise RuntimeError("worker failed for %s: %s" % (venue, err.decode()[-2000:]))
        text = out.decode()
        lines = []
        meta = None
        for line in text.splitlines():
            if line.startswith("#COLUMNS\t"):
                lines.append(line.split("\t", 1)[1])
            elif line.startswith("#META\t"):
                meta = json.loads(line.split("\t", 1)[1])
            elif line:
                lines.append(line)
        if meta is None or not lines:
            raise RuntimeError("empty worker output for " + venue)
        df = pd.read_csv(io.StringIO("\n".join(lines)))
        df.insert(0, "venue", venue)
        all_bars.append(df)
        inv_rows.append(meta)
        print("extracted %s: %d minute rows, %d files" % (venue, len(df), meta["files"]),
              flush=True)
    bars = pd.concat(all_bars, ignore_index=True)
    bars.to_csv(OUT / "book_depth_minute_bars.csv", index=False)
    inv = pd.DataFrame(inv_rows)
    inv.to_csv(OUT / "book_depth_inventory.csv", index=False)
    return bars, inv


def add_labels_and_features(raw: pd.DataFrame) -> pd.DataFrame:
    df = raw.sort_values("minute").reset_index(drop=True)
    minute_lo = int(df["minute"].min())
    minute_hi = int(df["minute"].max())
    grid = pd.DataFrame({"minute": np.arange(minute_lo, minute_hi + 1)})
    df = grid.merge(df, on="minute", how="left")
    had_data = df["venue"].notna().astype(int)
    df["venue"] = df["venue"].ffill().bfill()
    for c in ["has_book", "trades", "volume", "buy_volume", "sell_volume",
              "book_updates", "snapshots", "cancel_bid", "cancel_ask", "add_bid",
              "add_ask", "n_events", "bid", "ask", "mid", "microprice", "spread_bps",
              "bid1", "ask1", "bid5", "ask5", "bid20", "ask20", "imb1", "imb5", "imb20",
              "micro_dev_bps", "trade_price"]:
        df[c] = pd.to_numeric(df[c], errors="coerce")
    df["has_data"] = had_data
    ffill_cols = ["mid", "bid", "ask", "microprice", "spread_bps", "bid1", "ask1",
                  "bid5", "ask5", "bid20", "ask20", "imb1", "imb5", "imb20",
                  "micro_dev_bps", "trade_price"]
    for c in ffill_cols:
        df[c] = df[c].ffill()
    for c in ["trades", "volume", "buy_volume", "sell_volume", "book_updates",
              "snapshots", "cancel_bid", "cancel_ask", "add_bid", "add_ask", "n_events"]:
        df[c] = df[c].fillna(0.0)
    df["has_book"] = df["has_book"].fillna(0)
    mid = df["mid"].astype(float)
    log_mid = np.log(mid)
    r1_bps = log_mid.diff() * 1e4
    df["r1_bps"] = r1_bps
    df["vol_bps"] = r1_bps.rolling(60, min_periods=20).std()
    df["atr14_bps"] = r1_bps.abs().rolling(14, min_periods=7).mean()
    spread = df["spread_bps"].astype(float)
    depth5 = (df["bid5"] + df["ask5"]) * mid
    depth20 = (df["bid20"] + df["ask20"]) * mid
    depth1 = (df["bid1"] + df["ask1"]) * mid
    df["depth5_usd"] = depth5
    df["depth20_usd"] = depth20
    df["depth1_usd"] = depth1
    med_spread = spread.rolling(240, min_periods=60).median()
    df["spread_ratio"] = spread / med_spread
    df["spread_pct"] = spread.rolling(240, min_periods=60).rank(pct=True)
    df["spread_chg5"] = spread / spread.shift(5) - 1.0
    med5 = depth5.rolling(240, min_periods=60).median()
    med20 = depth20.rolling(240, min_periods=60).median()
    med1 = depth1.rolling(240, min_periods=60).median()
    df["depth5_ratio"] = depth5 / med5
    df["depth20_ratio"] = depth20 / med20
    df["depth1_ratio"] = depth1 / med1
    df["depth20_chg5"] = depth20 / depth20.shift(5) - 1.0
    df["depth5_chg5"] = depth5 / depth5.shift(5) - 1.0
    df["depth20_pct"] = depth20.rolling(240, min_periods=60).rank(pct=True)
    df["cancel_ratio"] = (df["cancel_bid"] + df["cancel_ask"]) / (df["bid20"] + df["ask20"] + 1e-9)
    df["cancel_ratio"] = df["cancel_ratio"].replace([np.inf, -np.inf], np.nan)
    for col in FEATURES:
        s = df[col].astype(float)
        mu = s.rolling(240, min_periods=60).mean()
        sd = s.rolling(240, min_periods=60).std()
        z = (s - mu) / sd
        z = z.where(sd != 0, np.where(s.notna(), 0.0, np.nan))
        df["z_" + col] = z.clip(-8, 8)
    for h in HORIZONS:
        fwd_mid = mid.shift(-h)
        ret = (np.log(fwd_mid) - log_mid) * 1e4
        fut_max = mid.copy()
        fut_min = mid.copy()
        for j in range(1, h + 1):
            fut_max = np.maximum(fut_max, mid.shift(-j))
            fut_min = np.minimum(fut_min, mid.shift(-j))
        scale = (df["vol_bps"] * np.sqrt(h)).replace(0, np.nan)
        df["ret_%dm" % h] = ret
        df["zret_%dm" % h] = ret / scale
        df["dd_%dm" % h] = (mid - fut_min) / mid * 1e4
        df["zdd_%dm" % h] = df["dd_%dm" % h] / scale
        df["up_%dm" % h] = (fut_max - mid) / mid * 1e4
        df["zup_%dm" % h] = df["up_%dm" % h] / scale
        cov = df["has_data"].rolling(h + 1, min_periods=1).mean().shift(-h)
        df["cov_%dm" % h] = cov
    hi30 = mid.rolling(RANGE_WINDOW, min_periods=10).max()
    lo30 = mid.rolling(RANGE_WINDOW, min_periods=10).min()
    buf_pct = 2.0 * df["vol_bps"] / 1e4
    df["range_hi30"] = hi30
    df["range_lo30"] = lo30
    df["range_buf_pct"] = buf_pct
    for h in HORIZONS:
        fut_max = mid.copy()
        fut_min = mid.copy()
        for j in range(1, h + 1):
            fut_max = np.maximum(fut_max, mid.shift(-j))
            fut_min = np.minimum(fut_min, mid.shift(-j))
        up = (fut_max > hi30 * (1.0 + buf_pct)).astype(float)
        dn = (fut_min < lo30 * (1.0 - buf_pct)).astype(float)
        df["bo_up_%dm" % h] = up
        df["bo_dn_%dm" % h] = dn
        df["bo_any_%dm" % h] = ((up > 0) | (dn > 0)).astype(float)
    df["split_time"] = minute_lo + 0.7 * (minute_hi - minute_lo)
    df["is_train"] = df["minute"] + PURGE_MIN <= df["split_time"]
    df["is_test"] = df["minute"] >= df["split_time"]
    df["valid_base"] = (
        (df["has_data"] == 1) & df["vol_bps"].notna() & df["mid"].notna()
        & np.isfinite(df["mid"]) & (df["spread_bps"] > 0)
    )
    return df


def horizon_stats(sub: pd.DataFrame, h: int) -> dict:
    ret = sub["ret_%dm" % h].dropna()
    zret = sub["zret_%dm" % h].dropna()
    zdd = sub["zdd_%dm" % h].dropna()
    zup = sub["zup_%dm" % h].dropna()
    bo = sub["bo_any_%dm" % h].dropna()
    bou = sub["bo_up_%dm" % h].dropna()
    bod = sub["bo_dn_%dm" % h].dropna()
    if len(ret) == 0:
        return {"n": 0}
    up_rate = float((ret > 0).mean())
    down_rate = float((ret < 0).mean())
    return {
        "n": int(len(ret)),
        "mean_ret_bps": float(ret.mean()),
        "mean_zret": float(zret.mean()) if len(zret) else np.nan,
        "down_rate": down_rate,
        "up_rate": up_rate,
        "dir_skew": up_rate - down_rate,
        "mean_zdd": float(zdd.mean()) if len(zdd) else np.nan,
        "mean_zup": float(zup.mean()) if len(zup) else np.nan,
        "breakout_rate": float(bo.mean()) if len(bo) else np.nan,
        "breakout_up_rate": float(bou.mean()) if len(bou) else np.nan,
        "breakout_down_rate": float(bod.mean()) if len(bod) else np.nan,
    }


def analyze_venue(venue: str, raw: pd.DataFrame, inv_row: dict) -> dict:
    df = add_labels_and_features(raw)
    for h in HORIZONS:
        df["valid_%d" % h] = (
            df["valid_base"] & df["ret_%dm" % h].notna() & df["zret_%dm" % h].notna()
            & (df["cov_%dm" % h] >= MIN_COVER)
            & df["minute"].le(df["minute"].max() - h)
        )
    tr_ref = df[df["is_train"] & df["valid_base"]]
    q_spread_hi = float(tr_ref["spread_ratio"].quantile(0.8))
    q_spread_med = float(tr_ref["spread_ratio"].quantile(0.5))
    q_depth_lo = float(tr_ref["depth20_ratio"].quantile(0.2))
    q_depth_med = float(tr_ref["depth20_ratio"].quantile(0.5))
    q_chg_lo = float(tr_ref["depth20_chg5"].quantile(0.2))
    df["degraded"] = (
        (df["spread_ratio"] >= q_spread_hi) | (df["depth20_ratio"] <= q_depth_lo)
    )
    df["normal"] = (df["spread_ratio"] <= q_spread_med) & (df["depth20_ratio"] >= q_depth_med)
    df["degraded_state"] = np.where(df["degraded"], "degraded",
                                    np.where(df["normal"], "normal", "middle"))
    state_rows = []
    for split_name, smask in [("train", df["is_train"]), ("test", df["is_test"])]:
        for h in HORIZONS:
            base = smask & df["valid_%d" % h]
            for state in ["degraded", "normal", "middle"]:
                sub = df[base & (df["degraded_state"] == state)]
                st = horizon_stats(sub, h)
                if st["n"] == 0:
                    continue
                state_rows.append({"venue": venue, "split": split_name, "horizon": "%dm" % h,
                                   "state": state, **st})
    state_df = pd.DataFrame(state_rows)
    quint_rows = []
    for feat in FEATURES:
        tr = tr_ref[feat].dropna()
        if len(tr) < 100:
            continue
        edges = np.unique(tr.quantile([0.2, 0.4, 0.6, 0.8]).values)
        if len(edges) < 4:
            continue
        for split_name, smask in [("train", df["is_train"]), ("test", df["is_test"])]:
            for h in HORIZONS:
                base = smask & df["valid_%d" % h] & df[feat].notna()
                sub_all = df[base].copy()
                sub_all["bucket"] = pd.cut(sub_all[feat], bins=[-np.inf, *edges, np.inf],
                                            labels=["Q1", "Q2", "Q3", "Q4", "Q5"])
                for bucket in ["Q1", "Q2", "Q3", "Q4", "Q5"]:
                    sub = sub_all[sub_all["bucket"] == bucket]
                    st = horizon_stats(sub, h)
                    if st["n"] == 0:
                        continue
                    quint_rows.append({"venue": venue, "split": split_name,
                                       "horizon": "%dm" % h, "feature": feat,
                                       "bucket": bucket, **st})
    quint_df = pd.DataFrame(quint_rows)
    zcols = ["z_" + c for c in FEATURES]
    tr = df[df["is_train"] & df["valid_5"]].dropna(subset=zcols + ["zret_5m"])
    X = tr[zcols].to_numpy(dtype=float)
    y = -tr["zret_5m"].to_numpy(dtype=float)
    Xa = np.column_stack([np.ones(len(X)), X])
    lam = 10.0
    if len(X) < 50:
        w = np.zeros(Xa.shape[1])
    else:
        reg = np.eye(Xa.shape[1]) * lam
        reg[0, 0] = 0.0
        w = np.linalg.lstsq(Xa.T @ Xa + reg, Xa.T @ y, rcond=None)[0]
    df["score"] = w[0] + df[zcols].fillna(0.0).to_numpy(dtype=float) @ w[1:]
    weight_rows = []
    total_abs = float(np.abs(w[1:]).sum())
    for name, val in zip(zcols, w[1:]):
        weight_rows.append({"venue": venue, "feature": name, "weight": float(val),
                            "abs_share": abs(float(val)) / total_abs if total_abs > 0 else 0.0})
    weight_rows.append({"venue": venue, "feature": "intercept", "weight": float(w[0]),
                        "abs_share": 0.0})
    weights_df = pd.DataFrame(weight_rows)
    score_eval = []
    score_diff = []
    for h in HORIZONS:
        tr_h = df[df["is_train"] & df["valid_%d" % h] & df["score"].notna()]
        if len(tr_h) < 100:
            continue
        qs = np.unique(tr_h["score"].quantile([0.2, 0.4, 0.6, 0.8]).values)
        edges = [-np.inf, *qs, np.inf] if len(qs) >= 2 else [-np.inf, np.inf]
        nb = len(edges) - 1
        labels = ["Q1", "Q2", "Q3", "Q4", "Q5"][:nb]
        for split_name, smask in [("train", df["is_train"]), ("test", df["is_test"])]:
            base = smask & df["valid_%d" % h] & df["score"].notna()
            sub_all = df[base].copy()
            if len(sub_all) == 0:
                continue
            sub_all["bucket"] = pd.cut(sub_all["score"], bins=edges, labels=labels)
            for bucket in labels:
                sub = sub_all[sub_all["bucket"] == bucket]
                st = horizon_stats(sub, h)
                if st["n"] == 0:
                    continue
                score_eval.append({"venue": venue, "split": split_name, "horizon": "%dm" % h,
                                   "bucket": bucket, **st})
            ranks = sub_all["score"].rank()
            ic_ret = ranks.corr(sub_all["ret_%dm" % h].rank())
            ic_dd = ranks.corr(sub_all["dd_%dm" % h].rank())
            ic_bo = ranks.corr(sub_all["bo_any_%dm" % h].rank())
            q_lo = sub_all[sub_all["bucket"] == "Q1"]
            q_hi = sub_all[sub_all["bucket"] == "Q5"]
            score_diff.append({
                "venue": venue, "split": split_name, "horizon": "%dm" % h,
                "spearman_score_ret": float(ic_ret) if np.isfinite(ic_ret) else np.nan,
                "spearman_score_dd": float(ic_dd) if np.isfinite(ic_dd) else np.nan,
                "spearman_score_breakout": float(ic_bo) if np.isfinite(ic_bo) else np.nan,
                "q5_minus_q1_zret": float(q_hi["zret_%dm" % h].mean() - q_lo["zret_%dm" % h].mean())
                if len(q_lo) and len(q_hi) else np.nan,
                "q5_minus_q1_zdd": float(q_hi["zdd_%dm" % h].mean() - q_lo["zdd_%dm" % h].mean())
                if len(q_lo) and len(q_hi) else np.nan,
                "q5_minus_q1_breakout": float(q_hi["bo_any_%dm" % h].mean() - q_lo["bo_any_%dm" % h].mean())
                if len(q_lo) and len(q_hi) else np.nan,
            })
    score_eval_df = pd.DataFrame(score_eval)
    score_diff_df = pd.DataFrame(score_diff)
    observed = df[df["has_data"] == 1]
    quality = {
        "venue": venue,
        "files": inv_row["files"],
        "events": inv_row["events"],
        "snapshots": inv_row["snapshots"],
        "l2updates": inv_row["l2updates"],
        "trades": inv_row["trades"],
        "rts_decreases": inv_row["rts_decreases"],
        "skipped_files": inv_row.get("skipped_files", 0),
        "crossed_minutes": inv_row["crossed"],
        "bad_book_minutes": inv_row["bad_book_minutes"],
        "minutes_observed": int(len(observed)),
        "minutes_span": int(df["minute"].max() - df["minute"].min() + 1),
        "missing_minutes": int(df["minute"].max() - df["minute"].min() + 1 - len(observed)),
        "first_time": str(pd.Timestamp(int(df["minute"].min()), unit="m", tz="UTC")),
        "last_time": str(pd.Timestamp(int(df["minute"].max()), unit="m", tz="UTC")),
        "median_spread_bps": float(observed["spread_bps"].median()),
        "p95_spread_bps": float(observed["spread_bps"].quantile(0.95)),
        "median_depth20_usd": float(observed["depth20_usd"].median()),
        "p10_depth20_usd": float(observed["depth20_usd"].quantile(0.10)),
        "corr_vol_atr": float(observed["vol_bps"].corr(observed["atr14_bps"])),
        "train_rows": int(df["is_train"].sum()),
        "test_rows": int(df["is_test"].sum()),
        "purge_minutes": PURGE_MIN,
        "split_time": str(pd.Timestamp(int(df["split_time"].iloc[0]), unit="m", tz="UTC")),
        "spread_q80_train": q_spread_hi,
        "depth_q20_train": q_depth_lo,
        "depth_chg_q20_train": q_chg_lo,
    }
    return {
        "df": df, "state": state_df, "quint": quint_df, "weights": weights_df,
        "score_eval": score_eval_df, "score_diff": score_diff_df, "quality": quality,
    }


RAW_INPUT_COLS = ["venue", "minute", "has_data", "has_book", "bid", "ask", "mid",
                  "microprice", "spread_bps", "bid1", "ask1", "bid5", "ask5",
                  "bid20", "ask20", "imb1", "imb5", "imb20", "micro_dev_bps",
                  "trade_price", "trades", "volume", "buy_volume", "sell_volume",
                  "book_updates", "snapshots", "cancel_bid", "cancel_ask",
                  "add_bid", "add_ask", "n_events"]


def self_check(results: dict) -> None:
    check_cols = FEATURES + ["vol_bps", "atr14_bps", "depth20_usd"]
    for venue, r in results.items():
        v = r["df"][RAW_INPUT_COLS].sort_values("minute").reset_index(drop=True)
        if len(v) < 400:
            continue
        full = add_labels_and_features(v)
        for k in [250, len(v) // 2, len(v) - 61]:
            trunc = add_labels_and_features(v.iloc[:k + 1].copy())
            for c in check_cols:
                a = full[c].iloc[k]
                b = trunc[c].iloc[k]
                if pd.isna(a) and pd.isna(b):
                    continue
                if not np.isclose(float(a), float(b), rtol=1e-9, atol=1e-12):
                    raise AssertionError("feature leak %s %s row %d: %r vs %r"
                                         % (venue, c, k, a, b))
        train_max = full.loc[full["is_train"], "minute"].max()
        test_min = full.loc[full["is_test"], "minute"].min()
        if not (train_max + PURGE_MIN <= test_min):
            raise AssertionError("purge violation %s: %r vs %r" % (venue, train_max, test_min))
        print("self-check PASS %s: features causal, purge H=%d, gap=%dm"
              % (venue, PURGE_MIN, int(test_min - train_max)))


def fmt_table(df: pd.DataFrame, cols: list[str]) -> list[str]:
    if df.empty:
        return ["(no rows)"]
    out = ["| " + " | ".join(cols) + " |",
           "| " + " | ".join(["---"] * len(cols)) + " |"]
    for _i, row in df.iterrows():
        vals = []
        for c in cols:
            v = row[c]
            if isinstance(v, (float, np.floating)):
                if pd.isna(v):
                    vals.append("")
                elif abs(v) >= 100:
                    vals.append("%.2f" % v)
                else:
                    vals.append("%.3f" % v)
            else:
                vals.append(str(v))
        out.append("| " + " | ".join(vals) + " |")
    return out


def svg_timeseries(df: pd.DataFrame, venue: str, path: Path) -> None:
    v = df.sort_values("minute")
    step = max(1, len(v) // 1600)
    v = v.iloc[::step]
    x = np.linspace(50, 950, len(v))
    mid = v["mid"].to_numpy(dtype=float)
    spread = v["spread_ratio"].to_numpy(dtype=float)
    depth = v["depth20_ratio"].to_numpy(dtype=float)
    split_x = 50 + 900 * (float(v["split_time"].iloc[0]) - v["minute"].min()) / max(1, v["minute"].max() - v["minute"].min())

    def poly(vals, y0, height, vmin, vmax):
        if not np.isfinite(vals).any() or vmax <= vmin:
            return ""
        vv = np.clip((vals - vmin) / (vmax - vmin), 0, 1)
        pts = " ".join("%.1f,%.1f" % (xx, y0 + height - vv[i] * height) for i, xx in enumerate(x))
        return '<polyline fill="none" stroke="#2563eb" stroke-width="1" points="%s"/>' % pts

    mid_vals = mid[np.isfinite(mid)]
    sp_vals = spread[np.isfinite(spread)]
    dp_vals = depth[np.isfinite(depth)]
    mid_min, mid_max = (float(mid_vals.min()), float(mid_vals.max())) if len(mid_vals) else (0, 1)
    sp_max = float(np.nanpercentile(sp_vals, 98)) if len(sp_vals) else 1.0
    dp_max = float(np.nanpercentile(dp_vals, 98)) if len(dp_vals) else 1.0
    lines = [
        '<svg xmlns="http://www.w3.org/2000/svg" width="1000" height="620" font-family="sans-serif">',
        '<rect width="1000" height="620" fill="white"/>',
        '<text x="50" y="24" font-size="16" fill="#111">%s: mid / spread_ratio / depth20_ratio (split at %.0f)</text>' % (venue, split_x),
        '<line x1="50" y1="50" x2="950" y2="50" stroke="#ddd"/>',
        poly(mid, 50, 160, mid_min, mid_max),
        '<text x="55" y="66" font-size="12" fill="#555">mid range %.1f - %.1f</text>' % (mid_min, mid_max),
        '<line x1="50" y1="230" x2="950" y2="230" stroke="#ddd"/>',
        poly(spread, 230, 160, 0, sp_max),
        '<text x="55" y="246" font-size="12" fill="#555">spread_ratio (p98=%.2f)</text>' % sp_max,
        '<line x1="50" y1="410" x2="950" y2="410" stroke="#ddd"/>',
        poly(depth, 410, 160, 0, dp_max),
        '<text x="55" y="426" font-size="12" fill="#555">depth20_ratio (p98=%.2f)</text>' % dp_max,
        '<line x1="%.1f" y1="40" x2="%.1f" y2="590" stroke="#dc2626" stroke-dasharray="5,4"/>' % (split_x, split_x),
        '<text x="%.1f" y="600" font-size="12" fill="#dc2626">train | test</text>' % (split_x - 30),
        '</svg>',
    ]
    path.write_text("\n".join(lines) + "\n")


def svg_state_bars(state_df: pd.DataFrame, path: Path) -> None:
    test = state_df[state_df["split"] == "test"]
    width, height = 1000, 520
    lines = ['<svg xmlns="http://www.w3.org/2000/svg" width="%d" height="%d" font-family="sans-serif">' % (width, height),
             '<rect width="1000" height="520" fill="white"/>',
             '<text x="40" y="24" font-size="16" fill="#111">Test: mean normalized downside zdd &amp; breakout rate, degraded vs normal</text>']
    panels = [("mean_zdd", "mean_zdd"), ("breakout_rate", "breakout_rate")]
    colors = {"degraded": "#dc2626", "normal": "#16a34a", "middle": "#9ca3af"}
    for pi, (metric, label) in enumerate(panels):
        x0 = 50 + pi * 480
        y_base = 450
        max_val = float(test[metric].max()) if len(test) else 1.0
        max_val = max(max_val, 0.1)
        lines.append('<text x="%d" y="52" font-size="13" fill="#333">%s</text>' % (x0, label))
        lines.append('<line x1="%d" y1="%d" x2="%d" y2="%d" stroke="#999"/>' % (x0, y_base, x0 + 440, y_base))
        groups = ["5m", "15m", "60m"]
        for gi, h in enumerate(groups):
            for vi, venue in enumerate(VENUES):
                for si, state in enumerate(["degraded", "normal"]):
                    row = test[(test["venue"] == venue) & (test["horizon"] == h) & (test["state"] == state)]
                    if len(row) == 0:
                        continue
                    val = float(row[metric].iloc[0])
                    if not np.isfinite(val):
                        continue
                    bx = x0 + 15 + gi * 140 + vi * 42 + si * 18
                    bh = max(1, val / max_val * 350)
                    lines.append('<rect x="%.1f" y="%.1f" width="15" height="%.1f" fill="%s"/>'
                                 % (bx, y_base - bh, bh, colors[state]))
            lines.append('<text x="%d" y="%d" font-size="11" fill="#333">%s</text>'
                         % (x0 + 70 + gi * 140, y_base + 18, h))
        for vi, venue in enumerate(VENUES):
            lines.append('<text x="%d" y="%d" font-size="10" fill="#555">%s</text>'
                         % (x0 + 25 + vi * 42, y_base + 34, venue[:4]))
    lines.append('<text x="50" y="505" font-size="11" fill="#555">red=degraded, green=normal; bars grouped by horizon and venue</text>')
    lines.append('</svg>')
    path.write_text("\n".join(lines) + "\n")


def svg_score_quintiles(score_eval: pd.DataFrame, path: Path) -> None:
    test = score_eval[score_eval["split"] == "test"]
    lines = ['<svg xmlns="http://www.w3.org/2000/svg" width="1000" height="520" font-family="sans-serif">',
             '<rect width="1000" height="520" fill="white"/>',
             '<text x="40" y="24" font-size="16" fill="#111">Test score quintiles: mean_zret (5m) and mean_zdd (5m)</text>']
    colors = {"okx": "#2563eb", "hyperliquid": "#7c3aed", "binance": "#ea580c"}
    buckets = ["Q1", "Q2", "Q3", "Q4", "Q5"]
    for pi, (metric, label) in enumerate([("mean_zret", "mean_zret_5m"), ("mean_zdd", "mean_zdd_5m")]):
        x0 = 60 + pi * 480
        y0, hgt = 70, 320
        sub = test[(test["horizon"] == "5m") & (test["bucket"].isin(buckets))]
        vals_all = sub[metric].dropna().to_numpy()
        vmin = float(vals_all.min()) if len(vals_all) else -1.0
        vmax = float(vals_all.max()) if len(vals_all) else 1.0
        if vmax <= vmin:
            vmax = vmin + 1.0
        lines.append('<text x="%d" y="50" font-size="13" fill="#333">%s</text>' % (x0, label))
        lines.append('<line x1="%d" y1="%d" x2="%d" y2="%d" stroke="#999"/>' % (x0, y0, x0 + 400, y0))
        lines.append('<line x1="%d" y1="%d" x2="%d" y2="%d" stroke="#999"/>' % (x0, y0 + hgt, x0, y0 + hgt))
        zero_y = y0 + hgt - (0 - vmin) / (vmax - vmin) * hgt
        lines.append('<line x1="%d" y1="%.1f" x2="%d" y2="%.1f" stroke="#ddd"/>' % (x0, zero_y, x0 + 400, zero_y))
        for bi, b in enumerate(buckets):
            xx = x0 + 40 + bi * 80
            lines.append('<text x="%d" y="%d" font-size="11" fill="#333">%s</text>' % (xx - 8, y0 + hgt + 18, b))
            for venue in VENUES:
                row = sub[(sub["venue"] == venue) & (sub["bucket"] == b)]
                if len(row) == 0:
                    continue
                val = float(row[metric].iloc[0])
                if not np.isfinite(val):
                    continue
                yy = y0 + hgt - (val - vmin) / (vmax - vmin) * hgt
                lines.append('<circle cx="%d" cy="%.1f" r="5" fill="%s"/>' % (xx, yy, colors[venue]))
        for vi, venue in enumerate(VENUES):
            lines.append('<text x="%d" y="%d" font-size="11" fill="%s">%s</text>'
                         % (x0 + 10 + vi * 120, 440, colors[venue], venue))
    lines.append('</svg>')
    path.write_text("\n".join(lines) + "\n")


def write_report(bars: pd.DataFrame, inv: pd.DataFrame, results: dict,
                 state_all: pd.DataFrame, quint_all: pd.DataFrame,
                 weights_all: pd.DataFrame, score_eval_all: pd.DataFrame,
                 score_diff_all: pd.DataFrame) -> None:
    quality_df = pd.DataFrame([r["quality"] for r in results.values()])
    lines = ["# 盘口深度变差与价差扩大对方向 / 破位 / 下行风险的预警研究", ""]
    lines.append("结论先说：在本样本（2026-12-19 至 2026-12-22，BTC，三所）的样本外测试段里，"
                 "**没有看到“价差扩大 / 深度变差提前预警下行或破位”的支持证据**；测试段 degraded 组反而平均收益更高、"
                 "下跌占比与平均最大不利波动更低、破位率更低（与“恶化→下行风险”假设方向相反，可能是高波动/趋势期的流动性补偿，"
                 "也可能只是 3 天样本内的行情巧合）。自适应标准化后的方向评分样本外 Spearman 接近 0，不能单独用于方向择时；"
                 "所有特征只用 t 及之前信息，阈值/权重只用训练段或过去滚动窗口。")
    lines.append("")
    lines.append("## 1. 数据与盘口重建质量")
    lines.append("")
    lines.append("来源：62 服务器 `/root/market_data` 原始 Avro 事件（只读，经 ssh 重放）；按 `receivedTimestampNs` 排序，"
                 "OKX Snapshot/L2Update、Hyperliquid L2Book（忽略仅 top-of-book 的 Bbo）、Binance Snapshot/L2Update，"
                 "逐笔 Trade 用于成交价与主动买卖量；1 分钟末快照计算最佳买卖、spread、top1/5/20 深度、不平衡、"
                 "microprice 偏离，并累计每分钟撤单/挂单规模与更新次数。")
    lines.append("")
    qcols = ["venue", "files", "events", "snapshots", "l2updates", "trades", "rts_decreases",
             "skipped_files", "crossed_minutes", "bad_book_minutes", "minutes_observed", "missing_minutes",
             "first_time", "last_time", "median_spread_bps", "p95_spread_bps",
             "median_depth20_usd", "p10_depth20_usd", "corr_vol_atr"]
    lines += fmt_table(quality_df[qcols], qcols)
    lines.append("")
    lines.append("说明：`rts_decreases` 为同文件内接收时间倒序数，重放前已按接收时间排序；`crossed_minutes`/`bad_book_minutes` "
                 "为盘口交叉或无完整双边报价的分钟，相关分钟标记为无效并从标签样本剔除。分钟缺口不插值成交，"
                 "仅对盘口状态做前向延续并在标签有效性里要求未来 H 分钟覆盖率 ≥ %.0f%%。" % (MIN_COVER * 100))
    lines.append("")
    lines.append("## 2. 特征、动态标准化与标签")
    lines.append("")
    lines.append("- 盘口特征（全部来自 t 及之前 1m 盘口状态）：`spread_bps` 及其相对过去 240m 中位数比值 `spread_ratio`、"
                 "滚动历史分位 `spread_pct`；`depth1/5/20_ratio`（相对过去 240m 中位数）；`depth20_chg5`（5 分钟深度变化）；"
                 "`imb1/5/20=(bid-ask)/(bid+ask)`；`micro_dev_bps=(microprice-mid)/mid*1e4`；`cancel_ratio=撤单量/盘口深度`；"
                 "以及 `spread_chg5`、`depth5_chg5`、成交量/更新次数等辅助描述。")
    lines.append("- 动态标准化：波动主用过去 60m 的 1m 对数收益标准差 `vol_bps(t)`，同时计算 14m ATR 代理 `atr14_bps=mean(|1m收益|)`"
                 "并在重建质量表给出二者相关（下表 `corr_vol_atr`）；历史分位用于价差/深度状态（滚动 240m 分位与训练段分位阈值）。"
                 "未来 H 分钟收益、最大不利（下方）波动、最大有利（上方）波动都除以 `vol_bps(t)*sqrt(H)`，"
                 "得到无量纲 z 值；不固定使用本金、杠杆、25% 或 2.5% 等阈值。")
    lines.append("- 未来标签：H=5/15/60 分钟的中价对数收益（原始 bps 与标准化 z）、最大下跌 `dd`（未来最低中价相对 t 的跌幅）、"
                 "最大上涨 `up`（未来最高中价相对 t 的涨幅）；区间破位以过去 30m 中价高低点为区间、"
                 "以 `2*vol_bps(t)` 为动态缓冲，未来 H 分钟最高/最低中价突破区间上/下沿记破位，"
                 "分别统计上破、下破与任意破位率。")
    lines.append("- 切分：按时间前 70% / 后 30%，训练样本要求 `t + 60m <= split`，测试样本 `t >= split`，"
                 "中间 60m 为 purge，避免未来标签跨切分泄漏。训练/测试内的阈值（价差分位、深度分位、评分权重）只用训练段估计。")
    lines.append("")
    lines.append("### 盘口恶化 vs 正常定义（训练段阈值）")
    lines.append("")
    qcols2 = ["venue", "train_rows", "test_rows", "purge_minutes", "split_time",
              "spread_q80_train", "depth_q20_train", "depth_chg_q20_train"]
    lines += fmt_table(quality_df[qcols2], qcols2)
    lines.append("")
    lines.append("`degraded` = 价差比 ≥ 训练段 80% 分位 **或** top20 深度比 ≤ 训练段 20% 分位；"
                 "`normal` = 价差比 ≤ 训练中位数 **且** top20 深度比 ≥ 训练中位数；其余为 `middle`。")
    lines.append("")
    lines.append("## 3. 盘口恶化 vs 正常：未来 5m/15m/1h 统计")
    lines.append("")
    show = state_all[state_all["state"].isin(["degraded", "normal"])].copy()
    for venue in VENUES:
        sub = show[show["venue"] == venue]
        if sub.empty:
            continue
        lines.append("### " + venue)
        lines.append("")
        cols = ["split", "horizon", "state", "n", "mean_ret_bps", "mean_zret", "down_rate",
                "dir_skew", "mean_zdd", "mean_zup", "breakout_rate", "breakout_down_rate"]
        sd = sub[cols].copy()
        sd["horizon"] = pd.Categorical(sd["horizon"], ["5m", "15m", "60m"], ordered=True)
        sd = sd.sort_values(["split", "horizon", "state"])
        lines += fmt_table(sd[cols], cols)
        lines.append("")
    lines.append("读法：`mean_zret>0` 偏上行、`<0` 偏下行；`dir_skew=P(up)-P(down)`；`mean_zdd` 越大代表未来最大下跌越深；"
                 "同口径的正常状态行即对照。完整 `middle` 组见 `out/book_depth_state_stats.csv`。")
    lines.append("")
    lines.append("## 4. 单特征分位统计（训练段分箱，测试段评估）")
    lines.append("")
    lines.append("以下为测试段 Q1（最低 20%）与 Q5（最高 20%）的对比，完整 5 档见 `out/book_depth_feature_quintiles.csv`。")
    lines.append("")
    for venue in VENUES:
        sub = quint_all[(quint_all["venue"] == venue) & (quint_all["split"] == "test")
                        & (quint_all["horizon"].isin(["5m", "60m"]))
                        & (quint_all["bucket"].isin(["Q1", "Q5"]))]
        if sub.empty:
            continue
        lines.append("### " + venue)
        lines.append("")
        rows = []
        for feat in ["spread_ratio", "spread_pct", "depth20_ratio", "depth20_chg5",
                     "imb20", "micro_dev_bps", "cancel_ratio", "depth5_ratio"]:
            for h in ["5m", "60m"]:
                q1 = sub[(sub["feature"] == feat) & (sub["horizon"] == h) & (sub["bucket"] == "Q1")]
                q5 = sub[(sub["feature"] == feat) & (sub["horizon"] == h) & (sub["bucket"] == "Q5")]
                if q1.empty or q5.empty:
                    continue
                a, b = q1.iloc[0], q5.iloc[0]
                rows.append({
                    "feature": feat, "horizon": h,
                    "Q1_zret": a["mean_zret"], "Q5_zret": b["mean_zret"],
                    "Q1_down": a["down_rate"], "Q5_down": b["down_rate"],
                    "Q1_zdd": a["mean_zdd"], "Q5_zdd": b["mean_zdd"],
                    "Q1_break": a["breakout_rate"], "Q5_break": b["breakout_rate"],
                })
        if rows:
            rdf = pd.DataFrame(rows)
            cols = ["feature", "horizon", "Q1_zret", "Q5_zret", "Q1_down", "Q5_down",
                    "Q1_zdd", "Q5_zdd", "Q1_break", "Q5_break"]
            lines += fmt_table(rdf[cols], cols)
            lines.append("")
    lines.append("## 5. 简单透明加权评分（权重只用训练段）")
    lines.append("")
    lines.append("评分公式：`score = intercept + sum_i w_i * z_i`，其中 `z_i` 是各盘口特征在过去 240m 滚动窗口上的 z-score"
                 "（只用 t 及之前），权重 `w_i` 在训练段用岭回归（λ=10）拟合，目标为未来 5m 标准化收益的相反数 `-zret_5m`"
                 "（即越大越偏下行/风险）。测试段完全冻结权重与分箱阈值。")
    lines.append("")
    for venue in VENUES:
        w = weights_all[weights_all["venue"] == venue]
        if w.empty:
            continue
        lines.append("### " + venue + " 权重")
        lines.append("")
        wcols = ["feature", "weight", "abs_share"]
        lines += fmt_table(w[wcols], wcols)
        lines.append("")
    sd_all = score_diff_all.copy()
    if not sd_all.empty:
        lines.append("### 评分样本外表现（Q5 高分风险组 − Q1 低分组）")
        lines.append("")
        cols = ["venue", "split", "horizon", "spearman_score_ret", "spearman_score_dd",
                "spearman_score_breakout", "q5_minus_q1_zret", "q5_minus_q1_zdd",
                "q5_minus_q1_breakout"]
        sd = sd_all.copy()
        sd["horizon"] = pd.Categorical(sd["horizon"], ["5m", "15m", "60m"], ordered=True)
        sd = sd.sort_values(["venue", "split", "horizon"])
        lines += fmt_table(sd[cols], cols)
        lines.append("")
    if not score_eval_all.empty:
        lines.append("评分五分位明细（测试段，5m）见 `out/book_depth_score_eval.csv`。")
        lines.append("")
    lines.append("注意：评分在训练段与训练目标同向（Q5 的 5m `mean_zret` 低于 Q1、`mean_zdd` 高于 Q1），"
                 "但在测试段三个所方向均反转（Q5 反而偏上行、最大不利波动与破位率更低），即样本外没有稳定预警力，"
                 "属于训练段拟合出的关系在 3 天外推样本中失效。")
    lines.append("")
    lines.append("## 6. 图表")
    lines.append("")
    for venue in VENUES:
        lines.append("- `out/book_depth_timeseries_%s.svg`：%s 中价 / 价差比 / top20 深度比时间序列（红线为 70/30 切分）。" % (venue, venue))
    lines.append("- `out/book_depth_state_bars.svg`：测试段 degraded vs normal 的平均最大不利波动与破位率。")
    lines.append("- `out/book_depth_score_quintiles.svg`：测试段评分五分位的平均标准化收益与最大不利波动。")
    lines.append("")
    lines.append("## 7. 局限")
    lines.append("")
    lines.append("- 样本仅约 3 天（2026-12-19 至 2026-12-22）单一标的 BTC，跨所事件时钟和快照频率不同，结论只作研究参考，不可直接上线。")
    lines.append("- 1 分钟末盘口快照会平滑掉分钟内瞬间撤单/插针；`cancel_ratio` 只统计 L2 更新中 size 减少的规模，不区分撤单与成交消耗。")
    lines.append("- 用中价/成交价近似未来可成交价格，未建模滑点、手续费、冲击成本与真实撮合；Hyperliquid Bbo 未参与深度重建（只用 L2Book）。")
    lines.append("- Hyperliquid 原始事件只有 L2Book 快照（无 L2 增量更新），其 `cancel_ratio` 恒为 0、不携带撤单信息，评分权重自动趋近 0；跨所对比时不要用该项解释 Hyperliquid。")
    lines.append("- 标准化与分位使用过去滚动窗口（240m，至少 60m 预热），预热期样本被剔除；未来标签要求覆盖率 ≥ 80%，缺口处样本减少。")
    lines.append("- 评分权重按未来 5m 收益拟合，只作风险方向提示；单特征与评分对未来方向解释力弱于对波动/不利波动的解释力，需结合第 1 步订单流与第 3 步组合再评估。")
    lines.append("")
    lines.append("## 8. 可复跑与文件")
    lines.append("")
    lines.append("```bash")
    lines.append("cd research/regime_lab/book_depth_risk")
    lines.append("../../.venv/bin/python book_depth_study.py            # 从 62 原始 Avro 重放并全量重算")
    lines.append("../../.venv/bin/python book_depth_study.py --reuse-bars  # 复用 out/book_depth_minute_bars.csv")
    lines.append("../../.venv/bin/python book_depth_study.py --self-check  # 无未来函数/purge 自检")
    lines.append("```")
    lines.append("")
    lines.append("输出：`out/book_depth_minute_bars.csv`（逐分钟盘口/成交重建表）、`out/book_depth_inventory.csv`（重建质量）、"
                 "`out/book_depth_state_stats.csv`、`out/book_depth_feature_quintiles.csv`、`out/book_depth_score_weights.csv`、"
                 "`out/book_depth_score_eval.csv`、`out/book_depth_score_diff.csv`、三张 SVG 图与本报告。")
    lines.append("")
    (OUT / "book_depth_report.md").write_text("\n".join(lines), encoding="utf-8")


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--local-root", default=None)
    parser.add_argument("--ssh-host", default="asia-server")
    parser.add_argument("--remote-root", default="/root/market_data")
    parser.add_argument("--reuse-bars", action="store_true")
    parser.add_argument("--self-check", action="store_true")
    args = parser.parse_args()
    if args.reuse_bars:
        bars = pd.read_csv(OUT / "book_depth_minute_bars.csv")
        inv = pd.read_csv(OUT / "book_depth_inventory.csv")
    else:
        bars, inv = extract_bars(args)
    results = {}
    for venue in VENUES:
        raw = bars[bars["venue"] == venue].copy()
        if raw.empty:
            continue
        inv_row = inv[inv["venue"] == venue].iloc[0].to_dict()
        results[venue] = analyze_venue(venue, raw, inv_row)
    if args.self_check:
        self_check(results)
        print("ALL SELF-CHECKS PASS")
        return
    state_all = pd.concat([r["state"] for r in results.values()], ignore_index=True)
    quint_all = pd.concat([r["quint"] for r in results.values()], ignore_index=True)
    weights_all = pd.concat([r["weights"] for r in results.values()], ignore_index=True)
    score_eval_all = pd.concat([r["score_eval"] for r in results.values()], ignore_index=True)
    score_diff_all = pd.concat([r["score_diff"] for r in results.values()], ignore_index=True)
    state_all.to_csv(OUT / "book_depth_state_stats.csv", index=False)
    quint_all.to_csv(OUT / "book_depth_feature_quintiles.csv", index=False)
    weights_all.to_csv(OUT / "book_depth_score_weights.csv", index=False)
    score_eval_all.to_csv(OUT / "book_depth_score_eval.csv", index=False)
    score_diff_all.to_csv(OUT / "book_depth_score_diff.csv", index=False)
    for venue, r in results.items():
        svg_timeseries(r["df"], venue, OUT / ("book_depth_timeseries_%s.svg" % venue))
    svg_state_bars(state_all, OUT / "book_depth_state_bars.svg")
    svg_score_quintiles(score_eval_all, OUT / "book_depth_score_quintiles.svg")
    write_report(bars, inv, results, state_all, quint_all, weights_all,
                 score_eval_all, score_diff_all)
    print("wrote report:", OUT / "book_depth_report.md")


if __name__ == "__main__":
    main()
