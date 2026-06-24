use algo_mm_core::{InstrumentId, Side, Timestamp};
use algo_mm_feed::{Feed, FeedBookLevel};
use algo_mm_historical_data::replay::{HistoricalMarketDataReader, HistoricalReplayRun};
use algo_mm_strategy::{
    AddOrderUpdate, BookSnapshot, CancelOrderUpdate, MarketDataEngine, MarketDataUpdate,
    MarketDataUpdatePayload, OrderUpdate, TradeOrderUpdate,
};
use algo_mm_valuation::SignalRegistry;
use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, NaiveDate, NaiveTime, SecondsFormat, TimeZone, Utc};
use std::{env, path::PathBuf};

const BOOK_DEPTH: usize = 10;
const LEVEL_INDEX_WIDTH: usize = 2;
const TOTAL_WIDTH: usize = 15;
const FIELD_NAME_WIDTH: usize = 24;
const TRANSACTION_HASH_WIDTH: usize = 66;
const PACKET_SEPARATOR_WIDTH: usize = 2 + FIELD_NAME_WIDTH + 1 + TRANSACTION_HASH_WIDTH;

fn main() -> Result<()> {
    dotenvy::dotenv().ok();
    let args = Args::parse(env::args().skip(1))?;
    FeedReplay::new(args)?.run()
}

struct FeedReplay {
    args: Args,
    start_ns: Timestamp,
    stop_ns: Timestamp,
    replay: HistoricalReplayRun,
    market_data: MarketDataEngine,
}

impl FeedReplay {
    fn new(args: Args) -> Result<Self> {
        let (start_ns_i64, stop_ns_i64) = args.start_stop_ns()?;
        let start_ns = timestamp_u64(start_ns_i64)?;
        let stop_ns = timestamp_u64(stop_ns_i64)?;
        let instrument = InstrumentId::from(args.instrument.clone());
        let registry = SignalRegistry::new();
        let market_data =
            MarketDataEngine::from_signal_configs(&[], vec![instrument.clone()], &registry)?;
        let replay = HistoricalReplayRun::new(
            HistoricalMarketDataReader::new(
                Some(args.market_data_root.clone()),
                args.market_data_config.clone(),
            )?,
            vec![instrument],
            start_ns,
            stop_ns,
        )?;

        Ok(Self {
            args,
            start_ns,
            stop_ns,
            replay,
            market_data,
        })
    }

    fn run(&mut self) -> Result<()> {
        println!(
            "replay instrument={} start={} stop={}",
            self.args.instrument,
            format_timestamp(self.start_ns),
            format_timestamp(self.stop_ns)
        );

        let mut printed_packet_index = 0usize;
        let mut in_range_update_count = 0usize;
        for packet in self.replay.load_packets()? {
            let packet_timestamp = packet.timestamp();
            let packet_update_count = packet.len();
            let mut printed_packet_boundary = false;
            let mut printed_update_index = 0usize;
            for update in packet.into_updates() {
                let timestamp = update.timestamp();
                let in_requested_range = timestamp >= self.start_ns && timestamp < self.stop_ns;
                if in_requested_range {
                    in_range_update_count += 1;
                }
                let instrument = update.instrument().clone();
                let update_text = update_to_string(&update);
                let is_trade = update.as_trade_update().is_some();
                let before_bbo = self
                    .market_data
                    .feeds
                    .get(&instrument)
                    .map(FeedBbo::from_feed)
                    .unwrap_or_default();

                self.market_data.on_update(update);
                let feed = self
                    .market_data
                    .feeds
                    .get(&instrument)
                    .ok_or_else(|| anyhow!("missing feed {instrument} after replay update"))?;
                let after_bbo = FeedBbo::from_feed(feed);
                let event_type_match =
                    EventTypeMatch::from_update(is_trade, &before_bbo, &after_bbo);

                if in_requested_range && self.args.event_filter.matches(event_type_match) {
                    if !printed_packet_boundary {
                        print_packet_boundary(
                            printed_packet_index,
                            packet_timestamp,
                            packet_update_count,
                        );
                        printed_packet_index += 1;
                        printed_packet_boundary = true;
                    }
                    print_replay_update(printed_update_index, &update_text, feed);
                    printed_update_index += 1;
                }
            }
            self.market_data.on_before_end_of_packet();
            self.market_data.on_end_of_packet();
        }

        if in_range_update_count == 0 {
            bail!(
                "no market data found for instrument {} between {} and {} under {}",
                self.args.instrument,
                format_timestamp_pair(self.start_ns),
                format_timestamp_pair(self.stop_ns),
                self.args.market_data_root.display()
            );
        }

        Ok(())
    }
}

