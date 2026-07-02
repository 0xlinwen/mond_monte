# Post-Trade Analysis

Status: not yet implemented.

Post-trade analysis should record enough action and fill context to reconstruct
why a Strategy acted and how fills performed relative to the information
available at the time. This data is separate from operational logs. Operational
logs explain what the system is doing now; post-trade analysis data supports
later analysis of edge quality, adverse selection, fill quality, Actor
behavior, and PnL attribution.

There are two kinds of post-trade analysis data:

- Action data.
- Fill data.

## Action Data

Action data records what the Strategy saw when it submitted or canceled an
order.

An action record should be written for every order action:

- Submit a passive limit order.
- Cancel a passive limit order.
- Submit an IOC order.
- Cancel orders as part of a batch.

The goal is to reconstruct the decision context at the moment of action. Each
action record should include:

- Timestamp.
- Strategy ID.
- Actor ID.
- Actor type: `Quoter` or `Aggressor`.
- Strategy state: `Normal`, `ReducePosition`, or `Stopped`.
- Action type: `submit`, `cancel`, or `ioc_submit`.
- Order identifier, if known.
- Side.
- Price.
- Quantity.
- Order type and time-in-force.
- Strategy position at action time.
- Value of the Signal used as fair value by the Actor.
- Fair value `is_valid`.
- Book best bid, best bid quantity, best ask, and best ask quantity at action
  time.

## Fill Data

Fill data records what the Strategy saw when an order received a fill.

The goal is to measure execution quality and post-trade edge using the relevant
Actor's view at fill time. Each fill record should include:

- Timestamp.
- Strategy ID.
- Actor ID for the Actor that owned the filled order.
- Actor type: `Quoter` or `Aggressor`.
- Order identifier.
- Transaction hash of the fill.
- Fill side.
- Fill price.
- Fill quantity.
- Remaining order quantity after the fill, if applicable.
- Fee amount.
- Strategy position after the fill.
- Fair value for the relevant Actor at fill time.
- Fair value `is_valid` at fill time.
- Book best bid, best bid quantity, best ask, and best ask quantity at fill
  time.

Fill edge should be computed with the same sign convention as order-generation
edge:

```text
buy_fill_edge_bps = (fair_value_at_fill / fill_price - 1) * 10,000
sell_fill_edge_bps = (fill_price / fair_value_at_fill - 1) * 10,000
```
