# 逐笔高频活动能否预警区间破位（最小切片）

脚本：`research/regime_lab/orderflow_break/orderflow_break_study.py`（可重跑；输出本报告、CSV、JSON 与 SVG 示例图）。

## 数据边界与局限（先说明）

- 输入只用现有 `research/regime_lab/out/tick_grid_minute_bars.csv` 的真实逐笔聚合 1m 桶（venue/minute/OHLC/volume/trades/buy_volume/sell_volume/up/down 穿格计数）。
- **盘口快照与盘口不平衡尚未接入，留待后续**；本轮所谓“不平衡”只是逐笔主动买/卖成交量差（`buy_volume - sell_volume`），不是订单簿挂单不平衡。
- 不重写 Avro 解码、不重新扫描原始逐笔；数据覆盖约 3 天的 BTC 行情，结论是描述性样本外统计，不构成可直接上线的参数。

| venue | 1m 行数 | 起（UTC） | 止（UTC） | 完整分钟轴 | 缺失分钟 | 70/30 切分点（UTC） |
| --- | ---: | --- | --- | ---: | ---: | --- |
| okx | 4647 | 2026-12-19 03:15 | 2026-12-22 08:41 | 4647 | 0 | 2026-12-21 09:27 |
| hyperliquid | 4644 | 2026-12-19 03:15 | 2026-12-22 08:40 | 4646 | 2 | 2026-12-21 09:27 |

## 定义（无未来函数）

- 区间：对窗口 `W=30/60m`，`range_upper = max(high[t-W+1..t])`、`range_lower = min(low[t-W+1..t])`；只用 t 及之前的分钟桶，缺失分钟不填充。
- 未来标签：只用 `t+1..t+H`（`H=15/60m`），要求窗口内分钟完整。`brk` = 任一未来分钟 `close > range_upper` 或 `close < range_lower`（收盘破位）；`contain` = 未来 H 分钟收盘全部落在 `[range_lower, range_upper]` 内。`touch`（影线触及）另存于 CSV。
- 切分：每个 venue 按完整分钟轴 70/30；训练样本要求 `t + H < split_idx`，测试样本 `t >= split_idx`，跨切分点的标签窗口剔除（purged）。
- 阈值：所有三分位阈值只在对应 `venue×W×H` 的训练段拟合，再应用到测试段；特征差异表分别给出训练/测试（报告正文展示测试段，完整训练+测试见 CSV）。

### 特征

| 特征 | 定义 |
| --- | --- |
| `range_width_pct` | past-W high/low range width / close * 100 |
| `range_position` | (close - range_lower) / (range_upper - range_lower) |
| `dist_upper_bps` | (range_upper / close - 1) * 1e4 |
| `dist_lower_bps` | (1 - range_lower / close) * 1e4 |
| `trades_per_min` | mean trades per minute over past W |
| `volume_per_min` | mean volume per minute over past W |
| `imbalance_w` | (buy_volume - sell_volume) / volume over past W |
| `trades_5_ratio` | mean trades/min in last 5m / mean trades/min over past W |
| `volume_5_ratio` | mean volume/min in last 5m / mean volume/min over past W |
| `imbalance_5` | (buy_volume - sell_volume) / volume over last 5m |
| `grid_fills` | sum(up_015 + down_015) over past W |
| `grid_purity` | 1 - |up_015 - down_015| / (up_015 + down_015) over past W |
| `grid_fills_per_1k_trades` | grid_fills / sum(trades) * 1000 over past W |

## 破位 vs 未破位：样本与基线比例

