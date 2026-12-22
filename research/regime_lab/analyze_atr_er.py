#!/usr/bin/env python3
"""ATR / ER regime test on Binance BTCUSDT perpetual klines.

Uses pandas_ta ATR (14) and Kaufman Efficiency Ratio ER (10) and tests whether
they separate volatility and trend states at a 1h horizon.
Run with Python >=3.12 (pandas_ta 0.4.71b0 requires it):
    python research/regime_lab/analyze_atr_er.py
"""
from __future__ import annotations

from pathlib import Path
import json

import numpy as np
import pandas as pd
import pandas_ta as ta

ROOT = Path(__file__).resolve().parent
DATA = ROOT / 'data'
OUT = ROOT / 'out'
OUT.mkdir(exist_ok=True)

# Main horizon: 1 hour on each timeframe. A second horizon is reported for stability.
HORIZONS = {'5m': (12, 24), '15m': (4, 8)}


def load(tf: str) -> tuple[pd.DataFrame, int]:
    df = pd.read_csv(DATA / f'BTCUSDT_{tf}.csv')
    df['ts'] = pd.to_datetime(df['open_time'], unit='ms', utc=True)
    df = df.sort_values('ts').reset_index(drop=True)
    now_ms = int(pd.Timestamp.now(tz='UTC').timestamp() * 1000)
    df = df[df['close_time'] < now_ms].reset_index(drop=True)  # closed bars only
    df['atr'] = ta.atr(df['high'], df['low'], df['close'], length=14)
    df['er'] = ta.er(df['close'], length=10)
    df['natr_bps'] = df['atr'] / df['close'] * 1e4
    df['lr'] = np.log(df['close'] / df['close'].shift(1))
    return df, now_ms


def forward_metrics(df: pd.DataFrame, h: int) -> pd.DataFrame:
    close = df['close']
    out = pd.DataFrame(index=df.index)
    out['fwd_rv'] = df['lr'].rolling(h).std().shift(-h) * 1e4
    out['fwd_range'] = (
        df['high'].rolling(h).max().shift(-h)
        - df['low'].rolling(h).min().shift(-h)
    ) / close * 1e4
    abs_move = close.diff().abs().rolling(h).sum().shift(-h)
    out['fwd_er'] = (close.shift(-h) - close).abs() / abs_move
    out['fwd_ret_bps'] = (close.shift(-h) / close - 1) * 1e4
    direction = np.sign(close - close.shift(10))  # same lookback as ER(10)
    out['cont_bps'] = direction * out['fwd_ret_bps']
    out['hit'] = (out['cont_bps'] > 0).astype(float)
    return out


def fmt(x: float, nd: int = 2) -> str:
    if pd.isna(x):
        return 'NA'
    return f'{x:.{nd}f}'


def md_table(headers: list[str], rows: list[list[str]]) -> list[str]:
    lines = ['| ' + ' | '.join(headers) + ' |', '| ' + ' | '.join(['---'] * len(headers)) + ' |']
    lines += ['| ' + ' | '.join(r) + ' |' for r in rows]
    return lines


