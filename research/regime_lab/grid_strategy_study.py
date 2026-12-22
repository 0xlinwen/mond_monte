#!/usr/bin/env python3
"""High-frequency grid-regime signal research on BTCUSDT / NVDAUSDT 5m klines.

Features: hysteresis grid crossings, ER, ATR%, taker-flow imbalance, z-score.
Prototypes: (1) range -> ER-spike breakout trend-follow; (2) benign range mean-reversion.

Strict split: first 70% train, last 30% test. Thresholds are from train only.
Costs: per-side fee + 2 bps slippage. Entry/exit at next open; stops intrabar.
"""
from __future__ import annotations

from dataclasses import dataclass, asdict
from pathlib import Path
import json

import numpy as np
import pandas as pd
import pandas_ta as ta

ROOT = Path(__file__).resolve().parent
DATA = ROOT / 'data'
OUT = ROOT / 'out'
OUT.mkdir(exist_ok=True)

SYMBOLS = ['BTCUSDT', 'NVDAUSDT']
TF = '5m'
W = 12                  # 12 * 5m = 1h detection window
STEP_PCT = 0.0025       # 0.25% grid step (swing probe)
ATR_LEN = 14
Z_WINDOW = 60           # 5h dynamic range mean/std

# per-side fee and slippage in bps
COST_SCENARIOS = {
    'maker_0.02%': {'fee_bps': 2.0, 'slip_bps': 2.0},
    'taker_0.05%': {'fee_bps': 5.0, 'slip_bps': 2.0},
}

# 5m bars -> future horizons
HORIZONS = {'5m': 1, '15m': 3, '1h': 12, '4h': 48}


def load(symbol: str) -> pd.DataFrame:
    df = pd.read_csv(DATA / f'{symbol}_{TF}.csv')
    df['ts'] = pd.to_datetime(df['open_time'], unit='ms', utc=True)
    df = df.sort_values('ts').reset_index(drop=True)
    now_ms = int(pd.Timestamp.now(tz='UTC').timestamp() * 1000)
    df = df[df['close_time'] < now_ms].reset_index(drop=True)
    return df


def grid_events(df: pd.DataFrame, step_pct: float = STEP_PCT) -> tuple[pd.Series, pd.Series]:
    """Hysteresis grid on OHLC path: open -> low/high (close direction) -> close.

    An OHLC bar does not reveal its intrabar path; this is a path assumption,
    not tick data. Sensitivity to the opposite path is checked separately.
    """
    n = len(df)
    up = np.zeros(n, dtype=np.int32)
    down = np.zeros(n, dtype=np.int32)
    anchor = 0
    p0 = float(df['open'].iloc[0])
    log_step = np.log1p(step_pct)
    o = df['open'].to_numpy()
    h = df['high'].to_numpy()
    l = df['low'].to_numpy()
    c = df['close'].to_numpy()
    for i in range(n):
        seq = (o[i], l[i], h[i], c[i]) if c[i] >= o[i] else (o[i], h[i], l[i], c[i])
        for px in seq:
            pos = np.log(px / p0) / log_step
            if pos >= anchor + 1:
                k = int(np.floor(pos - anchor))
                up[i] += k
                anchor += k
            elif pos <= anchor - 1:
                k = int(np.floor(anchor - pos))
                down[i] += k
                anchor -= k
    return pd.Series(up), pd.Series(down)


def add_features(df: pd.DataFrame) -> pd.DataFrame:
    up, down = grid_events(df)
    u = up.rolling(W).sum()
    d = down.rolling(W).sum()
    fills = u + d
    drift = (u - d).abs()
    pairs = (fills - drift) / 2
    df['up_w'] = u
    df['down_w'] = d
    df['grid_fills'] = fills
    df['grid_net_drift'] = drift
    df['grid_pairs'] = pairs
    df['grid_chop_purity'] = 2 * pairs / fills.replace(0, np.nan)
    df['er'] = ta.er(df['close'], length=W)
    df['atr'] = ta.atr(df['high'], df['low'], df['close'], length=ATR_LEN)
    df['atr_pct'] = df['atr'] / df['close'] * 100
    df['ofi'] = (2 * df['taker_buy_base'].rolling(W).sum() - df['volume'].rolling(W).sum()) / df['volume'].rolling(W).sum()
    df['dir'] = np.sign(df['close'] - df['close'].shift(W))
    df['z60'] = (df['close'] - df['close'].rolling(Z_WINDOW).mean()) / df['close'].rolling(Z_WINDOW).std()
    # continuous-trading boundaries (gaps in timestamp); used for NVDA gaps
    df['gap_after'] = df['ts'].shift(-1).sub(df['ts']) > pd.Timedelta(minutes=5 * 1.5)
    return df


