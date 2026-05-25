# Rust System Architecture

This document describes the target Rust architecture for running Strategies and DataCapture jobs defined by the JSON formats described in [system-behavior.md](system-behavior.md).

The Rust system is the execution and validation layer. The Python library is a convenience layer for generating JSON specs; Rust must not rely on Python objects or Python-side validation being correct.

## 1. Goals

The Rust system should provide:

- Deterministic startup from JSON Strategy and DataCapture specs.
- A shared valuation engine for live trading, replay, and data capture.
- Low-churn passive quoting and IOC aggression based on the same fair value semantics.
- Strategy-level risk controls, including drawdown-based `ReducePosition` and `Stopped` modes.
- Complete post-trade action and fill records for later analysis.
- Clear separation between exchange-specific adapters and strategy logic.

Non-goals for the first version:

- Cross-strategy portfolio optimization.
- Multi-account netting.
- Distributed execution across multiple machines.
- Dynamic loading of arbitrary user code at runtime.

## 2. Proposed Workspace Layout

The system should be organized as a Rust workspace with small crates that have explicit ownership boundaries.

```text
crates/
  core/
  config/
  feed/
  valuation/
  actors/
  strategy/
  execution/
  data_capture/
  post_trade/
  kuru/
bins/
  strategy-runner/
  data-capture/
```

### `core`

Shared domain types with no exchange, strategy, or persistence dependencies.

Responsibilities:

- `InstrumentId`, `ExchangeId`, `FeedId`, `SignalId`, `ActorId`, `StrategyId`.
- `Side`, `OrderType`, `TimeInForce`, `OrderId`, `ClientOrderId`.
- Price, quantity, notional, basis-point, timestamp, and tick-size types.
- `BookLevel`, `BookSnapshot`, `Trade`, `Bbo`.
- Common error types and validation helpers.

The first implementation should use a fixed-point decimal representation for prices and quantities. Floating point should be avoided in order placement, PnL accounting, and persistence schemas.

### `config`

Serde-facing JSON schema structs and validation.

Responsibilities:

- Parse Strategy JSON.
- Parse DataCapture JSON.
- Validate unique Signal IDs and Actor IDs.
- Validate Signal dependency references.
- Validate required fields by `type`.
- Validate drawdown parameters.
- Validate that referenced Feeds can be constructed.
- Build typed runtime configs from JSON configs.

The JSON field for Signal family is `type`, not `name`.

### `feed`

Feed construction, market data normalization, and local order book maintenance.

Responsibilities:

- Define the `Feed` abstraction.
- Maintain normalized `BuyBook` and `SellBook` state.
- Store book levels ordered from best to worst.
- Store one or more orders per level, using an aggregate order when the venue does not expose order-level detail.
- Convert exchange-specific messages into internal `BookUpdate` and `TradeUpdate` messages.
- Include the event timestamp on every `BookUpdate` and `TradeUpdate`.
- Own subscription lists for book and trade updates.
- Expose read-only book views to Signals, Actors, and post-trade record builders.

### `valuation`

Signal implementations and the dependency graph.

Responsibilities:

- Define the `Signal` trait.
- Register Signal families by `type`.
- Instantiate Signals from JSON.
- Resolve Signal dependencies by ID.
- Build and topologically sort the valuation graph.
- Propagate dirty Signal value and validity updates after Feed events.
- Expose current Signal values and `is_valid`.

### `actors`

Quoter and Aggressor implementations.

Responsibilities:

- Define the `Actor` trait.
- Implement `Quoter`.
- Implement `Aggressor`.
- Convert Strategy state, fair value, inventory, and book state into `OrderIntent`s.
- Avoid direct exchange calls. Actors produce desired actions; execution is handled elsewhere.

### `strategy`

Strategy runtime and risk state.

Responsibilities:

- Own Strategy state: Strategy-relative position, realized quote PnL, starting position, high-water mark, short-exposure limits, and mode.
- Own all Actors for one Strategy.
- Apply PnL monitor transitions.
- Gate Actor output according to `Normal`, `ReducePosition`, and `Stopped`.
- Cancel existing orders when entering `Stopped`.
- Provide the operator control surface for high-water mark reset and manual re-enable.

### `execution`

Order lifecycle management independent of venue specifics.

Responsibilities:

- Accept `OrderIntent`s from the Strategy runtime.
- Produce stable client order IDs.
- Route limit, cancel, and IOC requests to venue adapters.
- Track live order state.
- Match acknowledgements, rejects, cancels, and fills back to Actors.
- Emit execution events for Strategy state updates and post-trade persistence.

### `kuru`

Kuru Exchange adapter crate.

Responsibilities:

