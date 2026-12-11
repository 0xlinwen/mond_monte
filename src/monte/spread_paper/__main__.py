"""Command line entry point for the cross-venue spread paper engine."""

from __future__ import annotations

import argparse
import csv
from dataclasses import dataclass, field
from datetime import datetime, timezone
import gzip
import json
from pathlib import Path
import shutil
import signal
import sys
import threading
import time
from typing import Any, Mapping, Sequence

from monte.spread_paper.engine import (
    FILL_PRICE_VWAP,
    QUOTE_COLUMNS,
    SCENARIOS,
    Snapshot,
    SpreadPaperEngine,
    Trade,
    snapshot_from_csv_row,
    sort_snapshots,
)
from monte.spread_paper.venues import HyperliquidAdapter, OKXAdapter, Quote

STATS_INTERVAL_S = 600.0


@dataclass(frozen=True)
class CoinConfig:
    coin: str
    okx_inst_id: str
    hl_coin: str


def _default_fees() -> dict[str, dict[str, float]]:
    return {
        "OKX": {"taker_bps": 5.0, "maker_bps": 2.0},
        "HYPERLIQUID": {"taker_bps": 4.5, "maker_bps": 1.5},
    }


@dataclass
class Config:
    coins: list[CoinConfig]
    out: Path
    interval_s: float = 2.0
    enter_bps: list[float] = field(default_factory=lambda: [20.0, 30.0, 50.0])
    exit_bps: float = 5.0
    time_stop_s: float = 14_400.0
    spread_stop_bps: float = 100.0
    one_leg_delay_polls: int = 1
    notional_usd: float = 1_000.0
    depth_levels: int = 5
    fill_price: str = FILL_PRICE_VWAP
    fees: dict[str, dict[str, float]] = field(default_factory=_default_fees)


def load_config(path: Path) -> Config:
    data: Mapping[str, Any] = json.loads(path.read_text(encoding="utf-8"))
    coins = [
        CoinConfig(
            coin=str(item["coin"]),
            okx_inst_id=str(item["okx_inst_id"]),
            hl_coin=str(item["hl_coin"]),
        )
        for item in data["coins"]
    ]
    return Config(
        coins=coins,
        out=Path(str(data.get("out", "spread_paper_out"))),
        interval_s=float(data.get("interval_s", 2.0)),
        enter_bps=[float(value) for value in data.get("enter_bps", [20.0, 30.0, 50.0])],
        exit_bps=float(data.get("exit_bps", 5.0)),
        time_stop_s=float(data.get("time_stop_s", 14_400.0)),
        spread_stop_bps=float(data.get("spread_stop_bps", 100.0)),
        one_leg_delay_polls=int(data.get("one_leg_delay_polls", 1)),
        notional_usd=float(data.get("notional_usd", 1_000.0)),
        depth_levels=int(data.get("depth_levels", 5)),
        fill_price=str(data.get("fill_price", FILL_PRICE_VWAP)),
        fees=(
            {
                str(venue): {str(name): float(value) for name, value in values.items()}
                for venue, values in data["fees"].items()
            }
            if data.get("fees")
            else _default_fees()
        ),
    )


def build_engine(config: Config) -> SpreadPaperEngine:
    return SpreadPaperEngine(
        coins=[item.coin for item in config.coins],
        enter_bps=config.enter_bps,
        scenarios=SCENARIOS,
        exit_bps=config.exit_bps,
        time_stop_s=config.time_stop_s,
        spread_stop_bps=config.spread_stop_bps,
        one_leg_delay_polls=config.one_leg_delay_polls,
        notional_usd=config.notional_usd,
        fill_price=config.fill_price,
        fees=config.fees,
    )