def add_forward(df: pd.DataFrame) -> pd.DataFrame:
    for name, h in HORIZONS.items():
        df[f'ret_{name}'] = (df['close'].shift(-h) / df['close'] - 1) * 1e4
        df[f'rng_{name}'] = (df['high'].rolling(h).max().shift(-h) - df['low'].rolling(h).min().shift(-h)) / df['close'] * 100
        df[f'hit_{name}'] = (np.sign(df[f'ret_{name}']) == df['dir']).astype(float)
        df.loc[df[f'ret_{name}'] == 0, f'hit_{name}'] = np.nan
    return df


def thresholds_from_train(df: pd.DataFrame, split: int) -> dict:
    tr = df.iloc[:split]
    return {
        'fills_q70': float(tr['grid_fills'].quantile(.7)),
        'fills_q50': float(tr['grid_fills'].quantile(.5)),
        'er_q30': float(tr['er'].quantile(.3)),
        'er_q70': float(tr['er'].quantile(.7)),
        'purity_q70': float(tr['grid_chop_purity'].quantile(.7)),
        'atr_q30': float(tr['atr_pct'].quantile(.3)),
        'abs_ofi_q50': float(tr['ofi'].abs().quantile(.5)),
    }


def state_buckets(df: pd.DataFrame, split: int, th: dict) -> pd.DataFrame:
    rows = []
    for period, lo, hi in [('train', 0, split), ('test', split, len(df))]:
        x = df.iloc[lo:hi]
        for freq in ['low', 'high']:
            for er_state in ['low', 'high']:
                for flow in ['neg', 'pos']:
                    m = (
                        (x['grid_fills'] <= th['fills_q70']) if freq == 'low' else (x['grid_fills'] >= th['fills_q70'])
                    ) & (
                        (x['er'] <= th['er_q30']) if er_state == 'low' else (x['er'] >= th['er_q70'])
                    ) & ((x['ofi'] < 0) if flow == 'neg' else (x['ofi'] > 0))
                    y = x[m]
                    for name in HORIZONS:
                        rows.append({
                            'period': period, 'freq': freq, 'er_state': er_state, 'flow': flow,
                            'horizon': name, 'n': len(y),
                            'mean_ret_bps': y[f'ret_{name}'].mean(),
                            'median_ret_bps': y[f'ret_{name}'].median(),
                            'q10_ret_bps': y[f'ret_{name}'].quantile(.1),
                            'q90_ret_bps': y[f'ret_{name}'].quantile(.9),
                            'range_pct': y[f'rng_{name}'].mean(),
                            'hit': y[f'hit_{name}'].mean(),
                        })
    return pd.DataFrame(rows)


def signal_breakout(df: pd.DataFrame, th: dict) -> tuple[pd.Series, pd.Series]:
    er_rise = (df['er'] >= 0.60) & (df['er'].shift(3) < 0.25)
    active = er_rise & (df['grid_net_drift'] >= 3) & (df['grid_fills'] >= th['fills_q70'])
    up = (df['up_w'] > df['down_w']) & (df['ofi'] > 0)
    down = (df['up_w'] < df['down_w']) & (df['ofi'] < 0)
    return active & up, active & down


def signal_range(df: pd.DataFrame, th: dict) -> tuple[pd.Series, pd.Series]:
    # cost-aware ATR floor: 0.20% > round-trip 0.14% (taker + slippage)
    base = (df['er'] <= th['er_q30']) & (df['grid_chop_purity'] >= th['purity_q70'])
    base &= (df['atr_pct'] >= 0.20) & (df['grid_fills'] >= th['fills_q50'])
    base &= df['ofi'].abs() <= th['abs_ofi_q50']
    # do not enter if the break-net risk switch is already active
    base &= df['grid_net_drift'] < 3
    return base & (df['z60'] <= -1.5), base & (df['z60'] >= 1.5)


@dataclass
class Trade:
    strategy: str
    symbol: str
    period: str
    cost_name: str
    side: str
    signal_i: int
    entry_i: int
    exit_i: int
    entry_time: str
    exit_time: str
    entry_price: float
    exit_price: float
    gross_return: float
    net_return: float
    reason: str
    hold_bars: int
    signal_er: float
    signal_drift: float
    signal_ofi: float
    fee_cost: float
    slip_cost: float


