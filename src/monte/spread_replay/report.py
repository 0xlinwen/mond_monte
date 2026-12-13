"""Ranking, normal-spread, frequency and per-day report for spread replay.

build_report takes the same duck-typed window as analytics (grid_ms, ts_ns,
series) and returns a Report with rank, freq, daily and coverage blocks.
render_text keeps the table 1-6 columns and ordering of the Asian-host
analyze2_np.py / freq2_np.py output so the two can be compared line by line.
"""

from __future__ import annotations

from collections import Counter
from dataclasses import dataclass, field, replace
from datetime import datetime, timezone
import json
from typing import Any, Iterable, Mapping, Sequence
import numpy as np

from . import analytics
from .analytics import ReplayConfig, Trade


@dataclass(frozen=True)
class RankRow:
    rank: int
    combo: str
    a: str
    b: str
    n_coins: int
    opens: int
    take_profit: int
    stop_loss: int
    hold: int
    net_usd_base: float
    net_usd_12: float
    net_usd_6: float
    per_hour_12: float

    def as_dict(self) -> dict[str, object]:
        return {
            "rank": self.rank,
            "combo": self.combo,
            "venues": [self.a, self.b],
            "n_coins": self.n_coins,
            "opens": self.opens,
            "take_profit": self.take_profit,
            "stop_loss": self.stop_loss,
            "hold": self.hold,
            "net_usd_base": self.net_usd_base,
            "net_usd_12bps": self.net_usd_12,
            "net_usd_6bps": self.net_usd_6,
            "per_hour_12bps": self.per_hour_12,
        }


@dataclass(frozen=True)
class FrequencyRow:
    combo: str
    a: str
    b: str
    n_coins: int
    day: str | None
    filtered: bool
    threshold_bps: float
    events: int
    events_per_hour: float
    median_duration_ms: float | None
    valid_ratio: float

    def as_dict(self) -> dict[str, object]:
        return {
            "combo": self.combo,
            "venues": [self.a, self.b],
            "n_coins": self.n_coins,
            "day": self.day,
            "filtered": self.filtered,
            "threshold_bps": self.threshold_bps,
            "events": self.events,
            "events_per_hour": self.events_per_hour,
            "median_duration_ms": self.median_duration_ms,
            "valid_ratio": self.valid_ratio,
        }


@dataclass(frozen=True)
class DailyRow:
    combo: str
    a: str
    b: str
    day: str
    opens: int
    take_profit: int
    stop_loss: int
    hold: int
    net_usd_base: float
    net_usd_12: float
    net_usd_6: float

    def as_dict(self) -> dict[str, object]:
        return {
            "combo": self.combo,
            "venues": [self.a, self.b],
            "day": self.day,
            "opens": self.opens,
            "take_profit": self.take_profit,
            "stop_loss": self.stop_loss,
            "hold": self.hold,
            "net_usd_base": self.net_usd_base,
            "net_usd_12bps": self.net_usd_12,
            "net_usd_6bps": self.net_usd_6,
        }


@dataclass(frozen=True)
class ExcludedCombo:
    combo: str
    a: str
    b: str
    n_coins: int

    def as_dict(self) -> dict[str, object]:
        return {
            "combo": self.combo,
            "venues": [self.a, self.b],
            "n_coins": self.n_coins,
        }


@dataclass(frozen=True)
class Coverage:
    n_rows: int
    warmup_rows: int
    window_hours: float
    grid_ms: int
    notional_usd: float
    min_common_coins: int
    entry_bps: float
    take_profit_bps: float
    stop_loss_bps: float
    cooldown_s: float
    width_bps: float
    e12_bps: float
    g12_bps: float
    excluded_coins: tuple[str, ...]
    days: tuple[str, ...]
    venues: tuple[str, ...]
    coins: tuple[str, ...]
    series_count: int
    combinations: int
    excluded: tuple[ExcludedCombo, ...]

    def as_dict(self) -> dict[str, object]:
        return {
            "n_rows": self.n_rows,
            "warmup_rows": self.warmup_rows,
            "window_hours": self.window_hours,
            "grid_ms": self.grid_ms,
            "notional_usd": self.notional_usd,
            "min_common_coins": self.min_common_coins,
            "entry_bps": self.entry_bps,
            "take_profit_bps": self.take_profit_bps,
            "stop_loss_bps": self.stop_loss_bps,
            "cooldown_s": self.cooldown_s,
            "width_bps": self.width_bps,
            "e12_bps": self.e12_bps,
            "g12_bps": self.g12_bps,
            "excluded_coins": list(self.excluded_coins),
            "days": list(self.days),
            "venues": list(self.venues),
            "coins": list(self.coins),
            "series_count": self.series_count,
            "combinations": self.combinations,
            "excluded": [item.as_dict() for item in self.excluded],
        }


