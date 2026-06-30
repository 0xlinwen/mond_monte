# Signal Viewer

Audience: quant researchers and strategy engineers.

Status: current behavior.

The signal viewer is a local browser UI for inspecting a packet-level
SignalDump trace. Use it when a signal value looks surprising and you want to
step through the exact market-data updates, book state, end-of-packet frames,
and signal notifications that produced it.

## Quick Start

From the repo root:

```sh
PYTHONPATH=src python3 examples/signal_viewer.py
```

The example builds a `PriceForSize` signal for `KURU.MONUSDC`, replays one
minute of historical data, prints a local URL, and opens the browser. The
server blocks the Python process; press Ctrl-C to stop it when you are done.

The default command runs the Rust `signal_dump` binary through Cargo:

```sh
cargo run -q -p algo-mm-signal-dump --bin signal_dump -- \
  --trace-json \
  --viewer-instrument KURU.MONUSDC \
  --book-depth 50 \
  --spec /tmp/spec.json \
  --output-path /tmp/trace.json
```

The Python helper writes the temporary spec and trace paths for you.

## Python Usage

```python
from algo_trading.capture import build_signal_viewer
from algo_trading.signals import PriceForSize

instrument = "KURU.MONUSDC"
signal = PriceForSize(instrument, target_qty=10_000, metric="mean")

build_signal_viewer(
    instrument,
    [signal],
    "2026-06-29 01:00:00Z",
    "2026-06-29 01:01:00Z",
    book_depth=50,
)
```

Useful options:

- `init_time`: warm up signals before the displayed start time.
- `market_data_root`: override `MARKET_DATA_ROOT` for this run.
- `market_data_config_path`: override `MARKET_DATA_CONFIG` for this run.
- `binary_path`: use a prebuilt `signal_dump` binary or command.
- `book_depth`: choose how many book levels the trace records.
- `source_from_cloud=True`: fetch the required feed partitions from object
  storage before building the trace. The helper uses the same manifest and
  rclone-backed fetch path as the historical research tooling.
- `remote`: rclone remote, for example `hetzner:team-market-data`. If omitted,
  the helper uses `MARKET_DATA_RCLONE_REMOTE` or builds a temporary rclone S3
  config from `MARKET_DATA_S3_*` environment variables.
- `catalog_root`: local cache for fetched partition manifests. If omitted, the
  helper uses `MARKET_DATA_CATALOG_ROOT` or a sibling `algo-mm-catalog`
  directory next to `MARKET_DATA_ROOT`.
- `open_browser=False`: print the URL without opening a browser.
- `block=False`: return a `SignalViewerServer` instead of blocking the current
  process.

For faster repeated local runs, prebuild the binary once:

```sh
cargo build -p algo-mm-signal-dump --bin signal_dump
```

Then pass it to the helper:

```python
build_signal_viewer(
    instrument,
    [signal],
    starttime,
    endtime,
    binary_path="target/debug/signal_dump",
)
```

## Reading The Viewer

The viewer shows one frame at a time:

- `market_update` frames appear after each normalized market-data update.
- `end_of_packet` frames appear after SignalDump runs the before-end-of-packet
  signal phase for a packet.
- The order book panel shows bid quantity, price, and ask quantity.
- Signal rows highlight when the end-of-packet notification list says a signal
  changed.
- Price-valued signals are drawn as horizontal markers on the book when their
  value falls inside the visible price window.

Navigation:

- Left/right arrows move by one trace frame.
- Up/down arrows move to the previous or next end-of-packet frame.
- The double-arrow buttons jump between end-of-packet frames.
- The single-arrow buttons move by one frame.
- `Hide empty levels` switches from a dense price ladder to compact populated
  levels.

The URL includes `packet` and `update` query parameters, so refreshing or
sharing the local URL keeps the same trace position while the server is
running.

## Troubleshooting

- If the trace fails before the browser opens, read the raised command, stdout,
  and stderr. The Python helper includes all three in the exception.
- If no market data is found, set `market_data_root` or export
  `MARKET_DATA_ROOT` to the local historical data directory.
- If your spec spans multiple feed instruments, pass the instrument you want to
  inspect as the first `build_signal_viewer` argument. This is forwarded to
  `--viewer-instrument`.
- Keep windows short while debugging. The viewer materializes every market
  update and end-of-packet frame into one JSON trace.

See [Build A SignalDump](build-a-signal-dump.md),
[Sampling And Capture](../concepts/sampling-and-capture.md), and
[Signals](../concepts/signals.md) for the capture model behind the viewer.
