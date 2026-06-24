# Signals

Audience: quant researchers and strategy engineers.

Status: current behavior.

Signals are deterministic values computed from market data or other signals.
They are the core feature layer used by SignalDump, replay, and live actors.

The detailed signal reference lives in
[Valuation Signals](../../crates/valuation/SIGNALS.md). Python wrappers live in
`src/signals.py`.

## Price And Depth Signals

- `Midpoint`: best bid/ask midpoint.
- `PriceForSize`: average fill price for a target base quantity.
- `PriceForNotional`: average fill price for a target quote notional.
- `BookField`: price or quantity at a zero-indexed aggregate book level.

## Trade And Metadata Signals

- `TradeAttrImpulse`: trade `side`, `price`, `quantity`, or
  `signed_quantity`.
- `BlockchainAttr`: chain metadata such as block number, transaction index,
  log index, and transaction hash.
- `MarketDataCounter`: cumulative packet or update count.

## Composition Signals

- `Constant`: fixed numeric value.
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

`TradeAttrImpulse` is an impulse signal. It updates during a trade packet, lets
downstream consumers observe the value, then resets at end of packet. Use this
when a trade should create a one-packet feature.