| venue | W | H | 段 | n | 破位 n | 破位率 | 上破率 | 下破率 | 影线触及率 |
| --- | ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| okx | 30 | 15m | train | 3107 | 1399 | 45.0% | 21.8% | 23.7% | 59.8% |
| okx | 30 | 15m | test | 1380 | 671 | 48.6% | 22.5% | 27.3% | 63.0% |
| okx | 30 | 60m | train | 3062 | 2569 | 83.9% | 47.1% | 47.3% | 90.4% |
| okx | 30 | 60m | test | 1335 | 1163 | 87.1% | 48.8% | 53.8% | 94.9% |
| okx | 60 | 15m | train | 3177 | 975 | 30.7% | 14.6% | 16.1% | 41.7% |
| okx | 60 | 15m | test | 1380 | 460 | 33.3% | 14.9% | 18.8% | 51.2% |
| okx | 60 | 60m | train | 3132 | 2188 | 69.9% | 39.8% | 38.3% | 75.4% |
| okx | 60 | 60m | test | 1335 | 1006 | 75.4% | 38.4% | 45.1% | 87.9% |
| hyperliquid | 30 | 15m | train | 3012 | 1494 | 49.6% | 24.2% | 26.1% | 61.3% |
| hyperliquid | 30 | 15m | test | 1371 | 743 | 54.2% | 24.1% | 31.9% | 63.8% |
| hyperliquid | 30 | 60m | train | 2922 | 2494 | 85.4% | 49.5% | 47.2% | 92.0% |
| hyperliquid | 30 | 60m | test | 1331 | 1195 | 89.8% | 50.8% | 60.0% | 92.3% |
| hyperliquid | 60 | 15m | train | 3097 | 1050 | 33.9% | 16.5% | 17.4% | 44.3% |
| hyperliquid | 60 | 15m | test | 1379 | 560 | 40.6% | 16.9% | 24.7% | 51.3% |
| hyperliquid | 60 | 60m | train | 3007 | 2173 | 72.3% | 41.0% | 38.7% | 79.7% |
| hyperliquid | 60 | 60m | test | 1334 | 1096 | 82.2% | 40.0% | 53.4% | 85.8% |

## 特征差异（测试段，均值与 AUC）

`auc` 为 Mann-Whitney：`P(破位样本特征 > 未破位样本特征)`；0.5 表示无区分度，越偏离 0.5 区分越强。完整训练+测试明细见 `out/orderflow_break_summary.csv`。

### okx · W=30m · H=15m（测试 n_break=671 / n_contain=709，破位率 48.6%）

| 特征 | 破位均值 | 未破位均值 | 均值差 | AUC |
| --- | ---: | ---: | ---: | ---: |
| `range_width_pct` | 0.572 | 0.683 | -0.111 | 0.331 |
| `range_position` | 0.485 | 0.519 | -0.034 | 0.461 |
| `dist_upper_bps` | 29.913 | 33.058 | -3.144 | 0.419 |
| `dist_lower_bps` | 27.282 | 35.195 | -7.913 | 0.366 |
| `trades_per_min` | 1524.426 | 1583.552 | -59.125 | 0.426 |
| `volume_per_min` | 9441.725 | 10438.255 | -996.530 | 0.389 |
| `imbalance_w` | -0.006 | 0.003 | -0.009 | 0.489 |
| `trades_5_ratio` | 1.007 | 1.019 | -0.013 | 0.494 |
| `volume_5_ratio` | 1.033 | 1.007 | 0.026 | 0.513 |
| `imbalance_5` | 0.006 | 0.010 | -0.004 | 0.502 |
| `grid_fills` | 7.124 | 8.398 | -1.274 | 0.376 |
| `grid_purity` | 0.666 | 0.678 | -0.013 | 0.509 |
| `grid_fills_per_1k_trades` | 0.140 | 0.170 | -0.030 | 0.349 |

### okx · W=30m · H=60m（测试 n_break=1163 / n_contain=172，破位率 87.1%）

| 特征 | 破位均值 | 未破位均值 | 均值差 | AUC |
| --- | ---: | ---: | ---: | ---: |
| `range_width_pct` | 0.625 | 0.716 | -0.091 | 0.319 |
| `range_position` | 0.497 | 0.525 | -0.028 | 0.469 |
| `dist_upper_bps` | 31.832 | 33.667 | -1.836 | 0.420 |
| `dist_lower_bps` | 30.647 | 37.922 | -7.275 | 0.384 |
| `trades_per_min` | 1544.378 | 1787.934 | -243.555 | 0.339 |
| `volume_per_min` | 9807.459 | 12034.296 | -2226.837 | 0.294 |
| `imbalance_w` | 0.002 | -0.016 | 0.018 | 0.535 |
| `trades_5_ratio` | 1.020 | 0.936 | 0.085 | 0.550 |
| `volume_5_ratio` | 1.030 | 0.939 | 0.091 | 0.526 |
| `imbalance_5` | 0.012 | -0.009 | 0.021 | 0.532 |
| `grid_fills` | 7.577 | 10.419 | -2.842 | 0.277 |
| `grid_purity` | 0.657 | 0.814 | -0.157 | 0.362 |
| `grid_fills_per_1k_trades` | 0.152 | 0.195 | -0.043 | 0.264 |

