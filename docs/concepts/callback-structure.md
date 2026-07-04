# Callback Structure

The runtime is callback-driven. Market-data packets enter the engine, feeds are
updated, Signals run in dependency order, mode-specific consumers observe the
results, and packet-tail cleanup resets impulse state.

The important callback phases are:

- market-update callbacks for book and trade updates.
- pre-reset end-of-packet callbacks for packet-final Signal values.
- after-packet cleanup callbacks for transient or impulse state.
- synthetic clock callbacks from `VenueEventLoop`, used by SignalDump,
  historical simulation, and live runtime when signal `TimeClock`s or sampler
  clocks fire between market-data packets.

See [Packet Lifecycle](../architecture/packet-lifecycle.md) for the detailed order
of operations.

## Valuation Layer

The valuation layer contains Feeds and Signals. `VenueEventLoop` orders packets
and clock ticks before mode-specific handlers call into `MarketDataEngine` and
the valuation dependency graph.

## Feeds

A Feed is associated with a single exchange-instrument tuple, such as
`(Coinbase, MON/USD)`.

A Feed has:

- A `BuyBook`.
- A `SellBook`.
- One or more book update subscription lists.
- One or more trade update subscription lists.

`BuyBook` and `SellBook` are properties of the Feed and can be consulted at any
time, not only while handling a market-data callback.

Each book consists of price levels ordered from best to worst:

- `BuyBook` levels are ordered from highest bid to lowest bid.
- `SellBook` levels are ordered from lowest offer to highest offer.

Each level may contain multiple orders. If the upstream source does not expose
order granularity, the level contains one aggregate order with the full level
size.

When new market data arrives, `MarketDataEngine` applies the normalized packet
to the relevant Feed. The Feed stores the current book and its subscription
lists; `MarketDataEngine` and `ValuationRuntime` orchestrate callback dispatch
after the Feed has been updated. If the update is a single level or
order-granularity book change, subscribed Signals receive `on_book_update` with
a `BookUpdate` message:

```text
BookUpdate = {
    timestamp,
    side,
    price,
    qty_before,
    qty_after,
    level   # optional: zero-indexed rank of price on `side` at the
            # time of the update; populated by parsers that publish
            # per-level deltas (e.g. Coinbase l2update).
}
```

When a venue publishes a snapshot or incremental update that touches multiple
aggregate levels, for example a Coinbase `l2update` row, the engine applies the
whole batch to the Feed and subscribed Signals receive
`on_multi_level_book_update` once. The event carries the final Feed view plus
the vector of touched `BookUpdate`s. Snapshot events also use this callback and
carry an empty update vector. Built-in book Signals such as `Midpoint`,
`PriceForSize`, and `PriceForNotional` recompute once from the final Feed state
instead of once per changed level.

If the update includes trade changes, subscribed Signals receive
`on_trade_update` with a `TradeUpdate` message:

```text
TradeUpdate = {
    timestamp,
    side,
    price,
    size
}
```

The update message describes the incremental change. Subscribers that need the
full current book should read the Feed's `BuyBook` or `SellBook`.

Feed subscriber lists are derived from Signal dependency declarations and are
walked in topological order according to the dependency graph described below.

## Signals And Subscribers

A Subscriber can subscribe to zero or more Feeds and zero or more Signals.

When a Subscriber is constructed, it declares the Feeds and Signals it depends
on. For each Feed dependency, it subscribes to book updates, trade updates, or
both. For each Signal dependency, it subscribes to notifications when that
Signal changes.

The primary kinds of Subscribers are:

- Signals.
- Actors.
- DataCapture processes.

A Signal is a Subscriber that outputs a single value and an `is_valid` boolean.
The value is only safe to consume when `is_valid = true`. A Signal may also
maintain internal state. A Signal has its own subscription list containing
Subscribers that depend on it.

Humans write code for new Signal types and add those definitions to this repo.
Each Signal definition lives in a separate file. Signal families are registered
by name.

