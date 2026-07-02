# Run Feed Replay

Status: describes current feed replay usage.

## Table of Contents

- [When To Use It](#when-to-use-it)
- [Example](#example)
- [Data Location](#data-location)
- [Runtime Path](#runtime-path)

`feed_replay` replays normalized historical market data for one instrument and
prints packet boundaries, book state, and update attributes.

## When To Use It

Use it when:

- a signal value looks wrong.
- a book appears locked or crossed.
- a trade is far from displayed market.
- an exchange parser needs debugging.

## Example

Example:

```sh
cargo run -p algo-mm-market-data --bin feed_replay -- \
  --instrument KURU.MONUSDC \
  --start "2026-06-21T19:00:00Z" \
  --end "2026-06-21T19:01:00Z"
```

## Data Location

If market data is not local, fetch or sync it first with the market-data sync
tools or run the command on a host that already has the files.

## Runtime Path

`feed_replay` should use the same `MarketDataEngine` path as SignalDump and
strategy replay. It is a diagnostic tool, not a separate parser contract.
