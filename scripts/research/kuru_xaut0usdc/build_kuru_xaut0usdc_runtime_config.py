#!/usr/bin/env python3
from __future__ import annotations

import argparse
import json
import subprocess
import sys
from pathlib import Path
from typing import Any, Sequence


SCRIPT_DIR = Path(__file__).resolve().parent
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

from strategy_recipe import (  # noqa: E402
    CASE_CONFIGS,
    DEFAULT_VALUATION_PATH,
    REPO_ROOT,
    TARGET_INSTRUMENT,
    StrategyCaseConfig,
    build_strategy,
)


DEFAULT_CASE_NAME = "qty_0p05_edge_2bps"
DEFAULT_OUTPUT_ROOT = REPO_ROOT / "target" / "live" / "kuru_xaut0usdc"
DEFAULT_TICK_SIZE = 0.000001
DEFAULT_PROD_STRATEGY_ID = 0
KURU_XAUT0USDC_MARKET_ADDRESS = "0x851145eaefdc37956b08da829fa31722199f3f07"
KURU_XAUT0USDC_SYMBOL = "XAUT0_USDC"
POST_TRADE_PATH_TEMPLATE = "/data/post_trade/kuru_xaut0usdc/{case_name}.jsonl"
DEFAULT_POST_TRADE_ASYNC_QUEUE_CAPACITY = 65_536
DEFAULT_MAX_ORDER_QUANTITY = 0.05
DEFAULT_MAX_ORDER_QUOTE_NOTIONAL = 250.0

JsonObject = dict[str, Any]


def case_config_by_name(case_name: str) -> StrategyCaseConfig:
    """Return the strategy case config with the requested stable case name."""
    for config in CASE_CONFIGS:
        if config.name == case_name:
            return config
    choices = ", ".join(available_case_names())
    raise ValueError(f"unknown case {case_name!r}; expected one of: {choices}")


def available_case_names() -> list[str]:
    """Return the strategy case names supported by the checked-in XAUT recipe."""
    return [config.name for config in CASE_CONFIGS]


def default_output_path(case_name: str) -> Path:
    """Return the default local path for the generated runtime config."""
    return DEFAULT_OUTPUT_ROOT / case_name / "runtime.json"


def build_runtime_config_payload(
    *,
    case_name: str = DEFAULT_CASE_NAME,
    valuation_path: str | Path = DEFAULT_VALUATION_PATH,
    strategy_id: str | None = None,
    post_trade_jsonl: str | Path | None = None,
    post_trade_actions_csv: str | Path | None = None,
    post_trade_responses_csv: str | Path | None = None,
    post_trade_async_queue_capacity: int = DEFAULT_POST_TRADE_ASYNC_QUEUE_CAPACITY,
    default_tick_size: float = DEFAULT_TICK_SIZE,
    market_address: str = KURU_XAUT0USDC_MARKET_ADDRESS,
    symbol: str = KURU_XAUT0USDC_SYMBOL,
    limit_post_only: bool = True,
    ioc_fill_or_kill: bool = False,
    ioc_use_margin: bool = False,
    max_order_quantity: float | None = DEFAULT_MAX_ORDER_QUANTITY,
    max_order_quote_notional: float | None = DEFAULT_MAX_ORDER_QUOTE_NOTIONAL,
) -> JsonObject:
    """Build a Rust RuntimeConfig JSON payload for one XAUT Kuru strategy case."""
    strategy = build_strategy(case_config_by_name(case_name), Path(valuation_path))
    strategy_payload = strategy.to_dict()
    pnl_valuation = strategy_payload.get("pnl_valuation")
    if not isinstance(pnl_valuation, str):
        raise ValueError("XAUT runtime strategy must have a single PnL valuation signal")

    if post_trade_jsonl is None:
        post_trade_jsonl = POST_TRADE_PATH_TEMPLATE.format(case_name=case_name)
    else:
        post_trade_jsonl = str(post_trade_jsonl).format(case_name=case_name)
    if post_trade_actions_csv is None:
        post_trade_actions_csv = Path(str(post_trade_jsonl)).with_suffix("") / "actions.csv"
    else:
        post_trade_actions_csv = str(post_trade_actions_csv).format(case_name=case_name)
    if post_trade_responses_csv is None:
        post_trade_responses_csv = Path(str(post_trade_jsonl)).with_suffix("") / "responses.csv"
    else:
        post_trade_responses_csv = str(post_trade_responses_csv).format(case_name=case_name)

    venue = {
        "type": "Kuru",
        "instrument": TARGET_INSTRUMENT,
        "market_address": market_address,
        "symbol": symbol,
        "limit_post_only": limit_post_only,
        "ioc_fill_or_kill": ioc_fill_or_kill,
        "ioc_use_margin": ioc_use_margin,
    }
    if max_order_quantity is not None:
        venue["max_order_quantity"] = max_order_quantity
    if max_order_quote_notional is not None:
        venue["max_order_quote_notional"] = max_order_quote_notional

    return {
        "strategy_id": strategy_id or f"Strategy:kuru_xaut0usdc_{case_name}",
        "default_tick_size": default_tick_size,
        "pnl_valuation": pnl_valuation,
        "venue": venue,
        "strategy": strategy_payload,
        "post_trade": {
            "jsonl_path": str(post_trade_jsonl),
            "actions_csv_path": str(post_trade_actions_csv),
            "responses_csv_path": str(post_trade_responses_csv),
            "async_queue_capacity": post_trade_async_queue_capacity,
        },
    }


