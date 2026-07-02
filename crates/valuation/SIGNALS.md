# Valuation Signals

## Table of Contents

- [Price-Centered Signals](#price-centered-signals)
- [Attribute Signals](#attribute-signals)
- [Counter Signals](#counter-signals)
- [Building Blocks](#building-blocks)
- [Expression Syntax](#expression-syntax)
- [Feed Subscriptions And Dependencies](#feed-subscriptions-and-dependencies)
- [Impulse Signals](#impulse-signals)

This crate builds and runs signal graphs from `SignalConfig` entries. Every
signal config has an `id` and a `type`; the parameters below are the additional
fields used by each signal type.

Python signal wrappers live in `src/algo_trading/signals`. They compute
deterministic signal ids as:

```text
{SignalType}:{first_16_hex_chars_of_sha256(sorted_json_params)}
```

Nested signal parameters are represented by the nested signal id when computing
the hash and when serializing the Rust config.

## Price-Centered Signals

| Type | Parameters | Valid values | Behavior |
| --- | --- | --- | --- |
| `Midpoint` | `instrument` | | Subscribes to book updates for `instrument` and emits `(best_bid_price + best_ask_price) / 2`. Invalid if either side is missing or the book is crossed. |
| `PriceForSize` | `instrument`, `target_qty`, `metric`, `invalid_if_out_of_size` | `target_qty` must be positive; `metric`: `bid`, `ask`, `mean`; defaults to `mean`; `invalid_if_out_of_size` defaults to `true` | Subscribes to book updates for `instrument`. `bid` walks aggregate bid depth and emits the average fill price to sell `target_qty`; `ask` walks aggregate ask depth and emits the average fill price to buy `target_qty`; `mean` emits the average of those two VWAP prices. Invalid when the required side lacks enough displayed quantity and `invalid_if_out_of_size=true`; otherwise the outermost available level on each non-empty side is treated as having all remaining size. |
| `PriceForNotional` | `instrument`, `target_notional`, `metric`, `invalid_if_out_of_size` | `target_notional` must be positive; `metric`: `bid`, `ask`, `mean`; defaults to `mean`; `invalid_if_out_of_size` defaults to `true` | Subscribes to book updates for `instrument`. `bid` walks aggregate bid depth by cumulative `price * quantity` and emits the average fill price for a sale receiving `target_notional`; `ask` walks aggregate ask depth and emits the average fill price for a purchase spending `target_notional`; `mean` emits the average of those two VWAP prices. Invalid when the required side lacks enough displayed notional and `invalid_if_out_of_size=true`; otherwise the outermost available level on each non-empty side is treated as having all remaining notional. |
| `PriceForRestingQuantity` | `instrument`, `metric`, `levels` | `metric`: `bid`, `ask`, `mean`; defaults to `mean`; `levels` must be positive and defaults to `1` | Subscribes to book updates for `instrument`. `ask` sums quantity resting on the inside `levels` bids, then walks ask depth and emits the average fill price to buy that quantity. `bid` sums quantity resting on the inside `levels` asks, then walks bid depth and emits the average fill price to sell that quantity. `mean` emits the average of those two prices. Invalid when the resting side has fewer than `levels` levels or the opposite side lacks enough displayed depth. |

## Attribute Signals

| Type | Parameters | Valid values | Behavior |
| --- | --- | --- | --- |
| `BookField` | `instrument`, `side`, `field`, `level` | `side`: `bid`, `ask`; `field`: `price`, `quantity`; `level`: zero-based aggregate book level | Subscribes to book updates for `instrument` and emits the selected aggregate book field. Invalid if the requested level is missing. |
| `BlockchainAttr` | `instrument`, `attr` | `attr`: `BlockNumber`, `TransactionIndex`, `LogIndex`, `TransactionHash` | Subscribes to book updates for `instrument` and emits the selected blockchain attribute carried by the feed. `TransactionHash` emits text; the other attributes emit integers. Invalid if the feed does not currently have that attribute. `LogIndex` is the index of the log within the block. |
| `TradeAttrImpulse` | `instrument`, `attr` | `attr`: `side`, `price`, `quantity`, `signed_quantity` | Subscribes to trade updates for `instrument`. `side` emits `+1` for buys and `-1` for sells; `signed_quantity` emits side sign times trade size. Starts valid at `0.0`, then resets to `0.0` during after-packet cleanup after downstream consumers can observe the trade value. |

## Counter Signals

| Type | Parameters | Valid values | Behavior |
| --- | --- | --- | --- |
| `MarketDataCounter` | `instrument`, `mode` | `mode`: `packets`, `updates` | Subscribes to book and trade updates for `instrument` and emits a cumulative integer count. `updates` increments on every subscribed source book update or trade callback. `packets` increments once per market-data packet that contains at least one subscribed source book update or trade callback; this uses after-packet cleanup to reset its per-packet flag. Synthetic book callbacks are ignored. Starts valid at `0`. |

## Building Blocks

| Type | Parameters | Valid values | Behavior |
| --- | --- | --- | --- |
| `Constant` | `value` | numeric | Always emits `value`, starts valid, and has no dependencies or feed subscriptions. |
| `TimeClock` | `interval_seconds` | positive numeric | Starts valid at `0.0`. Emits `1.0` when the runtime receives a time-clock event on the configured interval grid, then resets to `0.0` during time-clock cleanup. Useful as an EMA clock for fixed-time sampling. |
| `Cond` | `condition`, `signal_if_true`, `signal_if_false` | parameters are signal ids | Emits `signal_if_true` when `condition != 0.0`, otherwise emits `signal_if_false`. Valid only when `condition` and the selected branch are valid. |
| `Accumulator` | `input_signal`, `snap_signal`, `reset_signal` | parameters are signal ids; `reset_signal` may be omitted or `null` | Maintains a rolling numeric value starting at `0.0`. During the pre-reset end-of-packet phase, a nonzero `reset_signal` resets to `0.0`; otherwise, a nonzero `snap_signal` adds `input_signal`. Invalid if a required dependency is invalid or non-numeric. |
| `Hold` | `input_signal`, `update_signal` | parameters are signal ids; `update_signal` must be numeric to trigger | Holds the most recent valid `input_signal` value observed when `update_signal` is valid, finite, and nonzero. Starts invalid. Keeps the prior held value when `update_signal` is zero or invalid, and becomes invalid if a triggered update occurs while `input_signal` is invalid. |
| `Expression` | `expression`, `signals` | `signals` is an ordered list of signal ids | Evaluates `expression` using `s0`, `s1`, ... as variables for the listed signals. Valid only when every referenced signal needed for evaluation is valid. |
| `EMA` | `input`, `clock`, `length` | parameters are signal ids | Updates only when `clock` is valid and nonzero. Uses `length = max(length, 2.0)` and `alpha = 2.0 / (length + 1.0)`. The first valid clocked input initializes the EMA. Later updates emit `alpha * input + (1.0 - alpha) * previous`. |
| `WeightedEMA` | `input`, `weight`, `clock`, `length` | parameters are signal ids; `weight` must be non-negative when sampled | Updates only when `clock` is valid and nonzero. Maintains decayed `input * weight` and decayed `weight` using the same EMA alpha as `EMA`, then emits their ratio. Useful for size-weighted recent trade price, e.g. `input=trade_price`, `weight=trade_quantity`. |
| `VolumeClockedEMA` | `input`, `weight`, `half_life` | parameters are signal ids; `weight` must be non-negative and `half_life` must be positive when sampled | Updates only when `weight` is valid, finite, and positive. Uses `alpha = 1.0 - 2.0^(-weight / half_life)`, then emits `alpha * input + (1.0 - alpha) * previous`. `half_life` is measured in the same units as `weight`, so a single large update has the same effect as many same-price smaller updates with the same total volume. |
| `LinearCombination` | `weights`, `signals` | `weights` and `signals` must have the same length | Emits `sum(weights[i] * signals[i])`. Invalid if any dependency is invalid. |

## Expression Syntax

`Expression` supports:

- variables: `s0`, `s1`, `s2`, ...
- numeric literals
- parentheses
- arithmetic: `+`, `-`, `*`, `/`
- unary negation: `-x`
- unary logical negation: `!x`
- comparisons: `>`, `>=`, `<`, `<=`, `==`, `!=`
- functions:
  - `min(x, ...)`: minimum of one or more values.
  - `max(x, ...)`: maximum of one or more values.
  - `exp(x)`: `e^x`.
  - `abs(x)`: absolute value.
  - `clamp(x, lo, hi)`: `x` bounded to `[lo, hi]`. If `lo > hi` or any
    argument is `NaN`, the result is `NaN`.
  - `ln(x)`: natural logarithm.
  - `sqrt(x)`: square root.
  - `pow(x, y)`: `x^y`.
  - `sign(x)`: `-1.0` for negative values, `0.0` for zero, `1.0` for positive
    values, and `NaN` for `NaN`.
  - `if(condition, true_value, false_value)`: emits `true_value` when
    `condition != 0.0`, otherwise emits `false_value`.

Comparisons emit `1.0` for true and `0.0` for false. Unary `!` emits `1.0`
when its input is `0.0`, otherwise `0.0`.

`if(...)` evaluates only the selected branch after evaluating the condition. An
invalid signal in the unselected branch does not make the expression invalid.

## Feed Subscriptions And Dependencies

Signals that read directly from market data explicitly subscribe to a feed:

- book-update subscribers: `PriceForSize`, `PriceForNotional`,
  `PriceForRestingQuantity`, `Midpoint`, `BookField`, `BlockchainAttr`,
  `MarketDataCounter`
- trade-update subscribers: `TradeAttrImpulse`,
  `TradePacketAccumulatorImpulse`, `MarketDataCounter`

Signals that depend on other signals declare signal dependencies:

- `Cond`
- `Accumulator`
- `Hold`
- `Expression`
- `EMA`
- `WeightedEMA`
- `VolumeClockedEMA`
- `LinearCombination`

The runtime invokes feed callbacks and dependency callbacks in topological
order. After-packet cleanup callbacks also run in topological order, then
downstream signals are recomputed for any signal changed during cleanup. The
full market-update, end-of-packet, and after-packet callback order is documented
in [Packet Lifecycle](../../docs/concepts/packet-lifecycle.md).

## Impulse Signals

An impulse signal has a value that is meaningful only within the market data
packet that produced it. It typically sets a nonzero value from a feed callback,
lets downstream signals, actors, or capture logic observe it, then resets itself
in `on_after_packet` before the next packet.

`TradeAttrImpulse` and `TradePacketAccumulatorImpulse` are the current impulse
signals.
