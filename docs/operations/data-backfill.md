# Data Backfill

Status: describes current data-backfill workflow.

## Table of Contents

- [Entry Points](#entry-points)
- [Common Flow](#common-flow)
- [References](#references)

Backfill writes normalized historical market data so replay, SignalDump, and
strategy simulation can consume the same format as live capture.

## Entry Points

Useful entry points:

- `scripts/market_data_backfill.py`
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

## References

For on-chain feeds, see the backpopulation notes in
[Live Deployment Design](../architecture/live-deployment-design.md).