def simulate(df: pd.DataFrame, long_sig: pd.Series, short_sig: pd.Series, start: int, end: int,
             *, strategy: str, symbol: str, period: str, cost: dict, cost_name: str, params: dict) -> tuple[list[Trade], np.ndarray]:
    fee = cost['fee_bps'] / 1e4
    slip = cost['slip_bps'] / 1e4
    n = len(df)
    o = df['open'].to_numpy(); h = df['high'].to_numpy(); l = df['low'].to_numpy(); c = df['close'].to_numpy()
    atr = df['atr'].to_numpy(); er = df['er'].to_numpy(); drift = df['grid_net_drift'].to_numpy(); z = df['z60'].to_numpy()
    gap_after = df['gap_after'].to_numpy()
    trades: list[Trade] = []
    equity = 1.0
    eq_curve = np.full(n, np.nan, dtype=float)
    eq_curve[:start] = 1.0
    cooldown_until = start
    i = start

    def next_open_exit(j: int, side: int) -> tuple[int, float]:
        if j + 1 < end:
            return j + 1, o[j + 1] * (1 - side * slip)
        return j, c[j] * (1 - side * slip)

    while i < end - 1:
        if i < cooldown_until:
            eq_curve[i] = equity
            i += 1
            continue
        is_long = bool(long_sig.iloc[i])
        is_short = bool(short_sig.iloc[i])
        if not (is_long or is_short) or gap_after[i]:
            eq_curve[i] = equity
            i += 1
            continue
        side = 1 if is_long else -1
        entry_i = i + 1
        entry_price = o[entry_i] * (1 + side * slip)
        sig_atr = atr[i]
        if strategy == 'breakout':
            hard = entry_price * (1 - side * params['hard_stop'])
            trail = entry_price - side * params['atr_k'] * sig_atr
            stop = max(trail, hard) if side == 1 else min(trail, hard)
        else:
            hard = entry_price * (1 - side * params['hard_stop'])
            stop = entry_price - side * params['atr_k'] * sig_atr
            stop = max(stop, hard) if side == 1 else min(stop, hard)
        peak = entry_price
        exit_i = None; exit_price = None; reason = None
        for j in range(entry_i, end):
            # stop uses the stop known before this bar opens
            if side == 1 and l[j] <= stop:
                exit_price = min(o[j], stop) * (1 - slip); exit_i = j; reason = 'stop'; break
            if side == -1 and h[j] >= stop:
                exit_price = max(o[j], stop) * (1 + slip); exit_i = j; reason = 'stop'; break
            # update trailing stop after seeing this bar
            if side == 1:
                peak = max(peak, h[j])
                stop = max(stop, peak - params['atr_k'] * atr[j], hard)
            else:
                peak = min(peak, l[j])
                stop = min(stop, peak + params['atr_k'] * atr[j], hard)
            # state-based exit at next open
            exit_signal = False
            if strategy == 'breakout':
                exit_signal = (j > entry_i and er[j] < params['er_exit'])
            else:
                exit_signal = (j > entry_i and ((z[j] >= 0) if side == 1 else (z[j] <= 0)))
                exit_signal = exit_signal or (j >= entry_i and (er[j] >= 0.60 or drift[j] >= 3))
            if exit_signal:
                if gap_after[j]:
                    exit_i = j; exit_price = c[j] * (1 - side * slip); reason = 'risk_switch' if strategy == 'range' else 'er_decay'
                else:
                    exit_i, exit_price = next_open_exit(j, side)
                    reason = 'risk_switch' if strategy == 'range' else 'er_decay'
                break
            if j - entry_i + 1 >= params['max_hold']:
                if gap_after[j]:
                    exit_i = j; exit_price = c[j] * (1 - side * slip); reason = 'time_stop'
                else:
                    exit_i, exit_price = next_open_exit(j, side); reason = 'time_stop'
                break
            if gap_after[j]:
                exit_i = j; exit_price = c[j] * (1 - side * slip); reason = 'gap_close'
                break
        if exit_i is None:
            exit_i = end - 1; exit_price = c[exit_i] * (1 - side * slip); reason = 'period_end'
        # cost and trade return; entry/exit prices already include slippage
        gross = (exit_price / entry_price - 1) if side == 1 else (1 - exit_price / entry_price)
        net = gross - 2 * fee
        # approximate bar-by-bar mark-to-market equity for drawdown
        eq_before = equity
        for j in range(entry_i, exit_i + 1):
            mark = (c[j] / entry_price - 1) if side == 1 else (1 - c[j] / entry_price)
            eq_curve[j] = eq_before * (1 + mark - 2 * fee)
        equity = eq_before * (1 + net)
        eq_curve[exit_i] = equity
        fee_cost = eq_before * fee * 2
        slip_cost = eq_before * slip * 2
        trades.append(Trade(
            strategy=strategy, symbol=symbol, period=period, cost_name=cost_name, side='long' if side == 1 else 'short',
            signal_i=i, entry_i=entry_i, exit_i=exit_i,
            entry_time=str(df['ts'].iloc[entry_i]), exit_time=str(df['ts'].iloc[exit_i]),
            entry_price=float(entry_price), exit_price=float(exit_price), gross_return=float(gross),
            net_return=float(net), reason=reason, hold_bars=exit_i - entry_i,
            signal_er=float(er[i]), signal_drift=float(drift[i]), signal_ofi=float(df['ofi'].iloc[i]),
            fee_cost=float(fee_cost), slip_cost=float(slip_cost),
        ))
        cooldown_until = exit_i + params['cooldown']
        i = exit_i
    # forward-fill flat periods; after the last exit, equity is flat at the final value
    eq_curve[start:end] = pd.Series(eq_curve[start:end]).ffill().fillna(1.0).to_numpy()
    if trades:
        eq_curve[trades[-1].exit_i:end] = equity
    else:
        eq_curve[start:end] = 1.0
    return trades, eq_curve


