"""Cross-venue spread paper trading: quotes in, virtual round trips out.

Daily reporting for closed trades lives in monte.spread_paper.report.
"""

from monte.spread_paper.engine import (
    QUOTE_COLUMNS,
    SCENARIOS,
    Snapshot,
    SpreadPaperEngine,
    Trade,
    fill_vwap,
    snapshot_from_csv_row,
)
from monte.spread_paper.venues import HyperliquidAdapter, OKXAdapter, Quote

__all__ = [
    "QUOTE_COLUMNS",
    "SCENARIOS",
    "HyperliquidAdapter",
    "OKXAdapter",
    "Quote",
    "Snapshot",
    "SpreadPaperEngine",
    "Trade",
    "fill_vwap",
    "snapshot_from_csv_row",
]
