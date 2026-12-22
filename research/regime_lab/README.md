# regime_lab — pandas_ta ATR / ER 与网格状态研究

目的：用 pandas_ta 的 **ATR(14)** 和 **Kaufman ER(10)** 检验能不能分辨「波动」和「趋势」。
这是独立研究脚本，不下单，不改 monte 的核心策略代码。
项目研究上下文与后续 tick 级网格计划见 `plans/高频网格状态识别.md`。

## 数据

- 标的：Binance `BTCUSDT` U 本位永续（USDT-M）。
- 来源：62 服务器 `stat-notify` 的 `/opt/stat-notify/data/db/klines.sqlite3`，`market='futures'`。
- 时间：2026-10-07 16:45Z 到 2026-12-22 07:25Z（5m）。
- 5m：21,752 根已收盘 K 线，缺 25 根；15m：7,243 根，缺 16 根。缺口未前向填充。
- 5m / 15m 由 stat-notify 的 1m WS K 线本地合成（`source=agg`）。

## 口径

- `atr = pandas_ta.atr(high, low, close, length=14)`；`natr_bps = atr / close * 1e4`。
- `er = pandas_ta.er(close, length=10)`；0 表示来回、1 表示单边。
- 未来收益用 t 之后 H 根 K 线计算：5m 的 H=12（1 小时），15m 的 H=4（1 小时）。
- 未来波动 `fwd_rv` = 未来 H 根 1-bar 对数收益的标准差（bps）；`fwd_range` = 未来 H 根高低区间 / 当前收盘（bps）。
- `cont_bps = sign(close[t]-close[t-10]) * 未来 H 根收益(bps)`；`hit` = 方向是否延续。
- 指标只用 t 及之前已收盘的 K 线；未来指标只用于事后检验，不参与信号。
- 分位数 / 30-70 阈值表是描述性复盘，不是可直接上线的参数。

## 结果（详见 `out/atr_er_report.md`）

- **ATR 能测波动**：5m 的 NATR 与未来 1h 已实现波动 Spearman = 0.778；最高 ATR 五分位的未来 RV 为 28.52bps，最低为 6.12bps（约 4.7 倍）。15m 同样成立（0.612；43.28 vs 10.00bps）。
- **ER 不能单独当趋势开关**：5m / 15m 的 ER 与未来 ER 的 Spearman 约 -0.003 / -0.019；ER≥0.45 的方向延续命中率与 ER≤0.15 几乎一样（5m: 47.9% vs 48.6%）。
- **组合象限**也没有出现稳定的「高 ER 高 ATR 才有趋势收益」；高 ATR 主要解释的是未来波动，不是方向。

## 网格状态 + 中频回测（BTCUSDT / NVDAUSDT，5m）

`grid_strategy_study.py` 实现带迟滞的网格穿越、ER、ATR%、主动买卖量和 z-score，按时间 70/30 切分并测试两套原型：

1. 反网格 / 破位顺势（breakout）；
2. 良性高频震荡均值回归（range，带破网风控开关）。

本轮样本外没有稳定优势：只有 BTC range + maker 微正 +1.35%（taker −2.23%，训练 −6.91%）；其余组合均为负。
网格状态能稳定预测未来振幅，但对未来收益/方向延续不稳定。详见 `out/grid_regime_report.md`。

`volume_tick_bar_check.py` 用 1m 的 volume / trades 聚合近似 Volume Bar / Tick Bar；
与固定时间 bar 相比，ER 与 grid_chop_purity 更一致，但对未来振幅/方向的相关性没有提升。

## Tick 级迟滞网格（OKX / Hyperliquid BTC，真实逐笔）

`tick_grid_study.py` 直接只读 62 服务器 `/root/market_data` 的原始 Avro 逐笔（`ssh asia-server`，不落原始数据进仓库），按 `receivedTimestampNs` 重放、不使用 OHLC 路径假设重算带迟滞网格，并对照 ATR%(14) / ER：

