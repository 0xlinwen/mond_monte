# Shadow Live Strategies

Shadow live mode runs a strategy on live feed-publisher data without sending
real orders to a venue.

It uses the same runtime config, signal graph, actor logic, post-trade action
records, and `VenueEventLoop::process_live_packet` path as live trading. The
only execution difference is the Kuru client: shadow mode generates local
accepted/cancel-accepted/modify-accepted order events and never talks to Kuru.
It does not invent fills.

## Run

Start the feed publishers with live NATS enabled:

```sh
MARKET_DATA_NATS_URL=nats://127.0.0.1:4222
```

Then run the bot on the same host:

```sh
target/release/algo_mm_bot \
  --config /path/to/runtime.json \
  --prod-strategy-id 0 \
  --shadow-live \
  --nats-url nats://127.0.0.1:4222
```

If no `--subject` is supplied, `algo_mm_bot` derives subjects from
`strategy.feeds`. For the XAUT strategy this subscribes to:

```text
md.binance.xautusdtp.default
md.kuru.xaut0usdc.default
md.okx.xauusdtp.default
```

Pass `--subject` one or more times to override the derived subjects.

## Smoke Test

Use `--max-messages 0` to validate config loading, post-trade sink opening,
strategy assembly, and NATS subject derivation without connecting to NATS:

```sh
target/release/algo_mm_bot \
  --config /path/to/runtime.json \
  --shadow-live \
  --max-messages 0
```

For a finite live smoke test, pass a positive `--max-messages`. The process
prints a summary with packet counts, order requests, action records, fills, and
last event timestamps by instrument before exiting.

## Records

Shadow live writes action records to the configured `post_trade.jsonl_path`.
Because it never creates fills, fill records should remain empty unless a later
shadow execution model explicitly adds simulated fills.
