# 逐笔订单流突增能否提前预示方向与破位（OKX / Hyperliquid / Binance BTC）

数据与口径：62 服务器 /root/market_data 原始 Avro 只读扫描；时钟用 receivedTimestampNs；10 秒成交桶；特征只用 t 及过去 10s/60s；未来标签只用 t 之后 5m/15m/1h。本脚本不下单、不接实盘。

## 结论

- 线性评分（只用训练段权重）测试集方向命中率：okx 5m 0.495, okx 15m 0.481, okx 1h 0.490, hyperliquid 5m 0.489, hyperliquid 15m 0.482, hyperliquid 1h 0.502, binance 5m 0.497, binance 15m 0.482, binance 1h 0.483；样本外 IC 中位 -0.006，最高 0.005。
- top 20% 评分组 vs bottom 20% 的测试集平均标准化未来收益差：okx 5m -0.066, okx 15m -0.075, okx 1h -0.232, hyperliquid 5m 0.011, hyperliquid 15m 0.034, hyperliquid 1h 0.151, binance 5m -0.141, binance 15m -0.222, binance 1h -0.315。
- 单变量信号里 |signal-other| 标准化收益差最大的 5 项：okx 1h large_vol_share10 Δ0.205 (n=583)；hyperliquid 1h sell_imbalance10 Δ-0.201 (n=1507)；okx 1h high_rate60 Δ0.147 (n=1564)；binance 1h high_rate60 Δ0.133 (n=1620)；hyperliquid 1h buy_imbalance10 Δ0.130 (n=1564)。
- 方向偏斜整体接近 0.5 附近，未见跨 venue/horizon 一致且大幅偏离的强方向预测；样本仅约 4 天单一资产，叠加 10s 重叠标签，统计显著性有限。
- 风险灯：测试集 MAE 分位按训练段 q33/q66 切分；各 horizon 红灯占比 24.0%–34.8%（见风险灯表）。
- 样本量：测试段 5m/15m/1h 每个 venue 约 8583–8269 个 10s 样本。

## 1. 数据来源与可读性

- OKX: /root/market_data/okx/swap/events/BTC-USDT-SWAP（Avro，snapshot/book/trade）。
- Hyperliquid: /root/market_data/hyperliquid/events/BTC（Avro，L2Book/Bbo/Trade）。
- Binance: /root/market_data/binance/usdm/events/BTCUSDT（Avro，schema 可解码；TradeSide 1=Buy 2=Sell；脚本同时计数 buyerIsMaker 与 side 的对应异常，见 inventory maker_mismatch）。

| venue | files | skipped_files | event_rows | snapshot/book/trade | trades | maker_mismatch | rts_order_decreases | active_10s_buckets | first_ts_utc | last_ts_utc |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| binance | 320 | 1 | 17738360 | 4785/2814401/14919174 | 14919174 | 0 | 0 | 28710 | 2026-12-19 03:15:00 | 2026-12-22 11:00:00 |
| hyperliquid | 348 | 1 | 2466864 | 15690/1210325/1240849 | 1240849 | 0 | 0 | 28687 | 2026-12-19 03:15:00 | 2026-12-22 11:00:00 |
| okx | 330 | 0 | 9276036 | 10/2860986/6415040 | 6415040 | 0 | 0 | 28764 | 2026-12-19 03:15:00 | 2026-12-22 11:08:40 |

Binance 原始事件完整可读，本轮作为第三所交叉验证纳入；三所同资产高度相关，不是独立样本。skipped_files 是扫描时尚未写完/被轮转而读取报错的 Avro 文件（已跳过，多为窗口末尾文件）。

## 2. 特征、标签与无未来函数

