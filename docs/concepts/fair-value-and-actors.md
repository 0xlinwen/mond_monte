# Fair Value And Actors

Status: current behavior for actor concepts; details are expanded in the
behavior reference.

## Table of Contents

- [Fair Value](#fair-value)
- [Quoter](#quoter)
- [Aggressor](#aggressor)
- [Inventory And Risk](#inventory-and-risk)

Actors turn signal-derived fair value into orders.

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
- an oracle or external reference.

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

## Aggressor

`Aggressor` sends immediate-or-cancel orders when observed market prices are
far enough from fair value.

Use an aggressor when the signal is strong enough to cross the spread.

An aggressor uses the same fair-value and inventory-skew inputs, but omits the
passive-order maintain threshold:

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

See [Strategy Logic](../strategy-logic/system-behavior.md) for the
position model, edge math, drawdown modes, and actor execution details.
