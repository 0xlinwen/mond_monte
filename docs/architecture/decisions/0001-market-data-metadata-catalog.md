# ADR 0001: Market Data Metadata Catalog

Status: proposed

Date: 2026-09-12

## Context

Market data capture writes Avro segment files to local disk. A sync job copies
those files to shared object storage. A dashboard and research jobs need to know
which segments exist, where they are stored, and whether they are ready for use.

The current catalog is built by scanning local Avro files and writing
`manifest.json` files. The dashboard reads those manifests from object storage.
This has caused freshness problems. A large raw-file upload backlog can delay
small manifest updates. A timed-out sync job can also lose upload progress
because upload state is written at the end of the job.

The current footprint is already large enough that full scans and serial uploads
are poor default operations:

- About 300,000 closed segment files.
- About 170 GiB of closed local Avro data.
- About 2,500 daily instrument manifests.
- About 3 to 4 GiB of new closed data over recent 3-day windows.

## Decision

Use Postgres as the live metadata catalog for market data segments.

Store one row per closed segment file. Store the local path, object key,
exchange, instrument, stream, segment time range, date, size, hash, codec, and
status. The status must distinguish local availability from object-store
availability.

Use a local durable event spool between capture writers and Postgres. Capture
writers must not depend on Postgres availability to keep writing market data.

The target flow is:

```text
capture writer closes segment
  -> writer records local durable segment event
  -> metadata ingester writes or updates Postgres
  -> uploader reads pending rows from Postgres
  -> uploader copies Avro files to object storage
  -> uploader updates Postgres after each file
  -> dashboard reads Postgres
  -> manifest exporter writes optional manifest files
```

The normal metadata path must not require a full filesystem scan. A scanner will
remain as a repair and reconciliation tool.

## Segment States

Use explicit states for storage and health:

```text
closed_local
upload_pending
uploading
uploaded
verified
quarantined
deleted_local
```

Consumers must choose the correct state for their use case. A local capture
health view can use `closed_local`. A remote research job must require
`uploaded` or `verified`.

## Tables

Create a segment table with fields like:

```text
market_data_segments
- id
- exchange
- instrument_id
- venue_symbol
- stream
- local_path
- object_key
- segment_start_ns
- segment_end_ns
- date
- byte_size
- sha256
- codec
- row_count
- status
- closed_at
- uploaded_at
- verified_at
- updated_at
```

Create an active segment table or view for open files:

```text
market_data_active_segments
- exchange
- instrument_id
- stream
- local_path
- segment_start_ns
- last_write_at
- writer_service
```

Create indexes for normal queries:

```text
(exchange, instrument_id, stream, segment_start_ns, segment_end_ns)
(date, exchange)
(status, updated_at)
(object_key)
```

Add range indexes or rollup tables only after basic queries need them.

## Manifests

Manifest files can stay as derived artifacts. They are useful for portable
object-store catalogs and offline tools.

Generate manifests from Postgres. Do not make dashboard freshness depend on
manifest upload.

If manifests include segments that are not yet in object storage, the manifest
must make that clear. Use one of these contracts:

- Only include uploaded segments.
- Include all known segments and add a storage status field.
- Publish separate prefixes for local and uploaded views.

The project must choose one contract before new consumers depend on manifests.

## Reconciliation

Run reconciliation jobs that compare:

- Local Avro files.
- Object-store Avro files.
- Postgres segment rows.
- Optional manifest files.

The reconciler should repair missing rows, mark bad states, and report drift.
Filesystem scans are allowed for this repair path.

## Consequences

Benefits:

- Dashboard freshness no longer waits behind raw file uploads.
- Upload progress is durable after each file.
- Capture jobs can query clear metadata about local and remote availability.
- Raw Avro upload can run as a slower background job.
- Manifest files become a cache or export, not the source of truth.

Costs:

- A metadata ingester must be built and operated.
- A local durable spool must be defined and monitored.
- Postgres becomes part of the metadata control plane.
- Reconciliation jobs are required to detect drift.

Risks:

- Direct database writes from capture writers can hurt capture reliability.
  Avoid this by using the local durable spool.
- A vague `available` status can cause consumer errors. Use explicit local and
  remote states.
- Manifest consumers can read paths before objects exist if the manifest
  contract is not clear.

## Alternatives Considered

### Keep Manifest Files As The Source Of Truth

This keeps the current model simple, but it does not solve freshness problems.
The dashboard can still wait behind raw data uploads or long object-store list
operations.

### Write Manifests Only At The End Of Each Day

This reduces churn, but it makes intraday coverage views stale. The dashboard
needs recent segment metadata.

### Let Capture Writers Write Directly To Postgres

This gives fast metadata, but it couples capture reliability to database
availability. A local durable event spool gives better failure behavior.

### Use Only Object Storage Listings

This avoids a database, but it makes queries slow and expensive at this file
count. It also gives poor state tracking for local-only, uploaded, verified, and
quarantined segments.

## Implementation Plan

1. Create the Postgres schema.
2. Build a one-time importer from `/data/market_data` and current manifests.
3. Add a local durable segment event spool.
4. Add a metadata ingester that reads the spool and writes Postgres.
5. Change upload workers to read pending rows and update status after each file.
6. Change the dashboard API to read Postgres.
7. Add a manifest exporter from Postgres for compatibility.
8. Add reconciliation and alerts.
