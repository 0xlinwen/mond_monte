# 高频网格状态 + 中频方向回测（BTCUSDT / NVDAUSDT，5m）

日期：2026-12-22。数据快照：62 上 stat-notify 的 Binance USDT-M `kline`（5m），分析导出时点约 15:44 CST。

## 结论

**本轮没有找到可上实盘的优势。** 两套原型在 70/30 时间切分的样本外基本为负：

- 4 个「品种×策略」中，只有 **BTCUSDT range + maker** 样本外微正（+1.35%，Sharpe 1.76）；同组 taker 为 **−2.23%**，且训练期是 **−6.91%**，样本外正收益是符号翻转，不可当作稳定优势。
- 其余 7 个组合在样本外均为负；**所有原型在训练期也都是负的**。
- 网格状态能稳定区分未来振幅：8 个状态的未来区间排序，训练→测试 rank correlation 在 0.76–0.98；但未来收益 / 方向延续的排序相关性接近 0 或为负，没有稳定方向优势。
- 这些结果支持「高频特征用来识别波动/调网格间距」，**不支持用 ER 或网格纯度单独判方向并自动切换趋势策略**。

## 1. 数据盘点

### 字段（stat-notify `klines.sqlite3` 的 `kline` 表）

| 字段 | 含义 | 本次用途 |
| --- | --- | --- |
| `open_time`, `close_time` | UTC 毫秒时间戳 | 时间顺序、70/30 切分、未来收益 |
| `open`, `high`, `low`, `close` | K 线 OHLC | 网格穿越路径、ATR、未来区间 |
| `volume` | 基础币成交量 | Volume Bar、OFI 分母 |
| `quote_volume` | USDT 成交额 | 数据检查 |
| `trades` | 成交笔数 | Tick Bar |
| `taker_buy_base`, `taker_buy_quote` | 主动买入量 | OFI 代理：`2*taker_buy/volume − 1` |
| `source`, `verified` | `ws` / `rest` / `agg` | 数据来源标记；5m/15m 为本地聚合 `agg` |

**没有**买卖盘口、档位深度、逐笔成交方向；因此本轮 OFI 是 K 线级主动买卖量代理，不是 L2 的 order-flow imbalance。monte 的原始 `MarketDataPacket` 模型有盘口快照/更新和逐笔成交（纳秒时间戳），但可用的 62 录制数据从 2026-12-21 才开始，不足以做本要求的 70/30 回测，所以本轮严格回测用 62 上已有的 1m/5m K 线。

### 覆盖（本轮回测使用）

| 品种 | 1m | 5m | 时间范围 |
| --- | ---: | ---: | --- |
| BTCUSDT（Binance USDT-M perp） | 20,489 | 21,752 | 5m: 2026-10-07 16:45Z → 2026-12-22 07:25Z；1m: 12-08 01:31Z → 12-22 07:38Z |
| NVDAUSDT（Binance USDT-M us_equity perp） | 20,490 | 21,753 | 5m: 2026-10-07 16:45Z → 2026-12-22 07:30Z；1m: 12-08 01:31Z → 12-22 07:38Z |

- 15m / 1h / 4h / 1d 在 62 的库中也可用（15m 约 7,200 根、1h 约 2,800 根、4h 约 1,450 根、1d BTC 1,075 根 / NVDA 271 根）；本轮主回测用 5m，1m 用于 Volume/Tick Bar 对照。
- `NVDAUSDT` 是 Binance 的 us_equity 永续合约，**不是原生 NVDA 美股**。库中 `trading_session` 有 REGULAR/PRE_MARKET/AFTER_MARKET/OVERNIGHT/NO_TRADING 标签；本轮只用时间戳缺口作为持仓硬边界，没有跨缺口持仓，未把不同 session 类型分开回测。
- 5m / 15m 的 `source=agg, verified=0`（1m 由 WS 合成），1m 混有少量 REST 行；这是数据质量限制，不是已与交易所 REST 逐条核对的 K 线。
- `data_inventory.csv` 是稍晚时点（07:55Z）的覆盖清单；分析 CSV 是 07:25–07:38Z 的快照，因此 CSV 行数略少。

