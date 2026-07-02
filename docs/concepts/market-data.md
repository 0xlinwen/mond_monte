# Market Data

Status: describes current market-data behavior plus planned architecture notes.

## Table of Contents

- [Instruments](#instruments)
- [Packets And Updates](#packets-and-updates)
- [Exchange Feed Semantics](#exchange-feed-semantics)
- [Observed Trade And Book Timing](#observed-trade-and-book-timing)
  - [Binance Exact-Batch Examples](#binance-exact-batch-examples)
  - [Bybit Exact-Batch Examples](#bybit-exact-batch-examples)
  - [OKX Exact-Batch Examples](#okx-exact-batch-examples)
  - [Lighter Exact-Batch Examples](#lighter-exact-batch-examples)
- [Feed State](#feed-state)
- [Historical Files](#historical-files)

Market data enters the strategy layer as normalized `MarketDataPacket` values.
Exchange-specific parsing happens before this point. Once a packet reaches
`MarketDataEngine`, replay, simulation, SignalDump, and live trading should use
the same feed and signal path.

## Instruments

Instrument ids use `EXCHANGE.SYMBOL` form, for example:

- `KURU.MONUSDC`
- `COINBASE.MONUSD`
- `BINANCE.MONUSDTP`
- `HYPERLIQUID.MONUSDCP`
- `LIGHTER.MONUSDCP`

See [Instruments](../reference/instruments.md).

## Packets And Updates

A packet is the atomic ordering boundary. A single source message or chain
transaction can produce several normalized updates in the same packet.

The main normalized update families are:

- book snapshots.
- level book updates.
- order-by-order book updates.
- public trade updates.
- trade/order combined updates for venues where one source event changes book
  state and prints a trade.

See [Market Update Hierarchy](../architecture/market-update-hierarchy.md) for
the planned type hierarchy and exchange-specific source fields.

## Exchange Feed Semantics

This section records the public-feed behavior that matters when comparing trade
updates with book updates. It was last reviewed on 2026-06-23.

For most level-book CEX feeds, book updates are throttled or coalesced while
trade updates are published from a separate trade stream. That means a trade can
arrive before the next book update that removes or reduces the displayed level.
Hyperliquid is different: its book feed is block/snapshot oriented and should
not be assumed to behave like the throttled CEX depth streams.

| Exchange | Instrument examples | WebSocket feeds used | Publish behavior |
| --- | --- | --- | --- |
| Binance | `BINANCE.MONUSDTP` | Multiple streams on one connection: partial depth and trades. Current code uses top-20 depth at `100ms`. | Partial-depth streams publish top levels at a fixed cadence. Trade streams publish raw trades separately. |
| Bybit | `BYBIT.MONUSDTP` | `orderbook.50.<symbol>` and `publicTrade.<symbol>`. | Level-50 order book updates are pushed at high frequency when the book changes. Trade messages are pushed separately and may contain multiple trades. |
| Coinbase | `COINBASE.MONUSD` | `level2`, `market_trades`, and `heartbeats`. | `level2` provides absolute level quantities and guarantees delivery of book updates. `market_trades` is a separate trade feed batched on a short interval. Coinbase trade `side` is the maker side. |
| Hyperliquid | `HYPERLIQUID.MONUSDCP` | `l2Book`, `bbo`, and `trades`. | `l2Book` is snapshot/block oriented. `bbo` only publishes when the BBO changes on a block. Trades arrive on a separate feed. |
| Lighter | `LIGHTER.MONUSDCP` | `order_book/{market_index}` and `trade/{market_index}`. | Order-book changes are batched at a short interval. Trade data is published separately; observed data often has a book update immediately after a trade. |
| OKX | `OKX.MONUSDTP` | `books5` and `trades`. | `books5` publishes a 5-depth snapshot when that snapshot changes, at up to a short fixed cadence. Trades are pushed whenever trades occur and may be aggregated. |

Relevant public documentation:

- [Binance Spot WebSocket streams](https://developers.binance.com/docs/binance-spot-api-docs/web-socket-streams)
- [Binance USD-M Futures partial book depth streams](https://developers.binance.com/docs/derivatives/usds-margined-futures/websocket-market-streams/Partial-Book-Depth-Streams)
- [Bybit public orderbook stream](https://bybit-exchange.github.io/docs/v5/websocket/public/orderbook)
- [Bybit public trade stream](https://bybit-exchange.github.io/docs/v5/websocket/public/trade)
- [Coinbase WebSocket channels](https://docs.cdp.coinbase.com/coinbase-app/advanced-trade-apis/websocket/websocket-channels)
- [Hyperliquid WebSocket subscriptions](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/websocket/subscriptions)
- [Lighter WebSocket reference](https://apidocs.lighter.xyz/docs/websocket-reference.md)
- [OKX market data WebSocket channels](https://www.okx.com/docs-v5/en/#order-book-trading-market-data-ws-order-book-channel)

## Observed Trade And Book Timing

The tables below summarize one empirical pass over 100 MON trade examples per
level-book exchange, excluding Kuru and Perpl. Coinbase uses 50 trades from
2026-06-22 and 50 trades from 2026-06-23; the other venues use MON perp data
from 2026-06-23.

These numbers are observations from the captured fixtures, not exchange
guarantees. They are useful for deciding whether local trade impact should be
applied before the next book update arrives.

The first table is a broad classification of the same 100-trade samples. `Trade
leads exact/batch` means the next relevant book update moved the traded level in
the direction implied by the trade, either by exactly the trade size or by a
larger batched amount. `Partial next decrease` means the next relevant book
update reduced the displayed quantity, but by less than the trade size or
otherwise not enough to call it a clean leading match. `Already zero before
trade` means the book had already moved through or removed the relevant level
before the trade print arrived.

| Exchange | Trade leads exact/batch | Partial next decrease | Already zero before trade | Other |
| --- | ---: | ---: | ---: | ---: |
| Binance | 62 | 36 | 2 | 0 |
| Bybit | 96 | 0 | 2 | 2 |
| Coinbase | 39 | 2 | 50 | 9 |
| Hyperliquid | 27 | 15 | 39 | 19 |
| Lighter | 90 | 2 | 1 | 7 |
| OKX | 96 | 2 | 1 | 1 |

The second table narrows the sample to exact-batch matches. An exact-batch match
means pending same-price trades since the prior visible book quantity change sum
exactly to the next displayed book decrease. The latency is
`book_timestamp - trade_timestamp`, measured per trade instance. A single
matched book update can therefore contribute several trade-instance latencies.

| Exchange | Sampled trades | Exact-batch trade instances | Exact batches | p10 ms | p25 ms | p50 ms | p75 ms | p90 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Binance | 100 | 26 | 9 | 45.000 | 58.000 | 82.000 | 82.000 | 88.000 |
| Bybit | 100 | 94 | 60 | 4.300 | 6.000 | 8.000 | 12.000 | 15.700 |
| Coinbase | 100 | 17 | 15 | 62.786 | 66.581 | 84.078 | 102.800 | 132.251 |
| Hyperliquid | 100 | 1 | 1 | 94.000 | 94.000 | 94.000 | 94.000 | 94.000 |
| Lighter | 100 | 83 | 77 | 0.000 | 0.000 | 0.059 | 0.177 | 15.353 |
| OKX | 100 | 64 | 63 | 10.300 | 23.500 | 59.000 | 85.250 | 95.700 |

### Binance Exact-Batch Examples

`BINANCE.MONUSDTP` examples from 2026-06-23. Binance uses book snapshots, so
these examples are based on successive printed-book diffs.

```text
1) bids 0.020600, book 00:00:01.955, 510 -> 0
   trade 00:00:01.909  dt=46 ms  Sell 267 @ 0.020600
   trade 00:00:01.909  dt=46 ms  Sell 243 @ 0.020600
   book  00:00:01.955            bids 510 -> 0

2) bids 0.020600, book 00:00:05.238, 40829 -> 40586
   trade 00:00:05.236  dt=2 ms   Sell 243 @ 0.020600
   book  00:00:05.238            bids 40829 -> 40586

3) bids 0.020600, book 00:00:12.450, 267 -> 0
   trade 00:00:12.372  dt=78 ms  Sell 267 @ 0.020600
   book  00:00:12.450            bids 267 -> 0

4) asks 0.020600, book 00:00:14.148, 14673 -> 0
   trade 00:00:14.103  dt=45 ms  Buy 14406 @ 0.020600
   trade 00:00:14.103  dt=45 ms  Buy   267 @ 0.020600
   book  00:00:14.148            asks 14673 -> 0

5) bids 0.020600, book 00:00:19.849, 20964 -> 14273
   trade 00:00:19.791  dt=58 ms  Sell  728 @ 0.020600
   trade 00:00:19.791  dt=58 ms  Sell 3793 @ 0.020600
   trade 00:00:19.791  dt=58 ms  Sell 2170 @ 0.020600
   book  00:00:19.849            bids 20964 -> 14273
```

### Bybit Exact-Batch Examples

`BYBIT.MONUSDTP` examples from 2026-06-23.

```text
1) bids 0.020623, book 00:00:01.703, 885 -> 0
   trade 00:00:01.687  dt=16 ms  Sell 884 @ 0.020623
   trade 00:00:01.690  dt=13 ms  Sell   1 @ 0.020623
   book  00:00:01.703            bids 885 -> 0

2) asks 0.020620, book 00:00:20.084, 3701 -> 0
   trade 00:00:20.078  dt=6 ms   Buy   28 @ 0.020620
   trade 00:00:20.078  dt=6 ms   Buy 3673 @ 0.020620
   book  00:00:20.084            asks 3701 -> 0

3) asks 0.020628, book 00:00:20.244, 4567 -> 0
   trade 00:00:20.236  dt=8 ms   Buy  894 @ 0.020628
   trade 00:00:20.236  dt=8 ms   Buy  248 @ 0.020628
   trade 00:00:20.236  dt=8 ms   Buy 1142 @ 0.020628
   trade 00:00:20.236  dt=8 ms   Buy 1142 @ 0.020628
   trade 00:00:20.236  dt=8 ms   Buy 1141 @ 0.020628
   book  00:00:20.244            asks 4567 -> 0

4) bids 0.020627, book 00:00:21.484, 2549 -> 0
   trade 00:00:21.469  dt=15 ms  Sell 2549 @ 0.020627
   book  00:00:21.484            bids 2549 -> 0

5) bids 0.020622, book 00:00:21.503, 749 -> 0
   trade 00:00:21.485  dt=18 ms  Sell 482 @ 0.020622
   trade 00:00:21.485  dt=18 ms  Sell 267 @ 0.020622
   book  00:00:21.503            bids 749 -> 0
```

### OKX Exact-Batch Examples

`OKX.MONUSDTP` examples from 2026-06-23. OKX uses `books5` snapshots in the
current integration, so these examples are based on successive printed-book
diffs.

```text
1) bids 0.020600, book 00:00:01.707, 9 -> 0
   trade 00:00:01.675  dt=32 ms  Sell 9 @ 0.020600
   book  00:00:01.707            bids 9 -> 0

2) asks 0.020600, book 00:00:08.707, 490 -> 486
   trade 00:00:08.659  dt=48 ms  Buy 4 @ 0.020600
   book  00:00:08.707            asks 490 -> 486

3) asks 0.020600, book 00:00:20.307, 9 -> 0
   trade 00:00:20.224  dt=83 ms  Buy 9 @ 0.020600
   book  00:00:20.307            asks 9 -> 0

4) bids 0.020590, book 00:00:36.407, 9124 -> 9093
   trade 00:00:36.321  dt=86 ms  Sell 31 @ 0.020590
   book  00:00:36.407            bids 9124 -> 9093

5) asks 0.020600, book 00:00:36.507, 79 -> 0
   trade 00:00:36.461  dt=46 ms  Buy 79 @ 0.020600
   book  00:00:36.507            asks 79 -> 0
```

### Lighter Exact-Batch Examples

`LIGHTER.MONUSDCP` examples from 2026-06-23. Lighter often emits the relevant
book update in the same timestamped packet or within a few milliseconds.

```text
1) asks 0.020110, book 15:32:36.203, 192756.5 -> 192756.4
   trade 15:32:36.203  dt=0.000 ms  Buy 0.1 @ 0.020110
   book  15:32:36.203               asks 192756.5 -> 192756.4

2) bids 0.020140, book 15:34:16.910, 37433.2 -> 22541.6
   trade 15:34:16.908  dt=1.838 ms  Sell 9925.8 @ 0.020140
   trade 15:34:16.908  dt=1.952 ms  Sell 4965.8 @ 0.020140
   book  15:34:16.910               bids 37433.2 -> 22541.6

3) bids 0.020140, book 15:34:38.104, 21676.0 -> 21675.9
   trade 15:34:38.104  dt=0.000 ms  Sell 0.1 @ 0.020140
   book  15:34:38.104               bids 21676.0 -> 21675.9

4) bids 0.020150, book 15:35:45.187, 4961.9 -> 0
   trade 15:35:45.187  dt=0.065 ms  Sell 4961.9 @ 0.020150
   book  15:35:45.187               bids 4961.9 -> 0

5) bids 0.020140, book 15:35:49.295, 4963.9 -> 0
   trade 15:35:49.295  dt=0.143 ms  Sell 4963.9 @ 0.020140
   book  15:35:49.295               bids 4963.9 -> 0
```

## Feed State

`MarketDataEngine` owns one `Feed` per requested instrument. Feeds maintain local
book state and subscriptions. Signals subscribe to book and trade callbacks from
the feed.

This lets SignalDump and strategy replay see the same book state that actors
would see live.

For `BINANCE`, `BYBIT`, `LIGHTER`, and `OKX`, `MarketDataEngine` applies public
trade impact directly to the feed's local book before dispatching the trade
callback. A buy trade reduces the displayed ask quantity at the trade price, and
a sell trade reduces the displayed bid quantity at the trade price, clamping the
level to zero when the printed trade size exhausts it.

When this local correction changes the book, `MarketDataEngine` first dispatches
the trade callback, then dispatches a synthetic book callback so signals
subscribed to book updates can refresh from the cleaned `Feed`. The synthetic
`FeedBookUpdate` has `is_synthetic = true` and `update = None`; consumers that
need source update fields must skip synthetic updates before reading `update`.
SignalDump `BookSampler`s ignore synthetic callbacks, so these callbacks refresh
book-derived signal values without firing book-sampler indicators by themselves.
The next exchange book message remains the next source-of-truth book update.

This behavior is currently disabled for Coinbase and Hyperliquid based on the
timing observations above, and for Kuru and Perpl because their normalized order
updates already carry the book-state changes from the source events.

## Historical Files

Historical readers turn persisted Avro files into normalized packets. Avro
parsing is outside `MarketDataEngine`; profiling at the engine boundary measures
signal and feed work, not file parsing.

See [Replay Vs Live](replay-vs-live.md) and [Run Feed Replay](../guides/run-feed-replay.md).