- 10s 桶：按 receivedTimestampNs 聚合笔数、主动买/卖量（side=1/2）、最大单笔、连续同向成交笔数、价格 OHLC；Worker 内维护过去 60 分钟滚动单笔 size 直方图（固定 log10 分箱，不依赖未来分位），标记 size >= 过去60分钟q90 为大单。
- 过去 10s/60s 特征：count10, log_rate60, burst_log=log((count10+1)/(count60/6+1)), accel_log=log(近10s速率/前50s速率), 买/卖量不平衡 imb10/imb60, 大单成交占比 large_share10/60, 大单相对历史中位数 size_ratio10=max_size10/rolling_q50, 连续同向 run10_log/run60_log, 同向占比 same_share10。
- 标签（5m/15m/1h）：fwd_log=log(close[t+H]/close[t])；sigma 用过去 60 分钟 10s 收益滚动标准差 sigma10，fwd_std=fwd_log/(sigma10*sqrt(H*6))；mfe_std/mae_std 为未来窗口最大有利/不利偏移除以同一 sigma；区间破位用过去 60 分钟滚动 high/low，未来窗口是否越界。
- 时间 70/30：每 venue 全时间轴 70% 为切分点；训练样本要求 t+H <= split（purge H 分钟），测试样本 t > split，标签窗口不重叠；信号阈值/风险灯 q33、q66/线性权重/标准化均值方差全部只在训练段估计。
- 自检 --self-check: PASS（purge/split, run merge, truncation invariance, risk buckets OK）

## 3. 样本外总体分布（测试段）

| venue | horizon | n_train | n_test | split_utc | up_share | mean_fwd_std | mean_fwd_ret_bps | mean_mfe_std | mean_mae_std | breakout_rate | risk_green/yellow/red |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| okx | 5m | 19743 | 8599 | 2026-12-21 11:10:37 | 0.513 | 0.016 | 0.4 | 0.671 | 0.658 | 0.287 | 0.33/0.32/0.34 |
| okx | 15m | 19683 | 8539 | 2026-12-21 11:10:37 | 0.517 | 0.023 | 1.0 | 0.725 | 0.707 | 0.545 | 0.37/0.29/0.34 |
| okx | 1h | 19413 | 8269 | 2026-12-21 11:10:37 | 0.500 | 0.043 | 3.8 | 0.782 | 0.749 | 0.894 | 0.31/0.45/0.24 |
| hyperliquid | 5m | 19707 | 8583 | 2026-12-21 11:04:33 | 0.507 | 0.010 | 0.4 | 0.693 | 0.683 | 0.303 | 0.33/0.32/0.35 |
| hyperliquid | 15m | 19647 | 8523 | 2026-12-21 11:04:33 | 0.516 | 0.017 | 1.1 | 0.758 | 0.743 | 0.560 | 0.37/0.30/0.33 |
| hyperliquid | 1h | 19377 | 8253 | 2026-12-21 11:04:33 | 0.490 | 0.025 | 3.4 | 0.813 | 0.802 | 0.901 | 0.31/0.44/0.25 |
| binance | 5m | 19676 | 8583 | 2026-12-21 11:04:33 | 0.512 | 0.015 | 0.4 | 0.677 | 0.659 | 0.291 | 0.33/0.32/0.34 |
| binance | 15m | 19556 | 8523 | 2026-12-21 11:04:33 | 0.521 | 0.025 | 1.1 | 0.734 | 0.708 | 0.546 | 0.37/0.30/0.33 |
| binance | 1h | 19016 | 8253 | 2026-12-21 11:04:33 | 0.493 | 0.031 | 3.4 | 0.780 | 0.760 | 0.901 | 0.31/0.45/0.24 |

## 4. 单变量：信号出现 vs 没出现

完整明细见 out/orderflow_univariate.csv（3 venue × 3 horizon × 8 信号）。下表取 5m 与 1h 的代表信号；hit 的方向由训练段信号内平均未来收益符号决定，测试段只评估。

