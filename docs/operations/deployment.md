# Deployment

Audience: operators and strategy engineers deploying services.

Status: current generated-service workflow plus target design references.

Production service scaffolding is generated from a JSON config:

```sh
PYTHONPATH=src python3 scripts/deployment_services.py generate \
  --config deploy/production-services.json \
  --output-dir /tmp/algo-mm-production-services
```

Validate before deploying:

```sh
PYTHONPATH=src python3 scripts/deployment_services.py validate \
  --config deploy/production-services.json \
  --repo-root .
```

The generated bundle can include:

- capture services.
- catalog/upload timer.
- hourly market stats timer.
- environment-file template.
- install instructions.

For host bootstrapping and installation, see the deployment host helpers in
`src/algo_trading/deployment/hosts.py`.

For deeper production architecture, see
[Live Deployment Design](../architecture/live-deployment-design.md).
