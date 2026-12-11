"""Daily report for closed spread paper trades.

Reads the JSONL file written by the paper engine. Each line is one closed
virtual trade; a trade belongs to the UTC day of its `t_open` timestamp.
The report answers "per 1000 USD leg, how many chances per day and how much
did it make".

Fee and funding totals are converted from basis points of `notional_usd`:
`fee_bps / 10_000 * notional_usd`, and the same for funding.
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass, field
from datetime import datetime, timezone
import json
from pathlib import Path
import sys
import unicodedata
from typing import Any, Sequence

REQUIRED_FIELDS = frozenset(
    {
        "coin",
        "scenario",
        "enter_bps",
        "direction",
        "t_signal",
        "t_open",
        "t_close",
        "signal_bps",
        "open_bps",
        "close_bps",
        "exit_reason",
        "max_adverse_bps",
        "fee_bps",
        "funding_bps",
        "net_bps",
        "notional_usd",
        "net_usd",
        "depth_ok",
    }
)

EXIT_REASON_ORDER = ("converged", "time_stop", "spread_stop", "open_at_end")


@dataclass(frozen=True)
class Trade:
    coin: str
    scenario: str
    enter_bps: float
    day: str
    t_open: float
    t_close: float
    exit_reason: str
    max_adverse_bps: float
    fee_bps: float
    funding_bps: float
    net_bps: float
    notional_usd: float
    net_usd: float
    depth_ok: bool


@dataclass
class _Acc:
    trades: int = 0
    wins: int = 0
    net_bps_sum: float = 0.0
    net_usd_sum: float = 0.0
    hold_minutes_sum: float = 0.0
    max_adverse_bps: float = float("-inf")
    exit_reasons: dict[str, int] = field(default_factory=dict)
    depth_ok: int = 0
    fee_usd: float = 0.0
    funding_usd: float = 0.0

    def add(self, trade: Trade) -> None:
        self.trades += 1
        if trade.net_usd > 0:
            self.wins += 1
        self.net_bps_sum += trade.net_bps
        self.net_usd_sum += trade.net_usd
        self.hold_minutes_sum += (trade.t_close - trade.t_open) / 60.0
        self.max_adverse_bps = max(self.max_adverse_bps, trade.max_adverse_bps)
        self.exit_reasons[trade.exit_reason] = self.exit_reasons.get(trade.exit_reason, 0) + 1
        if trade.depth_ok:
            self.depth_ok += 1
        self.fee_usd += trade.fee_bps / 10_000.0 * trade.notional_usd
        self.funding_usd += trade.funding_bps / 10_000.0 * trade.notional_usd


@dataclass(frozen=True)
class Summary:
    trades: int
    win_rate: float
    avg_net_bps: float
    total_net_usd: float
    avg_hold_minutes: float
    max_adverse_bps: float
    exit_reasons: dict[str, int]
    depth_ok_ratio: float
    fee_usd: float
    funding_usd: float

    def as_dict(self) -> dict[str, object]:
        return {
            "trades": self.trades,
            "win_rate": self.win_rate,
            "avg_net_bps": self.avg_net_bps,
            "total_net_usd": self.total_net_usd,
            "avg_hold_minutes": self.avg_hold_minutes,
            "max_adverse_bps": self.max_adverse_bps,
            "exit_reasons": self.exit_reasons,
            "depth_ok_ratio": self.depth_ok_ratio,
            "fee_usd": self.fee_usd,
            "funding_usd": self.funding_usd,
        }


@dataclass(frozen=True)
class DayRow:
    day: str
    scenario: str
    enter_bps: float
    summary: Summary

    def as_dict(self) -> dict[str, object]:
        return {
            "day": self.day,
            "scenario": self.scenario,
            "enter_bps": self.enter_bps,
            **self.summary.as_dict(),
        }


@dataclass(frozen=True)
class CoinRow:
    coin: str
    scenario: str
    enter_bps: float
    summary: Summary

    def as_dict(self) -> dict[str, object]:
        return {
            "coin": self.coin,
            "scenario": self.scenario,
            "enter_bps": self.enter_bps,
            **self.summary.as_dict(),
        }


@dataclass(frozen=True)
class DailyRow:
    scenario: str
    enter_bps: float
    sample_days: int
    trades_per_day: float
    net_usd_per_day: float

    def as_dict(self) -> dict[str, object]:
        return {
            "scenario": self.scenario,
            "enter_bps": self.enter_bps,
            "sample_days": self.sample_days,
            "trades_per_day": self.trades_per_day,
            "net_usd_per_day": self.net_usd_per_day,
        }


@dataclass(frozen=True)
class Report:
    by_day: list[DayRow]
    by_coin: list[CoinRow]
    daily: list[DailyRow]
    sample_days: int
    skipped_lines: int

    def as_dict(self) -> dict[str, object]:
        return {
            "sample_days": self.sample_days,
            "skipped_lines": self.skipped_lines,
            "by_day": [row.as_dict() for row in self.by_day],
            "by_coin": [row.as_dict() for row in self.by_coin],
            "daily": [row.as_dict() for row in self.daily],
        }


def _utc_day(timestamp: float) -> str:
    return datetime.fromtimestamp(timestamp, tz=timezone.utc).strftime("%Y-%m-%d")


def _parse_trade(raw: dict[str, Any]) -> Trade:
    missing = REQUIRED_FIELDS.difference(raw)
    if missing:
        raise ValueError(f"missing fields: {', '.join(sorted(missing))}")
    t_open = float(raw["t_open"])
    return Trade(
        coin=str(raw["coin"]),
        scenario=str(raw["scenario"]),
        enter_bps=float(raw["enter_bps"]),
        day=_utc_day(t_open),
        t_open=t_open,
        t_close=float(raw["t_close"]),
        exit_reason=str(raw["exit_reason"]),
        max_adverse_bps=float(raw["max_adverse_bps"]),
        fee_bps=float(raw["fee_bps"]),
        funding_bps=float(raw["funding_bps"]),
        net_bps=float(raw["net_bps"]),
        notional_usd=float(raw["notional_usd"]),
        net_usd=float(raw["net_usd"]),
        depth_ok=bool(raw["depth_ok"]),
    )


def load_trades(path: Path) -> tuple[list[Trade], int]:
    """Load closed trades, skipping lines that are not valid trade objects."""
    trades: list[Trade] = []
    skipped = 0
    with path.open(encoding="utf-8") as handle:
        for line in handle:
            text = line.strip()
            if not text:
                continue
            try:
                raw = json.loads(text)
                if not isinstance(raw, dict):
                    raise ValueError("trade is not a JSON object")
                trades.append(_parse_trade(raw))
            except (json.JSONDecodeError, TypeError, ValueError):
                skipped += 1
    return trades, skipped


def _summary(acc: _Acc) -> Summary:
    return Summary(
        trades=acc.trades,
        win_rate=acc.wins / acc.trades,
        avg_net_bps=acc.net_bps_sum / acc.trades,
        total_net_usd=acc.net_usd_sum,
        avg_hold_minutes=acc.hold_minutes_sum / acc.trades,
        max_adverse_bps=acc.max_adverse_bps,
        exit_reasons=dict(acc.exit_reasons),
        depth_ok_ratio=acc.depth_ok / acc.trades,
        fee_usd=acc.fee_usd,
        funding_usd=acc.funding_usd,
    )


def build_report(
    trades: Sequence[Trade],
    *,
    day: str | None = None,
    depth_ok_only: bool = False,
    skipped_lines: int = 0,
) -> Report:
    selected = [
        trade
        for trade in trades
        if (day is None or trade.day == day) and (not depth_ok_only or trade.depth_ok)
    ]

    by_day: dict[tuple[str, str, float], _Acc] = {}
    by_coin: dict[tuple[str, str, float], _Acc] = {}
    by_scenario: dict[tuple[str, float], _Acc] = {}
    for trade in selected:
        by_day.setdefault((trade.day, trade.scenario, trade.enter_bps), _Acc()).add(trade)
        by_coin.setdefault((trade.coin, trade.scenario, trade.enter_bps), _Acc()).add(trade)
        by_scenario.setdefault((trade.scenario, trade.enter_bps), _Acc()).add(trade)

    day_rows = [
        DayRow(day_value, scenario, enter_bps, _summary(acc))
        for (day_value, scenario, enter_bps), acc in sorted(by_day.items())
    ]
    coin_rows = sorted(
        (
            CoinRow(coin, scenario, enter_bps, _summary(acc))
            for (coin, scenario, enter_bps), acc in by_coin.items()
        ),
        key=lambda row: (-row.summary.total_net_usd, row.coin, row.scenario, row.enter_bps),
    )

    sample_days = len({trade.day for trade in selected})
    daily_rows = [
        DailyRow(
            scenario=scenario,
            enter_bps=enter_bps,
            sample_days=sample_days,
            trades_per_day=acc.trades / sample_days,
            net_usd_per_day=acc.net_usd_sum / sample_days,
        )
        for (scenario, enter_bps), acc in sorted(by_scenario.items())
    ]

    return Report(
        by_day=day_rows,
        by_coin=coin_rows,
        daily=daily_rows,
        sample_days=sample_days,
        skipped_lines=skipped_lines,
    )


def _display_width(value: str) -> int:
    return sum(2 if unicodedata.east_asian_width(char) in ("W", "F") else 1 for char in value)


def _pad(value: str, width: int) -> str:
    return value + " " * max(0, width - _display_width(value))


def _format_table(headers: Sequence[str], rows: Sequence[Sequence[str]]) -> list[str]:
    widths = [
        max(_display_width(header), *(_display_width(row[index]) for row in rows))
        for index, header in enumerate(headers)
    ]
    lines = ["  ".join(_pad(header, width) for header, width in zip(headers, widths)).rstrip()]
    lines.append("  ".join("-" * width for width in widths))
    lines.extend(
        "  ".join(_pad(value, width) for value, width in zip(row, widths)).rstrip()
        for row in rows
    )
    return lines


def _fmt_number(value: float) -> str:
    return f"{value:.6g}"


def _fmt_usd(value: float) -> str:
    return f"{value:.2f}"


def _fmt_bps(value: float) -> str:
    return f"{value:.2f}"


def _fmt_rate(value: float) -> str:
    return f"{value * 100:.1f}%"


def _fmt_minutes(value: float) -> str:
    return f"{value:.1f}"


def _fmt_exit_reasons(counts: dict[str, int]) -> str:
    ordered = [reason for reason in EXIT_REASON_ORDER if reason in counts]
    ordered.extend(sorted(reason for reason in counts if reason not in EXIT_REASON_ORDER))
    return ",".join(f"{reason}={counts[reason]}" for reason in ordered)


def _summary_cells(summary: Summary) -> list[str]:
    return [
        str(summary.trades),
        _fmt_rate(summary.win_rate),
        _fmt_bps(summary.avg_net_bps),
        _fmt_usd(summary.total_net_usd),
        _fmt_minutes(summary.avg_hold_minutes),
        _fmt_bps(summary.max_adverse_bps),
        _fmt_exit_reasons(summary.exit_reasons),
        _fmt_rate(summary.depth_ok_ratio),
        _fmt_usd(summary.fee_usd),
        _fmt_usd(summary.funding_usd),
    ]


SUMMARY_HEADERS = [
    "笔数",
    "胜率",
    "平均net_bps",
    "合计net_usd",
    "平均持仓分钟",
    "最大不利bps",
    "退出原因",
    "depth_ok占比",
    "手续费USD",
    "资金费USD",
]


def render_text(report: Report) -> str:
    if not report.by_day:
        lines = ["没有交易"]
        if report.skipped_lines:
            lines.append(f"跳过了 {report.skipped_lines} 行")
        return "\n".join(lines)

    lines = ["按天 / 场景 / 入场阈值"]
    lines.extend(
        _format_table(
            ["日期", "场景", "入场bps", *SUMMARY_HEADERS],
            [
                [row.day, row.scenario, _fmt_number(row.enter_bps), *_summary_cells(row.summary)]
                for row in report.by_day
            ],
        )
    )
    lines.append("")
    lines.append("按币 / 场景 / 入场阈值（按合计 net_usd 降序）")
    lines.extend(
        _format_table(
            ["币", "场景", "入场bps", *SUMMARY_HEADERS],
            [
                [row.coin, row.scenario, _fmt_number(row.enter_bps), *_summary_cells(row.summary)]
                for row in report.by_coin
            ],
        )
    )
    lines.append("")
    lines.append(f"日均（样本 {report.sample_days} 天）")
    lines.extend(
        _format_table(
            ["场景", "入场bps", "日均笔数", "日均net_usd"],
            [
                [
                    row.scenario,
                    _fmt_number(row.enter_bps),
                    _fmt_minutes(row.trades_per_day),
                    _fmt_usd(row.net_usd_per_day),
                ]
                for row in report.daily
            ],
        )
    )
    if report.skipped_lines:
        lines.append("")
        lines.append(f"跳过了 {report.skipped_lines} 行")
    return "\n".join(lines)


def render_json(report: Report) -> str:
    return json.dumps(report.as_dict(), ensure_ascii=False, indent=2)


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description="价差模拟盘日报")
    parser.add_argument("--trades", required=True, help="trades.jsonl 文件")
    parser.add_argument("--day", help="只统计该 UTC 日（YYYY-MM-DD）")
    parser.add_argument("--format", choices=("text", "json"), default="text", dest="output_format")
    parser.add_argument("--depth-ok-only", action="store_true", help="只统计 depth_ok=true 的交易")
    return parser


def main(argv: Sequence[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    path = Path(args.trades)
    try:
        trades, skipped = load_trades(path)
    except OSError as error:
        print(f"读取失败: {error}", file=sys.stderr)
        return 2
    report = build_report(
        trades,
        day=args.day,
        depth_ok_only=args.depth_ok_only,
        skipped_lines=skipped,
    )
    if args.output_format == "json":
        print(render_json(report))
    else:
        print(render_text(report))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