| venue | horizon | signal | n_signal | n_other | signal_fwd_std | other_fwd_std | Δ | up_share | hit | signal_mae | breakout_rate |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| okx | 5m | burst_count10 | 1458 | 7141 | -0.038 | 0.027 | -0.064 | 0.516 | 0.484 | 0.841 | 0.481 |
| okx | 5m | buy_imbalance10 | 1611 | 6988 | 0.042 | 0.010 | 0.032 | 0.499 | 0.501 | 0.630 | 0.257 |
| okx | 5m | sell_imbalance10 | 1462 | 7137 | -0.026 | 0.024 | -0.050 | 0.505 | 0.495 | 0.672 | 0.279 |
| okx | 5m | same_side_run10 | 1190 | 7409 | -0.051 | 0.026 | -0.078 | 0.504 | 0.496 | 0.774 | 0.366 |
| okx | 5m | large_vol_share10 | 605 | 7994 | 0.050 | 0.013 | 0.037 | 0.545 | 0.455 | 0.661 | 0.309 |
| okx | 1h | burst_count10 | 1410 | 6859 | 0.111 | 0.029 | 0.082 | 0.585 | 0.415 | 0.653 | 0.852 |
| okx | 1h | buy_imbalance10 | 1560 | 6709 | 0.037 | 0.045 | -0.007 | 0.473 | 0.527 | 0.738 | 0.891 |
| okx | 1h | sell_imbalance10 | 1388 | 6881 | 0.046 | 0.043 | 0.003 | 0.508 | 0.492 | 0.801 | 0.916 |
| okx | 1h | same_side_run10 | 1144 | 7125 | 0.084 | 0.037 | 0.047 | 0.525 | 0.475 | 0.702 | 0.851 |
| okx | 1h | large_vol_share10 | 583 | 7686 | 0.234 | 0.029 | 0.205 | 0.552 | 0.448 | 0.698 | 0.943 |
| hyperliquid | 5m | burst_count10 | 1442 | 7141 | -0.046 | 0.021 | -0.067 | 0.514 | 0.486 | 0.828 | 0.451 |
| hyperliquid | 5m | buy_imbalance10 | 1628 | 6955 | 0.043 | 0.002 | 0.040 | 0.507 | 0.507 | 0.653 | 0.287 |
| hyperliquid | 5m | sell_imbalance10 | 1582 | 7001 | -0.012 | 0.015 | -0.027 | 0.511 | 0.489 | 0.680 | 0.307 |
| hyperliquid | 5m | same_side_run10 | 1326 | 7257 | -0.016 | 0.015 | -0.031 | 0.504 | 0.496 | 0.744 | 0.394 |
| hyperliquid | 5m | large_vol_share10 | 690 | 7893 | 0.037 | 0.008 | 0.030 | 0.533 | 0.467 | 0.705 | 0.330 |
| hyperliquid | 1h | burst_count10 | 1400 | 6853 | 0.034 | 0.023 | 0.011 | 0.521 | 0.479 | 0.734 | 0.863 |
| hyperliquid | 1h | buy_imbalance10 | 1564 | 6689 | 0.130 | 0.000 | 0.130 | 0.494 | 0.506 | 0.742 | 0.896 |
| hyperliquid | 1h | sell_imbalance10 | 1507 | 6746 | -0.140 | 0.062 | -0.201 | 0.469 | 0.531 | 0.950 | 0.917 |
| hyperliquid | 1h | same_side_run10 | 1283 | 6970 | 0.029 | 0.024 | 0.005 | 0.507 | 0.493 | 0.761 | 0.879 |
| hyperliquid | 1h | large_vol_share10 | 652 | 7601 | 0.030 | 0.024 | 0.006 | 0.491 | 0.509 | 0.845 | 0.913 |
| binance | 5m | burst_count10 | 1570 | 7013 | -0.025 | 0.024 | -0.049 | 0.520 | 0.480 | 0.797 | 0.473 |
| binance | 5m | buy_imbalance10 | 1444 | 7139 | 0.013 | 0.015 | -0.002 | 0.491 | 0.509 | 0.653 | 0.262 |
| binance | 5m | sell_imbalance10 | 1273 | 7310 | -0.006 | 0.018 | -0.024 | 0.518 | 0.482 | 0.664 | 0.259 |
| binance | 5m | same_side_run10 | 1152 | 7431 | -0.068 | 0.028 | -0.096 | 0.497 | 0.503 | 0.768 | 0.389 |
| binance | 5m | large_vol_share10 | 641 | 7942 | 0.048 | 0.012 | 0.036 | 0.527 | 0.473 | 0.697 | 0.349 |
| binance | 1h | burst_count10 | 1515 | 6738 | 0.083 | 0.019 | 0.064 | 0.558 | 0.442 | 0.666 | 0.857 |
| binance | 1h | buy_imbalance10 | 1407 | 6846 | -0.021 | 0.042 | -0.063 | 0.444 | 0.556 | 0.826 | 0.922 |
| binance | 1h | sell_imbalance10 | 1197 | 7056 | 0.016 | 0.034 | -0.018 | 0.495 | 0.505 | 0.825 | 0.923 |
| binance | 1h | same_side_run10 | 1108 | 7145 | -0.004 | 0.036 | -0.040 | 0.499 | 0.501 | 0.740 | 0.881 |
| binance | 1h | large_vol_share10 | 621 | 7632 | 0.084 | 0.027 | 0.058 | 0.475 | 0.525 | 0.786 | 0.923 |