## 2. 网格特征实现

- 主周期：5m；检测窗口 `W=12`（1 小时）；步长 `step_pct=0.25%`。
- 每个新价格 `px`：`pos=log(px/p0)/log(1+step_pct)`；仅当 `pos >= anchor+1` 或 `pos <= anchor-1` 时触发，`n=floor(...)`，并更新 `anchor`。
- 每根 5m K 线无逐笔路径，只能用 OHLC 假设路径：收盘≥开盘时 `open→low→high→close`，否则 `open→high→low→close`。**这是路径假设，不是 tick 数据**；反路径的触发次数明显不同，因此不要把 grid_fills 当成精确的逐笔穿格次数。
- 滚动窗口：`grid_fills=up+down`，`grid_net_drift=|up−down|`，`grid_pairs=(fills−drift)/2`，`grid_chop_purity=2*pairs/fills`。
- `ER = pandas_ta.er(close, length=12)`；`ATR% = pandas_ta.atr(14)/close*100`；`OFI=(2*sum(taker_buy_base)−sum(volume))/sum(volume)`；`z60=(close−SMA60)/STD60`。

### 与现成指标的相关性

| 样本 | `grid_fills` ~ `ATR%` Spearman | `1−ER` ~ `grid_chop_purity` Spearman |
| --- | ---: | ---: |
| 5m BTCUSDT | 0.882 | 0.528 |
| 5m NVDAUSDT | 0.911 | 0.577 |
| 1m BTCUSDT，W=30，step=0.15% | 0.915 | 0.665 |

`grid_fills` 和 ATR% 的相关性基本复现了之前的 0.91 量级；但 `1−ER` 和网格纯度的相关性没有达到之前的 0.92（5m 只有 0.53–0.58）。所以不能假设「ER 等价于网格纯度」；它们是相关但不等价的两个量。

## 3. 状态桶有效性（前 70% 训练阈值，后 30% 独立测试）

状态桶：训练集 30/70 分位定义 `grid_fills` 高/低、`ER` 高/低；再按 `OFI` 正负分组，共 8 桶。未来 5m/15m/1h/4h 的均值/分位、未来振幅和方向延续概率在 `out/grid_state_buckets.csv`。

训练→测试的状态桶排序相关性：

| 品种 | horizon | 收益 mean rank corr | 振幅 rank corr | 方向 hit rank corr |
| --- | --- | ---: | ---: | ---: |
| BTCUSDT | 15m | 0.14 | 0.90 | −0.38 |
| BTCUSDT | 1h | −0.07 | 0.76 | 0.17 |
| NVDAUSDT | 15m | 0.38 | 0.98 | −0.21 |
| NVDAUSDT | 1h | 0.07 | 0.90 | −0.67 |

振幅的排序非常稳定，但收益和方向延续不稳定。例子：BTCUSDT 15m 的「高 freq + 低 ER + 正 OFI」桶，训练均值 −3.46 bps、测试 +6.25 bps；方向延续率训练 0.48、测试 0.51。NVDAUSDT 的「高 freq + 低 ER + 负 OFI」桶，训练 −12.58 bps、测试 −9.18 bps，但这是少数稳定为负的桶，不能构成可交易的正向优势。

## 4. 两套原型与严格回测

切分：前 70% 训练，后 30% 测试。BTC 测试从 2026-11-29 13:35Z 开始；NVDA 从 13:40Z 开始；结束 2026-12-22。阈值只来自训练段，不在测试段重算。

### 规则

**原型 1：反网格 / 破位顺势（breakout）**
- 入场：`ER12 >= 0.60`，3 根前 `ER12 < 0.25`，`grid_net_drift >= 3`，`grid_fills >= 训练 q70`，且 `sign(up−down)` 与 `OFI` 同向。
- 方向：`up_w > down_w` 做多，反之做空；信号后下一根 5m 开盘入场。
- 出场：初始/跟踪止损 `2×ATR` 与固定最大止损 `2%` 取更紧者；`ER < 0.3` 趋势衰减；最长 8 小时；平仓后冷却 12 根（1h）。

