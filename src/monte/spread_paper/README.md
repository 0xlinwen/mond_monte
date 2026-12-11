# monte.spread_paper

跨交易所永续合约的价差模拟盘：轮询 OKX 与 Hyperliquid 的公开盘口前 N 档，
在出现可成交价差时按三种成交假设虚拟开平仓，把行情与已平仓交易落盘。
只读公开行情，不下单，不使用任何密钥。

## 运行

```bash
# 实时轮询；SIGTERM/SIGINT 时把未平仓按 open_at_end 写出
PYTHONPATH=src python -m monte.spread_paper run --config spread_paper.json

# 回放存下的 quotes 目录，输出到另一个目录
PYTHONPATH=src python -m monte.spread_paper replay \
  --config spread_paper.json --quotes spread_paper_out/quotes --out replay_out
```

`run` 按 UTC 日期滚动写 `<out>/quotes/YYYY-MM-DD.csv`，追加并每轮 flush；
滚动到新的一天时把更早的 CSV 压成 `.csv.gz` 并删原文件。已平仓交易追加到
`<out>/trades.jsonl`。`replay` 按时间顺序喂同一个引擎，`trades.jsonl` 覆盖写，
quotes 复制到 `<out>/quotes`；`.csv` 与 `.csv.gz` 都能读。
换 `notional_usd` 或 `fill_price` 时不用重采行情，直接用 `replay` 重算。

## 示例配置

```json
{
  "coins": [
    {"coin": "ZETA", "okx_inst_id": "ZETA-USDT-SWAP", "hl_coin": "ZETA"},
    {"coin": "INIT", "okx_inst_id": "INIT-USDT-SWAP", "hl_coin": "INIT"},
    {"coin": "STRK", "okx_inst_id": "STRK-USDT-SWAP", "hl_coin": "STRK"},
    {"coin": "PONS", "okx_inst_id": "PONS-USDT-SWAP", "hl_coin": "PONS"},
    {"coin": "AZTEC", "okx_inst_id": "AZTEC-USDT-SWAP", "hl_coin": "AZTEC"},
    {"coin": "UMA", "okx_inst_id": "UMA-USDT-SWAP", "hl_coin": "UMA"},
    {"coin": "MON", "okx_inst_id": "MON-USDT-SWAP", "hl_coin": "MON"},
    {"coin": "USELESS", "okx_inst_id": "USELESS-USDT-SWAP", "hl_coin": "USELESS"},
    {"coin": "KAITO", "okx_inst_id": "KAITO-USDT-SWAP", "hl_coin": "KAITO"},
    {"coin": "ENA", "okx_inst_id": "ENA-USDT-SWAP", "hl_coin": "ENA"},
    {"coin": "BTC", "okx_inst_id": "BTC-USDT-SWAP", "hl_coin": "BTC"},
    {"coin": "ETH", "okx_inst_id": "ETH-USDT-SWAP", "hl_coin": "ETH"},
    {"coin": "SOL", "okx_inst_id": "SOL-USDT-SWAP", "hl_coin": "SOL"}
  ],
  "interval_s": 2,
  "enter_bps": [20, 30, 50],
  "exit_bps": 5,
  "time_stop_s": 14400,
  "spread_stop_bps": 100,
  "one_leg_delay_polls": 1,
  "notional_usd": 1000,
  "depth_levels": 5,
  "fill_price": "vwap",
  "fees": {
    "OKX": {"taker_bps": 5, "maker_bps": 2},
    "HYPERLIQUID": {"taker_bps": 4.5, "maker_bps": 1.5}
  },
  "out": "spread_paper_out"
}
```

手续费默认取两所最低档公开费率，实际账户等级不同要按自己的费率改。
`coin` 只是本引擎里的名字；`okx_inst_id` 是 OKX 永续合约 ID，
`hl_coin` 是 Hyperliquid 的币名。`depth_levels` 是每所取的前 N 档（默认 5）。
`fill_price` 选 `"vwap"`（默认）或 `"top"`，见下一节。

## 行情与撮合口径

设 a = OKX，b = HYPERLIQUID。信号与平仓价差都以 bps 计。

