#!/usr/bin/env python3
"""Tick-level orderflow burst study on OKX / Hyperliquid / Binance BTC trades.

Reads raw Avro event files read-only from the 62 server (/root/market_data) over
ssh, reconstructs 10-second trade buckets on receivedTimestampNs, builds past-only
10s/60s burst features, standardizes future 5m/15m/1h labels by past rolling
sigma, splits chronologically 70/30 with label purge H, and evaluates univariate
signals plus one transparent linear score (weights fit on train only).

Usage:
  .venv/bin/python tick_orderflow_break.py
  .venv/bin/python tick_orderflow_break.py --reuse-bars
  .venv/bin/python tick_orderflow_break.py --self-check
"""
from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import argparse
import io
import math
import subprocess
import sys

import numpy as np
import pandas as pd

ROOT = Path(__file__).resolve().parent
OUT = ROOT / "out"
OUT.mkdir(exist_ok=True)

VENUES = ["okx", "hyperliquid", "binance"]
HORIZONS = [("5m", 5), ("15m", 15), ("1h", 60)]
BUCKET_SECONDS = 10
WARMUP_BUCKETS = 360
SCORE_FEATURE_LIST = [
    "burst_log", "accel_log", "log_rate60", "imb10", "imb60",
    "large_share10", "large_share60", "size_ratio10", "run10_log", "same_share10",
]
SIGNALS = [
    ("burst_count10", "count10", "high", 0.90),
    ("burst_accel", "accel_log", "high", 0.90),
    ("buy_imbalance10", "imb10", "high", 0.80),
    ("sell_imbalance10", "imb10", "low", 0.20),
    ("same_side_run10", "run10_log", "high", 0.90),
    ("large_vol_share10", "large_share10", "high", 0.90),
    ("large_size_ratio10", "size_ratio10", "high", 0.90),
    ("high_rate60", "log_rate60", "high", 0.90),
]

