# Actors

## Table of Contents

- [Overview](#overview)
- [Fair Value](#fair-value)
- [Quoter](#quoter)
  - [Submit Versus Maintain Edges](#submit-versus-maintain-edges)
- [Aggressor](#aggressor)
- [Inventory And Risk](#inventory-and-risk)

Actors turn signal-derived fair value into orders.

## Overview

A Strategy may have multiple Actors. An Actor is an execution component that
reads shared Strategy-level state and decides whether to place orders.

Each Actor reads:

- Strategy position.
- Strategy state.
- Fair value and fair value validity.
- PnL and drawdown state.
- Valuation-layer health.

There are two kinds of Actors:

- A `Quoter` sends limit orders, typically passive.
- An `Aggressor` sends IOC orders.

All Actors share the same Strategy position. If one Actor buys or sells and
changes `strategy_position`, every other Actor reacts to the new position. For
example, a fill from one Quoter changes the skew used by all other Quoters and
Aggressors.

Quoters and Aggressors differ in how they express desired trades:

- Quoters place resting passive orders and therefore need submit, cancel, and
  maintain logic.
- Aggressors place immediate-or-cancel orders and therefore have no concept of
  maintaining an existing order.

## Fair Value

Fair value is the strategy estimate of the exchange rate between base and quote:

```text
fair_value = quote amount / 1 base
```

Fair value may come from:

- a manual constant for tests.
- a midpoint signal.
- a fitted model over SignalDump features.
- a cross-venue blend.

The fair value signal must also be valid. If fair value is invalid, actors should
not place orders.

Python helpers can construct the same Signal graph used by strategy configs:

```python
from algo_trading.signals import LinearCombination, Midpoint, PriceForSize

coinbase_depth = PriceForSize(
    instrument="COINBASE.MONUSD",
    target_qty=10_000,
    metric="mean",
)
okx_midpoint = Midpoint(instrument="OKX.MONUSDT")

fair_value = LinearCombination(
    weights=[0.8, 0.2],
    signals=[coinbase_depth, okx_midpoint],
)
```

## Quoter

`Quoter` places passive limit orders around fair value. It uses edge and
inventory controls to decide when to submit, maintain, or cancel orders.

Use a quoter when you want to earn spread and provide liquidity.

Multiple Quoters can create layered liquidity at different sizes and edges,
often called a wedding cake of quotes.

Each Quoter has these parameters:

- quantity
- baseline_edge_bps
- max_position
- prop_skew_entry
- prop_skew_exit
- prop_maintain

Parameter meanings:

- `quantity` is the passive order size in base units.
- `baseline_edge_bps` is the edge the Quoter asks for when the Strategy is flat.
- `max_position` is the inventory scale over which skew reaches its maximum
  effect.
- `prop_skew_entry` controls how much the Quoter widens the side that would
  increase position.
- `prop_skew_exit` controls how much the Quoter tightens the side that would
  reduce position.
- `prop_maintain` controls how much edge the Strategy is willing to give up
  before canceling an existing passive order.

With the `fair_value` Signal above, a passive quote layer can be constructed as:

```python
from algo_trading.strategy import Quoter

quoter = Quoter(
    valuation=fair_value,
    instrument="KURU.MONUSDC",
    quantity=1_000,
    max_position=100_000,
    baseline_edge_bps=2,
    prop_skew_entry=0.5,
    prop_skew_exit=0.25,
    prop_maintain=0.3,
)
```

### Base edge (`baseline_edge_bps`)

```text
raw_bid_price = fair_value * (1 - baseline_edge_bps / 10,000)
raw_ask_price = fair_value * (1 + baseline_edge_bps / 10,000)
```

Prices are rounded outward to the nearest valid tick:

```text
bid_price = round_down_to_tick(raw_bid_price)
ask_price = round_up_to_tick(raw_ask_price)
```

### Position skew (`prop_skew_entry` and `prop_skew_exit`)

Assume `prop_skew_entry` and `prop_skew_exit` are each between 0 and 1. For example, `prop_skew_entry = 0.2`, `prop_skew_exit = 0.1`.

For each Quoter:

```text
prop_of_max_position = clamp(strategy_position / max_position, -1, 1)
abs_prop_of_max_position = abs(prop_of_max_position)
```

When the Strategy is long, bids would increase the position and asks would it. Accordingly, we should increase the bid edge and decrease the ask edge:

```text
if strategy_position > 0:
    prop_skew_bid = prop_skew_entry
    prop_skew_ask = -prop_skew_exit
```

When the Strategy is short, asks increase the position and bids reduce it, so we should decrease the bid edge and increase the ask edge:

```
elif strategy_position < 0:
    prop_skew_bid = -prop_skew_exit
    prop_skew_ask = prop_skew_entry
```

When the Strategy is flat, both sides increase the position:

```
else:
    prop_skew_bid = prop_skew_entry
    prop_skew_ask = prop_skew_entry
```

Then
```
bid_edge_bps = baseline_edge_bps * (1 + abs_prop_of_max_position * prop_skew_bid)
ask_edge_bps = baseline_edge_bps * (1 + abs_prop_of_max_position * prop_skew_ask)
```

The Quoter then generates one bid and one ask:

```text
raw_bid_price = fair_value * (1 - bid_edge_bps / 10,000)
raw_ask_price = fair_value * (1 + ask_edge_bps / 10,000)
```

Prices are rounded outward to the nearest valid tick:

```text
bid_price = round_down_to_tick(raw_bid_price)
ask_price = round_up_to_tick(raw_ask_price)
```

Outward rounding protects requested edge. A bid rounded upward pays more than
intended. An ask rounded downward sells cheaper than intended.

### Submit vs maintenance edges

Fair value can move slightly around tick boundaries. If the bot cancels and
submits a new order every time the ideal submit price changes by one tick, it
can create excessive churn.

To avoid this, Quoters use separate submit and maintain thresholds:

```text
bid_submit_edge_bps = bid_edge_bps
ask_submit_edge_bps = ask_edge_bps

bid_cancel_edge_bps = bid_edge_bps * (1 - prop_maintain)
ask_cancel_edge_bps = ask_edge_bps * (1 - prop_maintain)
```

New orders are submitted at the submit edge. Existing orders are kept as long as
their edge remains at least as good as the cancel edge.

For bids, an existing bid can be maintained if it is not too high relative to
fair value. For asks, an existing ask can be maintained if it is not too low
relative to fair value.

## Aggressor

`Aggressor` sends immediate-or-cancel orders when observed market prices are
far enough from fair value.

Use an aggressor when the signal is strong enough to cross the spread.

Aggressors never leave resting liquidity on the book. If an Aggressor sends an
order, the order should execute immediately against available liquidity or
cancel the unfilled remainder.

An aggressor has the same parameters as the quoter, ecxept it doesn't have prop_maintain
since there is no concept of passive-order maintainance:

- `quantity` is the maximum IOC size in base units.
- `baseline_edge_bps` is the edge required when the Strategy is flat.
- `max_position` is the inventory scale over which skew reaches its maximum
  effect.
- `prop_skew_entry` controls how much the Aggressor widens the requirement for
  trades that increase position.
- `prop_skew_exit` controls how much the Aggressor tightens the requirement for
  trades that reduce position.

```python
from algo_trading.strategy import Aggressor

aggressor = Aggressor(
    valuation=fair_value,
    instrument="KURU.MONUSDC",
    quantity=1_000,
    max_position=100_000,
    baseline_edge_bps=1,
    prop_skew_entry=0.3,
    prop_skew_exit=0.15,
)
```

### Position skew (`prop_skew_entry` and `prop_skew_exit`)

Aggressors use the same position-skew calculation as Quoters. As before:

```
bid_edge_bps = baseline_edge_bps * (1 + abs_prop_of_max_position * prop_skew_bid)
ask_edge_bps = baseline_edge_bps * (1 + abs_prop_of_max_position * prop_skew_ask)
```

Then:
```text
required_buy_edge_bps = bid_edge_bps
required_sell_edge_bps = ask_edge_bps
```

The Aggressor converts the required edge into maximum buy and minimum sell
prices:

```text
aggressor_buy_price = fair_value * (1 - required_buy_edge_bps / 10,000)
aggressor_sell_price = fair_value * (1 + required_sell_edge_bps / 10,000)
```

The Aggressor then compares those prices to executable book liquidity:

- If `aggressor_buy_price` is greater than or equal to an available ask price,
  send an IOC buy.
- If `aggressor_sell_price` is less than or equal to an available bid price, send
  an IOC sell.
- If neither condition is true, do nothing.

Aggressors must respect Strategy state:

- In `Normal`, an Aggressor may buy or sell if the edge requirement is met.
- In `ReducePosition`, an Aggressor may only trade in the direction that reduces
  absolute `strategy_position`.
- In `Stopped`, an Aggressor sends no orders unless a separate emergency policy
  explicitly allows it.


## Inventory And Risk

Actors share strategy position and state. A fill from one actor affects the
skew and risk limits seen by all other actors.

The `Strategy` helper derives top-level `signals` and `feeds` from the Actor
dependencies for the Rust runtime config:

```python
from algo_trading.strategy import Strategy

strategy = Strategy(
    actors=[quoter, aggressor],
    starting_position=0,
    max_short_position=500_000,
    pnl_monitor_params={
        "drawdown_reduce": 500,
        "drawdown_shutdown": 1_500,
    },
)
```