def metrics(trades: list[Trade], eq: np.ndarray, times: pd.Series, label: str) -> dict:
    eq = np.asarray(eq, dtype=float)
    eq = eq / eq[0] if eq[0] else eq
    total_return = eq[-1] - 1
    peak = np.maximum.accumulate(eq)
    mdd = float(np.max(1 - eq / peak)) if len(eq) else np.nan
    s = pd.Series(eq, index=pd.to_datetime(times, utc=True))
    daily = s.resample('D').last().ffill().pct_change().dropna()
    sharpe = float(daily.mean() / daily.std() * np.sqrt(365)) if len(daily) > 1 and daily.std() > 0 else np.nan
    wins = [t for t in trades if t.net_return > 0]
    losses = [t for t in trades if t.net_return <= 0]
    total_fees = sum(t.fee_cost for t in trades)
    total_slip = sum(t.slip_cost for t in trades)
    pf = (sum(t.net_return for t in wins) / abs(sum(t.net_return for t in losses))) if losses and sum(t.net_return for t in wins) > 0 else np.nan
    return {
        'label': label, 'n_trades': len(trades), 'total_return_pct': total_return * 100,
        'max_drawdown_pct': mdd * 100, 'sharpe': sharpe,
        'win_rate_pct': (len(wins) / len(trades) * 100) if trades else np.nan,
        'profit_factor': pf,
        'avg_win_bps': (np.mean([t.net_return for t in wins]) * 1e4) if wins else np.nan,
        'avg_loss_bps': (np.mean([t.net_return for t in losses]) * 1e4) if losses else np.nan,
        'fee_cost_pct_initial': total_fees * 100,
        'slip_cost_pct_initial': total_slip * 100,
        'cost_drag_pct_initial': (total_fees + total_slip) * 100,
        'avg_hold_bars': np.mean([t.hold_bars for t in trades]) if trades else np.nan,
        'total_turnover_x': sum(2 for _ in trades),
    }


def buy_hold(df: pd.DataFrame, start: int, end: int, cost: dict) -> dict:
    fee = cost['fee_bps'] / 1e4; slip = cost['slip_bps'] / 1e4
    entry = df['open'].iloc[start] * (1 + slip)
    exitp = df['close'].iloc[end - 1] * (1 - slip)
    gross = exitp / entry - 1
    net = gross - 2 * fee
    eq = (df['close'].iloc[start:end] / df['close'].iloc[start]).to_numpy()
    eq = eq / eq[0] * (1 + net)  # scale end to net; approximate mark path
    peak = np.maximum.accumulate(eq); mdd = float(np.max(1 - eq / peak))
    s = pd.Series(eq, index=pd.to_datetime(df['ts'].iloc[start:end], utc=True))
    daily = s.resample('D').last().ffill().pct_change().dropna()
    sharpe = float(daily.mean() / daily.std() * np.sqrt(365)) if len(daily) > 1 and daily.std() > 0 else np.nan
    return {'label': 'buy_hold', 'n_trades': 1, 'gross_return_pct': gross * 100, 'total_return_pct': net * 100, 'max_drawdown_pct': mdd * 100,
            'sharpe': sharpe, 'win_rate_pct': 100.0 if net > 0 else 0.0, 'profit_factor': np.nan,
            'avg_win_bps': net * 1e4 if net > 0 else np.nan, 'avg_loss_bps': net * 1e4 if net <= 0 else np.nan,
            'fee_cost_pct_initial': fee * 2 * 100, 'slip_cost_pct_initial': slip * 2 * 100, 'cost_drag_pct_initial': (fee * 2 + slip * 2) * 100, 'total_turnover_x': 2.0}


