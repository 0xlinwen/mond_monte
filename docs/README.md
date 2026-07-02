# Algo MM Docs

Status: current navigation guide. Individual documents state whether they
describe current behavior, target design, or a mix.

## Table of Contents

- [For Quant Research](#for-quant-research)
- [For Strategy Logic](#for-strategy-logic)
- [For Data And Operations](#for-data-and-operations)
- [For System Contributors](#for-system-contributors)
- [Presentations And Demos](#presentations-and-demos)

The docs are organized by reader workflow rather than by crate.

For runtime callback ordering, see
[Packet Lifecycle](concepts/packet-lifecycle.md). It covers market updates,
end-of-packet observation, after-packet cleanup, and where Signals, Actors, and
DataCapture run.

## For Quant Research

Start here if you want to turn an idea into a strategy:

1. [Quant Workflow](quant-workflow.md)
2. [Market Data](concepts/market-data.md)
3. [Signals](concepts/signals.md)
4. [Sampling And Capture](concepts/sampling-and-capture.md)
5. [Fair Value And Actors](concepts/fair-value-and-actors.md)
6. [Build A SignalDump](guides/build-a-signal-dump.md)
7. [Signal Viewer](guides/signal-viewer.md)
8. [Build A Strategy](guides/build-a-strategy.md)

## For Strategy Logic

Start here if you are changing valuation, Actors, risk controls, or Strategy
behavior:

1. [Strategy Logic](strategy-logic/system-behavior.md)
2. [Fair Value And Actors](concepts/fair-value-and-actors.md)
3. [Build A Strategy](guides/build-a-strategy.md)
4. [Packet Lifecycle](concepts/packet-lifecycle.md)

## For Data And Operations

Start here if you are running capture, replay, or dashboards:

1. [Replay Vs Live](concepts/replay-vs-live.md)
2. [Packet Lifecycle](concepts/packet-lifecycle.md)
3. [Run Feed Replay](guides/run-feed-replay.md)
4. [Market Stats](guides/market-stats.md)
5. [Profiling](guides/profiling.md)
6. [Deployment](operations/deployment.md)
7. [Data Backfill](operations/data-backfill.md)
8. [Dashboard](operations/dashboard.md)

## For System Contributors

Start here if you are changing the Rust runtime or market-data model:

1. [System Layout](architecture/system-layout.md)
2. [Rust Architecture](architecture/rust-architecture.md)
3. [Market Update Hierarchy](architecture/market-update-hierarchy.md)
4. [Live Deployment Design](architecture/live-deployment-design.md)
5. [Packet Lifecycle](concepts/packet-lifecycle.md)
6. [Strategy Logic](strategy-logic/system-behavior.md)
7. [Config Schema](reference/config-schema.md)
8. [CLI Commands](reference/cli-commands.md)
9. [Instruments](reference/instruments.md)

## Presentations And Demos

- [Demo Presentation](demo_presentation.html)
- [Hackathon Demo](../demo/README.md)
