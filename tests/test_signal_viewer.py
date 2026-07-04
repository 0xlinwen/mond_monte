from __future__ import annotations

import contextlib
import hashlib
import io
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from urllib.request import urlopen

from algo_trading.capture import build_signal_viewer
from algo_trading.signals import Constant, Expression, PriceForSize


class SignalViewerTests(unittest.TestCase):
    FIXTURES = Path(__file__).parent / "fixtures"

    def test_build_signal_viewer_writes_trace_and_serves_ui(self) -> None:
        with TemporaryDirectory() as root:
            fake_signal_dump = Path(root) / "fake_signal_dump.py"
            fake_signal_dump.write_text(_FAKE_SIGNAL_DUMP, encoding="utf-8")
            fake_signal_dump.chmod(0o755)

            signal = PriceForSize("KURU.MONUSDC", target_qty=10000, metric="mean")
            stdout = io.StringIO()
            with contextlib.redirect_stdout(stdout):
                server = build_signal_viewer(
                    "KURU.MONUSDC",
                    [signal],
                    "2026-06-29 01:00:00Z",
                    "2026-06-29 01:01:00Z",
                    binary_path=[sys.executable, fake_signal_dump],
                    book_depth=2,
                    open_browser=False,
                    block=False,
                )
            try:
                expected_title = (
                    "Signal viewer: KURU.MONUSDC "
                    "PriceForSize(KURU.MONUSDC, qty=10000, metric=mean)"
                )
                self.assertEqual(server.title, expected_title)
                spec = json.loads(server.trace_path.with_name("spec.json").read_text())
                price_signal = next(
                    item for item in spec["signals"] if item["type"] == "PriceForSize"
                )
                self.assertEqual(price_signal["target_qty"], 10000)
                self.assertNotIn("size", price_signal)
                self.assertEqual(spec["start_ts"], "2026-06-29T01:00:00Z")
                self.assertEqual(spec["end_ts"], "2026-06-29T01:01:00Z")

                trace = json.loads(server.trace_path.read_text())
                self.assertEqual(trace["viewer_instrument"], "KURU.MONUSDC")
                self.assertEqual(trace["viewer_instruments"], ["KURU.MONUSDC"])
                self.assertEqual(trace["book_depth"], 2)
                self.assertEqual([frame["kind"] for frame in trace["frames"]], [
                    "market_update",
                    "end_of_packet",
                ])
                self.assertEqual(
                    trace["frames"][0]["books"][0]["instrument"],
                    "KURU.MONUSDC",
                )
                self.assertEqual(
                    trace["frames"][1]["update"]["packet_exchanges"],
                    ["KURU"],
                )
                self.assertEqual(
                    trace["frames"][1]["update"]["packet_instruments"],
                    ["KURU.MONUSDC"],
                )

                with urlopen(server.url, timeout=2) as response:
                    html = response.read().decode("utf-8")
                self.assertIn(f"<title>{expected_title}</title>", html)
                self.assertIn(f"const pageTitle = {json.dumps(expected_title)}", html)
                self.assertIn("Previous MarketUpdate in packet", html)
                self.assertIn("Next MarketUpdate in packet", html)
                self.assertIn("&uarr;", html)
                self.assertIn("&darr;", html)
                self.assertIn("Next packet", html)
                self.assertIn("<th>Qty</th>", html)
                self.assertIn("<th>Price</th>", html)
                self.assertNotIn("<th class=\"ask\">Ask Qty</th>", html)
                self.assertNotIn("<th class=\"bid\">Bid</th>", html)
                self.assertIn("let bookDisplayMeta = new Map()", html)
                self.assertIn("function decimalPlaces(value)", html)
                self.assertIn("function quantityDecimalPlaces(value)", html)
                self.assertIn("Math.abs(value - rounded) <= tolerance", html)
                self.assertIn("kind === \"price\" ? decimalPlaces(value) : quantityDecimalPlaces(value)", html)
                self.assertIn("function formatBookQuantity(value, decimals)", html)
                self.assertIn('shown.includes(".") ? shown.replace(/[.]?0+$/, "") : shown', html)
                self.assertIn("function bookQuantityParts(value, decimals)", html)
                self.assertIn("function quantityCell(value, cls, meta)", html)
                self.assertIn("quantityIntegerWidthCh", html)
                self.assertIn("quantityFractionWidthCh", html)
                self.assertIn("grid-template-columns:", html)
                self.assertIn("quantity-dot empty", html)
                self.assertIn("function inferBookDisplayMeta(frames)", html)
                self.assertIn("bookDisplayMeta = inferBookDisplayMeta(trace.frames)", html)
                self.assertIn("return Number(value).toFixed(decimals)", html)
                self.assertNotIn("minimumFractionDigits: 8", html)
                self.assertLess(
                    html.index("id=\"prev-eop\""),
                    html.index("id=\"prev-update\""),
                )
                self.assertLess(
                    html.index("id=\"next-eop\""),
                    html.index("id=\"next-update\""),
                )
                self.assertIn(
                    "packet ${packetOrdinal} of ${lastPacketPosition()}",
                    html,
                )
                self.assertIn(
                    "update ${updatePosition(frame)} of ${frame.packet_update_count}",
                    html,
                )
                self.assertLess(
                    html.index("packet ${packetOrdinal} of ${lastPacketPosition()}"),
                    html.index("update ${updatePosition(frame)} of ${frame.packet_update_count}"),
                )
                self.assertIn("packetOrdinalByIndex.set(frame.packet_index, packetOrdinalByIndex.size)", html)
                self.assertIn("function lastPacketPosition()", html)
                self.assertIn("return frame.packet_update_index", html)
                self.assertIn("function frameIndexForTimestamp(timestampNs)", html)
                self.assertIn("function frameIndexFromUrl()", html)
                self.assertIn("params.has(\"ts\")", html)
                self.assertIn("return frameIndexForTimestamp(timestampNs)", html)
                self.assertIn("\"packet\"", html)
                self.assertIn("\"update\"", html)
                self.assertNotIn("packet_index\")", html)
                self.assertNotIn("update_subindex", html)
                self.assertIn("function updateUrl(frame)", html)
                self.assertIn("url.searchParams.delete(\"ts\")", html)
                self.assertIn("window.history.replaceState", html)
                self.assertIn("index = frameIndexFromUrl()", html)
                self.assertIn("function defaultFrameIndex()", html)
                self.assertIn("packetPosition(frame) === 0 && frame.kind === \"end_of_packet\"", html)
                self.assertIn("function movePacket(dir)", html)
                self.assertIn("function moveUpdateInPacket(dir)", html)
                self.assertIn("function marketUpdateFrameEntriesInPacket(packetIndex)", html)
                self.assertIn("function marketUpdateFrameInCurrentPacket(dir)", html)
                self.assertIn("function frameTimestamp(frame)", html)
                self.assertIn("${frame.timestamp_ns} [${frame.timestamp}]", html)
                self.assertIn("class=\"frame-timestamp\" id=\"frame-title\"", html)
                self.assertIn(".frame-timestamp", html)
                self.assertIn("font-size: 16px", html)
                self.assertIn("font-family: ui-monospace", html)
                self.assertIn("border: 1px solid var(--signal-key-line)", html)
                self.assertIn("overflow-wrap: anywhere", html)
                self.assertIn("if (event.key === \"ArrowLeft\") movePacket(-1)", html)
                self.assertIn("if (event.key === \"ArrowRight\") movePacket(1)", html)
                self.assertIn("if (event.key === \"ArrowUp\") moveUpdateInPacket(-1)", html)
                self.assertIn("if (event.key === \"ArrowDown\") moveUpdateInPacket(1)", html)
                self.assertIn(
                    "Use left/right arrows to move between packets; up/down arrows move within the current packet.",
                    html,
                )
                self.assertIn("class=\"page-footer\"", html)
                self.assertIn("class=\"status run-range\" id=\"range\"", html)
                self.assertLess(html.index("</main>"), html.index("id=\"range\""))
                self.assertLess(
                    html.index("Use left/right arrows to move between packets"),
                    html.index("id=\"range\""),
                )
                self.assertIn(
                    "${viewerInstruments().join(\", \")} | ${trace.start} -> ${trace.end}",
                    html,
                )
                self.assertIn("packet-navigator", html)
                self.assertIn("aria-label=\"Packet navigation\"", html)
                self.assertIn("header-actions", html)
                self.assertIn("class=\"theme-toggle\"", html)
                self.assertLess(
                    html.index("class=\"packet-navigator\""),
                    html.index("class=\"theme-toggle\""),
                )
                self.assertIn("id=\"dark-mode-toggle\"", html)
                self.assertIn("aria-label=\"Toggle dark mode\"", html)
                self.assertIn("class=\"moon-icon\"", html)
                self.assertIn(".moon-icon::after", html)
                self.assertIn("--bid: #2563eb", html)
                self.assertIn("data-strategy-position hidden title=\"Current strategy position\"", html)
                self.assertIn(".strategy-position", html)
                self.assertIn("display: flex", html)
                self.assertIn("justify-content: flex-end", html)
                self.assertIn(":root[data-theme=\"dark\"]", html)
                self.assertIn("function setupThemeToggle()", html)
                self.assertIn("applyTheme(\"light\")", html)
                self.assertNotIn("window.localStorage.getItem(\"signalViewerTheme\")", html)
                self.assertNotIn("window.matchMedia?.(\"(prefers-color-scheme: dark)\")", html)
                self.assertIn("document.documentElement.dataset.theme = next", html)
                self.assertIn("setupThemeToggle()", html)
                self.assertIn("class=\"packet-jump\" id=\"prev-eop\"", html)
                self.assertIn("class=\"packet-jump\" id=\"next-eop\"", html)
                self.assertIn("class=\"update-step\" id=\"prev-update\"", html)
                self.assertIn("class=\"update-step\" id=\"next-update\"", html)
                self.assertIn(".everything-pane", html)
                self.assertIn(".everything-else-1", html)
                self.assertIn(".everything-else-2", html)
                self.assertIn("overflow-y: auto", html)
                self.assertIn("grid-template-rows: auto minmax(0, 1fr)", html)
                self.assertIn("grid-template-columns: minmax(260px, 1fr) minmax(380px, 2fr)", html)
                self.assertIn(".update-panel > .content", html)
                self.assertIn("id=\"market-updates-timestamp\"", html)
                self.assertIn("function renderMarketUpdatesTimestamp(frame, updates)", html)
                self.assertIn("--selected-update-bg: #fff9df", html)
                self.assertIn(".market-update-row.selected", html)
                self.assertIn("entry.frame.kind === \"market_update\" || entry.frame.kind === \"end_of_packet\"", html)
                self.assertIn("function selectedMarketUpdateFrameIndex(frame, entries)", html)
                self.assertIn("function updateOrdinalLabel(frame)", html)
                self.assertIn("frame.kind === \"end_of_packet\" ? \"EOP\"", html)
                self.assertIn("function renderMarketUpdateRow(entry, selectedFrameIndex = index)", html)
                self.assertIn("function selectMarketUpdate(frameIndex)", html)
                self.assertIn("nextFrame.kind !== \"market_update\" && nextFrame.kind !== \"end_of_packet\"", html)
                self.assertIn("onclick=\"selectMarketUpdate(${entry.frameIndex})\"", html)
                self.assertIn("scrollIntoView({ block: \"nearest\" })", html)
                self.assertIn(".packet-navigator button", html)
                self.assertIn("font-size: 20px", html)
                self.assertIn("min-width: 148px", html)
                self.assertIn("class=\"nav-stack\"", html)
                self.assertIn("timeline-panel", html)
                self.assertIn("collapsible-panel", html)
                self.assertIn("data-panel=\"timeline\"", html)
                self.assertIn("data-panel=\"signals\"", html)
                self.assertIn("data-panel=\"update\"", html)
                self.assertIn("<span>MarketUpdates</span>", html)
                self.assertLess(html.index("id=\"order-books\""), html.index("class=\"everything-pane\""))
                self.assertLess(html.index("data-panel=\"timeline\""), html.index("class=\"everything-else-1\""))
                self.assertLess(html.index("data-panel=\"update\""), html.index("class=\"everything-else-2\""))
                self.assertLess(html.index("data-panel=\"actions\""), html.index("data-panel=\"signals\""))
                self.assertIn("onclick=\"togglePanel('timeline')\"", html)
                self.assertIn("onclick=\"togglePanel('signals')\"", html)
                self.assertIn("onclick=\"togglePanel('update')\"", html)
                self.assertIn("class=\"collapse-toggle\"", html)
                self.assertIn("pointer-events: none", html)
                self.assertIn("function togglePanel(panelName)", html)
                self.assertIn("aria-expanded=\"true\"", html)
                self.assertIn("id=\"timeline\"", html)
                self.assertIn(".timeline-panel .content", html)
                self.assertIn("padding: 6px 0", html)
                self.assertIn("let timelineView = null", html)
                self.assertIn("let timelineHoverIndex = null", html)
                self.assertIn("let timelineDrag = null", html)
                self.assertIn("let timelineSuppressClick = false", html)
                self.assertIn("let timelineResizeTimer = null", html)
                self.assertIn("let timelineResizeObserver = null", html)
                self.assertIn("let timelineSvgWidth = 720", html)
                self.assertIn("const TIMELINE_WIDTH_FALLBACK = 720", html)
                self.assertIn("const TIMELINE_MIN_WIDTH = 320", html)
                self.assertIn("const TIMELINE_PAD = { left: 8, right: 8", html)
                self.assertIn("const TIMELINE_HEIGHT = 238", html)
                self.assertIn("const TIMELINE_OVERVIEW_TOP = 202", html)
                self.assertIn("const TIMELINE_OVERVIEW_HANDLE_WIDTH = 8", html)
                self.assertIn("const TIMELINE_DRAG_THRESHOLD_PX = 3", html)
                self.assertIn("const TIMELINE_MIN_SPAN = 8", html)
                self.assertIn("const TIMELINE_ZOOM_IN_FACTOR = 0.9", html)
                self.assertIn("const TIMELINE_ZOOM_OUT_FACTOR = 1.12", html)
                self.assertIn("const TIMELINE_BID_COLOR = \"#2563eb\"", html)
                self.assertIn("const TIMELINE_ASK_COLOR = \"#b42318\"", html)
                self.assertIn("const TIMELINE_VALUATION_COLOR = \"#0f766e\"", html)
                self.assertIn("function buildTimelineModel()", html)
                self.assertIn("function measureTimelineWidth()", html)
                self.assertIn("timelineSvgWidth = measureTimelineWidth()", html)
                self.assertIn("viewBox=\"0 0 ${timelineSvgWidth} ${TIMELINE_HEIGHT}\"", html)
                self.assertIn("function timelineVisibleValueRange()", html)
                self.assertIn("function timelinePriceDecimals()", html)
                self.assertIn("function timelineYTickStep(range)", html)
                self.assertIn("function timelineYTicks(range)", html)
                self.assertIn("function formatTimelineYTick(value)", html)
                self.assertIn("function timelineYGrid(range)", html)
                self.assertIn("timelineYTicks(range).map(value", html)
                self.assertIn("value.toFixed(timelinePriceDecimals())", html)
                self.assertIn("stroke=\"var(--grid)\"", html)
                self.assertIn("stroke-width=\"1.1\"", html)
                self.assertIn("stroke-dasharray=\"3 4\"", html)
                self.assertIn("stroke=\"var(--muted)\"", html)
                self.assertIn("stroke=\"var(--chart-bg)\"", html)
                self.assertIn("text-anchor=\"start\"", html)
                self.assertIn("paint-order=\"stroke\"", html)
                self.assertNotIn("function timelineXGridPath()", html)
                self.assertNotIn("stroke=\"#f6f7fa\"", html)
                self.assertIn("pieces.push(`H${x}V${y}`)", html)
                self.assertIn("function timelineValuationLabel(sample, sampleIndex, range)", html)
                self.assertIn("function timelineCurrentPacketMarker(sample, sampleIndex)", html)
                self.assertIn("function keepTimelineIndexInView(sampleIndex)", html)
                self.assertIn("class=\"timeline-current-packet\"", html)
                self.assertIn("stroke=\"var(--muted)\" stroke-width=\"1.6\"", html)
                self.assertIn("stroke-dasharray=\"1 4\"", html)
                self.assertIn("stroke-linecap=\"round\"", html)
                self.assertIn("timelineCurrentPacketMarker(selectedSample, selectedIndex)", html)
                self.assertIn("keepTimelineIndexInView(selectedIndex)", html)
                self.assertIn("timelineView = normalizedTimelineView({ start: sampleIndex - span, end: sampleIndex })", html)
                self.assertNotIn("timeline-swatch current-packet", html)
                self.assertNotIn("Current packet</span>", html)
                self.assertNotIn("<rect x=\"${labelX.toFixed(2)}\"", html)
                self.assertIn("const labelIndex = targetSample ? targetIndex : selectedIndex", html)
                self.assertIn("const labelSample = targetSample || selectedSample", html)
                self.assertIn("function timelineOverviewPath(samples, key)", html)
                self.assertIn("function timelineZoomPane()", html)
                self.assertIn("class=\"timeline-overview-window\"", html)
                self.assertIn("class=\"timeline-overview-handle\"", html)
                self.assertIn("Timeline overview. Drag the highlighted window", html)
                self.assertNotIn("function timelineZoomIndicator()", html)
                self.assertIn("function readableTimelineTimestamp(sample)", html)
                self.assertIn("function timelineHover(event)", html)
                self.assertIn("function timelineHoverLeave()", html)
                self.assertIn("function renderTimeline(frame)", html)
                self.assertIn("function timelineClick(event)", html)
                self.assertIn("function timelineMouseDown(event)", html)
                self.assertIn("function updateTimelineDrag(event)", html)
                self.assertIn("function timelineMouseUp()", html)
                self.assertIn("function timelineWheel(event)", html)
                self.assertIn("function setupTimelineWheel()", html)
                self.assertIn("function setupTimelineDragEvents()", html)
                self.assertIn("addEventListener(\"wheel\", timelineWheel, { passive: false })", html)
                self.assertIn("window.addEventListener(\"mousemove\", event => updateTimelineDrag(event))", html)
                self.assertIn("window.addEventListener(\"mouseup\", timelineMouseUp)", html)
                self.assertIn(
                    "event.deltaY > 0 ? TIMELINE_ZOOM_OUT_FACTOR : TIMELINE_ZOOM_IN_FACTOR",
                    html,
                )
                self.assertIn("function setupTimelineResize()", html)
                self.assertIn("function scheduleTimelineResizeRender()", html)
                self.assertIn("window.addEventListener(\"resize\"", html)
                self.assertIn("new ResizeObserver(scheduleTimelineResizeRender)", html)
                self.assertIn("timelineResizeObserver.observe(target)", html)
                self.assertIn("timelineResizeTimer = window.setTimeout", html)
                self.assertIn("onclick=\"timelineClick(event)\"", html)
                self.assertIn("onmousedown=\"timelineMouseDown(event)\"", html)
                self.assertIn("onmousemove=\"timelineHover(event)\"", html)
                self.assertIn("onmouseleave=\"timelineHoverLeave()\"", html)
                self.assertIn("target packet", html)
                self.assertIn("target packet ${sample.packetOrdinal} | valuation", html)
                self.assertNotIn("packet ${selectedSample.packetOrdinal} | bid", html)
                self.assertIn("timelineModel = buildTimelineModel()", html)
                self.assertIn("timelineView = timelineModel?.samples?.length ? fullTimelineView", html)
                self.assertIn("setupTimelineResize()", html)
                self.assertIn("setupTimelineDragEvents()", html)
                self.assertIn("Best bid", html)
                self.assertIn("Best ask", html)
                self.assertIn("Valuation", html)
                self.assertIn("order-book-panel", html)
                self.assertIn("id=\"order-books\"", html)
                self.assertIn(".order-book-panel.updating", html)
                self.assertIn("isUpdating ? \"updating\" : \"\"", html)
                self.assertIn("grid-template-columns: minmax(320px, max-content) minmax(520px, 1fr)", html)
                self.assertIn("grid-auto-flow: column", html)
                self.assertIn("grid-auto-columns: max-content", html)
                self.assertIn("overflow: auto", html)
                self.assertIn("aligned-books", html)
                self.assertIn("shared-scroll-follower", html)
                self.assertIn("const ALIGNED_BOOK_MIDPOINT_TOLERANCE = 0.05", html)
                self.assertIn("width: calc(var(--book-panel-width, 40ch) + 46px)", html)
                self.assertNotIn(".order-books {\n  display: flex", html)
                self.assertNotIn("<span>Order Book</span>", html)
                self.assertIn("book-col-qty", html)
                self.assertIn("book-col-orders", html)
                self.assertIn("bookPanelStyle(meta, hasOrderColumn)", html)
                self.assertIn("border-collapse: separate", html)
                self.assertIn("height: var(--book-header-height)", html)
                self.assertIn("z-index: 4", html)
                self.assertIn("update-value", html)
                self.assertNotIn("meta-grid", html)
                self.assertIn("id=\"hide-empty-levels\"", html)
                self.assertIn("Hide empty levels", html)
                self.assertIn("let hideEmptyLevels = false", html)
                self.assertIn("book-scroll", html)
                self.assertIn("padding: 0 10px 10px", html)
                self.assertIn("--book-visible-levels: 30", html)
                self.assertIn("height: var(--book-viewport-height)", html)
                self.assertIn("function frameUpdatedInstruments(frame)", html)
                self.assertIn("packet_instruments", html)
                self.assertIn("function priceCellClass(bidQuantity, askQuantity", html)
                self.assertIn("function bookRow(bidQuantity, price, askQuantity, meta", html)
                self.assertIn("function bookQuantityCell(bidQuantity, askQuantity, meta", html)
                self.assertIn("bookQuantityCell(bidQuantity, askQuantity, meta, impliedSide)", html)
                self.assertIn("function orderBookCell(priceKey, orderCellsByPrice)", html)
                self.assertIn("const DENSE_LEVEL_LIMIT = 50", html)
                self.assertIn("function renderDenseBook(book, meta, layout = null, orderCellsByPrice = null)", html)
                self.assertIn("function denseBookAnchorPrice(bestBid, bestAsk, highest, lowest)", html)
                self.assertIn("if (bestBid !== null) return bestBid", html)
                self.assertIn("if (bestAsk !== null) return bestAsk", html)
                self.assertIn("function denseBookWindow", html)
                self.assertIn("function orderPriceKeys(orderCellsByPrice)", html)
                self.assertIn("function expandWindowForPrices(window, forcePrices, step)", html)
                self.assertIn("function compactSideRows(book, side, depth, meta, orderCellsByPrice = null", html)
                self.assertIn("const prices = [...new Set([...bidLevels.keys(), ...askLevels.keys(), ...orderPrices])]", html)
                self.assertIn("function alignedBookLayout(books, orderCellsByInstrument = new Map())", html)
                self.assertIn("function sharedAlignedBookStep(books, orderCellsByInstrument = new Map())", html)
                self.assertIn("steps.every(step => step === steps[0])", html)
                self.assertIn("if (step === null) return null", html)
                self.assertIn("function closeBookMidpoints(midpoints)", html)
                self.assertIn("function setupSharedBookScroll(aligned)", html)
                self.assertIn("function currentBookScrollTops()", html)
                self.assertIn("function currentSharedBookScrollTop()", html)
                self.assertIn("function restoreBookScrollOrCenter(book, panel, scrollTop = null)", html)
                self.assertIn("function restoreAlignedBookScrollOrCenter(layout, scrollTop = null)", html)
                self.assertIn("function clampScrollTop(scroll, scrollTop)", html)
                self.assertIn("function centerAlignedBooks(layout)", html)
                self.assertIn("function centerBookAtMidpoint(book, panel)", html)
                self.assertIn("function scrollBookToTop()", html)
                self.assertIn("scroll.scrollTop = 0", html)
                self.assertIn("signalPalette", html)
                self.assertIn("function renderSignalMarkers(frame, panel)", html)
                self.assertIn("function topLevelSignals()", html)
                self.assertIn("function signalTree()", html)
                self.assertIn("function renderSignalNode(", html)
                self.assertIn(".signal-node.top-level", html)
                self.assertIn("signal-label", html)
                self.assertIn("signal-role", html)
                self.assertIn("node.role ? `<span class=\"signal-role\">", html)
                self.assertIn("<span class=\"signal-label\" title=\"${escapeHtml(String(label))}\"", html)
                self.assertIn("<span class=\"signal-id\" title=\"${escapeHtml(info.id)}\"", html)
                self.assertIn("Blue signal rows changed on this packet.", html)
                self.assertIn("signal-note", html)
                self.assertIn("changed-swatch", html)
                self.assertIn("margin-left: auto", html)
                self.assertIn("text-align: right", html)
                self.assertIn("text-overflow: ellipsis", html)
                self.assertIn("white-space: nowrap", html)
                self.assertIn("flex: 0 1 auto", html)
                self.assertIn("max-width: 42%", html)
                self.assertIn("node.label || info.readable_label || info.label || info.id", html)
                self.assertIn("signal-marker", html)
                self.assertNotIn("signal-marker-label", html)

                with urlopen(f"{server.url}trace.json", timeout=2) as response:
                    served_trace = json.loads(response.read())
                self.assertEqual(served_trace["signals"][0]["id"], signal.id)
                self.assertEqual(
                    served_trace["top_level_signals"],
                    [{"id": signal.id, "label": signal.readable_str()}],
                )
                self.assertEqual(
                    signal.readable_str(),
                    "PriceForSize(KURU.MONUSDC, qty=10000, metric=mean)",
                )
                self.assertEqual(
                    served_trace["signal_tree"],
                    [{"id": signal.id, "label": signal.readable_str(), "children": []}],
                )
                self.assertIn(server.url, stdout.getvalue())
            finally:
                server.shutdown()

    def test_build_signal_viewer_loads_simulation_actions_from_fixture(self) -> None:
        with TemporaryDirectory() as root:
            fake_signal_dump = Path(root) / "fake_signal_dump.py"
            fake_signal_dump.write_text(_FAKE_SIGNAL_DUMP, encoding="utf-8")
            fake_signal_dump.chmod(0o755)

            actions_csv = (
                self.FIXTURES
                / "simulations/kuru_coinbase_2026-06-29_010000_011457/actions.csv"
            )
            signal = PriceForSize("KURU.MONUSDC", target_qty=10000, metric="mean")
            server = build_signal_viewer(
                "KURU.MONUSDC",
                [signal],
                "2026-06-29 01:00:00Z",
                "2026-06-29 01:01:00Z",
                binary_path=[sys.executable, fake_signal_dump],
                book_depth=2,
                actions_csv=actions_csv,
                open_browser=False,
                block=False,
            )
            try:
                trace = json.loads(server.trace_path.read_text())
                self.assertEqual(trace["simulation_actions_source"], str(actions_csv))
                self.assertEqual(
                    trace["simulation_fills_source"],
                    str(actions_csv.with_name("responses.csv")),
                )
                actions = trace["simulation_actions"]
                fills = trace["simulation_fills"]
                self.assertEqual(len(actions), 30)
                self.assertEqual(len(fills), 12)

                first = actions[0]
                self.assertEqual(first["timestamp_ns"], 1782694800678981011)
                self.assertEqual(first["timestamp"], "2026-06-29T01:00:00.678981011Z")
                self.assertEqual(first["strategy_id"], "Strategy:default")
                self.assertEqual(first["actor_type"], "Quoter")
                self.assertEqual(first["action_type"], "submit")
                self.assertEqual(first["instrument"], "KURU.MONUSDC")
                self.assertEqual(first["side"], "buy")
                self.assertAlmostEqual(first["price"], 0.018754)
                self.assertEqual(first["quantity"], 1000.0)
                self.assertTrue(first["fair_value_is_valid"])
                self.assertAlmostEqual(first["fair_value"], 0.018755)
                self.assertEqual(first["frame_index"], 1)
                self.assertEqual(first["packet_index"], 0)

                cancel = next(
                    action for action in actions if action["action_type"] == "cancel"
                )
                self.assertAlmostEqual(cancel["price"], 0.018756)
                self.assertEqual(cancel["quantity"], 1000.0)
                self.assertEqual(cancel["frame_index"], 1)
                self.assertEqual(cancel["packet_index"], 0)

                first_fill = fills[0]
                self.assertEqual(first_fill["timestamp_ns"], 1782694801078981011)
                self.assertEqual(first_fill["transaction_hash"], "sim-fill-1")
                self.assertEqual(first_fill["client_order_id"], "2")
                self.assertEqual(first_fill["side"], "sell")
                self.assertAlmostEqual(first_fill["price"], 0.018766)
                self.assertEqual(first_fill["quantity"], 1000.0)
                self.assertEqual(first_fill["remaining_quantity"], 0.0)
                self.assertEqual(first_fill["frame_index"], 1)
                self.assertEqual(first_fill["packet_index"], 0)

                with urlopen(server.url, timeout=2) as response:
                    html = response.read().decode("utf-8")
                self.assertIn("Simulation Events", html)
                self.assertIn("data-panel=\"actions\"", html)
                self.assertIn("onclick=\"togglePanel('actions')\"", html)
                self.assertIn("function simulationActions()", html)
                self.assertIn("function simulationFills()", html)
                self.assertIn("function renderActions(frame)", html)
                self.assertIn("grid-template-columns: auto minmax(0, 1fr) auto", html)
                self.assertIn("function clientOrderText(record)", html)
                self.assertIn("function actionOrderStyle(action)", html)
                self.assertIn("function actionMetaText(action)", html)
                self.assertIn("function fillLiquidityText(fill)", html)
                self.assertIn("function fillMetaText(fill)", html)
                self.assertIn("String(action.order_type).toUpperCase()", html)
                self.assertIn("String(fill?.actor_type || \"\").toLowerCase() === \"aggressor\" ? \"AGGR\" : \"PASS\"", html)
                self.assertIn("if (action.actor_id) pieces.push(String(action.actor_id))", html)
                self.assertIn("pieces.push(`fv ${fairValue}`)", html)
                self.assertIn("pieces.push(`edge ${edge} bps`)", html)
                self.assertIn("escapeHtml(actionBadgeClass(action))", html)
                self.assertIn("escapeHtml(fillBadgeClass(fill))", html)
                self.assertIn("function bookOrderCellsByPrice(frame, instrument)", html)
                self.assertIn("function renderBookOrderEntry(entry)", html)
                self.assertIn("function orderBookCell(priceKey, orderCellsByPrice)", html)
                self.assertIn("function simulationOrderState(frame)", html)
                self.assertIn("function simulationPositionValue(event)", html)
                self.assertIn("function simulationPositionsThroughPacket(packetIndex)", html)
                self.assertIn("function renderStrategyPosition(frame, book, panel)", html)
                self.assertIn("strategy_position_after_fill", html)
                self.assertIn("Current strategy position for", html)
                self.assertIn("function timelineActionMarkers()", html)
                self.assertIn("function timelineFillMarkers(range)", html)
                self.assertIn("trace?.simulation_actions", html)
                self.assertIn("trace?.simulation_fills", html)
                self.assertIn("renderActions(frame)", html)
                self.assertIn("function simulationHasOrdersForInstrument(instrument)", html)
                self.assertIn("function bookOrderCellsByPrice(frame, instrument)", html)
                self.assertIn("function orderCellsByInstrumentForBooks(frame, books)", html)
                self.assertIn("order-size-box", html)
                self.assertIn("order-fill-box", html)
                self.assertNotIn("Orders/cancels</span>", html)
                self.assertNotIn("Fills</span>", html)
                self.assertIn("No simulation events for this packet", html)
                self.assertIn("const TIMELINE_FILL_COLOR = \"#9333ea\"", html)
                self.assertNotIn(".order-marker.submit", html)
                self.assertNotIn(".order-marker.cancel", html)
                self.assertIn("timelineTrianglePath", html)

                with urlopen(f"{server.url}trace.json", timeout=2) as response:
                    served_trace = json.loads(response.read())
                self.assertEqual(
                    served_trace["simulation_actions"][0]["client_order_id"],
                    "1",
                )
                self.assertEqual(
                    served_trace["simulation_fills"][0]["transaction_hash"],
                    "sim-fill-1",
                )
            finally:
                server.shutdown()

    def test_build_signal_viewer_captures_constituent_signal_tree(self) -> None:
        with TemporaryDirectory() as root:
            fake_signal_dump = Path(root) / "fake_signal_dump.py"
            fake_signal_dump.write_text(_FAKE_SIGNAL_DUMP, encoding="utf-8")
            fake_signal_dump.chmod(0o755)

            left = Constant(1)
            right = Constant(2)
            signal = Expression("s0 + s1", [left, right])
            server = build_signal_viewer(
                "KURU.MONUSDC",
                [signal],
                "2026-06-29 01:00:00Z",
                "2026-06-29 01:01:00Z",
                binary_path=[sys.executable, fake_signal_dump],
                book_depth=2,
                open_browser=False,
                block=False,
            )
            try:
                spec = json.loads(server.trace_path.with_name("spec.json").read_text())
                self.assertEqual(spec["capture_signals"], [left.id, right.id, signal.id])

                trace = json.loads(server.trace_path.read_text())
                self.assertEqual(
                    [item["id"] for item in trace["signals"]],
                    [left.id, right.id, signal.id],
                )
                self.assertEqual(
                    trace["top_level_signals"],
                    [{"id": signal.id, "label": signal.readable_str()}],
                )
                self.assertEqual(
                    trace["signal_tree"],
                    [
                        {
                            "id": signal.id,
                            "label": signal.readable_str(),
                            "children": [
                                {
                                    "id": left.id,
                                    "label": left.readable_str(),
                                    "role": "s0",
                                    "children": [],
                                },
                                {
                                    "id": right.id,
                                    "label": right.readable_str(),
                                    "role": "s1",
                                    "children": [],
                                },
                            ],
                        }
                    ],
                )
                self.assertEqual(
                    sorted(trace["frames"][0]["signals"]),
                    sorted([left.id, right.id, signal.id]),
                )
            finally:
                server.shutdown()

    def test_build_signal_viewer_accepts_multiple_viewer_instruments(self) -> None:
        with TemporaryDirectory() as root:
            fake_signal_dump = Path(root) / "fake_signal_dump.py"
            fake_signal_dump.write_text(_FAKE_SIGNAL_DUMP, encoding="utf-8")
            fake_signal_dump.chmod(0o755)

            signal = PriceForSize("KURU.MONUSDC", target_qty=10000, metric="mean")
            server = build_signal_viewer(
                ["KURU.MONUSDC", "BINANCE.MONUSDTP"],
                [signal],
                "2026-06-29 01:00:00Z",
                "2026-06-29 01:01:00Z",
                binary_path=[sys.executable, fake_signal_dump],
                book_depth=2,
                open_browser=False,
                block=False,
            )
            try:
                trace = json.loads(server.trace_path.read_text())
                self.assertEqual(trace["viewer_instrument"], "KURU.MONUSDC")
                self.assertEqual(
                    trace["viewer_instruments"],
                    ["KURU.MONUSDC", "BINANCE.MONUSDTP"],
                )
                self.assertEqual(
                    [book["instrument"] for book in trace["frames"][0]["books"]],
                    ["KURU.MONUSDC", "BINANCE.MONUSDTP"],
                )
                self.assertEqual(
                    trace["frames"][1]["update"]["packet_instruments"],
                    ["KURU.MONUSDC", "BINANCE.MONUSDTP"],
                )
            finally:
                server.shutdown()

    def test_build_signal_viewer_can_prefetch_from_cloud_storage(self) -> None:
        with TemporaryDirectory() as root:
            root_path = Path(root)
            fake_signal_dump = root_path / "fake_signal_dump.py"
            fake_signal_dump.write_text(_FAKE_SIGNAL_DUMP, encoding="utf-8")
            fake_signal_dump.chmod(0o755)

            market_data_root = root_path / "market_data"
            catalog_root = root_path / "catalog"
            segment_body = b"closed"
            segment_hash = hashlib.sha256(segment_body).hexdigest()
            calls: list[list[str]] = []

            def fake_fetch_runner(argv: list[str]) -> subprocess.CompletedProcess[str]:
                calls.append(argv)
                local_path = Path(argv[3])
                local_path.parent.mkdir(parents=True, exist_ok=True)
                if argv[2].endswith("/manifest.json"):
                    local_path.write_text(
                        json.dumps(
                            {
                                "schema_version": 1,
                                "exchange": "COINBASE",
                                "instrument": "MONUSD",
                                "channel": "default",
                                "date": "2026-06-29",
                                "segments": [
                                    {
                                        "path": "coinbase/events/MON-USD/2026/06/29/1782694800000000000_1782694860000000000.avro",
                                        "source_stream": "events",
                                        "start_ns": 1782694800000000000,
                                        "end_ns": 1782694860000000000,
                                        "closed": True,
                                        "byte_size": len(segment_body),
                                        "sha256": segment_hash,
                                    },
                                    {
                                        "path": "coinbase/events/MON-USD/2026/06/29/1782698400000000000_1782698460000000000.avro",
                                        "source_stream": "events",
                                        "start_ns": 1782698400000000000,
                                        "end_ns": 1782698460000000000,
                                        "closed": True,
                                        "byte_size": len(segment_body),
                                        "sha256": segment_hash,
                                    }
                                ],
                            }
                        ),
                        encoding="utf-8",
                    )
                else:
                    local_path.write_bytes(segment_body)
                return subprocess.CompletedProcess(argv, 0, "", "")

            signal = PriceForSize("COINBASE.MONUSD", target_qty=10000, metric="mean")
            server = build_signal_viewer(
                "COINBASE.MONUSD",
                [signal],
                "2026-06-29 01:00:00Z",
                "2026-06-29 01:01:00Z",
                market_data_root=market_data_root,
                binary_path=[sys.executable, fake_signal_dump],
                source_from_cloud=True,
                remote="hetzner:team-bucket",
                catalog_root=catalog_root,
                fetch_runner=fake_fetch_runner,
                open_browser=False,
                block=False,
            )
            try:
                self.assertEqual([call[1] for call in calls], ["copyto", "copyto"])
                self.assertEqual(
                    calls[0][2],
                    "hetzner:team-bucket/catalog/v1/COINBASE/MONUSD/default/2026-06-29/manifest.json",
                )
                self.assertEqual(
                    calls[1][2],
                    "hetzner:team-bucket/market-data/v1/coinbase/events/MON-USD/2026/06/29/1782694800000000000_1782694860000000000.avro",
                )
                self.assertTrue(
                    (
                        market_data_root
                        / "coinbase/events/MON-USD/2026/06/29/1782694800000000000_1782694860000000000.avro"
                    ).exists()
                )
            finally:
                server.shutdown()


