# CLI Commands

Audience: quant researchers, operators, and contributors.

Status: current command index.

## Research And Replay

```sh
cargo run -p algo-mm-historical-data --bin signal_dump -- --help
cargo run -p algo-mm-historical-data --bin feed_replay -- --help
PYTHONPATH=src python3 scripts/hourly_market_stats.py --help
```

## Market Data Operations

```sh
PYTHONPATH=src python3 scripts/market_data_backfill.py --help
PYTHONPATH=src python3 scripts/market_data_sync.py --help
PYTHONPATH=src python3 scripts/market_data_catalog.py --help
```

## Deployment

```sh
PYTHONPATH=src python3 scripts/deployment_services.py --help
PYTHONPATH=src python3 scripts/deployment_hosts.py --help
```

## Database Loading

```sh
PYTHONPATH=src python3 scripts/hourly_market_stats_db.py --help
```

Use `--help` as the source of truth for individual flags.