- Implement the market data adapter for Kuru instruments.
- Implement the execution venue adapter for Kuru order entry.
- Handle Kuru-specific authentication, signing, connection management, order encoding, and response decoding.
- Normalize all Kuru-specific data into `core`, `feed`, and `execution` types before it reaches Strategy logic.

### `data_capture`

Dataset generation runtime.

Responsibilities:

- Run the same Feed and Signal graph used by Strategy runtime.
- Instantiate `BookSampler`, `TradeSampler`, and `ClockSampler`.
- Write rows when any sampler fires.
- Write Signal columns to HDF5.
- Store enough metadata to map dataset columns back to Signal IDs and configs.

### `post_trade`

Append-only records for analysis.

Responsibilities:

- Define action record and fill record schemas.
- Capture Signal values, book state, Strategy state, and order attributes at decision and fill time.
- Write records to local files or a database sink.
- Keep operational logs separate from analysis records.

## 3. Runtime Modes

The system has two top-level binaries.

### `strategy-runner`

Consumes Strategy JSON and runs live trading.

Startup flow:

```text
Load JSON
Validate config
Instantiate Feeds
Instantiate Signals
Build valuation graph
Instantiate Strategy and Actors
Connect market data
Connect execution venue
Enter event loop
```

Runtime flow:

```text
Market data event
Update Feed book/trades
Propagate Signal changes
Run dependent Actors
Apply Strategy risk gates
Send OrderIntents to OrderManager
Persist action records
Handle execution events
Update balances, position, PnL
Persist fill records
```

### `data-capture`

Consumes DataCapture JSON and writes a dataset.

Startup flow:

```text
Load JSON
Validate config
Instantiate Feeds
Instantiate Signals
Build valuation graph
Instantiate Samplers
Open HDF5 writer
Enter event loop
```

Runtime flow:

```text
Market data or clock event
Update Feed book/trades
Propagate Signal changes
Run Samplers
If any Sampler fires, write one row of Signal values
```

DataCapture does not instantiate Strategies, Actors, execution venues, or PnL monitors.

## 4. JSON Ingestion And Validation

Rust should accept the JSON produced by the Python helper library, but it must validate the spec independently.

Strategy JSON:

```text
actors
signals
starting_position
max_short_position
pnl_monitor_params
```

DataCapture JSON:

```text
samplers
signals
feeds
```

Signal validation rules:

- Each Signal must have an `id`.
- Each Signal must have a `type`.
- Signal IDs must be unique within the spec.
- Dependency references must point to Signal IDs present in the top-level `signals` list.
- The Signal dependency graph must be acyclic.
- Unknown Signal `type` values are startup errors.

Actor validation rules:

- Each Actor must have a unique `id` if IDs are included in generated JSON.
- Each Actor must have a known `type`.
- Each Actor valuation reference must point to a valid Signal ID.
- `quantity`, `max_position`, and `baseline_edge_bps` must be non-negative.
- Quoters require `prop_maintain`; Aggressors must not require it.

Strategy validation rules:

- `starting_position` is optional and defaults to `0`.
- `max_short_position` is optional. If present, it must be non-negative.
- `drawdown_reduce` and `drawdown_shutdown` must be finite, non-negative values.

Rust may optionally recompute deterministic Signal IDs from canonicalized parameters and reject mismatches. This is useful for catching hand-edited JSON errors. If this check is implemented, dependency fields that reference other Signals by ID must be treated as canonical parameter values.

## 5. Core Traits

The exact signatures may change, but the architecture should preserve these boundaries.

```rust
trait Signal {
    fn id(&self) -> &SignalId;
    fn dependencies(&self) -> SignalDependencies;
    fn on_book_update(&mut self, ctx: &SignalContext, event: &FeedBookUpdate) -> SignalUpdate;
    fn on_trade_update(&mut self, ctx: &SignalContext, event: &FeedTradeUpdate) -> SignalUpdate;
    fn on_signal_update(&mut self, ctx: &SignalContext) -> SignalUpdate;
    fn on_signal_valid_update(&mut self, ctx: &SignalContext) -> SignalUpdate;
    fn value(&self) -> SignalValue;
    fn is_valid(&self) -> bool;
}
```

```rust
trait Actor {
    fn id(&self) -> &ActorId;
    fn dependencies(&self) -> ActorDependencies;
    fn on_signal_update(&mut self, ctx: &ActorContext) -> Vec<OrderIntent>;
    fn on_signal_valid_update(&mut self, ctx: &ActorContext) -> Vec<OrderIntent>;
    fn on_order_event(&mut self, ctx: &ActorContext, event: &OrderEvent) -> Vec<OrderIntent>;
}
```

