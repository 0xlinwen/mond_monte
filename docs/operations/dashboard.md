# Dashboard

## Table of Contents

- [Pages](#pages)
- [Data Sources](#data-sources)
- [Environment](#environment)
- [References](#references)

The dashboard lives under `data-dashboard/`.

## Pages

Pages:

- `/` and `/coverage`: market-data availability.
- `/stats`: hourly market stats.

## Data Sources

The availability API reads a Postgres or Neon segment metadata table when
`MARKET_DATA_SEGMENTS_DATABASE_URL` is set. It falls back to object-store
catalog manifests. The stats API reads a Postgres or Neon table populated by the
market stats job.

## Environment

Required production environment variables include:

```text
MARKET_DATA_S3_ENDPOINT
MARKET_DATA_S3_BUCKET
MARKET_DATA_S3_REGION
MARKET_DATA_S3_ACCESS_KEY_ID
MARKET_DATA_S3_SECRET_ACCESS_KEY
MARKET_DATA_CATALOG_PREFIX
MARKET_DATA_SEGMENTS_DATABASE_URL
MARKET_DATA_SEGMENTS_TABLE
MARKET_STATS_DATABASE_URL
MARKET_STATS_TABLE
```

## References

For local dashboard details, see [data-dashboard/README.md](../../data-dashboard/README.md).
For stats generation, see [Market Stats](../core-workflow/market-stats.md).
