# Build A Strategy

Status: describes current high-level strategy-building workflow; use Strategy Logic for exact config semantics.

## Table of Contents

- [Minimal Shape](#minimal-shape)
- [Python Spec Construction](#python-spec-construction)
- [Quoter First](#quoter-first)
- [Aggressor Later](#aggressor-later)
- [Validation](#validation)

The strategy workflow is:

1. produce fair value from signals.
2. choose actor parameters.
3. replay or simulate.
4. run live with the same signal graph.

## Minimal Shape

A strategy config contains:

- feeds.
- signals.
- actors.
- starting position and risk parameters.
- PnL monitor parameters.

Signals define fair value. Actors consume fair value.

## Python Spec Construction

Use the Python helpers to build the object graph consumed by Rust strategy and
replay binaries:

```python
from algo_trading.signals import LinearCombination, Midpoint, PriceForSize
from algo_trading.strategy import Quoter, Strategy

instrument = "KURU.MONUSDC"

fair_value = LinearCombination(
    weights=[0.8, 0.2],
    signals=[
        PriceForSize("COINBASE.MONUSD", target_qty=10_000),
        Midpoint("OKX.MONUSDT"),
    ],
)

quoter = Quoter(
    valuation=fair_value,
    instrument=instrument,
    quantity=1_000,
    max_position=100_000,
    baseline_edge_bps=2,
    prop_skew_entry=0.5,
    prop_skew_exit=0.25,
    prop_maintain=0.3,
)

strategy = Strategy(
    actors=[quoter],
    starting_position=0,
    pnl_monitor_params={
        "drawdown_reduce": 500,
        "drawdown_shutdown": 1_500,
    },
)
```

`Strategy` automatically includes the Signals referenced by Actor valuations and
infers required feeds from Actors and Signals.

## Quoter First

Start with a `Quoter` unless you specifically need to cross the spread. It is
easier to reason about passive edge and inventory skew than IOC aggression.

Typical parameters to sweep:

- submit edge.
- maintain edge.
- quote size.
- max working quantity.
- inventory skew.

## Aggressor Later

Add an `Aggressor` when a model produces enough edge to pay spread and fees.

Typical parameters to sweep:

- minimum edge.
- IOC size.
- max position impact.
- stale-data guardrails.

## Validation

Before live trading:

- replay the same date ranges used for research.
- inspect post-trade action and fill records.
- compare realized fills against fair value at decision time.
- check market stats for liquidity regime changes.

See [Fair Value And Actors](../concepts/fair-value-and-actors.md) and
[Strategy Logic](../strategy-logic/system-behavior.md).