`fill_price="vwap"`（默认）：按每腿名义金额 `notional_usd` 从最优档往里吃，
用实际能成交的均价算价差。买腿用 asks、卖腿用 bids；档位总量不够时用能吃到的
那部分算均价。这样第一档量不足时开仓价差比只看买一卖一更保守。
`fill_price="top"`：只用买一卖一，和旧版一致。
旧行情文件没有档位列时自动退回 `top`，所以旧文件仍能回放。

| 方向 | 开仓（买 / 卖） | 平仓（买 / 卖） |
| --- | --- | --- |
| `sell_b_buy_a` | `ask_a` / `bid_b` | `ask_b` / `bid_a` |
| `sell_a_buy_b` | `ask_b` / `bid_a` | `ask_a` / `bid_b` |

两个价格都取对应方向吃满 `notional_usd` 的成交均价后，开仓价差为
`(卖价 / 买价 - 1) * 1e4`，平仓价差为 `(买价 / 卖价 - 1) * 1e4`。
信号、开仓、平仓、`max_adverse_bps` 都用同一种价格。

某方向开仓价差 `>= enter_bps` 就是信号。每个
`(coin, scenario, enter_bps)` 同时最多一笔虚拟持仓。

三种成交假设：

- `both_now`：两腿都按信号那次采样的盘口成交。
- `both_next`：两腿都按下一次采样的盘口成交，不管那时价差还在不在。
- `one_leg`：b 腿按信号采样成交，a 腿按之后第
  `one_leg_delay_polls` 次采样成交。`open_bps` 用实际两腿成交价重算。

平仓按当次采样盘口成交。判断顺序：平仓价差 `<= exit_bps` 记
`converged`；持仓时长 `>= time_stop_s` 记 `time_stop`；
平仓价差相对 `open_bps` 扩大 `>= spread_stop_bps` 记 `spread_stop`；
运行或回放结束时仍开着记 `open_at_end`，按最后一次盘口计价。

## 收益口径

- `gross_bps = open_bps - close_bps`
- `fee_bps = 2 * (taker_a + taker_b)`
- `funding_bps`：持仓期间空头腿收、多头腿付的每小时资金费率按时长累加
- `net_bps = gross_bps - fee_bps + funding_bps`
- `net_usd = net_bps / 1e4 * notional_usd`
- `max_adverse_bps`：持仓期间 `(close_bps - open_bps)` 的最大值，下限 0
- `depth_ok`：信号时两腿要吃的那一侧，前 N 档美元量合计都 `>= notional_usd`

资金费率统一折算为每小时 bps，多头付为正；OKX 按结算间隔折算，
Hyperliquid 给的已是每小时值，两所都缓存 10 分钟。行情里的
`bid_sz_usd` / `ask_sz_usd` 以及档位里的美元量都统一为名义额：OKX 用张数乘
`ctVal` 和价格，Hyperliquid 用币数乘价格。

## 输出接口

quotes CSV 列（前 14 列与旧版相同，后 4 列是新追加的档位）：

```
ts,coin,venue_a,bid_a,ask_a,bid_sz_usd_a,ask_sz_usd_a,fund_bph_a,venue_b,bid_b,ask_b,bid_sz_usd_b,ask_sz_usd_b,fund_bph_b,bids_a,asks_a,bids_b,asks_b
```

`ts` 是 UTC 秒。档位列格式为 `px:usd;px:usd;...`，按价格从优到劣，
最多 `depth_levels` 档；旧文件没有这四列时按空档位处理。

`trades.jsonl` 每行一笔已平仓交易，字段固定为：

```
coin,scenario,enter_bps,direction,t_signal,t_open,t_close,signal_bps,open_bps,
close_bps,exit_reason,max_adverse_bps,fee_bps,funding_bps,net_bps,notional_usd,
net_usd,depth_ok,fill_price
```

`fill_price` 记录这笔交易用的算法（`vwap` 或 `top`），日报按字段名读取，
多这一列不影响汇总。

## 适配器与容错

`venues.py` 的 `VenueAdapter` 只要求 `fetch(coins) -> dict[coin, Quote]`，
接新交易所只增加一个适配器。两所都逐币并发请求（标准库
`ThreadPoolExecutor`）；单个币网络错误、缺字段、`bid >= ask` 时本轮跳过并
计数，不中断主循环。某轮耗时超过 `interval_s` 时下一轮直接开始，不排队补跑；
每 10 分钟在日志打一行轮数、平均每轮用时和各所跳过次数。
User-Agent 为通用值，不含个人或项目信息。