```rust
trait ExecutionVenue {
    fn submit(&mut self, request: SubmitOrderRequest) -> Result<(), ExecutionError>;
    fn cancel(&mut self, request: CancelOrderRequest) -> Result<(), ExecutionError>;
    fn poll(&mut self) -> Vec<OrderEvent>;
}
```

```rust
trait Sampler {
    fn on_book_update(&mut self, event: &FeedBookUpdate) -> bool;
    fn on_trade_update(&mut self, event: &FeedTradeUpdate) -> bool;
    fn on_clock(&mut self, now: Timestamp) -> bool;
}
```

Signals and Actors should receive read-only context objects. They should not mutate shared books, balances, or order state directly.

## 6. Event Loop And Dependency Graph

The initial implementation should use a single deterministic event loop for Strategy logic. Network I/O can run in async tasks, but normalized events should be serialized into one Strategy event queue before they mutate state.

Graph nodes:

- Feeds.
- Signals.
- Actors.

Edges:

- Feed to Signal.
- Signal to Signal.
- Signal to Actor.

On startup, the valuation engine builds a graph from declared dependencies and performs a topological sort across Feeds, Signals, and Actors. Cycles are startup errors.

Per market data event:

1. Update the relevant Feed's `BuyBook` or `SellBook`.
2. Feed callback phase: invoke `on_book_update` or `on_trade_update` on direct Feed Subscribers in topological order.
3. Record dirty Signal value bits and dirty Signal validity bits from Feed callbacks.
4. Signal dependency phase: walk Signals and Actors in topological order once. For each Subscriber, call `on_signal_update` if any Signal dependency value is dirty, then call `on_signal_valid_update` if any Signal dependency validity is dirty.
5. If a Signal mutates its value or validity during either callback, mark the relevant dirty bit immediately so downstream Subscribers later in the same topological walk can be triggered.
6. Clear dirty flags for the completed market-data event.

Each Signal or Actor is visited once during the Signal dependency phase, but may receive both `on_signal_update` and `on_signal_valid_update` during that visit.

## 7. Strategy State And Position Accounting

The Strategy stores Strategy-relative position directly. It does not need to model account base inventory as part of Strategy behavior.

By default:

```text
StrategyPosition = 0
PnL = 0
```

If the Strategy JSON specifies `starting_position`, then the Strategy starts with that position and records the launch fair value as the starting mark.

```text
InitialPositionValue = starting_position * LaunchFairValue
PnL = RealizedQuotePnL + StrategyPosition * FairValue - InitialPositionValue
```

All Actor position logic uses `StrategyPosition`, not raw account balance.

The Strategy may also enforce a Strategy-level `max_short_position`:

```text
ShortExposure = max(0, WorkingOfferQuantity - StrategyPosition)
```

New sell orders must not push `ShortExposure` above `max_short_position`.

State transitions:

- `Normal` allows orders that increase or reduce risk.
- `ReducePosition` allows only orders that reduce absolute position.
- `Stopped` allows no new orders and should cancel live passive orders.

The PnL monitor updates the high-water mark and drawdown after fill, position, or fair value changes.

Drawdown parameters:

- `drawdown_reduce` moves the Strategy to `ReducePosition`.
- `drawdown_shutdown` moves the Strategy to `Stopped`.

Manual operator actions:

- Reset high-water mark.
- Re-enable Strategy from `Stopped`.
- Future: pause and unpause transient error states.

## 8. Actor Execution Flow

Actors produce `OrderIntent`s. They do not submit orders directly.

Example intents:

```text
SubmitLimit
Cancel
SubmitIoc
CancelAllForActor
```

The Strategy runtime receives intents, applies global risk gates, and forwards accepted intents to the OrderManager. Rejected intents should be logged with a reason, but they should not create post-trade action records unless they reached the point where an exchange action was attempted. A price change for an existing passive order should be represented as `Cancel` followed by `SubmitLimit`, not as a separate replace action.

### Quoter

A Quoter maintains passive bid and ask orders.

Flow:

1. Read fair value and `is_valid`.
2. Read Strategy position and state.
3. Compute bid and ask edges from inventory skew.
4. Convert edges to raw prices.
5. Round prices outward to valid ticks.
6. Compare desired orders to existing live orders.
7. Submit, maintain, or cancel according to submit and maintain edges.
8. Emit intents that survive Actor-level checks.

In `ReducePosition`, a long Strategy may only quote asks and a short Strategy may only quote bids. Order quantity must be clipped to avoid overshooting flat unless explicit overfill tolerance is added.

### Aggressor

An Aggressor only sends IOC orders.

Flow:

1. Read fair value and `is_valid`.
2. Read executable book liquidity.
3. Compute required buy and sell edges from inventory skew.
4. Convert required edges to max buy and min sell prices.
5. If asks are cheap enough, emit IOC buy.
6. If bids are rich enough, emit IOC sell.
7. Clip size by available liquidity, configured quantity, and Strategy state.

