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
  --strategy /path/to/strategy.json \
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

Live strategy modes load stopped by default. Pass `--start-running` only when
the strategy should load in `Normal` mode immediately.

## Smoke Test

Use `--max-messages 0` to validate config loading, post-trade sink opening,
strategy assembly, and NATS subject derivation without connecting to NATS:

```sh
target/release/algo_mm_bot \
  --config /path/to/runtime.json \
  --strategy /path/to/strategy.json \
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

## Kuru Live

Real Kuru execution uses the same market-data loop as shadow mode, but swaps in
the on-chain Kuru client. Keep each strategy's runtime config and secrets in a
dedicated host-local directory:

```text
/data/runtime/kuru_xaut0usdc/qty_0p002_edge_2bps/
  strategy.json
  runtime.json
  secrets.env
```

`strategy.json` is the behavior-only strategy definition shared by simulation
and prod. It contains Actors, Signals, feeds, PnL valuation, and PnL monitor
parameters. Its canonical JSON hash is the strategy identity to compare across
simulation and live runs.

`runtime.json` is the non-secret prod wrapper. It contains prod/runtime concerns
such as venue address, post-trade output paths, tick size, and live order
guardrails. It does not embed or point at `strategy.json`; pass the strategy file
to `algo_mm_bot` with `--strategy`.

`secrets.env` is host-local and should be owned by the strategy service user
with restrictive permissions, for example `0600`. It should contain the private
execution settings for that strategy:

```text
KURU_PRIVATE_KEY=...
KURU_RPC_URL=https://...
KURU_CHAIN_ID=...
```

Run live mode with the strategy secret file explicitly:

```sh
target/release/algo_mm_bot \
  --config /data/runtime/kuru_xaut0usdc/qty_0p002_edge_2bps/runtime.json \
  --strategy /data/runtime/kuru_xaut0usdc/qty_0p002_edge_2bps/strategy.json \
  --secrets-env /data/runtime/kuru_xaut0usdc/qty_0p002_edge_2bps/secrets.env \
  --prod-strategy-id 0 \
  --kuru-live \
  --nats-url nats://127.0.0.1:4222
```

Like shadow mode, Kuru live starts with the strategy stopped unless
`--start-running` is passed.

Use `--max-messages 0` as a no-NATS assembly check. In Kuru live mode this still
loads the secret file, connects to RPC, and fetches Kuru market parameters, so it
is a useful credentials/config smoke test before sending orders.
