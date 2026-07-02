# Sampling And Capture

Status: describes current SignalDump sampling behavior.

## Table of Contents

- [Samplers](#samplers)
- [Packet Timing](#packet-timing)
- [Capture Specs](#capture-specs)
- [Lookaheads](#lookaheads)
- [Output](#output)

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
- `ImpulseSampler`: fires during market-data update processing when its
  `input_signal` emits a value or validity notification. It is intended for
  impulse-style signals such as `TradeAttrImpulse`, but it is not restricted to
  impulse signal types.

## Packet Timing

SignalDump writes at most one `BookSampler` or `TradeSampler` row for a
market-data packet. That row is written after all updates in the packet have run
through the Signal graph, and before pre-reset end-of-packet Signal callbacks.

`ImpulseSampler` runs in the same market-data update phase. It observes signal
notifications produced by book or trade update callbacks and samples before
pre-reset end-of-packet Signal callbacks. It does not fire from pre-reset
end-of-packet callbacks or after-packet impulse cleanup.

`EOPSignalSampler` runs later: after pre-reset end-of-packet Signals such as
`Accumulator` have updated, but before impulse Signals reset. Use
`EOPSignalSampler` when the captured row must include packet-final impulse
values or Signals derived from those impulse values.

SignalDump does not write rows during after-packet impulse cleanup. Cleanup
resets impulse Signals for the next packet after capture has already had its
chance to observe the packet-final state.

## Capture Specs

Python `DataCaptureSpec` is the easiest way to build a spec. It takes:

- `signals`
- `capture_signals`
- `samplers`
- `lookaheads`
- `init_ts`
- `start_ts`
- `end_ts`
- `output_path` or `name`
- `output_format`

The Python classes infer required instruments from signals and samplers. The
Rust `signal_dump` binary still consumes a concrete JSON spec.

## Lookaheads

Lookaheads attach future snapshots to sampled rows. Every time a sampler fires,
SignalDump creates one instance for each configured lookahead. The instance
waits for its condition, then writes the configured signal's value into that
sample row.

- `TimeLookahead(signal, seconds)`: snapshots `signal` after the timestamp has
  advanced by `seconds`.
- `MarketUpdateLookahead(signal, length, trades, bbo_updates, book_updates)`:
  snapshots `signal` after `length` matching market updates. Synthetic book
  updates are ignored.
- `VolumeLookahead(signal, instrument, volume)`: snapshots `signal` after
  cumulative future trade volume for `instrument` reaches `volume`.
- `SignalLookahead(observation_signal, clock_signal, threshold_signal)`:
  records the initial clock and threshold at sample time, then snapshots
  `observation_signal` once `clock_signal >= initial_clock + threshold`.

`SignalLookahead` checks conditions near the end of each packet before
after-packet impulse cleanup. It also checks again after pre-reset
end-of-packet signal propagation, which lets clocks such as
`MarketDataCounter(..., "packets")` drive lookaheads for non-impulse
observation signals. Clocks advanced during the pre-reset end-of-packet phase,
such as `Accumulator`, can also drive `SignalLookahead`.

## Output

CSV output contains:

- `timestamp` in nanoseconds since Unix epoch.
- one column per sampler, with `1` when that sampler fired.
- one column per captured signal, blank when the signal is invalid.
- one column per lookahead, blank when the lookahead does not fire before the
  capture end or its snapshotted signal is invalid.

See [Build A SignalDump](../guides/build-a-signal-dump.md).