### okx · W=60m · H=15m（测试 n_break=460 / n_contain=920，破位率 33.3%）

| 特征 | 破位均值 | 未破位均值 | 均值差 | AUC |
| --- | ---: | ---: | ---: | ---: |
| `range_width_pct` | 0.869 | 0.898 | -0.029 | 0.446 |
| `range_position` | 0.472 | 0.517 | -0.046 | 0.454 |
| `dist_upper_bps` | 48.055 | 43.962 | 4.093 | 0.486 |
| `dist_lower_bps` | 38.849 | 45.871 | -7.023 | 0.400 |
| `trades_per_min` | 1486.699 | 1608.746 | -122.048 | 0.451 |
| `volume_per_min` | 9405.692 | 10409.047 | -1003.355 | 0.431 |
| `imbalance_w` | -0.004 | -0.010 | 0.006 | 0.530 |
| `trades_5_ratio` | 1.062 | 0.996 | 0.065 | 0.545 |
| `volume_5_ratio` | 1.049 | 0.998 | 0.052 | 0.517 |
| `imbalance_5` | 0.001 | 0.011 | -0.010 | 0.491 |
| `grid_fills` | 14.204 | 16.641 | -2.437 | 0.415 |
| `grid_purity` | 0.756 | 0.832 | -0.076 | 0.385 |
| `grid_fills_per_1k_trades` | 0.151 | 0.167 | -0.015 | 0.370 |

### okx · W=60m · H=60m（测试 n_break=1006 / n_contain=329，破位率 75.4%）

| 特征 | 破位均值 | 未破位均值 | 均值差 | AUC |
| --- | ---: | ---: | ---: | ---: |
| `range_width_pct` | 0.878 | 0.962 | -0.084 | 0.435 |
| `range_position` | 0.494 | 0.499 | -0.004 | 0.499 |
| `dist_upper_bps` | 44.843 | 50.746 | -5.903 | 0.445 |
| `dist_lower_bps` | 42.963 | 45.475 | -2.512 | 0.436 |
| `trades_per_min` | 1470.904 | 1949.397 | -478.493 | 0.402 |
| `volume_per_min` | 9373.868 | 12824.289 | -3450.421 | 0.371 |
| `imbalance_w` | -0.010 | -0.004 | -0.006 | 0.488 |
| `trades_5_ratio` | 1.043 | 0.925 | 0.119 | 0.550 |
| `volume_5_ratio` | 1.034 | 0.945 | 0.089 | 0.518 |
| `imbalance_5` | 0.000 | 0.037 | -0.037 | 0.461 |
| `grid_fills` | 14.717 | 20.495 | -5.779 | 0.378 |
| `grid_purity` | 0.795 | 0.861 | -0.066 | 0.367 |
| `grid_fills_per_1k_trades` | 0.160 | 0.171 | -0.011 | 0.405 |

### hyperliquid · W=30m · H=15m（测试 n_break=743 / n_contain=628，破位率 54.2%）

| 特征 | 破位均值 | 未破位均值 | 均值差 | AUC |
| --- | ---: | ---: | ---: | ---: |
| `range_width_pct` | 0.572 | 0.654 | -0.082 | 0.334 |
| `range_position` | 0.491 | 0.521 | -0.030 | 0.468 |
| `dist_upper_bps` | 30.157 | 31.024 | -0.867 | 0.414 |
| `dist_lower_bps` | 27.076 | 34.377 | -7.301 | 0.372 |
| `trades_per_min` | 293.693 | 319.407 | -25.715 | 0.371 |
| `volume_per_min` | 44.566 | 49.327 | -4.761 | 0.365 |
| `imbalance_w` | -0.034 | -0.011 | -0.024 | 0.473 |
| `trades_5_ratio` | 1.007 | 1.015 | -0.008 | 0.505 |
| `volume_5_ratio` | 1.004 | 1.037 | -0.033 | 0.494 |
| `imbalance_5` | 0.013 | -0.022 | 0.035 | 0.519 |
| `grid_fills` | 6.039 | 7.080 | -1.041 | 0.380 |
| `grid_purity` | 0.568 | 0.626 | -0.058 | 0.478 |
| `grid_fills_per_1k_trades` | 0.588 | 0.692 | -0.104 | 0.399 |