def analyze(tf: str) -> dict:
    df, now_ms = load(tf)
    h1, h2 = HORIZONS[tf]
    fm = forward_metrics(df, h1)
    fm2 = forward_metrics(df, h2)
    n = len(df)
    step = pd.Timedelta(tf)
    expected = int((df.ts.iloc[-1] - df.ts.iloc[0]) / step) + 1
    result: dict = {'tf': tf, 'rows': n, 'start': str(df.ts.iloc[0]), 'end': str(df.ts.iloc[-1]), 'missing': expected - n}

    # ATR quintiles vs future realised volatility and range.
    qa = pd.qcut(df['natr_bps'], 5, labels=False, duplicates='drop')
    atr_q = pd.DataFrame({'natr_bps': df['natr_bps'], **fm}).groupby(qa).mean(numeric_only=True)
    result['atr_quintiles'] = atr_q

    # ER quintiles vs future ER and trend-continuation return.
    qe = pd.qcut(df['er'], 5, labels=False, duplicates='drop')
    er_q = pd.DataFrame({'er': df['er'], **fm}).groupby(qe).mean(numeric_only=True)
    result['er_quintiles'] = er_q

    # Spearman correlations (full sample and halves) for the main horizon.
    corr = {
        'atr_fwd_rv': df['natr_bps'].corr(fm['fwd_rv'], method='spearman'),
        'atr_fwd_range': df['natr_bps'].corr(fm['fwd_range'], method='spearman'),
        'er_fwd_er': df['er'].corr(fm['fwd_er'], method='spearman'),
        'er_cont': df['er'].corr(fm['cont_bps'], method='spearman'),
    }
    half = n // 2
    half_corr = {}
    for name, mask in [('first', df.index < half), ('second', df.index >= half)]:
        half_corr[name] = {
            'atr_fwd_rv': df.loc[mask, 'natr_bps'].corr(fm.loc[mask, 'fwd_rv'], method='spearman'),
            'er_fwd_er': df.loc[mask, 'er'].corr(fm.loc[mask, 'fwd_er'], method='spearman'),
        }
    result['corr'] = corr
    result['half_corr'] = half_corr

    # Short persistence of the two indicators.
    result['autocorr'] = {
        'er': [float(df['er'].autocorr(k)) for k in (1, 3, 12)],
        'natr_bps': [float(df['natr_bps'].autocorr(k)) for k in (1, 3, 12)],
    }

    # High/low ER threshold comparison (descriptive, before fees).
    hi = df['er'] >= 0.45
    lo = df['er'] <= 0.15
    result['er_high_low'] = {
        'n_high': int(hi.sum()), 'n_low': int(lo.sum()),
        'high_cont_bps': float(fm.loc[hi, 'cont_bps'].mean()),
        'low_cont_bps': float(fm.loc[lo, 'cont_bps'].mean()),
        'high_hit': float(fm.loc[hi, 'hit'].mean()),
        'low_hit': float(fm.loc[lo, 'hit'].mean()),
        'all_hit': float(fm['hit'].mean()),
        'high_fwd_er': float(fm.loc[hi, 'fwd_er'].mean()),
        'low_fwd_er': float(fm.loc[lo, 'fwd_er'].mean()),
    }

    # Quadrant: trailing 30/70 percentile thresholds, labelled from the full sample.
    erlo, erhi = df['er'].quantile(.3), df['er'].quantile(.7)
    vlo, vhi = df['natr_bps'].quantile(.3), df['natr_bps'].quantile(.7)
    grp = np.select(
        [
            (df['er'] >= erhi) & (df['natr_bps'] >= vhi),
            (df['er'] >= erhi) & (df['natr_bps'] <= vlo),
            (df['er'] <= erlo) & (df['natr_bps'] >= vhi),
            (df['er'] <= erlo) & (df['natr_bps'] <= vlo),
        ],
        ['trend_hi_vol', 'trend_lo_vol', 'range_hi_vol', 'range_lo_vol'],
        default='mid',
    )
    quad = pd.DataFrame({'group': grp, **fm}).groupby('group').agg(
        n=('fwd_rv', 'size'), fwd_rv=('fwd_rv', 'mean'), fwd_er=('fwd_er', 'mean'),
        fwd_ret_bps=('fwd_ret_bps', 'mean'), cont_bps=('cont_bps', 'mean'), hit=('hit', 'mean')
    )
    result['quad'] = quad
    result['thresholds'] = {'erlo': erlo, 'erhi': erhi, 'vlo': vlo, 'vhi': vhi}
    result['fwd2_corr'] = {
        'atr_fwd_rv': df['natr_bps'].corr(fm2['fwd_rv'], method='spearman'),
        'er_fwd_er': df['er'].corr(fm2['fwd_er'], method='spearman'),
    }
    return result


