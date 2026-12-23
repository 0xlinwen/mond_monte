# WS 实时前瞻报告（TSK-0016）

## 结论

- 已在 `research/regime_lab/ws_live/ws_forward.py` 实现 WS 实时预测与到期评分；短期在线冒烟落盘 **2 条预测**、**0 条到期评分**、**83 个 snapshot**，当前 **2 条 pending 预测 / 6 个 pending 到期项**（5m/15m/1h 均未到期）。
- 预测只使用当前 snapshot 的 `t` 及之前已收 snapshot 的滚动统计；`--self-check` 与单测用合成/截断/未来扰动验证了截断不变、无未来、重启恢复 pending 与到期评分。
- token 只从 `REGIME_WS_TOKEN` 或 `ssh asia-server` 读入内存，走 `Authorization` 头，不写入 URL、数据文件或日志。

## 运行方式

```bash
python3 research/regime_lab/ws_live/ws_forward.py --self-check
python3 research/regime_lab/ws_live/ws_forward.py --out-dir research/regime_lab/ws_live/data/smoke --duration 140 --max-predictions 2 --horizons 5m,15m,1h
# --duration 0 表示持续运行；重启会读取 out-dir 下的 gzip/jsonl 恢复 pending 并继续到期评分
```

## 实际数据与字段

- 冒烟数据目录：`research/regime_lab/ws_live/data/smoke/`（被 `.gitignore` 的 `data/*` 忽略）。
- 文件：snapshots.jsonl.gz（21413 B）、predictions.jsonl.gz（4427 B）、evaluations.jsonl.gz 未生成（无到期项）。
- snapshot 时间跨度 46692 ms；每条 snapshot 记录 `{t_ms, symbol, mid, microprice, features[37]}`。
- 预测记录保存：`prediction_id`、`anchor_ms`（60s 固定桶）、`t_ms`（同一 snapshot 的 server_ms）、`mid`、`microprice`、37 维 raw feature vector（含名字映射 `features`）、滚动统计（median/dispersion/q10/q25/q75/q90）、z 分数、各候选连续分数、综合方向偏斜、风险分数/分位、区间灯与避灾灯、horizons。
- 实际 WS snapshot 字段：top = `server_ms, server_utc, symbol, tick_age_ms, last_trade, book, windows, grid, alerts`；`book` 含 `mid/microprice/microprice_bias_bps/spread_bps/imbalance_5/10/20/bid_usd_5/10/20/ask_usd_5/10/20`；`windows` 含 `1s/5s/15s/60s`，每档含 `ret_bps, mid_ret_bps, range_bps, path_bps, er, ofi, large_imbalance, grid_fills, grid_net_drift, grid_purity, trades, trades_per_sec, volume_usd`；`alerts` 实际为列表（空列表时为 `[]`，本脚本统一转为计数字典）。

## 特征与分数定义（v1，透明固定）

37 个 raw feature：`mid`、`microprice`、`spread_bps`、`microprice_bias_bps`、`imbalance_5`、`imbalance_10`、`imbalance_20`、`depth_usd_5`、`depth_usd_10`、`depth_usd_20`、`ret_1s`、`ret_5s`、`ret_15s`、`ret_60s`、`ofi_1s`、`ofi_5s`、`ofi_15s`、`ofi_60s`、`large_imb_5s`、`large_imb_15s`、`large_imb_60s`、`range_5s`、`range_15s`、`range_60s`、`er_5s`、`er_15s`、`er_60s`、`grid_fills_60s`、`grid_net_drift_60s`、`grid_purity_60s`、`trades_per_sec_5s`、`trades_per_sec_60s`、`trades_5s`、`trades_60s`、`volume_usd_5s`、`volume_usd_60s`、`alert_count`。

