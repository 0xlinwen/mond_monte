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
from monte.spread_paper.scanner import (
    HotSet,
    PoolCoin,
    SCAN_COLUMNS,
    aggregate_scan_minute,
    filter_pool,
    pair_universe,
    scan_spreads,
)
from monte.spread_paper.venues import HyperliquidAdapter, OKXAdapter, Quote, scale_quote

STATS_INTERVAL_S = 600.0
POOL_REFRESH_S = 3_600.0
POOL_REFRESH_RETRY_S = 60.0


def _default_fees() -> dict[str, dict[str, float]]:
    return {
        "OKX": {"taker_bps": 5.0, "maker_bps": 2.0},
        "HYPERLIQUID": {"taker_bps": 4.5, "maker_bps": 1.5},
    }


@dataclass
class Config:
    coins: list[PoolCoin]
    out: Path
    interval_s: float = 2.0
    enter_bps: list[float] = field(default_factory=lambda: [20.0, 30.0, 50.0])
    exit_bps: float = 5.0
    time_stop_s: float = 14_400.0
    spread_stop_bps: float = 100.0
    max_quote_width_bps: float = 20.0
    stop_cooldown_s: float = 600.0
    one_leg_delay_polls: int = 1
    notional_usd: float = 1_000.0
    depth_levels: int = 5
    fill_price: str = FILL_PRICE_VWAP
    fees: dict[str, dict[str, float]] = field(default_factory=_default_fees)
    universe: str = "configured"
    exclude: list[str] = field(default_factory=list)
    suspect_pct: float = 3.0
    scan_enter_bps: float = 10.0
    max_hot: int = 12
    hot_cooldown_s: float = 600.0
    scan_confirm_rounds: int = 2
    min_hot_s: float = 120.0


def load_config(path: Path) -> Config:
    data: Mapping[str, Any] = json.loads(path.read_text(encoding="utf-8"))
    coins = [
        PoolCoin(
            coin=str(item["coin"]),
            okx_inst_id=str(item["okx_inst_id"]),
            hl_coin=str(item["hl_coin"]),
        )
        for item in data.get("coins", [])
    ]
    return Config(
        coins=coins,
        out=Path(str(data.get("out", "spread_paper_out"))),
        interval_s=float(data.get("interval_s", 2.0)),
        enter_bps=[float(value) for value in data.get("enter_bps", [20.0, 30.0, 50.0])],
        exit_bps=float(data.get("exit_bps", 5.0)),
        time_stop_s=float(data.get("time_stop_s", 14_400.0)),
        spread_stop_bps=float(data.get("spread_stop_bps", 100.0)),
        max_quote_width_bps=float(data.get("max_quote_width_bps", 20.0)),
        stop_cooldown_s=float(data.get("stop_cooldown_s", 600.0)),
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
        universe=str(data.get("universe", "configured")),
        exclude=[str(value) for value in data.get("exclude", [])],
        suspect_pct=float(data.get("suspect_pct", 3.0)),
        scan_enter_bps=float(data.get("scan_enter_bps", 10.0)),
        max_hot=int(data.get("max_hot", 12)),
        hot_cooldown_s=float(data.get("hot_cooldown_s", 600.0)),
        scan_confirm_rounds=int(data.get("scan_confirm_rounds", 2)),
        min_hot_s=float(data.get("min_hot_s", 120.0)),
    )


def build_engine(config: Config) -> SpreadPaperEngine:
    return SpreadPaperEngine(
        coins=[item.coin for item in config.coins],
        enter_bps=config.enter_bps,
        scenarios=SCENARIOS,
        exit_bps=config.exit_bps,
        time_stop_s=config.time_stop_s,
        spread_stop_bps=config.spread_stop_bps,
        max_quote_width_bps=config.max_quote_width_bps,
        stop_cooldown_s=config.stop_cooldown_s,
        one_leg_delay_polls=config.one_leg_delay_polls,
        notional_usd=config.notional_usd,
        fill_price=config.fill_price,
        fees=config.fees,
    )


