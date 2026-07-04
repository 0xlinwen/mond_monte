#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
NOTEBOOK_HOST="${NOTEBOOK_HOST:-127.0.0.1}"
NOTEBOOK_PORT="${NOTEBOOK_PORT:-8888}"
NOTEBOOK_DIR="${NOTEBOOK_DIR:-$ROOT}"

IPYTHON_DIR="$(mktemp -d "${TMPDIR:-/tmp}/algo-trading-ipython.XXXXXX")"
cleanup() {
  rm -rf "$IPYTHON_DIR"
}
trap cleanup EXIT

mkdir -p "$IPYTHON_DIR/profile_default/startup"
cat >"$IPYTHON_DIR/profile_default/startup/00-data-science-imports.py" <<'PY'
import numpy as np
import pandas as pd
import matplotlib.pyplot as plt
PY

export IPYTHONDIR="$IPYTHON_DIR"
export MPLCONFIGDIR="${MPLCONFIGDIR:-$ROOT/.matplotlib}"
mkdir -p "$MPLCONFIGDIR"

uv run \
  --with jupyterlab \
  --with ipykernel \
  --with numpy \
  --with pandas \
  --with matplotlib \
  --with scipy \
  jupyter lab \
  --no-browser \
  --ip="$NOTEBOOK_HOST" \
  --port="$NOTEBOOK_PORT" \
  --notebook-dir="$NOTEBOOK_DIR" \
  "$@"
