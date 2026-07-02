# Quant Workflow

The quant workflow turns an idea into a Strategy that can be simulated and then
run live with minimal codepath differences.

The high-level loop is:

1. choose instruments and feeds.
2. compose or write Signals.
3. run SignalDump over historical files.
4. fit and validate a model.
5. express the fitted model as Signals.
6. configure Actors and Strategy risk.
7. run simulation.
8. inspect post-trade outputs.

See [Quant Workflow](../quant-workflow.md) and the full
[example notebook](../../examples/build_strategy.ipynb).
