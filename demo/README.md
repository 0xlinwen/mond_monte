# Hackathon demo — MON cross-venue paper market maker

Single-page web UI that pairs **Coinbase MON-USD** and **Kuru MON-USDC** on a shared price ladder, runs a JS port of the in-repo Quoter actor on top of a Coinbase-derived fair value, and overlays paper quotes on the Kuru side. Coinbase depth grows toward the center from the left, Kuru depth grows toward the center from the right. SVG elbow connectors fan out from the fair-value row to each paper quote so you can see how the strategy projects a Coinbase price into a Kuru quote.

No backend, no Rust runtime. The page opens both websockets directly from the browser. All quotes are paper — nothing is signed or submitted onchain.

This directory is intentionally isolated from the rest of the workspace.

## Run

```bash
# from the repo root
python3 -m http.server 8000 --directory demo
# then open http://localhost:8000/index.html
```

Live deployment: <https://algo-trading-demo-zeta.vercel.app>

## Data availability dashboard

The Vercel project can also serve a bucket-backed market data availability page
at `/coverage`. The page calls the serverless API route at `/api/coverage`,
which reads `catalog/v1/.../manifest.json` from the object-store bucket. Bucket
credentials stay in Vercel environment variables and are never sent to the
browser.

When importing this repo into Vercel, set the project root directory to `demo`.
For Hetzner Object Storage, configure these environment variables:

```bash
MARKET_DATA_S3_ENDPOINT=https://fsn1.your-objectstorage.com
MARKET_DATA_S3_BUCKET=your-bucket-name
MARKET_DATA_S3_REGION=fsn1
MARKET_DATA_S3_ACCESS_KEY_ID=...
MARKET_DATA_S3_SECRET_ACCESS_KEY=...
MARKET_DATA_CATALOG_PREFIX=catalog/v1
```

If `MARKET_DATA_S3_ENDPOINT` already includes the bucket hostname, for example
`https://your-bucket-name.fsn1.your-objectstorage.com`, the same value works and
`MARKET_DATA_S3_BUCKET` is still allowed.

## What's real vs. simulated

| Surface           | Source                                                |
|-------------------|-------------------------------------------------------|
| Coinbase book     | Real. `wss://ws-feed.exchange.coinbase.com` · `level2_batch` · `MON-USD`. Snapshot + per-level diffs maintained client-side. |
| Kuru book         | Real. `wss://ws.kuru.io/ws` · `orderbook` channel · market `0x065c9d28e428a0db40191a54d33d5b7c71a9c394` (MON-USDC). Server emits the full updated book on every onchain event (OrderCreated / OrderCancelled / Trade); the page replaces both sides wholesale on each message. |
| Fair value        | Real, computed from the live Coinbase book each tick. |
| Paper quotes      | Local strategy (see below). |
| Paper fills       | Simulated against the live Kuru top-of-book. |

## Strategy

JS port of the reference `LinearCombination(Midpoint, PriceForSize)` fair value plus the `Quoter` actor from `crates/valuation` and `crates/actors`. Same shape, same constants where it matters, no order management.

**Fair value** (Coinbase only):

- `Midpoint` = `(bestBid + bestAsk) / 2`.
- `PriceForSize` walks each side of the Coinbase book until cumulative quantity reaches `PFS_TARGET_QTY = 50,000` MON, then averages the bid-depth and ask-depth prices.
- `fair = w_mid · Midpoint + w_pfs · PriceForSize`, with `w_pfs` user-controlled via the **Fair weighting** slider (range 0–1, default 0.80). `w_mid = 1 − w_pfs`.

**Quoter:**

- `baseline_edge_bps`: user-controlled via the **Required edge** slider, range 1–25 bps (step 0.5), default **20**.
- `max_position = 50,000`, `prop_skew_entry = 0.5`, `prop_skew_exit = 0.25` — matching the Rust defaults.
- `skewedEdges(position, baseline, max, entry, exit)` produces position-dependent buy/sell edges: when long, the buy edge widens by `|position/max| · entry` and the sell edge tightens by `|position/max| · exit` (mirrored when short). Net effect: bids back off, asks lean in, so the book tries to bleed inventory.
- `bid = fair · (1 − buyEdgeBps / 10_000)`, `ask = fair · (1 + sellEdgeBps / 10_000)`.
- Quote size: `9,000 + uniform(0, 2,000)` MON, jittered each tick.

