# Crate Layout

This workspace is organized around dependency direction: small domain crates at
the bottom, venue and market-data integrations at the edge, and runtime assembly
at the top.

## Dependency Shape

```text
core, config, feed
  -> valuation, actors, execution, post_trade
  -> strategy
  -> venues, market_data
  -> runtime
```

Crates should generally depend "down" this stack. Lower-level crates should stay
free of live venue APIs, process wiring, file formats, and binary concerns.

## Domain Crates

### `core`

Shared identifiers and primitive trading types: instruments, strategies, sides,
order types, timestamps, book events, and trade events. This crate should stay
small and dependency-light.

### `config`

JSON-facing configuration types and validation. Runtime configuration is exposed
as `RuntimeConfig`; venue settings are typed as `VenueConfig` variants such as
`VenueConfig::Kuru(KuruVenueConfig)`.

### `feed`

Normalized live book/feed state. It owns local book levels, order-level book
state, book updates, trade updates, and blockchain attributes attached to feed
events.

### `valuation`

Signal runtime and signal implementations. Despite the crate name, this is the
home for computed market signals, signal dependency management, signal
registries, and signal profiling.

### `actors`

Strategy actors that turn signal context and book context into order intents.
Current actors include passive quoting and IOC aggression.

### `execution`

Venue-agnostic order management. It defines submit/cancel requests, normalized
order events, the `ExecutionVenue` trait, and the order manager that tracks
open and completed orders.

### `post_trade`

Post-trade record models and sinks. It records strategy decisions, submitted
actions, fills, BBO context, signal snapshots, and JSONL output.

## Orchestration Crates

### `strategy`

The strategy engine and runner. This crate wires valuation, actors, execution,
market-data updates, risk gates, order events, and post-trade records into the
venue-agnostic strategy loop.

### `runtime`

Live/runtime assembly. It turns `RuntimeConfig` into a configured strategy
runner, venue adapter, feed, and post-trade sink. The operator-facing binary
currently lives here as `algo_mm_bot`.

## Integration Crates

### `venues`

Live venue adapters. Venue modules translate between external exchange APIs and
the workspace's normalized execution/feed traits and types. Kuru currently lives
at `venues::kuru`; future Perpl, Hyperliquid, or other live trading adapters
should fit beside it.

### `market_data`

Historical and live market-data capture/replay tooling. This crate owns exchange
writers, Avro schemas and files, replay readers, signal-dump tooling, and
market-data binaries. Chain/RPC writers for venues such as Kuru and Perpl belong
here when they are about persisted market data rather than live order execution.

## Boundary Rules

- Keep `core`, `feed`, and `execution` venue-agnostic.
- Put live exchange protocol adapters in `venues`.
- Put persisted market-data formats, backfills, and replay readers in
  `market_data`.
- Put strategy decision logic in `actors` and `strategy`, not in `runtime`.
- Put process assembly, config-to-runtime wiring, and operator binaries in
  `runtime`.
- Avoid adding new top-level venue-specific crates; add venue modules under
  `venues` or `market_data` depending on whether the code is for trading or data
  capture/replay.