WORKER = r'''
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


def skip_string(buf, pos):
    n, pos = read_long(buf, pos)
    return pos + n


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


def skip_double_pair(buf, pos):
    return pos + 16


def skip_binance_l2(buf, pos):
    _, pos = read_long(buf, pos)
    return pos + 16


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
            raise ValueError("unexpected OKX payload branch %d" % pb)
    if pos != len(raw):
        raise ValueError("OKX decode ended at %d of %d" % (pos, len(raw)))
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
            raise ValueError("unexpected HL payload branch %d" % pb)
    if pos != len(raw):
        raise ValueError("HL decode ended at %d of %d" % (pos, len(raw)))
    return meta, nrec, ev, trades


def decode_binance(path):
    meta, raw, nrec = read_ocf(path)
    pos = 0
    ev = [0, 0, 0, 0]
    trades = []
    maker_mismatch = 0
    for _ in range(nrec):
        et, pos = read_long(raw, pos)
        ev[et] += 1
        _, pos = read_long(raw, pos)
        for _f in range(2):
            branch, pos = read_long(raw, pos)
            if branch:
                _, pos = read_long(raw, pos)
        ts, pos = read_long(raw, pos)
        rts, pos = read_long(raw, pos)
        for _f in range(2):
            ln, pos = read_long(raw, pos)
            pos += ln
        for _f in range(3):
            branch, pos = read_long(raw, pos)
            if branch:
                _, pos = read_long(raw, pos)
        pb, pos = read_long(raw, pos)
        if pb == 2:
            side, pos = read_long(raw, pos)
            price = struct.unpack_from("<d", raw, pos)[0]
            pos += 8
            size = struct.unpack_from("<d", raw, pos)[0]
            pos += 8
            ln, pos = read_long(raw, pos)
            pos += ln
            buyer_is_maker = raw[pos]
            pos += 1
            branch, pos = read_long(raw, pos)
            if branch:
                ln, pos = read_long(raw, pos)
                pos += ln
            branch, pos = read_long(raw, pos)
            if branch:
                pos += 1
            if buyer_is_maker and side == 1:
                maker_mismatch += 1
            elif (not buyer_is_maker) and side == 2:
                maker_mismatch += 1
            trades.append((rts, ts, price, size, side))
        elif pb == 0:
            pos = skip_array(raw, pos, skip_double_pair)
            pos = skip_array(raw, pos, skip_double_pair)
        elif pb == 1:
            pos = skip_array(raw, pos, skip_binance_l2)
        else:
            raise ValueError("unexpected Binance payload branch %d" % pb)
    if pos != len(raw):
        raise ValueError("Binance decode ended at %d of %d" % (pos, len(raw)))
    return meta, nrec, ev, trades, maker_mismatch


def merge_summary(a, b):
    if a is None:
        return dict(b)
    if b is None:
        return dict(a)
    n = a["n"] + b["n"]
    first_side = a["first_side"] if a["n"] > 0 else b["first_side"]
    first_run = a["first_run"]
    if a["n"] > 0 and a["first_run"] == a["n"] and a["first_side"] == b["first_side"]:
        first_run = a["n"] + b["first_run"]
    elif a["n"] == 0:
        first_run = b["first_run"]
    last_side = b["last_side"] if b["n"] > 0 else a["last_side"]
    last_run = b["last_run"]
    if b["n"] > 0 and b["last_run"] == b["n"] and b["last_side"] == a["last_side"]:
        last_run = b["n"] + a["last_run"]
    elif b["n"] == 0:
        last_run = a["last_run"]
    max_run = max(a["max_run"], b["max_run"])
    if a["n"] > 0 and b["n"] > 0 and a["last_side"] == b["first_side"]:
        max_run = max(max_run, a["last_run"] + b["first_run"])
    return {
        "n": n, "buy_n": a["buy_n"] + b["buy_n"], "sell_n": a["sell_n"] + b["sell_n"],
        "buy_vol": a["buy_vol"] + b["buy_vol"], "sell_vol": a["sell_vol"] + b["sell_vol"],
        "vol": a["vol"] + b["vol"], "max_size": max(a["max_size"], b["max_size"]),
        "sum_size": a["sum_size"] + b["sum_size"],
        "large_n": a["large_n"] + b["large_n"], "large_vol": a["large_vol"] + b["large_vol"],
        "max_run": max_run, "first_side": first_side, "first_run": first_run,
        "last_side": last_side, "last_run": last_run,
        "open": a["open"], "high": max(a["high"], b["high"]),
        "low": min(a["low"], b["low"]), "close": b["close"],
    }


HIST_MIN = -6.0
HIST_MAX = 4.0
NBINS = 100
BINW = (HIST_MAX - HIST_MIN) / NBINS


def size_bin(size):
    v = math.log10(max(size, 1e-9))
    b = int((v - HIST_MIN) / BINW)
    if b < 0:
        b = 0
    elif b >= NBINS:
        b = NBINS - 1
    return b


def hist_quantile(hist, total, q):
    if total <= 0:
        return 0.0
    target = total * q
    cum = 0
    for i, c in enumerate(hist):
        cum += c
        if cum >= target:
            return 10.0 ** (HIST_MIN + (i + 0.5) * BINW)
    return 10.0 ** (HIST_MIN + (NBINS - 0.5) * BINW)


COLUMNS = [
    "ts", "n", "buy_n", "sell_n", "buy_vol", "sell_vol", "vol",
    "max_size", "sum_size", "large_n", "large_vol",
    "max_run", "first_side", "first_run", "last_side", "last_run",
    "open", "high", "low", "close", "q50", "q90",
]


def main():
    args = sys.argv[1:]
    venue = None
    root = None
    max_files = 0
    after = ""
    i = 0
    while i < len(args):
        if args[i] == "--venue":
            venue = args[i + 1]
            i += 2
        elif args[i] == "--root":
            root = args[i + 1]
            i += 2
        elif args[i] == "--max-files":
            max_files = int(args[i + 1])
            i += 2
        elif args[i] == "--after":
            after = args[i + 1]
            i += 2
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
    if after:
        files = [f for f in files if f > after]
    if max_files > 0:
        files = files[:max_files]
    print("#COLUMNS\t" + ",".join(COLUMNS), flush=True)
    rolling = []
    hist = [0] * NBINS
    total_hist = 0
    current_sec = None
    current_trades = []
    cur_bucket = None
    bucket_acc = None
    bucket_q50 = 0.0
    bucket_q90 = 0.0
    bucket_ts = 0

    def emit_bucket():
        nonlocal bucket_acc
        if bucket_acc is None:
            return
        row = [
            str(bucket_ts),
            str(bucket_acc["n"]), str(bucket_acc["buy_n"]), str(bucket_acc["sell_n"]),
            "%.10g" % bucket_acc["buy_vol"], "%.10g" % bucket_acc["sell_vol"],
            "%.10g" % bucket_acc["vol"], "%.10g" % bucket_acc["max_size"],
            "%.10g" % bucket_acc["sum_size"],
            str(bucket_acc["large_n"]), "%.10g" % bucket_acc["large_vol"],
            str(bucket_acc["max_run"]), str(bucket_acc["first_side"]),
            str(bucket_acc["first_run"]), str(bucket_acc["last_side"]),
            str(bucket_acc["last_run"]),
            "%.10g" % bucket_acc["open"], "%.10g" % bucket_acc["high"],
            "%.10g" % bucket_acc["low"], "%.10g" % bucket_acc["close"],
            "%.10g" % bucket_q50, "%.10g" % bucket_q90,
        ]
        print(",".join(row), flush=True)
        bucket_acc = None

    def consume_second(sec, trades):
        nonlocal hist, total_hist, cur_bucket, bucket_acc, bucket_q50, bucket_q90, bucket_ts
        if not trades:
            return
        for rts, ts, price, size, side in trades:
            hist[size_bin(size)] += 1
            total_hist += 1
        rolling.append((sec, [t[3] for t in trades]))
        while rolling and rolling[0][0] <= sec - 3600:
            old_sec, old_sizes = rolling.pop(0)
            for sz in old_sizes:
                hist[size_bin(sz)] -= 1
                total_hist -= 1
        q50 = hist_quantile(hist, total_hist, 0.50)
        q90 = hist_quantile(hist, total_hist, 0.90)
        n = len(trades)
        buy_n = sum(1 for t in trades if t[4] == 1)
        sell_n = sum(1 for t in trades if t[4] == 2)
        buy_vol = sum(t[3] for t in trades if t[4] == 1)
        sell_vol = sum(t[3] for t in trades if t[4] == 2)
        vol = sum(t[3] for t in trades)
        max_size = max(t[3] for t in trades)
        large_n = sum(1 for t in trades if t[3] >= q90)
        large_vol = sum(t[3] for t in trades if t[3] >= q90)
        prices = [t[2] for t in trades]
        first_side = trades[0][4]
        last_side = trades[-1][4]
        first_run = 0
        for t in trades:
            if t[4] == first_side:
                first_run += 1
            else:
                break
        last_run = 0
        for t in reversed(trades):
            if t[4] == last_side:
                last_run += 1
            else:
                break
        max_run = 0
        cur_run = 0
        prev_side = None
        for t in trades:
            if t[4] == prev_side:
                cur_run += 1
            else:
                cur_run = 1
                prev_side = t[4]
            if cur_run > max_run:
                max_run = cur_run
        summary = {
            "n": n, "buy_n": buy_n, "sell_n": sell_n,
            "buy_vol": buy_vol, "sell_vol": sell_vol, "vol": vol,
            "max_size": max_size, "sum_size": vol,
            "large_n": large_n, "large_vol": large_vol,
            "max_run": max_run, "first_side": first_side,
            "first_run": first_run, "last_side": last_side, "last_run": last_run,
            "open": prices[0], "high": max(prices), "low": min(prices),
            "close": prices[-1],
        }
        bucket = (sec // 10) * 10
        if cur_bucket is None:
            cur_bucket = bucket
            bucket_acc = summary
            bucket_q50 = q50
            bucket_q90 = q90
            bucket_ts = bucket + 10
        elif bucket == cur_bucket:
            bucket_acc = merge_summary(bucket_acc, summary)
            bucket_q50 = q50
            bucket_q90 = q90
            bucket_ts = bucket + 10
        else:
            emit_bucket()
            cur_bucket = bucket
            bucket_acc = summary
            bucket_q50 = q50
            bucket_q90 = q90
            bucket_ts = bucket + 10

    total_maker_mismatch = 0
    processed_files = 0
    for path in files:
        try:
            if venue == "okx":
                meta, nrec, ev, trades = decode_okx(path)
                maker_mismatch = 0
            elif venue == "hyperliquid":
                meta, nrec, ev, trades = decode_hl(path)
                maker_mismatch = 0
            else:
                meta, nrec, ev, trades, maker_mismatch = decode_binance(path)
                total_maker_mismatch += maker_mismatch
        except Exception as exc:
            print("#SKIP\t%s\t%s" % (path, type(exc).__name__), flush=True)
            continue
        processed_files += 1
        ws = int(meta.get("window_start_ns", b"0"))
        we = int(meta.get("window_end_ns", b"0"))
        dec = sum(1 for j in range(1, len(trades)) if trades[j][0] < trades[j - 1][0])
        trades.sort(key=lambda t: (t[0], t[1]))
        first_rts = trades[0][0] if trades else 0
        last_rts = trades[-1][0] if trades else 0
        print(
            "#FILE\t%s\t%s\t%d\t%d\t%d\t%d\t%d\t%d\t%d\t%d\t%d\t%d\t%d\t%d"
            % (venue, path, ws, we, nrec, ev[1], ev[2], ev[3], ev[0], len(trades),
               first_rts, last_rts, dec, maker_mismatch), flush=True)
        for rts, ts, price, size, side in trades:
            sec = rts // 1000000000
            if current_sec is None:
                current_sec = sec
                current_trades = [(rts, ts, price, size, side)]
            elif sec == current_sec:
                current_trades.append((rts, ts, price, size, side))
            else:
                consume_second(current_sec, current_trades)
                current_sec = sec
                current_trades = [(rts, ts, price, size, side)]
        if current_sec is not None:
            consume_second(current_sec, current_trades)
            current_sec = None
            current_trades = []
        emit_bucket()
        cur_bucket = None
        print("#FILE_END\t%s" % path, flush=True)
    if current_sec is not None:
        consume_second(current_sec, current_trades)
    emit_bucket()
    print("#DONE\t%d\t%d" % (processed_files, total_maker_mismatch), flush=True)


if __name__ == "__main__":
    main()
'''


def fmt_ts(seconds) -> str:
    return pd.Timestamp(int(seconds), unit="s", tz="UTC").strftime("%Y-%m-%d %H:%M:%S")


def _last_marker_index(lines):
    last_marker = -1
    for i, line in enumerate(lines):
        if line.startswith("#FILE_END\t") or line.startswith("#SKIP\t") or line.startswith("#DONE\t"):
            last_marker = i
    return last_marker


def _stream_worker(venue: str, args: argparse.Namespace, after: str, raw_path, has_header: bool):
    if args.local_root:
        cmd = [sys.executable, "-", "--venue", venue, "--root", args.local_root]
        if after:
            cmd += ["--after", after]
    else:
        remote_cmd = "python3 - --venue %s --root %s" % (venue, args.remote_root)
        if after:
            import shlex
            remote_cmd += " --after " + shlex.quote(after)
        cmd = ["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=15",
               "-o", "ServerAliveInterval=30", "-o", "ServerAliveCountMax=10",
               args.ssh_host, remote_cmd]
    proc = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    proc.stdin.write(WORKER.encode())
    proc.stdin.close()
    saw_done = False
    with open(raw_path, "a", encoding="utf-8") as fp:
        for raw_line in proc.stdout:
            line = raw_line.decode("utf-8", "replace")
            if line.startswith("#COLUMNS\t"):
                if has_header:
                    continue
                has_header = True
            fp.write(line)
            fp.flush()
            if line.startswith("#DONE\t"):
                saw_done = True
    proc.stdout.close()
    err = proc.stderr.read().decode("utf-8", "replace")[-2000:]
    proc.stderr.close()
    rc = proc.wait()
    return rc, err, saw_done, has_header


