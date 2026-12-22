#!/usr/bin/env python3
"""Compare time bars, volume bars and tick bars for the 1m BTCUSDT grid features."""
from pathlib import Path
import numpy as np
import pandas as pd
import pandas_ta as ta

from grid_strategy_study import grid_events

ROOT = Path(__file__).resolve().parent
DATA = ROOT / 'data'
OUT = ROOT / 'out'
W = 30
STEP = 0.0015


def load_1m() -> pd.DataFrame:
    d = pd.read_csv(DATA / 'BTCUSDT_1m.csv')
    d['ts'] = pd.to_datetime(d['open_time'], unit='ms', utc=True)
    d = d.sort_values('ts').reset_index(drop=True)
    now_ms = int(pd.Timestamp.now(tz='UTC').timestamp() * 1000)
    return d[d['close_time'] < now_ms].reset_index(drop=True)


def aggregate_bars(df: pd.DataFrame, target: float, target_col: str) -> pd.DataFrame:
    rows = []
    start = 0; acc = 0.0
    for i in range(len(df)):
        acc += float(df[target_col].iloc[i])
        if acc >= target:
            c = df.iloc[start:i+1]
            rows.append({
                'ts': c['ts'].iloc[0], 'end_idx': i,
                'open': c['open'].iloc[0], 'high': c['high'].max(), 'low': c['low'].min(),
                'close': c['close'].iloc[-1], 'volume': c['volume'].sum(), 'trades': c['trades'].sum(),
                'taker_buy_base': c['taker_buy_base'].sum(),
            })
            start = i + 1; acc = 0.0
    return pd.DataFrame(rows)


def feature_corr(d: pd.DataFrame, base: pd.DataFrame) -> dict:
    up, down = grid_events(d, STEP)
    u = up.rolling(W).sum(); dn = down.rolling(W).sum(); f = u + dn; drift = (u - dn).abs()
    purity = 2 * ((f - drift) / 2) / f.replace(0, np.nan)
    er = ta.er(d['close'], length=W)
    atr = ta.atr(d['high'], d['low'], d['close'], length=14) / d['close'] * 100
    dir = np.sign(d['close'] - d['close'].shift(W))
    out = {'rows': len(d), 'corr_fills_atr': f.corr(atr, method='spearman'), 'corr_1er_purity': (1 - er).corr(purity, method='spearman')}
    for h in [15, 60, 240]:
        idxs = d['end_idx'].to_numpy() if 'end_idx' in d else np.arange(len(d))
        ret = np.full(len(d), np.nan); rng = np.full(len(d), np.nan); fer = np.full(len(d), np.nan)
        for k, idx in enumerate(idxs):
            target_ts = base['ts'].iloc[idx] + pd.Timedelta(minutes=h)
            j = int(base['ts'].searchsorted(target_ts, side='left'))
            if j >= len(base): continue
            close0 = base['close'].iloc[idx]; close1 = base['close'].iloc[j]
            ret[k] = (close1 / close0 - 1) * 1e4
            rng[k] = (base['high'].iloc[idx+1:j+1].max() - base['low'].iloc[idx+1:j+1].min()) / close0 * 100
            absmove = base['close'].iloc[idx+1:j+1].diff().abs().sum()
            fer[k] = abs(close1 - close0) / absmove if absmove > 0 else np.nan
        ret_s = pd.Series(ret); rng_s = pd.Series(rng); fer_s = pd.Series(fer)
        out[f'corr_fills_rng_{h}m'] = f.corr(rng_s, method='spearman')
        out[f'corr_er_fer_{h}m'] = er.corr(fer_s, method='spearman')
        out[f'hit_{h}m'] = (np.sign(ret_s) == dir).mean()
    return out


def main() -> None:
    base = load_1m(); split = int(len(base) * .7)
    train = base.iloc[:split]
    vol_target = float(train['volume'].median())
    tick_target = float(train['trades'].median())
    time_df = base.copy(); time_df['end_idx'] = np.arange(len(base))
    vol = aggregate_bars(base, vol_target, 'volume')
    tick = aggregate_bars(base, tick_target, 'trades')
    rows = []
    for name, d in [('time_1m_W30', time_df), ('volume_W30', vol), ('tick_W30', tick)]:
        r = feature_corr(d, base); r['sample'] = name; rows.append(r)
    pd.DataFrame(rows).to_csv(OUT / 'volume_tick_bar_check.csv', index=False)
    print('targets volume', vol_target, 'trades', tick_target)
    print(pd.DataFrame(rows).round(3).to_string(index=False))


if __name__ == '__main__':
    main()