def build_snapshots(
    ts: int,
    coins: Sequence[PoolCoin],
    okx_quotes: Mapping[str, Quote],
    hl_quotes: Mapping[str, Quote],
) -> list[Snapshot]:
    snapshots: list[Snapshot] = []
    for item in coins:
        quote_a = okx_quotes.get(item.okx_inst_id)
        quote_b = hl_quotes.get(item.hl_coin)
        if quote_a is None or quote_b is None:
            continue
        quote_b = scale_quote(quote_b, item.hl_price_divisor, item.hl_size_multiplier)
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


class ScanWriter:
    """Aggregates scan samples per minute, one CSV per UTC date.

    Older days are compressed to '.csv.gz' exactly like the quotes writer.
    """

    def __init__(self, out_dir: Path, append: bool = True) -> None:
        self._dir = out_dir / "scan"
        self._dir.mkdir(parents=True, exist_ok=True)
        self._append = append
        self._day: str | None = None
        self._file: Any = None
        self._writer: csv.DictWriter[str] | None = None
        self._minute: int | None = None
        self._samples: dict[str, list[float]] = {}
        self._hot: set[str] = set()

    def _compress_older_days(self, day: str) -> None:
        for path in sorted(self._dir.glob("*.csv")):
            if path.stem >= day:
                continue
            gzip_path = path.with_suffix(".csv.gz")
            with path.open("rb") as source, gzip.open(gzip_path, "wb") as target:
                shutil.copyfileobj(source, target)
            path.unlink()

    def write(self, ts: int, scan_values: Mapping[str, float], hot: Sequence[str]) -> None:
        minute = ts - ts % 60
        if self._minute is None:
            self._minute = minute
        elif minute != self._minute:
            self._flush()
            self._minute = minute
        for coin, value in scan_values.items():
            self._samples.setdefault(coin, []).append(value)
        self._hot = set(hot)

    def _flush(self) -> None:
        if self._minute is None:
            return
        rows = aggregate_scan_minute(self._minute, self._samples, self._hot)
        self._samples = {}
        if not rows:
            return
        day = _utc_day(self._minute)
        if day != self._day:
            self._close_file()
            self._compress_older_days(day)
            mode = "a" if self._append else "w"
            self._file = (self._dir / f"{day}.csv").open(mode, encoding="utf-8", newline="")
            self._writer = csv.DictWriter(self._file, fieldnames=SCAN_COLUMNS)
            if self._file.tell() == 0:
                self._writer.writeheader()
            self._day = day
        assert self._writer is not None
        self._writer.writerows(rows)
        self._file.flush()

    def _close_file(self) -> None:
        if self._file is not None:
            self._file.close()
        self._file = None
        self._writer = None
        self._day = None

    def close(self) -> None:
        self._flush()
        self._close_file()


def _fetch_poll(
    coins: Sequence[PoolCoin],
    okx: OKXAdapter,
    hyperliquid: HyperliquidAdapter,
    ts: int | None = None,
) -> list[Snapshot]:
    ts = int(time.time()) if ts is None else ts
    okx_quotes = okx.fetch([item.okx_inst_id for item in coins])
    hl_quotes = hyperliquid.fetch([item.hl_coin for item in coins])
    skipped = okx.skipped + hyperliquid.skipped
    for adapter in (okx, hyperliquid):
        if adapter.skipped and adapter.last_error:
            print(f"{adapter.name}: {adapter.last_error}", file=sys.stderr)
    if skipped:
        print(f"skipped {skipped} venue quotes this poll", file=sys.stderr)
    return build_snapshots(ts, coins, okx_quotes, hl_quotes)


def _fetch_scan(
    okx: OKXAdapter,
    hyperliquid: HyperliquidAdapter,
) -> tuple[dict[str, tuple[float, float]], dict[str, float]]:
    okx_prices = okx.fetch_bids_asks()
    hl_mids = hyperliquid.fetch_all_mids()
    if not okx_prices or not hl_mids:
        print(
            f"scan unavailable: okx={okx.last_error or 'ok'} "
            f"hyperliquid={hyperliquid.last_error or 'ok'}",
            file=sys.stderr,
        )
    return okx_prices, hl_mids


