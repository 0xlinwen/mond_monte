# Market data availability dashboard

Vercel app for the bucket-backed market data availability dashboard. The public
page is served from `/` and `/coverage`; both call the serverless API route at
`/api/coverage`.

The API reads `catalog/v1/.../manifest.json` from the object-store bucket.
Bucket credentials stay in Vercel environment variables and are never sent to
the browser.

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
```

If `MARKET_DATA_S3_ENDPOINT` already includes the bucket hostname, for example
`https://your-bucket-name.fsn1.your-objectstorage.com`, the same value works and
`MARKET_DATA_S3_BUCKET` is still allowed.

## Local Test

```bash
node --test data-dashboard/tests/coverage-core.test.js
```
