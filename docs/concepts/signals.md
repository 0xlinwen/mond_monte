# Signals

Status: describes current signal behavior.

## Table of Contents

- [Python Construction](#python-construction)
- [Price And Depth Signals](#price-and-depth-signals)
- [Trade And Metadata Signals](#trade-and-metadata-signals)
- [Composition Signals](#composition-signals)
- [Validity](#validity)
- [Impulses](#impulses)

Signals are deterministic values computed from market data or other signals.
They are the core feature layer used by SignalDump, replay, and live actors.

The detailed signal reference lives in
[Valuation Signals](../../crates/valuation/SIGNALS.md). Python wrappers live in
the package under `src/algo_trading/signals/`.

## Python Construction

Signals are ordinary Python objects until they are serialized into a Strategy or
DataCapture spec. Nested Signals serialize as deterministic ID references, while
the top-level spec includes the full Signal definitions.

```python
from algo_trading.signals import (
    BookField,
    Expression,
    LinearCombination,
    Midpoint,
    PriceForSize,
)

depth_price = PriceForSize(
    instrument="COINBASE.MONUSD",
    target_qty=10_000,
    metric="mean",
)
okx_midpoint = Midpoint("OKX.MONUSDT")

fair_value = LinearCombination(
    weights=[0.8, 0.2],
    signals=[depth_price, okx_midpoint],
)

kuru_spread_bps = Expression(
    expression="10000 * (s0 - s1) / s1",
    signals=[
        BookField("KURU.MONUSDC", side="ask", field="price"),
        BookField("KURU.MONUSDC", side="bid", field="price"),
    ],
)
```

## Price And Depth Signals

- `Midpoint`: best bid/ask midpoint.
- `PriceForSize`: average fill price for a target base quantity.
- `PriceForNotional`: average fill price for a target quote notional.
- `BookField`: price or quantity at a zero-indexed aggregate book level.

## Trade And Metadata Signals

- `TradeAttrImpulse`: trade `side`, `price`, `quantity`, or
  `signed_quantity`.
- `TradePacketAccumulatorImpulse`: packet-local trade `count`, `quantity`,
  `signed_quantity`, or `average_price`.
- `BlockchainAttr`: chain metadata such as block number, transaction index,
  log index, and transaction hash.
- `MarketDataCounter`: cumulative packet or update count.

## Composition Signals

- `Constant`: fixed numeric value.
- `Accumulator`: rolling sum that snapshots an input at the pre-reset
  end-of-packet boundary when a snap signal is nonzero.
- `Hold`: stores the latest input value observed when an update signal is
  nonzero, for example last trade price from trade price and quantity impulses.
- `Expression`: arithmetic expression over inputs. Supports numeric literals,
  `s0`, `s1`, ... variables, arithmetic and comparison operators, scalar
  functions such as `min`, `max`, `abs`, `clamp`, `ln`, `sqrt`, `pow`, and
  lazy `if(condition, true_value, false_value)` branching.
- `LinearCombination`: weighted sum.
- `Cond`: branch by condition.
- `EMA`: exponentially weighted moving average updated by a clock signal.

## Validity

Signals carry a value and a validity flag. Invalid signals are not safe to use
for capture columns or actor decisions. Examples:

- a book field is invalid when the requested level is missing.
- fixed-notional depth can be invalid when displayed depth is insufficient.
- a composed signal is invalid when a required dependency is invalid.

## Impulses

`TradeAttrImpulse` and `TradePacketAccumulatorImpulse` are impulse signals. They
update during a packet, let downstream consumers observe the packet value, then
reset during after-packet cleanup after the pre-reset end-of-packet phase.

Signals that need packet-final impulse values, such as `Accumulator`, use the
pre-reset end-of-packet phase. SignalDump `EOPSignalSampler` rows and Strategy
Actor `on_end_of_packet_signal_changed` decisions observe this phase before
after-packet impulse cleanup.