### hyperliquid · W=30m · H=60m（测试 n_break=1195 / n_contain=136，破位率 89.8%）

| 特征 | 破位均值 | 未破位均值 | 均值差 | AUC |
| --- | ---: | ---: | ---: | ---: |
| `range_width_pct` | 0.604 | 0.727 | -0.124 | 0.269 |
| `range_position` | 0.502 | 0.505 | -0.002 | 0.498 |
| `dist_upper_bps` | 30.538 | 35.607 | -5.070 | 0.368 |
| `dist_lower_bps` | 29.839 | 37.140 | -7.301 | 0.374 |
| `trades_per_min` | 301.533 | 375.068 | -73.535 | 0.253 |
| `volume_per_min` | 45.632 | 63.652 | -18.020 | 0.235 |
| `imbalance_w` | -0.018 | -0.094 | 0.076 | 0.544 |
| `trades_5_ratio` | 1.015 | 0.946 | 0.068 | 0.547 |
| `volume_5_ratio` | 1.015 | 0.993 | 0.022 | 0.512 |
| `imbalance_5` | -0.005 | 0.007 | -0.012 | 0.489 |
| `grid_fills` | 6.382 | 8.949 | -2.566 | 0.247 |
| `grid_purity` | 0.587 | 0.779 | -0.193 | 0.358 |
| `grid_fills_per_1k_trades` | 0.625 | 0.805 | -0.180 | 0.297 |

### hyperliquid · W=60m · H=15m（测试 n_break=560 / n_contain=819，破位率 40.6%）

| 特征 | 破位均值 | 未破位均值 | 均值差 | AUC |
| --- | ---: | ---: | ---: | ---: |
| `range_width_pct` | 0.856 | 0.878 | -0.023 | 0.442 |
| `range_position` | 0.478 | 0.516 | -0.038 | 0.464 |
| `dist_upper_bps` | 47.026 | 42.602 | 4.424 | 0.473 |
| `dist_lower_bps` | 38.540 | 45.219 | -6.680 | 0.404 |
| `trades_per_min` | 287.853 | 319.103 | -31.250 | 0.416 |
| `volume_per_min` | 42.231 | 50.069 | -7.838 | 0.404 |
| `imbalance_w` | -0.031 | -0.037 | 0.006 | 0.507 |
| `trades_5_ratio` | 1.073 | 0.965 | 0.108 | 0.552 |
| `volume_5_ratio` | 1.132 | 0.936 | 0.195 | 0.550 |
| `imbalance_5` | 0.006 | -0.010 | 0.016 | 0.508 |
| `grid_fills` | 11.809 | 14.081 | -2.272 | 0.419 |
| `grid_purity` | 0.700 | 0.792 | -0.092 | 0.396 |
| `grid_fills_per_1k_trades` | 0.628 | 0.685 | -0.057 | 0.424 |

### hyperliquid · W=60m · H=60m（测试 n_break=1096 / n_contain=238，破位率 82.2%）