def build_snapshots(
    config: Config,
    ts: int,
    okx_quotes: Mapping[str, Quote],
    hl_quotes: Mapping[str, Quote],
) -> list[Snapshot]:
    snapshots: list[Snapshot] = []
    for item in config.coins:
        quote_a = okx_quotes.get(item.okx_inst_id)
        quote_b = hl_quotes.get(item.hl_coin)
        if quote_a is None or quote_b is None:
            continue
        snapshots.append(
            Snapshot(
                ts=ts,
                coin=item.coin,
                venue_a="OKX",
                bid_a=quote_a.bid,
                ask_a=quote_a.ask,
                bid_sz_usd_a=quote_a.bid_sz_usd,
                ask_sz_usd_a=quote_a.ask_sz_usd,
                fund_bph_a=quote_a.fund_bph,
                venue_b="HYPERLIQUID",
                bid_b=quote_b.bid,
                ask_b=quote_b.ask,
                bid_sz_usd_b=quote_b.bid_sz_usd,
                ask_sz_usd_b=quote_b.ask_sz_usd,
                fund_bph_b=quote_b.fund_bph,
                bids_a=quote_a.bids,
                asks_a=quote_a.asks,
                bids_b=quote_b.bids,
                asks_b=quote_b.asks,
            )
        )
    return snapshots


def _utc_day(ts: int) -> str:
    return datetime.fromtimestamp(ts, tz=timezone.utc).strftime("%Y-%m-%d")


class QuoteWriter:
    """Appends quote snapshots to one CSV per UTC date.

    When the date rolls to a newer day, older CSV files are compressed to
    '.csv.gz' and the originals removed. Replay reads both forms.
    """

    def __init__(self, out_dir: Path, append: bool = True) -> None:
        self._dir = out_dir / "quotes"
        self._dir.mkdir(parents=True, exist_ok=True)
        self._append = append
        self._day: str | None = None
        self._file: Any = None
        self._writer: csv.DictWriter[str] | None = None

    def _compress_older_days(self, day: str) -> None:
        for path in sorted(self._dir.glob("*.csv")):
            if path.stem >= day:
                continue
            gzip_path = path.with_suffix(".csv.gz")
            with path.open("rb") as source, gzip.open(gzip_path, "wb") as target:
                shutil.copyfileobj(source, target)
            path.unlink()

    def write(self, snapshot: Snapshot) -> None:
        day = _utc_day(snapshot.ts)
        if day != self._day:
            self.close()
            self._compress_older_days(day)
            mode = "a" if self._append else "w"
            self._file = (self._dir / f"{day}.csv").open(mode, encoding="utf-8", newline="")
            self._writer = csv.DictWriter(self._file, fieldnames=QUOTE_COLUMNS)
            if self._file.tell() == 0:
                self._writer.writeheader()
            self._day = day
        assert self._writer is not None
        self._writer.writerow(snapshot.to_csv_row())
        self._file.flush()

    def close(self) -> None:
        if self._file is not None:
            self._file.close()
        self._file = None
        self._writer = None
        self._day = None


class TradeWriter:
    """Appends closed trades as JSON lines."""

    def __init__(self, out_dir: Path, append: bool = True) -> None:
        out_dir.mkdir(parents=True, exist_ok=True)
        self._file = (out_dir / "trades.jsonl").open("a" if append else "w", encoding="utf-8")

    def write(self, trades: Sequence[Trade]) -> None:
        for trade in trades:
            self._file.write(json.dumps(trade.to_dict(), separators=(",", ":")) + "\n")
        self._file.flush()

    def close(self) -> None:
        self._file.close()


def _fetch_poll(
    config: Config,
    okx: OKXAdapter,
    hyperliquid: HyperliquidAdapter,
) -> list[Snapshot]:
    ts = int(time.time())
    okx_quotes = okx.fetch([item.okx_inst_id for item in config.coins])
    hl_quotes = hyperliquid.fetch([item.hl_coin for item in config.coins])
    skipped = okx.skipped + hyperliquid.skipped
    for adapter in (okx, hyperliquid):
        if adapter.skipped and adapter.last_error:
            print(f"{adapter.name}: {adapter.last_error}", file=sys.stderr)
    if skipped:
        print(f"skipped {skipped} venue quotes this poll", file=sys.stderr)
    return build_snapshots(config, ts, okx_quotes, hl_quotes)


