# Project TODO

This is a working backlog for performance, storage, research tooling,
simulation, strategy logic, and post-trade analysis.

## Performance And Storage

- [ ] Profile the system and identify the areas that can be sped up.
- [ ] Decide whether Avro is really the best storage format for this system.
  - Profile Avro read and write performance directly.
  - Compare the operational simplicity, storage size, and replay speed against
    plausible alternatives.

## Research Targets

- [ ] Implement Lookaheads.
  - Every time an event fires, create a `LookaheadInstance`.
  - The instance waits until a condition is satisfied, such as one second
    elapsing or a trade occurring.
  - Once the condition is satisfied, it snapshots the value of a `Signal`.
  - This should let us build targets much more efficiently than the current
    `np.searchsorted`-based workflow.

## Simulation

- [ ] Implement a basic simulator for an order-based exchange.
  - Do not inject synthetic market data updates into the market data stream.
  - Use fixed latency from submit time until inclusion into the simulated
    matching engine.
  - Order-based exchanges are easier to simulate because we do not have to
    guess the queue position of the simulated order.

## Signals And Strategy

- [ ] Implement more missing building block signals, such as `Hold()`.
- [ ] Implement an actual strategy for quoting on Kuru.
- [ ] Switch `Quoter` to use separate `BidValuation` and `AskValuation`.
  - Each side should still start from a normal fair value.
  - The bid and ask valuations should be `min()`ed or `max()`ed against other
    books so the quoter avoids crossing through the bid or ask when a market
    gets extremely wide.

## Post-Trade Analysis

- [ ] Implement a simple post-trade analysis module that computes markouts for
  all fills.
- [ ] Start investigating extreme fills using the post-trade analysis output.