| 特征 | 破位均值 | 未破位均值 | 均值差 | AUC |
| --- | ---: | ---: | ---: | ---: |
| `range_width_pct` | 0.839 | 1.063 | -0.224 | 0.329 |
| `range_position` | 0.499 | 0.463 | 0.036 | 0.539 |
| `dist_upper_bps` | 42.445 | 59.013 | -16.569 | 0.357 |
| `dist_lower_bps` | 41.491 | 47.334 | -5.843 | 0.421 |
| `trades_per_min` | 289.452 | 407.552 | -118.100 | 0.265 |
| `volume_per_min` | 41.992 | 74.597 | -32.605 | 0.260 |
| `imbalance_w` | -0.029 | -0.092 | 0.063 | 0.547 |
| `trades_5_ratio` | 1.025 | 0.918 | 0.107 | 0.567 |
| `volume_5_ratio` | 1.013 | 0.954 | 0.059 | 0.526 |
| `imbalance_5` | -0.013 | 0.035 | -0.048 | 0.467 |
| `grid_fills` | 11.930 | 20.387 | -8.457 | 0.273 |
| `grid_purity` | 0.747 | 0.830 | -0.082 | 0.372 |
| `grid_fills_per_1k_trades` | 0.645 | 0.784 | -0.139 | 0.314 |

## 训练阈值分桶 → 测试破位率（阈值只用训练段）

下表列出每个 `venue×W×H` 在测试段按训练段 Q33/Q67 分组的破位率，只保留区分度较高（`|AUC-0.5|>=0.05`）的测试特征；完整表见 `out/orderflow_break_thresholds.csv`。

