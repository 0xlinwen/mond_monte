# Profiling

Status: describes current profiling behavior.

## Table of Contents

- [Enable Profiling](#enable-profiling)
- [What It Measures](#what-it-measures)
- [Use It For](#use-it-for)

The market-data and signal profiler is compile-time gated. Production builds
without the `profiling` feature do not compile the timing code.

## Enable Profiling

Build with the feature and set `ALGO_MM_PROFILE=1`:

```sh
ALGO_MM_PROFILE=1 cargo run \
  -p algo-mm-market-data \
  --features profiling \
  --bin signal_dump -- \
  --spec /path/to/spec.json \
  --output-path /tmp/capture.csv
```

False-ish values disable runtime profiling even in a profiling build:

```text
ALGO_MM_PROFILE=0
ALGO_MM_PROFILE=false
ALGO_MM_PROFILE=off
ALGO_MM_PROFILE=no
```

## What It Measures

The profiler starts after historical files have been parsed into normalized
packets. It measures:

- packet handling.
- feed book/order/trade application.
- valuation book/trade callbacks.
- after-packet cleanup processing.
- per-signal callback totals.

The summary is printed to stderr. Capture CSV output is unchanged.

## Use It For

- finding expensive signal graphs.
- separating feed book maintenance from signal computation.
- confirming that a slow SignalDump is not dominated by valuation logic.

For whole-process CPU analysis, use external profilers as a complement.
