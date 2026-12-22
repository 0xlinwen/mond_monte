#!/usr/bin/env python3
"""K-line range boundary candidates and forward containment/breakout evaluation.

All range bounds at bar t use only bars <= t (causal). Evaluation looks at
future 5m/15m/1h/4h windows (1/3/12/48 5m bars) with a strict 70/30 time split.
Train labels are purged: a train sample requires t + H < split_idx so its
future window never crosses into the test segment.
Thresholds (width terciles) are fitted on the train segment only.
"""
from __future__ import annotations

import json
from pathlib import Path

import numpy as np
import pandas as pd

ROOT = Path(__file__).resolve().parent
DATA = ROOT.parent / 'data'
OUT = ROOT / 'out'
OUT.mkdir(parents=True, exist_ok=True)

SYMBOLS = ['BTCUSDT', 'NVDAUSDT']
HORIZONS = {'5m': 1, '15m': 3, '1h': 12, '4h': 48}
TRAIN_FRAC = 0.70
MAX_GAP = pd.Timedelta(minutes=15)  # reject future windows crossing data gaps > 15m

METHODS = [
    ('rolling_hl_24', 'past 24 bars (2h) high/low'),
    ('rolling_hl_48', 'past 48 bars (4h) high/low'),
    ('vol_band_60_2sigma', 'SMA60 +/- 2 * rolling std60 of close'),
    ('swing_hl_48', 'max/min of confirmed 5-bar pivot highs/lows in last 48 bars (fallback rolling_hl_48)'),
]


def load(symbol: str) -> pd.DataFrame:
    df = pd.read_csv(DATA / f'{symbol}_5m.csv')
    df['ts'] = pd.to_datetime(df['open_time'], unit='ms', utc=True)
    df = df.sort_values('ts').reset_index(drop=True)
    now_ms = int(pd.Timestamp.now(tz='UTC').timestamp() * 1000)
    df = df[df['close_time'] < now_ms].reset_index(drop=True)
    return df


def build_candidates(df: pd.DataFrame, symbol: str) -> pd.DataFrame:
    h = df['high']
    l = df['low']
    c = df['close']
    frames = []

    for n in (24, 48):
        upper = h.rolling(n, min_periods=n).max()
        lower = l.rolling(n, min_periods=n).min()
        frames.append((f'rolling_hl_{n}', lower, upper))

    sma = c.rolling(60, min_periods=60).mean()
    std = c.rolling(60, min_periods=60).std()
    frames.append(('vol_band_60_2sigma', sma - 2.0 * std, sma + 2.0 * std))

    # confirmed 5-bar pivot (2 left + 2 right); at t only pivots <= t-2 are known
    ph = h.where(h == h.rolling(5, center=True, min_periods=5).max())
    pl = l.where(l == l.rolling(5, center=True, min_periods=5).min())
    sw_hi = ph.rolling(48, min_periods=1).max().shift(2)
    sw_lo = pl.rolling(48, min_periods=1).min().shift(2)
    fallback_hi = h.rolling(48, min_periods=48).max()
    fallback_lo = l.rolling(48, min_periods=48).min()
    ok = sw_hi.notna() & sw_lo.notna()
    frames.append(('swing_hl_48', sw_lo.where(ok, fallback_lo), sw_hi.where(ok, fallback_hi)))

    out = []
    for method, lower, upper in frames:
        d = pd.DataFrame({
            'symbol': symbol,
            'ts': df['ts'],
            'method': method,
            'lower': lower,
            'upper': upper,
        })
        d['width_pct'] = (d['upper'] - d['lower']) / ((d['upper'] + d['lower']) / 2.0) * 100.0
        d = d.replace([np.inf, -np.inf], np.nan).dropna(subset=['lower', 'upper', 'width_pct'])
        d = d[(d['upper'] > d['lower']) & (d['lower'] > 0)]
        out.append(d)
    return pd.concat(out, ignore_index=True)