| venue | W | H | 特征 | 训练Q33 | 训练Q67 | 测试低桶n | 测试低桶破位率 | 测试高桶n | 测试高桶破位率 | 高-低 |
| --- | ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| okx | 30 | 15m | `range_width_pct` | 0.398 | 0.590 | 315 | 76.2% | 625 | 36.5% | -39.7% |
| okx | 30 | 15m | `dist_upper_bps` | 15.167 | 30.138 | 348 | 58.6% | 545 | 39.6% | -19.0% |
| okx | 30 | 15m | `dist_lower_bps` | 16.222 | 31.616 | 387 | 65.9% | 548 | 37.2% | -28.7% |
| okx | 30 | 15m | `trades_per_min` | 790.856 | 1210.356 | 214 | 61.2% | 748 | 43.3% | -17.9% |
| okx | 30 | 15m | `volume_per_min` | 4436.335 | 7397.237 | 135 | 72.6% | 725 | 39.2% | -33.4% |
| okx | 30 | 15m | `grid_fills` | 3.000 | 6.000 | 324 | 66.4% | 752 | 38.6% | -27.8% |
| okx | 30 | 15m | `grid_fills_per_1k_trades` | 0.119 | 0.166 | 374 | 67.6% | 580 | 36.2% | -31.4% |
| okx | 30 | 60m | `range_width_pct` | 0.394 | 0.579 | 262 | 99.6% | 649 | 82.4% | -17.2% |
| okx | 30 | 60m | `dist_upper_bps` | 15.090 | 29.623 | 325 | 90.8% | 559 | 83.0% | -7.8% |
| okx | 30 | 60m | `dist_lower_bps` | 16.135 | 31.357 | 370 | 93.5% | 543 | 83.8% | -9.7% |
| okx | 30 | 60m | `trades_per_min` | 788.211 | 1197.911 | 207 | 100.0% | 755 | 84.5% | -15.5% |
| okx | 30 | 60m | `volume_per_min` | 4419.908 | 7267.794 | 128 | 100.0% | 736 | 80.3% | -19.7% |
| okx | 30 | 60m | `grid_fills` | 3.000 | 6.000 | 297 | 99.3% | 752 | 80.2% | -19.1% |
| okx | 30 | 60m | `grid_purity` | 0.571 | 0.800 | 369 | 97.0% | 611 | 81.0% | -16.0% |
| okx | 30 | 60m | `grid_fills_per_1k_trades` | 0.117 | 0.166 | 345 | 98.8% | 587 | 76.3% | -22.5% |
| okx | 60 | 15m | `range_width_pct` | 0.587 | 0.820 | 278 | 39.9% | 652 | 28.2% | -11.7% |
| okx | 60 | 15m | `dist_lower_bps` | 24.595 | 44.519 | 422 | 47.9% | 564 | 28.9% | -19.0% |
| okx | 60 | 15m | `volume_per_min` | 4608.065 | 7334.127 | 78 | 75.6% | 833 | 31.6% | -44.1% |
| okx | 60 | 15m | `grid_fills` | 6.000 | 11.000 | 181 | 42.0% | 908 | 27.8% | -14.2% |
| okx | 60 | 15m | `grid_purity` | 0.667 | 0.857 | 305 | 51.5% | 674 | 27.4% | -24.0% |
| okx | 60 | 15m | `grid_fills_per_1k_trades` | 0.125 | 0.161 | 253 | 43.9% | 736 | 25.1% | -18.7% |
| okx | 60 | 60m | `range_width_pct` | 0.584 | 0.818 | 256 | 76.6% | 652 | 69.9% | -6.6% |
| okx | 60 | 60m | `dist_upper_bps` | 20.525 | 42.044 | 293 | 86.0% | 571 | 74.1% | -11.9% |
| okx | 60 | 60m | `dist_lower_bps` | 24.471 | 44.660 | 415 | 85.8% | 536 | 74.8% | -11.0% |
| okx | 60 | 60m | `trades_per_min` | 802.078 | 1217.828 | 172 | 89.0% | 781 | 74.0% | -14.9% |
| okx | 60 | 60m | `volume_per_min` | 4573.735 | 7247.330 | 75 | 100.0% | 849 | 73.1% | -26.9% |
| okx | 60 | 60m | `grid_fills` | 6.000 | 11.000 | 161 | 85.1% | 906 | 72.0% | -13.1% |
| okx | 60 | 60m | `grid_purity` | 0.688 | 0.857 | 287 | 86.8% | 674 | 68.7% | -18.1% |
| okx | 60 | 60m | `grid_fills_per_1k_trades` | 0.124 | 0.161 | 213 | 87.3% | 736 | 67.4% | -19.9% |
| hyperliquid | 30 | 15m | `range_width_pct` | 0.382 | 0.556 | 330 | 83.9% | 607 | 44.0% | -40.0% |
| hyperliquid | 30 | 15m | `dist_upper_bps` | 14.393 | 29.411 | 373 | 66.5% | 530 | 44.7% | -21.8% |
| hyperliquid | 30 | 15m | `dist_lower_bps` | 15.618 | 30.842 | 396 | 71.5% | 550 | 42.4% | -29.1% |
| hyperliquid | 30 | 15m | `trades_per_min` | 175.333 | 241.756 | 134 | 82.1% | 773 | 44.1% | -38.0% |
| hyperliquid | 30 | 15m | `volume_per_min` | 16.830 | 31.290 | 160 | 72.5% | 735 | 42.0% | -30.5% |
| hyperliquid | 30 | 15m | `grid_fills` | 3.000 | 5.000 | 448 | 70.5% | 726 | 48.1% | -22.5% |
| hyperliquid | 30 | 15m | `grid_fills_per_1k_trades` | 0.508 | 0.746 | 494 | 66.2% | 432 | 49.3% | -16.9% |
| hyperliquid | 30 | 60m | `range_width_pct` | 0.380 | 0.543 | 307 | 100.0% | 659 | 81.8% | -18.2% |
| hyperliquid | 30 | 60m | `dist_upper_bps` | 13.939 | 28.258 | 339 | 95.3% | 557 | 84.7% | -10.5% |
| hyperliquid | 30 | 60m | `dist_lower_bps` | 15.501 | 30.525 | 381 | 94.8% | 543 | 85.1% | -9.7% |
| hyperliquid | 30 | 60m | `trades_per_min` | 173.800 | 238.000 | 107 | 100.0% | 786 | 84.0% | -16.0% |
| hyperliquid | 30 | 60m | `volume_per_min` | 16.531 | 30.655 | 134 | 100.0% | 747 | 83.5% | -16.5% |
| hyperliquid | 30 | 60m | `grid_fills` | 3.000 | 5.000 | 418 | 100.0% | 720 | 82.9% | -17.1% |
| hyperliquid | 30 | 60m | `grid_purity` | 0.500 | 0.667 | 475 | 97.1% | 810 | 85.7% | -11.4% |
| hyperliquid | 30 | 60m | `grid_fills_per_1k_trades` | 0.500 | 0.729 | 445 | 99.6% | 460 | 82.6% | -16.9% |
| hyperliquid | 60 | 15m | `range_width_pct` | 0.572 | 0.784 | 321 | 48.3% | 661 | 32.5% | -15.8% |
| hyperliquid | 60 | 15m | `dist_lower_bps` | 23.311 | 43.223 | 431 | 56.1% | 554 | 35.2% | -20.9% |
| hyperliquid | 60 | 15m | `trades_per_min` | 178.133 | 238.550 | 25 | 80.0% | 858 | 35.7% | -44.3% |
| hyperliquid | 60 | 15m | `volume_per_min` | 17.624 | 35.462 | 54 | 61.1% | 695 | 32.4% | -28.7% |
| hyperliquid | 60 | 15m | `trades_5_ratio` | 0.744 | 1.029 | 529 | 36.7% | 420 | 46.7% | 10.0% |
| hyperliquid | 60 | 15m | `grid_fills` | 6.000 | 9.000 | 325 | 45.8% | 824 | 35.7% | -10.2% |
| hyperliquid | 60 | 15m | `grid_purity` | 0.667 | 0.824 | 467 | 49.5% | 648 | 33.3% | -16.1% |
| hyperliquid | 60 | 15m | `grid_fills_per_1k_trades` | 0.525 | 0.711 | 438 | 48.2% | 552 | 33.9% | -14.3% |
| hyperliquid | 60 | 60m | `range_width_pct` | 0.564 | 0.768 | 284 | 91.2% | 712 | 72.6% | -18.6% |
| hyperliquid | 60 | 60m | `dist_upper_bps` | 19.169 | 41.324 | 302 | 96.7% | 561 | 75.9% | -20.8% |
| hyperliquid | 60 | 60m | `dist_lower_bps` | 23.285 | 44.231 | 426 | 89.2% | 512 | 80.1% | -9.1% |
| hyperliquid | 60 | 60m | `trades_per_min` | 177.250 | 232.267 | 5 | 100.0% | 933 | 76.1% | -23.9% |
| hyperliquid | 60 | 60m | `volume_per_min` | 17.360 | 34.855 | 26 | 100.0% | 720 | 73.8% | -26.2% |
| hyperliquid | 60 | 60m | `trades_5_ratio` | 0.746 | 1.031 | 524 | 78.1% | 403 | 84.6% | 6.6% |
| hyperliquid | 60 | 60m | `grid_fills` | 6.000 | 9.000 | 289 | 93.4% | 821 | 73.9% | -19.5% |
| hyperliquid | 60 | 60m | `grid_purity` | 0.667 | 0.833 | 424 | 88.7% | 630 | 75.1% | -13.6% |
| hyperliquid | 60 | 60m | `grid_fills_per_1k_trades` | 0.522 | 0.702 | 402 | 94.3% | 576 | 73.3% | -21.0% |