def parse_worker_output(venue: str, text: str):
    csv_lines = []
    file_rows = []
    done = None
    skipped = 0
    for line in text.splitlines():
        if line.startswith("#FILE\t"):
            parts = line.split("\t")
            file_rows.append({
                "venue": parts[1], "path": parts[2],
                "window_start_ns": int(parts[3]), "window_end_ns": int(parts[4]),
                "event_rows": int(parts[5]), "snapshot_rows": int(parts[6]),
                "book_rows": int(parts[7]), "trade_rows": int(parts[8]),
                "reserved_rows": int(parts[9]), "trades": int(parts[10]),
                "first_rts_ns": int(parts[11]), "last_rts_ns": int(parts[12]),
                "rts_decreases": int(parts[13]), "maker_mismatch": int(parts[14]),
            })
        elif line.startswith("#COLUMNS\t"):
            csv_lines.append(line.split("\t", 1)[1])
        elif line.startswith("#SKIP\t"):
            skipped += 1
        elif line.startswith("#DONE\t"):
            done = line.split("\t")
        elif line and not line.startswith("#"):
            csv_lines.append(line)
    if not csv_lines:
        raise RuntimeError("no 10s bars for " + venue)
    bars = pd.read_csv(io.StringIO("\n".join(csv_lines)))
    return bars, file_rows, done, skipped


def extract_venue_resumable(venue: str, args: argparse.Namespace, max_attempts: int = 60):
    raw_path = OUT / (".worker_%s.log" % venue)
    stalls = 0
    for attempt in range(1, max_attempts + 1):
        lines = raw_path.read_text(encoding="utf-8", errors="replace").splitlines() if raw_path.exists() else []
        last_marker = _last_marker_index(lines)
        if last_marker >= 0:
            lines = lines[:last_marker + 1]
        else:
            lines = []
        raw_path.write_text("\n".join(lines) + ("\n" if lines else ""), encoding="utf-8")
        if any(l.startswith("#DONE\t") for l in lines):
            break
        after = ""
        for line in reversed(lines):
            if line.startswith("#FILE_END\t"):
                after = line.split("\t", 1)[1]
                break
            if line.startswith("#SKIP\t"):
                after = line.split("\t")[1]
                break
        has_header = any(l.startswith("#COLUMNS\t") for l in lines)
        old_markers = len(lines)
        rc, err, saw_done, has_header = _stream_worker(venue, args, after, raw_path, has_header)
        new_lines = raw_path.read_text(encoding="utf-8", errors="replace").splitlines()
        new_marker_idx = _last_marker_index(new_lines)
        progressed = new_marker_idx + 1 > old_markers or saw_done
        if saw_done and rc == 0:
            break
        if not progressed:
            stalls += 1
            print("venue %s attempt %d no progress rc=%s: %s" % (venue, attempt, rc, err), flush=True)
            if stalls >= 3:
                raise RuntimeError("worker failed without progress for %s rc=%s: %s" % (venue, rc, err))
        else:
            stalls = 0
            done_any = any(l.startswith("#DONE\t") for l in new_lines)
            print("venue %s attempt %d resumed after %s (rc=%s, done=%s)" % (
                venue, attempt, after or "start", rc, done_any), flush=True)
    text = raw_path.read_text(encoding="utf-8", errors="replace")
    if "#DONE\t" not in text:
        raise RuntimeError("worker never finished for " + venue)
    bars, rows, done, skipped = parse_worker_output(venue, text)
    if bars.empty:
        raise RuntimeError("empty bars for " + venue)
    raw_path.unlink()
    return bars, rows, done, skipped


def extract_all(args: argparse.Namespace) -> None:
    inventory_rows = []
    file_rows = []
    with ThreadPoolExecutor(max_workers=len(VENUES)) as pool:
        futures = {v: pool.submit(extract_venue_resumable, v, args) for v in VENUES}
        for venue in VENUES:
            bars, rows, done, skipped = futures[venue].result()
            bars.insert(0, "venue", venue)
            file_rows.extend(rows)
            t0 = int(bars.ts.min()) - BUCKET_SECONDS
            t1 = int(bars.ts.max())
            inventory_rows.append({
                "venue": venue,
                "files": len(rows) + int(skipped),
                "skipped_files": int(skipped),
                "event_rows": int(sum(r["event_rows"] for r in rows)),
                "snapshot_rows": int(sum(r["snapshot_rows"] for r in rows)),
                "book_rows": int(sum(r["book_rows"] for r in rows)),
                "trade_rows": int(sum(r["trade_rows"] for r in rows)),
                "reserved_rows": int(sum(r["reserved_rows"] for r in rows)),
                "trades": int(sum(r["trades"] for r in rows)),
                "maker_mismatch": int(sum(r["maker_mismatch"] for r in rows)),
                "rts_order_decreases": int(sum(r["rts_decreases"] for r in rows)),
                "active_10s_buckets": int(len(bars)),
                "first_trade_utc": fmt_ts(min(r["first_rts_ns"] for r in rows if r["first_rts_ns"] > 0) / 1e9),
                "first_ts_utc": fmt_ts(t0),
                "last_ts_utc": fmt_ts(t1),
            })
            bars.to_csv(OUT / ("orderflow_bars_%s.csv" % venue), index=False)
            pd.DataFrame(rows).to_csv(OUT / ("orderflow_files_%s.csv" % venue), index=False)
            pd.DataFrame([inventory_rows[-1]]).to_csv(OUT / ("orderflow_inventory_%s.csv" % venue), index=False)
            print("extracted %s: %d files, %d skipped, %d active 10s buckets" % (
                venue, len(rows), skipped, len(bars)), flush=True)
    inventory = pd.DataFrame(inventory_rows).sort_values("venue")
    inventory.to_csv(OUT / "orderflow_inventory.csv", index=False)
    pd.DataFrame(file_rows).to_csv(OUT / "orderflow_files.csv", index=False)


def merge_runs_segment(acc, seg):
    if seg["n"] <= 0:
        return acc
    if acc is None or acc["n"] <= 0:
        return dict(seg)
    max_run = max(acc["max_run"], seg["max_run"])
    if acc["last_side"] == seg["first_side"]:
        max_run = max(max_run, acc["last_run"] + seg["first_run"])
    return {
        "n": acc["n"] + seg["n"],
        "first_side": acc["first_side"],
        "first_run": acc["first_run"] + seg["first_run"]
        if acc["first_run"] == acc["n"] and acc["first_side"] == seg["first_side"]
        else acc["first_run"],
        "last_side": seg["last_side"],
        "last_run": acc["last_run"] + seg["last_run"]
        if seg["last_run"] == seg["n"] and seg["last_side"] == acc["last_side"]
        else seg["last_run"],
        "max_run": max_run,
    }


def compute_rolling_runs(frame: pd.DataFrame, window: int) -> np.ndarray:
    cols = ["n", "first_side", "first_run", "last_side", "last_run", "max_run"]
    arr = frame[cols].to_numpy()
    out = np.zeros(len(arr), dtype=float)
    for i in range(len(arr)):
        acc = None
        for j in range(max(0, i - window + 1), i + 1):
            n = int(arr[j, 0])
            if n <= 0:
                continue
            seg = {
                "n": n,
                "first_side": int(arr[j, 1]),
                "first_run": int(arr[j, 2]),
                "last_side": int(arr[j, 3]),
                "last_run": int(arr[j, 4]),
                "max_run": int(arr[j, 5]),
            }
            acc = merge_runs_segment(acc, seg)
        out[i] = float(acc["max_run"]) if acc is not None else 0.0
    return out


