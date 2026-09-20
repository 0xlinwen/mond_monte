# Market Update Types

## Table of Contents

- [Design Goals](#design-goals)
- [Common Roots](#common-roots)
- [Full Planned Hierarchy](#full-planned-hierarchy)
- [Shared Abstract Types](#shared-abstract-types)
  - [`SnapshotMarketUpdate`](#snapshotmarketupdate)
  - [`LevelMarketUpdate`](#levelmarketupdate)
  - [`TradeUpdate`](#tradeupdate)
  - [`OrderMarketUpdate`](#ordermarketupdate)
  - [`TradeOrderUpdate`](#tradeorderupdate)
- [Exchange Leaves](#exchange-leaves)
  - [Coinbase](#coinbase)
  - [Binance](#binance)
  - [Bybit](#bybit)
  - [OKX](#okx)
  - [Hyperliquid](#hyperliquid)
  - [Kuru](#kuru)
  - [Perpl](#perpl)
- [Replay Mapping Notes](#replay-mapping-notes)
- [Open Design Decisions](#open-design-decisions)
  - [Rust Representation](#rust-representation)

This document sketches the planned hierarchy for normalized market updates. It
is a design target, not a description of the current `MarketDataUpdate` enum.
The goal is to group shared behavior while preserving exchange-specific source
fields that are useful for replay, debugging, research captures, and audit.

## Design Goals

- Keep common behavior high in the tree: level book updates, public trades,
  order-book mutations, and snapshots should each have shared APIs.
- Keep source fields on concrete leaves: exchange ids, sequence numbers,
  trade ids, chain metadata, account ids, and raw decimal values should not be
  thrown away during normalization.
- Keep all source fields typed. The runtime update model should not use a
  generic `source_attrs` map; if a source field is preserved, it should be an
  explicit field on `MarketUpdate` or the concrete leaf type.
- Preserve source provenance: every update should expose the source event or
  message type that produced it, even when several source events normalize into
  the same leaf class.
- Make source semantics explicit: trade side is not consistent across venues.
  Some feeds report taker/aggressor side, some report maker/resting side.
- Keep replay packets as the atomic ordering boundary. A websocket message or
  chain transaction may produce several `MarketUpdate` objects in the same
  packet.

## Common Roots

```text
MarketUpdate
  timestamp_ns
  instrument
  source_exchange
  source_event_type
  source_received_timestamp_ns?
  writer_sequence?
  source_sequence?
  source_message_id?

  BookMarketUpdate
    SnapshotMarketUpdate
    LevelMarketUpdate
    OrderMarketUpdate

  TradeUpdate
```

`MarketUpdate` should hold source metadata that is common across many venues.
`source_event_type` should identify the original source event or message, such
as `OrderCreated`, `FlipOrderCreated`, `L2Update`, `Trade`, `Bbo`, or
`OrderPlaced`. Exchange-specific metadata remains on concrete leaf classes as
explicit typed fields.

`BookMarketUpdate` is any update that can affect the current book state.
`TradeUpdate` is any trade print or fill-like event that should be visible to
trade subscribers. Some order-book events, such as Kuru and Perpl maker fills,
should also expose a trade projection.

## Full Planned Hierarchy

```text
MarketUpdate
  BookMarketUpdate
    SnapshotMarketUpdate
      LevelSnapshotMarketUpdate
        CoinbaseSnapshotUpdate
        BinanceSnapshotUpdate
        BybitSnapshotUpdate
        OkxSnapshotUpdate
        HyperliquidL2BookSnapshotUpdate
      OrderBookSnapshotMarketUpdate
        KuruOrderBookSnapshotUpdate
        PerplOrderBookSnapshotUpdate

    LevelMarketUpdate
      LevelChangeMarketUpdate
        CoinbaseLevelUpdate
        BinanceLevelUpdate
        BybitLevelUpdate
        OkxLevelUpdate
      TopOfBookMarketUpdate
        HyperliquidBboUpdate

    OrderMarketUpdate
      AddOrderUpdate
        KuruAddOrderUpdate
        PerplOrderPlacedUpdate
      ChangeOrderUpdate
        PerplOrderChangedUpdate
      CancelOrderUpdate
        KuruCancelOrderUpdate
        PerplOrderCancelledUpdate
        PerplOrderCancelledByAuthorityUpdate
        PerplClearingOrderUpdate
      TradeOrderUpdate
        KuruTradeOrderUpdate
        PerplMakerOrderFilledUpdate
      OrderLifecycleUpdate
        PerplOrderRequestUpdate
        PerplOrderPostFailedUpdate
        PerplUnableToCancelOrderUpdate
        PerplMakerOrderSettlementFailedUpdate

  TradeUpdate
    PublicTradeUpdate
      CoinbaseTradeUpdate
      BinanceTradeUpdate
      BybitTradeUpdate
      OkxTradeUpdate
      HyperliquidTradeUpdate
    AccountTradeUpdate
      PerplTakerOrderFilledUpdate
```

The hierarchy intentionally distinguishes aggregate level feeds from
order-level feeds:

- CEX books and Hyperliquid public books expose aggregate price levels.
- Kuru and Perpl expose enough order-level information to preserve order ids
  and owner/account metadata.

## Shared Abstract Types

### `SnapshotMarketUpdate`

Represents a full book image at a timestamp.

Common fields:

- `bids`
- `asks`
- `last_source_position?`

Subtypes:

- `LevelSnapshotMarketUpdate`: aggregate levels with price and quantity.
- `OrderBookSnapshotMarketUpdate`: order-level rows with order id, owner or
  account, price, and quantity.

### `LevelMarketUpdate`

Represents one aggregate price-level change. Source rows that contain a list of
changes should be expanded into several `LevelMarketUpdate` objects inside one
packet.

Common fields:

- `side`
- `price`
- `quantity_after`
- `level?`

In Rust, the shared `BookUpdate` type represents this level-only mutation. It
must not carry order ids, per-order remaining quantity, or previous order
location. Those fields belong to order-level updates.

`TopOfBookMarketUpdate` is separate because Hyperliquid `bbo` updates publish
only best bid and/or best ask, not arbitrary level changes.

### `TradeUpdate`

Represents trade information that should reach trade subscribers.

Common fields:

- `side`
- `price`
- `size`
- `trade_id?`
- `side_semantics`: `aggressor`, `maker`, or `venue_specific`

`TradeOrderUpdate` leaves are also trade updates. They should be one source
object with both maker/resting-side fields and taker/aggressor-side fields, not
a paired order update plus synthetic trade update.

### `OrderMarketUpdate`

Represents order-level book mutations.

Common fields:

- `order_id`
- `book_update`: the level mutation caused by this order mutation
- `side?`
- `price?`
- `quantity_after?`
- `previous_order_side?`
- `previous_order_price?`
- `owner_or_account?`
- `chain_attrs?`

In Rust, the shared `OrderBookUpdate` type wraps the underlying level
`BookUpdate` and adds `order_id`, `order_qty_after`, and previous order
location. Kuru and Perpl leaves carry `OrderBookUpdate`; CEX aggregate
`LevelUpdate` leaves do not.

`OrderLifecycleUpdate` covers source events that matter for audit or order
state reconstruction but do not directly mutate the public book. Initial
runtime work should not route these through strategy consumers; keep them for
capture/audit tooling until a concrete consumer exists.

### `TradeOrderUpdate`

Represents a fill that both mutates an order-level book and carries trade
information.

Common fields:

- Maker/resting side: `order_id`, `maker?`, `maker_account?`,
  `resting_side`, `price`, `quantity_before?`, `quantity_after?`
- Taker/aggressor side: `taker?`, `taker_account?`, `taker_side?`,
  `filled_quantity`
- Shared trade fields: `notional?`, `fee?`, `side_semantics`

There should be only one update object for these events. Book consumers apply
the maker/resting mutation; trade consumers consume the same object as a trade.

## Exchange Leaves

### Coinbase

Source schema: `coinbase_market_event.avsc`

Leaves:

- `CoinbaseSnapshotUpdate`
  - Aggregate `bids` and `asks`.
  - Source fields: `sequenceNumber`, optional `sourceSequence`, `productId`.
- `CoinbaseLevelUpdate`
  - One `changes[]` entry from an `L2Update` row.
  - Fields: `side`, `price`, `size`.
  - `size` is aggregate quantity after the update; zero removes the level.
- `CoinbaseTradeUpdate`
  - Fields: `side`, `price`, `size`, `tradeId`.
  - Side semantics: maker side per Coinbase documentation and current capture
    spec.

### Binance

Source schema: `binance_market_event.avsc`

Leaves:

- `BinanceSnapshotUpdate`
  - Aggregate `bids` and `asks`.
  - Source fields: `category`, `symbol`, `sequenceNumber`, optional
    `sourceSequence`.
- `BinanceLevelUpdate`
  - One `changes[]` entry from a depth row.
  - Fields: `side`, `price`, `size`.
  - `size` is aggregate quantity after the update.
- `BinanceTradeUpdate`
  - Fields: `side`, `price`, `size`, `tradeId`, `buyerIsMaker`.
  - Side semantics: aggressor side inferred from `buyerIsMaker`.

### Bybit

Source schema: `bybit_market_event.avsc`

Leaves:

- `BybitSnapshotUpdate`
  - Aggregate `bids` and `asks`.
  - Source fields: `category`, `symbol`, `sequenceNumber`, optional
    `sourceSequence`, optional `updateId`.
- `BybitLevelUpdate`
  - One `changes[]` entry from an orderbook delta.
  - Fields: `side`, `price`, `size`.
  - `size` is aggregate quantity after the update.
- `BybitTradeUpdate`
  - Fields: `side`, `price`, `size`, `tradeId`.
  - Extra fields: optional `tickDirection`, optional `blockTrade`, optional
    `rpi`.
  - Side semantics: taker side.

### OKX

Source schema: `okx_market_event.avsc`

Leaves:

- `OkxSnapshotUpdate`
  - Aggregate `bids` and `asks`.
  - Source fields: `category`, `instId`, normalized `symbol`,
    `sequenceNumber`, optional `sourceSequence`.
- `OkxLevelUpdate`
  - One `changes[]` entry from a books row.
  - Fields: `side`, `price`, `size`.
  - `size` is aggregate quantity after the update.
- `OkxTradeUpdate`
  - Fields: `side`, `price`, `size`, `tradeId`.
  - Extra fields: optional `count`.
  - Side semantics: aggressor side.

### Hyperliquid

Source schema: `hyperliquid_market_event.avsc`

Leaves:

- `HyperliquidL2BookSnapshotUpdate`
  - Aggregate `bids` and `asks`.
  - Level fields: `price`, `size`, `numOrders`.
  - Source fields: `sequenceNumber`.
- `HyperliquidBboUpdate`
  - Optional `bid` and optional `ask`.
  - Level fields: `price`, `size`, `numOrders`.
  - This is a top-of-book correction, not a full snapshot.
- `HyperliquidTradeUpdate`
  - Fields: `side`, `price`, `size`, `hash`, `tradeId`, `users`.
  - Side semantics: aggressor side inferred from Hyperliquid `B`/`A` code.

### Kuru

Source schemas:

- `kuru_market_event.avsc`
- `kuru_orderbook_snapshot.avsc`

Common on-chain fields:

- `blockNumber`
- `transactionIndex`
- `logIndex`
- `transactionHash`

Leaves:

- `KuruOrderBookSnapshotUpdate`
  - Order-level `bids` and `asks`.
  - Order fields: `orderId`, `owner`, `priceRaw`, `price`, `sizeRaw`, `size`.
  - Snapshot metadata: optional `lastBlockNumber`, optional
    `lastTransactionHash`, optional `lastLogIndex`.
- `KuruAddOrderUpdate`
  - From `OrderCreated`, `FlipOrderCreated`, or `FlippedOrderCreated`.
  - `source_event_type`: one of `OrderCreated`, `FlipOrderCreated`,
    `FlippedOrderCreated`.
  - Planned writer behavior: normalize all three source events into the same
    Avro `OrderCreated` branch while preserving both `source_event_type` and
    the flip-pair fields. `OrderCreated` rows that are not from a flip event
    should set `flippedId`, `flippedPriceRaw`, and `flippedPrice` to zero.
  - Fields: `orderId`, `owner`, `side`, `priceRaw`, `price`, `sizeRaw`,
    `size`, `flippedId`, `flippedPriceRaw`, `flippedPrice`.
- `KuruCancelOrderUpdate`
  - From `OrderCanceled`.
  - Fields: `orderId`, `owner`, `side`, `priceRaw`, `price`, `sizeRaw`,
    `size`.
- `KuruTradeOrderUpdate`
  - From `Trade`.
  - Fields: `orderId`, maker/resting `side`, taker/aggressor side, `maker`,
    `taker`, `priceRaw`, `price`, `filledSizeRaw`, `filledSize`,
    `remainingSizeRaw`, `remainingSize`, `notional`.
  - Current Avro does not store `txOrigin`; if needed, the Kuru writer schema
    must be extended before this hierarchy can expose it.
  - Planned behavior: one `TradeOrderUpdate` object mutates the maker/resting
    order and is also consumed directly by trade-subscribing signals.

#### Removal of stale Kuru orders

Before applying an incoming trade or order creation, the Kuru parser removes
resting orders that conflict with the event price:

| Incoming event | Resting orders removed |
| --- | --- |
| Trade at price P | All bids above P and all offers below P, regardless of trade side |
| New offer at price P | All bids above P |
| New bid at price P | All offers below P |

The comparisons are strict. Orders at P remain unless the incoming event itself
changes or removes them. All orders at each affected price are removed. The rule
also applies to `FlipOrderCreated` and `FlippedOrderCreated`. A cancellation does
not trigger this rule; a later cancellation for an already removed order has no
further effect on the normalized book.

For example, a trade or new offer at 100 removes resting bids at 101 and 102,
but keeps bids at 100 and below. A trade or new bid at 100 removes resting offers
at 98 and 99, but keeps offers at 100 and above.

Replay and live normalization emit one generic `LevelUpdate` per inferred
removal, using `ChangeOrderUpdate::BookUpdate` with `order_qty_after = 0` and the
updated level quantity. These updates precede the incoming event and use its
timestamp and available blockchain attributes. Live publication sends them as
`OrderBookDelta` updates. They do not create synthetic trades or Kuru
`OrderCanceled` events.

The writer applies the same rule to the order state used for new snapshots and
checkpoints, so those snapshots do not restore the removed orders. Raw archived
events remain unchanged.

This rule limits the effect of missing events, such as a lost cancellation. It
does not recover those events or prove that an archive is complete. A stale order
can remain until a later trade or order creation crosses its price. Existing
archive snapshots and stored hourly statistics are not changed automatically;
statistics must be regenerated with the updated parser.

The regression capture in `tests/test_kuru_stale_orders_capture.py` covers
KURU.MONUSDC on August 6, 2026, from 13:20 to 13:29 UTC. After this change, its
420 rows contain no crossed books, compared with 149 crossed rows before the
change. Timestamps and all 225 trade records are unchanged.

### Perpl

Source schemas:

- `perpl_order_event.avsc`
- `perpl_snapshot.avsc`

Common on-chain fields:

- `blockNumber`
- `transactionIndex`
- `logIndex`
- `transactionHash`
- `marketId`
- `symbol`

Leaves:

- `PerplOrderBookSnapshotUpdate`
  - Order-level `bids` and `asks`.
  - Order fields: `orderId`, `accountId`, `orderType`, `priceRaw`, `price`,
    `lotRaw`, `lot`, optional `expiryBlock`, `queueSequence`,
    `lastBlockNumber`, `lastLogIndex`.
- `PerplOrderRequestUpdate`
  - From `OrderRequest`.
  - Fields: `accountId`, `orderDescId`, `orderId`, `orderType`, optional
    `side`, `priceRaw`, `price`, `lotRaw`, `lot`, optional `expiryBlock`,
    `postOnly`, `fillOrKill`, `immediateOrCancel`, `maxMatches`,
    `leverageHdths`, optional `lastExecutionBlock`, `amountCNSRaw`,
    `maxNegPnlCollatBPS`, `gasLeft`.
- `PerplOrderPlacedUpdate`
  - From `OrderPlaced`.
  - Fields: `orderId`, `accountId`, `side`, `priceRaw`, `price`, `lotRaw`,
    `lot`, `lockedBalanceCNSRaw`, `amountCNSRaw`, `balanceCNSRaw`.
- `PerplOrderChangedUpdate`
  - From `OrderChanged`.
  - Fields: `orderId`, `accountId`, `side`, `priceRaw`, `price`, `lotRaw`,
    `lot`, optional `expiryBlock`, `lockedBalanceCNSRaw`, `balanceCNSRaw`.
- `PerplOrderCancelledUpdate`
  - From `OrderCancelled`.
  - Fields: `orderId`, `accountId`, `lockedBalanceCNSRaw`, `amountCNSRaw`,
    `balanceCNSRaw`.
- `PerplOrderCancelledByAuthorityUpdate`
  - Fields: `authority`, `accountId`, `orderId`, `lockedBalanceCNSRaw`.
- `PerplMakerOrderFilledUpdate`
  - Fields: maker `accountId`, `orderId`, maker/resting side, taker/aggressor
    side, `priceRaw`, `price`, `filledLotRaw`, `filledLot`, `feeCNSRaw`,
    `lockedBalanceCNSRaw`, `amountCNSRaw`, `balanceCNSRaw`, optional
    `remainingLotRaw`.
  - Planned behavior: one `TradeOrderUpdate` object mutates the maker/resting
    order and is also consumed directly by trade-subscribing signals.
- `PerplTakerOrderFilledUpdate`
  - Fields: `entryPriceRaw`, `collateralPriceRaw`, `pnlPriceRaw`,
    `filledLotRaw`, `filledLot`, `feeCNSRaw`, `amountCNSRaw`,
    `balanceCNSRaw`.
  - This is a trade/fill event but not a public book mutation.
- `PerplClearingOrderUpdate`
  - Fields: `reason`, `accountId`, `orderId`, optional `remainingLotRaw`,
    `lockedBalanceCNSRaw`.
  - Planned behavior: remove or reduce the resting order when it affects the
    active public book.
- `PerplOrderPostFailedUpdate`
  - Fields: `reason`, `orderId`, `accountId`.
- `PerplUnableToCancelOrderUpdate`
  - Fields: `orderId`, `accountId`.
- `PerplMakerOrderSettlementFailedUpdate`
  - Fields: `accountId`, `orderId`, `orderType`, `priceRaw`, `lotRaw`,
    `reason`.

## Replay Mapping Notes

- Existing CEX `L2Update` Avro rows contain an array of changes. The planned
  runtime hierarchy should represent each change as one `LevelMarketUpdate`
  while keeping packet boundaries aligned to the original source timestamp.
- `source_event_type` should preserve the original event or message type even
  when a normalized leaf groups several source variants, such as
  `KuruAddOrderUpdate` grouping `OrderCreated`, `FlipOrderCreated`, and
  `FlippedOrderCreated`.
- Kuru and Perpl trade-like order events should remain one `TradeOrderUpdate`
  object that carries both maker/resting and taker/aggressor information.
- Hyperliquid `Bbo` should remain a `TopOfBookMarketUpdate`. Replay may apply
  it by rewriting the local aggregate book, but the source type should not be
  mislabeled as a full snapshot.
- On-chain updates should retain chain attrs at the `MarketUpdate` level and
  order/fill-specific fields on the concrete leaf.
- Do not use generic source-attribute maps in the runtime model. Promote any
  preserved source data into typed fields before it is exposed to replay,
  signals, samplers, actors, or capture.

## Open Design Decisions

- Whether Rust should model this with enums, traits, or structs plus typed
  `source` payloads. Rust does not have class inheritance, so the hierarchy is
  conceptual.

### Rust Representation

The conceptual hierarchy above can be represented a few ways in Rust:

- A single large `MarketUpdate` enum with one variant per leaf type, such as
  `KuruAddOrder(KuruAddOrderUpdate)` or
  `BinanceLevel(BinanceLevelUpdate)`.
  - Good: fully typed, fast, exhaustively matched, straightforward to keep out
    of stringly typed code.
  - Bad: consumers that only care about shared behavior must match many leaf
    variants unless helper methods are added.
- Traits such as `BookMarketUpdate`, `TradeLikeUpdate`, or
  `OrderMarketUpdate`.
  - Good: expresses shared behavior directly. `TradeOrderUpdate` can implement
    both book-mutation and trade-consumer APIs.
  - Bad: boxed trait objects add complexity, downcasting is awkward, and
    serialization/deserialization still usually needs concrete enums.
- Structs with a common typed header plus grouped typed payload enums, for
  example `MarketUpdate { header, payload }` where `payload` is a
  `MarketUpdatePayload`.
  - Good: common metadata lives once, leaf fields stay typed, and broad
    consumers can match at the group level before drilling into a leaf.
  - Bad: needs careful grouping so dual-role objects like `TradeOrderUpdate`
    are not forced into either "book only" or "trade only" buckets.

Recommended default: use concrete typed leaf structs plus enums for storage and
wire/replay boundaries, then implement small traits or helper methods for
shared behavior. Avoid `dyn` trait objects in the hot path unless there is a
measured reason to pay for that flexibility.

For Kuru, that could look like this sketch:

```rust
pub struct MarketUpdate {
    pub header: MarketUpdateHeader,
    pub payload: MarketUpdatePayload,
}

pub struct MarketUpdateHeader {
    pub timestamp_ns: Timestamp,
    pub instrument: InstrumentId,
    pub source_exchange: SourceExchange,
    pub source_event_type: SourceEventType,
    pub source_received_timestamp_ns: Option<Timestamp>,
    pub writer_sequence: Option<u64>,
    pub source_sequence: Option<u64>,
    pub source_message_id: Option<SourceMessageId>,
}

pub enum SourceEventType {
    Kuru(KuruSourceEventType),
    // Binance(...), Coinbase(...), etc.
}

pub enum KuruSourceEventType {
    OrderBookSnapshot,
    OrderCreated,
    FlipOrderCreated,
    FlippedOrderCreated,
    OrderCanceled,
    Trade,
}

pub enum MarketUpdatePayload {
    Snapshot(SnapshotUpdate),
    Level(LevelUpdate),
    Order(OrderUpdate),
    TradeOrder(TradeOrderUpdate),
    PublicTrade(PublicTradeUpdate),
    AccountTrade(AccountTradeUpdate),
    OrderLifecycle(OrderLifecycleUpdate),
}

pub enum SnapshotUpdate {
    Kuru(KuruOrderBookSnapshotUpdate),
    // Other snapshot leaves.
}

pub enum OrderUpdate {
    Add(AddOrderUpdate),
    Cancel(CancelOrderUpdate),
    Change(ChangeOrderUpdate),
}

pub enum AddOrderUpdate {
    Kuru(KuruAddOrderUpdate),
    // Other add-order leaves.
}

pub enum CancelOrderUpdate {
    Kuru(KuruCancelOrderUpdate),
    // Other cancel-order leaves.
}

pub enum TradeOrderUpdate {
    Kuru(KuruTradeOrderUpdate),
    // Other trade-order leaves.
}

pub struct BookUpdate {
    pub timestamp: Timestamp,
    pub side: Side,
    pub price: Price,
    pub qty_before: Quantity,
    pub qty_after: Quantity,
    pub level: Option<usize>,
    pub blockchain_attrs: Option<BlockchainAttrs>,
}

pub struct OrderBookUpdate {
    pub book_update: BookUpdate,
    pub order_id: OrderId,
    pub order_qty_after: Quantity,
    pub previous_order_side: Option<Side>,
    pub previous_order_price: Option<Price>,
}

pub struct KuruAddOrderUpdate {
    pub order_book_update: OrderBookUpdate,
    pub order_id: u64,
    pub owner: Address20,
    pub side: Side,
    pub price_raw: u64,
    pub price: Price,
    pub size_raw: Uint96,
    pub size: Quantity,
    pub flipped_id: u64,
    pub flipped_price_raw: u64,
    pub flipped_price: Price,
}

pub struct KuruTradeOrderUpdate {
    pub order_book_update: OrderBookUpdate,
    pub trade_update: TradeUpdate,
    pub order_id: u64,
    pub maker: Address20,
    pub taker: Address20,
    pub maker_side: Side,
    pub taker_side: Side,
    pub price_raw: Uint256,
    pub price: Price,
    pub filled_size_raw: Uint96,
    pub filled_size: Quantity,
    pub remaining_size_raw: Uint96,
    pub remaining_size: Quantity,
    pub notional: Notional,
}
```

Broad consumers should use helper methods rather than matching every leaf:

```rust
impl MarketUpdate {
    pub fn book_mutation(&self) -> Option<BookMutationView<'_>> {
        match &self.payload {
            MarketUpdatePayload::Order(order) => order.book_mutation(),
            MarketUpdatePayload::TradeOrder(fill) => Some(fill.book_mutation()),
            _ => None,
        }
    }

    pub fn trade(&self) -> Option<TradeView<'_>> {
        match &self.payload {
            MarketUpdatePayload::PublicTrade(trade) => Some(trade.trade()),
            MarketUpdatePayload::AccountTrade(trade) => Some(trade.trade()),
            MarketUpdatePayload::TradeOrder(fill) => Some(fill.trade()),
            _ => None,
        }
    }
}
```

With this shape, Kuru add/cancel/trade-order fields are concrete and typed,
`source_event_type` preserves contract provenance, and `KuruTradeOrderUpdate`
is one object that both book and trade consumers can view. Plain CEX
`LevelUpdate` leaves expose only `BookUpdate`; they do not carry placeholder
order fields.