Each Signal takes a JSON parameter set that controls its behavior. Example
Signal parameters include `instrument`, `num_levels`, and `ema_length`. When a
Signal initializes, it reads its JSON parameter set and makes the appropriate
Feed or Signal subscriptions.

`PriceForSize` is a Signal that estimates the average fill price available for
a particular base size. For a given `target_qty`, `metric="bid"` walks bid
depth and returns the VWAP for selling that size, `metric="ask"` walks ask
depth and returns the VWAP for buying that size, and `metric="mean"` returns
the average of those two VWAP prices. `mean` is the default. It is valid only
when the selected metric has enough displayed depth to satisfy `target_qty`.

Every Signal has an `id` specified in JSON. The ID takes this form:

```text
SignalName:<deterministic_identifier>
```

In the Python helper library, the deterministic identifier is generated from a
hash of the Signal's parameters after recursively converting them to a sorted
JSON representation. Constructing the same Signal twice with the same
parameters must produce the same ID, even if the parameter dictionary was
written in a different key order. Changing any parameter should produce a
different ID.

When one Signal depends on another Signal, it refers to the dependency by the
dependency Signal's `id`. Nested Signal objects in Python are therefore
serialized as ID references in JSON. The referenced Signal definitions must
also appear in the top-level `signals` list of the Strategy or DataCapture
spec.

A Subscriber may implement:

```text
on_book_update
on_multi_level_book_update
on_trade_update
on_signal_update
on_signal_valid_update
```

The base Subscriber implementation is a no-op for each method. Specific Signals
and Actors override only the callbacks they need.

Signals and Actors are treated the same for Signal notifications. If either
kind of Subscriber depends on a Signal, it can receive `on_signal_update` when
that Signal's value changes and `on_signal_valid_update` when that Signal's
`is_valid` state changes.

## Event Loop And Dependency Graph

During initialization, each Subscriber declares its dependencies. The system
uses those declarations to build a dependency graph and topologically sort
subscribers.

This ordering ensures that upstream Signals update before downstream
Subscribers that depend on them. Each Subscriber is visited once during the
Signal dependency update phase, but it may receive both `on_signal_update` and
`on_signal_valid_update` during that visit.

Signals maintain separate dirty state for value changes and validity changes.
If a Signal's value changes, its value dirty bit is set to true. If a Signal's
`is_valid` boolean changes, its validity dirty bit is set to true.

Actors are terminal Strategy subscribers, not members of the `ValuationRuntime`
Signal graph. After market-data Signal propagation, `StrategyEngine` snapshots
fair values and calls Actors whose valuation Signals changed. Those Actors may
emit order intents, which are then gated by Strategy mode and risk constraints.

Live and historical modes share the downstream packet path through
`MarketDataEngine`. Historical mode uses `HistoricalMarketDataReader` to read
per-instrument Avro streams and `HistoricalReplayRun` to merge configured feed
streams without reordering packets inside a feed. Live mode should use an
equivalent live reader or adapter outside `MarketDataEngine`.

The detailed callback sequence for market updates, end-of-packet observation,
and after-packet impulse cleanup lives in
[Packet Lifecycle](../architecture/packet-lifecycle.md).
That page also describes where Strategy Actors and DataCapture are called.

```mermaid
flowchart TD
    Live[Live exchange packet source] --> LiveReader[Live reader or adapter]
    Historical[Historical normalized files] --> HistoricalReader[HistoricalMarketDataReader]
    HistoricalReader --> Replay[HistoricalReplayRun]
    LiveReader --> Packet[MarketDataPacket]
    Replay --> Packet
    Packet --> Engine[MarketDataEngine]
    Engine --> Feed[Feed update]
    Feed --> Signals[Signals in topological order]
    Signals --> Actors[Strategy Actors]
    Signals --> Capture[DataCapture terminal subscriber]
```
