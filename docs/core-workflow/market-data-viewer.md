# Market Data Viewer

`market_data_viewer` is a lightweight realtime order-book viewer for the live
feed-publisher path. It subscribes to Core NATS market-data subjects, applies
normalized envelopes through `MarketDataEngine`, and serves a browser UI with
zero ladders at startup. Users add one or more ladders from the browser as feed
data arrives.

## Run Locally

```sh
cargo run -p algo-mm-market-data --bin market_data_viewer -- \
  --nats-url nats://127.0.0.1:4222 \
  --subject 'md.*.*.*' \
  --bind 127.0.0.1:8787
```

Then open `http://127.0.0.1:8787/`.

The browser UI has a global `Levels` control for the maximum number of visible
price levels per side across all ladders. It can also be initialized with a URL
parameter, for example `http://127.0.0.1:8787/?levels=20`. Added ladders are
also kept in the URL as a comma-separated `markets` parameter, so a URL like
`http://127.0.0.1:8787/?levels=20&markets=KURU.MONUSDC,BINANCE.BTCUSDT` restores
the requested books after a refresh. The frontend cannot show more levels than
the backend sends.

Useful options:

- `--subject SUBJECT` subscribes to a Core NATS subject. Pass it more than once
  for multiple feeds.
- `--clear-subjects` removes the default `md.*.*.*` subscription before adding
  explicit subjects.
- `--book-depth N` controls the levels sent to the browser. The default is 50.
- `--bind HOST:PORT` controls the HTTP/SSE frontend address.

The same values can be configured with environment variables:

- `NATS_URL` or `NATS_ADDR`
- `MARKET_DATA_VIEWER_BIND`
- `MARKET_DATA_VIEWER_SUBJECTS`, comma-separated
- `MARKET_DATA_VIEWER_BOOK_DEPTH`

## Feed Publisher Output

Live NATS publishing from the feed publishers is opt-in:

```sh
MARKET_DATA_NATS_URL=nats://127.0.0.1:4222
```

The writers append to Avro first. Only after the durable append succeeds do they
enqueue a bounded, best-effort NATS publish. If NATS is unset, unavailable, slow,
or has no subscribers, the writer continues writing Avro and drops the live copy
instead of failing capture.

## Hetzner Shape

On the first Hetzner deployment, run this on the same host as NATS and the feed
publishers:

```sh
cargo run -p algo-mm-market-data --bin market_data_viewer -- \
  --nats-url nats://127.0.0.1:4222 \
  --subject 'md.*.*.*' \
  --bind 0.0.0.0:8787
```

Put a reverse proxy with authentication in front of the HTTP port before
exposing it outside the host.

## Envelope Contract

The viewer expects the planned normalized live envelope:

```json
{
  "schema_version": 1,
  "feed_id": "KURU.MONUSDC.default",
  "exchange": "KURU",
  "instrument": "MONUSDC",
  "channel": "default",
  "publisher_sequence": 42,
  "publisher_session_id": "session-id",
  "packet_type": "Data",
  "event_ts_ns": 1780000000000000000,
  "received_ts_ns": 1780000000000000100,
  "updates": [
    {
      "type": "BookSnapshot",
      "bids": [{ "price": 1.01, "quantity": 10.0 }],
      "asks": [{ "price": 1.02, "quantity": 11.0 }]
    }
  ]
}
```

Supported update `type` values are `BookSnapshot`, `BookDelta`,
`OrderBookDelta`, `Trade`, and `Status`. The parser also accepts snake-case
field names such as `book_delta`, `qty_after`, and `publisher_sequence`.

The backend canonicalizes `exchange + instrument` into strategy-style
instrument ids like `KURU.MONUSDC`, then uses `MarketDataEngine::ensure_feed`
and `MarketDataEngine::on_packet` to maintain the same feed state a strategy
would consume.