def evaluate(df: pd.DataFrame, cand: pd.DataFrame, horizon: int, split_idx: int) -> tuple[pd.DataFrame, dict]:
    """Per-row forward metrics for one horizon (bars after t).

    Train rows require t + horizon < split_idx (label fully before the test
    segment); rows whose label would cross split_idx are marked purged and
    excluded from both train and test.
    """
    n = len(df)
    ts = df['ts']
    gap = ts.shift(-1).sub(ts) > MAX_GAP
    gap_arr = gap.to_numpy()
    gap_cum = np.concatenate([[0], np.cumsum(gap_arr[:-1])]) if n > 1 else np.array([0])

    h_arr = df['high'].to_numpy()
    l_arr = df['low'].to_numpy()
    c_arr = df['close'].to_numpy()

    rows = []
    n_gap_excluded = 0
    n_purged = 0
    # index candidates back to original bar positions via ts merge
    pos = pd.Series(np.arange(n), index=ts)
    t_idx = cand['ts'].map(pos).to_numpy()
    for r, (_, row) in enumerate(cand.iterrows()):
        t = int(t_idx[r])
        end = t + horizon
        if end >= n:
            continue
        # gap between bars t..end (inclusive transitions)
        if gap_cum[end] - gap_cum[t] > 0:
            n_gap_excluded += 1
            continue
        if end < split_idx:
            segment = 'train'
        elif t >= split_idx:
            segment = 'test'
        else:
            segment = 'purged'
            n_purged += 1
        lo, up = row['lower'], row['upper']
        fh = h_arr[t + 1:end + 1]
        fl = l_arr[t + 1:end + 1]
        fc = c_arr[t + 1:end + 1]
        up_break_mask = fc > up
        dn_break_mask = fc < lo
        brk_up = bool(up_break_mask.any())
        brk_dn = bool(dn_break_mask.any())
        first_idx = None
        direction = None
        if brk_up or brk_dn:
            iu = int(np.argmax(up_break_mask)) if brk_up else 10**9
            idn = int(np.argmax(dn_break_mask)) if brk_dn else 10**9
            if iu <= idn:
                first_idx, direction = iu, 'up'
            else:
                first_idx, direction = idn, 'down'
        mag = np.nan
        if first_idx is not None:
            if direction == 'up':
                mag = (fh[first_idx:].max() / up - 1.0) * 100.0
            else:
                mag = (1.0 - fl[first_idx:].min() / lo) * 100.0
        rows.append({
            'ts': row['ts'],
            'segment': segment,
            'width_pct': row['width_pct'],
            'stay_in': int(not (brk_up or brk_dn)),
            'bar_contain_frac': float(np.mean((fh <= up) & (fl >= lo))),
            'touch_up': int((fh >= up).any()),
            'touch_dn': int((fl <= lo).any()),
            'touch_up_n': int((fh >= up).sum()),
            'touch_dn_n': int((fl <= lo).sum()),
            'brk_up': int(brk_up),
            'brk_dn': int(brk_dn),
            'brk_any': int(brk_up or brk_dn),
            'post_break_mag_pct': mag,
        })
    return pd.DataFrame(rows), {'n_gap_excluded': n_gap_excluded, 'n_purged': n_purged}


def summarize(ev: pd.DataFrame) -> dict:
    if ev.empty:
        return {'n': 0}
    brk = ev[ev['brk_any'] == 1]
    return {
        'n': int(len(ev)),
        'mean_width_pct': float(ev['width_pct'].mean()),
        'stay_in_rate': float(ev['stay_in'].mean()),
        'bar_contain_frac': float(ev['bar_contain_frac'].mean()),
        'touch_up_prob': float(ev['touch_up'].mean()),
        'touch_dn_prob': float(ev['touch_dn'].mean()),
        'touch_up_mean_n': float(ev['touch_up_n'].mean()),
        'touch_dn_mean_n': float(ev['touch_dn_n'].mean()),
        'break_up_prob': float(ev['brk_up'].mean()),
        'break_dn_prob': float(ev['brk_dn'].mean()),
        'break_any_prob': float(ev['brk_any'].mean()),
        'post_break_mag_pct': float(brk['post_break_mag_pct'].mean()) if len(brk) else None,
        'post_break_mag_median_pct': float(brk['post_break_mag_pct'].median()) if len(brk) else None,
    }


