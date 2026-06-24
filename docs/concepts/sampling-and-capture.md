# Sampling And Capture

Audience: quant researchers.

Status: current behavior.

SignalDump turns a signal graph into a sampled CSV dataset. It replays
normalized market data through `MarketDataEngine`, then writes rows whenever a
sampler fires.

## Samplers

- `BookSampler`: fires on book updates for one instrument. It can fire on every
  book update, best price changes only, or best price/quantity changes.
- `TradeSampler`: fires on trades for one instrument, optionally filtered by
  minimum quantity.
- `ClockSampler`: fires at absolute `interval_ms` clock boundaries strictly
  after the capture start and before the capture end. SignalDump emits a clock
  row even when no market-data packet arrives at that timestamp.
- `EOPSignalSampler`: fires at end of packet when a signal crosses an absolute
  or relative threshold.

## Capture Specs

Python `DataCaptureSpec` is the easiest way to build a spec. It takes:

- `signals`
- `capture_signals`
- `samplers`
- `init_ts`
- `start_ts`
- `end_ts`
- `output_path` or `name`
- `output_format`

The Python classes infer required instruments from signals and samplers. The
Rust `signal_dump` binary still consumes a concrete JSON spec.

## Output

CSV output contains:

- `timestamp` in nanoseconds since Unix epoch.
- one column per sampler, with `1` when that sampler fired.
- one column per captured signal, blank when the signal is invalid.

See [Build A SignalDump](../guides/build-a-signal-dump.md).
