# Object Configuration

Signals, Actors, Strategies, and SignalDump jobs are configured as JSON object
graphs. Python is the ergonomic construction layer: it builds immutable objects,
derives deterministic identifiers from their parameters, serializes the graph to
JSON, and launches the Rust binaries. Rust is the execution and validation
layer: it reads the generated JSON and constructs the runtime components.

## Object Shape

Each configured object is represented as a JSON object with:

- `id`: a deterministic object key, when the object may be referenced elsewhere.
- `type`: the object family Rust should instantiate.
- family-specific parameters.

For example, generated Signal JSON includes deterministic Signal IDs:

```json
{
  "signals": [
    {
      "id": "PriceForSize:...",
      "type": "PriceForSize",
      "instrument": "COINBASE.MONUSD",
      "target_qty": 1000,
      "metric": "mean"
    }
  ]
}
```

The exact parameter set is owned by the object family. Rust should validate the
JSON independently even when it was produced by the Python helper library.

## Object References

Objects can refer to other objects by key instead of embedding the full child
object inline. This keeps the JSON graph explicit, lets shared dependencies be
defined once, and gives Rust a stable dependency graph to instantiate and
topologically sort.

In generated Strategy JSON, a `fair_value` Signal can reference dependency
Signal IDs rather than inline nested Signal definitions:

```json
{
  "id": "LinearCombination:...",
  "type": "LinearCombination",
  "weights": [0.8, 0.2],
  "signals": [
    "PriceForSize:...",
    "Midpoint:..."
  ]
}
```

Referenced objects must be present in the corresponding top-level object list,
such as the Strategy's generated `signals` list. Rust should reject missing
references, duplicate IDs, and dependency cycles.

## Python Construction

The Python library prepares JSON for SignalDump jobs and Strategies. Python
objects should be immutable, and deterministic hashes or IDs should be a
function of their parameters. Constructing the same object with the same
parameters should produce the same key.

Example SignalDump construction:

```python
from algo_trading.capture import DataCaptureSpec, Capturer
from algo_trading.signals import PriceForSize

sizes = [1000, 5000, 10000]
pfss = [PriceForSize(instrument='COINBASE.MONUSD', target_qty=x) for x in sizes]

samplers = [
    {
        'type': 'BookSampler',
        'instrument': 'COINBASE.MONUSD',
        'bbo_price_only': True,
        'bbo_quantity_only': False,
        'intra_packet': False,
    },
    {
        'type': 'TradeSampler',
        'instrument': 'COINBASE.MONUSD',
        'min_quantity': 1000,
        'intra_packet': False,
    }
]

dc = DataCaptureSpec(signals=pfss, samplers=samplers, init_ts=..., start_ts=..., end_ts=...)
data = Capturer.capture_data(dc)  # this invokes the binary

signal_1 = data.signals[0]
```

`init_ts` is the first requested replay timestamp. `start_ts` is the first
timestamp eligible for CSV output, so the dump can warm feeds and Signals before
writing rows.

DataCapture specs may also include `lookaheads`. A lookahead creates one pending
future snapshot each time a sampler fires, then fills an extra output column for
the original row when its condition is satisfied. Supported conditions are:
fixed elapsed time (`TimeLookahead`), instrument-scoped event clocks
(`TradeCountLookahead`, `BBOPriceChangeLookahead`, and
`BBOQuantityChangeLookahead`), cumulative trade volume (`VolumeLookahead`), and
a monotonic signal threshold (`SignalLookahead`). If the condition is not met
before the capture ends, or the snapshotted signal is invalid, the output cell
is blank.

Example Strategy construction:

```python
from algo_trading.strategy import Quoter, Aggressor
from algo_trading.signals import PriceForSize, Midpoint, LinearCombination

instr = 'KURU.MONUSDC'

weights = [0.8, 0.2]
signals = [PriceForSize(instrument='COINBASE.MONUSD', target_qty=10000), Midpoint(instrument='OKX.MONUSDT')]
fair_value = LinearCombination(weights=weights, signals=signals)

quoter = Quoter(
    valuation=fair_value,
    instrument=instr,
    quantity=1000,
    max_position=100_000,
    baseline_edge_bps=2,
    prop_skew_entry=0.5,
    prop_skew_exit=0.25,
    prop_maintain=0.3,
)
aggressor = Aggressor(
    valuation=fair_value,
    instrument=instr,
    quantity=1000,
    max_position=100_000,
    baseline_edge_bps=1,
    prop_skew_entry=0.3,
    prop_skew_exit=0.15,
)

strategy = Strategy(
    actors=[quoter, aggressor],
    starting_position=0,
    max_short_position=500_000,
    pnl_monitor_params={'drawdown_reduce': 500, 'drawdown_shutdown': 1500},
)
json_str = strategy.to_json()  # this can be run with the binary
```

## Runtime Boundary

Strategies and production infrastructure are written in Rust. Research
workflows are driven from Python, which builds configs, launches Rust binaries,
and reads the resulting datasets. The JSON boundary is the contract between
those layers.
