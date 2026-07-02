# Build A SignalDump

Status: describes current SignalDump construction.

## Table of Contents

- [Python Spec](#python-spec)
- [Rust Execution](#rust-execution)
- [Next Steps](#next-steps)
- [References](#references)

This guide shows the shape of a small capture job. It samples fixed-notional
depth once per second for one instrument.

## Python Spec

```python
from algo_trading.capture import ClockSampler, DataCaptureSpec
from algo_trading.signals import PriceForNotional

instrument = "KURU.MONUSDC"

bid = PriceForNotional(instrument, 10_000, metric="bid")
ask = PriceForNotional(instrument, 10_000, metric="ask")

spec = DataCaptureSpec(
    signals=[bid, ask],
    capture_signals=[bid, ask],
    samplers=[ClockSampler(1000)],
    init_ts="2026-06-22T01:00:00Z",
    start_ts="2026-06-22T01:00:00Z",
    end_ts="2026-06-22T01:01:00Z",
    output_path="/tmp/kuru-depth.csv",
    output_format="csv",
)
```

Run through the Python capture wrapper, or serialize the spec and pass it to
`signal_dump`.

## Rust Execution

For direct Rust execution, the spec JSON is consumed by:

```sh
cargo run -p algo-mm-signal-dump --bin signal_dump -- \
  --spec /path/to/spec.json \
  --output-path /tmp/kuru-depth.csv
```

## Next Steps

Useful next steps:

- add `TradeAttrImpulse` signals and a `TradeSampler`.
- add `BookField` signals for BBO fields.
- add `Expression` signals for spread, midpoint, or transformed features.
- run with profiling when a capture is unexpectedly slow.

## References

See [Sampling And Capture](../concepts/sampling-and-capture.md) and
[Signals](../concepts/signals.md).