def run_live(config: Config) -> None:
    engine = build_engine(config)
    quotes = QuoteWriter(config.out)
    trades = TradeWriter(config.out)
    stop = threading.Event()

    def handle_signal(signum: int, frame: object) -> None:
        stop.set()

    previous_int = signal.signal(signal.SIGINT, handle_signal)
    previous_term = signal.signal(signal.SIGTERM, handle_signal)
    okx = OKXAdapter(depth_levels=config.depth_levels)
    hyperliquid = HyperliquidAdapter(depth_levels=config.depth_levels)
    polls = 0
    poll_seconds = 0.0
    skipped_okx = 0
    skipped_hl = 0
    next_stats = time.monotonic() + STATS_INTERVAL_S
    try:
        while not stop.is_set():
            started = time.monotonic()
            for snapshot in _fetch_poll(config, okx, hyperliquid):
                quotes.write(snapshot)
                trades.write(engine.feed(snapshot))
            elapsed = time.monotonic() - started
            polls += 1
            poll_seconds += elapsed
            skipped_okx += okx.skipped
            skipped_hl += hyperliquid.skipped
            if time.monotonic() >= next_stats:
                print(
                    f"stats: polls={polls} avg_poll_s={poll_seconds / polls:.3f} "
                    f"skipped_okx={skipped_okx} skipped_hl={skipped_hl}",
                    file=sys.stderr,
                )
                next_stats = time.monotonic() + STATS_INTERVAL_S
            # An over-running poll starts the next one late instead of queueing.
            stop.wait(max(0.0, config.interval_s - elapsed))
    finally:
        trades.write(engine.finish())
        quotes.close()
        trades.close()
        signal.signal(signal.SIGINT, previous_int)
        signal.signal(signal.SIGTERM, previous_term)


def _read_quote_file(path: Path) -> list[dict[str, str]]:
    if path.suffix == ".gz":
        with gzip.open(path, mode="rt", encoding="utf-8", newline="") as handle:
            return list(csv.DictReader(handle))
    with path.open(encoding="utf-8", newline="") as handle:
        return list(csv.DictReader(handle))


def load_quote_dir(quotes_dir: Path) -> list[Snapshot]:
    snapshots: list[Snapshot] = []
    paths = sorted(quotes_dir.glob("*.csv")) + sorted(quotes_dir.glob("*.csv.gz"))
    for path in paths:
        for row in _read_quote_file(path):
            snapshots.append(snapshot_from_csv_row(row))
    return sort_snapshots(snapshots)


def run_replay(config: Config, quotes_dir: Path, out_dir: Path) -> None:
    engine = build_engine(config)
    quotes = QuoteWriter(out_dir, append=False)
    trades = TradeWriter(out_dir, append=False)
    try:
        for snapshot in load_quote_dir(quotes_dir):
            quotes.write(snapshot)
            trades.write(engine.feed(snapshot))
        trades.write(engine.finish())
    finally:
        quotes.close()
        trades.close()


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="python -m monte.spread_paper")
    subparsers = parser.add_subparsers(dest="command", required=True)
    run_parser = subparsers.add_parser("run", help="poll live public quotes")
    run_parser.add_argument("--config", required=True, type=Path)
    replay_parser = subparsers.add_parser("replay", help="replay stored quote CSV files")
    replay_parser.add_argument("--config", required=True, type=Path)
    replay_parser.add_argument("--quotes", required=True, type=Path)
    replay_parser.add_argument("--out", required=True, type=Path)
    return parser


def main(argv: Sequence[str] | None = None) -> int:
    args = _build_parser().parse_args(argv)
    config = load_config(args.config)
    if args.command == "run":
        run_live(config)
    else:
        run_replay(config, args.quotes, args.out)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