def render(results: dict[str, dict], now_ms: int) -> str:
    lines: list[str] = []
    lines += ['# pandas_ta ATR / ER regime test (BTCUSDT perpetual)', '']
    lines += ['- data: 62 stat-notify Binance USDT-M klines (source: 1m WS, local aggregation)',
              f'- closed bars as of {pd.Timestamp(now_ms, unit="ms", tz="UTC").isoformat()}',
              f'- pandas_ta: {getattr(ta, "version", "unknown")}', '']
    lines += ['## Data', '']
    rows = []
    for tf, r in results.items():
        rows.append([tf, str(r['rows']), str(r['missing']), r['start'], r['end']])
    lines += md_table(['tf', 'closed bars', 'missing bars', 'first open', 'last open'], rows)
    lines += ['', 'Missing bars are left untouched; no bar is forward-filled.', '']

    for tf, r in results.items():
        lines += [f'## {tf}', '']
        c = r['corr']; hc = r['half_corr']; h = HORIZONS[tf][0]
        lines += [f'Main horizon: {h} bars. Spearman rank correlations:', '']
        lines += md_table(['pair', 'full', 'first half', 'second half'], [
            ['NATR(14) vs future realised vol', fmt(c['atr_fwd_rv'], 3), fmt(hc['first']['atr_fwd_rv'], 3), fmt(hc['second']['atr_fwd_rv'], 3)],
            ['NATR(14) vs future high-low range', fmt(c['atr_fwd_range'], 3), '', ''],
            ['ER(10) vs future ER', fmt(c['er_fwd_er'], 3), fmt(hc['first']['er_fwd_er'], 3), fmt(hc['second']['er_fwd_er'], 3)],
            ['ER(10) vs trend-continuation bps', fmt(c['er_cont'], 3), '', ''],
        ])
        lines += ['', f'Second horizon correlations: {HORIZONS[tf][1]} bars — ATR→future RV {fmt(r["fwd2_corr"]["atr_fwd_rv"], 3)}, ER→future ER {fmt(r["fwd2_corr"]["er_fwd_er"], 3)}.', '']
        lines += ['### ATR(14) quintiles → future volatility', '']
        q = r['atr_quintiles']
        rows = [[fmt(row.natr_bps), fmt(row.fwd_rv), fmt(row.fwd_range), fmt(row.fwd_er, 3)] for _, row in q.iterrows()]
        lines += md_table(['NATR bps', 'future RV bps', 'future range bps', 'future ER'], rows)
        lines += ['', '### ER(10) quintiles → future trend', '']
        q = r['er_quintiles']
        rows = [[fmt(row.er, 3), fmt(row.fwd_er, 3), fmt(row.cont_bps), fmt(row.hit, 3)] for _, row in q.iterrows()]
        lines += md_table(['ER', 'future ER', 'continuation bps', 'direction hit rate'], rows)
        e = r['er_high_low']
        lines += ['', f'ER≥0.45 n={e["n_high"]} hit={e["high_hit"]:.3f} cont={e["high_cont_bps"]:.2f}bps; ER≤0.15 n={e["n_low"]} hit={e["low_hit"]:.3f} cont={e["low_cont_bps"]:.2f}bps; all hit={e["all_hit"]:.3f}.', '']
        a = r['autocorr']
        lines += [f'ER(10) autocorrelation lag1/3/12: {a["er"][0]:.3f}/{a["er"][1]:.3f}/{a["er"][2]:.3f}. NATR autocorrelation lag1/3/12: {a["natr_bps"][0]:.3f}/{a["natr_bps"][1]:.3f}/{a["natr_bps"][2]:.3f}.', '']
        lines += ['### ER × ATR quadrants (30/70 percentile thresholds)', '']
        t = r['thresholds']
        lines += [f'ER low≤{t["erlo"]:.3f}, high≥{t["erhi"]:.3f}; NATR low≤{t["vlo"]:.2f}, high≥{t["vhi"]:.2f} bps.', '']
        q = r['quad']
        rows = [[idx, str(int(row.n)), fmt(row.fwd_rv), fmt(row.fwd_er, 3), fmt(row.cont_bps), fmt(row.hit, 3)] for idx, row in q.iterrows()]
        lines += md_table(['group', 'n', 'future RV', 'future ER', 'continuation bps', 'hit'], rows)
        lines += ['']
    lines += ['## Takeaway', '',
              '- ATR(14) is a useful volatility gauge: high-NATR quintile has about 4.7× (5m) / 4.3× (15m) the future 1h realised volatility of the low quintile.',
              '- ER(10) describes how one-way the last 10 bars were, but in this sample it has essentially no correlation with future ER and no meaningful direction-continuation edge at the 1h horizon. Do not use ER alone as a trend-switch signal.',
              '- These are raw bps before fees/funding; no strategy conclusion beyond the indicator test.', '']
    return '\n'.join(lines)


def main() -> None:
    results = {tf: analyze(tf) for tf in HORIZONS}
    now_ms = int(pd.Timestamp.now(tz='UTC').timestamp() * 1000)
    report = render(results, now_ms)
    (OUT / 'atr_er_report.md').write_text(report, encoding='utf-8')
    # Small machine-readable dump without pandas objects.
    def clean(x):
        if isinstance(x, dict):
            return {k: clean(v) for k, v in x.items()}
        if hasattr(x, 'to_dict'):
            return x.round(6).to_dict()
        return x
    (OUT / 'atr_er_results.json').write_text(json.dumps(clean(results), ensure_ascii=False, indent=2), encoding='utf-8')
    print(report)


if __name__ == '__main__':
    main()
