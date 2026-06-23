# Run Feed Replay

Audience: quant researchers and market-data debuggers.

Status: current behavior.

`feed_replay` replays normalized historical market data for one instrument and
prints packet boundaries, book state, and update attributes.

Use it when:

- a signal value looks wrong.
- a book appears locked or crossed.
- a trade is far from displayed market.
- an exchange parser needs debugging.

Example:

```sh
cargo run -p algo-mm-historical-data --bin feed_replay -- \
  --instrument KURU.MONUSDC \
  --start "2026-06-21T19:00:00Z" \
  --end "2026-06-21T19:01:00Z"
```

If market data is not local, fetch or sync it first with the market-data sync
tools or run the command on a host that already has the files.

`feed_replay` should use the same `MarketDataEngine` path as SignalDump and
strategy replay. It is a diagnostic tool, not a separate parser contract.
