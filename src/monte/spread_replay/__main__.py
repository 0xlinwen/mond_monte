"""Command line entry point for spread replay archive ingestion and reports."""

from __future__ import annotations

import argparse
from datetime import datetime, timedelta, timezone
import json
from pathlib import Path
import sys
from typing import Sequence

from monte.spread_replay import config
from monte.spread_replay.analytics import ReplayConfig
from monte.spread_replay.archive import (
    ArchiveError,
    DayLayout,
    date_from_ns,
    load_window,
    parse_date,
    success_marker,
)
from monte.spread_replay.ingest import InsufficientDiskSpace, ingest_day
from monte.spread_replay.report import build_report, render_text
from monte.spread_replay.universe import Universe

#: Rolling-norm warmup read before --start; rows before --start never trade.
WARMUP_NS = 70 * 60 * 1_000_000_000
NORM_TABLES = {"static": "== 表3", "roll": "== 表4"}


def _parse_ts_ns(value: str) -> int:
    try:
        moment = datetime.fromisoformat(value.replace("Z", "+00:00"))
    except ValueError as error:
        raise argparse.ArgumentTypeError(f"invalid UTC time {value!r}") from error
    if moment.tzinfo is None:
        raise argparse.ArgumentTypeError(
            f"UTC time {value!r} needs a timezone, e.g. 2026-12-11T14:45:00Z"
        )
    return int(moment.timestamp() * 1_000_000_000)


def _split(value: str) -> tuple[str, ...]:
    return tuple(item.strip() for item in value.split(",") if item.strip())


def _parse_fee_tiers(value: str) -> tuple[float, float, float]:
    try:
        tiers = tuple(float(item) for item in _split(value))
    except ValueError as error:
        raise argparse.ArgumentTypeError(f"invalid fee tiers {value!r}") from error
    if len(tiers) != 3:
        raise argparse.ArgumentTypeError("--fee-tiers needs three bps values, e.g. 19,12,6")
    return tiers[0], tiers[1], tiers[2]


def _parse_norms(value: str) -> tuple[str, ...]:
    norms = _split(value)
    if not norms or any(norm not in NORM_TABLES for norm in norms):
        raise argparse.ArgumentTypeError(f"--norm takes static and/or roll, got {value!r}")
    return norms


def _drop_unselected_norm_tables(text: str, norms: Sequence[str]) -> str:
    selected = set(norms)
    keep = True
    lines = []
    for line in text.splitlines():
        if line.startswith("== 表"):
            table = next(
                (name for name, marker in NORM_TABLES.items() if line.startswith(marker)),
                None,
            )
            keep = table is None or table in selected
        if keep:
            lines.append(line)
    return "\n".join(lines)


def _write_output(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text if text.endswith("\n") else text + "\n", encoding="utf-8")


def _report(args: argparse.Namespace) -> int:
    try:
        window_start_ns = args.start - WARMUP_NS
        warmup_day = date_from_ns(window_start_ns)
        if (
            warmup_day != date_from_ns(args.start)
            and not success_marker(args.root, warmup_day).is_file()
        ):
            window_start_ns = args.start
            print(
                f"archive day {warmup_day} is missing; roll warmup starts at --start",
                file=sys.stderr,
            )
        window = load_window(
            args.root,
            window_start_ns,
            args.end,
            DayLayout(),
            venues=set(args.venues),
            coins=set(args.coins) if args.coins else None,
        )
        replay_config = ReplayConfig(
            venues=args.venues,
            exclude_coins=frozenset(args.exclude),
            fee_tiers_bps=args.fee_tiers,
            trade_start_ns=args.start,
        )
        report = build_report(window, replay_config)
        text = render_text(report)
        payload = report.as_dict()
        if set(args.norm) != set(NORM_TABLES):
            text = _drop_unselected_norm_tables(text, args.norm)
            for name in NORM_TABLES:
                if name not in args.norm:
                    payload.pop(f"{name}_rank", None)
        if args.out is None:
            print(text)
        else:
            _write_output(args.out, text)
        if args.json is not None:
            _write_output(args.json, json.dumps(payload, ensure_ascii=False, indent=2))
    except (ArchiveError, OSError, ValueError, KeyError) as error:
        print(f"report failed: {error}", file=sys.stderr)
        return 1
    return 0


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
    report = subparsers.add_parser("report", help="report on a window built from daily archives")
    report.add_argument("--start", type=_parse_ts_ns, required=True, help="window start, UTC ISO")
    report.add_argument("--end", type=_parse_ts_ns, required=True, help="window end, UTC ISO")
    report.add_argument("--root", type=Path, default=config.DEFAULT_ARCHIVE_ROOT)
    report.add_argument("--out", type=Path, help="text report path; defaults to stdout")
    report.add_argument("--json", type=Path, help="also write machine-readable JSON here")
    report.add_argument("--fee-tiers", type=_parse_fee_tiers, default=(19.0, 12.0, 6.0))
    report.add_argument("--venues", type=_split, default=config.VENUES)
    report.add_argument("--coins", type=_split, default=None)
    report.add_argument("--exclude", type=_split, default=("ZETA",))
    report.add_argument("--norm", type=_parse_norms, default=("static", "roll"))
    args = parser.parse_args(argv)

    if args.command == "report":
        return _report(args)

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