#[derive(Debug)]
struct Args {
    instrument: String,
    date: NaiveDate,
    start_time: NaiveTime,
    stop_time: NaiveTime,
    event_filter: EventTypeFilter,
    market_data_root: PathBuf,
    market_data_config: Option<PathBuf>,
}

impl Args {
    fn parse<I>(mut args: I) -> Result<Self>
    where
        I: Iterator<Item = String>,
    {
        let mut instrument = None;
        let mut date = None;
        let mut start_time = None;
        let mut stop_time = None;
        let mut event_filter = EventTypeFilter::empty();
        let mut saw_event_type = false;
        let mut market_data_root = None;
        let mut market_data_config = None;

        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--instrument" => instrument = Some(required_arg(&mut args, "--instrument")?),
                "--date" => {
                    let value = required_arg(&mut args, "--date")?;
                    date = Some(
                        NaiveDate::parse_from_str(&value, "%Y-%m-%d").with_context(|| {
                            format!("invalid --date {value}; expected YYYY-MM-DD")
                        })?,
                    );
                }
                "--start-time" => {
                    start_time = Some(parse_time(&required_arg(&mut args, "--start-time")?)?);
                }
                "--stop-time" => {
                    stop_time = Some(parse_time(&required_arg(&mut args, "--stop-time")?)?);
                }
                "--type" => {
                    saw_event_type = true;
                    let value = required_arg(&mut args, "--type")?;
                    event_filter.add_arg(&value)?;
                }
                "--market-data-root" => {
                    market_data_root = Some(PathBuf::from(required_arg(
                        &mut args,
                        "--market-data-root",
                    )?));
                }
                "--market-data-config" => {
                    market_data_config = Some(PathBuf::from(required_arg(
                        &mut args,
                        "--market-data-config",
                    )?));
                }
                "--help" | "-h" => {
                    print_usage();
                    std::process::exit(0);
                }
                other => bail!("unknown argument {other}"),
            }
        }

        let market_data_root = market_data_root
            .or_else(|| env_var_any(&["MARKET_DATA_ROOT", "DATA_DIR"]).map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("data"));

        Ok(Self {
            instrument: instrument.context("--instrument is required")?,
            date: date.context("--date is required")?,
            start_time: start_time.context("--start-time is required")?,
            stop_time: stop_time.context("--stop-time is required")?,
            event_filter: if saw_event_type {
                event_filter
            } else {
                EventTypeFilter::all()
            },
            market_data_root,
            market_data_config,
        })
    }

    fn start_stop_ns(&self) -> Result<(i64, i64)> {
        let start_ns = timestamp_ns(self.date, self.start_time)?;
        let stop_ns = timestamp_ns(self.date, self.stop_time)?;
        if start_ns >= stop_ns {
            bail!(
                "--start-time must be earlier than --stop-time on {}",
                self.date
            );
        }
        Ok((start_ns, stop_ns))
    }
}