## 5. 透明线性加权评分（训练段拟合，测试段样本外）

评分 = 截距 + Σ w_i × (特征_i - 训练均值)/训练标准差；目标为 fwd_std，岭回归 λ=1，权重全为训练段岭解。top/bottom 阈值用训练段评分 q80/q20。

| venue | horizon | n_top | top_fwd_std | top_up_share | top_breakout | bottom_n | bottom_fwd_std | bottom_breakout | train_hit | test_hit | train_ic | test_ic | oos_r2 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| okx | 5m | 1297 | 0.023 | 0.537 | 0.307 | 1790 | 0.089 | 0.261 | 0.513 | 0.495 | 0.038 | 0.003 | -0.004 |
| okx | 15m | 1284 | -0.066 | 0.516 | 0.522 | 2026 | 0.010 | 0.558 | 0.515 | 0.481 | 0.025 | 0.005 | -0.007 |
| okx | 1h | 867 | -0.121 | 0.367 | 0.931 | 2434 | 0.110 | 0.882 | 0.532 | 0.490 | 0.081 | -0.075 | -0.036 |
| hyperliquid | 5m | 830 | 0.024 | 0.502 | 0.253 | 2754 | 0.012 | 0.363 | 0.512 | 0.489 | 0.033 | -0.014 | -0.005 |
| hyperliquid | 15m | 1072 | 0.049 | 0.508 | 0.536 | 2567 | 0.015 | 0.600 | 0.519 | 0.482 | 0.050 | -0.006 | -0.007 |
| hyperliquid | 1h | 739 | 0.154 | 0.457 | 0.926 | 2900 | 0.003 | 0.881 | 0.543 | 0.502 | 0.108 | -0.001 | -0.025 |
| binance | 5m | 1574 | -0.044 | 0.508 | 0.266 | 1227 | 0.098 | 0.333 | 0.530 | 0.497 | 0.069 | -0.005 | -0.007 |
| binance | 15m | 1354 | -0.074 | 0.496 | 0.518 | 1238 | 0.148 | 0.564 | 0.529 | 0.482 | 0.076 | -0.024 | -0.018 |
| binance | 1h | 1041 | -0.159 | 0.405 | 0.929 | 1634 | 0.156 | 0.910 | 0.544 | 0.483 | 0.091 | -0.046 | -0.047 |

