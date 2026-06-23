# Algo MM Docs

Audience: quant researchers, strategy engineers, operators, and Rust
contributors.

Status: current navigation guide. Individual documents state whether they
describe current behavior, target design, or a mix.

The docs are organized by reader workflow rather than by crate.

## For Quant Research

Start here if you want to turn an idea into a strategy:

1. [Quant Workflow](quant-workflow.md)
2. [Market Data](concepts/market-data.md)
3. [Signals](concepts/signals.md)
4. [Sampling And Capture](concepts/sampling-and-capture.md)
5. [Fair Value And Actors](concepts/fair-value-and-actors.md)
6. [Build A SignalDump](guides/build-a-signal-dump.md)
7. [Build A Strategy](guides/build-a-strategy.md)

## For Data And Operations

Start here if you are running capture, replay, or dashboards:

1. [Replay Vs Live](concepts/replay-vs-live.md)
2. [Run Feed Replay](guides/run-feed-replay.md)
3. [Market Stats](guides/market-stats.md)
4. [Profiling](guides/profiling.md)
5. [Deployment](operations/deployment.md)
6. [Data Backfill](operations/data-backfill.md)
7. [Dashboard](operations/dashboard.md)

## For System Contributors

Start here if you are changing the Rust runtime or market-data model:

1. [System Layout](architecture/system-layout.md)
2. [Rust Architecture](architecture/rust-architecture.md)
3. [Market Update Hierarchy](architecture/market-update-hierarchy.md)
4. [Live Deployment Design](architecture/live-deployment-design.md)
5. [System Behavior Reference](reference/system-behavior.md)
6. [Config Schema](reference/config-schema.md)
7. [CLI Commands](reference/cli-commands.md)
8. [Instruments](reference/instruments.md)

## Presentations And Demos

- [Demo Presentation](demo_presentation.html)
- [Hackathon Demo](../demo/README.md)