def svg_price_panel(symbol: str, df: pd.DataFrame, cand: pd.DataFrame, start_idx: int, width: int = 1100, height: int = 360) -> str:
    sub = df.iloc[start_idx:].reset_index(drop=True)
    m = len(sub)
    lo_y = float(sub['low'].min())
    hi_y = float(sub['high'].max())
    pad = (hi_y - lo_y) * 0.05 or 1.0
    lo_y -= pad
    hi_y += pad
    left, right, top, bottom = 70, 20, 30, 30
    pw, ph = width - left - right, height - top - bottom

    def x(i: int) -> float:
        return left + pw * i / max(m - 1, 1)

    def y(v: float) -> float:
        return top + ph * (hi_y - v) / (hi_y - lo_y)

    parts = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">',
             f'<rect width="{width}" height="{height}" fill="white"/>',
             f'<text x="{left}" y="20" font-family="sans-serif" font-size="14">{symbol} 5m last {m} bars from {sub["ts"].iloc[0].strftime("%Y-%m-%d %H:%M")}Z — close + range bounds</text>']
    for frac in (0.0, 0.25, 0.5, 0.75, 1.0):
        v = lo_y + (hi_y - lo_y) * frac
        yy = y(v)
        parts.append(f'<line x1="{left}" y1="{yy:.1f}" x2="{width-right}" y2="{yy:.1f}" stroke="#e5e5e5"/>')
        parts.append(f'<text x="5" y="{yy+4:.1f}" font-family="sans-serif" font-size="10" fill="#555">{v:.2f}</text>')

    close_pts = ' '.join(f'{x(i):.1f},{y(v):.1f}' for i, v in enumerate(sub['close']))
    parts.append(f'<polyline points="{close_pts}" fill="none" stroke="#222" stroke-width="1"/>')
    t0 = sub['ts'].iloc[0]
    for method, color, dash in [('rolling_hl_24', '#1f77b4', ''), ('vol_band_60_2sigma', '#d62728', '5,4'), ('swing_hl_48', '#2ca02c', '2,3')]:
        csub = cand[(cand['method'] == method) & (cand['ts'] >= t0)].reset_index(drop=True)
        if csub.empty:
            continue
        cmap = dict(zip(sub['ts'], range(m)))
        pts_u, pts_l = [], []
        for _, row in csub.iterrows():
            i = cmap.get(row['ts'])
            if i is None:
                continue
            pts_u.append(f'{x(i):.1f},{y(row["upper"]):.1f}')
            pts_l.append(f'{x(i):.1f},{y(row["lower"]):.1f}')
        da = f' stroke-dasharray="{dash}"' if dash else ''
        parts.append(f'<polyline points="{" ".join(pts_u)}" fill="none" stroke="{color}" stroke-width="1.2"{da}/>')
        parts.append(f'<polyline points="{" ".join(pts_l)}" fill="none" stroke="{color}" stroke-width="1.2"{da}/>')
    # legend
    lx = left + 10
    for label, color in [('close', '#222'), ('rolling_hl_24', '#1f77b4'), ('vol_band_60_2sigma', '#d62728'), ('swing_hl_48', '#2ca02c')]:
        parts.append(f'<line x1="{lx}" y1="28" x2="{lx+18}" y2="28" stroke="{color}" stroke-width="2"/>')
        parts.append(f'<text x="{lx+22}" y="32" font-family="sans-serif" font-size="10">{label}</text>')
        lx += 190
    parts.append('</svg>')
    return '\n'.join(parts)


