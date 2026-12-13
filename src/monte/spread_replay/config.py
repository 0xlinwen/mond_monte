"""Constants shared by spread replay ingestion and daily archives."""

from __future__ import annotations

from pathlib import Path

#: Sampling grid of the archived price tables.
GRID_MS = 50
#: One sampling chunk covers this many seconds; the sampler skips the last 50 ms.
CHUNK_SECONDS = 900
CHUNKS_PER_DAY = 96
SAMPLES_PER_CHUNK = 17_999
ROWS_PER_DAY = CHUNKS_PER_DAY * SAMPLES_PER_CHUNK

#: Every price is quoted per this notional, one leg in USD.
NOTIONAL_USD = 1000.0
#: Coins sampled in one signal_sampling run, as the old scripts did.
COIN_BATCH_SIZE = 10

ARCHIVE_VERSION = 1
DEFAULT_ARCHIVE_ROOT = Path("/root/spread_paper/replay")
DEFAULT_MARKET_DATA_ROOT = Path("/root/market_data")
DEFAULT_PAIRS_JSON = Path("/root/spread_paper/recorders/pairs.json")
DEFAULT_COVERAGE_JSON = Path("/root/spread_paper/recorders/coverage.json")

VENUES = (
    "binance",
    "bybit",
    "bitget",
    "gate",
    "kucoin",
    "lighter",
    "cdc",
    "okx",
    "hl",
)

# Protect the recorder on the same host: refuse to start when the archive disk is
# nearly full. The owner set 15 GiB on 2026-12-13 in CLD-0045; without it a full
# disk would also stop the recorder.
ARCHIVE_MIN_FREE_BYTES = 15 * 1024**3
