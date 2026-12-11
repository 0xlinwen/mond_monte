# monte.spread_paper

跨交易所永续合约的价差模拟盘：轮询 OKX 与 Hyperliquid 的公开买一卖一，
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
已平仓交易追加到 `<out>/trades.jsonl`。`replay` 按时间顺序喂同一个引擎，
`trades.jsonl` 覆盖写，quotes 复制到 `<out>/quotes`。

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
  "fees": {
    "OKX": {"taker_bps": 5, "maker_bps": 2},
    "HYPERLIQUID": {"taker_bps": 4.5, "maker_bps": 1.5}
  },
  "out": "spread_paper_out"
}
```

手续费默认取两所最低档公开费率，实际账户等级不同要按自己的费率改。
`coin` 只是本引擎里的名字；`okx_inst_id` 是 OKX 永续合约 ID，
`hl_coin` 是 Hyperliquid 的币名。

## 行情与撮合口径

设 a = OKX，b = HYPERLIQUID。信号与平仓价差都以 bps 计：

| 方向 | 开仓价差 | 平仓价差 |
| --- | --- | --- |
| `sell_b_buy_a` | `(bid_b / ask_a - 1) * 1e4` | `(ask_b / bid_a - 1) * 1e4` |
| `sell_a_buy_b` | `(bid_a / ask_b - 1) * 1e4` | `(ask_a / bid_b - 1) * 1e4` |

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
- `depth_ok`：信号时两腿要吃的那一侧盘口美元量都 `>= notional_usd`

资金费率统一折算为每小时 bps，多头付为正；OKX 按结算间隔折算，
Hyperliquid 给的已是每小时值，两所都缓存 10 分钟。行情里的
`bid_sz_usd` / `ask_sz_usd` 也统一为美元名义额：OKX 用张数乘
`ctVal` 和价格，Hyperliquid 用币数乘价格。

## 输出接口

quotes CSV 列：

```
ts,coin,venue_a,bid_a,ask_a,bid_sz_usd_a,ask_sz_usd_a,fund_bph_a,venue_b,bid_b,ask_b,bid_sz_usd_b,ask_sz_usd_b,fund_bph_b
```

`ts` 是 UTC 秒。`trades.jsonl` 每行一笔已平仓交易，字段固定为：

```
coin,scenario,enter_bps,direction,t_signal,t_open,t_close,signal_bps,open_bps,
close_bps,exit_reason,max_adverse_bps,fee_bps,funding_bps,net_bps,notional_usd,
net_usd,depth_ok
```

## 适配器与容错

`venues.py` 的 `VenueAdapter` 只要求 `fetch(coins) -> dict[coin, Quote]`，
接新交易所只增加一个适配器。单个币网络错误、缺字段、`bid >= ask`
时本轮跳过并计数，不中断主循环。User-Agent 为通用值，不含个人或项目信息。