- 数据：OKX `BTC-USDT-SWAP` 317 文件/8,975,853 事件/6,202,559 笔，2026-12-19 03:15Z→2026-12-22 08:41:43Z；Hyperliquid `BTC` 338 文件/2,391,030 事件/1,202,149 笔，2026-12-19 03:15Z→2026-12-22 08:40:28Z。Hyperliquid 有 2 个无成交分钟（2026-12-19 09:34–09:35），其余分钟连续。
- 扫描：`W=15/30/60m`、`step=0.05/0.10/0.15/0.25/0.50%`、未来 `5m/15m/1h/4h`；时间 70/30 切分，训练样本按 horizon purge H 分钟（要求 `t+H <= split_min`），阈值与回归只用训练段；`--self-check` 用截断历史验证特征/未来标签无未来函数并核对 purge 后的训练样本数。
- 结论：网格 `grid_fills` 能描述未来振幅（与 ATR% 训练中位 Spearman 约 0.77），但样本外 IC 与 ATR% 同量级且略低；在 ATR% 之上加入网格特征的测试集 ΔR² 大多数为负，未见稳定增量预测力；方向延续贴近 0.5，不支持用网格方向单独做趋势开关。详见 `out/tick_grid_report.md`。
## 文件

- `analyze_atr_er.py` — 读取 data、计算指标、写报告和 JSON
- `plot_atr_er.py` — 最近 30 天价格 / ER / NATR 图
- `grid_strategy_study.py` — 网格特征、状态桶、两套原型回测
- `summarize_grid_outputs.py` — 状态桶稳定性与最差 3 笔交易
- `volume_tick_bar_check.py` — Volume / Tick Bar 采样对照
- `out/atr_er_report.md` — 完整表格与结论
- `out/atr_er_results.json` — 机器可读结果
- `out/atr_er_5m_last30d.png` — 图表
- `out/grid_regime_report.md` — 本轮网格研究完整报告
- `out/grid_backtest_summary.csv` — 全部回测指标
- `out/grid_backtest_trades.csv` — 全部交易明细
- `out/grid_state_buckets.csv` — 状态桶 × 未来 5m/15m/1h/4h
- `out/volume_tick_bar_check.csv` — Volume/Tick Bar 对照
- `tick_grid_study.py` — tick 级迟滞网格、ATR%/ER 对照与 70/30 样本外验证
- `out/tick_grid_report.md` — tick 网格完整报告与结论
- `out/tick_grid_inventory.csv` — tick 数据文件数/行数/范围/缺口
- `out/tick_grid_gaps.csv` — tick 无成交分钟缺口
- `out/tick_grid_minute_bars.csv` — 逐笔接收时钟聚合的 1m 桶与各 step 穿格计数
- `out/tick_grid_forward_stats.csv` — 未来 5m/15m/1h/4h 振幅/收益/方向延续分布
- `out/tick_grid_sensitivity.csv` — step×W×horizon 敏感性
- `out/tick_grid_state_buckets.csv` — 状态桶明细（fills/drift/purity/ER/ATR）
- `out/tick_grid_baseline_compare.csv` — 网格 vs ATR%/ER 的 IC 与样本外 R² 增量

## 运行

pandas_ta 0.4.71b0 要求 Python >= 3.12；本仓库现有的 `.venv` 是 Python 3.11，不能 import 这个版本。
本次用临时 Python 3.12 环境运行，没有改动仓库的 `.venv`。

```bash
cd research/regime_lab
python3.12 -m venv .venv312
.venv312/bin/pip install -r requirements.txt
.venv312/bin/python analyze_atr_er.py
.venv312/bin/python plot_atr_er.py
.venv312/bin/python grid_strategy_study.py
.venv312/bin/python summarize_grid_outputs.py
.venv312/bin/python volume_tick_bar_check.py
```

`data/` 里的 CSV 来自 62 服务器；脚本不会自动下载。

tick 脚本使用现有 `.venv`（Python 3.11 + numpy/pandas，不需要 pandas_ta），另外需要本机 `ssh asia-server` 只读权限和 `zstd`：

```bash
cd research/regime_lab
# 从 62 原始 Avro 逐笔重算（只读；约数分钟），再写全部 CSV 与报告
../../.venv/bin/python tick_grid_study.py
# 复用 out/tick_grid_minute_bars.csv 只重跑分析/报告
../../.venv/bin/python tick_grid_study.py --reuse-minute-bars
# 样本外无未来函数自检
../../.venv/bin/python tick_grid_study.py --self-check
```
