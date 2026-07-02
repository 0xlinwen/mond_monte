# Config Schema

Audience: strategy engineers and Rust contributors.

Status: map of current schema sources.

The authoritative config structs and validation logic live in
`crates/config/src/lib.rs`.

Important top-level config families:

- `BotConfig`: binds strategy, venue, and post-trade settings.
- `StrategyConfig`: actors, signals, feeds, position, and PnL monitor settings.
- `DataCaptureConfig`: SignalDump signals, samplers, lookaheads, capture
  signals, time range, and output settings.
- `SamplerConfig`: sampler JSON entries.
- `SignalConfig`: signal JSON entries.
- `LookaheadConfig`: future snapshot entries used by SignalDump.

Python helpers generate JSON for these Rust configs:

- signal helper modules under `src/algo_trading/signals/`
- capture helper modules under `src/algo_trading/capture/`
- strategy helper modules under `src/algo_trading/strategy/`

For behavior-level meaning, see
[Strategy Logic](../strategy-logic/system-behavior.md).
