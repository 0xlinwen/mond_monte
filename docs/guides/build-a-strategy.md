# Build A Strategy

Status: describes current high-level strategy-building workflow; use Strategy Logic for exact config semantics.

## Table of Contents

- [Minimal Shape](#minimal-shape)
- [Python Spec Construction](#python-spec-construction)
- [Run A Historical Simulation](#run-a-historical-simulation)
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

## Run A Historical Simulation

Use `StrategySimulation` when you want Python to construct a strategy, invoke
the Rust historical simulator, and return the action/fill outputs:

```python
import csv
from pathlib import Path

from algo_trading.signals import Midpoint
from algo_trading.strategy import (
    Quoter,
    SimulationOutput,
    SimulatorConfig,
    Strategy,
    StrategySimulation,
)

repo = Path("/Users/keone/git/keone/algo-trading-1")
valuation = Midpoint("COINBASE.MONUSD")

quoter = Quoter(
    valuation=valuation,
    instrument="KURU.MONUSDC",
    quantity=1_000,
    max_position=3_000,
    baseline_edge_bps=0.5,
    prop_skew_entry=0,
    prop_skew_exit=0,
    prop_maintain=0,
)

strategy = Strategy(
    actors=[quoter],
    pnl_monitor_params={
        "drawdown_reduce": 500,
        "drawdown_shutdown": 1_000,
    },
    max_short_position=10_000,
)

output = SimulationOutput(
    actions_csv=repo / "target/simulation/actions.csv",
    fills_csv=repo / "target/simulation/fills.csv",
)

simulation = StrategySimulation(
    strategy=strategy,
    market_data_root=repo / "tests/fixtures/market_data",
    start_ns=1782694800000000000,
    end_ns=1782694860000000000,
    output=output,
    simulator=SimulatorConfig("KURU.MONUSDC"),
    instruments=["KURU.MONUSDC", "COINBASE.MONUSD"],
    tick_sizes={"KURU.MONUSDC": 0.000001},
    pnl_valuation=valuation.id,
)

result = simulation.run(repo)
actions = list(csv.DictReader(result.actions_csv.open()))
fills = list(csv.DictReader(result.fills_csv.open()))

print(result.summary)
print(actions[:3])
print(fills[:3])
```

`simulation.run(...)` writes a JSON config next to the requested outputs and
runs the `strategy_simulation_replay` binary from `algo-mm-runtime`. The returned
`SimulationResult` contains:

- `summary`: parsed JSON with `pnl`, `num_orders_sent`, `num_orders_cancelled`,
  and `ending_position`.
- `actions_csv`: path to the strategy action records. These include
  `position_instr`, the strategy's instrument position at the action timestamp.
- `fills_csv`: path to the strategy fill records.

Use the returned paths with `csv.DictReader`, pandas, DuckDB, or any other CSV
reader when the caller wants rows in memory rather than files on disk.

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