- 滚动标准化：每个预测时点只用历史窗口（最多 240 个已收 snapshot，含当前）计算每个特征的 median、dispersion = max(IQR/1.349, MAD*1.4826)、q10/q25/q75/q90；`z=(x-median)/dispersion`。不使用固定金额阈值，dispersion 为 0 时 z=0。
- 方向候选连续分数（范围 [-1,1]）：`momentum = tanh((0.6*z_ret5s + 0.4*z_ret15s)/2)`、`ofi = tanh((0.7*z_ofi5s + 0.3*z_ofi15s)/2)`、`large = tanh((0.6*z_large_imb5s + 0.4*z_large_imb15s)/2)`、`orderbook_imbalance = tanh((0.6*z_imb5 + 0.4*z_imb10)/2)`、`microprice = tanh(z_microprice_bias/2)`。
- 方向综合偏斜权重：momentum 0.25、ofi 0.20、large 0.10、orderbook_imbalance 0.30、microprice 0.15（合计 1.0）；`direction` 按符号 up/down/flat 记录。
- 风险/波动强度：`risk_z = 0.25*z_range15s + 0.20*z_spread + 0.20*(-z_depth_usd20) + 0.15*(-z_er15s) + 0.10*abs(z_grid_net_drift60s) + 0.10*abs(z_grid_fills60s)`；`risk_score = 0.5 + 0.5*tanh(risk_z/2)`；`risk_percentile` 是当前 risk_z 在历史窗口中的中位秩分位。
- 区间灯：当前 er_15s 相对滚动历史 q75/q25 分为 trend / range / mixed。
- 避灾灯：risk_percentile >= 0.80 或 stale_trade_feed 为 red；risk_percentile > 0.50 为 amber；否则 green（均为归一化滚动分位/灯，不是固定价格阈值）。
- 到期评分（5m=300s、15m=900s、1h=3600s 固定）：读取预测后首个 `t >= due_ms` 的真实 snapshot mid，路径取 (预测 t, 该 snapshot t] 内全部 snapshot mid；输出未来收益 bps、预测时 `ret_5s` 滚动离散度 σ 与 `ret_over_sigma`、未来已实现 σ、最大有利/不利波动、相对方向有利/不利、实现振幅与基线比、方向命中。未到 due 或数据未到时保持 pending。

## 冒烟样本实际值

- `BTCUSDT-1798001640000`：t_ms=1798001653761，anchor_ms=1798001640000，mid=47217.45，microprice=47217.4267，rolling_n=1，direction=flat，direction_skew=0，risk_score=0.5，risk_percentile=0.5，regime=trend，avoid=green，stale_trade_feed=false，alerts={"book_imbalance_5lvl":true}。
  - candidates: momentum=0, ofi=0, large=0, orderbook_imbalance=0, microprice=0；range_baseline_bps: 5m=4.356, 15m=7.545, 1h=15.089。
- `BTCUSDT-1798001700000`：t_ms=1798001700453，anchor_ms=1798001700000，mid=47219.65，microprice=47219.6025，rolling_n=83，direction=down，direction_skew=-0.177362，risk_score=0.172993，risk_percentile=0.1024，regime=mixed，avoid=green，stale_trade_feed=false，alerts={"ofi_5s_extreme":true,"book_imbalance_5lvl":true}。
  - candidates: momentum=-0.0253, ofi=0.1199, large=0.2634, orderbook_imbalance=-0.4915, microprice=-0.4927；range_baseline_bps: 5m=7.008, 15m=12.138, 1h=24.276。
- 最新预测部分 raw-feature 抽样：mid=47219.65，microprice=47219.6025，spread_bps=0.021，microprice_bias_bps=-0.01，imbalance_5=-0.88858，imbalance_10=-0.8772，imbalance_20=-0.79813，depth_usd_20=1308908.17，ret_5s=-0.402，ret_15s=0.529，ofi_5s=-0.81201，large_imb_5s=0，range_15s=1.186，er_15s=0.1479，grid_fills_60s=0，grid_net_drift_60s=0，trades_per_sec_5s=14.6，alert_count=2。
- 最新预测 ret_5s 滚动统计：median=0，dispersion=1.193493，q25=-0.7415，q75=0.805。
- 第 1 条预测在冷启动（rolling_n=1）时无历史离散度，z 全 0，方向为 flat、risk_score=0.5、风险分位取中性 0.5，符合因果设计。

## 未到期与局限

- 当前 2 条预测在 5m/15m/1h 共 6 个到期项全部 pending，冒烟窗口内无到期评分样本，尚不能评估方向命中率/风险区分度。
- 首版权重是透明固定权重，未做拟合/显著性或跨时段稳定性检验；大单字段在本次样本多为 0，候选 `large` 贡献有限。
- 滚动窗口 240 个 snapshot 约 2 分钟，冷启动历史不足时标准化与分位不稳定；长时间运行快照文件与内存 mid 序列会持续增长，后续如需长期跑可再按日轮转。
- 只在 BTCUSDT USD-M 上验证；仅研究记录，不上实盘。
