# Signal Library

The current Signal catalog lives in
[`crates/valuation/SIGNALS.md`](../../crates/valuation/SIGNALS.md).

Use the library first when building research features. Many strategy features
should be expressible as compositions of simple Signals rather than one large
custom Signal.

## Fit Signals

Common signal compositions live in
[`algo_trading.fit_signals`](../../src/algo_trading/fit_signals). Fit signals
serve two related purposes:

- They annotate a signal with metadata used when preparing data for fitting
  routines, such as whether the signal is price-centered or zero-centered.
- They encode recipes for standard useful signal constructions, wrapping
  lower-level Signals behind a small parameterized class and exposing the
  concrete signal graph with `get_signal()`.

### Annotation-Only Fit Signals

These fit signals mostly provide fitting metadata and a stable feature name
around a single underlying Signal:

- `MidpointFitSignal`: wraps `Midpoint` for one instrument.
- `PriceForNotionalFitSignal`: size-aware book price for a target quote
  notional, backed by `PriceForNotional`.
- `PriceForRestingQuantityFitSignal`: book price inferred from resting quantity
  across one or more levels, backed by `PriceForRestingQuantity`.

### Construction Recipes

These fit signals build a more nontrivial signal graph from lower-level Signals:

- `SpreadFilteredMidpointFitSignal`: midpoint that becomes invalid when the
  relative spread is too wide.
- `StaticRatioRelativePriceFitSignal`: traded-instrument price adjusted by a
  fixed ratio to a reference instrument.
- `AutoRatioRelativePriceFitSignal`: traded-instrument price adjusted by an
  observed ratio to a reference instrument.
- `EventWeightedEMATradePriceFitSignal`: event-clocked, quantity-weighted trade
  price EMA.
- `VolumeClockedEMATradePriceFitSignal`: trade price EMA whose decay advances
  by observed volume.