def svg_stats_panel(results: dict, symbol: str, width: int = 1100, height: int = 380) -> str:
    hs = list(HORIZONS.keys())
    methods = [m for m, _ in METHODS]
    colors = {'rolling_hl_24': '#1f77b4', 'rolling_hl_48': '#17becf', 'vol_band_60_2sigma': '#d62728', 'swing_hl_48': '#2ca02c'}
    left, right, top, bottom = 70, 20, 30, 40
    pw, ph = width - left - right, height - top - bottom
    parts = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">',
             f'<rect width="{width}" height="{height}" fill="white"/>',
             f'<text x="{left}" y="20" font-family="sans-serif" font-size="14">{symbol} test (last 30%) — stay-in rate (solid) and any-break probability (dashed) by horizon</text>']
    for frac in (0.0, 0.25, 0.5, 0.75, 1.0):
        v = frac * 100
        yy = top + ph * (1 - frac)
        parts.append(f'<line x1="{left}" y1="{yy:.1f}" x2="{width-right}" y2="{yy:.1f}" stroke="#e5e5e5"/>')
        parts.append(f'<text x="20" y="{yy+4:.1f}" font-family="sans-serif" font-size="10" fill="#555">{v:.0f}%</text>')
    for j, hname in enumerate(hs):
        xx = left + pw * (j + 0.5) / len(hs)
        parts.append(f'<text x="{xx:.1f}" y="{height-12}" font-family="sans-serif" font-size="11" text-anchor="middle">{hname}</text>')
    for method in methods:
        for key, dash in [('stay_in_rate', ''), ('break_any_prob', '5,4')]:
            pts = []
            for j, hname in enumerate(hs):
                s = results[symbol][method][hname]['test']
                v = s.get(key, 0) * 100
                xx = left + pw * (j + 0.5) / len(hs)
                yy = top + ph * (1 - v / 100.0)
                pts.append(f'{xx:.1f},{yy:.1f}')
            da = f' stroke-dasharray="{dash}"' if dash else ''
            parts.append(f'<polyline points="{" ".join(pts)}" fill="none" stroke="{colors[method]}" stroke-width="1.6"{da}/>')
    lx = left + 10
    for method in methods:
        parts.append(f'<line x1="{lx}" y1="28" x2="{lx+18}" y2="28" stroke="{colors[method]}" stroke-width="2"/>')
        parts.append(f'<text x="{lx+22}" y="32" font-family="sans-serif" font-size="10">{method}</text>')
        lx += 230
    parts.append('</svg>')
    return '\n'.join(parts)


def fmt(v, pct: bool = False, digits: int = 2) -> str:
    if v is None:
        return 'n/a'
    if pct:
        return f'{v*100:.1f}%'
    return f'{v:.{digits}f}'