训练段权重（标准化后，输出可解释；完整见 out/orderflow_score_weights.csv）：

| venue | horizon | intercept | burst_log | accel_log | log_rate60 | imb10 | imb60 | large_share10 | large_share60 | size_ratio10 | run10_log | same_share10 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| okx | 5m | -0.032 | 0.216 | -0.209 | -0.007 | -0.007 | -0.012 | 0.008 | 0.016 | -0.002 | -0.003 | -0.005 |
| okx | 15m | -0.056 | 0.141 | -0.107 | 0.013 | -0.002 | -0.003 | 0.009 | -0.008 | -0.007 | -0.040 | 0.002 |
| okx | 1h | -0.120 | 0.191 | -0.176 | -0.056 | 0.003 | -0.004 | -0.001 | -0.038 | 0.001 | -0.014 | -0.006 |
| hyperliquid | 5m | -0.029 | 0.194 | -0.157 | -0.014 | -0.002 | 0.014 | 0.003 | 0.046 | 0.005 | -0.058 | 0.018 |
| hyperliquid | 15m | -0.049 | 0.033 | 0.023 | 0.013 | 0.003 | 0.032 | -0.013 | 0.025 | 0.010 | -0.089 | 0.032 |
| hyperliquid | 1h | -0.104 | 0.099 | -0.076 | -0.083 | 0.021 | 0.026 | -0.029 | 0.053 | 0.030 | -0.038 | 0.013 |
| binance | 5m | -0.031 | 0.211 | -0.198 | 0.019 | -0.010 | -0.025 | 0.001 | -0.046 | 0.001 | -0.013 | 0.004 |
| binance | 15m | -0.054 | 0.036 | -0.019 | 0.033 | -0.007 | -0.027 | 0.007 | -0.099 | 0.004 | -0.024 | 0.014 |
| binance | 1h | -0.126 | 0.194 | -0.175 | 0.005 | 0.000 | -0.021 | -0.002 | -0.129 | -0.002 | -0.022 | 0.024 |

## 6. 风险灯与区间破位

风险灯基于未来 mae_std（对多头不利偏移）：训练段 q33 以下 green，q33–q66 yellow，以上 red；阈值只用训练段。

| venue | horizon | risk | all_test_share | top_score_share | bottom_score_share |
| --- | --- | --- | --- | --- | --- |
| okx | 5m | green | 0.332 | 0.348 | 0.339 |
| okx | 5m | yellow | 0.325 | 0.315 | 0.326 |
| okx | 5m | red | 0.343 | 0.337 | 0.335 |
| okx | 15m | green | 0.369 | 0.365 | 0.361 |
| okx | 15m | yellow | 0.295 | 0.281 | 0.283 |
| okx | 15m | red | 0.336 | 0.354 | 0.356 |
| okx | 1h | green | 0.308 | 0.217 | 0.339 |
| okx | 1h | yellow | 0.448 | 0.446 | 0.437 |
| okx | 1h | red | 0.244 | 0.337 | 0.224 |
| hyperliquid | 5m | green | 0.333 | 0.305 | 0.345 |
| hyperliquid | 5m | yellow | 0.319 | 0.334 | 0.294 |
| hyperliquid | 5m | red | 0.348 | 0.361 | 0.361 |
| hyperliquid | 15m | green | 0.366 | 0.352 | 0.382 |
| hyperliquid | 15m | yellow | 0.304 | 0.301 | 0.289 |
| hyperliquid | 15m | red | 0.330 | 0.347 | 0.329 |
| hyperliquid | 1h | green | 0.306 | 0.300 | 0.326 |
| hyperliquid | 1h | yellow | 0.442 | 0.372 | 0.450 |
| hyperliquid | 1h | red | 0.253 | 0.327 | 0.225 |
| binance | 5m | green | 0.332 | 0.334 | 0.320 |
| binance | 5m | yellow | 0.324 | 0.335 | 0.326 |
| binance | 5m | red | 0.344 | 0.331 | 0.354 |
| binance | 15m | green | 0.367 | 0.346 | 0.351 |
| binance | 15m | yellow | 0.301 | 0.301 | 0.290 |
| binance | 15m | red | 0.333 | 0.353 | 0.359 |
| binance | 1h | green | 0.311 | 0.231 | 0.346 |
| binance | 1h | yellow | 0.449 | 0.535 | 0.359 |
| binance | 1h | red | 0.240 | 0.234 | 0.296 |

