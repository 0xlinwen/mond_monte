# Replay Vs Live

Status: describes current replay behavior, current live runtime wiring, and the
planned live market-data publisher shape.

## Table of Contents

- [SignalDump](#signaldump)
- [Historical Strategy Replay](#historical-strategy-replay)
- [Live Trading](#live-trading)
- [Shared Event Loop](#shared-event-loop)
- [Why This Matters](#why-this-matters)

The system is designed so research and live trading share the same core path:

```text
market-data source
  -> MarketDataPacket
  -> VenueEventLoop
  -> MarketDataEngine
  -> Feed + Signals
  -> terminal consumer
```

The difference between modes is the packet source and terminal consumer. The
packet ordering and clock scheduling rules live in one place:
`algo_mm_engine::VenueEventLoop`.

## SignalDump

SignalDump reads historical files, runs them through `VenueEventLoop`, applies
packets to `MarketDataEngine`, and writes sampled signal rows. It does not run
actors or order logic.

SignalDump adds sampler timer clocks to the loop for `ClockSampler`s. Signal
`TimeClock`s come from the shared signal config parser, so fixed-time signal
ticks follow the same ordering rules as strategy replay.

## Historical Strategy Replay

Historical strategy replay reads historical files, runs them through
`VenueEventLoop`, then gives packet and `TimeClock` ticks to `StrategyRunner`.
Order requests route to the exchange simulator instead of a live venue adapter.

Replay can start before the strategy's trading window with `init_ns`. Packets
and clock ticks before `start_ns` warm up Feed and Signal state without
producing strategy orders.

## Live Trading

Live trading consumes normalized market data from live venue adapters today and
should consume it from the production market-data publisher as that fanout layer
lands. Either way, live updates are packaged as `MarketDataPacket`s and passed
through `VenueEventLoop::process_live_packet`.

Live mode uses the same `MarketDataEngine`, Signal graph, strategy Actors, and
post-trade recording path as replay. Its terminal consumer routes order
requests to the live execution venue instead of the simulator.

## Shared Event Loop

`VenueEventLoop` is intentionally venue-neutral. It does not know about Kuru,
Perpl, SignalDump, actors, or exchange simulation. It only owns:

- replay packet iteration or live single-packet processing
- absolute `TimeClock` scheduling derived from signal configs
- optional timer clocks identified by opaque tokens
- the rule that packets at timestamp `t` are processed before clock ticks at
  the same `t`

Mode-specific behavior lives in handlers:

- SignalDump's handler applies packets to `MarketDataEngine`, advances
  lookaheads, and writes capture rows.
- Simulation's handler applies packets to the simulator and strategy runner,
  polls simulated order events, and records actions/responses.
- Live runtime's handler sends packet and clock cycles into `StrategyRunner`
  and routes resulting order requests through the live venue adapter.

## Why This Matters

Avoid creating research-only shortcuts. If a feature is useful in research, make
it a real signal, sampler, actor, or event-loop handler behavior so the live path
can observe the same value and ordering.

See [System Layout](../architecture/system-layout.md) for the process-level
architecture.
