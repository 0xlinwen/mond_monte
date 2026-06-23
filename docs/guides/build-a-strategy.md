# Build A Strategy

Audience: quant researchers and strategy engineers.

Status: high-level current workflow. Use the behavior reference for exact config
semantics.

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
[System Behavior Reference](../reference/system-behavior.md).
