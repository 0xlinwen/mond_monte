# Data Backfill

Status: describes current data-backfill workflow.

## Table of Contents

- [Entry Points](#entry-points)
- [Common Flow](#common-flow)
- [Fixture Data](#fixture-data)
- [References](#references)

Backfill writes normalized historical market data so replay, SignalDump, and
strategy simulation can consume the same format as live capture.

## Entry Points

Useful entry points:

- `scripts/market_data_backfill.py`
- `scripts/market_data_fixture.py`
- `scripts/market_data_sync.py`
- `scripts/market_data_catalog.py`
- exchange-specific Rust writer binaries under `crates/market_data/src/bin`

## Common Flow

Common flow:

1. backfill or capture data into `MARKET_DATA_ROOT`.
2. finalize any open files if needed.
3. refresh the catalog.
4. sync local files to object storage.
5. run feed replay or SignalDump to verify.

## Fixture Data

Use `scripts/market_data_fixture.py` when creating checked-in Kuru or Perpl
market-data fixtures for replay, Signal Viewer, or strategy-simulation tests.
The fixture command takes the requested test window, then writes a wider data
window so replay can load a seed snapshot at or before the requested start and
still see all incremental events after that snapshot's chain position.

By default, the fixture recipe:

- stores from `start - 3h - 60s` through `end + 60s`
- sets `SEGMENT_SECONDS=900` so generated files use 15-minute segments
- requires `--seed-checkpoint` or `--replay-start-block`, avoiding cold books
- supports both `--exchange kuru` and `--exchange perpl`

Example:

```bash
PYTHONPATH=src python3 scripts/market_data_fixture.py plan \
  --exchange kuru \
  --start 2026-06-29T01:00:00Z \
  --end 2026-06-29T01:14:57.083282205Z \
  --market-data-root tests/fixtures/market_data \
  --replay-start-block 84300000 \
  --end-block 84362000 \
  --avro-codec null \
  --skip-catalog
```

Change `plan` to `run` to generate the fixture. Choose a replay start block or
seed checkpoint that is early enough to warm the in-memory book before the
expanded write window begins. The command still reports the requested start/end
separately from the widened `WRITE_START_NS` / `WRITE_END_NS` passed to the
writer.

## References

For on-chain feeds, see the backpopulation notes in
[Live Deployment Design](../architecture/live-deployment-design.md).
