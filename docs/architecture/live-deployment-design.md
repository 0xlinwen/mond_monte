# Live Deployment Design

## Table of Contents

- [1. Services](#1-services)
- [2. Server Classes](#2-server-classes)
- [3. Data Flow](#3-data-flow)
- [4. Live Fanout Transport](#4-live-fanout-transport)
- [5. Subject Model](#5-subject-model)
- [6. Normalized Envelope](#6-normalized-envelope)
- [7. Strategy Lifecycle](#7-strategy-lifecycle)
- [8. Archiver Lifecycle](#8-archiver-lifecycle)
- [9. Production To Historical Data Movement](#9-production-to-historical-data-movement)
  - [Historical Backpopulation for On-Chain Feeds](#historical-backpopulation-for-on-chain-feeds)
- [10. Deployment Shapes](#10-deployment-shapes)
  - [Single-Server Minimum](#single-server-minimum)
  - [Split Production And Historical](#split-production-and-historical)
  - [Provider Notes](#provider-notes)
- [11. Reliability Rules](#11-reliability-rules)
- [12. Implementation Plan](#12-implementation-plan)
- [13. Open Questions](#13-open-questions)

This document describes the target deployment model for running continuous
market data capture, live strategies, and historical research services.

The design goal is to capture each live exchange feed once, fan it out to any
number of live strategies, persist it for historical replay, and keep historical
research load away from production strategy processes.

This is a target design. Some current binaries already implement parts of the
capture and replay paths, but the full live feed publisher, durable fanout, and
deployment automation are planned work.

## 1. Services

The system is split into four service types.

| Service | Responsibility | Runtime Pattern |
| --- | --- | --- |
| Market Data Listener, also called Feed Publisher | Connects to exchange live feeds, normalizes packets, maintains feed state, publishes updates, serves current snapshots. | Long-running production process. |
| Data Archiver | Consumes market data from the publisher's durable path and writes normalized Avro files. | Long-running production process. |
| Live Strategy Runner | Consumes selected live feeds, computes signals, sends orders. One process per strategy. | Starts and stops independently. |
| Historical Service | Runs historical Strategy Runner jobs or Signal Dump jobs over persisted market data. | Batch or service process on historical hosts. |

The Market Data Listener should be separate from the Data Archiver and Live
Strategy Runner. This avoids duplicate exchange subscriptions when several live
strategies need the same feeds.

The publisher must not contain strategy-specific logic. Its job is accurate
market capture, normalization, local feed state, snapshot serving, fanout, and
operational health.

## 2. Server Classes

Servers are grouped by workload type.

| Server Class | Runs | Primary Concern |
| --- | --- | --- |
| Production | Feed publishers, data archivers, live strategy runners. | Low latency and continuous capture. |
| Historical | Historical strategy runs, Signal Dump jobs, research services. | Throughput and isolation from production. |

The minimum deployment can be a single server running everything. The more
likely deployment is one production server or production group, plus one
historical server or historical group. Historical jobs should not read production
disks or talk to production-only processes directly.

## 3. Data Flow

Live market data has two separate downstream paths:

1. A low-latency live path for strategy fanout.
2. A durable archive path for data completeness.

```mermaid
flowchart LR
    Exchange["Exchange WebSocket / RPC"] --> Publisher["Market Data Listener / Feed Publisher"]

    Publisher --> LiveBus["Low-Latency Live Bus"]
    LiveBus --> Strategy1["Live Strategy Runner 1"]
    LiveBus --> Strategy2["Live Strategy Runner 2"]

    Publisher --> Durable["Durable Stream or Local WAL"]
    Durable --> Archiver["Data Archiver"]
    Archiver --> Files["Closed Avro Segments"]
    Files --> ObjectStore["Object Storage"]
    ObjectStore --> Hist1["Historical Server Cache"]
    ObjectStore --> Hist2["Historical Server Cache"]
    Hist1 --> Jobs1["Historical Jobs"]
    Hist2 --> Jobs2["Historical Jobs"]
```

The live path should not wait for Avro writes, object storage uploads,
replication, or durable acknowledgements. The archiver path may lag by
milliseconds or seconds, but it must be complete and observable.

## 4. Live Fanout Transport

For live strategy listeners, the transport should prioritize latency and
dynamic subscriptions.

Expected rough latency hierarchy:

| Transport | Approximate Same-Host Latency | Role |
| --- | ---: | --- |
| In-process callbacks | sub-us to a few us | Lowest latency, but no process isolation. |
| Shared-memory ring buffer | single-digit to tens of us | Future low-latency option. |
| Unix socket or custom TCP loopback | tens to low hundreds of us | Simple local fanout option. |
| Core NATS | sub-ms in normal deployments | Good first production fanout choice. |
| NATS JetStream | sub-ms to ms+, depending storage and ack policy | Archive or replay path, not the strategy hot path. |
| Kafka or Redpanda | ms-level, often more with batching and durability | Durable log infrastructure, not preferred for live strategy fanout. |

Core NATS is a good default for the live strategy path because it provides
subject-based pub/sub, dynamic subscriptions, and low operational complexity.
NATS describes Core NATS as best-effort pub/sub and JetStream as the persistence
and replay layer. See:

- [Core NATS](https://docs.nats.io/nats-concepts/core-nats)
- [Subject-Based Messaging](https://docs.nats.io/nats-concepts/subjects)
- [JetStream](https://docs.nats.io/nats-concepts/jetstream)

If the system later needs tens of microseconds of local fanout latency, the live
path can be replaced with a shared-memory ring buffer or custom IPC protocol
without changing the archive path.

## 5. Subject Model

The publisher emits one subject per exchange, instrument, and channel. The
channel is a sub-instrument stream namespace, not the market data event type.
In practice, ordinary books and trades should usually share the `default`
channel. Other channels can be used later for alternative data streams.

A simple subject schema is:

```text
md.<exchange>.<instrument>.<channel>
```

Examples:

```text
md.kuru.monusdc.default
md.coinbase.monusd.default
md.hyperliquid.mon.default
```

Book updates, trade updates, snapshots, heartbeats, and similar packet types are
distinguished inside the normalized message envelope, for example with
`packet_type` and typed update payloads.

Publishers should publish to fully specified subjects. Strategies subscribe to
the subjects they need. Wildcards are useful for monitoring, debugging, and
generic archiver configurations, but strategy configs should usually list their
required feeds explicitly.

Queue groups should not be used for live strategy feed delivery. Queue groups
load-balance messages across consumers, but every subscribed strategy needs every
market data update for its feeds.

NATS can route live subscriptions dynamically, but it should not be the source
of truth for desired service topology. Strategy-to-feed requirements should live
in this system's deployment config or catalog. NATS monitoring endpoints such as
`/connz?subs=1` and `/subsz` can be used to inspect actual runtime subscriptions.
See [NATS Monitoring](https://docs.nats.io/running-a-nats-service/nats_admin/monitoring).

## 6. Normalized Envelope

Core NATS live publishing and JetStream archive publishing should use the same
normalized envelope. The publisher should emit one envelope per source packet or
normalized packet, not one message per book level or trade. This preserves
packet boundaries for replay, signal callbacks, impulse zeroing, and debugging.

The envelope is a small universal wrapper around typed market data updates:

```rust
struct MarketDataEnvelopeV1 {
    schema_version: u16,

    feed_id: String,             // "KURU.MONUSDC.default"
    exchange: String,            // "KURU"
    instrument: String,          // "MONUSDC"
    market_type: Option<String>, // spot, usdm, linear, swap, etc.
    channel: String,             // usually "default"

    publisher_sequence: u64,     // monotonic per feed_id
    publisher_session_id: String,

    packet_type: PacketType,     // Data, Snapshot, Heartbeat, Status
    event_ts_ns: Option<i64>,
    received_ts_ns: i64,
    normalized_ts_ns: i64,
    published_ts_ns: Option<i64>,

    source: SourceAttrs,
    updates: Vec<NormalizedUpdate>,
}
```

`market_type` must not be encoded in `channel`. For example, spot and perpetual
markets should have distinct instruments or `market_type` values, while ordinary
books and trades remain on the `default` channel.

```rust
enum PacketType {
    Data,
    Snapshot,
    Heartbeat,
    Status,
}

struct SourceAttrs {
    source_sequence: Option<String>,
    source_message_id: Option<String>,
    source_connection_id: Option<String>,

    block_number: Option<u64>,
    transaction_index: Option<u64>,
    log_index: Option<u64>,
    transaction_hash: Option<String>,

    raw_exchange_ts_ns: Option<i64>,
}
```

Source identifiers and source sequences are strings in the normalized envelope
because exchanges disagree on integer widths and id formats.

```rust
enum NormalizedUpdate {
    BookSnapshot(BookSnapshotUpdate),
    BookDelta(BookDeltaUpdate),
    Trade(TradeUpdate),
}
```

`BookSnapshot` replaces the current book view for the feed. It is used for
explicit snapshots and for sources that publish full or partial book replacement
events. `BookDelta` is used for price-level or order-level deltas.
Publisher-level status messages, where present in the live envelope, are
telemetry for consumers such as the viewer. They are not engine
`MarketDataUpdatePayload` values.

```rust
struct BookSnapshotUpdate {
    book_type: BookType, // LevelBook or OrderBook
    bids: Vec<BookLevel>,
    asks: Vec<BookLevel>,
}

struct BookDeltaUpdate {
    side: Side,
    price: f64,
    qty_before: Option<f64>,
    qty_after: f64,

    level: Option<u32>,
}

struct OrderBookDeltaUpdate {
    book_update: BookDeltaUpdate,
    order_id: String,
    order_qty_after: f64,
    previous_order_side: Option<Side>,
    previous_order_price: Option<f64>,
}

struct TradeUpdate {
    side: Side,
    price: f64,
    quantity: f64,
    trade_id: Option<String>,
}
```

Trade side semantics must be documented per exchange adapter. When the source
reports aggressor side, `side` should be aggressor side. When the source only
identifies maker/resting side, the adapter must either normalize to aggressor
side or explicitly document the exchange-specific interpretation.

Sequencing rules:

- `publisher_sequence` increments once per envelope, not once per update.
- `publisher_sequence` is monotonic per `feed_id`.
- `publisher_session_id` changes when the publisher process restarts.
- `updates` are ordered and must be applied in order.
- One envelope has one replay timestamp, `event_ts_ns`.
- If one exchange websocket message contains multiple event timestamps, the
  publisher should split it into multiple envelopes.
- A consumer that detects a sequence gap must mark that feed invalid and resync
  from a publisher-owned snapshot.

Current exchange mappings:

| Exchange | Source Shape | Envelope Mapping |
| --- | --- | --- |
| Coinbase | `Snapshot`, `L2Update`, `Trade`, writer sequence, optional source sequence. | `Snapshot -> BookSnapshot`, `L2Update -> BookDelta[]`, `Trade -> Trade`. |
| Binance | Coinbase-like L2/trade shape plus market category. | Same as Coinbase, with category in `market_type` or `source`. |
| Bybit | `Snapshot`, `L2Update`, `Trade`, cross sequence and update id when present. | Same as Coinbase, with `source_sequence` and `source_message_id` populated where useful. |
| OKX | `Snapshot`, `L2Update`, `Trade`, book sequence when present. | Same as Coinbase, with `source_sequence` populated when present. |
| Hyperliquid | `L2Book`, `Bbo`, `Trade`. | `L2Book -> BookSnapshot`; `Bbo ->` publisher applies BBO to local book and emits `BookSnapshot` if changed; `Trade -> Trade`. |
| Kuru | Snapshot plus order-level `OrderCreated`, `OrderCanceled`, `Trade`, with blockchain attrs. | Snapshot -> `BookSnapshot`; create/cancel -> `BookDelta`; trade -> `BookDelta + Trade` in the same envelope; blockchain attrs in `source`. |

## 7. Strategy Lifecycle

Feed publishers are expected to run continuously. Strategy runners may be
started, stopped, and deployed independently.

Adding a new strategy should not require restarting a feed publisher. The new
strategy connects to the live bus, subscribes to its required subjects, and
starts receiving future messages.

The key lifecycle issue is startup state. A strategy that starts after the feed
has been running cannot safely apply incremental book updates until it has a
valid current book.

Each feed publisher should build and maintain the current book for every feed it
publishes. It should also serve snapshots directly. A separate snapshot process
may be useful later as a read replica, but it should not be the canonical source
for live strategy bootstrap.

Each feed publisher should support a snapshot bootstrap protocol:

1. Strategy connects and subscribes to live update subjects.
2. Strategy buffers live updates but does not trade yet.
3. Strategy requests the current feed snapshot from the publisher.
4. Snapshot includes the publisher sequence number used to build it.
5. Strategy applies buffered updates with sequence greater than the snapshot
   sequence.
6. Strategy marks the feed live and allows trading.

Snapshots should be served by the feed publisher through NATS request-reply for
the first implementation. A separate local service endpoint can be added later
if snapshot payloads become too large for the live NATS deployment. Snapshot
responses must include the publisher sequence number that corresponds to the
returned book. The snapshot handler should not block exchange packet ingestion
or live publishing for expensive work; it should read from a cheap, bounded
snapshot view of the publisher's current feed state.

Every market data update should include enough metadata to detect gaps and stale
feeds:

```text
feed_id
exchange
instrument
channel
packet_type
publisher_sequence
exchange_sequence, if available
exchange_event_ts, if available
listener_recv_ns
```

If a strategy sees a sequence gap, falls behind, or reconnects after missing
messages, it should mark the affected feed invalid and resync from snapshot
before trading from that feed again.

## 8. Archiver Lifecycle

The archiver is a completeness-oriented consumer. It should not be just another
best-effort Core NATS subscriber unless data loss is explicitly acceptable.

Preferred archive path options:

| Option | How The Archiver Listens | Tradeoff |
| --- | --- | --- |
| Publisher-local WAL | Tails a local append-only log. | Fast and simple, but custom replay and retention logic. |
| NATS JetStream | Durable consumer with explicit acknowledgements. | Good default, built-in replay and consumer offsets. |
| Kafka or Redpanda | Consumes durable topic partitions. | Strong log model, but heavier operational footprint. |

The initial implementation should use:

- Core NATS for live strategy fanout.
- NATS JetStream for archive durability.

The archiver should consume the same logical feed subjects as strategies, but
through a durable mechanism. For JetStream, one possible setup is:

```text
stream: MARKET_DATA
subjects:
  md.*.*.*

durable consumer:
  name: archiver-kuru-monusdc-default
  filter subjects:
    md.kuru.monusdc.default
```

The archiver should acknowledge a message only after the update is safely
included in a durable local segment or closed Avro file. If the archiver crashes,
it resumes from the durable consumer offset or WAL position.

The archiver should write closed, immutable file segments. Active files should
be distinguishable from complete files.

```text
market_data/
  KURU/
    MONUSDC/
      default/
        2026-06-20/
          part-000001.avro.tmp
          part-000001.avro
          _manifest.json
```

The exact path schema can match the current repository's exchange-specific
layout, but the important properties are:

- Files are append-only while open.
- Closed files are immutable.
- Readers do not consume active files unless explicitly configured to do so.
- Manifests record complete segments, time ranges, counts, and checksums.
- Object storage receives only complete files and manifests.

The archiver should archive the normalized update stream, not reconstructed
truth from feed state. Order books can be rebuilt later by replaying the
archived stream.

## 9. Production To Historical Data Movement

Production servers should not push data directly to specific historical
servers as the primary abstraction. The canonical archive should be configurable
S3-compatible object storage.

```text
Production Archiver
  -> object storage
  -> manifest/catalog
  -> Historical Server local caches
```

The object storage bucket name, endpoint, region/location, credentials, and key
prefix must be deployment config. Multiple teams may deploy independent copies
of the system, so the bucket name must not be hard-coded.

For Hetzner deployments, use Hetzner Object Storage as the canonical archive.
It is S3-compatible and matches the immutable closed-segment model well. The
same object-storage abstraction should also work with AWS S3, Cloudflare R2,
Backblaze B2, or self-hosted MinIO.

Postgres is the hot catalog for completed segment availability. Capture writers
write a durable local segment event after a finalized Avro file is renamed to
`STARTNS_ENDNS.avro`. The independent `algo-mm-spool-ingest.service` imports
those events into `market_data_segments`. Its timer runs one minute after each
completed run. A spool lock prevents overlapping runs of the ingestion script.
The separate `algo-mm-catalog-upload.service` uploads pending database rows and
updates their status after each successful object copy. A long upload batch does
not block new metadata from entering Postgres. A database row can therefore refer
to a local file that is not yet uploaded; its status distinguishes these states.
This avoids a full manifest rebuild on the frequent live path.

Missing-file events remain in the spool retry queue while valid events are
imported. Database and permission failures still fail the ingestion run. See
[Deployment operations](../operations/deployment.md#missing-segment-files).

Manifest files in object storage are the cold, portable catalog format. Each
partition has a manifest that lists completed segments, time ranges, counts,
checksums, and writer metadata. The daily export job produces these manifests
from uploaded and verified Postgres rows. By default it exports yesterday's UTC
date. Older dates uploaded later need an explicit manifest export for those dates;
separating ingestion from uploads does not add historical manifest catch-up.

The manifest builder still exists as a repair and compatibility tool. The
Python `market_data_catalog` module has a script entrypoint at
`scripts/market_data/catalog.py`. It scans a `MARKET_DATA_ROOT` and writes
manifests under the positional catalog hierarchy:

```text
catalog/
  KURU/
    MONUSDC/
      default/
        2026-06-20/
          manifest.json
```

Example:

```sh
PYTHONPATH=src python scripts/market_data/catalog.py build \
  --market-data-root /data/market_data \
  --catalog-root /srv/algo-mm-catalog
```

The builder loads checked-in market-data configs by default so exchange-specific
path components such as Kuru market addresses, Hyperliquid coins, OKX instrument
ids, and Perpl market ids map back to the replay instrument ids. Extra configs
can be supplied with repeated `--market-data-config` flags. Use
`--no-default-configs` when building against an isolated test config.

The builder includes active `STARTNS.avro` files by default and marks them
`closed=false`. Use `--closed-only` when generating a production catalog that
should include only finalized `STARTNS_STOPNS.avro` files.

The object-storage sync implementation is the Python `market_data_sync` module,
with a script entrypoint at `scripts/market_data/sync.py`. It uses `rclone` as
the first provider-neutral object-storage adapter. For Hetzner, configure an
S3-compatible rclone remote and pass the remote bucket explicitly.

Ingest finalized segment events into Postgres:

```sh
PYTHONPATH=src python scripts/market_data/metadata_db.py ingest-spool \
  --market-data-root /data/market_data \
  --spool-root /data/algo-mm-segment-spool \
  --data-prefix market-data/v1 \
  --table-name market_data_segments
```

Upload pending Postgres rows:

```sh
PYTHONPATH=src python scripts/market_data/sync.py upload-db \
  --remote hetzner:team-market-data \
  --data-prefix market-data/v1 \
  --table-name market_data_segments \
  --execute
```

The uploader selects `closed_local`, `upload_pending`, and `uploading` rows by
default. It marks a row `uploading` before the copy and `uploaded` after the
copy succeeds, so progress is durable after each file.

The daily manifest export is a cold path. It reads uploaded and verified rows
from Postgres, writes local `manifest.json` files, then uploads only those
manifests:

```sh
PYTHONPATH=src python scripts/market_data/metadata_db.py export-manifests \
  --market-data-root /data/market_data \
  --catalog-root /srv/algo-mm-catalog \
  --date 2026-06-20 \
  --data-prefix market-data/v1 \
  --table-name market_data_segments

PYTHONPATH=src python scripts/market_data/sync.py upload-manifests \
  --catalog-root /srv/algo-mm-catalog \
  --remote hetzner:team-market-data \
  --catalog-prefix catalog/v1 \
  --execute
```

The legacy manifest-driven upload remains available for deployments that do not
set `MARKET_DATA_SEGMENTS_DATABASE_URL`:

```sh
PYTHONPATH=src python scripts/market_data/sync.py upload \
  --market-data-root /data/market_data \
  --catalog-root /srv/algo-mm-catalog \
  --remote hetzner:team-market-data \
  --data-prefix market-data/v1 \
  --catalog-prefix catalog/v1 \
  --execute
```

By default, active `STARTNS.avro` segments are not uploaded and manifests are
rewritten in-flight to include only uploaded segments. Use `--include-active`
only for development or explicit active-file replication.

The legacy upload keeps a local segment state file at
`CATALOG_ROOT/upload-state.json` by default. After a segment has been uploaded,
later runs skip that segment before invoking `rclone` when the remote path, byte
size, and sha256 still match. Use `--state-path` to place the state file
elsewhere, or `--no-upload-state` for a full reconciliation pass.

Fetch a partition onto a historical server:

```sh
PYTHONPATH=src python scripts/market_data/sync.py fetch-partition \
  --market-data-root /data/market_data \
  --catalog-root /srv/algo-mm-catalog \
  --remote hetzner:team-market-data \
  --partition KURU/MONUSDC/default/2026-06-20 \
  --execute
```

If the local manifest is missing, `fetch-partition` first fetches the remote
manifest. Rerun the command after that, or use `--refresh-manifest` when the
local manifest should be replaced before planning segment downloads. Downloaded
segments are verified against manifest sha256 values.

### Historical Backpopulation for On-Chain Feeds

Kuru and Perpl can be backpopulated from Monad RPC logs. The v1 supervisor is
the Python `market_data_backfill` module, with a script entrypoint at
`scripts/market_data/backfill.py`. It shares the staging, finalization,
promotion, catalog, and upload logic across both exchanges, while keeping only
the writer binary and config environment exchange-specific.

Backfill runs must be separate from live capture runs:

- use a backfill-specific checkpoint, never the live service checkpoint
- set both `START_BLOCK` and `END_BLOCK`; live Kuru/Perpl capture omits
  `END_BLOCK` and resumes from its checkpoint
- write into a staging root first
- finalize active Avro files before promotion
- promote closed segments into `MARKET_DATA_ROOT`
- rebuild the closed-only catalog and upload to object storage

Because Kuru and Perpl are order-book feeds, a backfill needs a book-state
warmup source. Provide either a seed checkpoint or an explicit replay start
block that is early enough to reconstruct resting orders. Use `--no-warmup`
only for diagnostics or event-only output where an incomplete starting book is
acceptable.

Example Kuru backfill:

```sh
PYTHONPATH=/srv/algo-mm/src python3 /srv/algo-mm/scripts/market_data/backfill.py run \
  --exchange kuru \
  --start 2026-06-20T00:00:00Z \
  --end 2026-06-20T03:00:00Z \
  --replay-start-block <block-with-valid-book-state> \
  --market-data-root /data/market_data \
  --staging-root /data/backfill-staging \
  --repo-root /srv/algo-mm \
  --binary-dir /srv/algo-mm/target/release \
  --catalog-root /data/algo-mm-catalog \
  --remote hetzner:team-market-data
```

Example Perpl backfill:

```sh
PYTHONPATH=/srv/algo-mm/src python3 /srv/algo-mm/scripts/market_data/backfill.py run \
  --exchange perpl \
  --start 2026-06-20T00:00:00Z \
  --end 2026-06-20T03:00:00Z \
  --seed-checkpoint /data/market_data/perpl/checkpoints/perpl-known-good.checkpoint.json \
  --market-data-root /data/market_data \
  --staging-root /data/backfill-staging \
  --repo-root /srv/algo-mm \
  --binary-dir /srv/algo-mm/target/release \
  --catalog-root /data/algo-mm-catalog \
  --remote hetzner:team-market-data
```

Use the `plan` subcommand with the same arguments to inspect commands, explicit
writer environment, staging paths, and block ranges without executing the run.

Historical servers maintain local caches of partitions they need. Object
storage is the source of truth. If a historical server dies, the data is not
lost and another server can fetch the needed partitions.

A practical partition scheme is by exchange, instrument, channel, and UTC day:

```text
exchange
instrument
channel
date
```

Day-based assignment is a good scheduling heuristic, but should not be the
source of truth. The catalog should know which partitions exist in object
storage and which historical servers currently cache them.

Example catalog records:

```text
KURU.MONUSDC / 2026-06-20 -> object path X
KURU.MONUSDC / 2026-06-20 -> cached on historical-1
KURU.MONUSDC / 2026-06-19 -> cached on historical-2
```

When a research job needs many days, the historical dispatch tool can split the
work by day and send each shard to a server that already has that day's data. If
no server has a needed partition, the dispatch tool assigns one to download it
from object storage.

The first scheduler implementation should be simple command-line dispatch. A CLI
should resolve manifests, split jobs by day, choose historical servers based on
known cache locality, and launch jobs remotely. There should be no always-on
scheduler service in the first deployment.

Example:

```text
historical-dispatch signal-dump \
  --instrument KURU.MONUSDC \
  --channel default \
  --start 2026-06-01T00:00:00Z \
  --end 2026-06-07T00:00:00Z
```

The job description format should still be explicit and durable enough to reuse
later if pull-based workers or a central assignment service are added.

The v1 implementation is the Python `historical_dispatch` module, with a script
entrypoint at `scripts/capture/historical_dispatch.py`. It is dry-run by default and only
launches jobs when `--execute` is supplied. A starter config is checked in at
`deploy/historical-dispatch.json.example`.

Example config:

```json
{
  "catalog_root": "/srv/algo-mm-catalog",
  "default_channel": "default",
  "signal_dump_command": "cargo run -q -p algo-mm-signal-dump --bin signal_dump --",
  "ssh_args": ["-o", "BatchMode=yes"],
  "servers": [
    {
      "name": "historical-1",
      "host": "historical-1.internal",
      "user": "algo",
      "repo_path": "/srv/algo-mm",
      "market_data_root": "/data/market_data",
      "market_data_config": "/srv/algo-mm/crates/market_data/config/kuru-market-data.json",
      "output_root": "/data/historical_outputs",
      "cached_partitions": [
        "KURU.MONUSDC/default/2026-06-20"
      ]
    }
  ]
}
```

Dry-run:

```sh
PYTHONPATH=src python scripts/capture/historical_dispatch.py signal-dump \
  --config deploy/historical-dispatch.json \
  --spec research/specs/kuru-signal-dump.json \
  --instrument KURU.MONUSDC \
  --channel default \
  --start 2026-06-01T00:00:00Z \
  --end 2026-06-07T00:00:00Z
```

Execute the generated plan:

```sh
PYTHONPATH=src python scripts/capture/historical_dispatch.py signal-dump \
  --config deploy/historical-dispatch.json \
  --spec research/specs/kuru-signal-dump.json \
  --instrument KURU.MONUSDC \
  --channel default \
  --start 2026-06-01T00:00:00Z \
  --end 2026-06-07T00:00:00Z \
  --execute
```

The dispatcher sends a generated per-shard DataCapture spec to `signal_dump`
over stdin and passes each shard's output path on the command line. If a job is
split across several days, each shard gets its own `init_ts`, `start_ts`, and
`end_ts`. Stateful signals that need cross-day warmup should use
`--init-lookback-seconds` or run as a single shard until the historical worker
model supports persisted cross-shard state.

For notebook-driven research, the v1 implementation also includes the Python
`historical_research` helper and `scripts/capture/historical_research.py` entrypoint. This
is intended for the common flow where data has been captured and uploaded, and a
researcher wants to run a signal dump over that captured interval from Jupyter.
The helper can:

- compute the catalog/object-store partitions needed for a set of instruments
  and a UTC time range.
- fetch missing local manifests and segment files from object storage through
  `rclone`.
- run the existing Rust `signal_dump` binary using a normal Python
  `DataCaptureSpec`.

Minimal notebook example:

```python
from algo_trading.capture import BookSampler, DataCaptureSpec, TimeLookahead
from algo_trading.capture.historical_research import HistoricalResearchClient, HistoricalResearchConfig
from algo_trading.signals import Midpoint

client = HistoricalResearchClient(
    HistoricalResearchConfig(
        market_data_root="/data/market_data",
        catalog_root="/data/algo-mm-catalog",
        remote="hetzner:team-market-data",
    )
)

instrument = "COINBASE.MONUSD"
mid = Midpoint(instrument)

spec = DataCaptureSpec(
    signals=[mid],
    capture_signals=[mid],
    lookaheads=[TimeLookahead(mid, seconds=1.0)],
    samplers=[BookSampler(instrument, bbo_price_only=True)],
    start_ts="2026-06-20T00:00:00Z",
    end_ts="2026-06-20T00:05:00Z",
)

client.signal_dump(spec, output_path="coinbase_monusd_midpoint.csv")
```

The helper fetches the required partitions by default before running the signal
dump. For dry-run inspection, use `client.prefetch(..., execute=False)` or:

```sh
PYTHONPATH=src python scripts/capture/historical_research.py partitions \
  --instrument COINBASE.MONUSD \
  --start 2026-06-20T00:00:00Z \
  --end 2026-06-20T00:05:00Z
```

Historical caches should be append-only by default. Market data continues to be
valuable, so the normal operating model is to let local caches grow and add disk
capacity when needed. Eviction support may still be useful as an operational
tool, but it should be explicit/manual or guarded by operator-configured
policies rather than automatic default behavior.

If eviction is enabled later, it should respect active job leases and pinned
partitions, and should prefer least-recently-used whole-day partitions.

## 10. Deployment Shapes

### Single-Server Minimum

One server can run:

- Feed publisher.
- Data archiver.
- Live strategy runners.
- Historical jobs.
- Local market data root.

This is the simplest setup and is useful for development or small deployments.
It has weak isolation: historical jobs can interfere with production CPU, disk,
and network.

### Split Production And Historical

A more robust setup uses:

- One or more production servers for live publisher, archiver, and strategies.
- One or more historical servers for research, signal dump, and historical
  strategy replay.
- Object storage as the canonical archive.
- Local caches on historical servers.

This prevents historical jobs from competing with production strategy processes.

### Provider Notes

The deployment tooling should use a provider-neutral module layout, with
Hetzner as the first concrete provider implementation:

- Terraform or OpenTofu for machines, volumes, firewalls, object storage, and
  DNS.
- Cloud-init or Ansible for host bootstrap.
- Systemd or Docker Compose for service supervision.
- Provider-specific modules for AWS, Hetzner, and other clouds.

AWS is usually better for managed primitives, IAM, observability, and enterprise
deployment expectations. Hetzner is usually better for simple and inexpensive
VM-heavy deployments. The core service design should work on either.

The v1 host-service scaffolding is generated by the Python `deployment_services`
module, with a script entrypoint at `scripts/deployment/services.py`. It writes a
deployment bundle containing:

- systemd capture units, one per configured exchange writer.
- a separate spool ingestion oneshot service and one-minute timer.
- an object-storage upload oneshot service and periodic timer.
- a daily manifest export service and timer.
- an optional daily hourly market-stats oneshot service and timer.
- an example environment file.
- a small install README.

Example:

```sh
PYTHONPATH=src python scripts/deployment/services.py generate \
  --config deploy/production-services.json.example \
  --output-dir /tmp/algo-mm-production-services
```

Validate a production service config against a local checkout before deploying:

```sh
PYTHONPATH=src python scripts/deployment/services.py validate \
  --config deploy/production-services.json \
  --repo-root .
```

The example config at `deploy/production-services.json.example` is intentionally
provider-neutral except for the sample rclone remote name. On a Hetzner host,
configure rclone with a Hetzner Object Storage S3-compatible remote, set the
deployment bucket in the config or `/etc/algo-mm/algo-mm.env`, build release
binaries, then enable the generated capture units, `algo-mm-spool-ingest.timer`,
`algo-mm-catalog-upload.timer`, and `algo-mm-manifest-export.timer`.
When `market_stats_job.enabled` is true, also enable
`algo-mm-hourly-market-stats.timer`. That timer runs yesterday's UTC date by
default and writes `hourly-market-stats-YYYY-MM-DD.csv` or `.json` under the
configured `output_root`. Set `ALGO_MM_STATS_DATE=YYYY-MM-DD` on the service
environment for a manual one-day rerun.
See [Market Stats](../core-workflow/market-stats.md) for metric definitions, local and
remote commands, database loading, and dashboard configuration.
When `market_stats_job.database_upload` is true, the same job upserts the CSV
into Postgres/Neon after writing it locally. Store the connection URI in
`MARKET_STATS_DATABASE_URL` or the configured `database_url_env` inside
`/etc/algo-mm/algo-mm.env`; the generated loader passes that secret to `psql`
through the environment rather than as a command-line argument. The CSV remains
the replayable intermediate if a database upload needs to be retried. For
intentional schema resets, run `scripts/market_data/hourly_market_stats_db.py upsert` once
with `--replace-table`; the generated daily job does non-destructive upserts.

The v1 host installer is generated by the Python `deployment_hosts` module, with
a script entrypoint at `scripts/deployment/hosts.py`. It assumes an SSH-reachable
Debian/Ubuntu-style host, which is the normal Hetzner Cloud starting point, and
performs the host-level steps around the service bundle:

- install OS packages needed to build and run the Rust/Python tooling.
- create the service user, market-data root, catalog root, and config
  directories.
- install Rust through `rustup` at the configured toolchain.
- clone or update the repository when `repo_url` is configured.
- upload the production services JSON and optional rclone config.
- build the release market-data binaries.
- generate and install systemd units.
- enable the spool ingestion, catalog upload, and manifest export timers and,
  optionally, capture services.

Example host config:

```json
{
  "host": "203.0.113.10",
  "ssh_user": "root",
  "repo_url": "git@github.com:your-org/algo-mm.git",
  "branch": "main",
  "local_services_config_path": "deploy/production-services.json",
  "local_rclone_config_path": "rclone.conf",
  "enable_capture_services": true
}
```

Dry-run the SSH/SCP plan first:

```sh
PYTHONPATH=src python scripts/deployment/hosts.py \
  --host-config deploy/production-host.json \
  --services-config deploy/production-services.json
```

Execute it after reviewing the generated commands:

```sh
PYTHONPATH=src python scripts/deployment/hosts.py \
  --host-config deploy/production-host.json \
  --services-config deploy/production-services.json \
  --execute
```

For a fresh Hetzner box, the practical credential inputs are:

- SSH host, user, port, and SSH key availability from the local machine.
- Git access from the server, or a pre-existing checkout at `repo_path`.
- Hetzner Object Storage bucket name.
- Hetzner Object Storage access key and secret in an rclone config file.

The rclone remote name and bucket remain configurable; nothing in the deployment
tooling assumes a globally unique bucket name.

The checked-in files are templates. For a real deployment, copy them to ignored
local files and fill in host, bucket, and secret values:

```sh
cp deploy/production-host.json.example deploy/production-host.json
cp deploy/production-services.json.example deploy/production-services.json
cp deploy/rclone.conf.example deploy/rclone.conf
```

The real files are ignored by git.

## 11. Reliability Rules

The live strategy path should target sub-ms local fanout latency, but public
exchange websocket latency will usually dominate local IPC latency. The system
should measure receive latency and jitter rather than guessing.

Each packet should carry timestamps where available:

```text
exchange_event_ts
listener_recv_ns
post_parse_ns
publish_ns
strategy_recv_ns
```

Core reliability rules:

- Live strategy delivery must not block on archive upload.
- Archive completeness must not depend on a best-effort subscriber staying
  connected.
- Every per-feed update stream must have a monotonic publisher sequence.
- Strategies and archivers must detect sequence gaps.
- Feed publishers must expose current snapshots for strategy bootstrap.
- Slow consumers must be visible in metrics and alerts.
- NATS monitoring ports must not be exposed publicly.
- Object storage should receive only completed immutable segments.

## 12. Implementation Plan

1. Define the normalized live packet envelope, including feed id, market type,
   channel, packet type, sequence, timestamps, source attrs, and typed updates.
2. Implement the Market Data Listener / Feed Publisher as the only live exchange
   subscriber in production.
3. Add Core NATS live publishing with subject names based on exchange,
   instrument, and channel.
4. Add a NATS request-reply snapshot API per feed for strategy bootstrap.
5. Add a durable archive path using JetStream.
6. Implement the Data Archiver as a durable consumer that writes closed Avro
   segments and manifests.
7. Add object storage upload for completed segments and manifests.
8. Add historical server cache management and a partition catalog.
9. Add a CLI historical dispatch tool that assigns historical jobs based on the
   partition catalog and cache locality.
10. Add provider-neutral deployment modules for the single-server and split
    production/historical topologies, with Hetzner as the first provider.

The current implementation covers the single-host production capture path:
systemd service generation, SSH host bootstrap/install, object-store upload, a
catalog builder, object-store fetch, historical dispatch, and notebook-driven
signal dumps. The split production/historical topology can reuse these pieces,
but still needs a small amount of orchestration glue once the actual server
layout is known.

## 13. Open Questions

- None at this level of the deployment design. Remaining decisions should be
  made during implementation against concrete module and service boundaries.
