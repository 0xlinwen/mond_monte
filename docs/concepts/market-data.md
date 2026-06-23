# Market Data

Audience: quant researchers, strategy engineers, and data operators.

Status: current behavior plus architectural intent.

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

## Feed State

`MarketDataEngine` owns one `Feed` per requested instrument. Feeds maintain local
book state and subscriptions. Signals subscribe to book and trade callbacks from
the feed.

This lets SignalDump and strategy replay see the same book state that actors
would see live.

## Historical Files

Historical readers turn persisted Avro files into normalized packets. Avro
parsing is outside `MarketDataEngine`; profiling at the engine boundary measures
signal and feed work, not file parsing.

See [Replay Vs Live](replay-vs-live.md) and [Run Feed Replay](../guides/run-feed-replay.md).
