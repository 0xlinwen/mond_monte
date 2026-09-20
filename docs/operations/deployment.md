# Deployment

## Table of Contents

- [Generate Services](#generate-services)
- [Validate Config](#validate-config)
- [Shadow Live](#shadow-live)
- [Generated Bundle](#generated-bundle)
- [Host Deployment](#host-deployment)
- [Architecture Reference](#architecture-reference)

## Generate Services

Production service scaffolding is generated from a JSON config:

```sh
PYTHONPATH=src python3 scripts/deployment/services.py generate \
  --config deploy/production-services.json \
  --output-dir /tmp/algo-mm-production-services
```

## Validate Config

Validate before deploying:

```sh
PYTHONPATH=src python3 scripts/deployment/services.py validate \
  --config deploy/production-services.json \
  --repo-root .
```

## Shadow Live

Before enabling real execution, run strategy configs in shadow mode on the same
host as NATS and the feed publishers. See
[Shadow Live Strategies](shadow-live.md).

## Generated Bundle

The generated bundle can include:

- capture services.
- catalog/upload timer.
- hourly market stats timer.
- environment-file template.
- install instructions.

### Missing segment files

Spool ingestion moves entries whose segment file is missing into
`<segment_spool_root>/retry/`. The original event is preserved. A JSON report
under `retry/errors/` records the missing path, error, and last check time.
The job reports `missing_event_count` and `missing_events`, then continues with
valid entries. Database, permission, and other storage errors still fail the job.

Every ingest run retries both the main queue and the retry queue. Restore the
segment at its recorded path to retry it automatically. Only events successfully
imported into PostgreSQL are removed; their retry reports are removed as well.
Do not delete a retry event until its missing data has been investigated.

## Host Deployment

For host bootstrapping and installation, see the deployment host helpers in
`src/algo_trading/deployment/hosts.py`.

## Architecture Reference

For deeper production architecture, see
[Live Deployment Design](../architecture/live-deployment-design.md).
