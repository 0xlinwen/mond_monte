# Dashboard

Audience: operators and data consumers.

Status: current dashboard overview.

The dashboard lives under `data-dashboard/`.

Pages:

- `/` and `/coverage`: market-data availability.
- `/stats`: hourly market stats.

The availability API reads object-store catalog manifests. The stats API reads a
Postgres or Neon table populated by the market stats job.

Required production environment variables include:

```text
MARKET_DATA_S3_ENDPOINT
MARKET_DATA_S3_BUCKET
MARKET_DATA_S3_REGION
MARKET_DATA_S3_ACCESS_KEY_ID
MARKET_DATA_S3_SECRET_ACCESS_KEY
MARKET_DATA_CATALOG_PREFIX
MARKET_STATS_DATABASE_URL
MARKET_STATS_TABLE
```

For local dashboard details, see [data-dashboard/README.md](../../data-dashboard/README.md).
For stats generation, see [Market Stats](../guides/market-stats.md).
