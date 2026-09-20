# Perpl V1/V2 and expiry capture

`tests.perpl_rpc_fixture` serves deterministic, ABI-encoded logs to the actual
Perpl writer. The mock respects the writer's topic allowlist. The resulting
Avro files are replayed by `signal_dump`; no network or credentials are needed.
These are synthetic protocol scenarios, not historical chain transactions.

The 240-second scenario uses V1 before second 121 and V2 afterwards. It includes
same-price size increases, expiry with no market event, renewal of an expired
order, a newly placed expiring order, partial fills, implicit removal of a
closing order, explicit cancellation, and an unconfigured market request.

The capture samples BP, BQ, AQ, AP and signed trade size/price every 500 ms and
on every trade. There are at least 200 samples. The initial capture committed
before parser changes records the broken behavior: stale best bid/ask, a lost
renewal fill, and no V2 updates. Subsequent fixture changes must be explained by
these named transitions.

Run:

```
PYTHONPATH=src python3 -m unittest tests.test_perpl_book_capture
```

Regenerate deliberately with `REGENERATE_PERPL_CAPTURE=1`; review every CSV diff
before committing. The test compiles `perpl_backfill` and `signal_dump` in debug
mode and isolates their environment so it never uses production publishers.