def analyze(symbol: str) -> dict:
    df = add_forward(add_features(load(symbol)))
    n = len(df); split = int(n * .7)
    th = thresholds_from_train(df, split)
    df['split'] = np.where(df.index < split, 'train', 'test')
    buckets = state_buckets(df, split, th)
    buckets.insert(0, 'symbol', symbol)
    # correlation baseline
    valid = df['grid_fills'].notna() & df['atr_pct'].notna() & df['grid_chop_purity'].notna() & df['er'].notna()
    corr_atr = df.loc[valid, 'grid_fills'].corr(df.loc[valid, 'atr_pct'], method='spearman')
    corr_purity = (1 - df.loc[valid, 'er']).corr(df.loc[valid, 'grid_chop_purity'], method='spearman')
    long_b, short_b = signal_breakout(df, th)
    long_r, short_r = signal_range(df, th)
    res = {'symbol': symbol, 'rows': n, 'split_idx': split, 'thresholds': th,
           'corr_fills_atr': float(corr_atr), 'corr_1er_purity': float(corr_purity)}
    summaries = []
    all_trades = []
    for strategy, ls, ss in [('breakout', long_b, short_b), ('range', long_r, short_r)]:
        for cost_name, cost in COST_SCENARIOS.items():
            for period, start, end in [('train', 0, split), ('test', split, n)]:
                params = dict(hard_stop=0.02, atr_k=2.0, er_exit=0.3, max_hold=96, cooldown=12) if strategy == 'breakout' else dict(hard_stop=0.02, atr_k=1.5, er_exit=0.3, max_hold=48, cooldown=12)
                tr, eq = simulate(df, ls, ss, start, end, strategy=strategy, symbol=symbol, period=period, cost=cost, cost_name=cost_name, params=params)
                # eq is per-bar full array; slice
                eqp = eq[start:end]
                m = metrics(tr, eqp, df['ts'].iloc[start:end], f'{strategy}:{period}:{cost_name}')
                m['gross_return_pct'] = (np.prod([1 + t.gross_return for t in tr]) - 1) * 100 if tr else 0.0
                m.update({'symbol': symbol, 'strategy': strategy, 'period': period, 'cost': cost_name})
                summaries.append(m)
                all_trades += [asdict(t) for t in tr]
    bh = []
    for cost_name, cost in COST_SCENARIOS.items():
        for period, start, end in [('train', 0, split), ('test', split, n)]:
            b = buy_hold(df, start, end, cost); b.update({'symbol': symbol, 'strategy': 'buy_hold', 'period': period, 'cost': cost_name})
            bh.append(b)
    res['summaries'] = summaries; res['buy_hold'] = bh; res['buckets'] = buckets; res['trades'] = all_trades
    return res


def main() -> None:
    results = {sym: analyze(sym) for sym in SYMBOLS}
    # flat outputs
    buckets = pd.concat([r['buckets'] for r in results.values()], ignore_index=True)
    buckets.to_csv(OUT / 'grid_state_buckets.csv', index=False)
    rows = []
    for r in results.values():
        rows += r['summaries'] + r['buy_hold']
    pd.DataFrame(rows).to_csv(OUT / 'grid_backtest_summary.csv', index=False)
    trades = pd.DataFrame([t for r in results.values() for t in r['trades']])
    trades.to_csv(OUT / 'grid_backtest_trades.csv', index=False)
    clean = {}
    for sym, r in results.items():
        clean[sym] = {k: v for k, v in r.items() if k not in ('buckets', 'trades')}
        clean[sym]['buckets'] = r['buckets'].round(4).to_dict('records')
    (OUT / 'grid_regime_results.json').write_text(json.dumps(clean, ensure_ascii=False, indent=2, default=str), encoding='utf-8')
    # compact console output
    for sym, r in results.items():
        print('===', sym, 'rows', r['rows'], 'split', r['split_idx'], 'corr fills~atr', round(r['corr_fills_atr'], 3), '1-er~purity', round(r['corr_1er_purity'], 3))
        print('thresholds', {k: round(v, 3) for k, v in r['thresholds'].items()})
    sm = pd.DataFrame(rows)
    print(sm[sm.period == 'test'][['symbol', 'strategy', 'cost', 'n_trades', 'total_return_pct', 'max_drawdown_pct', 'sharpe', 'win_rate_pct', 'profit_factor']].round(2).to_string(index=False))


if __name__ == '__main__':
    main()