**原型 2：良性高频震荡均值回归（range）**
- 入场：`ER <= 训练 q30`，`grid_chop_purity >= 训练 q70`，`ATR% >= 0.20%`（高于 taker 往返成本），`grid_fills >= 训练 q50`，`|OFI| <= 训练中位`，且 `grid_net_drift < 3`；`z60 <= -1.5` 做多 / `>= 1.5` 做空。
- 出场：`z60` 回到 0（回归均值）；硬风控 `ER >= 0.60` 或 `grid_net_drift >= 3` 立即退出并冷却 12 根；`1.5×ATR` 止损 + 2% 固定最大止损；最长 4 小时。

### 成本与执行假设

- 入场/信号条件只在 t 根收盘后成立，**下一根开盘**成交；止损用当根 high/low 判断（保守处理）。
- 两档成本：Maker **0.02%/边**、Taker **0.05%/边**；两边都另加 **0.02%/边滑点**。因此 maker 往返约 8 bps，taker 往返约 14 bps。
- 不加杠杆，一次只持有一个方向，100% 权益按单笔复利；无资金费率；无部分成交/队列模型；OHLC 路径仍是近似。
- 测试期基准：BTC Buy & Hold −24.9%，NVDA Buy & Hold −10.9%（同一成本口径）；B&H 单笔回撤 33.1% / 26.8%。

### 样本外结果（测试段）

| 品种 | 策略 | 成本 | 交易数 | 毛收益% | 净收益% | 最大回撤% | Sharpe | 胜率% | 盈亏比 | 手续费/初始权益% | 总成本/初始权益% |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| BTCUSDT | breakout | maker 0.02% | 56 | −2.33 | −4.50 | 5.83 | −2.98 | 28.57 | 0.75 | 2.19 | 4.37 |
| BTCUSDT | breakout | taker 0.05% | 56 | −2.33 | −7.66 | 8.05 | −5.04 | 28.57 | 0.61 | 5.38 | 7.53 |
| BTCUSDT | range | maker 0.02% | 60 | 3.81 | **+1.35** | 3.89 | 1.76 | 45.00 | 1.12 | 2.41 | 4.82 |
| BTCUSDT | range | taker 0.05% | 60 | 3.81 | −2.23 | 5.40 | −1.54 | 43.33 | 0.84 | 5.93 | 8.30 |
| NVDAUSDT | breakout | maker 0.02% | 29 | −6.34 | −7.42 | 7.75 | −8.57 | 27.59 | 0.26 | 1.13 | 2.25 |
| NVDAUSDT | breakout | taker 0.05% | 29 | −6.34 | −9.02 | 9.02 | −9.92 | 20.69 | 0.19 | 2.79 | 3.91 |
| NVDAUSDT | range | maker 0.02% | 43 | −2.74 | −4.40 | 4.86 | −5.76 | 30.23 | 0.53 | 1.69 | 3.38 |
| NVDAUSDT | range | taker 0.05% | 43 | −2.74 | −6.84 | 6.84 | −8.94 | 27.91 | 0.38 | 4.17 | 5.84 |
| BTCUSDT | Buy&Hold | maker/taker | 1 | −24.87 | −24.91 / −24.97 | 33.09 | −4.50 | — | — | — | 0.08 / 0.14 |
| NVDAUSDT | Buy&Hold | maker/taker | 1 | −10.86 | −10.90 / −10.96 | 26.78 | −1.61 | — | — | — | 0.08 / 0.14 |

平均持仓：BTC breakout 6.41 根（约 32 分钟）、range 3.65 根（18 分钟）；NVDA breakout 5.41 根、range 4.42 根。离「中频持有 0.5%–3% 波段」很远，绝大多数被止损或 ER/风险开关提前退出。

训练期（前 70%）也全部为负：例如 BTC range maker −6.91%、taker −9.83%；BTC breakout maker −3.18%、taker −6.10%；NVDA range maker −4.65%、taker −8.25%；NVDA breakout maker −7.29%、taker −9.76%。完整结果见 `out/grid_backtest_summary.csv`。

### 最差 3 笔亏损单复盘（测试段，taker 0.05%）

