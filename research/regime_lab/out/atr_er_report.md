# pandas_ta ATR / ER regime test (BTCUSDT perpetual)

- data: 62 stat-notify Binance USDT-M klines (source: 1m WS, local aggregation)
- closed bars as of 2026-12-22T07:34:11.468000+00:00
- pandas_ta: 0.4.71b0

## Data

| tf | closed bars | missing bars | first open | last open |
| --- | --- | --- | --- | --- |
| 5m | 21752 | 25 | 2026-10-07 16:45:00+00:00 | 2026-12-22 07:25:00+00:00 |
| 15m | 7243 | 16 | 2026-10-07 16:45:00+00:00 | 2026-12-22 07:15:00+00:00 |

Missing bars are left untouched; no bar is forward-filled.

## 5m

Main horizon: 12 bars. Spearman rank correlations:

| pair | full | first half | second half |
| --- | --- | --- | --- |
| NATR(14) vs future realised vol | 0.778 | 0.708 | 0.663 |
| NATR(14) vs future high-low range | 0.751 |  |  |
| ER(10) vs future ER | -0.003 | 0.012 | -0.019 |
| ER(10) vs trend-continuation bps | -0.006 |  |  |

Second horizon correlations: 24 bars — ATR→future RV 0.772, ER→future ER 0.018.

### ATR(14) quintiles → future volatility

| NATR bps | future RV bps | future range bps | future ER |
| --- | --- | --- | --- |
| 7.23 | 6.12 | 33.83 | 0.284 |
| 13.32 | 9.89 | 55.19 | 0.279 |
| 18.71 | 13.32 | 73.84 | 0.264 |
| 25.67 | 16.66 | 97.70 | 0.290 |
| 48.44 | 28.52 | 163.55 | 0.282 |

### ER(10) quintiles → future trend

| ER | future ER | continuation bps | direction hit rate |
| --- | --- | --- | --- |
| 0.051 | 0.280 | 0.54 | 0.494 |
| 0.156 | 0.276 | -1.21 | 0.478 |
| 0.270 | 0.284 | -0.04 | 0.483 |
| 0.407 | 0.281 | -0.54 | 0.475 |
| 0.648 | 0.277 | 1.33 | 0.484 |

ER≥0.45 n=5352 hit=0.479 cont=0.80bps; ER≤0.15 n=6294 hit=0.486 cont=-0.17bps; all hit=0.483.

ER(10) autocorrelation lag1/3/12: 0.716/0.369/-0.002. NATR autocorrelation lag1/3/12: 0.997/0.988/0.928.

### ER × ATR quadrants (30/70 percentile thresholds)

ER low≤0.156, high≥0.404; NATR low≤13.32, high≥25.41 bps.

| group | n | future RV | future ER | continuation bps | hit |
| --- | --- | --- | --- | --- | --- |
| mid | 13826 | 14.13 | 0.278 | 0.21 | 0.484 |
| range_hi_vol | 1789 | 24.28 | 0.285 | -0.34 | 0.487 |
| range_lo_vol | 1966 | 6.86 | 0.281 | -0.89 | 0.477 |
| trend_hi_vol | 2253 | 25.64 | 0.286 | 0.39 | 0.487 |
| trend_lo_vol | 1918 | 7.33 | 0.275 | -0.58 | 0.467 |

## 15m

Main horizon: 4 bars. Spearman rank correlations:

| pair | full | first half | second half |
| --- | --- | --- | --- |
| NATR(14) vs future realised vol | 0.612 | 0.533 | 0.459 |
| NATR(14) vs future high-low range | 0.711 |  |  |
| ER(10) vs future ER | -0.019 | -0.008 | -0.032 |
| ER(10) vs trend-continuation bps | -0.008 |  |  |

Second horizon correlations: 8 bars — ATR→future RV 0.672, ER→future ER -0.012.

### ATR(14) quintiles → future volatility

| NATR bps | future RV bps | future range bps | future ER |
| --- | --- | --- | --- |
| 14.75 | 10.00 | 35.34 | 0.498 |
| 25.53 | 16.16 | 58.36 | 0.510 |
| 34.91 | 20.87 | 74.62 | 0.484 |
| 46.31 | 26.68 | 96.91 | 0.513 |
| 82.65 | 43.28 | 159.26 | 0.504 |

### ER(10) quintiles → future trend

| ER | future ER | continuation bps | direction hit rate |
| --- | --- | --- | --- |
| 0.052 | 0.512 | -1.22 | 0.492 |
| 0.159 | 0.493 | 1.28 | 0.508 |
| 0.280 | 0.510 | -1.04 | 0.471 |
| 0.425 | 0.505 | 1.24 | 0.469 |
| 0.670 | 0.489 | 3.34 | 0.496 |

ER≥0.45 n=1928 hit=0.484 cont=1.38bps; ER≤0.15 n=2074 hit=0.499 cont=-0.12bps; all hit=0.486.

ER(10) autocorrelation lag1/3/12: 0.724/0.383/-0.006. NATR autocorrelation lag1/3/12: 0.997/0.985/0.906.

### ER × ATR quadrants (30/70 percentile thresholds)

ER low≤0.157, high≥0.422; NATR low≤25.71, high≥45.98 bps.

| group | n | future RV | future ER | continuation bps | hit |
| --- | --- | --- | --- | --- | --- |
| mid | 4661 | 22.49 | 0.502 | 1.04 | 0.494 |
| range_hi_vol | 567 | 33.93 | 0.520 | 0.78 | 0.485 |
| range_lo_vol | 738 | 10.75 | 0.508 | 0.40 | 0.480 |
| trend_hi_vol | 731 | 41.89 | 0.485 | 1.26 | 0.505 |
| trend_lo_vol | 546 | 12.39 | 0.496 | -2.33 | 0.408 |

## Takeaway

- ATR(14) is a useful volatility gauge: high-NATR quintile has about 4.7× (5m) / 4.3× (15m) the future 1h realised volatility of the low quintile.
- ER(10) describes how one-way the last 10 bars were, but in this sample it has essentially no correlation with future ER and no meaningful direction-continuation edge at the 1h horizon. Do not use ER alone as a trend-switch signal.
- These are raw bps before fees/funding; no strategy conclusion beyond the indicator test.