def write_runtime_config(path: str | Path, payload: JsonObject) -> Path:
    """Write a runtime config payload as stable, pretty JSON and return its path."""
    output = Path(path)
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(
        f"{json.dumps(payload, indent=2, sort_keys=True)}\n",
        encoding="utf-8",
    )
    return output


def validation_command(
    config_path: str | Path,
    *,
    prod_strategy_id: int = DEFAULT_PROD_STRATEGY_ID,
    mode: str = "validate-only",
) -> list[str]:
    """Return the repo-local algo_mm_bot command for validating or dry-running a config."""
    if mode not in {"validate-only", "dry-run"}:
        raise ValueError("mode must be validate-only or dry-run")
    return [
        "cargo",
        "run",
        "-q",
        "-p",
        "algo-mm-runtime",
        "--bin",
        "algo_mm_bot",
        "--",
        "--config",
        str(config_path),
        "--prod-strategy-id",
        str(prod_strategy_id),
        f"--{mode}",
    ]


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Build a live Kuru RuntimeConfig for the KURU.XAUT0USDC strategy."
    )
    parser.add_argument(
        "--case-name",
        default=DEFAULT_CASE_NAME,
        choices=available_case_names(),
        help="strategy case from strategy_recipe.py",
    )
    parser.add_argument(
        "--valuation-path",
        type=Path,
        default=DEFAULT_VALUATION_PATH,
        help="saved valuation signal JSON",
    )
    parser.add_argument(
        "--output",
        type=Path,
        help="runtime config JSON output path",
    )
    parser.add_argument(
        "--strategy-id",
        help="runtime strategy_id; defaults to Strategy:kuru_xaut0usdc_<case>",
    )
    parser.add_argument(
        "--post-trade-jsonl",
        default=POST_TRADE_PATH_TEMPLATE,
        help="post-trade JSONL path; {case_name} is expanded",
    )
    parser.add_argument(
        "--post-trade-actions-csv",
        help="post-trade actions CSV path; defaults to <jsonl stem>/actions.csv",
    )
    parser.add_argument(
        "--post-trade-responses-csv",
        help="post-trade responses CSV path; defaults to <jsonl stem>/responses.csv",
    )
    parser.add_argument(
        "--post-trade-async-queue-capacity",
        type=int,
        default=DEFAULT_POST_TRADE_ASYNC_QUEUE_CAPACITY,
        help="bounded async post-trade logging queue capacity",
    )
    parser.add_argument("--default-tick-size", type=float, default=DEFAULT_TICK_SIZE)
    parser.add_argument("--market-address", default=KURU_XAUT0USDC_MARKET_ADDRESS)
    parser.add_argument("--symbol", default=KURU_XAUT0USDC_SYMBOL)
    parser.add_argument(
        "--max-order-quantity",
        type=float,
        default=DEFAULT_MAX_ORDER_QUANTITY,
        help="maximum base quantity allowed for any live Kuru order",
    )
    parser.add_argument(
        "--max-order-quote-notional",
        type=float,
        default=DEFAULT_MAX_ORDER_QUOTE_NOTIONAL,
        help="maximum quote notional allowed for any live Kuru order",
    )
    parser.add_argument(
        "--prod-strategy-id",
        type=int,
        default=DEFAULT_PROD_STRATEGY_ID,
        help="numeric ID passed to algo_mm_bot validation/dry-run commands",
    )
    parser.add_argument(
        "--validate",
        action="store_true",
        help="run algo_mm_bot --validate-only after writing the config",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="run algo_mm_bot --dry-run after writing the config",
    )
    return parser.parse_args(argv)


def main(argv: Sequence[str] | None = None) -> int:
    args = parse_args(argv)
    if args.validate and args.dry_run:
        raise ValueError("choose at most one of --validate or --dry-run")

    output = args.output or default_output_path(args.case_name)
    payload = build_runtime_config_payload(
        case_name=args.case_name,
        valuation_path=args.valuation_path.expanduser(),
        strategy_id=args.strategy_id,
        post_trade_jsonl=args.post_trade_jsonl,
        post_trade_actions_csv=args.post_trade_actions_csv,
        post_trade_responses_csv=args.post_trade_responses_csv,
        post_trade_async_queue_capacity=args.post_trade_async_queue_capacity,
        default_tick_size=args.default_tick_size,
        market_address=args.market_address,
        symbol=args.symbol,
        max_order_quantity=args.max_order_quantity,
        max_order_quote_notional=args.max_order_quote_notional,
    )
    output = write_runtime_config(output.expanduser(), payload)

    print(f"runtime_config={output}", flush=True)
    print(f"strategy_id={payload['strategy_id']}", flush=True)
    print(f"post_trade_jsonl={payload['post_trade']['jsonl_path']}", flush=True)
    print(f"post_trade_actions_csv={payload['post_trade']['actions_csv_path']}", flush=True)
    print(f"post_trade_responses_csv={payload['post_trade']['responses_csv_path']}", flush=True)

    mode = "dry-run" if args.dry_run else "validate-only"
    command = validation_command(
        output,
        prod_strategy_id=args.prod_strategy_id,
        mode=mode,
    )
    print("validation_command=" + " ".join(command), flush=True)
    if args.validate or args.dry_run:
        subprocess.run(command, cwd=REPO_ROOT, check=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