## 结论摘要（按实测表生成）

### okx

- W=30m / H=15m（测试破位率 48.6%）：区分最强 range_width_pct AUC=0.331（均值差 -0.111）；grid_fills_per_1k_trades AUC=0.349（均值差 -0.0299）；dist_lower_bps AUC=0.366（均值差 -7.91）。活动/不平衡类最强 grid_fills_per_1k_trades AUC=0.349（均值差 -0.0299）；grid_fills AUC=0.376（均值差 -1.27）。
- W=30m / H=60m（测试破位率 87.1%）：区分最强 grid_fills_per_1k_trades AUC=0.264（均值差 -0.0433）；grid_fills AUC=0.277（均值差 -2.84）；volume_per_min AUC=0.294（均值差 -2.23e+03）。活动/不平衡类最强 grid_fills_per_1k_trades AUC=0.264（均值差 -0.0433）；grid_fills AUC=0.277（均值差 -2.84）。
- W=60m / H=15m（测试破位率 33.3%）：区分最强 grid_fills_per_1k_trades AUC=0.370（均值差 -0.0155）；grid_purity AUC=0.385（均值差 -0.0762）；dist_lower_bps AUC=0.400（均值差 -7.02）。活动/不平衡类最强 grid_fills_per_1k_trades AUC=0.370（均值差 -0.0155）；grid_purity AUC=0.385（均值差 -0.0762）。
- W=60m / H=60m（测试破位率 75.4%）：区分最强 grid_purity AUC=0.367（均值差 -0.0658）；volume_per_min AUC=0.371（均值差 -3.45e+03）；grid_fills AUC=0.378（均值差 -5.78）。活动/不平衡类最强 grid_purity AUC=0.367（均值差 -0.0658）；volume_per_min AUC=0.371（均值差 -3.45e+03）。

