# Config Schema

Status: describes current config schema sources.

## Table of Contents

- [Schema Sources](#schema-sources)
- [Config Families](#config-families)
- [Python Helpers](#python-helpers)
- [Reference](#reference)

## Schema Sources

The authoritative config structs and validation logic live in
`crates/config/src/lib.rs`.

## Config Families

Important top-level config families:

- `BotConfig`: binds strategy, venue, and post-trade settings.
- `StrategyConfig`: actors, signals, feeds, position, and PnL monitor settings.
- `DataCaptureConfig`: SignalDump signals, samplers, lookaheads, capture
  signals, time range, and output settings.
- `SamplerConfig`: sampler JSON entries.
- `SignalConfig`: signal JSON entries.
- `LookaheadConfig`: future snapshot entries used by SignalDump.

## Python Helpers

Python helpers generate JSON for these Rust configs:

- signal helper modules under `src/algo_trading/signals/`
- capture helper modules under `src/algo_trading/capture/`
- strategy helper modules under `src/algo_trading/strategy/`

## Reference

For behavior-level meaning, see
[Object Configuration](../architecture/object-configuration.md) and
[Strategies](../concepts/strategies/README.md).
