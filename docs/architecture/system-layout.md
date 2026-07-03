# Overall System Layout

Status: describes current process layout plus planned production fanout.

## Table of Contents

- [1. Process Layout](#1-process-layout)
- [2. Shared Market Data Contract](#2-shared-market-data-contract)
  - [Shared Signal Infrastructure](#shared-signal-infrastructure)
- [3. Market Data Publisher](#3-market-data-publisher)
- [4. Market Data Backfill Writer](#4-market-data-backfill-writer)
- [5. Strategy Runner](#5-strategy-runner)
  - [Live Mode](#live-mode)
  - [Historical Mode](#historical-mode)
- [6. Signal Dump Mode](#6-signal-dump-mode)
- [7. Data Flow By Mode](#7-data-flow-by-mode)
- [8. Ownership Boundaries](#8-ownership-boundaries)
- [9. Implementation Status](#9-implementation-status)

This document describes the target process layout for the trading system. The
current codebase covers the shared market-data engine, Strategy Runner pieces,
historical strategy simulation, Signal Dump Mode over normalized historical
files, Kuru and Perpl market-data backfill writers, and standalone live archive
writer binaries for several CEX feeds. The full Market Data Publisher fanout
process is still a planned production addition.

For the target production deployment model, including live feed fanout, archiver
durability, strategy subscription lifecycle, and historical server data movement,
see [Live Deployment Design](live-deployment-design.md).

The target production system has four major process families:

1. Market Data Publisher
2. Market Data Backfill Writer
3. Strategy Runner
4. Signal Dump Mode

The important architectural rule is that live market data capture, historical
backpopulation, live strategy execution, historical strategy simulation, and
signal research all share the same normalized market-data representation and
event-loop ordering. Signal Dump Mode reads historical market-data files through
the replay parser; it is not a live market data consumer.

## 1. Process Layout

Live and historical market data enter the system through different writers, but
both writers produce historical files that replay through the same normalized
market-data packet path.

```text
                    +-------------------------------+
                    | live exchange market data     |
                    | endpoints                     |
                    +---------------+---------------+
                                    |
                                    v
                    +-------------------------------+
                    | Market Data Publisher         |
                    +---------------+---------------+
                                    |
                  +-----------------+-----------------+
                  |                                   |
                  v                                   v
       +----------------------+        +------------------------------+
       | live market data bus |        | historical market-data files |
       +----------+-----------+        +------------------------------+
                  |
                  v
       +----------------------+
       | Strategy Runner      |
       | live mode            |
       +----------------------+

                    +-------------------------------+
                    | exchange historical market    |
                    | data endpoints                |
                    +---------------+---------------+
                                    |
                                    v
                    +-------------------------------+
                    | Market Data Backfill Writer   |
                    +---------------+---------------+
                                    |
                                    v
                    +-------------------------------+
                    | historical market-data files  |
                    +-------------------------------+
```

Historical Strategy Runner mode and Signal Dump Mode consume historical
market-data files without awareness of which writer produced them.

```text
                    +-------------------------------+
                    | historical market-data files  |
                    |                               |
                    | produced by either:           |
                    | - Market Data Publisher       |
                    | - Market Data Backfill Writer |
                    +---------------+---------------+
                                    |
                  +-----------------+-----------------+
                  |                                   |
                  v                                   v
       +----------------------+        +----------------------+
       | Strategy Runner      |        | Signal Dump Mode     |
       | historical mode      |        +----------+-----------+
       +----------+-----------+                   |
                  |                               v
                  v                    +----------------------+
       +----------------------+        | sampled Signal       |
       | Exchange Simulator   |        | dataset              |
       +----------+-----------+        +----------------------+
                  |
                  v
       +----------------------+
       | post-trade records   |
       | and research outputs |
       +----------------------+
```

The Market Data Publisher is the only process that should connect directly to live market data endpoints in production. Strategy Runner processes consume normalized updates from the publisher. This allows several strategies, possibly on different hosts, to consume the same market stream without each strategy owning a separate exchange market data connection.

Live market data has two target outputs: historical files for future replay, and
Strategy Runner live mode through the live market data bus. Signal Dump Mode
does not consume live market data directly.

Backfilled historical data follows the same replay contract. The Market Data
Backfill Writer writes old exchange data into historical files that the replay
layer restores into the same normalized packet structs used for live capture.
Historical Strategy Runner mode and Signal Dump Mode then read those files
instead of consuming the live bus. They should not branch on whether a file was
produced by live capture or historical backfill.

Current implementation note: `market_data_archive` has standalone live archive
writer binaries for Binance, Bybit, Coinbase, Hyperliquid, Lighter, and OKX.
They cover the publisher persistence path for those feeds, but they are not yet
the full production Market Data Publisher because they do not provide
centralized fanout to live Strategy Runner processes.

## 2. Shared Market Data Contract

All market data sources should normalize into the same event model before they reach strategy-layer consumers.

The shared event stream should include:

- Book snapshots.
- Book deltas.
- Trades.
- Exchange event timestamps.
- Local receive timestamps when available.
- Exchange sequence numbers or comparable ordering metadata when available.
- Exchange, instrument, feed, and source identifiers.
- Enough source metadata to debug gaps, reconnects, and schema changes.

The normalized live stream has two outputs:

- The live publish path, used by Strategy Runner processes.
- The append-only persistence path, used for future replay and research.

The persisted format should be append-only and segmentable by exchange,
instrument, feed, and time. Live-captured files and historically backpopulated
files must be interchangeable after parsing into normalized replay packets.

Historical Strategy Runner mode and Signal Dump Mode consume historical files
through the shared replay parser, not a writer-specific API. They may surface
provenance metadata for auditing and debugging, but their runtime behavior
should not depend on whether the file came from the Market Data Publisher or the
Market Data Backfill Writer.

### Shared Signal Infrastructure

Strategy running and Signal Dump Mode use the same Signal infrastructure. Signal configs define a dependency graph, and the runtime maintains topologically sorted orderings for callback and recomputation work.

When a Feed update or upstream Signal update changes the graph, dependent Signals are updated by walking the relevant topologically sorted order. This ensures that a Signal which depends on another Signal observes the dependency's current value, both in Strategy Runner mode and in Signal Dump Mode.

Downstream processing starts at a normalized packet boundary. Historical files
are read by `HistoricalMarketDataReader` and sequenced by `HistoricalReplayRun`;
live streams use an equivalent live adapter outside the strategy engine. Both
paths produce `MarketDataPacket` values.

`VenueEventLoop` is the shared boundary between packet sources and terminal
consumers. It orders market-data packets against scheduled `TimeClock` ticks and
caller-defined timer clocks. `MarketDataEngine` then applies those packets or
clock ticks to persistent Feeds and runs the same topologically sorted Signal
graph.

```mermaid
flowchart TD
    LiveBus[live market data bus] --> LiveReader[Live reader or adapter]
    Files[historical market-data files] --> HistoricalReader[HistoricalMarketDataReader]
    HistoricalReader --> Replay[HistoricalReplayRun]
    LiveReader --> Packet[MarketDataPacket]
    Replay --> Packet
    Packet --> Loop[VenueEventLoop]
    Loop --> Engine[MarketDataEngine]
    Engine --> Feeds[Persistent Feeds]
    Engine --> Signals[Topologically sorted Signals]
    Signals --> Strategy[Strategy Runner terminal subscriber]
    Signals --> Dump[Signal Dump terminal subscriber]
```

## 3. Market Data Publisher

The Market Data Publisher is a long-running production process. It listens to one or more exchange-specific live market data endpoints and turns those messages into normalized market data events.

Responsibilities:

- Connect to exchange-specific live market data endpoints, such as websocket depth streams, trade streams, and REST snapshots required for startup or resync.
- Normalize exchange-specific messages into internal book and trade events.
- Maintain enough local feed state to validate incremental updates and produce coherent book state.
- Detect gaps, stale feeds, sequence errors, malformed messages, and reconnect boundaries.
- Store normalized events on disk for future replay.
- Publish normalized updates to live Strategy Runner processes.
- Expose operational health, including connection state, last event time, last receive time, and persistence lag.

The publisher should not contain strategy-specific logic. It does not compute fair value, quote decisions, order intents, or risk state. Its job is to capture the market accurately once and fan out the same stream to any number of strategy processes.

The live publish transport is an implementation detail. It may be a local IPC channel, TCP service, pub/sub system, or another transport. The contract that matters is ordered delivery of normalized market data updates per exchange, instrument, and feed.

## 4. Market Data Backfill Writer

The Market Data Backfill Writer is an offline or batch tool for backpopulating
old market data where historical sources are available. It calls
exchange-specific historical data sources and writes the results into files that
the same replay layer can consume. The current backfill crate contains Kuru and
Perpl backfill entrypoints plus market-data file finalization tooling.

Responsibilities:

- Fetch historical books, book deltas, trades, or other supported market data
  from exchange-specific historical sources.
- Convert exchange-specific historical responses into the same normalized event model as the live publisher.
- Write files into the same directory and segment schema used by live capture.
- Preserve exchange timestamps and ordering metadata.
- Mark data provenance so users can distinguish live-captured data from backpopulated data when auditing datasets.
- Support resumable backfills over large time ranges.
- Validate output enough that replay can fail early on missing intervals, duplicate segments, or inconsistent ordering.

The Market Data Backfill Writer should not produce a second replay-only format.
Backpopulated data is useful precisely because historical runs and live-captured
replay runs enter the same normalized replay path.

## 5. Strategy Runner

The Strategy Runner owns strategy execution. It consumes normalized market data, updates Feed and Signal state, asks Actors what orders they want, and routes those orders through either a live exchange adapter or a historical exchange simulator.

The same Strategy Runner should support two modes:

- Live mode.
- Historical mode.

### Live Mode

In live mode, the Strategy Runner consumes updates from the Market Data Publisher.

Responsibilities:

- Subscribe to the required exchange, instrument, and feed streams from the live market data bus.
- Package live updates as `MarketDataPacket`s and run them through
  `VenueEventLoop::process_live_packet`.
- Maintain local Feed state from normalized publisher updates.
- Recompute Signals through the shared topologically sorted Signal dependency graph as their dependencies become dirty.
- Advance configured `TimeClock` signals through the same event-loop scheduling
  rules as replay.
- Run Strategy Actors against the latest Feed, Signal, position, and risk state.
- Convert Actor output into order intents.
- Send live order placement and cancellation requests through the configured exchange execution adapter.
- Track order acknowledgements, rejects, cancels, and fills.
- Update Strategy position, PnL, drawdown state, and risk mode.
- Write post-trade action and fill records for later analysis.

Live Strategy Runner processes should not independently connect to exchange live market data endpoints. They should depend on the publisher so that market capture, persistence, and fanout are centralized.

### Historical Mode

In historical mode, the Strategy Runner reads historical market-data files
instead of subscribing to the live market data bus. The historical file reader
preserves the order persisted within each feed's Avro files. When a run needs
multiple feeds, `HistoricalReplayRun` merges those per-feed streams by the
timestamp of each stream head, using the configured feed order to break ties,
without reordering packets within one feed.

Responsibilities:

- Replay persisted market data deterministically across the configured feed set.
- Run replay packets through the same `VenueEventLoop` used by live runtime and
  Signal Dump Mode.
- Maintain the same Feed and topologically sorted Signal graph used in live mode.
- Run the same Strategy Actors used in live mode.
- Route order requests to an Exchange Simulator instead of a live exchange adapter.
- Produce action, fill, and Strategy state records for backtest analysis.

The Exchange Simulator models the behavior that a live exchange would have applied to the Strategy's orders.

Simulator responsibilities:

- Add accepted limit orders to the simulated book.
- Process cancel requests.
- Assign fills when historical market data crosses or trades through simulated orders.
- Apply time-in-force behavior for IOC orders.
- Emit acknowledgements, rejects, cancels, and fills through the same execution-event interface used by live adapters.
- Make assumptions explicit when the historical data is not rich enough to determine exact queue position or partial-fill behavior.

Historical mode should be deterministic for a fixed input dataset, Strategy config, simulator config, and software version.

## 6. Signal Dump Mode

Signal Dump Mode is used for strategy research. It runs Signals over historical market data and records their values at specified sampling points. It is a historical run mode, not a Strategy Runner mode: it uses the same historical reader and replay sequencing boundary as historical strategy replay, but its terminal consumer is DataCapture rather than Strategy/Actors.

Signal Dump Mode uses part of the strategy-layer infrastructure:

- Feed construction and update application.
- Signal definitions.
- Signal dependency resolution.
- Topologically sorted Signal callback and recomputation orderings.
- Signal recomputation by walking those orderings after Feed or upstream Signal updates.
- Sampling configuration.

It does not invoke the Strategy or Actor components. It does not produce order intents, send orders, simulate orders, update Strategy position, or produce fills.

Samplers are Feed subscribers. The DataCapture process depends on its configured Signals and runs as a terminal subscriber after the Signal graph has settled for each packet. If one of its Samplers fires for that packet, it records a row using the current Signal values.

Responsibilities:

- Read historical market-data files through the shared historical reader/replay path.
- Run packets and clock ticks through the shared `VenueEventLoop`.
- Run the same Feed and Signal implementations used by Strategy execution.
- Maintain the same kind of topologically sorted Signal dependency graph used by Strategy Runner.
- Capture configured Signal values at configured sampler events.
- Support samplers based on book updates, trades, clock intervals, or other explicit triggers.
- Write datasets with enough metadata to map columns back to Signal IDs, Signal configs, instruments, feeds, and time ranges.

Signal Dump Mode is implemented already. It is part of the strategy layer in the sense that it uses strategy-layer Feed and Signal infrastructure, but it is not a Strategy Runner mode.

## 7. Data Flow By Mode

Live trading:

```text
exchange live endpoints
  -> Market Data Publisher
  -> live market data bus
  -> Strategy Runner
  -> live exchange execution adapter
  -> exchange order entry
```

Live capture for later replay:

```text
exchange live endpoints
  -> Market Data Publisher
  -> historical market-data files
```

Historical backpopulation:

```text
exchange historical endpoints
  -> Market Data Backfill Writer
  -> historical market-data files
```

Live capture for Binance, Bybit, Coinbase, Hyperliquid, Lighter, and OKX
currently uses standalone archive writer binaries. In the target production
layout, those persistence responsibilities move behind the Market Data
Publisher.

Historical simulation:

```text
historical market-data files
  -> HistoricalMarketDataReader
  -> HistoricalReplayRun
  -> VenueEventLoop
  -> Strategy Runner historical mode
  -> Exchange Simulator
  -> post-trade records and research outputs
```

Signal research:

```text
historical market-data files
  -> HistoricalMarketDataReader
  -> HistoricalReplayRun
  -> VenueEventLoop
  -> Signal Dump Mode
  -> Feed and Signal graph
  -> sampled Signal dataset
```

## 8. Ownership Boundaries

Market data capture:

- Owns exchange market data connections.
- Owns normalization and persistence of market data.
- Does not own Strategy state or order execution.

Historical data writing:

- Owns exchange historical data fetching.
- Owns conversion into the canonical persisted market data format.
- Does not own replay, simulation, Strategy logic, or research sampling.

Strategy running:

- Owns Strategy state, Actors, risk transitions, and order intent generation.
- Owns a `MarketDataEngine`, which owns Feed state and Signal state for the run.
- Uses `VenueEventLoop` for packet and clock ordering.
- Owns live execution routing in live mode.
- Owns simulation routing in historical mode.
- Does not own live market data capture in production.

Signal dumping:

- Owns historical Signal sampling.
- Reads historical market-data files.
- Uses `VenueEventLoop` for packet, `TimeClock`, and sampler-clock ordering.
- Uses `MarketDataEngine` Feed and Signal infrastructure.
- Does not own Actors, Strategy state, order execution, or exchange simulation.

Exchange adapters:

- Keep exchange-specific request, response, signing, transport, and schema logic out of generic Strategy code.
- Normalize market data into the shared market data contract.
- Normalize order events into the shared execution contract.

## 9. Implementation Status

Current code covers the shared market-data engine, Strategy Runner pieces,
Signal Dump Mode, historical strategy simulation, Kuru/Perpl historical
backpopulation, and live archive capture for several CEX feeds:

- Strategy definitions and behavior.
- Feed and Signal abstractions.
- Actor-driven order intent generation.
- Execution boundaries and order management.
- `VenueEventLoop` shared by Signal Dump Mode, historical strategy simulation,
  and live runtime packet processing.
- Kuru-specific market data and execution adapter boundaries.
- Kuru and Perpl market-data backfill writers for historical files.
- Binance, Bybit, Coinbase, Hyperliquid, Lighter, and OKX live archive writer
  binaries.
- `HistoricalMarketDataReader` and `HistoricalReplayRun` used by Signal Dump Mode, historical strategy replay tests, and feed replay diagnostics.
- CSV Signal Dump output over normalized replay packets.
- `strategy_simulation_replay` wired to `algo-mm-simulator` for historical
  strategy simulation and action/fill CSV output.
- Post-trade record models and in-memory/JSONL sinks.
- Python-side Strategy and Signal Dump spec helpers.

Planned additions:

- A Market Data Publisher process for live capture, persistence, and fanout.
- Historical backpopulation support for additional exchanges beyond Kuru and
  Perpl where source data exists.
- HDF5 output for production-scale Signal Dump datasets.
- Production deployment of live Strategy Runner processes behind the centralized
  publisher fanout.