| 品种 | 策略 | 方向 | 入场时间(UTC) | 净收益% | 退出原因 | 持仓根数 |
| --- | --- | --- | --- | ---: | --- | ---: |
| BTCUSDT | breakout | short | 2026-12-05 10:35 | −2.0 | stop | 0 |
| BTCUSDT | breakout | short | 2026-12-03 11:10 | −1.1 | er_decay | 2 |
| BTCUSDT | breakout | long | 2026-12-09 21:20 | −1.0 | stop | 4 |
| BTCUSDT | range | long | 2026-12-09 20:15 | −1.0 | stop | 1 |
| BTCUSDT | range | long | 2026-12-08 15:55 | −0.8 | stop | 0 |
| BTCUSDT | range | long | 2026-12-03 06:50 | −0.6 | stop | 2 |
| NVDAUSDT | breakout | short | 2026-12-07 14:40 | −1.5 | stop | 0 |
| NVDAUSDT | breakout | short | 2026-11-30 01:40 | −1.3 | stop | 1 |
| NVDAUSDT | breakout | long | 2026-12-21 15:50 | −0.9 | er_decay | 3 |
| NVDAUSDT | range | short | 2026-12-09 22:45 | −0.8 | risk_switch | 1 |
| NVDAUSDT | range | long | 2026-12-08 14:50 | −0.6 | stop | 1 |
| NVDAUSDT | range | long | 2026-12-15 14:45 | −0.5 | risk_switch | 1 |

这些最差单不是单笔尾部暴亏，而是「频繁小亏 + 成本」：很多在入场后的第一根就被止损或 risk_switch 打掉；胜率低、盈亏比 <1。

## 5. Volume Bar / Tick Bar 对照（1m BTCUSDT）

由于本地没有足够的逐笔历史，Volume/Tick Bar 是用 1m K 线的 volume / trades 聚合出来的近似：目标 volume 是训练中位单根 1m volume 121.03 BTC；tick 目标是训练中位 1m 笔数 3313 笔；均取 30 根作为窗口，step 0.15%。

| 采样 | 行数 | fills~ATR% | 1−ER~purity | fills~未来1h区间 | ER~未来1h ER | 1h 方向延续 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 时间 1m×30 | 20,489 | 0.915 | 0.665 | 0.410 | 0.001 | 0.496 |
| Volume bar×30 | 13,136 | 0.876 | 0.845 | 0.367 | −0.005 | 0.495 |
| Tick bar×30 | 13,415 | 0.856 | 0.846 | 0.345 | −0.001 | 0.492 |

Volume/Tick Bar 确实让 `ER` 与 `grid_chop_purity` 更一致（0.66 → 0.85），但对未来振幅的相关性反而略低，对未来 ER / 方向延续没有改善。结论：可以继续把 Volume Bar 作为研究工具，但本轮没有证据说明它带来了更好的预测力。

## 6. 主要局限

- 5m OHLC 路径是假设；grid_fills 的绝对数值和步长敏感性不能等同于逐笔；反路径假设会显著改变触发次数。
- 无真实 tick / 盘口深度 / 逐笔主动方向；OFI 只是 K 线主动买入量代理。
- 没有资金费率、手续费分层、滑点随波动变化、部分成交、队列和市价冲击；成交假设偏乐观。
- 1m 数据仅 14 天（stat-notify 保留期），只做特征/采样对照；5m 约 75 天，测试段约 23 天，样本仍然短。
- 原型只试了一组根据规格写死的参数；没有做大规模参数搜索，也没有把「多组测试结果」当验证。唯一正收益的组合训练期为负，不能当作 edge。

## 产物

- `out/grid_state_buckets.csv` — 状态桶 × 5m/15m/1h/4h 全表（train/test）
- `out/grid_bucket_stability.csv` — 状态桶 train→test 排序稳定性
- `out/grid_backtest_summary.csv` — 所有成本/周期的完整指标
- `out/grid_backtest_trades.csv` — 全部交易明细
- `out/grid_worst3_trades.csv` — 最差 3 笔亏损明细
- `out/volume_tick_bar_check.csv` — Volume/Tick Bar 对照
- `out/data_inventory.csv` — 62 库覆盖清单（较晚时点）

