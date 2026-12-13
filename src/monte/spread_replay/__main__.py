"""Command line entry point for spread replay daily ingestion."""

from __future__ import annotations

import argparse
from datetime import datetime, timedelta, timezone
from pathlib import Path
import sys
from typing import Sequence

from monte.spread_replay import config
from monte.spread_replay.archive import ArchiveError, parse_date
from monte.spread_replay.ingest import InsufficientDiskSpace, ingest_day
from monte.spread_replay.universe import Universe


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="python -m monte.spread_replay")
    subparsers = parser.add_subparsers(dest="command", required=True)
    ingest = subparsers.add_parser("ingest", help="archive one UTC day of 50 ms prices")
    ingest.add_argument("--date", help="UTC day, YYYY-MM-DD; defaults to yesterday")
    ingest.add_argument("--root", type=Path, default=config.DEFAULT_ARCHIVE_ROOT)
    ingest.add_argument("--market-data-root", type=Path, default=config.DEFAULT_MARKET_DATA_ROOT)
    ingest.add_argument("--pairs-json", type=Path, default=config.DEFAULT_PAIRS_JSON)
    ingest.add_argument("--coverage-json", type=Path, default=config.DEFAULT_COVERAGE_JSON)
    ingest.add_argument("--workers", type=int, default=1)
    ingest.add_argument("--force", action="store_true", help="rebuild an already complete day")
    args = parser.parse_args(argv)

    day = parse_date(args.date) if args.date else datetime.now(timezone.utc).date() - timedelta(days=1)
    try:
        universe = Universe.from_files(args.pairs_json, args.coverage_json)
        marker = ingest_day(
            args.root,
            day,
            universe,
            workers=args.workers,
            force=args.force,
            market_data_root=args.market_data_root,
        )
    except InsufficientDiskSpace as error:
        print(f"拒绝开始：{error}", file=sys.stderr)
        return 1
    except (ArchiveError, OSError, ValueError, KeyError) as error:
        print(f"ingest failed: {error}", file=sys.stderr)
        return 1
    print(f"archive complete: {marker}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