def _refresh_pool(
    config: Config,
    okx: OKXAdapter,
    hyperliquid: HyperliquidAdapter,
    okx_prices: Mapping[str, tuple[float, float]],
    hl_mids: Mapping[str, float],
) -> tuple[list[PoolCoin], list[tuple[str, float]]] | None:
    """Rebuild the pool, or return None when either universe fetch failed.

    Both batch quotes are required: without them same-name coins cannot be
    screened, so the whole refresh is retried instead of widening the pool.
    """
    if not okx_prices or not hl_mids:
        print(
            f"pool refresh skipped: missing batch prices okx={len(okx_prices)} "
            f"hyperliquid={len(hl_mids)}",
            file=sys.stderr,
        )
        return None
    okx_ids = okx.fetch_universe()
    hl_names = hyperliquid.fetch_universe()
    if not okx_ids or not hl_names:
        print(
            f"pool refresh skipped: okx={okx.last_error or 'ok'} "
            f"hyperliquid={hyperliquid.last_error or 'ok'}",
            file=sys.stderr,
        )
        return None
    pairs = pair_universe(okx_ids, hl_names)
    return filter_pool(pairs, okx_prices, hl_mids, config.exclude, config.suspect_pct)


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
    auto = config.universe == "auto"
    pool: list[PoolCoin] = []
    suspects: list[tuple[str, float]] = []
    promotions_at_stats = 0
    next_pool_refresh = 0.0
    hot = HotSet(
        enter_bps=config.scan_enter_bps,
        max_hot=config.max_hot,
        cooldown_s=config.hot_cooldown_s,
        confirm_rounds=config.scan_confirm_rounds,
        min_hot_s=config.min_hot_s,
        resident=[item.coin for item in config.coins],
    )
    scan_writer: ScanWriter | None = ScanWriter(config.out) if auto else None
    try:
        while not stop.is_set():
            started = time.monotonic()
            ts = int(time.time())
            if auto:
                assert scan_writer is not None
                okx_prices, hl_mids = _fetch_scan(okx, hyperliquid)
                if time.monotonic() >= next_pool_refresh:
                    refreshed = _refresh_pool(config, okx, hyperliquid, okx_prices, hl_mids)
                    if refreshed is not None:
                        pool, suspects = refreshed
                        engine.add_coins([item.coin for item in pool])
                        print(
                            f"pool: coins={len(pool)} suspects={len(suspects)}"
                            + "".join(f" {coin}:{pct:.1f}%" for coin, pct in suspects),
                            file=sys.stderr,
                        )
                        next_pool_refresh = time.monotonic() + POOL_REFRESH_S
                    else:
                        next_pool_refresh = time.monotonic() + POOL_REFRESH_RETRY_S
                scan_values = scan_spreads(pool, okx_prices, hl_mids)
                hot.update(ts, scan_values, engine.coins_with_open_or_pending())
                scan_writer.write(ts, scan_values, hot.coins)
                by_coin = {item.coin: item for item in pool}
                poll_coins = [by_coin[coin] for coin in hot.coins if coin in by_coin]
                snapshots = _fetch_poll(poll_coins, okx, hyperliquid, ts)
            else:
                snapshots = _fetch_poll(config.coins, okx, hyperliquid)
            for snapshot in snapshots:
                quotes.write(snapshot)
                trades.write(engine.feed(snapshot))
            elapsed = time.monotonic() - started
            polls += 1
            poll_seconds += elapsed
            skipped_okx += okx.skipped
            skipped_hl += hyperliquid.skipped
            if time.monotonic() >= next_stats:
                line = (
                    f"stats: polls={polls} avg_poll_s={poll_seconds / polls:.3f} "
                    f"skipped_okx={skipped_okx} skipped_hl={skipped_hl}"
                )
                if auto:
                    line += (
                        f" pool={len(pool)} suspects={len(suspects)}"
                        f" hot={','.join(hot.coins)}"
                        f" promotions={hot.promotions - promotions_at_stats}"
                    )
                    promotions_at_stats = hot.promotions
                print(line, file=sys.stderr)
                next_stats = time.monotonic() + STATS_INTERVAL_S
            # An over-running poll starts the next one late instead of queueing.
            stop.wait(max(0.0, config.interval_s - elapsed))
    finally:
        trades.write(engine.finish())
        if scan_writer is not None:
            scan_writer.close()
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
