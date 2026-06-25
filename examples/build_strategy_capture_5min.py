from __future__ import annotations

from pathlib import Path
import sys
import time


def find_repo_root(start: Path) -> Path:
    current = start.resolve()
    for candidate in [current, *current.parents]:
        if (candidate / "src" / "algo_trading" / "capture" / "data_capture.py").exists():
            return candidate
    raise RuntimeError("Run this script from inside the algo-mm repo.")


REPO_ROOT = find_repo_root(Path.cwd())
SRC_DIR = REPO_ROOT / "src"
if str(SRC_DIR) not in sys.path:
    sys.path.insert(0, str(SRC_DIR))

from algo_trading.capture import BookSampler, DataCaptureSpec, TimeLookahead, TradeSampler
from algo_trading.capture.historical_research import RemoteHistoricalResearchClient, RemoteHistoricalResearchConfig
from algo_trading.signals import Constant, EMA, Expression, Midpoint, PriceForSize, TradeAttrImpulse


REFERENCE_INSTRUMENTS = {
    "bin-p": "BINANCE.MONUSDTP",
    "byb": "BYBIT.MONUSDT",
    "byb-p": "BYBIT.MONUSDTP",
    "cbs": "COINBASE.MONUSD",
    "hyp-p": "HYPERLIQUID.MONUSDCP",
}

PRICE_FOR_QUANTITIES = [10_000, 25_000, 50_000, 100_000, 250_000]
EMA_LENGTHS_TRADES = [5, 10, 20, 40, 100]

CAPTURE_START_TS = "2026-06-21T05:00:00 GMT"
CAPTURE_END_TS = "2026-06-21T05:05:00 GMT"
OUTPUT_PATH = REPO_ROOT / "examples" / "mon_fit1_5min_capture.csv"


def quantity_label(value: int | float) -> str:
    return f"{value:g}".replace(".", "p")


def build_reference_signals(
    name: str,
    instrument: str,
) -> tuple[list, list, list, dict[str, str]]:
    midpoint = Midpoint(instrument)
    price_for_quantity = [
        PriceForSize(instrument, target_qty=qty) for qty in PRICE_FOR_QUANTITIES
    ]

    ema_input = TradeAttrImpulse(instrument, "price")
    trade_signed_quantity = TradeAttrImpulse(instrument, "signed_quantity")
    trade_clock = Expression("!(s0 == 0)", [trade_signed_quantity])
    trade_emas = [
        EMA(
            input=ema_input,
            clock=trade_clock,
            length=Constant(length),
        )
        for length in EMA_LENGTHS_TRADES
    ]

    capture_signals = [midpoint, *price_for_quantity, *trade_emas]
    lookaheads = []

    labels = {midpoint.id: f"{name}_midpoint"}
    if name == "cbs":
        midpoint_1s = TimeLookahead(midpoint, seconds=1.0)
        lookaheads.append(midpoint_1s)
        labels[midpoint_1s.id] = "cbs_midpoint_lookahead_1s"
    labels.update(
        {
            signal.id: f"{name}_price_for_quantity_{quantity_label(qty)}"
            for qty, signal in zip(PRICE_FOR_QUANTITIES, price_for_quantity)
        }
    )
    labels.update(
        {
            signal.id: f"{name}_ema_trade_price_{length:g}"
            for length, signal in zip(EMA_LENGTHS_TRADES, trade_emas)
        }
    )
    return capture_signals, capture_signals, lookaheads, labels


def build_combined_capture_spec() -> DataCaptureSpec:
    signals = []
    capture_signals = []
    lookaheads = []
    samplers = []

    for name, instrument in REFERENCE_INSTRUMENTS.items():
        (
            instrument_signals,
            instrument_capture_signals,
            instrument_lookaheads,
            _instrument_labels,
        ) = build_reference_signals(name, instrument)
        signals.extend(instrument_signals)
        capture_signals.extend(instrument_capture_signals)
        lookaheads.extend(instrument_lookaheads)
        samplers.extend(
            [
                BookSampler(instrument=instrument, bbo_price_only=True),
                BookSampler(instrument=instrument, bbo_quantity_only=True),
                TradeSampler(instrument=instrument),
            ]
        )

    return DataCaptureSpec(
        name="mon_fit1_5min",
        signals=signals,
        capture_signals=capture_signals,
        lookaheads=lookaheads,
        samplers=samplers,
        start_ts=CAPTURE_START_TS,
        end_ts=CAPTURE_END_TS,
        output_path=OUTPUT_PATH,
        output_format="csv",
    )


def main() -> int:
    remote_capture = RemoteHistoricalResearchClient(
        RemoteHistoricalResearchConfig.from_deployment_files(
            REPO_ROOT / "deploy" / "production-host.json",
            REPO_ROOT / "deploy" / "production-services.json",
        )
    )
    spec = build_combined_capture_spec()

    print(f"capture_start_ts={CAPTURE_START_TS}")
    print(f"capture_end_ts={CAPTURE_END_TS}")
    print(f"remote_host={remote_capture.config.ssh_target}")
    print(f"remote_market_data_root={remote_capture.config.market_data_root}")
    print(f"output_path={OUTPUT_PATH}")

    before = time.perf_counter()
    remote_capture.capture_data(spec, output_path=OUTPUT_PATH, refresh_manifest=True)
    elapsed = time.perf_counter() - before
    print(f"capture_elapsed_seconds={elapsed:.3f}")
    print(f"capture_elapsed_minutes={elapsed / 60:.3f}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