@dataclass(frozen=True)
class Report:
    rank: list[RankRow]
    freq: list[FrequencyRow]
    daily: list[DailyRow]
    coverage: Coverage
    e12_rank: list[RankRow] = field(default_factory=list)
    static_rank: list[RankRow] = field(default_factory=list)
    roll_rank: list[RankRow] = field(default_factory=list)

    def as_dict(self) -> dict[str, object]:
        return {
            "coverage": self.coverage.as_dict(),
            "rank": [row.as_dict() for row in self.rank],
            "e12_rank": [row.as_dict() for row in self.e12_rank],
            "static_rank": [row.as_dict() for row in self.static_rank],
            "roll_rank": [row.as_dict() for row in self.roll_rank],
            "freq": [row.as_dict() for row in self.freq],
            "daily": [row.as_dict() for row in self.daily],
        }

    def to_json(self) -> str:
        return json.dumps(self.as_dict(), ensure_ascii=False, indent=2)


@dataclass
class _FreqAcc:
    events: int = 0
    durations: list[float] = field(default_factory=list)
    day_events: Counter[str] = field(default_factory=Counter)
    day_durations: dict[str, list[float]] = field(default_factory=dict)


@dataclass(frozen=True)
class _ComboRecord:
    a: str
    b: str
    combo: str
    common: tuple[str, ...]
    variants: dict[str, list[Trade]]
    freq: dict[tuple[bool, float], _FreqAcc]
    valid_ratio: float


def _finite(value: float) -> float | None:
    return float(value) if np.isfinite(value) else None


def _median(values: Sequence[float]) -> float | None:
    if not values:
        return None
    return float(np.median(values))


