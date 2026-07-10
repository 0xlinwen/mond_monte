# CLI Commands

Status: lists current CLI entry points.

## Table of Contents

- [Research And Replay](#research-and-replay)
- [Market Data Operations](#market-data-operations)
- [Deployment](#deployment)
- [Database Loading](#database-loading)

## Research And Replay

```sh
cargo run -p algo-mm-signal-dump --bin signal_dump -- --help
cargo run -p algo-mm-runtime --bin strategy_simulation_replay -- --help
cargo run -p algo-mm-market-data --bin feed_replay -- --help
PYTHONPATH=src python3 scripts/market_data/hourly_market_stats.py --help
```

## Market Data Operations

```sh
PYTHONPATH=src python3 scripts/market_data/backfill.py --help
PYTHONPATH=src python3 scripts/market_data/sync.py --help
PYTHONPATH=src python3 scripts/market_data/catalog.py --help
```

## Deployment

```sh
PYTHONPATH=src python3 scripts/deployment/services.py --help
PYTHONPATH=src python3 scripts/deployment/hosts.py --help
```

## Database Loading

```sh
PYTHONPATH=src python3 scripts/market_data/hourly_market_stats_db.py --help
```

Use `--help` as the source of truth for individual flags.