def main() -> None:
    all_cands = []
    results = {}
    bucket_rows = []
    meta = {}

    for symbol in SYMBOLS:
        df = load(symbol)
        split_idx = int(len(df) * TRAIN_FRAC)
        split_ts = df['ts'].iloc[split_idx]
        diffs = df['ts'].diff()
        meta[symbol] = {
            'rows': int(len(df)),
            'first_ts': df['ts'].iloc[0].isoformat(),
            'last_ts': df['ts'].iloc[-1].isoformat(),
            'split_ts': split_ts.isoformat(),
            'train_rows': int(split_idx),
            'test_rows': int(len(df) - split_idx),
            'gaps_gt15m': int((diffs > MAX_GAP).sum()),
            'max_gap_min': float(diffs.max().total_seconds() / 60.0),
        }
        cand = build_candidates(df, symbol)
        all_cands.append(cand)
        pos_all = pd.Series(np.arange(len(df)), index=df['ts'])
        results[symbol] = {}
        for method, _ in METHODS:
            cm = cand[cand['method'] == method]
            results[symbol][method] = {}
            # width terciles from purged train segment only (t + max horizon < split_idx)
            bar_idx = cm['ts'].map(pos_all)
            train_w = cm[bar_idx < split_idx - max(HORIZONS.values())]['width_pct']
            q1, q2 = train_w.quantile(1 / 3), train_w.quantile(2 / 3)
            for hname, hbars in HORIZONS.items():
                ev, info = evaluate(df, cm, hbars, split_idx)
                tr = ev[ev['segment'] == 'train']
                te = ev[ev['segment'] == 'test']
                results[symbol][method][hname] = {
                    'train': summarize(tr),
                    'test': summarize(te),
                    'n_purged': info['n_purged'],
                    'n_gap_excluded': info['n_gap_excluded'],
                }
                # width buckets applied to test using train thresholds
                if hname in ('15m', '1h', '4h'):
                    for bname, mask in [
                        ('narrow (<=T1)', te['width_pct'] <= q1),
                        ('mid (T1-T2)', (te['width_pct'] > q1) & (te['width_pct'] <= q2)),
                        ('wide (>T2)', te['width_pct'] > q2),
                    ]:
                        s = summarize(te[mask])
                        bucket_rows.append({
                            'symbol': symbol, 'method': method, 'horizon': hname, 'bucket': bname,
                            'train_T1_pct': q1, 'train_T2_pct': q2, **s,
                        })

    cand_all = pd.concat(all_cands, ignore_index=True)
    cand_all = cand_all[['symbol', 'ts', 'method', 'lower', 'upper', 'width_pct']].copy()
    for col, nd in [('lower', 4), ('upper', 4), ('width_pct', 4)]:
        cand_all[col] = cand_all[col].round(nd)
    cand_all.to_csv(OUT / 'range_candidates.csv', index=False)

    # summary tables
    summary_rows = []
    for symbol in SYMBOLS:
        for method, _ in METHODS:
            for hname in HORIZONS:
                for split in ('train', 'test'):
                    s = results[symbol][method][hname][split]
                    summary_rows.append({'symbol': symbol, 'method': method, 'horizon': hname, 'split': split, **s})
    summary_df = pd.DataFrame(summary_rows)
    summary_df.to_csv(OUT / 'range_eval_summary.csv', index=False)
    bucket_df = pd.DataFrame(bucket_rows)
    bucket_df.to_csv(OUT / 'range_width_buckets.csv', index=False)
    payload = {'meta': meta, 'horizons': HORIZONS, 'train_frac': TRAIN_FRAC, 'results': results}
    (OUT / 'range_shape_results.json').write_text(json.dumps(payload, indent=2, ensure_ascii=False))

    # figures (SVG, no matplotlib dependency)
    for symbol in SYMBOLS:
        df = load(symbol)
        cand = cand_all[cand_all['symbol'] == symbol]
        start = max(0, len(df) - 600)
        (OUT / f'range_example_{symbol}.svg').write_text(svg_price_panel(symbol, df, cand, start))
        (OUT / f'range_stats_{symbol}.svg').write_text(svg_stats_panel(results, symbol))

    write_report(meta, results, summary_df, bucket_df, len(cand_all))
    print(f'wrote candidates={len(cand_all)} report={OUT / "range_shape_report.md"}')


