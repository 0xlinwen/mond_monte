# Data Backfill

## Table of Contents

- [Entry Points](#entry-points)
- [Common Flow](#common-flow)
- [Fixture Data](#fixture-data)
- [References](#references)

Backfill writes normalized historical market data so replay, SignalDump, and
strategy simulation can consume the same format as live capture.

## Entry Points

Useful entry points:

- `scripts/market_data/backfill.py`
- `scripts/market_data/fixture.py`
- `scripts/market_data/sync.py`
- `scripts/market_data/catalog.py`
- archive writer binaries under `crates/market_data_archive/src/bin`
- on-chain backfill writer binaries under `crates/market_data_backfill/src/bin`

## Common Flow

Common flow:

1. backfill or capture data into `MARKET_DATA_ROOT`.
2. finalize any open files if needed.
3. refresh the catalog.
4. sync local files to object storage.
5. run feed replay or SignalDump to verify.

## Fixture Data

Use `scripts/market_data/fixture.py` when creating checked-in Kuru or Perpl
market-data fixtures for replay, Signal Viewer, or strategy-simulation tests.
The fixture command takes the requested test window, writes the last minute
snapshot strictly before the requested start, then writes all incremental events
after that seed snapshot through a small post-window pad. Replay warmup is
handled by the seed checkpoint or replay start block; the full warmup horizon is
not persisted into the checked-in fixture.

By default, the fixture recipe:

- stores from the seed snapshot minute before `start` through `end + 60s`
- sets `SEGMENT_SECONDS=900` so generated files use 15-minute segments
- requires `--seed-checkpoint` or `--replay-start-block`, avoiding cold books
- supports `--exchange kuru`, `--exchange perpl`, and `--exchange drake`

For Drake, historical backfill seeds empty order books with historical
`eth_call` at `START_BLOCK - 1` using `getTopNBuyOrders` and
`getTopNSellOrders`. The default depth is the top 200 price levels per side;
set `DRAKE_SNAPSHOT_DEPTH` to adjust it, or to `0` to skip the RPC seed.

Example:

```bash
PYTHONPATH=src python3 scripts/market_data/fixture.py plan \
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
seed checkpoint that is early enough to warm the in-memory book before the seed
snapshot is written. Fixture generation writes from `seed_snapshot_ns` minus
`--start-padding-seconds`, which defaults to 10 seconds so order-book replay has
the incremental tail needed to position the snapshot in the event stream. The
command reports the requested start/end separately from the persisted
`seed_snapshot_ns`, `WRITE_START_NS`, and `WRITE_END_NS` passed to the writer.

## References

For on-chain feeds, see the backpopulation notes in
[Live Deployment Design](../architecture/live-deployment-design.md).
