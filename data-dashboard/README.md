# Market data availability dashboard

## Table of Contents

- [Vercel](#vercel)
- [Local Test](#local-test)
- [Hourly stats date ranges](#hourly-stats-date-ranges)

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
npm run dev
```

The local server reads the repository `.env` file and listens on
`http://127.0.0.1:8789`. Restart it after changes to API code.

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

## Hourly stats date ranges

The Stats page defaults to yesterday in UTC. Start and end dates are inclusive.
Use the date arrows to move one date, or the range arrows to move both dates.
After typing dates, select Refresh to load the range.

`/api/hourly-stats?instrument=KURU.MONUSDC&start=2026-06-19&end=2026-06-21`
returns rows in date and hour order. The old `date` parameter still selects one
day. If the range has no data, the API selects the latest available day at or
before the requested end date. If there is no earlier data, it returns no rows.

One chart shows hourly spreads for the $100, $1k, $10k, and $100k thresholds.
The vertical scale is 0–100 bps. Values above 100 bps are outside the chart,
but remain in the table and tooltips. Move the pointer over the chart to see all
four values for that hour. Keyboard users can select a chart with Tab and move
between hours with the arrow keys. Missing data appears as a gap.

Time ticks use 3-hour intervals for one day, 6-hour intervals for two days,
12-hour intervals for three or four days, and 24-hour intervals for longer
ranges. Long charts scroll horizontally to keep the tick labels readable.

A second chart shows hourly notional traded as bars on the left axis and the
hourly start price as a line on the right axis. Both axes use round tick steps
of 1, 2, or 5 times a power of ten. The notional axis starts at zero; the price
axis follows the available price range. Hover or use the arrow keys to see both
values for an hour. Missing prices leave gaps in the line.

The hourly table defaults to 100 rows per page. Use Rows per page and the
Previous/Next buttons to navigate. Charts and summary totals always use the full
selected date range. Loading a range or changing page size returns to page one.
The update time is shown beside the filters, and the instrument selector is
sized to the longest available instrument name with extra space.

Use the download icon beside the pagination controls to export all hourly rows
in the selected range as CSV, including the instrument and unformatted numeric
values. The export includes all pages.

Availability uses the same 60-day date grid and 15-day navigation as Stats.
Select two dates to set an inclusive range, or use the start/end minus and plus
buttons. Dates without data remain selectable and are not greyed out. Future
dates remain disabled.