In `ReducePosition`, an Aggressor can only trade toward flat.

## 9. Execution And Order Lifecycle

The OrderManager owns live order state.

Responsibilities:

- Map Actor intents to venue requests.
- Generate client order IDs that encode Strategy ID, Actor ID, side, and nonce.
- Track pending, live, partially filled, canceled, rejected, and completed orders.
- Correlate exchange order IDs back to client order IDs.
- Apply idempotency rules for duplicate acknowledgements or fills.
- Emit normalized `OrderEvent`s back to Strategy and Actors.

Order events include:

- Accepted.
- Rejected.
- Cancel accepted.
- Cancel rejected.
- Filled.
- Partially filled.
- Expired.

Fills update balances and relative position before the next Actor decision uses Strategy state.

## 10. Data Capture Architecture

DataCapture reuses the same Feed and Signal implementation as live trading. This avoids training on values that differ from the production valuation path.

Samplers decide when to write a row:

- `BookSampler` fires on book updates for an instrument. With `bbo_only = true`, it fires only when best bid or best ask quantity changes.
- `TradeSampler` fires on trades for an instrument, optionally filtered by `min_quantity`.
- `ClockSampler` fires every `interval_ms`.

When any sampler fires, the writer records:

- Timestamp.
- Sampler ID or sampler type.
- Current value of each requested Signal.
- Signal validity flags.
- Optional metadata for source event type and instrument.

The HDF5 file should include metadata containing the full DataCapture JSON spec, Signal column order, software version, and capture start/end timestamps.

## 11. Post-Trade Records

Post-trade records are append-only analysis data, not operational logs.

Action records are written when the system submits or cancels an order. They capture the values visible at action time:

- Strategy ID.
- Actor ID and type.
- Strategy state.
- Action type.
- Order parameters.
- Strategy position.
- Actor fair value and validity.
- Relevant book BBO.
- Signal values for top-level fair value Signals used by the Actor.

Fill records are written when an order fills. They capture the values visible at fill time:

- Strategy ID.
- Actor ID and type.
- Order ID and transaction hash.
- Fill side, price, quantity, and fee.
- Remaining quantity.
- Strategy position after fill.
- Actor fair value and validity.
- Relevant book BBO.
- Fill edge in basis points.

The execution path should produce these records synchronously with the corresponding state transition or enqueue them to a durable writer before acknowledging the event as processed.

## 12. Error Handling

Startup errors should fail fast:

- Invalid JSON.
- Unknown `type`.
- Missing dependency.
- Cyclic dependency graph.
- Invalid drawdown parameters.
- Missing venue credentials for live trading.

Runtime safety rules:

- If an Actor fair value is invalid, that Actor emits no orders.
- If Strategy-level fair value required for PnL is invalid, the Strategy enters `Stopped`.
- If fair value crosses the prevailing bid or ask beyond the configured sanity threshold, the Strategy warns and enters `Stopped`.
- If market data for a required Feed becomes stale, dependent Signals become invalid.
- If execution connectivity is lost, the first version should enter `Stopped` and cancel orders if possible.

Future paused states can distinguish transient infrastructure faults from Strategy shutdowns.

## 13. Testing Strategy

Unit tests:

- JSON parsing and validation.
- Deterministic Signal ID verification.
- Signal dependency resolution and cycle detection.
- Signal update ordering.
- Quoter price and maintain-edge math.
- Aggressor IOC threshold math.
- Position clipping in `ReducePosition`.
- PnL high-water mark and drawdown transitions.

Integration tests:

- Python-generated Strategy JSON loads in Rust.
- Python-generated DataCapture JSON loads in Rust.
- Simulated book updates produce expected Signal values.
- Simulated Quoter produces expected submit/cancel intents.
- Simulated Aggressor produces expected IOC intents.
- Simulated fills update balances, position, PnL, and post-trade records.
- DataCapture writes expected rows and Signal column metadata.

Replay tests:

- Feed recorded market data through the same valuation graph used in live mode.
- Compare generated action and fill records against golden outputs.

## 14. Open Decisions

These should be decided before implementing the first live runner:

- Fixed-point decimal type and precision.
- HDF5 crate and dataset schema.
- Async runtime choice.
- Post-trade storage sink for first version: JSONL, Parquet, SQLite, or Postgres.
- Exact Kuru market data and execution adapter APIs.
- Whether Rust startup should reject Signal IDs whose deterministic hash does not match parameters.
- Whether Strategy-level PnL uses one designated fair value Signal or per-Actor fair values with an aggregation policy.
