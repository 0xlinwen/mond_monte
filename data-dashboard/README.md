# Market data availability dashboard

## Table of Contents

- [Vercel](#vercel)
- [Local Test](#local-test)

Vercel app for the bucket-backed market data availability dashboard and hourly
market stats view. The availability page is served from `/` and `/coverage`;
the hourly stats page is served from `/stats`.

The availability API reads the Postgres/Neon segment metadata table when
`MARKET_DATA_SEGMENTS_DATABASE_URL` is set. It falls back to
`catalog/v1/.../manifest.json` in the object-store bucket. Database and bucket
credentials stay in Vercel environment variables and are never sent to the
browser.

The hourly stats API reads aggregate rows from Postgres/Neon. The database URL
also stays in Vercel environment variables and is never sent to the browser.
The expected table is keyed by `(instrument, date, hour)` and includes trade
counts, base/notional volume, aggressor-side buy/sell notional,
`avg_bbo_spread_bps`, fixed-notional depth-spread bps, start/min/max trade
price, and packet/update counts.

## Vercel

Project: `mf-exp/algo-trading-data`

Public URL: <https://algo-trading-md-zeta.vercel.app>

Set the Vercel Root Directory to `data-dashboard`. For Hetzner Object Storage,
configure these Production environment variables:

```bash
MARKET_DATA_S3_ENDPOINT=https://fsn1.your-objectstorage.com
MARKET_DATA_S3_BUCKET=your-bucket-name
MARKET_DATA_S3_REGION=fsn1
MARKET_DATA_S3_ACCESS_KEY_ID=...
MARKET_DATA_S3_SECRET_ACCESS_KEY=...
MARKET_DATA_CATALOG_PREFIX=catalog/v1
MARKET_DATA_SEGMENTS_DATABASE_URL=postgresql://...
MARKET_DATA_SEGMENTS_TABLE=market_data_segments
MARKET_STATS_DATABASE_URL=postgresql://...
MARKET_STATS_TABLE=hourly_market_stats
```

If `MARKET_DATA_S3_ENDPOINT` already includes the bucket hostname, for example
`https://your-bucket-name.fsn1.your-objectstorage.com`, the same value works and
`MARKET_DATA_S3_BUCKET` is still allowed.

## Local Test

```bash
cd data-dashboard
npm install
npm test
```

## Availability request cache

The availability page sends repeated `exchange` parameters and `summary=1` to
`/api/coverage`. Exchange filters apply before manifest downloads or database
segment queries. Filter options remain available for the full date range.
Summary responses contain market totals and compact period counts and bounds,
without file lists, stream details, or interval arrays. Repeated `family`
parameters filter summary markets on the server and recompute coverage from the
union of their intervals. Requests without `summary=1` retain full details.

Object-store listings are cached for one minute and daily manifests for five
minutes in each server process. The cache is limited to 1,024 entries and 32 MiB
of serialized values. Extending a date range reuses cached daily manifests.
Refresh sends `refresh=1` to discard that store's cache and reload current data.