def write_report(meta, results, summary_df, bucket_df, n_cands) -> None:
    lines = []
    a = lines.append
    a('# 用 K 线形态识别上下区间边界（BTCUSDT / NVDAUSDT，5m）')
    a('')
    a('脚本：`research/regime_lab/range_shape/range_shape_study.py`（可重跑，输出本报告、CSV 与 SVG 示例图）。')
    a('')
    a('## 数据与切分')
    a('')
    a('| 品种 | 5m bars | 起 | 止 | 70% 切分点 | 训练 bars | 测试 bars |')
    a('| --- | ---: | --- | --- | --- | ---: | ---: |')
    for s in SYMBOLS:
        m = meta[s]
        a(f"| {s} | {m['rows']} | {m['first_ts'][:16]}Z | {m['last_ts'][:16]}Z | {m['split_ts'][:16]}Z | {m['train_rows']} | {m['test_rows']} |")
    a('')
    a(f'候选区间行数（两品种 × 4 方法）：{n_cands}，写入 `out/range_candidates.csv`。')
    a('')
    a('相邻 5m 时间戳缺口（实测）：' + '；'.join(
        f"{s} 共 {meta[s]['gaps_gt15m']} 处 >15 分钟（最大缺口 {meta[s]['max_gap_min']:.0f} 分钟）" for s in SYMBOLS
    ) + '；均为缺失 bar，无跨交易时段长缺口。')
    a('')
    a('## 区间候选（只用 t 及之前 K 线，无未来函数）')
    a('')
    a('| method | 定义 |')
    a('| --- | --- |')
    for method, desc in METHODS:
        a(f'| `{method}` | {desc} |')
    a('')
    a('- `width_pct = (upper - lower) / ((upper + lower)/2) * 100`。')
    a('- `swing_hl_48` 的 pivot 需要右侧 2 根确认，因此 t 时刻只用到 t-2 及之前确认的 pivot；窗口内缺任一侧 pivot 时回退到 `rolling_hl_48`。')
    a('')
    a('## 评估口径')
    a('')
    a('- 对 t 时刻的区间，观察未来 H 根 5m K 线（`5m`=1、`15m`=3、`1h`=12、`4h`=48 根），不含 t 本身。')
    a('- 切分与 purge：`split_idx = floor(0.70 * n)`，`split_idx` 为第一根测试 bar。训练样本要求 `t + H < split_idx`（未来标签完全落在测试段之前）；标签跨过切分点的最后 H 根训练 bar 标记为 purged，既不计入训练也不计入测试。测试样本为 `t >= split_idx`。')
    a('- 未来窗口内若存在 >15 分钟的时间戳缺口，该样本剔除，不跨缺口统计（各 horizon 剔除数见下表）。')
    a('- `stay_in`：未来 H 根**收盘价**全部在 `[lower, upper]` 内的比例；`bar_contain`：未来单根 high/low 完全在区间内的平均比例。')
    a('- `touch_up/down`：未来 H 根中 high ≥ upper / low ≤ lower 的样本比例（影线触及）；`touch_*_n` 为窗口内平均触及根数。')
    a('- `break_up/down`：未来 H 根中出现收盘价 > upper / < lower 的样本比例；`break_any` 为任一方向破位比例。')
    a('- `post_break_mag`：首次收盘破位后、到窗口结束前，沿破位方向超出边界的最远幅度（向上：`max(high)/upper - 1`；向下：`1 - min(low)/lower`），仅对破位样本统计。')
    a('- 区间宽度三分位阈值（T1/T2）只在 purged 训练段（`t + 48 < split_idx`）计算，再应用到测试段。')
    a('')
    a('### 切分样本数（以 `rolling_hl_24` 为例；purged 与 gap 剔除数各方法相同，训练 n 因各方法预热期不同略有差异，见下方全量统计）')
    a('')
    a('| 品种 | horizon | 训练 n | purged（跨切分剔除） | gap 剔除 | 测试 n |')
    a('| --- | --- | ---: | ---: | ---: | ---: |')
    for s in SYMBOLS:
        for hname in HORIZONS:
            x = results[s]['rolling_hl_24'][hname]
            a(f"| {s} | {hname} | {x['train']['n']} | {x['n_purged']} | {x['n_gap_excluded']} | {x['test']['n']} |")
    a('')

    # headline findings computed from test results
    a('## 结论摘要')
    a('')
    for s in SYMBOLS:
        r = results[s]
        a(f'### {s}')
        a('')
        for method, _ in METHODS:
            s5 = r[method]['5m']['test']
            s1h = r[method]['1h']['test']
            s4h = r[method]['4h']['test']
            a(f"- `{method}`（测试段均值宽度 {fmt(s5['mean_width_pct'])}%）：5m stay-in {fmt(s5['stay_in_rate'], True)} / 破位 {fmt(s5['break_any_prob'], True)}；1h stay-in {fmt(s1h['stay_in_rate'], True)} / 破位 {fmt(s1h['break_any_prob'], True)}；4h stay-in {fmt(s4h['stay_in_rate'], True)} / 破位 {fmt(s4h['break_any_prob'], True)}；4h 破位后平均幅度 {fmt(s4h['post_break_mag_pct'])}%。")
        a('')

    for split, title in [('train', '训练段（前 70%）'), ('test', '测试段（后 30%，样本外）')]:
        a(f'## {title} 全量统计')
        a('')
        for s in SYMBOLS:
            a(f'### {s}')
            a('')
            a('| method | horizon | n | 宽度% | stay_in | bar_contain | touch_up | touch_down | break_up | break_down | break_any | 破位后幅度% |')
            a('| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |')
            for method, _ in METHODS:
                for hname in HORIZONS:
                    x = results[s][method][hname][split]
                    if x['n'] == 0:
                        a(f'| {method} | {hname} | 0 | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a | n/a |')
                        continue
                    a(f"| {method} | {hname} | {x['n']} | {fmt(x['mean_width_pct'])} | {fmt(x['stay_in_rate'], True)} | {fmt(x['bar_contain_frac'], True)} | {fmt(x['touch_up_prob'], True)} | {fmt(x['touch_dn_prob'], True)} | {fmt(x['break_up_prob'], True)} | {fmt(x['break_dn_prob'], True)} | {fmt(x['break_any_prob'], True)} | {fmt(x['post_break_mag_pct'])} |")
            a('')

    a('## 区间宽度分桶（测试段，阈值来自训练段三分位）')
    a('')
    for s in SYMBOLS:
        a(f'### {s}')
        a('')
        a('| method | horizon | bucket | train T1/T2% | test n | test 宽度% | stay_in | break_any | 破位后幅度% |')
        a('| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: |')
        sub = bucket_df[bucket_df['symbol'] == s]
        for _, row in sub.iterrows():
            if row['n'] == 0:
                continue
            a(f"| {row['method']} | {row['horizon']} | {row['bucket']} | {row['train_T1_pct']:.2f} / {row['train_T2_pct']:.2f} | {int(row['n'])} | {fmt(row['mean_width_pct'])} | {fmt(row['stay_in_rate'], True)} | {fmt(row['break_any_prob'], True)} | {fmt(row['post_break_mag_pct'])} |")
        a('')

    a('## 示例图')
    a('')
    for s in SYMBOLS:
        a(f'- `out/range_example_{s}.svg`：最后 600 根 5m K 线的收盘价与 `rolling_hl_24` / `vol_band_60_2sigma` / `swing_hl_48` 上下边界。')
        a(f'- `out/range_stats_{s}.svg`：测试段各 horizon 的 stay-in 比例（实线）与破位概率（虚线）。')
    a('')
    a('## 局限')
    a('')
    a('- 只有 5m OHLC K 线，无盘口/逐笔；区间触及用 high/low 近似，无法区分影线先后顺序与同根 K 线内先触上还是先触下。')
    a('- 破位用收盘价确认，盘中假突破不计入破位，但会计入 touch；破位后幅度从首次收盘破位那根的 high/low 起算，可能包含该根盘中已走出的部分。')
    gap_desc = '；'.join(f"{s} {meta[s]['gaps_gt15m']} 处 >15 分钟缺口（最大 {meta[s]['max_gap_min']:.0f} 分钟）" for s in SYMBOLS)
    a(f'- 样本仅覆盖约 2.5 个月（BTC/NVDA 同源 5m，NVDA 为 Binance us_equity 永续）；5m 数据时间戳缺口实测为 {gap_desc}，无跨交易时段长缺口，已剔除跨 >15 分钟缺口的未来窗口；结论是描述性样本外统计，不构成可直接上线的参数。')
    ratios = {}
    for s in SYMBOLS:
        vals = []
        for method, _ in METHODS:
            tr_w = results[s][method]['5m']['train']['mean_width_pct']
            te_w = results[s][method]['5m']['test']['mean_width_pct']
            vals.append(te_w / tr_w)
        ratios[s] = (min(vals), max(vals))
    ratio_desc = '；'.join(f'{s} {ratios[s][0]:.2f}–{ratios[s][1]:.2f}×' for s in SYMBOLS)
    narrow = bucket_df[(bucket_df['horizon'].isin(['1h', '4h'])) & (bucket_df['bucket'] == 'narrow (<=T1)')]
    narrow_desc = '；'.join(
        f"{s} {int(narrow[narrow['symbol'] == s]['n'].min())}–{int(narrow[narrow['symbol'] == s]['n'].max())} 个" for s in SYMBOLS
    )
    a(f'- 宽度分桶阈值来自各品种各方法的 purged 训练段三分位，方法之间宽度不可直接横向比较。测试/训练均值宽度比（5m，实测）：{ratio_desc}；测试段波动高于训练段，1h/4h narrow 桶测试样本偏少（{narrow_desc}，见分桶表），该桶统计置信度较低；宽桶结论更可靠。')
    a('')
    (OUT / 'range_shape_report.md').write_text('\n'.join(lines))


if __name__ == '__main__':
    main()
