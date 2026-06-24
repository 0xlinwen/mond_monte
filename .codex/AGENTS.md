# Codex Instructions

## Capture Test Diffs

- When changing or regenerating capture tests, review the fixture and snapshot
  diffs from the perspective of an independent reviewer.
- Confirm that every changed row, column, timestamp, and value is explained by
  the intended code or spec change.
- Treat unrelated fixture churn, suspicious missing rows, unexpected extra rows,
  or unexplained value changes as blockers to committing until they are
  understood and called out.
