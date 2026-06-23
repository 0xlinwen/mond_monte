# Fair Value And Actors

Audience: quant researchers and strategy engineers.

Status: current behavior for actor concepts; details are expanded in the
behavior reference.

Actors turn signal-derived fair value into orders.

## Fair Value

Fair value is the strategy estimate of the exchange rate between base and quote:

```text
fair_value = quote amount / 1 base
```

Fair value may come from:

- a manual constant for tests.
- a midpoint signal.
- a fitted model over SignalDump features.
- a cross-venue blend.
- an oracle or external reference.

The fair value signal must also be valid. If fair value is invalid, actors should
not place orders.

## Quoter

`Quoter` places passive limit orders around fair value. It uses edge and
inventory controls to decide when to submit, maintain, or cancel orders.

Use a quoter when you want to earn spread and provide liquidity.

## Aggressor

`Aggressor` sends immediate-or-cancel orders when observed market prices are
far enough from fair value.

Use an aggressor when the signal is strong enough to cross the spread.

## Inventory And Risk

Actors share strategy position and state. A fill from one actor affects the
skew and risk limits seen by all other actors.

See [System Behavior Reference](../reference/system-behavior.md) for the
position model, edge math, drawdown modes, and actor execution details.