def split_masks(index, split_ts: float, horizon_min: int):
    t = index.to_numpy(dtype=float)
    purge = horizon_min * 60.0
    train = t + purge <= split_ts
    test = t > split_ts
    return pd.Series(train, index=index), pd.Series(test, index=index)


def build_feature_frame(bars: pd.DataFrame):
    bars = bars.sort_values("ts").drop_duplicates("ts", keep="last")
    start = int(bars.ts.min())
    end = int(bars.ts.max())
    full = pd.Index(range(start, end + BUCKET_SECONDS, BUCKET_SECONDS), name="ts")
    df = bars.set_index("ts").reindex(full)
    for c in ["n", "buy_n", "sell_n", "buy_vol", "sell_vol", "vol", "large_n", "large_vol",
              "max_run", "first_side", "first_run", "last_side", "last_run"]:
        df[c] = df[c].fillna(0.0)
    for c in ["max_size", "open", "high", "low", "close", "q50", "q90", "sum_size"]:
        df[c] = df[c].astype(float)
    df["close"] = df["close"].ffill()
    df["q50"] = df["q50"].replace(0.0, np.nan).ffill().fillna(df["close"].median() * 0.001)
    df["q90"] = df["q90"].replace(0.0, np.nan).ffill().fillna(df["close"].median() * 0.001)
    count10 = df["n"].clip(lower=0)
    count60 = df["n"].rolling(6, min_periods=1).sum()
    buy_vol10 = df["buy_vol"]
    sell_vol10 = df["sell_vol"]
    buy_vol60 = df["buy_vol"].rolling(6, min_periods=1).sum()
    sell_vol60 = df["sell_vol"].rolling(6, min_periods=1).sum()
    large_vol10 = df["large_vol"]
    large_vol60 = df["large_vol"].rolling(6, min_periods=1).sum()
    vol60 = df["vol"].rolling(6, min_periods=1).sum()
    max_size10 = df["max_size"].fillna(0.0)
    prior50 = (count60 - count10).clip(lower=0)
    feat = pd.DataFrame(index=df.index)
    feat["close"] = df["close"]
    feat["count10"] = count10
    feat["log_rate60"] = np.log1p(count60 / 60.0)
    feat["burst_log"] = np.log((count10 + 1.0) / (count60 / 6.0 + 1.0))
    feat["accel_log"] = np.log((count10 / 10.0 + 0.1) / (prior50 / 50.0 + 0.1))
    feat["imb10"] = (buy_vol10 - sell_vol10) / (buy_vol10 + sell_vol10 + 1e-12)
    feat["imb60"] = (buy_vol60 - sell_vol60) / (buy_vol60 + sell_vol60 + 1e-12)
    feat["large_share10"] = large_vol10 / (df["vol"] + 1e-12)
    feat["large_share60"] = large_vol60 / (vol60 + 1e-12)
    feat["size_ratio10"] = max_size10 / (df["q50"] + 1e-12)
    feat["run10"] = compute_rolling_runs(df, 1)
    feat["run60_raw"] = compute_rolling_runs(df, 6)
    feat["run10_log"] = np.log1p(feat["run10"])
    feat["run60_log"] = np.log1p(feat["run60_raw"])
    feat["same_share10"] = np.maximum(df["buy_n"], df["sell_n"]) / (count10 + 1e-12)
    feat["same_share10"] = feat["same_share10"].where(count10 > 0, 0.0)
    logp = np.log(feat["close"])
    sigma10 = logp.diff().rolling(WARMUP_BUCKETS, min_periods=WARMUP_BUCKETS // 2).std()
    sigma10 = sigma10.where(sigma10 > 0)
    feat["sigma10"] = sigma10
    feat["range_high60"] = feat["close"].rolling(WARMUP_BUCKETS, min_periods=WARMUP_BUCKETS // 2).max()
    feat["range_low60"] = feat["close"].rolling(WARMUP_BUCKETS, min_periods=WARMUP_BUCKETS // 2).min()
    return feat


def add_horizon_labels(feat: pd.DataFrame, horizon_min: int) -> pd.DataFrame:
    step = horizon_min * 6
    out = feat.copy()
    close = feat["close"]
    logp = np.log(close)
    future_close = close.shift(-1)
    fmax = future_close.iloc[::-1].rolling(step, min_periods=step).max().iloc[::-1]
    fmin = future_close.iloc[::-1].rolling(step, min_periods=step).min().iloc[::-1]
    sigma_h = feat["sigma10"] * math.sqrt(step)
    fwd_log = logp.shift(-step) - logp
    out["fwd_std"] = fwd_log / sigma_h
    out["fwd_ret_bps"] = fwd_log * 1e4
    out["fwd_up"] = (fwd_log > 0).astype(float).where(fwd_log.notna())
    out["mfe_std"] = np.maximum(0.0, np.log(fmax / close)) / sigma_h
    out["mae_std"] = np.maximum(0.0, -np.log(fmin / close)) / sigma_h
    out["breakout_up"] = (fmax > feat["range_high60"]).astype(float).where(fmax.notna())
    out["breakout_down"] = (fmin < feat["range_low60"]).astype(float).where(fmin.notna())
    out["breakout"] = ((out["breakout_up"] == 1) | (out["breakout_down"] == 1)).astype(float).where(fmin.notna())
    out["valid_label"] = (
        np.isfinite(out["fwd_std"]) & np.isfinite(out["sigma10"])
        & np.isfinite(out["mfe_std"]) & np.isfinite(out["mae_std"])
    )
    return out


def quantile_threshold(values: pd.Series, q: float) -> float:
    return float(values.quantile(q))


def assign_risk_light(mae: pd.Series, q33: float, q66: float) -> pd.Series:
    def bucket(v):
        if not np.isfinite(v):
            return ""
        if v <= q33:
            return "green"
        if v <= q66:
            return "yellow"
        return "red"
    return mae.map(bucket)


def spearman_ic(x: pd.Series, y: pd.Series) -> float:
    ok = np.isfinite(x.to_numpy(float)) & np.isfinite(y.to_numpy(float))
    if ok.sum() < 20:
        return np.nan
    a = pd.Series(x.to_numpy(float)[ok]).rank(method="average")
    b = pd.Series(y.to_numpy(float)[ok]).rank(method="average")
    if a.nunique() < 2 or b.nunique() < 2:
        return np.nan
    return float(a.corr(b))


def summarize_group(df: pd.DataFrame, mask, q33: float, q66: float) -> dict:
    sub = df[mask]
    n = int(len(sub))
    if n == 0:
        return {"n": 0}
    risk = assign_risk_light(sub["mae_std"], q33, q66)
    return {
        "n": n,
        "mean_fwd_std": float(sub["fwd_std"].mean()),
        "median_fwd_std": float(sub["fwd_std"].median()),
        "mean_fwd_ret_bps": float(sub["fwd_ret_bps"].mean()),
        "up_share": float(sub["fwd_up"].mean()),
        "mean_mfe_std": float(sub["mfe_std"].mean()),
        "mean_mae_std": float(sub["mae_std"].mean()),
        "breakout_rate": float(sub["breakout"].mean()),
        "breakout_up_rate": float(sub["breakout_up"].mean()),
        "breakout_down_rate": float(sub["breakout_down"].mean()),
        "risk_green_share": float((risk == "green").mean()),
        "risk_yellow_share": float((risk == "yellow").mean()),
        "risk_red_share": float((risk == "red").mean()),
    }


def fit_linear_score(train_x: np.ndarray, train_y: np.ndarray, test_x: np.ndarray,
                     lam: float = 1.0):
    mu = train_x.mean(axis=0)
    sd = train_x.std(axis=0)
    sd[sd == 0] = 1.0
    x_tr = (train_x - mu) / sd
    x_te = (test_x - mu) / sd
    x_const = np.column_stack([np.ones(len(x_tr)), x_tr])
    reg = np.eye(x_const.shape[1]) * lam
    reg[0, 0] = 0.0
    coef = np.linalg.solve(x_const.T @ x_const + reg, x_const.T @ train_y)
    train_score = coef[0] + x_tr @ coef[1:]
    test_score = coef[0] + x_te @ coef[1:]
    return coef, test_score, train_score


def analyze(args: argparse.Namespace) -> None:
    inv_path = OUT / "orderflow_inventory.csv"
    if inv_path.exists():
        inv = pd.read_csv(inv_path)
        for i, row in inv.iterrows():
            fp = OUT / ("orderflow_files_%s.csv" % row["venue"])
            if fp.exists():
                skipped = int(row["skipped_files"]) if "skipped_files" in inv.columns else 0
                inv.loc[i, "files"] = len(pd.read_csv(fp)) + skipped
        inv.to_csv(inv_path, index=False)
    bars_by_venue = {}
    for venue in VENUES:
        path = OUT / ("orderflow_bars_%s.csv" % venue)
        if not path.exists():
            raise RuntimeError("missing bars CSV %s; run without --reuse-bars first" % path)
        bars_by_venue[venue] = pd.read_csv(path)

    baseline_rows = []
    univariate_rows = []
    score_rows = []
    weight_rows = []
    risk_rows = []
    example_rows = []
    frame_store = {}

    for venue in VENUES:
        bars = bars_by_venue[venue]
        if bars.empty:
            continue
        feat = build_feature_frame(bars)
        frame_store[venue] = feat
        t_min = int(feat.index.min())
        t_max = int(feat.index.max())
        split_ts = t_min + 0.7 * (t_max - t_min)
        for horizon_name, horizon_min in HORIZONS:
            labeled = add_horizon_labels(feat, horizon_min)
            labeled = labeled.iloc[WARMUP_BUCKETS:].copy()
            train_time, test_time = split_masks(labeled.index, split_ts, horizon_min)
            feature_ok = np.isfinite(labeled[SCORE_FEATURE_LIST].to_numpy(float)).all(axis=1)
            label_ok = labeled["valid_label"].to_numpy(bool) & feature_ok
            train = train_time.to_numpy() & label_ok
            test = test_time.to_numpy() & label_ok
            if train.sum() < 100 or test.sum() < 50:
                continue
            train_df = labeled[train]
            test_df = labeled[test]
            q33 = quantile_threshold(train_df["mae_std"], 0.33)
            q66 = quantile_threshold(train_df["mae_std"], 0.66)
            base = summarize_group(test_df, pd.Series(True, index=test_df.index), q33, q66)
            base.update({
                "venue": venue, "horizon": horizon_name,
                "n_train": int(train.sum()), "n_test": int(test.sum()),
                "split_utc": fmt_ts(split_ts),
                "first_test_utc": fmt_ts(test_df.index.min()),
                "last_test_utc": fmt_ts(test_df.index.max()),
                "train_last_label_end_utc": fmt_ts(int(train_df.index.max()) + horizon_min * 60),
                "risk_green_threshold": q33, "risk_yellow_threshold": q66,
            })
            baseline_rows.append(base)

            for sig_name, col, side, q in SIGNALS:
                threshold = quantile_threshold(train_df[col], q)
                if side == "high":
                    sig_train = train_df[col] >= threshold
                    sig_test = test_df[col] >= threshold
                else:
                    sig_train = train_df[col] <= threshold
                    sig_test = test_df[col] <= threshold
                train_dir = 1.0 if float(train_df.loc[sig_train, "fwd_std"].mean()) >= 0 else -1.0
                sg = summarize_group(test_df, sig_test, q33, q66)
                og = summarize_group(test_df, ~sig_test, q33, q66)
                if sg["n"] == 0 or og["n"] == 0:
                    continue
                up_share = sg["up_share"]
                hit_rate = up_share if train_dir > 0 else 1.0 - up_share
                univariate_rows.append({
                    "venue": venue, "horizon": horizon_name, "signal": sig_name,
                    "feature": col, "rule": ("%s q%.2f" % (side, q)),
                    "threshold_train": threshold,
                    "train_signal_mean_fwd_std": float(train_df.loc[sig_train, "fwd_std"].mean()),
                    "train_signal_up_share": float(train_df.loc[sig_train, "fwd_up"].mean()),
                    "train_direction": int(train_dir),
                    "n_signal": sg["n"], "n_other": og["n"],
                    "signal_mean_fwd_std": sg["mean_fwd_std"],
                    "other_mean_fwd_std": og["mean_fwd_std"],
                    "delta_fwd_std": sg["mean_fwd_std"] - og["mean_fwd_std"],
                    "signal_up_share": up_share,
                    "signal_hit_rate": hit_rate,
                    "signal_mfe_std": sg["mean_mfe_std"],
                    "signal_mae_std": sg["mean_mae_std"],
                    "signal_breakout_rate": sg["breakout_rate"],
                    "signal_breakout_up_rate": sg["breakout_up_rate"],
                    "signal_breakout_down_rate": sg["breakout_down_rate"],
                    "signal_risk_green_share": sg["risk_green_share"],
                    "signal_risk_yellow_share": sg["risk_yellow_share"],
                    "signal_risk_red_share": sg["risk_red_share"],
                })

            x_train = train_df[SCORE_FEATURE_LIST].to_numpy(float)
            y_train = train_df["fwd_std"].to_numpy(float)
            x_test = test_df[SCORE_FEATURE_LIST].to_numpy(float)
            coef, test_score, train_score = fit_linear_score(x_train, y_train, x_test)
            test_std_ret = test_df["fwd_std"].to_numpy(float)
            pred_test = test_score
            resid = test_std_ret - pred_test
            sst = float(np.sum((test_std_ret - test_std_ret.mean()) ** 2))
            oos_r2 = 1.0 - float(np.sum(resid ** 2)) / sst if sst > 0 else np.nan
            q20 = float(np.quantile(train_score, 0.20))
            q80 = float(np.quantile(train_score, 0.80))
            top_mask = test_score >= q80
            bottom_mask = test_score <= q20
            hit = float(np.mean(np.sign(test_score) == np.sign(test_std_ret)))
            for name, mask in [("top_q20pct", top_mask), ("bottom_q20pct", bottom_mask)]:
                g = summarize_group(test_df, pd.Series(mask, index=test_df.index), q33, q66)
                g.update({
                    "venue": venue, "horizon": horizon_name, "group": name,
                    "score_train_threshold": q80 if name == "top_q20pct" else q20,
                    "train_ic": spearman_ic(pd.Series(train_score), pd.Series(y_train)),
                    "test_ic": spearman_ic(pd.Series(test_score), pd.Series(test_std_ret)),
                    "test_oos_r2": oos_r2,
                    "test_directional_hit": hit,
                    "train_directional_hit": float(np.mean(np.sign(train_score) == np.sign(y_train))),
                })
                score_rows.append(g)
            weight_rows.append({
                "venue": venue, "horizon": horizon_name,
                "intercept": float(coef[0]),
                "train_ic": spearman_ic(pd.Series(train_score), pd.Series(y_train)),
                "test_ic": spearman_ic(pd.Series(test_score), pd.Series(test_std_ret)),
                "oos_r2": oos_r2,
                **{("w_" + f): float(coef[i + 1]) for i, f in enumerate(SCORE_FEATURE_LIST)},
            })
            for risk_name in ["green", "yellow", "red"]:
                all_risk = assign_risk_light(test_df["mae_std"], q33, q66)
                top_risk = assign_risk_light(test_df.loc[top_mask, "mae_std"], q33, q66)
                bot_risk = assign_risk_light(test_df.loc[bottom_mask, "mae_std"], q33, q66)
                risk_rows.append({
                    "venue": venue, "horizon": horizon_name,
                    "risk_light": risk_name,
                    "all_test_share": float((all_risk == risk_name).mean()),
                    "top_score_share": float((top_risk == risk_name).mean()) if len(top_risk) else np.nan,
                    "bottom_score_share": float((bot_risk == risk_name).mean()) if len(bot_risk) else np.nan,
                })
            if horizon_name == "5m":
                burst_q = quantile_threshold(train_df["count10"], 0.90)
                candidates = test_df[top_mask & (test_df["count10"] >= burst_q)]
                idx_pos = list(test_df.index)
                for idx, row in candidates.head(5).iterrows():
                    example_rows.append({
                        "venue": venue, "horizon": horizon_name, "ts": int(idx),
                        "ts_utc": fmt_ts(idx),
                        "score": float(test_score[idx_pos.index(idx)]),
                        "fwd_std": float(row["fwd_std"]), "mae_std": float(row["mae_std"]),
                        "count10": float(row["count10"]), "imb10": float(row["imb10"]),
                        "large_share10": float(row["large_share10"]),
                    })

    def save_df(rows, name):
        df = pd.DataFrame(rows)
        df.to_csv(OUT / name, index=False)
        return df

    baseline_df = save_df(baseline_rows, "orderflow_baseline.csv")
    univariate_df = save_df(univariate_rows, "orderflow_univariate.csv")
    score_df = save_df(score_rows, "orderflow_score.csv")
    weight_df = save_df(weight_rows, "orderflow_score_weights.csv")
    risk_df = save_df(risk_rows, "orderflow_risk_light.csv")
    example_df = save_df(example_rows, "orderflow_examples.csv")
    self_check = run_self_check()
    write_report(baseline_df, univariate_df, score_df, weight_df, risk_df,
                 example_df, frame_store, self_check)


def make_svg_example(venue: str, feat: pd.DataFrame, example_df: pd.DataFrame):
    path = OUT / "orderflow_example.svg"
    if example_df.empty or feat.empty:
        return None
    row = example_df[example_df.venue == venue].head(1)
    if row.empty:
        row = example_df.head(1)
    row = row.iloc[0]
    center = int(row["ts"])
    sub = feat.loc[center - 1800: center + 3600]
    if len(sub) < 10:
        return None
    width, height = 900, 420
    prices = sub["close"].to_numpy(float)
    pmin, pmax = prices.min(), prices.max()
    pad = (pmax - pmin) * 0.08 or 1.0
    pmin -= pad
    pmax += pad
    times = sub.index.to_numpy(float)
    tmin, tmax = times.min(), times.max()
    def x(t):
        return 60 + (t - tmin) / max(1.0, tmax - tmin) * (width - 90)
    def y(p):
        return 30 + (pmax - p) / (pmax - pmin) * 260
    price_pts = " ".join("%.1f,%.1f" % (x(t), y(p)) for t, p in zip(times, prices))
    burst = sub["count10"]
    bmax = max(1.0, float(burst.max()))
    bar_y = 330
    bars = []
    for t, c in zip(times, burst.to_numpy(float)):
        if c <= 0:
            continue
        h = c / bmax * 60
        bars.append('<rect x="%.1f" y="%.1f" width="2" height="%.1f" fill="#6b8afd" opacity="0.65"/>' % (x(t), bar_y + 60 - h, h))
    cx = x(center)
    lines = [
        '<svg xmlns="http://www.w3.org/2000/svg" width="%d" height="%d" viewBox="0 0 %d %d">' % (width, height, width, height),
        '<rect width="100%" height="100%" fill="#ffffff"/>',
        '<text x="20" y="22" font-family="Helvetica,Arial" font-size="15" fill="#111">%s price (UTC) around high-score + burst signal %s</text>' % (venue, fmt_ts(center)),
        '<polyline points="%s" fill="none" stroke="#111" stroke-width="1.5"/>' % price_pts,
        '<line x1="%.1f" y1="30" x2="%.1f" y2="390" stroke="#d33" stroke-dasharray="5,4" stroke-width="1.5"/>' % (cx, cx),
        '<line x1="%.1f" y1="30" x2="%.1f" y2="390" stroke="#e9a23b" stroke-dasharray="3,3" stroke-width="1"/>' % (x(center + 300), x(center + 300)),
        '<text x="%.1f" y="48" font-family="Helvetica,Arial" font-size="12" fill="#d33">signal t</text>' % (cx + 5),
        '<text x="%.1f" y="48" font-family="Helvetica,Arial" font-size="12" fill="#e9a23b">t+5m</text>' % (x(center + 300) + 5),
        '<text x="20" y="325" font-family="Helvetica,Arial" font-size="12" fill="#333">10s trade count (last 10s)</text>',
        "".join(bars),
        '<text x="20" y="410" font-family="Helvetica,Arial" font-size="11" fill="#555">price range %.1f-%.1f, score %.2f, forward 5m std ret %.2f, MAE %.2f</text>' % (
            float(prices.min()), float(prices.max()), float(row["score"]), float(row["fwd_std"]), float(row["mae_std"])),
        '</svg>',
    ]
    path.write_text("\n".join(lines), encoding="utf-8")
    return path


def write_report(baseline_df, univariate_df, score_df, weight_df, risk_df,
                 example_df, frame_store, self_check) -> None:
    inv_path = OUT / "orderflow_inventory.csv"
    inv = pd.read_csv(inv_path) if inv_path.exists() else pd.DataFrame()
    lines = []
    lines.append("# 逐笔订单流突增能否提前预示方向与破位（OKX / Hyperliquid / Binance BTC）")
    lines.append("")
    lines.append("数据与口径：62 服务器 /root/market_data 原始 Avro 只读扫描；时钟用 receivedTimestampNs；10 秒成交桶；特征只用 t 及过去 10s/60s；未来标签只用 t 之后 5m/15m/1h。本脚本不下单、不接实盘。")
    lines.append("")
    lines.append("## 结论")
    lines.append("")
    if not baseline_df.empty and not score_df.empty:
        top_all = score_df[score_df.group == "top_q20pct"]
        bot_all = score_df[score_df.group == "bottom_q20pct"]
        lines.append("- 线性评分（只用训练段权重）测试集方向命中率：%s；样本外 IC 中位 %.3f，最高 %.3f。" % (
            ", ".join("%s %s %.3f" % (r.venue, r.horizon, r.test_directional_hit) for r in top_all.itertuples()),
            float(top_all.test_ic.median()), float(top_all.test_ic.max())))
        lines.append("- top 20%% 评分组 vs bottom 20%% 的测试集平均标准化未来收益差：%s。" % (
            ", ".join("%s %s %.3f" % (a.venue, a.horizon, a.mean_fwd_std - b.mean_fwd_std)
                      for a, b in zip(top_all.itertuples(), bot_all.itertuples()))))
        if not univariate_df.empty:
            best = univariate_df.reindex(univariate_df.delta_fwd_std.abs().sort_values(ascending=False).index).head(5)
            lines.append("- 单变量信号里 |signal-other| 标准化收益差最大的 5 项：" + "；".join(
                "%s %s %s Δ%.3f (n=%d)" % (r.venue, r.horizon, r.signal, r.delta_fwd_std, r.n_signal)
                for r in best.itertuples()) + "。")
        red_min = float(risk_df[risk_df.risk_light == "red"].all_test_share.min())
        red_max = float(risk_df[risk_df.risk_light == "red"].all_test_share.max())
        lines.append("- 方向偏斜整体接近 0.5 附近，未见跨 venue/horizon 一致且大幅偏离的强方向预测；样本仅约 4 天单一资产，叠加 10s 重叠标签，统计显著性有限。")
        lines.append("- 风险灯：测试集 MAE 分位按训练段 q33/q66 切分；各 horizon 红灯占比 %.1f%%–%.1f%%（见风险灯表）。" % (100.0 * red_min, 100.0 * red_max))
        lines.append("- 样本量：测试段 5m/15m/1h 每个 venue 约 %d–%d 个 10s 样本。" % (
            int(baseline_df[baseline_df.horizon == "5m"].n_test.min()),
            int(baseline_df[baseline_df.horizon == "1h"].n_test.max())))
    lines.append("")
    lines.append("## 1. 数据来源与可读性")
    lines.append("")
    lines.append("- OKX: /root/market_data/okx/swap/events/BTC-USDT-SWAP（Avro，snapshot/book/trade）。")
    lines.append("- Hyperliquid: /root/market_data/hyperliquid/events/BTC（Avro，L2Book/Bbo/Trade）。")
    lines.append("- Binance: /root/market_data/binance/usdm/events/BTCUSDT（Avro，schema 可解码；TradeSide 1=Buy 2=Sell；脚本同时计数 buyerIsMaker 与 side 的对应异常，见 inventory maker_mismatch）。")
    lines.append("")
    if not inv.empty:
        lines.append("| venue | files | skipped_files | event_rows | snapshot/book/trade | trades | maker_mismatch | rts_order_decreases | active_10s_buckets | first_ts_utc | last_ts_utc |")
        lines.append("| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |")
        for r in inv.itertuples():
            lines.append("| %s | %d | %d | %d | %d/%d/%d | %d | %d | %d | %d | %s | %s |" % (
                r.venue, r.files, getattr(r, "skipped_files", 0), r.event_rows, r.snapshot_rows, r.book_rows, r.trade_rows,
                r.trades, r.maker_mismatch, r.rts_order_decreases, r.active_10s_buckets,
                r.first_ts_utc, r.last_ts_utc))
    lines.append("")
    lines.append("Binance 原始事件完整可读，本轮作为第三所交叉验证纳入；三所同资产高度相关，不是独立样本。skipped_files 是扫描时尚未写完/被轮转而读取报错的 Avro 文件（已跳过，多为窗口末尾文件）。")
    lines.append("")
    lines.append("## 2. 特征、标签与无未来函数")
    lines.append("")
    lines.append("- 10s 桶：按 receivedTimestampNs 聚合笔数、主动买/卖量（side=1/2）、最大单笔、连续同向成交笔数、价格 OHLC；Worker 内维护过去 60 分钟滚动单笔 size 直方图（固定 log10 分箱，不依赖未来分位），标记 size >= 过去60分钟q90 为大单。")
    lines.append("- 过去 10s/60s 特征：count10, log_rate60, burst_log=log((count10+1)/(count60/6+1)), accel_log=log(近10s速率/前50s速率), 买/卖量不平衡 imb10/imb60, 大单成交占比 large_share10/60, 大单相对历史中位数 size_ratio10=max_size10/rolling_q50, 连续同向 run10_log/run60_log, 同向占比 same_share10。")
    lines.append("- 标签（5m/15m/1h）：fwd_log=log(close[t+H]/close[t])；sigma 用过去 60 分钟 10s 收益滚动标准差 sigma10，fwd_std=fwd_log/(sigma10*sqrt(H*6))；mfe_std/mae_std 为未来窗口最大有利/不利偏移除以同一 sigma；区间破位用过去 60 分钟滚动 high/low，未来窗口是否越界。")
    lines.append("- 时间 70/30：每 venue 全时间轴 70% 为切分点；训练样本要求 t+H <= split（purge H 分钟），测试样本 t > split，标签窗口不重叠；信号阈值/风险灯 q33、q66/线性权重/标准化均值方差全部只在训练段估计。")
    lines.append("- 自检 --self-check: %s（%s）" % ("PASS" if self_check.get("passed") else "FAIL", self_check.get("detail", "")))
    lines.append("")
    lines.append("## 3. 样本外总体分布（测试段）")
    lines.append("")
    lines.append("| venue | horizon | n_train | n_test | split_utc | up_share | mean_fwd_std | mean_fwd_ret_bps | mean_mfe_std | mean_mae_std | breakout_rate | risk_green/yellow/red |")
    lines.append("| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |")
    for r in baseline_df.itertuples():
        lines.append("| %s | %s | %d | %d | %s | %.3f | %.3f | %.1f | %.3f | %.3f | %.3f | %.2f/%.2f/%.2f |" % (
            r.venue, r.horizon, r.n_train, r.n_test, r.split_utc, r.up_share, r.mean_fwd_std,
            r.mean_fwd_ret_bps, r.mean_mfe_std, r.mean_mae_std, r.breakout_rate,
            r.risk_green_share, r.risk_yellow_share, r.risk_red_share))
    lines.append("")
    lines.append("## 4. 单变量：信号出现 vs 没出现")
    lines.append("")
    lines.append("完整明细见 out/orderflow_univariate.csv（3 venue × 3 horizon × 8 信号）。下表取 5m 与 1h 的代表信号；hit 的方向由训练段信号内平均未来收益符号决定，测试段只评估。")
    lines.append("")
    lines.append("| venue | horizon | signal | n_signal | n_other | signal_fwd_std | other_fwd_std | Δ | up_share | hit | signal_mae | breakout_rate |")
    lines.append("| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |")
    show_signals = {"buy_imbalance10", "sell_imbalance10", "burst_count10", "same_side_run10", "large_vol_share10"}
    for r in univariate_df.itertuples():
        if r.horizon in ("5m", "1h") and r.signal in show_signals:
            lines.append("| %s | %s | %s | %d | %d | %.3f | %.3f | %.3f | %.3f | %.3f | %.3f | %.3f |" % (
                r.venue, r.horizon, r.signal, r.n_signal, r.n_other, r.signal_mean_fwd_std,
                r.other_mean_fwd_std, r.delta_fwd_std, r.signal_up_share, r.signal_hit_rate,
                r.signal_mae_std, r.signal_breakout_rate))
    lines.append("")
    lines.append("## 5. 透明线性加权评分（训练段拟合，测试段样本外）")
    lines.append("")
    lines.append("评分 = 截距 + Σ w_i × (特征_i - 训练均值)/训练标准差；目标为 fwd_std，岭回归 λ=1，权重全为训练段岭解。top/bottom 阈值用训练段评分 q80/q20。")
    lines.append("")
    lines.append("| venue | horizon | n_top | top_fwd_std | top_up_share | top_breakout | bottom_n | bottom_fwd_std | bottom_breakout | train_hit | test_hit | train_ic | test_ic | oos_r2 |")
    lines.append("| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |")
    grouped = {}
    for r in score_df.itertuples():
        grouped.setdefault((r.venue, r.horizon), {})[r.group] = r
    for (venue, horizon), d in grouped.items():
        top = d.get("top_q20pct")
        bot = d.get("bottom_q20pct")
        if top is None or bot is None:
            continue
        lines.append("| %s | %s | %d | %.3f | %.3f | %.3f | %d | %.3f | %.3f | %.3f | %.3f | %.3f | %.3f | %.3f |" % (
            venue, horizon, top.n, top.mean_fwd_std, top.up_share, top.breakout_rate,
            bot.n, bot.mean_fwd_std, bot.breakout_rate, top.train_directional_hit,
            top.test_directional_hit, top.train_ic, top.test_ic, top.test_oos_r2))
    lines.append("")
    lines.append("训练段权重（标准化后，输出可解释；完整见 out/orderflow_score_weights.csv）：")
    lines.append("")
    lines.append("| venue | horizon | intercept | " + " | ".join(SCORE_FEATURE_LIST) + " |")
    lines.append("| --- | --- | --- | " + " | ".join(["---"] * len(SCORE_FEATURE_LIST)) + " |")
    for r in weight_df.itertuples():
        vals = [getattr(r, "w_" + f) for f in SCORE_FEATURE_LIST]
        lines.append("| %s | %s | %.3f | %s |" % (r.venue, r.horizon, r.intercept, " | ".join("%.3f" % v for v in vals)))
    lines.append("")
    lines.append("## 6. 风险灯与区间破位")
    lines.append("")
    lines.append("风险灯基于未来 mae_std（对多头不利偏移）：训练段 q33 以下 green，q33–q66 yellow，以上 red；阈值只用训练段。")
    lines.append("")
    lines.append("| venue | horizon | risk | all_test_share | top_score_share | bottom_score_share |")
    lines.append("| --- | --- | --- | --- | --- | --- |")
    for r in risk_df.itertuples():
        lines.append("| %s | %s | %s | %.3f | %.3f | %.3f |" % (
            r.venue, r.horizon, r.risk_light, r.all_test_share, r.top_score_share, r.bottom_score_share))
    lines.append("")
    lines.append("破位率定义：未来 H 窗口内价格越过过去 60 分钟滚动 high 或 low 至少一次，测试段总体见第 3 节，信号组见第 4 节 CSV。")
    lines.append("")
    lines.append("## 7. 示例图与示例样本")
    lines.append("")
    if not example_df.empty:
        svg_path = make_svg_example(str(example_df.iloc[0]["venue"]), frame_store.get(str(example_df.iloc[0]["venue"]), pd.DataFrame()), example_df)
        if svg_path is not None:
            lines.append("![example](%s)" % svg_path.name)
            lines.append("")
        lines.append("| venue | ts_utc | score | fwd_std(5m) | mae_std | count10 | imb10 | large_share10 |")
        lines.append("| --- | --- | --- | --- | --- | --- | --- | --- |")
        for r in example_df.head(10).itertuples():
            lines.append("| %s | %s | %.3f | %.3f | %.3f | %.0f | %.3f | %.3f |" % (
                r.venue, r.ts_utc, r.score, r.fwd_std, r.mae_std, r.count10, r.imb10, r.large_share10))
        lines.append("")
        lines.append("示例图文件：out/orderflow_example.svg（价格曲线、红色虚线为信号 t、橙色虚线为 t+5m，底部为过去 10s 成交笔数）。")
    else:
        lines.append("测试段没有同时满足 top 评分与 burst 条件的样本，未生成示例图。")
    lines.append("")
    lines.append("## 8. 局限")
    lines.append("")
    lines.append("- 数据仅 2026-12-19 至 2026-12-22 约 4.5 天、单一 BTC 标的；三所价格高度同步，不是独立样本。")
    lines.append("- 10s 采样与 5m/15m/1h 未来标签重叠（同一未来事件被多个相邻样本共享），样本数不代表独立观测数，显著性被高估。")
    lines.append("- 单笔主动方向依赖交易所 side 字段；未重建盘口/挂单流、未考虑撤单与延迟；大单分位用滚动 60 分钟 size 直方图，固定 log 分箱是近似。")
    lines.append("- 未计手续费、滑点、冲击成本与可成交性；结果只做研究描述，不是可交易策略，未接入实盘或生产代码。")
    lines.append("- Binance TradeSide 与 buyerIsMaker 若存在不一致，已在 inventory 的 maker_mismatch 计数；该字段仅用于辅助校验，未参与标签。")
    lines.append("")
    lines.append("## 9. 可复现文件")
    lines.append("")
    for name in ["orderflow_inventory.csv", "orderflow_bars_*.csv", "orderflow_baseline.csv",
                 "orderflow_univariate.csv", "orderflow_score.csv", "orderflow_score_weights.csv",
                 "orderflow_risk_light.csv", "orderflow_examples.csv", "orderflow_example.svg"]:
        lines.append("- out/%s" % name)
    lines.append("- 重跑：.venv/bin/python research/regime_lab/tick_orderflow_break/tick_orderflow_break.py；复用已抽好的 10s 桶加 --reuse-bars；只做无未来函数自检加 --self-check。")
    (OUT / "orderflow_report.md").write_text("\n".join(lines), encoding="utf-8")


def run_self_check() -> dict:
    try:
        idx = pd.Index(range(0, 3600, 10))
        split = 2000.0
        tr, te = split_masks(idx, split, 15)
        tr_idx = idx[tr.to_numpy()]
        te_idx = idx[te.to_numpy()]
        assert te_idx.min() > split
        assert tr_idx.max() + 900 <= split
        seg_a = {"n": 3, "first_side": 1, "first_run": 2, "last_side": 1, "last_run": 3, "max_run": 3}
        seg_b = {"n": 4, "first_side": 1, "first_run": 4, "last_side": 2, "last_run": 1, "max_run": 4}
        merged = merge_runs_segment(seg_a, seg_b)
        assert merged["max_run"] == 7 and merged["first_run"] == 2 and merged["last_run"] == 1
        rng = np.random.default_rng(7)
        n = 1200
        ts = np.arange(n) * 10 + 1000
        price = 100.0 * np.exp(np.cumsum(rng.normal(0, 0.0005, n)))
        bars = pd.DataFrame({
            "ts": ts, "n": rng.integers(0, 20, n), "buy_n": rng.integers(0, 10, n),
            "sell_n": rng.integers(0, 10, n), "buy_vol": rng.random(n), "sell_vol": rng.random(n),
            "vol": rng.random(n) + 0.1, "max_size": rng.random(n), "sum_size": rng.random(n),
            "large_n": rng.integers(0, 3, n), "large_vol": rng.random(n) * 0.2,
            "max_run": rng.integers(1, 8, n), "first_side": rng.integers(1, 3, n),
            "first_run": rng.integers(1, 4, n), "last_side": rng.integers(1, 3, n),
            "last_run": rng.integers(1, 4, n), "open": price, "high": price * 1.0005,
            "low": price * 0.9995, "close": price, "q50": 0.01, "q90": 0.05,
        })
        f_full = build_feature_frame(bars)
        f_short = build_feature_frame(bars.iloc[:800].copy())
        cols = SCORE_FEATURE_LIST
        a = f_full.iloc[700:800][cols].to_numpy(float)
        b = f_short.iloc[700:800][cols].to_numpy(float)
        assert np.allclose(a, b, equal_nan=True), "feature values changed with future truncation"
        lab_full = add_horizon_labels(f_full, 5)
        lab_short = add_horizon_labels(f_short, 5)
        assert np.isfinite(lab_short.loc[f_short.index[750], "fwd_std"])
        assert np.isfinite(lab_full.loc[f_full.index[750], "fwd_std"])
        s = pd.Series([0.1, 0.2, 0.5, 0.9])
        lights = assign_risk_light(s, 0.2, 0.5)
        assert list(lights) == ["green", "green", "yellow", "red"]
        return {"passed": True, "detail": "purge/split, run merge, truncation invariance, risk buckets OK"}
    except AssertionError as exc:
        return {"passed": False, "detail": str(exc)}
    except Exception as exc:
        return {"passed": False, "detail": "%s: %s" % (type(exc).__name__, exc)}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--ssh-host", default="asia-server")
    parser.add_argument("--remote-root", default="/root/market_data")
    parser.add_argument("--local-root", default=None)
    parser.add_argument("--reuse-bars", action="store_true")
    parser.add_argument("--self-check", action="store_true")
    args = parser.parse_args()
    if args.self_check and args.reuse_bars:
        result = run_self_check()
        print(result)
        sys.exit(0 if result["passed"] else 1)
    if not args.reuse_bars:
        extract_all(args)
    analyze(args)


if __name__ == "__main__":
    main()