fn print_usage() {
    eprintln!(
        "usage: feed_replay --instrument EXCHANGE.SYMBOL --date YYYY-MM-DD --start-time HH:MM[:SS[.frac]] --stop-time HH:MM[:SS[.frac]] [--type trade|trades|bbo|bbo_quantity|bbo_price|all]... [--market-data-root PATH] [--market-data-config PATH]"
    );
    eprintln!();
    eprintln!("book output:");
    eprintln!("  Prints the Feed-owned bid and ask books after each matching update.");
    eprintln!();
    eprintln!("event type filters:");
    eprintln!("  --type can be repeated, and each value may be comma-separated.");
    eprintln!("  If no --type is provided, feed_replay prints all updates.");
    eprintln!("  If multiple filters are provided, an update is printed if it matches any filter.");
    eprintln!("  trade, trades     print trade updates.");
    eprintln!(
        "  bbo, bbo_quantity print updates where best bid/ask price or aggregate quantity changes."
    );
    eprintln!("  bbo_price         print updates where best bid/ask price changes.");
    eprintln!("  all               print every update in the requested time range.");
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct EventTypeFilter {
    all: bool,
    trade: bool,
    bbo_quantity: bool,
    bbo_price: bool,
}

impl EventTypeFilter {
    // Multiple --type values are combined with OR semantics. The all flag is
    // intentionally dominant so "--type all --type trade" still prints all events.
    fn empty() -> Self {
        Self {
            all: false,
            trade: false,
            bbo_quantity: false,
            bbo_price: false,
        }
    }

    fn all() -> Self {
        Self {
            all: true,
            trade: false,
            bbo_quantity: false,
            bbo_price: false,
        }
    }

    fn add_arg(&mut self, value: &str) -> Result<()> {
        for raw_flag in value.split(',') {
            let flag = raw_flag.trim();
            if flag.is_empty() {
                bail!("--type contains an empty flag");
            }
            match flag {
                "trade" | "trades" => self.trade = true,
                "bbo" | "bbo_quantity" => self.bbo_quantity = true,
                "bbo_price" => self.bbo_price = true,
                "all" => self.all = true,
                other => bail!(
                    "unknown --type {other}; expected trade/trades, bbo/bbo_quantity, bbo_price, or all"
                ),
            }
        }
        Ok(())
    }

    fn matches(&self, event_type: EventTypeMatch) -> bool {
        self.all
            || (self.trade && event_type.trade)
            || (self.bbo_quantity && event_type.bbo_quantity)
            || (self.bbo_price && event_type.bbo_price)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct EventTypeMatch {
    trade: bool,
    bbo_quantity: bool,
    bbo_price: bool,
}

impl EventTypeMatch {
    fn from_update(is_trade: bool, before_bbo: &FeedBbo, after_bbo: &FeedBbo) -> Self {
        Self {
            trade: is_trade,
            bbo_quantity: before_bbo != after_bbo,
            bbo_price: !before_bbo.same_prices(after_bbo),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct FeedBbo {
    bid: Option<(f64, f64)>,
    ask: Option<(f64, f64)>,
}

impl FeedBbo {
    fn from_feed(feed: &Feed) -> Self {
        Self {
            bid: feed.best_bid().map(|level| (level.price, level.quantity)),
            ask: feed.best_ask().map(|level| (level.price, level.quantity)),
        }
    }

    fn same_prices(&self, other: &Self) -> bool {
        self.bid.map(|(price, _)| price) == other.bid.map(|(price, _)| price)
            && self.ask.map(|(price, _)| price) == other.ask.map(|(price, _)| price)
    }
}

fn print_packet_boundary(packet_index: usize, timestamp: Timestamp, update_count: usize) {
    println!();
    println!(
        "{}",
        packet_boundary_to_string(packet_index, timestamp, update_count)
    );
}

fn packet_boundary_to_string(
    packet_index: usize,
    timestamp: Timestamp,
    update_count: usize,
) -> String {
    let fields = [
        ("timestamp", format_timestamp_pair(timestamp)),
        ("updates", update_count.to_string()),
    ];
    let mut lines = vec![packet_separator(packet_index)];
    lines.extend(fields.into_iter().map(|(name, value)| {
        let label = format!("{name}:");
        format!("  {label:<FIELD_NAME_WIDTH$} {value}")
    }));
    lines.join("\n")
}

fn packet_separator(packet_index: usize) -> String {
    let label = format!(" packet {packet_index} ");
    if label.len() >= PACKET_SEPARATOR_WIDTH {
        return label;
    }
    let dash_count = PACKET_SEPARATOR_WIDTH - label.len();
    let left_dash_count = dash_count / 2;
    let right_dash_count = dash_count - left_dash_count;
    format!(
        "{}{}{}",
        "-".repeat(left_dash_count),
        label,
        "-".repeat(right_dash_count)
    )
}

fn print_replay_update(update_index: usize, update_text: &str, feed: &Feed) {
    println!();
    println!("update {update_index}");
    println!("{update_text}");
    print_feed_book(feed);
}

fn update_to_string(update: &MarketDataUpdate) -> String {
    let mut fields = Vec::new();
    fields.push(("update_type", update_type(update).to_owned()));
    fields.push(("instrument", update.instrument().to_string()));
    fields.push(("timestamp", format_timestamp_pair(update.timestamp())));
    fields.push((
        "source_event_type",
        format!("{:?}", update.header.source_event_type),
    ));

    if let Some(snapshot) = update.as_book_snapshot() {
        append_book_snapshot_fields(&mut fields, snapshot);
    }
    if let Some(update) = update.as_book_update() {
        fields.push(("side", side_label(update.side).to_owned()));
        fields.push(("price", format_quantity(update.price)));
        fields.push(("qty_before", format_quantity(update.qty_before)));
        fields.push(("qty_after", format_quantity(update.qty_after)));
        fields.push(("level", optional_display(update.level)));
        if let Some(attrs) = &update.blockchain_attrs {
            fields.push(("block_number", attrs.block_number.to_string()));
            fields.push((
                "transaction_index",
                optional_display(attrs.transaction_index),
            ));
            fields.push(("log_index", attrs.log_index.to_string()));
            fields.push((
                "transaction_hash",
                optional_display(attrs.transaction_hash.as_deref()),
            ));
        }
    }
    if let Some(update) = update.as_order_book_update() {
        fields.push(("order_id", update.order_id.to_string()));
        fields.push(("order_qty_after", format_quantity(update.order_qty_after)));
        fields.push((
            "previous_order_side",
            optional_side(update.previous_order_side),
        ));
        fields.push((
            "previous_order_price",
            optional_quantity(update.previous_order_price),
        ));
    }
    if let Some(update) = update.as_trade_update() {
        fields.push(("trade_side", side_label(update.side).to_owned()));
        fields.push(("trade_price", format_quantity(update.price)));
        fields.push(("trade_size", format_quantity(update.size)));
    }
    append_source_leaf_fields(&mut fields, update);

    fields
        .into_iter()
        .map(|(name, value)| {
            let label = format!("{name}:");
            format!("  {label:<FIELD_NAME_WIDTH$} {value}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn update_type(update: &MarketDataUpdate) -> &'static str {
    match &update.payload {
        MarketDataUpdatePayload::Snapshot(_) => "BookSnapshot",
        MarketDataUpdatePayload::Level(_) => "LevelUpdate",
        MarketDataUpdatePayload::Order(_) => "OrderUpdate",
        MarketDataUpdatePayload::TradeOrder(_) => "TradeOrderUpdate",
        MarketDataUpdatePayload::PublicTrade(_) => "PublicTradeUpdate",
        MarketDataUpdatePayload::AccountTrade(_) => "AccountTradeUpdate",
        MarketDataUpdatePayload::OrderLifecycle(_) => "OrderLifecycleUpdate",
    }
}

fn append_source_leaf_fields(fields: &mut Vec<(&'static str, String)>, update: &MarketDataUpdate) {
    match &update.payload {
        MarketDataUpdatePayload::Order(OrderUpdate::Add(AddOrderUpdate::Kuru(update))) => {
            fields.push(("owner", update.owner.clone()));
            fields.push(("price_raw", update.price_raw.to_string()));
            fields.push(("size_raw", update.size_raw.clone()));
            fields.push(("flipped_id", update.flipped_id.to_string()));
            fields.push(("flipped_price_raw", update.flipped_price_raw.to_string()));
            fields.push(("flipped_price", format_quantity(update.flipped_price)));
        }
        MarketDataUpdatePayload::Order(OrderUpdate::Cancel(CancelOrderUpdate::Kuru(update))) => {
            fields.push(("owner", update.owner.clone()));
            fields.push(("price_raw", update.price_raw.to_string()));
            fields.push(("size_raw", update.size_raw.clone()));
        }
        MarketDataUpdatePayload::TradeOrder(TradeOrderUpdate::Kuru(update)) => {
            fields.push(("maker", update.maker.clone()));
            fields.push(("taker", update.taker.clone()));
            fields.push(("maker_side", side_label(update.maker_side).to_owned()));
            fields.push(("taker_side", side_label(update.taker_side).to_owned()));
            fields.push(("price_raw", update.price_raw.clone()));
            fields.push(("filled_size_raw", update.filled_size_raw.clone()));
            fields.push(("remaining_size_raw", update.remaining_size_raw.clone()));
            fields.push(("remaining_size", format_quantity(update.remaining_size)));
            fields.push(("notional", format_quantity(update.notional)));
        }
        MarketDataUpdatePayload::TradeOrder(TradeOrderUpdate::Perpl(update)) => {
            fields.push(("account_id", update.account_id.to_string()));
            fields.push(("maker_side", side_label(update.maker_side).to_owned()));
            fields.push(("taker_side", side_label(update.taker_side).to_owned()));
            fields.push(("price_raw", update.price_raw.clone()));
            fields.push(("filled_lot_raw", update.filled_lot_raw.clone()));
            fields.push(("remaining_lot", optional_quantity(update.remaining_lot)));
        }
        _ => {}
    }
}

fn append_book_snapshot_fields(fields: &mut Vec<(&'static str, String)>, snapshot: &BookSnapshot) {
    fields.push(("bid_levels", snapshot.bids.len().to_string()));
    fields.push(("ask_levels", snapshot.asks.len().to_string()));
    fields.push(("best_bid_price", best_price(&snapshot.bids)));
    fields.push(("best_bid_quantity", best_quantity(&snapshot.bids)));
    fields.push(("best_ask_price", best_price(&snapshot.asks)));
    fields.push(("best_ask_quantity", best_quantity(&snapshot.asks)));
}

fn best_price(levels: &[FeedBookLevel]) -> String {
    levels
        .first()
        .map(|level| format_quantity(level.price))
        .unwrap_or_else(|| "-".to_owned())
}

fn best_quantity(levels: &[FeedBookLevel]) -> String {
    levels
        .first()
        .map(|level| format_quantity(level.quantity()))
        .unwrap_or_else(|| "-".to_owned())
}

fn optional_display<T: std::fmt::Display>(value: Option<T>) -> String {
    value
        .map(|value| value.to_string())
        .unwrap_or_else(|| "-".to_owned())
}

fn optional_quantity(value: Option<f64>) -> String {
    value.map(format_quantity).unwrap_or_else(|| "-".to_owned())
}

fn optional_side(value: Option<Side>) -> String {
    value
        .map(|side| side_label(side).to_owned())
        .unwrap_or_else(|| "-".to_owned())
}

fn print_feed_book(feed: &Feed) {
    println!("book instrument={} top_{}:", feed.instrument(), BOOK_DEPTH);
    let asks = feed
        .sell_book()
        .levels()
        .iter()
        .take(BOOK_DEPTH)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>();
    let bids = feed
        .buy_book()
        .levels()
        .iter()
        .take(BOOK_DEPTH)
        .collect::<Vec<_>>();
    print_feed_side("asks", asks, false);
    print_feed_side("bids", bids, true);
}

fn print_feed_side(label: &str, displayed_levels: Vec<&FeedBookLevel>, innermost_first: bool) {
    println!("  {label}:");
    for (display_idx, level) in displayed_levels.iter().enumerate() {
        let level_idx = level_index(display_idx, displayed_levels.len(), innermost_first);
        println!("{}", feed_book_level_to_string(level_idx, level));
    }
}

fn feed_book_level_to_string(level_idx: usize, level: &FeedBookLevel) -> String {
    let line = format!(
        "    {:>index_width$} price={} total={}",
        level_idx,
        format_quantity(level.price),
        format_total(level.quantity()),
        index_width = LEVEL_INDEX_WIDTH
    );
    if is_level_granularity(level) {
        line
    } else {
        format!("{line} orders=[{}]", order_details(level))
    }
}

fn is_level_granularity(level: &FeedBookLevel) -> bool {
    level.orders.iter().all(|order| match &order.order_id {
        Some(order_id) => is_synthetic_level_order_id(order_id.as_str()),
        None => true,
    })
}

fn is_synthetic_level_order_id(order_id: &str) -> bool {
    matches!(
        order_id.split_once(':').map(|(prefix, _)| prefix),
        Some("binance-level" | "bybit-level" | "coinbase-level" | "lighter-level" | "okx-level")
    )
}

fn order_details(level: &FeedBookLevel) -> String {
    level
        .orders
        .iter()
        .map(|order| match &order.order_id {
            Some(order_id) => format!("{}:{}", order_id, format_quantity(order.quantity)),
            None => format!("aggregate:{}", format_quantity(order.quantity)),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn format_total(value: f64) -> String {
    let value = display_zero(value);
    format!("{value:>width$.6}", width = TOTAL_WIDTH)
}

fn format_quantity(value: f64) -> String {
    let value = display_zero(value);
    format!("{value:.6}")
}

fn display_zero(value: f64) -> f64 {
    if value.abs() < 0.0000005 { 0.0 } else { value }
}

fn level_index(display_idx: usize, displayed_len: usize, innermost_first: bool) -> usize {
    if innermost_first {
        display_idx
    } else {
        displayed_len.saturating_sub(display_idx + 1)
    }
}

fn required_arg<I>(args: &mut I, flag: &str) -> Result<String>
where
    I: Iterator<Item = String>,
{
    args.next()
        .ok_or_else(|| anyhow!("{flag} requires a value"))
}

fn parse_time(value: &str) -> Result<NaiveTime> {
    let normalized = value.trim_end_matches('Z');
    NaiveTime::parse_from_str(normalized, "%H:%M:%S%.f")
        .or_else(|_| NaiveTime::parse_from_str(normalized, "%H:%M"))
        .with_context(|| format!("invalid time {value}; expected HH:MM or HH:MM:SS[.frac] UTC"))
}

fn timestamp_ns(date: NaiveDate, time: NaiveTime) -> Result<i64> {
    let dt = Utc.from_utc_datetime(&date.and_time(time));
    dt.timestamp_nanos_opt()
        .ok_or_else(|| anyhow!("timestamp out of range for {date} {time} UTC"))
}

fn timestamp_u64(timestamp_ns: i64) -> Result<Timestamp> {
    Timestamp::try_from(timestamp_ns).context("market-data timestamp must be non-negative")
}

fn format_timestamp(timestamp_ns: Timestamp) -> String {
    DateTime::<Utc>::from_timestamp_nanos(timestamp_ns as i64)
        .to_rfc3339_opts(SecondsFormat::Nanos, true)
}

fn format_timestamp_pair(timestamp_ns: Timestamp) -> String {
    format!("{timestamp_ns} [{}]", format_timestamp(timestamp_ns))
}

fn side_label(side: Side) -> &'static str {
    match side {
        Side::Buy => "Buy",
        Side::Sell => "Sell",
    }
}

fn env_var_any(keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| env::var(key).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use algo_mm_feed::{BookOrder, BookUpdate, FeedBookLevel, OrderBookUpdate, TradeUpdate};
    use algo_mm_strategy::PerplSourceEventType;

    fn parse_args(extra: &[&str]) -> Args {
        let mut args = vec![
            "--instrument",
            "KURU.MONUSDC",
            "--date",
            "2026-05-26",
            "--start-time",
            "00:00:00",
            "--stop-time",
            "00:01:00",
        ];
        args.extend_from_slice(extra);
        Args::parse(args.into_iter().map(str::to_owned)).unwrap()
    }

    #[test]
    fn args_default_event_type_filter_prints_all() {
        let args = parse_args(&[]);

        assert_eq!(args.event_filter, EventTypeFilter::all());
    }

    #[test]
    fn args_accept_repeated_and_comma_separated_event_type_filters() {
        let args = parse_args(&["--type", "trade,bbo", "--type", "bbo_price"]);

        assert_eq!(
            args.event_filter,
            EventTypeFilter {
                all: false,
                trade: true,
                bbo_quantity: true,
                bbo_price: true,
            }
        );
    }

    #[test]
    fn args_reject_feed_book() {
        let mut args = vec![
            "--instrument",
            "KURU.MONUSDC",
            "--date",
            "2026-05-26",
            "--start-time",
            "00:00:00",
            "--stop-time",
            "00:01:00",
            "--feed-book",
        ];

        let error = Args::parse(args.drain(..).map(str::to_owned)).unwrap_err();

        assert!(error.to_string().contains("unknown argument --feed-book"));
    }

    #[test]
    fn event_type_match_detects_bbo_price_and_quantity_changes() {
        let before = FeedBbo {
            bid: Some((1.0, 2.0)),
            ask: Some((3.0, 4.0)),
        };
        let quantity_change = FeedBbo {
            bid: Some((1.0, 5.0)),
            ask: Some((3.0, 4.0)),
        };
        let price_change = FeedBbo {
            bid: Some((1.1, 5.0)),
            ask: Some((3.0, 4.0)),
        };

        assert_eq!(
            EventTypeMatch::from_update(false, &before, &quantity_change),
            EventTypeMatch {
                trade: false,
                bbo_quantity: true,
                bbo_price: false,
            }
        );
        assert_eq!(
            EventTypeMatch::from_update(false, &before, &price_change),
            EventTypeMatch {
                trade: false,
                bbo_quantity: true,
                bbo_price: true,
            }
        );
    }

    #[test]
    fn packet_boundary_to_string_formats_packet_metadata() {
        let text = packet_boundary_to_string(0, 1_782_068_416_994_000_000, 15);
        let packet_line = text.lines().next().unwrap();
        let transaction_hash_line = format!(
            "  {:<FIELD_NAME_WIDTH$} {}",
            "transaction_hash:",
            "0x2e75255beb05ed2bbbf1b4cdc03d7b7bbb66c35553c7cca6ecb9341e8919a0f9"
        );

        assert!(packet_line.contains("packet 0"));
        assert_eq!(packet_line.len(), transaction_hash_line.len());
        assert!(text.contains("timestamp:"));
        assert!(text.contains("1782068416994000000 [2026-06-21T19:00:16.994000000Z]"));
        assert!(!text.contains("timestamp_ns:"));
        assert!(!text.contains("timestamp_utc:"));
        assert!(text.contains("updates:"));
        assert!(text.contains("15"));
    }

    #[test]
    fn update_to_string_formats_book_update_attrs() {
        let update =
            MarketDataUpdate::book_update("EX.A", BookUpdate::new(1, Side::Buy, 10.0, 2.0, 3.0));

        let text = update_to_string(&update);

        assert!(text.contains("update_type:"));
        assert!(text.contains("LevelUpdate"));
        assert!(text.contains("instrument:"));
        assert!(text.contains("EX.A"));
        assert!(text.contains("timestamp:"));
        assert!(text.contains("1 [1970-01-01T00:00:00.000000001Z]"));
        assert!(!text.contains("timestamp_ns:"));
        assert!(!text.contains("timestamp_utc:"));
        assert!(!text.contains("source_exchange:"));
        assert!(!text.contains("order_id:"));
        assert!(!text.contains("order_qty_after:"));
    }

    #[test]
    fn update_to_string_formats_order_book_update_attrs() {
        let update = MarketDataUpdate::perpl_order_update(
            "PERPL.A",
            PerplSourceEventType::OrderChanged,
            OrderBookUpdate::new(
                BookUpdate::new(1, Side::Buy, 10.0, 2.0, 3.0),
                "order-1",
                3.0,
            ),
        );

        let text = update_to_string(&update);

        assert!(text.contains("order_id:"));
        assert!(text.contains("order-1"));
        assert!(text.contains("order_qty_after:"));
        assert!(text.contains("3.000000"));
    }

    #[test]
    fn update_to_string_formats_trade_update_attrs() {
        let update =
            MarketDataUpdate::trade_update("EX.A", TradeUpdate::new(1, Side::Sell, 10.0, 1.5));

        let text = update_to_string(&update);

        assert!(text.contains("TradeUpdate"));
        assert!(text.contains("side:"));
        assert!(text.contains("Sell"));
        assert!(text.contains("size:"));
        assert!(text.contains("1.500000"));
    }

    #[test]
    fn update_to_string_formats_book_snapshot_attrs() {
        let update = MarketDataUpdate::book_snapshot(BookSnapshot::new(
            1,
            "EX.A",
            vec![FeedBookLevel::aggregate(10.0, 2.0)],
            vec![FeedBookLevel::aggregate(11.0, 3.0)],
        ));

        let text = update_to_string(&update);

        assert!(text.contains("BookSnapshot"));
        assert!(text.contains("bid_levels:"));
        assert!(text.contains("best_bid_price:"));
        assert!(text.contains("10.000000"));
    }

    #[test]
    fn feed_book_level_to_string_omits_synthetic_level_orders() {
        let aggregate = FeedBookLevel::aggregate(10.0, 2.0);
        let synthetic = FeedBookLevel::new(
            10.0,
            vec![BookOrder::new("binance-level:10.000000000000", 2.0)],
        );
        let lighter_synthetic = FeedBookLevel::new(
            10.0,
            vec![BookOrder::new("lighter-level:10.000000000000", 2.0)],
        );

        assert!(!feed_book_level_to_string(0, &aggregate).contains("orders=["));
        assert!(!feed_book_level_to_string(0, &synthetic).contains("orders=["));
        assert!(!feed_book_level_to_string(0, &lighter_synthetic).contains("orders=["));
    }

    #[test]
    fn feed_book_level_to_string_includes_real_order_ids() {
        let level = FeedBookLevel::new(10.0, vec![BookOrder::new("61722943", 2.0)]);

        let text = feed_book_level_to_string(0, &level);

        assert!(text.contains("orders=[61722943:2.000000]"));
    }
}
