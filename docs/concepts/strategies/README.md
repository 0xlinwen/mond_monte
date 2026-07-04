# Strategies

## Table of Contents

- [Overview](#overview)
- [Strategy States](#strategy-states)
- [Strategy Config](#strategy-config)
- [Position Model And Objective](position_model.md)
- [PnL Monitor](pnl_monitor.md)

## Overview

Strategies bind Signals, Actors, risk controls, and runtime state into one
executable config. Python helpers build immutable config objects, and Rust
executes the generated Strategy JSON in live or historical mode.

Python constructs the Strategy object graph from Actors, Signal references,
starting position, exposure limits, and PnL monitor parameters. It then
serializes that graph into the JSON config consumed by Rust. The top-level
Signal list is generated from the Signal dependencies referenced by Actor
valuations, so callers do not maintain a separate parallel Signal list by hand.

A Strategy trades one base asset, also called the risk asset, against one quote
asset, usually USDC.

The [Position Model And Objective](position_model.md) page describes how a
Strategy tracks inventory and the objective it optimizes. The
[PnL Monitor](pnl_monitor.md) page describes drawdown controls and PnL
calculation.

## Strategy States

A Strategy can be in one of these states:

- `Normal`
- `ReducePosition`
- `NormalPaused`
- `ReducePositionPaused`
- `Stopped`

In `Normal`, the Strategy may place orders that increase or decrease positional
risk.

In `ReducePosition`, the Strategy may only place orders that reduce positional
risk. If it is long, it may only sell. If it is short, it may only buy. Orders
should be sized down when needed to avoid overshooting through flat.

In `Stopped`, the Strategy places no orders until a human operator manually
re-enables it.

In `NormalPaused` and `ReducePositionPaused`, the Strategy cancels working
orders and does not place new orders. These states are for transient PnL mark
invalidity. When the PnL valuation goes invalid, `Normal` moves to
`NormalPaused`, and `ReducePosition` moves to `ReducePositionPaused`. When the
PnL valuation becomes valid again, the Strategy waits until it has remained
valid for `pnl_monitor_params.pnl_valuation_resume_delay_seconds` before
returning to its prior active state. The delay defaults to 10 seconds and resets
if the PnL valuation becomes invalid again.

```mermaid
stateDiagram-v2
    [*] --> Normal
    Normal --> ReducePosition: drawdown >= drawdown_reduce
    Normal --> Stopped: drawdown >= drawdown_shutdown
    ReducePosition --> Stopped: drawdown >= drawdown_shutdown
    Normal --> NormalPaused: PnL valuation invalid
    NormalPaused --> Normal: PnL valuation valid for resume delay
    ReducePosition --> ReducePositionPaused: PnL valuation invalid
    ReducePositionPaused --> ReducePosition: PnL valuation valid for resume delay
    Stopped --> Normal: manual reset
```

## Strategy Config

The generated Strategy JSON fully specifies the Strategy.

It has these top-level keys:

- `actors`: a list of Actor configs.
- `signals`: a generated list of Signal configs referenced by Actor valuations
  and the optional PnL valuation.
- `starting_position`: optional Strategy starting position in base units.
  Defaults to `0`.
- `max_short_position`: optional absolute maximum short exposure in base units,
  measured across Strategy position and working offer-side orders.
- `pnl_valuation`: optional Signal id used by the PnL monitor to mark open
  inventory. Defaults to the first Actor valuation if omitted.
- `pnl_monitor_params`: PnL monitor parameters.

In the Python helper library, `Strategy` is constructed from Actors and PnL
monitor parameters, plus an optional `pnl_valuation`. It does not take an
explicit `signals` parameter. The top-level `signals` list is derived from the
Signal dependencies referenced by Actor valuations and `pnl_valuation`.

An Actor config has these fields:

- `type`: `Quoter` or `Aggressor`.
- `instrument`: the instrument the Actor trades.
- `quantity`: order size in base units.
- `max_position`: maximum intended long or short Strategy position, in base
  units.
- `baseline_edge_bps`: edge required when the Strategy is flat.
- `prop_skew_entry`: skew applied to trades that increase position.
- `prop_skew_exit`: skew applied to trades that reduce position.

If the Actor is a `Quoter`, it also has:

- `prop_maintain`: edge-maintenance threshold for resting orders.

A Signal config has these fields:

- `id`: unique Signal identifier of the form
  `SignalName:<deterministic_identifier>`.
- `type`: name of the Signal family.
- Additional Signal-specific parameters passed to Signal initialization.

`pnl_monitor_params` has these fields:

- `drawdown_reduce`: reduce-position drawdown threshold, in dollars.
- `drawdown_shutdown`: shutdown drawdown threshold, in dollars.
- `pnl_valuation_resume_delay_seconds`: seconds the PnL valuation must remain
  valid before a paused Strategy resumes placing non-cancel orders. Defaults to
  `10`; set to `0` for immediate resume.

See [Actors](../actors.md) for actor behavior and
[Build A Strategy](../../core-workflow/build-a-strategy.md) for the
Python-facing workflow.