**Modes:**

- **Normal** — quote both sides at full size.
- **ReducePosition** — trips when `|position| ≥ max_position`. Only the flattening side is quoted, sized to `|position|`. The mode pill, position banner, and connector overlay all reflect this; the suppressed side's edge row dims and strikes through.

**Paper fills.** Each side has both a price-condition and a counterparty-top condition:

- Bid fills only when `paperBid ≥ kuruBestBid` (at or inside the touch) **and** `kuruBestAsk ≤ paperBid` (the opposing top has crossed through our level). Ask mirrored.
- Fill probability per qualifying tick is `0.05 + min(0.20, aggressiveness_bps · 0.04)`, with a 1.5 s per-side cooldown.
- Position is clipped to `±max_position` on every fill.

## Layout

- **Unified ladder.** Three columns: Coinbase bars grow rightward to center, Kuru bars grow leftward to center, price ladder runs down the middle.
- **Variable tick.** 29 rows total: a 1 bp tick for the inner 5 rows each side of the mid, then a 2 bp tick for 9 outer rows each side. Visible band ≈ ±22 bps from the Coinbase mid. Levels are bucketed into the row whose ±widthBps/2 range contains them; nearest wins on overlap.
- **Cumulative depth.** Each bar shows cumulative size from the touch outward, normalized per venue so a thin Kuru side still reads at full visual scale next to a deeper Coinbase side. Paper-quote rows show paper size only, not cumulative.
- **Tinted ladder rails.** Each row gets a thin Coinbase-blue rail on its left edge when CB has size at that price, and a Kuru-green rail on its right edge when Kuru does.
- **Header treatment.** Soft venue tints (Coinbase blue / Kuru green) on the header backgrounds with a 2 px colored bottom border and a faint full-column guide so the eye knows which venue owns which column.
- **Elbow connectors.** Source anchored next to the FAIR price label deep inside the ladder; targets snap to the exact left edge of the paper bid / paper ask rows on the Kuru side. Vertical elbow sits just to the left of those rows; `+sellEdge` / `−buyEdge` bps labels render to the left of the vertical elbow (not over the row body).
- **Mode pill** above the position meter. Reads `NORMAL · both sides` in the default state, flips to `REDUCE POSITION · ask only (flatten long)` or `bid only (flatten short)` when capped.
- **Position banner** reads `pos +N%` / `pos −N%` of cap. The position meter glows amber at the cap.
- **Merged FAIR row.** When the Coinbase mid and the computed fair value snap to the same ladder row, the row label collapses to just `FAIR`.

## Units

- Coinbase MON-USD: price in USD, size native in MON.
- Kuru MON-USDC: price = `raw / 1e18` (USDC per MON), size = `raw / 1e10` (MON).
- Vault placeholder levels (`size ≤ 0`) from the Kuru feed are filtered before rendering.

Both venues' sizes are therefore in MON throughout the UI, so bar widths are directly comparable across columns.

## Where the real code lives

Production Rust paths for the same flow:

- Kuru feed and book reconstruction — `crates/kuru`, `crates/feed`.
- Signals (`Midpoint`, `PriceForSize`, `LinearCombination`) — `crates/valuation`.
- Quoter actor + `skewed_edges` + `ReducePosition` mode — `crates/actors`, `crates/strategy`.
- Canonical replay test driving the same signal stack and Quoter on a historical fixture — `crates/historical_data/tests/simple_strategy_replay.rs`.

This page is a stripped JS port that talks to the same Kuru ws endpoint as the Rust client and computes the same signal/quoter math, omitting order management, drawdown-driven mode transitions, and onchain submission.
