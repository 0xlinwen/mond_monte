# Simulation

Status: describes the historical strategy simulation path.

Simulation runs a Strategy over historical market-data files and routes the
Strategy's orders into the Rust exchange simulator. It is the main bridge
between fitted research Signals and live deployment.

## Inputs

A simulation spec includes:

- the generated Strategy config.
- historical feed instruments.
- the simulation time window.
- the executable instrument.
- tick sizes and simulator latency parameters.
- output paths for action and fill CSVs.
- the Signal ID used for PnL valuation.

Python `StrategySimulation` writes this config and invokes the Rust
`strategy_simulation_replay` binary from `algo-mm-runtime`.

## Runtime Path

The simulation runner reads historical market-data files, applies each packet to
the same `MarketDataEngine` path used by SignalDump and live strategy code, and
lets the Strategy generate orders from updated Signals and Actors.

Orders are applied to `algo-mm-simulator`, which emits normalized accepts,
rejects, cancels, and fills. The Strategy consumes those order events just as it
would consume events from a live exchange adapter.

## Outputs

Simulation writes:

- `actions.csv`: strategy submits, cancels, and IOC submits with the decision
  context.
- `fills.csv`: simulated fills with fair value and book context.
- a summary JSON containing aggregate counts, PnL, and ending position.

See [Build a Strategy](build-a-strategy.md) for a Python example and
[`crates/simulator/README.md`](../../crates/simulator/README.md) for simulator
queue and fill assumptions.