def _utc_iso(ts_ns: int) -> str:
    return datetime.fromtimestamp(int(ts_ns) // 1_000_000_000, tz=timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def _day_hours(window: Any, start_index: int = 0) -> dict[str, float]:
    ts = np.asarray(window.ts_ns, dtype=np.int64)[start_index:]
    if ts.size == 0:
        return {}
    day_index = ts // analytics.NS_PER_DAY
    unique, counts = np.unique(day_index, return_counts=True)
    return {
        analytics.utc_day(int(index * analytics.NS_PER_DAY)): int(count) * float(window.grid_ms) / 1000.0 / 3600.0
        for index, count in zip(unique, counts)
    }


def rank_rows(rows: Iterable[RankRow]) -> list[RankRow]:
    """Sort by base net USD descending; equal values keep their input order."""
    ordered = sorted(rows, key=lambda row: -row.net_usd_base)
    return [replace(row, rank=index) for index, row in enumerate(ordered, start=1)]


def _summary(trades: Sequence[Trade]) -> tuple[int, int, int, int]:
    take_profit = sum(1 for trade in trades if trade.kind == "TP")
    stop_loss = sum(1 for trade in trades if trade.kind == "SL")
    hold = sum(1 for trade in trades if trade.kind == "HOLD")
    return len(trades), take_profit, stop_loss, hold


def _combo_row(
    record: _ComboRecord,
    trades: Sequence[Trade],
    config: ReplayConfig,
    hours: float,
) -> RankRow:
    base_fee = analytics.combo_fee_bps(config, record.a, record.b)
    tier_1 = config.fee_tiers_bps[1]
    tier_2 = config.fee_tiers_bps[2]
    caps = [trade.cap_bps for trade in trades]
    net_base = analytics.net_usd(caps, base_fee, config.notional_usd)
    net_12 = analytics.net_usd(caps, tier_1, config.notional_usd)
    net_6 = analytics.net_usd(caps, tier_2, config.notional_usd)
    opens, take_profit, stop_loss, hold = _summary(trades)
    return RankRow(
        rank=0,
        combo=record.combo,
        a=record.a,
        b=record.b,
        n_coins=len(record.common),
        opens=opens,
        take_profit=take_profit,
        stop_loss=stop_loss,
        hold=hold,
        net_usd_base=net_base,
        net_usd_12=net_12,
        net_usd_6=net_6,
        per_hour_12=net_12 / hours if hours > 0 else 0.0,
    )


def _full_freq_rows(record: _ComboRecord, config: ReplayConfig, hours: float) -> list[FrequencyRow]:
    rows = []
    for filtered in (False, True):
        for threshold in config.freq_bps:
            acc = record.freq[(filtered, threshold)]
            rows.append(
                FrequencyRow(
                    combo=record.combo,
                    a=record.a,
                    b=record.b,
                    n_coins=len(record.common),
                    day=None,
                    filtered=filtered,
                    threshold_bps=threshold,
                    events=acc.events,
                    events_per_hour=acc.events / hours if hours > 0 else 0.0,
                    median_duration_ms=_median(acc.durations),
                    valid_ratio=record.valid_ratio,
                )
            )
    return rows


def _day_freq_rows(
    record: _ComboRecord,
    config: ReplayConfig,
    day_hours: dict[str, float],
) -> list[FrequencyRow]:
    rows = []
    for filtered in (False, True):
        for threshold in config.freq_bps:
            acc = record.freq[(filtered, threshold)]
            for day in sorted(acc.day_events):
                events = acc.day_events[day]
                hours = day_hours.get(day, 0.0)
                rows.append(
                    FrequencyRow(
                        combo=record.combo,
                        a=record.a,
                        b=record.b,
                        n_coins=len(record.common),
                        day=day,
                        filtered=filtered,
                        threshold_bps=threshold,
                        events=events,
                        events_per_hour=events / hours if hours > 0 else 0.0,
                        median_duration_ms=_median(acc.day_durations.get(day, [])),
                        valid_ratio=record.valid_ratio,
                    )
                )
    return rows


def _daily_rows(
    record: _ComboRecord,
    trades: Sequence[Trade],
    config: ReplayConfig,
    days: Sequence[str],
) -> list[DailyRow]:
    by_day: dict[str, list[Trade]] = {}
    for trade in trades:
        by_day.setdefault(trade.day, []).append(trade)
    base_fee = analytics.combo_fee_bps(config, record.a, record.b)
    rows = []
    for day in days:
        day_trades = by_day.get(day, [])
        caps = [trade.cap_bps for trade in day_trades]
        opens, take_profit, stop_loss, hold = _summary(day_trades)
        rows.append(
            DailyRow(
                combo=record.combo,
                a=record.a,
                b=record.b,
                day=day,
                opens=opens,
                take_profit=take_profit,
                stop_loss=stop_loss,
                hold=hold,
                net_usd_base=analytics.net_usd(caps, base_fee, config.notional_usd),
                net_usd_12=analytics.net_usd(caps, config.fee_tiers_bps[1], config.notional_usd),
                net_usd_6=analytics.net_usd(caps, config.fee_tiers_bps[2], config.notional_usd),
            )
        )
    return rows


def build_report(window: Any, config: ReplayConfig | None = None) -> Report:
    config = ReplayConfig() if config is None else config
    total_rows = int(np.asarray(window.ts_ns).size)
    start_index = analytics.trade_start_index(window, config)
    n_rows = total_rows - start_index
    hours = analytics.window_hours(window, start_index)
    series = window.series
    all_coins = sorted(
        {coin for (_, coin) in series if coin not in config.exclude_coins}
    )
    day_hours = _day_hours(window, start_index)
    records: list[_ComboRecord] = []
    excluded: list[ExcludedCombo] = []
    rows_by_variant: dict[str, list[RankRow]] = {"base": [], "e12": [], "static": [], "roll": []}
    base_trades: dict[tuple[str, str], list[Trade]] = {}

    for a, b in analytics.venue_combinations(config):
        common = tuple(
            coin for coin in all_coins if (a, coin) in series and (b, coin) in series
        )
        combo = analytics.combo_label(a, b)
        if len(common) < config.min_common_coins:
            excluded.append(ExcludedCombo(combo, a, b, len(common)))
            continue
        variants: dict[str, list[Trade]] = {"base": [], "e12": [], "static": [], "roll": []}
        freq: dict[tuple[bool, float], _FreqAcc] = {
            (filtered, threshold): _FreqAcc()
            for filtered in (False, True)
            for threshold in config.freq_bps
        }
        valid_points = 0
        filtered_points = 0
        for coin in common:
            pair = analytics.prepare_pair(window, coin, a, b, config)
            valid_points += int(pair.vv[start_index:].sum())
            filtered_points += int(pair.fl[start_index:].sum())
            static = analytics.static_norm(pair, start_index)
            rolling = analytics.roll_norm(pair, config)
            specs = (
                ("base", config.entry_bps, None, config.take_profit_bps),
                ("e12", config.e12_bps, None, config.g12_bps),
                ("static", config.entry_bps, static, config.take_profit_bps),
                ("roll", config.entry_bps, rolling, config.take_profit_bps),
            )
            for key, entry_bps, norm, take_profit in specs:
                cond = analytics.entry_condition(pair, entry_bps, norm)
                runs = analytics.event_runs(cond, pair.x, pair.y)
                tradeable = runs.starts >= start_index
                variants[key].extend(
                    analytics.simulate(
                        pair,
                        runs.starts[tradeable],
                        runs.directions[tradeable],
                        config,
                        take_profit_bps=take_profit,
                    )
                )
            for filtered in (False, True):
                base = pair.fl if filtered else pair.vv
                for threshold in config.freq_bps:
                    starts, lengths = analytics.threshold_runs(base & (pair.s >= threshold))
                    tradeable = starts >= start_index
                    starts = starts[tradeable]
                    lengths = lengths[tradeable]
                    acc = freq[(filtered, threshold)]
                    acc.events += int(starts.size)
                    for start, length in zip(starts, lengths):
                        duration = float(length) * pair.grid_ms
                        acc.durations.append(duration)
                        day = analytics.utc_day(int(pair.ts_ns[int(start)]))
                        acc.day_events[day] += 1
                        acc.day_durations.setdefault(day, []).append(duration)
        total_points = len(common) * n_rows
        record = _ComboRecord(
            a=a,
            b=b,
            combo=combo,
            common=common,
            variants=variants,
            freq=freq,
            valid_ratio=(filtered_points / total_points) if total_points else 0.0,
        )
        records.append(record)
        base_trades[(a, b)] = variants["base"]
        for key, trades in variants.items():
            rows_by_variant[key].append(_combo_row(record, trades, config, hours))

    base_rank = rank_rows(rows_by_variant["base"])
    e12_rank = rank_rows(rows_by_variant["e12"])
    static_rank = rank_rows(rows_by_variant["static"])
    roll_rank = rank_rows(rows_by_variant["roll"])

    first_threshold = config.freq_bps[0]
    record_by_combo = {record.combo: record for record in records}

    def full_rate(record: _ComboRecord) -> float:
        acc = record.freq[(True, first_threshold)]
        return acc.events / hours if hours > 0 else 0.0

    ordered_records = sorted(records, key=lambda record: -full_rate(record))
    freq_rows: list[FrequencyRow] = []
    for record in ordered_records:
        freq_rows.extend(_full_freq_rows(record, config, hours))
    for record in ordered_records:
        freq_rows.extend(_day_freq_rows(record, config, day_hours))

    daily_rows: list[DailyRow] = []
    for row in base_rank:
        record = record_by_combo[row.combo]
        daily_rows.extend(
            _daily_rows(record, base_trades[(record.a, record.b)], config, sorted(day_hours))
        )

    coverage = Coverage(
        n_rows=n_rows,
        warmup_rows=start_index,
        window_hours=hours,
        grid_ms=int(window.grid_ms),
        notional_usd=config.notional_usd,
        min_common_coins=config.min_common_coins,
        entry_bps=config.entry_bps,
        take_profit_bps=config.take_profit_bps,
        stop_loss_bps=config.stop_loss_bps,
        cooldown_s=config.cooldown_s,
        width_bps=config.width_bps,
        e12_bps=config.e12_bps,
        g12_bps=config.g12_bps,
        excluded_coins=tuple(sorted(config.exclude_coins)),
        days=tuple(sorted(day_hours)),
        venues=config.venues,
        coins=tuple(all_coins),
        series_count=len(series),
        combinations=len(records),
        excluded=tuple(excluded),
    )
    return Report(
        rank=base_rank,
        freq=freq_rows,
        daily=daily_rows,
        coverage=coverage,
        e12_rank=e12_rank,
        static_rank=static_rank,
        roll_rank=roll_rank,
    )


RANK_HEADER = "排名 组合              共同币 开仓 止盈 止损 仍持 净美元@基础 @12bps @6bps 每小时@12 1h名次"


def _rank_line(row: RankRow) -> str:
    return "%2d %-18s %3d %4d %4d %3d %5d %8.1f %7.1f %7.1f %7.2f %5s" % (
        row.rank,
        row.combo,
        row.n_coins,
        row.opens,
        row.take_profit,
        row.stop_loss,
        row.hold,
        row.net_usd_base,
        row.net_usd_12,
        row.net_usd_6,
        row.per_hour_12,
        "-",
    )


def _render_rank_table(title: str, rows: Sequence[RankRow], limit: int | None = None) -> list[str]:
    lines = [title, RANK_HEADER]
    selected = list(rows if limit is None else rows[:limit])
    if not selected:
        lines.append("（无组合）")
    else:
        lines.extend(_rank_line(row) for row in selected)
    lines.append("")
    return lines


def _full_rate(cells: Mapping[tuple[bool, float], FrequencyRow], filtered: bool, threshold: float) -> float:
    row = cells.get((filtered, threshold))
    return 0.0 if row is None else row.events_per_hour


def _day_events(cells: Mapping[tuple[bool, float], FrequencyRow], filtered: bool, threshold: float) -> int:
    row = cells.get((filtered, threshold))
    return 0 if row is None else row.events


def _render_freq(report: Report) -> list[str]:
    full = [row for row in report.freq if row.day is None]
    per_day = [row for row in report.freq if row.day is not None]
    thresholds = sorted({row.threshold_bps for row in full})
    label = "/".join(f"{threshold:g}" for threshold in thresholds)
    lines = [f"== 表5 过滤版频率（全窗口与按 UTC 日，@{label}） =="]
    header = "组合              共同币 F有效% |" + "".join(f" F@{threshold:g}" for threshold in thresholds)
    header += " |" + "".join(f" U@{threshold:g}" for threshold in thresholds)
    lines.append(header)
    by_combo: dict[str, dict[tuple[bool, float], FrequencyRow]] = {}
    for row in full:
        by_combo.setdefault(row.combo, {})[(row.filtered, row.threshold_bps)] = row
    for combo, cells in by_combo.items():
        any_row = next(iter(cells.values()))
        values = "".join(
            f" {_full_rate(cells, True, threshold):7.1f}" for threshold in thresholds
        )
        values += " |" + "".join(
            f" {_full_rate(cells, False, threshold):7.1f}" for threshold in thresholds
        )
        lines.append(
            "%-18s %3d %6.1f |%s" % (combo, any_row.n_coins, any_row.valid_ratio * 100.0, values)
        )
    lines.append("")
    lines.append("按 UTC 日：")
    lines.append(
        "组合              日期       "
        + "".join(f" F@{threshold:g}" for threshold in thresholds)
        + "".join(f" U@{threshold:g}" for threshold in thresholds)
    )
    day_cells: dict[tuple[str, str], dict[tuple[bool, float], FrequencyRow]] = {}
    for row in per_day:
        assert row.day is not None
        day_cells.setdefault((row.combo, row.day), {})[(row.filtered, row.threshold_bps)] = row
    for (combo, day), cells in day_cells.items():
        values = "".join(f" {_day_events(cells, True, t):7d}" for t in thresholds)
        values += "".join(f" {_day_events(cells, False, t):7d}" for t in thresholds)
        lines.append("%-18s %s %s" % (combo, day, values))
    lines.append("")
    return lines


def render_text(report: Report) -> str:
    coverage = report.coverage
    lines = [
        "价差回放报告（%d 所两两组合，去 %s；每腿 %g 美元）"
        % (
            len(coverage.venues),
            ",".join(coverage.excluded_coins) or "无",
            coverage.notional_usd,
        ),
        "覆盖：%d 点（预热 %d 点），%.4f 小时，%d 个 UTC 日（%s .. %s），%d 个 (所,币)，%d 组合；网格 %d 毫秒"
        % (
            coverage.n_rows,
            coverage.warmup_rows,
            coverage.window_hours,
            len(coverage.days),
            coverage.days[0] if coverage.days else "-",
            coverage.days[-1] if coverage.days else "-",
            coverage.series_count,
            coverage.combinations,
            coverage.grid_ms,
        ),
        "口径：PriceForNotional 价差；首档宽度和 <= %g bps；入场 E%g、止盈 G%g；止损 %g；冷却 %g 秒；"
        "无超时；窗口末 HOLD；净美元 = (价差 bps - 费率 bps) * 名义额 / 1e4；按开仓 UTC 日归属。"
        % (
            coverage.width_bps,
            coverage.entry_bps,
            coverage.take_profit_bps,
            coverage.stop_loss_bps,
            coverage.cooldown_s,
        ),
    ]
    if coverage.excluded:
        lines.append(
            "共同币少于 %d 个、未计入：" % coverage.min_common_coins
            + ", ".join(f"{item.combo}({item.n_coins})" for item in coverage.excluded)
        )
    lines.append("")
    lines.extend(
        _render_rank_table(
            "== 表1 排名：(E%g,G%g)，延迟(b)，基础档费后净美元从高到低（全 %d 组合） =="
            % (coverage.entry_bps, coverage.take_profit_bps, len(report.rank)),
            report.rank,
        )
    )
    lines.extend(
        _render_rank_table(
            "== 表2 (E%g,G%g)，延迟(b) 前 10 ==" % (coverage.e12_bps, coverage.g12_bps),
            report.e12_rank,
            10,
        )
    )
    lines.extend(
        _render_rank_table(
            "== 表3 常态修正（窗口全段中位数，含未来数据）(E%g,G%g) 延迟(b) 前 10 =="
            % (coverage.entry_bps, coverage.take_profit_bps),
            report.static_rank,
            10,
        )
    )
    lines.extend(
        _render_rank_table(
            "== 表4 常态修正（前 1 小时滚动中位数）(E%g,G%g) 延迟(b) 前 10 =="
            % (coverage.entry_bps, coverage.take_profit_bps),
            report.roll_rank,
            10,
        )
    )
    lines.extend(_render_freq(report))
    lines.append(
        "== 表6 各组合逐日净美元（按开仓 UTC 日归属，E%g/G%g，延迟(b)） =="
        % (coverage.entry_bps, coverage.take_profit_bps)
    )
    lines.append("组合              日期       开仓 止盈 止损 仍持 净美元@基础 @12bps @6bps")
    if not report.daily:
        lines.append("（无交易）")
    for row in report.daily:
        lines.append(
            "%-18s %s %4d %4d %3d %5d %8.1f %7.1f %7.1f"
            % (
                row.combo,
                row.day,
                row.opens,
                row.take_profit,
                row.stop_loss,
                row.hold,
                row.net_usd_base,
                row.net_usd_12,
                row.net_usd_6,
            )
        )
    return "\n".join(lines)