### hyperliquid

- W=30m / H=15m（测试破位率 54.2%）：区分最强 range_width_pct AUC=0.334（均值差 -0.0817）；volume_per_min AUC=0.365（均值差 -4.76）；trades_per_min AUC=0.371（均值差 -25.7）。活动/不平衡类最强 volume_per_min AUC=0.365（均值差 -4.76）；trades_per_min AUC=0.371（均值差 -25.7）。
- W=30m / H=60m（测试破位率 89.8%）：区分最强 volume_per_min AUC=0.235（均值差 -18）；grid_fills AUC=0.247（均值差 -2.57）；trades_per_min AUC=0.253（均值差 -73.5）。活动/不平衡类最强 volume_per_min AUC=0.235（均值差 -18）；grid_fills AUC=0.247（均值差 -2.57）。
- W=60m / H=15m（测试破位率 40.6%）：区分最强 grid_purity AUC=0.396（均值差 -0.0918）；dist_lower_bps AUC=0.404（均值差 -6.68）；volume_per_min AUC=0.404（均值差 -7.84）。活动/不平衡类最强 grid_purity AUC=0.396（均值差 -0.0918）；volume_per_min AUC=0.404（均值差 -7.84）。
- W=60m / H=60m（测试破位率 82.2%）：区分最强 volume_per_min AUC=0.260（均值差 -32.6）；trades_per_min AUC=0.265（均值差 -118）；grid_fills AUC=0.273（均值差 -8.46）。活动/不平衡类最强 volume_per_min AUC=0.260（均值差 -32.6）；trades_per_min AUC=0.265（均值差 -118）。

- 注意：区间宽度、距离边界与区间位置是破位的机械决定因素；逐笔活动/不平衡特征即使有差异，也需要与这些区间几何特征对照后才有增量意义，本轮只做单变量差异与分桶，未做多变量增量回归。

## 示例图

- `out/orderflow_break_example_okx.svg`：okx 测试段前 360 分钟，W=30m 区间上下界、收盘价，红点=未来 60m 收盘破位样本，灰点=未破位样本。
- `out/orderflow_break_auc_okx.svg`：okx 测试段 W=30m / H=60m 各特征 AUC 条形图。
- `out/orderflow_break_example_hyperliquid.svg`：hyperliquid 测试段前 360 分钟，W=30m 区间上下界、收盘价，红点=未来 60m 收盘破位样本，灰点=未破位样本。
- `out/orderflow_break_auc_hyperliquid.svg`：hyperliquid 测试段 W=30m / H=60m 各特征 AUC 条形图。

## 产物

- `out/orderflow_break_features.csv` — 每个 venue×minute×W 的因果特征、未来 15m/60m 标签与 train/test/excluded 分段
- `out/orderflow_break_summary.csv` — 各 venue×W×H×split 下破位 vs 未破位的样本数、均值/中位数、均值差、AUC
- `out/orderflow_break_thresholds.csv` — 训练段 Q33/Q67 阈值及测试段高低桶破位率
- `out/orderflow_break_meta.json` — 数据范围、切分点、特征说明与自检状态
- `out/orderflow_break_report.md` — 本报告

## 运行与自检

```bash
cd research/regime_lab
../../.venv/bin/python orderflow_break/orderflow_break_study.py
../../.venv/bin/python orderflow_break/orderflow_break_study.py --self-check
```

- `--self-check` 用截断历史重算特征/标签并与全量结果逐值比对，验证特征与标签只用 t 及之前数据、未来标签不泄漏，且切分/purge 边界无重叠。

## 后续

- 接入盘口快照/订单簿不平衡（挂单与撤单、买卖盘深度、主动成交方向）后再评估增量预警能力；本轮结论只覆盖逐笔成交聚合活动。
