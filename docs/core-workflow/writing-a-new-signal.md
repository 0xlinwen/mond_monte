# Writing A New Signal

Write a new Signal when existing Signals cannot express the desired behavior by
composition, especially when the behavior needs complex state or custom callback
timing.

Prefer this order:

1. Compose existing Signals with `Expression`, `LinearCombination`, `Hold`,
   `Accumulator`, or other library Signals.
2. Add a small stateless Signal when the operation is reusable and clearer as a
   named component.
3. Add a stateful Signal when the behavior requires custom packet, book, trade,
   or end-of-packet state.

New Signals should keep deterministic configuration, explicit dependencies, and
clear validity behavior. Python wrappers should produce deterministic IDs from
their parameters so research configs and production configs refer to the same
component graph.

See [Signals](../concepts/signals.md), the Rust valuation crate, and
[Use the Signal Library](signal-library.md) for existing patterns.