破位率定义：未来 H 窗口内价格越过过去 60 分钟滚动 high 或 low 至少一次，测试段总体见第 3 节，信号组见第 4 节 CSV。

## 7. 示例图与示例样本

![example](orderflow_example.svg)

| venue | ts_utc | score | fwd_std(5m) | mae_std | count10 | imb10 | large_share10 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| okx | 2026-12-21 11:27:00 | 0.008 | -3.700 | 3.700 | 397 | -0.792 | 0.885 |
| okx | 2026-12-21 11:27:30 | -0.004 | -3.078 | 3.078 | 766 | -0.614 | 0.887 |
| okx | 2026-12-21 11:27:40 | -0.002 | -2.320 | 2.680 | 535 | -0.085 | 0.889 |
| okx | 2026-12-21 11:27:50 | 0.001 | -1.746 | 2.511 | 525 | -0.667 | 0.860 |
| okx | 2026-12-21 11:28:00 | -0.005 | -1.957 | 2.636 | 396 | -0.411 | 0.842 |
| hyperliquid | 2026-12-21 11:27:30 | 0.021 | -3.542 | 3.542 | 82 | -0.812 | 0.305 |
| hyperliquid | 2026-12-21 19:29:40 | 0.024 | 0.725 | 0.097 | 72 | -0.966 | 0.490 |
| hyperliquid | 2026-12-22 05:22:10 | 0.024 | -5.873 | 5.893 | 72 | -0.092 | 0.554 |
| hyperliquid | 2026-12-22 06:07:10 | 0.029 | -0.287 | 0.287 | 75 | 0.987 | 0.927 |
| hyperliquid | 2026-12-22 08:00:30 | 0.069 | -1.873 | 1.944 | 78 | 0.981 | 0.962 |

示例图文件：out/orderflow_example.svg（价格曲线、红色虚线为信号 t、橙色虚线为 t+5m，底部为过去 10s 成交笔数）。

## 8. 局限

- 数据仅 2026-12-19 至 2026-12-22 约 4.5 天、单一 BTC 标的；三所价格高度同步，不是独立样本。
- 10s 采样与 5m/15m/1h 未来标签重叠（同一未来事件被多个相邻样本共享），样本数不代表独立观测数，显著性被高估。
- 单笔主动方向依赖交易所 side 字段；未重建盘口/挂单流、未考虑撤单与延迟；大单分位用滚动 60 分钟 size 直方图，固定 log 分箱是近似。
- 未计手续费、滑点、冲击成本与可成交性；结果只做研究描述，不是可交易策略，未接入实盘或生产代码。
- Binance TradeSide 与 buyerIsMaker 若存在不一致，已在 inventory 的 maker_mismatch 计数；该字段仅用于辅助校验，未参与标签。

## 9. 可复现文件

- out/orderflow_inventory.csv
- out/orderflow_bars_*.csv
- out/orderflow_baseline.csv
- out/orderflow_univariate.csv
- out/orderflow_score.csv
- out/orderflow_score_weights.csv
- out/orderflow_risk_light.csv
- out/orderflow_examples.csv
- out/orderflow_example.svg
- 重跑：.venv/bin/python research/regime_lab/tick_orderflow_break/tick_orderflow_break.py；复用已抽好的 10s 桶加 --reuse-bars；只做无未来函数自检加 --self-check。