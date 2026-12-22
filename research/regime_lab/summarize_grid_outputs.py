#!/usr/bin/env python3
"""Derive bucket stability and worst-three-trade files from grid study outputs."""
from pathlib import Path

import pandas as pd

ROOT = Path(__file__).resolve().parent
OUT = ROOT / 'out'


def main() -> None:
    b = pd.read_csv(OUT / 'grid_state_buckets.csv')
    rows = []
    for sym in b.symbol.unique():
        for h in ['15m', '1h']:
            x = b[(b.symbol == sym) & (b.horizon == h)]
            a = x[x.period == 'train'].sort_values(['freq', 'er_state', 'flow']).reset_index(drop=True)
            c = x[x.period == 'test'].sort_values(['freq', 'er_state', 'flow']).reset_index(drop=True)
            rows.append({
                'symbol': sym, 'horizon': h,
                'rank_corr_mean_ret': a.mean_ret_bps.rank().corr(c.mean_ret_bps.rank()),
                'rank_corr_range': a.range_pct.rank().corr(c.range_pct.rank()),
                'rank_corr_hit': a.hit.rank().corr(c.hit.rank()),
            })
    pd.DataFrame(rows).to_csv(OUT / 'grid_bucket_stability.csv', index=False)
    t = pd.read_csv(OUT / 'grid_backtest_trades.csv')
    x = t[(t.period == 'test') & (t.cost_name == 'taker_0.05%')].copy()
    w = x.sort_values(['symbol', 'strategy', 'net_return']).groupby(['symbol', 'strategy']).head(3)
    cols = ['symbol', 'strategy', 'cost_name', 'side', 'entry_time', 'exit_time', 'net_return',
            'reason', 'hold_bars', 'signal_er', 'signal_drift', 'signal_ofi']
    w[cols].to_csv(OUT / 'grid_worst3_trades.csv', index=False)
    print(rows)
    print(w[['symbol', 'strategy', 'side', 'entry_time', 'net_return', 'reason']].round(3).to_string(index=False))


if __name__ == '__main__':
    main()
