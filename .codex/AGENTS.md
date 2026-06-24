# Codex Instructions

## New Signals

- When adding a new signal, add a capture test with reasonable sampling that
  exercises interesting points in time. Prefer `TradeSampler` when trade-time
  behavior matters, or `EOPSignalSampler` around the new signal when
  end-of-packet behavior matters. An `Expression` such as `signal > X` can be a
  useful way to sample only meaningful changes.
- The capture test should always also capture enough context to understand the
  market state: best bid price, best bid quantity, best ask quantity, best ask
  price (`BP`, `BQ`, `AQ`, `AP`), `TradeAttrImpulse(signed_quantity)`, and
  `TradeAttrImpulse(price)`.
- The fixture should contain at least 200 rows so there is enough data to reason
  about the signal behavior.

## Signal And Feed Parser Changes

- Before modifying a signal or feed parser, check whether the repo already has
  sufficient capture tests that show the current behavior.
- If coverage is not sufficient, add the missing capture tests and commit them
  in an earlier commit before changing the signal or parser.
- After making the signal or parser change, inspect the capture test diffs and
  ensure the behavior change is reflected in a way that makes sense.

## Capture Test Diffs

- When changing or regenerating capture tests, review the fixture and snapshot
  diffs from the perspective of an independent reviewer.
- Confirm that every changed row, column, timestamp, and value is explained by
  the intended code or spec change.
- Treat unrelated fixture churn, suspicious missing rows, unexpected extra rows,
  or unexplained value changes as blockers to committing until they are
  understood and called out.