_FAKE_SIGNAL_DUMP = """\
from __future__ import annotations

import argparse
import json
from pathlib import Path

parser = argparse.ArgumentParser()
parser.add_argument("--trace-json", action="store_true")
parser.add_argument("--viewer-instrument", action="append", required=True)
parser.add_argument("--book-depth", type=int, required=True)
parser.add_argument("--spec", required=True)
parser.add_argument("--output-path", required=True)
args = parser.parse_args()

spec = json.loads(Path(args.spec).read_text())
signal_ids = spec["capture_signals"]
viewer_instrument = args.viewer_instrument[0]

def book(instrument):
    return {
        "instrument": instrument,
        "bids": [{"price": 1.0, "quantity": 10000.0}],
        "asks": [{"price": 1.1, "quantity": 10000.0}],
        "best_bid": {"price": 1.0, "quantity": 10000.0},
        "best_ask": {"price": 1.1, "quantity": 10000.0},
    }

trace = {
    "schema_version": 1,
    "viewer_instrument": viewer_instrument,
    "viewer_instruments": args.viewer_instrument,
    "start_ns": 1782694800000000000,
    "end_ns": 1782694860000000000,
    "start": spec["start_ts"],
    "end": spec["end_ts"],
    "book_depth": args.book_depth,
    "signals": [{"id": signal_id, "label": signal_id} for signal_id in signal_ids],
    "frames": [
        {
            "index": 0,
            "kind": "market_update",
            "packet_index": 0,
            "packet_update_index": 0,
            "packet_update_count": 1,
            "timestamp_ns": 1782694800000000000,
            "timestamp": spec["start_ts"],
            "update": {
                "update_type": "book",
                "instrument": viewer_instrument,
                "source_event_type": "fixture",
                "side": "buy",
                "price": 1.0,
                "qty_after": 10000.0,
            },
            "book": book(viewer_instrument),
            "books": [book(instrument) for instrument in args.viewer_instrument],
            "signals": {
                signal_id: {"is_valid": True, "formatted": "1.050000", "value": 1.05}
                for signal_id in signal_ids
            },
            "notifications": [],
        },
        {
            "index": 1,
            "kind": "end_of_packet",
            "packet_index": 0,
            "packet_update_index": None,
            "packet_update_count": 1,
            "timestamp_ns": 1782694800000000000,
            "timestamp": spec["start_ts"],
            "update": {
                "update_type": "end_of_packet",
                "packet_exchanges": ["KURU"],
                "packet_instruments": args.viewer_instrument,
            },
            "book": book(viewer_instrument),
            "books": [book(instrument) for instrument in args.viewer_instrument],
            "signals": {
                signal_id: {"is_valid": True, "formatted": "1.050000", "value": 1.05}
                for signal_id in signal_ids
            },
            "notifications": [
                {"id": signal_id, "value_dirty": True, "validity_changed": False}
                for signal_id in signal_ids
            ],
        },
    ],
}
Path(args.output_path).write_text(json.dumps(trace), encoding="utf-8")
"""


if __name__ == "__main__":
    unittest.main()
