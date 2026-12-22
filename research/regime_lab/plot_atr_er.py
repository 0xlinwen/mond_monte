#!/usr/bin/env python3
"""Plot the last 30 days of BTCUSDT 5m price, ER(10) and NATR(14)."""
from pathlib import Path
import matplotlib
matplotlib.use('Agg')
import matplotlib.dates as mdates
import matplotlib.pyplot as plt
from analyze_atr_er import load

ROOT = Path(__file__).resolve().parent
OUT = ROOT / 'out'

def main() -> None:
    df, _ = load('5m')
    end = df['ts'].iloc[-1]
    d = df[df['ts'] >= end - __import__('pandas').Timedelta(days=30)].copy()
    fig, axes = plt.subplots(3, 1, figsize=(14, 9), sharex=True, gridspec_kw={'height_ratios': [2, 1, 1]})
    axes[0].plot(d['ts'], d['close'], color='tab:blue', lw=0.8)
    axes[0].set_ylabel('BTCUSDT close')
    axes[0].set_title('BTCUSDT 5m — last 30 days: price, ER(10), NATR(14)')
    axes[1].plot(d['ts'], d['er'], color='tab:orange', lw=0.6)
    axes[1].axhline(0.45, color='tab:red', ls='--', lw=0.8)
    axes[1].axhline(0.15, color='tab:green', ls='--', lw=0.8)
    axes[1].set_ylabel('ER(10)')
    axes[2].plot(d['ts'], d['natr_bps'], color='tab:purple', lw=0.7)
    axes[2].axhline(25.41, color='tab:red', ls='--', lw=0.8)
    axes[2].axhline(13.32, color='tab:green', ls='--', lw=0.8)
    axes[2].set_ylabel('NATR(14) bps')
    axes[2].set_xlabel('UTC')
    axes[2].xaxis.set_major_locator(mdates.WeekdayLocator(interval=1))
    axes[2].xaxis.set_major_formatter(mdates.DateFormatter('%m-%d'))
    fig.autofmt_xdate(rotation=30, ha='right')
    fig.tight_layout()
    fig.savefig(OUT / 'atr_er_5m_last30d.png', dpi=150)
    plt.close(fig)

if __name__ == '__main__':
    main()
