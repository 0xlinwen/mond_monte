# Replay Vs Live

Status: describes current replay behavior and planned live-production shape.

## Table of Contents

- [SignalDump](#signaldump)
- [Historical Strategy Replay](#historical-strategy-replay)
- [Live Trading](#live-trading)
- [Why This Matters](#why-this-matters)

The system is designed so research and live trading share the same core path:

```text
MarketDataPacket -> MarketDataEngine -> Feed -> Signals -> Actors/DataCapture
```

The difference between modes is the packet source and terminal consumer.

## SignalDump

SignalDump reads historical files, runs `MarketDataEngine`, and writes sampled
signal rows. It does not run actors or order logic.

## Historical Strategy Replay

Historical strategy replay reads historical files, runs `MarketDataEngine`, then
passes signal notifications into strategy actors and simulated execution.

## Live Trading

Live trading should consume normalized market data from the production market
data publisher. Actors read the same signal graph that replay used.

## Why This Matters

Avoid creating research-only shortcuts. If a feature is useful in research, make
it a real signal or sampler so the live path can observe the same value.

See [System Layout](../architecture/system-layout.md) for the process-level
architecture.
