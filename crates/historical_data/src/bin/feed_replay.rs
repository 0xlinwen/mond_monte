use algo_mm_core::{InstrumentId, Side, Timestamp};
use algo_mm_feed::{BlockchainAttrs, BookOrder, BookUpdate, Feed, FeedBookLevel};
use anyhow::{Context, Result, anyhow, bail};
use apache_avro::{Reader, types::Value as AvroValue};
use chrono::{DateTime, Datelike, NaiveDate, NaiveTime, SecondsFormat, TimeZone, Utc};
use num_bigint::BigInt;
use num_traits::ToPrimitive;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    env,
    fs::File,
    path::{Path, PathBuf},
};

const THREE_HOURS_NS: i64 = 3 * 60 * 60 * 1_000_000_000;
const BOOK_DEPTH: usize = 10;
const LEVEL_INDEX_WIDTH: usize = 2;
const TOTAL_WIDTH: usize = 15;
const FIELD_NAME_WIDTH: usize = 24;

fn main() -> Result<()> {
    dotenvy::dotenv().ok();
    let args = Args::parse(env::args().skip(1))?;
    match instrument_exchange(&args.instrument)? {
        "KURU" => KuruBookReplay::new(args)?.run(),
        "HYPERLIQUID" => HyperliquidFeedReplay::new(args)?.run(),
        "COINBASE" => CoinbaseFeedReplay::new(args)?.run(),
        other => bail!("feed_replay does not support exchange {other}"),
    }
}

#[derive(Debug)]
struct Args {
    instrument: String,
    date: NaiveDate,
    start_time: NaiveTime,
    stop_time: NaiveTime,
    event_filter: EventTypeFilter,
    print_feed_book: bool,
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
        let mut print_feed_book = false;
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
                "--feed-book" => {
                    print_feed_book = true;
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
            print_feed_book,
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
        "usage: feed_replay --instrument KURU.MONUSDC|HYPERLIQUID.MON|COINBASE.MONUSD --date YYYY-MM-DD --start-time HH:MM[:SS[.frac]] --stop-time HH:MM[:SS[.frac]] [--type trade|trades|bbo|bbo_quantity|bbo_price|all]... [--feed-book] [--market-data-root PATH] [--market-data-config PATH]"
    );
    eprintln!();
    eprintln!("book output:");
    eprintln!("  Kuru books print order-granularity quantities at each price level.");
    eprintln!("  Hyperliquid books print aggregate L2 size and num_orders at each price level.");
    eprintln!("  Coinbase books print aggregate L2 size at each price level.");
    eprintln!(
        "  --feed-book also prints the book held by an algo-mm Feed after applying the same update."
    );
    eprintln!();
    eprintln!("event type filters:");
    eprintln!("  --type can be repeated, and each value may be comma-separated.");
    eprintln!("  If no --type is provided, feed_replay prints all events.");
    eprintln!("  If multiple filters are provided, an update is printed if it matches any filter.");
    eprintln!("  trade, trades     print trade events.");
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

#[derive(Clone, Copy, Debug, Default)]
struct EventTypeMatch {
    trade: bool,
    bbo_quantity: bool,
    bbo_price: bool,
}

fn required_arg<I>(args: &mut I, flag: &str) -> Result<String>
where
    I: Iterator<Item = String>,
{
    args.next()
        .ok_or_else(|| anyhow!("{flag} requires a value"))
}

fn instrument_exchange(instrument: &str) -> Result<&str> {
    instrument
        .split_once('.')
        .map(|(exchange, _)| exchange)
        .ok_or_else(|| anyhow!("instrument must have exchange prefix: {instrument}"))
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

struct KuruBookReplay {
    args: Args,
    market: KuruMarketConfig,
    start_ns: i64,
    stop_ns: i64,
}

impl KuruBookReplay {
    fn new(args: Args) -> Result<Self> {
        let (start_ns, stop_ns) = args.start_stop_ns()?;
        let config = KuruMarketDataConfigFile::load(args.market_data_config.clone())?;
        let market = config.market_for_instrument(&args.instrument)?;
        Ok(Self {
            args,
            market,
            start_ns,
            stop_ns,
        })
    }

    fn run(&self) -> Result<()> {
        let seed_start_ns = self.start_ns.saturating_sub(THREE_HOURS_NS);
        let seed_snapshot = self.latest_snapshot(seed_start_ns, self.start_ns)?;
        let incremental_start_ns = seed_snapshot
            .as_ref()
            .map(|snapshot| snapshot.timestamp_ns)
            .unwrap_or(seed_start_ns);

        let mut book = KuruBookState::default();
        let mut feed_book = self
            .args
            .print_feed_book
            .then(|| Feed::new(self.args.instrument.clone()));
        if let Some(snapshot) = seed_snapshot {
            if let Some(feed) = feed_book.as_mut() {
                *feed = feed_from_kuru_orders(&self.args.instrument, &snapshot.orders);
            }
            book.seed(snapshot.orders);
            println!(
                "seed_snapshot timestamp_ns={} timestamp_utc={} orders={}",
                snapshot.timestamp_ns,
                format_timestamp(snapshot.timestamp_ns),
                book.orders.len()
            );
        } else {
            println!("seed_snapshot none");
        }
        println!(
            "replay instrument={} market={} start={} stop={}",
            self.args.instrument,
            self.market.address,
            format_timestamp(self.start_ns),
            format_timestamp(self.stop_ns)
        );

        let mut event_index = 0usize;
        self.read_incrementals(incremental_start_ns, self.stop_ns, |event| {
            let before_bbo = book.bbo();
            let feed_update = if feed_book.is_some() {
                kuru_feed_book_update(event, &book)?
            } else {
                None
            };
            let warning = book.apply_event(event);
            if let (Some(feed), Some(update)) = (feed_book.as_mut(), feed_update) {
                feed.apply_book_update(&update);
            }
            let event_type_match = EventTypeMatch::from_event(event, &before_bbo, &book.bbo());
            let should_print =
                event.timestamp_ns >= self.start_ns && event.timestamp_ns < self.stop_ns;
            if should_print && self.args.event_filter.matches(event_type_match) {
                event_index += 1;
                print_kuru_event(
                    event_index,
                    event,
                    warning.as_deref(),
                    &book,
                    feed_book.as_ref(),
                );
            }
            Ok(())
        })?;
        Ok(())
    }

    fn latest_snapshot(&self, start_ns: i64, target_ns: i64) -> Result<Option<KuruSnapshotEvent>> {
        let mut window_start_ns = floor_to_window_start(start_ns);
        let target_window_start_ns = floor_to_window_start(target_ns);
        let mut latest = None;
        while window_start_ns <= target_window_start_ns {
            let path = market_data_file_path(
                &self.args.market_data_root,
                "snapshot",
                &self.market.address,
                window_start_ns,
            );
            if path.exists() {
                read_latest_snapshot_file(&path, start_ns, target_ns, &mut latest)?;
            }
            window_start_ns += THREE_HOURS_NS;
        }
        Ok(latest)
    }

    fn read_incrementals<F>(&self, start_ns: i64, end_ns: i64, mut on_event: F) -> Result<()>
    where
        F: FnMut(&KuruIncrementalEvent) -> Result<()>,
    {
        let mut window_start_ns = floor_to_window_start(start_ns);
        while window_start_ns < end_ns {
            let path = market_data_file_path(
                &self.args.market_data_root,
                "incremental",
                &self.market.address,
                window_start_ns,
            );
            if path.exists() {
                read_incremental_file(&path, start_ns, end_ns, &mut on_event)?;
            }
            window_start_ns += THREE_HOURS_NS;
        }
        Ok(())
    }
}

#[derive(Default, Deserialize)]
struct KuruMarketDataConfigFile {
    #[serde(default)]
    markets: Vec<KuruMarketDataConfigMarket>,
}

impl KuruMarketDataConfigFile {
    fn load(path: Option<PathBuf>) -> Result<Self> {
        let path = path
            .or_else(|| env_var_any(&["MARKET_DATA_CONFIG", "KURU_MARKET_DATA_CONFIG"]).map(PathBuf::from))
            .context(
                "MARKET_DATA_CONFIG or --market-data-config is required to map instruments to Kuru market files",
            )?;
        let raw = std::fs::read_to_string(&path)
            .with_context(|| format!("failed to read config {}", path.display()))?;
        serde_json::from_str(&raw)
            .with_context(|| format!("failed to parse config {}", path.display()))
    }

    fn market_for_instrument(&self, instrument: &str) -> Result<KuruMarketConfig> {
        for market in &self.markets {
            if market.instrument() == instrument {
                return Ok(KuruMarketConfig {
                    address: normalize_address(&market.address)?,
                });
            }
        }
        Err(anyhow!(
            "no Kuru market configured for instrument {instrument}"
        ))
    }
}

#[derive(Deserialize)]
struct KuruMarketDataConfigMarket {
    symbol: String,
    address: String,
}

struct KuruMarketConfig {
    address: String,
}

impl KuruMarketDataConfigMarket {
    fn instrument(&self) -> String {
        format!("KURU.{}", self.symbol.replace('/', "").to_ascii_uppercase())
    }
}

#[derive(Clone, Debug)]
struct KuruSnapshotEvent {
    timestamp_ns: i64,
    orders: Vec<KuruRestingOrder>,
}

#[derive(Clone, Debug)]
struct KuruIncrementalEvent {
    event_type: String,
    block_number: i64,
    transaction_index: i64,
    log_index: i64,
    timestamp_ns: i64,
    transaction_hash: String,
    action: KuruAction,
}

#[derive(Clone, Debug)]
enum KuruAction {
    OrderCreated {
        order_id: i64,
        owner: String,
        side: Side,
        price_raw: String,
        price: f64,
        size_raw: String,
        size: f64,
    },
    OrderCanceled {
        order_id: i64,
        owner: String,
        side: Side,
        price_raw: String,
        price: f64,
        size_raw: String,
        size: f64,
    },
    Trade {
        order_id: i64,
        side: Side,
        maker: String,
        taker: String,
        price_raw: String,
        price: f64,
        filled_size_raw: String,
        filled_size: f64,
        remaining_size_raw: String,
        remaining_size: f64,
        notional: f64,
    },
}

impl EventTypeMatch {
    fn from_event(event: &KuruIncrementalEvent, before_bbo: &KuruBbo, after_bbo: &KuruBbo) -> Self {
        Self {
            trade: matches!(&event.action, KuruAction::Trade { .. }),
            bbo_quantity: before_bbo != after_bbo,
            bbo_price: !before_bbo.same_prices(after_bbo),
        }
    }
}

#[derive(Clone, Debug)]
struct KuruRestingOrder {
    order_id: i64,
    side: Side,
    price: f64,
    size: f64,
}

#[derive(Clone, Debug, PartialEq)]
struct KuruBbo {
    bid: Option<(f64, f64)>,
    ask: Option<(f64, f64)>,
}

impl KuruBbo {
    fn same_prices(&self, other: &Self) -> bool {
        self.bid.map(|(price, _)| price) == other.bid.map(|(price, _)| price)
            && self.ask.map(|(price, _)| price) == other.ask.map(|(price, _)| price)
    }
}

#[derive(Default)]
struct KuruBookState {
    orders: BTreeMap<i64, KuruRestingOrder>,
}

impl KuruBookState {
    fn seed(&mut self, orders: Vec<KuruRestingOrder>) {
        self.orders = orders
            .into_iter()
            .map(|order| (order.order_id, order))
            .collect();
    }

    fn bbo(&self) -> KuruBbo {
        KuruBbo {
            bid: self.best_level(Side::Buy),
            ask: self.best_level(Side::Sell),
        }
    }

    fn best_level(&self, side: Side) -> Option<(f64, f64)> {
        let mut best_price = None;
        let mut total = 0.0;
        for order in self.orders.values().filter(|order| order.side == side) {
            match best_price {
                None => {
                    best_price = Some(order.price);
                    total = order.size;
                }
                Some(price) if better_price(side, order.price, price) => {
                    best_price = Some(order.price);
                    total = order.size;
                }
                Some(price) if order.price == price => total += order.size,
                Some(_) => {}
            }
        }
        best_price.map(|price| (price, total))
    }

    fn quantity_at(&self, side: Side, price: f64) -> f64 {
        self.orders
            .values()
            .filter(|order| order.side == side && order.price == price)
            .map(|order| order.size)
            .sum()
    }

    fn apply_event(&mut self, event: &KuruIncrementalEvent) -> Option<String> {
        match &event.action {
            KuruAction::OrderCreated {
                order_id,
                side,
                price,
                size,
                ..
            } => {
                self.orders.insert(
                    *order_id,
                    KuruRestingOrder {
                        order_id: *order_id,
                        side: *side,
                        price: *price,
                        size: *size,
                    },
                );
                None
            }
            KuruAction::OrderCanceled { order_id, .. } => self
                .orders
                .remove(order_id)
                .is_none()
                .then(|| format!("cancel referenced unknown order_id={order_id}")),
            KuruAction::Trade {
                order_id,
                side,
                price,
                remaining_size,
                ..
            } => {
                if *remaining_size > 0.0 {
                    self.orders.insert(
                        *order_id,
                        KuruRestingOrder {
                            order_id: *order_id,
                            side: *side,
                            price: *price,
                            size: *remaining_size,
                        },
                    );
                    None
                } else {
                    self.orders
                        .remove(order_id)
                        .is_none()
                        .then(|| format!("trade removed unknown order_id={order_id}"))
                }
            }
        }
    }

    fn levels(&self, side: Side) -> Vec<BookLevelView<'_>> {
        let mut levels: Vec<BookLevelView<'_>> = Vec::new();
        for order in self.orders.values().filter(|order| order.side == side) {
            if let Some(level) = levels.iter_mut().find(|level| level.price == order.price) {
                level.orders.push(order);
            } else {
                levels.push(BookLevelView {
                    price: order.price,
                    orders: vec![order],
                });
            }
        }
        match side {
            Side::Buy => levels.sort_by(|left, right| {
                right
                    .price
                    .partial_cmp(&left.price)
                    .unwrap_or(std::cmp::Ordering::Equal)
            }),
            Side::Sell => levels.sort_by(|left, right| {
                left.price
                    .partial_cmp(&right.price)
                    .unwrap_or(std::cmp::Ordering::Equal)
            }),
        }
        for level in &mut levels {
            level.orders.sort_by_key(|order| order.order_id);
        }
        levels
    }
}

struct BookLevelView<'a> {
    price: f64,
    orders: Vec<&'a KuruRestingOrder>,
}

fn feed_from_kuru_orders(instrument: &str, orders: &[KuruRestingOrder]) -> Feed {
    let mut bids: Vec<FeedBookLevel> = Vec::new();
    let mut asks: Vec<FeedBookLevel> = Vec::new();
    for order in orders {
        let levels = match order.side {
            Side::Buy => &mut bids,
            Side::Sell => &mut asks,
        };
        if let Some(level) = levels.iter_mut().find(|level| level.price == order.price) {
            level
                .orders
                .push(BookOrder::new(order.order_id.to_string(), order.size));
        } else {
            levels.push(FeedBookLevel::new(
                order.price,
                vec![BookOrder::new(order.order_id.to_string(), order.size)],
            ));
        }
    }
    Feed::from_levels(InstrumentId::from(instrument), bids, asks)
}

fn kuru_feed_book_update(
    event: &KuruIncrementalEvent,
    book: &KuruBookState,
) -> Result<Option<BookUpdate>> {
    let timestamp = timestamp_u64(event.timestamp_ns)?;
    let attrs = blockchain_attrs_from_event(event)?;
    match &event.action {
        KuruAction::OrderCreated {
            order_id,
            side,
            price,
            size,
            ..
        } => Ok(Some(kuru_book_update_with_attrs(
            timestamp,
            *side,
            *price,
            book.quantity_at(*side, *price),
            quantity_after_order_update(book, *order_id, *side, *price, *size),
            Some(*order_id),
            Some(*size),
            previous_order_location(book.orders.get(order_id), *side, *price),
            attrs,
        ))),
        KuruAction::OrderCanceled { order_id, .. } => {
            let Some(order) = book.orders.get(order_id) else {
                return Ok(None);
            };
            let qty_before = book.quantity_at(order.side, order.price);
            Ok(Some(kuru_book_update_with_attrs(
                timestamp,
                order.side,
                order.price,
                qty_before,
                (qty_before - order.size).max(0.0),
                Some(*order_id),
                Some(0.0),
                None,
                attrs,
            )))
        }
        KuruAction::Trade {
            order_id,
            side,
            price,
            remaining_size,
            ..
        } => Ok(Some(kuru_book_update_with_attrs(
            timestamp,
            *side,
            *price,
            book.quantity_at(*side, *price),
            quantity_after_order_update(book, *order_id, *side, *price, *remaining_size),
            Some(*order_id),
            Some(*remaining_size),
            previous_order_location(book.orders.get(order_id), *side, *price),
            attrs,
        ))),
    }
}

fn quantity_after_order_update(
    book: &KuruBookState,
    order_id: i64,
    side: Side,
    price: f64,
    order_qty_after: f64,
) -> f64 {
    let previous = book.orders.get(&order_id);
    let mut total = book.quantity_at(side, price);
    if let Some(previous) = previous {
        if previous.side == side && previous.price == price {
            total -= previous.size;
        }
    }
    (total + order_qty_after.max(0.0)).max(0.0)
}

fn previous_order_location(
    previous: Option<&KuruRestingOrder>,
    next_side: Side,
    next_price: f64,
) -> Option<(Side, f64)> {
    previous.and_then(|order| {
        (order.side != next_side || order.price != next_price).then_some((order.side, order.price))
    })
}

fn kuru_book_update_with_attrs(
    timestamp: Timestamp,
    side: Side,
    price: f64,
    qty_before: f64,
    qty_after: f64,
    order_id: Option<i64>,
    order_qty_after: Option<f64>,
    previous_order_location: Option<(Side, f64)>,
    attrs: BlockchainAttrs,
) -> BookUpdate {
    let mut update = BookUpdate::new(timestamp, side, price, qty_before, qty_after);
    if let (Some(order_id), Some(order_qty_after)) = (order_id, order_qty_after) {
        update = update.with_order_quantity(order_id.to_string(), order_qty_after);
    }
    if let Some((previous_side, previous_price)) = previous_order_location {
        update = update.with_previous_order_location(previous_side, previous_price);
    }
    update.with_blockchain_attrs(attrs)
}

fn blockchain_attrs_from_event(event: &KuruIncrementalEvent) -> Result<BlockchainAttrs> {
    Ok(BlockchainAttrs::new(
        u64::try_from(event.block_number).context("blockNumber must be non-negative")?,
        u64::try_from(event.transaction_index).context("transactionIndex must be non-negative")?,
        u64::try_from(event.log_index).context("logIndex must be non-negative")?,
    ))
}

struct HyperliquidFeedReplay {
    args: Args,
    market: HyperliquidMarketConfig,
    start_ns: i64,
    stop_ns: i64,
}

impl HyperliquidFeedReplay {
    fn new(args: Args) -> Result<Self> {
        let (start_ns, stop_ns) = args.start_stop_ns()?;
        let config = HyperliquidMarketDataConfigFile::load(args.market_data_config.clone())?;
        let market = config.market_for_instrument(&args.instrument)?;
        Ok(Self {
            args,
            market,
            start_ns,
            stop_ns,
        })
    }

    fn run(&self) -> Result<()> {
        let replay_start_ns = self.start_ns.saturating_sub(THREE_HOURS_NS);
        let mut book = HyperliquidBookState::default();
        let mut feed_book = self
            .args
            .print_feed_book
            .then(|| Feed::new(self.args.instrument.clone()));
        println!(
            "replay instrument={} market={} start={} stop={}",
            self.args.instrument,
            self.market.coin,
            format_timestamp(self.start_ns),
            format_timestamp(self.stop_ns)
        );

        let mut event_index = 0usize;
        self.read_events(replay_start_ns, self.stop_ns, |event| {
            let before_bbo = book.bbo();
            book.apply_event(event);
            if let Some(feed) = feed_book.as_mut() {
                apply_hyperliquid_feed_event(feed, event)?;
            }
            let event_type_match =
                EventTypeMatch::from_hyperliquid_event(event, &before_bbo, &book.bbo());
            let should_print =
                event.timestamp_ns >= self.start_ns && event.timestamp_ns < self.stop_ns;
            if should_print && self.args.event_filter.matches(event_type_match) {
                event_index += 1;
                print_hyperliquid_event(event_index, event, &book, feed_book.as_ref());
            }
            Ok(())
        })?;
        Ok(())
    }

    fn read_events<F>(&self, start_ns: i64, end_ns: i64, mut on_event: F) -> Result<()>
    where
        F: FnMut(&HyperliquidMarketEvent) -> Result<()>,
    {
        let mut window_start_ns = floor_to_window_start(start_ns);
        while window_start_ns < end_ns {
            let path = hyperliquid_event_file_path(
                &self.args.market_data_root,
                &self.market.coin,
                window_start_ns,
            );
            if path.exists() {
                read_hyperliquid_event_file(&path, start_ns, end_ns, &mut on_event)?;
            }
            window_start_ns += THREE_HOURS_NS;
        }
        Ok(())
    }
}

#[derive(Default, Deserialize)]
struct HyperliquidMarketDataConfigFile {
    #[serde(default)]
    markets: Vec<HyperliquidMarketDataConfigMarket>,
}

impl HyperliquidMarketDataConfigFile {
    fn load(path: Option<PathBuf>) -> Result<Self> {
        let path = path.or_else(|| {
            env_var_any(&["HYPERLIQUID_MARKET_DATA_CONFIG", "MARKET_DATA_CONFIG"])
                .map(PathBuf::from)
        });
        let Some(path) = path else {
            return Ok(Self {
                markets: vec![HyperliquidMarketDataConfigMarket {
                    coin: Some("MON".to_owned()),
                    symbol: Some("MON".to_owned()),
                }],
            });
        };
        let raw = std::fs::read_to_string(&path)
            .with_context(|| format!("failed to read config {}", path.display()))?;
        serde_json::from_str(&raw)
            .with_context(|| format!("failed to parse config {}", path.display()))
    }

    fn market_for_instrument(&self, instrument: &str) -> Result<HyperliquidMarketConfig> {
        for market in &self.markets {
            let Some(coin) = market.coin.as_deref() else {
                continue;
            };
            let symbol = market.symbol.as_deref().unwrap_or(coin);
            let market_config = HyperliquidMarketConfig {
                coin: normalize_hyperliquid_coin(coin),
                symbol: normalize_hyperliquid_symbol(symbol),
            };
            if market_config.instrument() == instrument {
                return Ok(market_config);
            }
        }

        let (_, symbol) = instrument
            .split_once('.')
            .ok_or_else(|| anyhow!("instrument must have exchange prefix: {instrument}"))?;
        Ok(HyperliquidMarketConfig {
            coin: normalize_hyperliquid_coin(symbol),
            symbol: normalize_hyperliquid_symbol(symbol),
        })
    }
}

#[derive(Deserialize)]
struct HyperliquidMarketDataConfigMarket {
    #[serde(default)]
    coin: Option<String>,
    #[serde(default)]
    symbol: Option<String>,
}

#[derive(Clone)]
struct HyperliquidMarketConfig {
    coin: String,
    symbol: String,
}

impl HyperliquidMarketConfig {
    fn instrument(&self) -> String {
        format!("HYPERLIQUID.{}", self.symbol)
    }
}

#[derive(Clone, Debug)]
struct HyperliquidMarketEvent {
    event_type: String,
    sequence_number: i64,
    timestamp_ns: i64,
    received_timestamp_ns: i64,
    payload: HyperliquidPayload,
}

#[derive(Clone, Debug)]
enum HyperliquidPayload {
    L2Book {
        bids: Vec<HyperliquidLevel>,
        asks: Vec<HyperliquidLevel>,
    },
    Bbo {
        bid: Option<HyperliquidLevel>,
        ask: Option<HyperliquidLevel>,
    },
    Trade {
        side: Side,
        price: f64,
        size: f64,
        hash: String,
        trade_id: String,
        users: Vec<String>,
    },
}

#[derive(Clone, Debug, PartialEq)]
struct HyperliquidLevel {
    price: f64,
    size: f64,
    num_orders: i64,
}

#[derive(Clone, Debug, PartialEq)]
struct HyperliquidBbo {
    bid: Option<(f64, f64)>,
    ask: Option<(f64, f64)>,
}

impl HyperliquidBbo {
    fn same_prices(&self, other: &Self) -> bool {
        self.bid.map(|(price, _)| price) == other.bid.map(|(price, _)| price)
            && self.ask.map(|(price, _)| price) == other.ask.map(|(price, _)| price)
    }
}

impl EventTypeMatch {
    fn from_hyperliquid_event(
        event: &HyperliquidMarketEvent,
        before_bbo: &HyperliquidBbo,
        after_bbo: &HyperliquidBbo,
    ) -> Self {
        Self {
            trade: matches!(&event.payload, HyperliquidPayload::Trade { .. }),
            bbo_quantity: before_bbo != after_bbo,
            bbo_price: !before_bbo.same_prices(after_bbo),
        }
    }
}

#[derive(Default)]
struct HyperliquidBookState {
    bids: Vec<HyperliquidLevel>,
    asks: Vec<HyperliquidLevel>,
}

impl HyperliquidBookState {
    fn bbo(&self) -> HyperliquidBbo {
        HyperliquidBbo {
            bid: self.bids.first().map(|level| (level.price, level.size)),
            ask: self.asks.first().map(|level| (level.price, level.size)),
        }
    }

    fn apply_event(&mut self, event: &HyperliquidMarketEvent) {
        match &event.payload {
            HyperliquidPayload::L2Book { bids, asks } => {
                self.bids = bids.clone();
                self.asks = asks.clone();
                self.sort();
            }
            HyperliquidPayload::Bbo { bid, ask } => {
                self.apply_bbo_level(Side::Buy, bid.clone());
                self.apply_bbo_level(Side::Sell, ask.clone());
            }
            HyperliquidPayload::Trade { .. } => {}
        }
    }

    fn apply_bbo_level(&mut self, side: Side, level: Option<HyperliquidLevel>) {
        let Some(level) = level else {
            self.clear_side(side);
            return;
        };

        self.remove_levels_better_than(side, level.price);
        self.set_level(side, level);
    }

    fn clear_side(&mut self, side: Side) {
        match side {
            Side::Buy => self.bids.clear(),
            Side::Sell => self.asks.clear(),
        }
    }

    fn remove_levels_better_than(&mut self, side: Side, price: f64) {
        let levels = match side {
            Side::Buy => &mut self.bids,
            Side::Sell => &mut self.asks,
        };
        levels.retain(|level| !better_price(side, level.price, price));
    }

    fn set_level(&mut self, side: Side, level: HyperliquidLevel) {
        let levels = match side {
            Side::Buy => &mut self.bids,
            Side::Sell => &mut self.asks,
        };
        if level.size <= 0.0 {
            levels.retain(|existing| existing.price != level.price);
        } else if let Some(existing) = levels
            .iter_mut()
            .find(|existing| existing.price == level.price)
        {
            *existing = level;
        } else {
            levels.push(level);
        }
        self.sort();
    }

    fn displayed_levels(&self, side: Side) -> Vec<&HyperliquidLevel> {
        match side {
            Side::Buy => self.bids.iter().take(BOOK_DEPTH).collect(),
            Side::Sell => self.asks.iter().take(BOOK_DEPTH).rev().collect(),
        }
    }

    fn sort(&mut self) {
        self.bids.sort_by(|left, right| {
            right
                .price
                .partial_cmp(&left.price)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        self.asks.sort_by(|left, right| {
            left.price
                .partial_cmp(&right.price)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    }
}

fn apply_hyperliquid_feed_event(feed: &mut Feed, event: &HyperliquidMarketEvent) -> Result<()> {
    match &event.payload {
        HyperliquidPayload::L2Book { bids, asks } => {
            replace_feed(
                feed,
                hyperliquid_feed_levels(bids),
                hyperliquid_feed_levels(asks),
            );
        }
        HyperliquidPayload::Bbo { bid, ask } => {
            apply_hyperliquid_feed_bbo_level(feed, Side::Buy, bid.as_ref());
            apply_hyperliquid_feed_bbo_level(feed, Side::Sell, ask.as_ref());
        }
        HyperliquidPayload::Trade { .. } => {}
    }
    Ok(())
}

fn apply_hyperliquid_feed_bbo_level(feed: &mut Feed, side: Side, level: Option<&HyperliquidLevel>) {
    let Some(level) = level else {
        replace_feed_side(feed, side, Vec::new());
        return;
    };

    let mut levels = feed_levels(feed, side);
    levels.retain(|existing| !better_price(side, existing.price, level.price));
    set_aggregate_feed_level(&mut levels, level.price, level.size);
    replace_feed_side(feed, side, levels);
}

fn hyperliquid_feed_levels(levels: &[HyperliquidLevel]) -> Vec<FeedBookLevel> {
    levels
        .iter()
        .map(|level| FeedBookLevel::aggregate(level.price, level.size))
        .collect()
}

struct CoinbaseFeedReplay {
    args: Args,
    market: CoinbaseMarketConfig,
    start_ns: i64,
    stop_ns: i64,
}

impl CoinbaseFeedReplay {
    fn new(args: Args) -> Result<Self> {
        let (start_ns, stop_ns) = args.start_stop_ns()?;
        let config = CoinbaseMarketDataConfigFile::load(args.market_data_config.clone())?;
        let market = config.market_for_instrument(&args.instrument)?;
        Ok(Self {
            args,
            market,
            start_ns,
            stop_ns,
        })
    }

    fn run(&self) -> Result<()> {
        let replay_start_ns = self.start_ns.saturating_sub(THREE_HOURS_NS);
        let mut book = CoinbaseBookState::default();
        let mut feed_book = self
            .args
            .print_feed_book
            .then(|| Feed::new(self.args.instrument.clone()));
        println!(
            "replay instrument={} product_id={} start={} stop={}",
            self.args.instrument,
            self.market.product_id,
            format_timestamp(self.start_ns),
            format_timestamp(self.stop_ns)
        );

        let mut event_index = 0usize;
        self.read_events(replay_start_ns, self.stop_ns, |event| {
            let before_bbo = book.bbo();
            book.apply_event(event);
            if let Some(feed) = feed_book.as_mut() {
                apply_coinbase_feed_event(feed, event)?;
            }
            let event_type_match =
                EventTypeMatch::from_coinbase_event(event, &before_bbo, &book.bbo());
            let should_print =
                event.timestamp_ns >= self.start_ns && event.timestamp_ns < self.stop_ns;
            if should_print && self.args.event_filter.matches(event_type_match) {
                event_index += 1;
                print_coinbase_event(event_index, event, &book, feed_book.as_ref());
            }
            Ok(())
        })?;
        Ok(())
    }

    fn read_events<F>(&self, start_ns: i64, end_ns: i64, mut on_event: F) -> Result<()>
    where
        F: FnMut(&CoinbaseMarketEvent) -> Result<()>,
    {
        let mut window_start_ns = floor_to_window_start(start_ns);
        while window_start_ns < end_ns {
            let path = coinbase_event_file_path(
                &self.args.market_data_root,
                &self.market.product_id,
                window_start_ns,
            );
            if path.exists() {
                read_coinbase_event_file(&path, start_ns, end_ns, &mut on_event)?;
            }
            window_start_ns += THREE_HOURS_NS;
        }
        Ok(())
    }
}

#[derive(Default, Deserialize)]
struct CoinbaseMarketDataConfigFile {
    #[serde(default)]
    markets: Vec<CoinbaseMarketDataConfigMarket>,
}

impl CoinbaseMarketDataConfigFile {
    fn load(path: Option<PathBuf>) -> Result<Self> {
        let path = path.or_else(|| {
            env_var_any(&["COINBASE_MARKET_DATA_CONFIG", "MARKET_DATA_CONFIG"]).map(PathBuf::from)
        });
        let Some(path) = path else {
            return Ok(Self {
                markets: vec![CoinbaseMarketDataConfigMarket {
                    product_id: Some("MON-USD".to_owned()),
                    symbol: Some("MONUSD".to_owned()),
                }],
            });
        };
        let raw = std::fs::read_to_string(&path)
            .with_context(|| format!("failed to read config {}", path.display()))?;
        serde_json::from_str(&raw)
            .with_context(|| format!("failed to parse config {}", path.display()))
    }

    fn market_for_instrument(&self, instrument: &str) -> Result<CoinbaseMarketConfig> {
        for market in &self.markets {
            let product_id = market.product_id.clone().or_else(|| {
                market
                    .symbol
                    .as_deref()
                    .map(coinbase_product_id_from_symbol)
            });
            let Some(product_id) = product_id else {
                continue;
            };
            let symbol = market.symbol.as_deref().unwrap_or(product_id.as_str());
            let market_config = CoinbaseMarketConfig {
                product_id: normalize_coinbase_product_id(&product_id),
                symbol: normalize_coinbase_symbol(symbol),
            };
            if market_config.instrument() == instrument {
                return Ok(market_config);
            }
        }

        let (_, symbol) = instrument
            .split_once('.')
            .ok_or_else(|| anyhow!("instrument must have exchange prefix: {instrument}"))?;
        Ok(CoinbaseMarketConfig {
            product_id: coinbase_product_id_from_symbol(symbol),
            symbol: normalize_coinbase_symbol(symbol),
        })
    }
}

#[derive(Deserialize)]
struct CoinbaseMarketDataConfigMarket {
    #[serde(default, alias = "productId")]
    product_id: Option<String>,
    #[serde(default)]
    symbol: Option<String>,
}

#[derive(Clone)]
struct CoinbaseMarketConfig {
    product_id: String,
    symbol: String,
}

impl CoinbaseMarketConfig {
    fn instrument(&self) -> String {
        format!("COINBASE.{}", self.symbol)
    }
}

#[derive(Clone, Debug)]
struct CoinbaseMarketEvent {
    event_type: String,
    sequence_number: i64,
    source_sequence: Option<i64>,
    timestamp_ns: i64,
    received_timestamp_ns: i64,
    product_id: String,
    payload: CoinbasePayload,
}

#[derive(Clone, Debug)]
enum CoinbasePayload {
    Snapshot {
        bids: Vec<CoinbaseLevel>,
        asks: Vec<CoinbaseLevel>,
    },
    L2Update {
        changes: Vec<CoinbaseLevelChange>,
    },
    Trade {
        side: Side,
        price: f64,
        size: f64,
        trade_id: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
struct CoinbaseLevel {
    price: f64,
    size: f64,
}

#[derive(Clone, Debug)]
struct CoinbaseLevelChange {
    side: Side,
    price: f64,
    size: f64,
}

#[derive(Clone, Debug, PartialEq)]
struct CoinbaseBbo {
    bid: Option<(f64, f64)>,
    ask: Option<(f64, f64)>,
}

impl CoinbaseBbo {
    fn same_prices(&self, other: &Self) -> bool {
        self.bid.map(|(price, _)| price) == other.bid.map(|(price, _)| price)
            && self.ask.map(|(price, _)| price) == other.ask.map(|(price, _)| price)
    }
}

impl EventTypeMatch {
    fn from_coinbase_event(
        event: &CoinbaseMarketEvent,
        before_bbo: &CoinbaseBbo,
        after_bbo: &CoinbaseBbo,
    ) -> Self {
        Self {
            trade: matches!(&event.payload, CoinbasePayload::Trade { .. }),
            bbo_quantity: before_bbo != after_bbo,
            bbo_price: !before_bbo.same_prices(after_bbo),
        }
    }
}

#[derive(Default)]
struct CoinbaseBookState {
    bids: Vec<CoinbaseLevel>,
    asks: Vec<CoinbaseLevel>,
}

impl CoinbaseBookState {
    fn bbo(&self) -> CoinbaseBbo {
        CoinbaseBbo {
            bid: self.bids.first().map(|level| (level.price, level.size)),
            ask: self.asks.first().map(|level| (level.price, level.size)),
        }
    }

    fn apply_event(&mut self, event: &CoinbaseMarketEvent) {
        match &event.payload {
            CoinbasePayload::Snapshot { bids, asks } => {
                self.bids = bids.clone();
                self.asks = asks.clone();
                self.sort();
            }
            CoinbasePayload::L2Update { changes } => {
                for change in changes {
                    self.set_level(
                        change.side,
                        CoinbaseLevel {
                            price: change.price,
                            size: change.size,
                        },
                    );
                }
            }
            CoinbasePayload::Trade { .. } => {}
        }
    }

    fn set_level(&mut self, side: Side, level: CoinbaseLevel) {
        let levels = match side {
            Side::Buy => &mut self.bids,
            Side::Sell => &mut self.asks,
        };
        if level.size <= 0.0 {
            levels.retain(|existing| existing.price != level.price);
        } else if let Some(existing) = levels
            .iter_mut()
            .find(|existing| existing.price == level.price)
        {
            *existing = level;
        } else {
            levels.push(level);
        }
        self.sort();
    }

    fn displayed_levels(&self, side: Side) -> Vec<&CoinbaseLevel> {
        match side {
            Side::Buy => self.bids.iter().take(BOOK_DEPTH).collect(),
            Side::Sell => self.asks.iter().take(BOOK_DEPTH).rev().collect(),
        }
    }

    fn sort(&mut self) {
        self.bids.sort_by(|left, right| {
            right
                .price
                .partial_cmp(&left.price)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        self.asks.sort_by(|left, right| {
            left.price
                .partial_cmp(&right.price)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    }
}

fn apply_coinbase_feed_event(feed: &mut Feed, event: &CoinbaseMarketEvent) -> Result<()> {
    match &event.payload {
        CoinbasePayload::Snapshot { bids, asks } => {
            replace_feed(feed, coinbase_feed_levels(bids), coinbase_feed_levels(asks));
        }
        CoinbasePayload::L2Update { changes } => {
            let timestamp = timestamp_u64(event.timestamp_ns)?;
            for change in changes {
                let qty_before = feed_quantity_at(feed, change.side, change.price);
                feed.apply_book_update(&BookUpdate::new(
                    timestamp,
                    change.side,
                    change.price,
                    qty_before,
                    change.size,
                ));
            }
        }
        CoinbasePayload::Trade { .. } => {}
    }
    Ok(())
}

fn coinbase_feed_levels(levels: &[CoinbaseLevel]) -> Vec<FeedBookLevel> {
    levels
        .iter()
        .map(|level| FeedBookLevel::aggregate(level.price, level.size))
        .collect()
}

fn replace_feed(feed: &mut Feed, bids: Vec<FeedBookLevel>, asks: Vec<FeedBookLevel>) {
    let instrument = feed.instrument().clone();
    *feed = Feed::from_levels(instrument, bids, asks);
}

fn replace_feed_side(feed: &mut Feed, side: Side, levels: Vec<FeedBookLevel>) {
    let mut bids = feed_levels(feed, Side::Buy);
    let mut asks = feed_levels(feed, Side::Sell);
    match side {
        Side::Buy => bids = levels,
        Side::Sell => asks = levels,
    }
    replace_feed(feed, bids, asks);
}

fn feed_levels(feed: &Feed, side: Side) -> Vec<FeedBookLevel> {
    match side {
        Side::Buy => feed.buy_book().levels().to_vec(),
        Side::Sell => feed.sell_book().levels().to_vec(),
    }
}

fn feed_quantity_at(feed: &Feed, side: Side, price: f64) -> f64 {
    match side {
        Side::Buy => feed.buy_book().quantity_at(price),
        Side::Sell => feed.sell_book().quantity_at(price),
    }
}

fn set_aggregate_feed_level(levels: &mut Vec<FeedBookLevel>, price: f64, quantity: f64) {
    if quantity <= 0.0 {
        levels.retain(|level| level.price != price);
    } else if let Some(level) = levels.iter_mut().find(|level| level.price == price) {
        *level = FeedBookLevel::aggregate(price, quantity);
    } else {
        levels.push(FeedBookLevel::aggregate(price, quantity));
    }
}

fn print_kuru_event(
    event_index: usize,
    event: &KuruIncrementalEvent,
    warning: Option<&str>,
    book: &KuruBookState,
    feed: Option<&Feed>,
) {
    println!();
    println!("event:");
    print_field("index", event_index);
    print_field("event_type", &event.event_type);
    print_field("timestamp_ns", event.timestamp_ns);
    print_field("timestamp_utc", format_timestamp(event.timestamp_ns));
    print_field("block_number", event.block_number);
    print_field("transaction_index", event.transaction_index);
    print_field("log_index", event.log_index);
    print_field("transaction_hash", &event.transaction_hash);
    println!("payload:");
    match &event.action {
        KuruAction::OrderCreated {
            order_id,
            owner,
            side,
            price_raw,
            price,
            size_raw,
            size,
        } => {
            print_field("payload_type", "OrderCreated");
            print_field("order_id", order_id);
            print_field("owner", owner);
            print_field("side", side_label(*side));
            print_field("price_raw", price_raw);
            print_field("price", format!("{price:.6}"));
            print_field("size_raw", size_raw);
            print_field("size", format!("{size:.6}"));
        }
        KuruAction::OrderCanceled {
            order_id,
            owner,
            side,
            price_raw,
            price,
            size_raw,
            size,
        } => {
            print_field("payload_type", "OrderCanceled");
            print_field("order_id", order_id);
            print_field("owner", owner);
            print_field("side", side_label(*side));
            print_field("price_raw", price_raw);
            print_field("price", format!("{price:.6}"));
            print_field("size_raw", size_raw);
            print_field("size", format!("{size:.6}"));
        }
        KuruAction::Trade {
            order_id,
            side,
            maker,
            taker,
            price_raw,
            price,
            filled_size_raw,
            filled_size,
            remaining_size_raw,
            remaining_size,
            notional,
        } => {
            print_field("payload_type", "Trade");
            print_field("order_id", order_id);
            print_field("side", side_label(*side));
            print_field("maker", maker);
            print_field("taker", taker);
            print_field("price_raw", price_raw);
            print_field("price", format!("{price:.6}"));
            print_field("filled_size_raw", filled_size_raw);
            print_field("filled_size", format!("{filled_size:.6}"));
            print_field("remaining_size_raw", remaining_size_raw);
            print_field("remaining_size", format!("{remaining_size:.6}"));
            print_field("notional", format!("{notional:.6}"));
        }
    }
    if let Some(warning) = warning {
        println!("warning {warning}");
    }
    print_book(book);
    if let Some(feed) = feed {
        print_feed_book(feed);
    }
}

fn print_field(name: &str, value: impl std::fmt::Display) {
    let label = format!("{name}:");
    println!("  {:<width$} {}", label, value, width = FIELD_NAME_WIDTH);
}

fn print_book(book: &KuruBookState) {
    println!("book top_{}:", BOOK_DEPTH);
    print_side("asks", book.levels(Side::Sell), false);
    print_side("bids", book.levels(Side::Buy), true);
}

fn print_side(label: &str, levels: Vec<BookLevelView<'_>>, innermost_first: bool) {
    println!("  {label}:");
    let mut displayed_levels = levels.iter().take(BOOK_DEPTH).collect::<Vec<_>>();
    if !innermost_first {
        displayed_levels.reverse();
    }
    for (display_idx, level) in displayed_levels.iter().enumerate() {
        let level_idx = level_index(display_idx, displayed_levels.len(), innermost_first);
        let total: f64 = level.orders.iter().map(|order| order.size).sum();
        let orders = level
            .orders
            .iter()
            .map(|order| format!("{}:{:.6}", order.order_id, order.size))
            .collect::<Vec<_>>()
            .join(", ");
        println!(
            "    {:>index_width$} price={:.6} total={} orders=[{}]",
            level_idx,
            level.price,
            format_total(total),
            orders,
            index_width = LEVEL_INDEX_WIDTH
        );
    }
}

fn print_hyperliquid_event(
    event_index: usize,
    event: &HyperliquidMarketEvent,
    book: &HyperliquidBookState,
    feed: Option<&Feed>,
) {
    println!();
    println!("event:");
    print_field("index", event_index);
    print_field("event_type", &event.event_type);
    print_field("sequence_number", event.sequence_number);
    print_field("timestamp_ns", event.timestamp_ns);
    print_field("timestamp_utc", format_timestamp(event.timestamp_ns));
    print_field("received_timestamp_ns", event.received_timestamp_ns);
    print_field(
        "received_timestamp_utc",
        format_timestamp(event.received_timestamp_ns),
    );
    println!("payload:");
    match &event.payload {
        HyperliquidPayload::L2Book { bids, asks } => {
            print_field("payload_type", "L2Book");
            print_field("bid_level_count", bids.len());
            print_field("ask_level_count", asks.len());
        }
        HyperliquidPayload::Bbo { bid, ask } => {
            print_field("payload_type", "Bbo");
            print_optional_hyperliquid_level("bid", bid.as_ref());
            print_optional_hyperliquid_level("ask", ask.as_ref());
        }
        HyperliquidPayload::Trade {
            side,
            price,
            size,
            hash,
            trade_id,
            users,
        } => {
            print_field("payload_type", "Trade");
            print_field("side", side_label(*side));
            print_field("price", format!("{price:.6}"));
            print_field("size", format!("{size:.6}"));
            print_field("hash", hash);
            print_field("trade_id", trade_id);
            print_field("users", users.join(","));
        }
    }
    print_hyperliquid_book(book);
    if let Some(feed) = feed {
        print_feed_book(feed);
    }
}

fn print_optional_hyperliquid_level(prefix: &str, level: Option<&HyperliquidLevel>) {
    match level {
        Some(level) => {
            print_field(&format!("{prefix}_price"), format!("{:.6}", level.price));
            print_field(&format!("{prefix}_size"), format!("{:.6}", level.size));
            print_field(&format!("{prefix}_num_orders"), level.num_orders);
        }
        None => print_field(prefix, "none"),
    }
}

fn print_hyperliquid_book(book: &HyperliquidBookState) {
    println!("book top_{}:", BOOK_DEPTH);
    print_hyperliquid_side("asks", book.displayed_levels(Side::Sell), false);
    print_hyperliquid_side("bids", book.displayed_levels(Side::Buy), true);
}

fn print_hyperliquid_side(
    label: &str,
    displayed_levels: Vec<&HyperliquidLevel>,
    innermost_first: bool,
) {
    println!("  {label}:");
    for (display_idx, level) in displayed_levels.iter().enumerate() {
        let level_idx = level_index(display_idx, displayed_levels.len(), innermost_first);
        println!(
            "    {:>index_width$} price={:.6} total={} num_orders={}",
            level_idx,
            level.price,
            format_total(level.size),
            level.num_orders,
            index_width = LEVEL_INDEX_WIDTH
        );
    }
}

fn print_coinbase_event(
    event_index: usize,
    event: &CoinbaseMarketEvent,
    book: &CoinbaseBookState,
    feed: Option<&Feed>,
) {
    println!();
    println!("event:");
    print_field("index", event_index);
    print_field("event_type", &event.event_type);
    print_field("sequence_number", event.sequence_number);
    match event.source_sequence {
        Some(sequence) => print_field("source_sequence", sequence),
        None => print_field("source_sequence", "none"),
    }
    print_field("timestamp_ns", event.timestamp_ns);
    print_field("timestamp_utc", format_timestamp(event.timestamp_ns));
    print_field("received_timestamp_ns", event.received_timestamp_ns);
    print_field(
        "received_timestamp_utc",
        format_timestamp(event.received_timestamp_ns),
    );
    print_field("product_id", &event.product_id);
    println!("payload:");
    match &event.payload {
        CoinbasePayload::Snapshot { bids, asks } => {
            print_field("payload_type", "Snapshot");
            print_field("bid_level_count", bids.len());
            print_field("ask_level_count", asks.len());
        }
        CoinbasePayload::L2Update { changes } => {
            print_field("payload_type", "L2Update");
            print_field("change_count", changes.len());
            for (idx, change) in changes.iter().enumerate() {
                print_field(&format!("change_{idx}_side"), side_label(change.side));
                print_field(
                    &format!("change_{idx}_price"),
                    format!("{:.6}", change.price),
                );
                print_field(&format!("change_{idx}_size"), format!("{:.6}", change.size));
            }
        }
        CoinbasePayload::Trade {
            side,
            price,
            size,
            trade_id,
        } => {
            print_field("payload_type", "Trade");
            print_field("side", side_label(*side));
            print_field("price", format!("{price:.6}"));
            print_field("size", format!("{size:.6}"));
            print_field("trade_id", trade_id);
        }
    }
    print_coinbase_book(book);
    if let Some(feed) = feed {
        print_feed_book(feed);
    }
}

fn print_coinbase_book(book: &CoinbaseBookState) {
    println!("book top_{}:", BOOK_DEPTH);
    print_coinbase_side("asks", book.displayed_levels(Side::Sell), false);
    print_coinbase_side("bids", book.displayed_levels(Side::Buy), true);
}

fn print_coinbase_side(label: &str, displayed_levels: Vec<&CoinbaseLevel>, innermost_first: bool) {
    println!("  {label}:");
    for (display_idx, level) in displayed_levels.iter().enumerate() {
        let level_idx = level_index(display_idx, displayed_levels.len(), innermost_first);
        println!(
            "    {:>index_width$} price={:.6} total={}",
            level_idx,
            level.price,
            format_total(level.size),
            index_width = LEVEL_INDEX_WIDTH
        );
    }
}

fn print_feed_book(feed: &Feed) {
    println!("feed_book top_{}:", BOOK_DEPTH);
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
        let orders = level
            .orders
            .iter()
            .map(|order| match &order.order_id {
                Some(order_id) => format!("{}:{:.6}", order_id, order.quantity),
                None => format!("aggregate:{:.6}", order.quantity),
            })
            .collect::<Vec<_>>()
            .join(", ");
        println!(
            "    {:>index_width$} price={:.6} total={} orders=[{}]",
            level_idx,
            level.price,
            format_total(level.quantity()),
            orders,
            index_width = LEVEL_INDEX_WIDTH
        );
    }
}

fn format_total(value: f64) -> String {
    format!("{value:>width$.6}", width = TOTAL_WIDTH)
}

fn level_index(display_idx: usize, displayed_len: usize, innermost_first: bool) -> usize {
    if innermost_first {
        display_idx
    } else {
        displayed_len.saturating_sub(display_idx + 1)
    }
}

fn read_latest_snapshot_file(
    path: &Path,
    start_ns: i64,
    target_ns: i64,
    latest: &mut Option<KuruSnapshotEvent>,
) -> Result<()> {
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let reader = Reader::new(file).with_context(|| format!("failed to read {}", path.display()))?;
    for value in reader {
        let value = value.with_context(|| format!("failed to decode {}", path.display()))?;
        let fields = record_fields(&value)?;
        let timestamp_ns = long_field(fields, "snapshotTimestampNs")?;
        if timestamp_ns < start_ns {
            continue;
        }
        if timestamp_ns > target_ns {
            break;
        }
        let mut orders = Vec::new();
        orders.extend(snapshot_orders(array_field(fields, "bids")?, Side::Buy)?);
        orders.extend(snapshot_orders(array_field(fields, "asks")?, Side::Sell)?);
        *latest = Some(KuruSnapshotEvent {
            timestamp_ns,
            orders,
        });
    }
    Ok(())
}

fn snapshot_orders(values: &[AvroValue], side: Side) -> Result<Vec<KuruRestingOrder>> {
    let mut orders = Vec::new();
    for value in values {
        let fields = record_fields(value)?;
        orders.push(KuruRestingOrder {
            order_id: long_field(fields, "orderId")?,
            side,
            price: decimal_to_f64(fields, "price", 6)?,
            size: decimal_to_f64(fields, "size", 6)?,
        });
    }
    Ok(orders)
}

fn read_incremental_file<F>(path: &Path, start_ns: i64, end_ns: i64, on_event: &mut F) -> Result<()>
where
    F: FnMut(&KuruIncrementalEvent) -> Result<()>,
{
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let reader = Reader::new(file).with_context(|| format!("failed to read {}", path.display()))?;
    for value in reader {
        let value = value.with_context(|| format!("failed to decode {}", path.display()))?;
        let fields = record_fields(&value)?;
        let timestamp_ns = long_field(fields, "timestampNs")?;
        if timestamp_ns < start_ns || timestamp_ns >= end_ns {
            continue;
        }
        let event = incremental_event(fields)?;
        on_event(&event)?;
    }
    Ok(())
}

fn incremental_event(fields: &[(String, AvroValue)]) -> Result<KuruIncrementalEvent> {
    Ok(KuruIncrementalEvent {
        event_type: enum_string_field(fields, "eventType")?.to_owned(),
        block_number: long_field(fields, "blockNumber")?,
        transaction_index: long_field(fields, "transactionIndex")?,
        log_index: long_field(fields, "logIndex")?,
        timestamp_ns: long_field(fields, "timestampNs")?,
        transaction_hash: fixed_hex_field(fields, "transactionHash")?,
        action: incremental_action(fields)?,
    })
}

fn incremental_action(fields: &[(String, AvroValue)]) -> Result<KuruAction> {
    let (payload_index, payload_fields) = union_record_field(fields, "payload")?;
    match payload_index {
        0 => Ok(KuruAction::OrderCreated {
            order_id: long_field(payload_fields, "orderId")?,
            owner: fixed_hex_field(payload_fields, "owner")?,
            side: side_field(payload_fields, "side")?,
            price_raw: long_field(payload_fields, "priceRaw")?.to_string(),
            price: decimal_to_f64(payload_fields, "price", 6)?,
            size_raw: decimal_string_field(payload_fields, "sizeRaw")?,
            size: decimal_to_f64(payload_fields, "size", 6)?,
        }),
        1 => Ok(KuruAction::OrderCanceled {
            order_id: long_field(payload_fields, "orderId")?,
            owner: fixed_hex_field(payload_fields, "owner")?,
            side: side_field(payload_fields, "side")?,
            price_raw: long_field(payload_fields, "priceRaw")?.to_string(),
            price: decimal_to_f64(payload_fields, "price", 6)?,
            size_raw: decimal_string_field(payload_fields, "sizeRaw")?,
            size: decimal_to_f64(payload_fields, "size", 6)?,
        }),
        2 => Ok(KuruAction::Trade {
            order_id: long_field(payload_fields, "orderId")?,
            side: side_field(payload_fields, "side")?,
            maker: fixed_hex_field(payload_fields, "maker")?,
            taker: fixed_hex_field(payload_fields, "taker")?,
            price_raw: decimal_string_field(payload_fields, "priceRaw")?,
            price: decimal_to_f64(payload_fields, "price", 6)?,
            filled_size_raw: decimal_string_field(payload_fields, "filledSizeRaw")?,
            filled_size: decimal_to_f64(payload_fields, "filledSize", 6)?,
            remaining_size_raw: decimal_string_field(payload_fields, "remainingSizeRaw")?,
            remaining_size: decimal_to_f64(payload_fields, "remainingSize", 6)?,
            notional: decimal_to_f64(payload_fields, "notional", 6)?,
        }),
        other => bail!("unsupported Kuru incremental payload union index {other}"),
    }
}

fn read_hyperliquid_event_file<F>(
    path: &Path,
    start_ns: i64,
    end_ns: i64,
    on_event: &mut F,
) -> Result<()>
where
    F: FnMut(&HyperliquidMarketEvent) -> Result<()>,
{
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let reader = Reader::new(file).with_context(|| format!("failed to read {}", path.display()))?;
    for value in reader {
        let value = value.with_context(|| format!("failed to decode {}", path.display()))?;
        let fields = record_fields(&value)?;
        let timestamp_ns = long_field(fields, "timestampNs")?;
        if timestamp_ns < start_ns || timestamp_ns >= end_ns {
            continue;
        }
        let event = hyperliquid_event(fields)?;
        on_event(&event)?;
    }
    Ok(())
}

fn hyperliquid_event(fields: &[(String, AvroValue)]) -> Result<HyperliquidMarketEvent> {
    Ok(HyperliquidMarketEvent {
        event_type: enum_string_field(fields, "eventType")?.to_owned(),
        sequence_number: long_field(fields, "sequenceNumber")?,
        timestamp_ns: long_field(fields, "timestampNs")?,
        received_timestamp_ns: long_field(fields, "receivedTimestampNs")?,
        payload: hyperliquid_payload(fields)?,
    })
}

fn hyperliquid_payload(fields: &[(String, AvroValue)]) -> Result<HyperliquidPayload> {
    let (payload_index, payload_fields) = union_record_field(fields, "payload")?;
    match payload_index {
        0 => Ok(HyperliquidPayload::L2Book {
            bids: hyperliquid_levels(array_field(payload_fields, "bids")?)?,
            asks: hyperliquid_levels(array_field(payload_fields, "asks")?)?,
        }),
        1 => Ok(HyperliquidPayload::Bbo {
            bid: optional_hyperliquid_level(payload_fields, "bid")?,
            ask: optional_hyperliquid_level(payload_fields, "ask")?,
        }),
        2 => Ok(HyperliquidPayload::Trade {
            side: side_field(payload_fields, "side")?,
            price: double_field(payload_fields, "price")?,
            size: double_field(payload_fields, "size")?,
            hash: string_field(payload_fields, "hash")?.to_owned(),
            trade_id: string_field(payload_fields, "tradeId")?.to_owned(),
            users: string_array_field(payload_fields, "users")?,
        }),
        other => bail!("unsupported Hyperliquid payload union index {other}"),
    }
}

fn hyperliquid_levels(values: &[AvroValue]) -> Result<Vec<HyperliquidLevel>> {
    values
        .iter()
        .map(|value| hyperliquid_level(record_fields(value)?))
        .collect()
}

fn optional_hyperliquid_level(
    fields: &[(String, AvroValue)],
    name: &str,
) -> Result<Option<HyperliquidLevel>> {
    match field(fields, name)? {
        AvroValue::Union(0, value) if matches!(value.as_ref(), AvroValue::Null) => Ok(None),
        AvroValue::Union(1, value) => Ok(Some(hyperliquid_level(record_fields(value)?)?)),
        other => bail!("field {name} expected optional Hyperliquid level, got {other:?}"),
    }
}

fn hyperliquid_level(fields: &[(String, AvroValue)]) -> Result<HyperliquidLevel> {
    Ok(HyperliquidLevel {
        price: double_field(fields, "price")?,
        size: double_field(fields, "size")?,
        num_orders: long_field(fields, "numOrders")?,
    })
}

fn read_coinbase_event_file<F>(
    path: &Path,
    start_ns: i64,
    end_ns: i64,
    on_event: &mut F,
) -> Result<()>
where
    F: FnMut(&CoinbaseMarketEvent) -> Result<()>,
{
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let reader = Reader::new(file).with_context(|| format!("failed to read {}", path.display()))?;
    for value in reader {
        let value = value.with_context(|| format!("failed to decode {}", path.display()))?;
        let fields = record_fields(&value)?;
        let timestamp_ns = long_field(fields, "timestampNs")?;
        if timestamp_ns < start_ns || timestamp_ns >= end_ns {
            continue;
        }
        let event = coinbase_event(fields)?;
        on_event(&event)?;
    }
    Ok(())
}

fn coinbase_event(fields: &[(String, AvroValue)]) -> Result<CoinbaseMarketEvent> {
    Ok(CoinbaseMarketEvent {
        event_type: enum_string_field(fields, "eventType")?.to_owned(),
        sequence_number: long_field(fields, "sequenceNumber")?,
        source_sequence: optional_long_union_field(fields, "sourceSequence")?,
        timestamp_ns: long_field(fields, "timestampNs")?,
        received_timestamp_ns: long_field(fields, "receivedTimestampNs")?,
        product_id: string_field(fields, "productId")?.to_owned(),
        payload: coinbase_payload(fields)?,
    })
}

fn coinbase_payload(fields: &[(String, AvroValue)]) -> Result<CoinbasePayload> {
    let (payload_index, payload_fields) = union_record_field(fields, "payload")?;
    match payload_index {
        0 => Ok(CoinbasePayload::Snapshot {
            bids: coinbase_levels(array_field(payload_fields, "bids")?)?,
            asks: coinbase_levels(array_field(payload_fields, "asks")?)?,
        }),
        1 => Ok(CoinbasePayload::L2Update {
            changes: coinbase_level_changes(array_field(payload_fields, "changes")?)?,
        }),
        2 => Ok(CoinbasePayload::Trade {
            side: side_field(payload_fields, "side")?,
            price: double_field(payload_fields, "price")?,
            size: double_field(payload_fields, "size")?,
            trade_id: string_field(payload_fields, "tradeId")?.to_owned(),
        }),
        other => bail!("unsupported Coinbase payload union index {other}"),
    }
}

fn coinbase_levels(values: &[AvroValue]) -> Result<Vec<CoinbaseLevel>> {
    values
        .iter()
        .map(|value| coinbase_level(record_fields(value)?))
        .collect()
}

fn coinbase_level(fields: &[(String, AvroValue)]) -> Result<CoinbaseLevel> {
    Ok(CoinbaseLevel {
        price: double_field(fields, "price")?,
        size: double_field(fields, "size")?,
    })
}

fn coinbase_level_changes(values: &[AvroValue]) -> Result<Vec<CoinbaseLevelChange>> {
    values
        .iter()
        .map(|value| coinbase_level_change(record_fields(value)?))
        .collect()
}

fn coinbase_level_change(fields: &[(String, AvroValue)]) -> Result<CoinbaseLevelChange> {
    Ok(CoinbaseLevelChange {
        side: side_field(fields, "side")?,
        price: double_field(fields, "price")?,
        size: double_field(fields, "size")?,
    })
}

fn record_fields(value: &AvroValue) -> Result<&[(String, AvroValue)]> {
    match value {
        AvroValue::Record(fields) => Ok(fields),
        other => bail!("expected record, got {other:?}"),
    }
}

fn field<'a>(fields: &'a [(String, AvroValue)], name: &str) -> Result<&'a AvroValue> {
    fields
        .iter()
        .find_map(|(field_name, value)| (field_name == name).then_some(value))
        .ok_or_else(|| anyhow!("missing field {name}"))
}

fn long_field(fields: &[(String, AvroValue)], name: &str) -> Result<i64> {
    match field(fields, name)? {
        AvroValue::Long(value) => Ok(*value),
        other => bail!("field {name} expected long, got {other:?}"),
    }
}

fn double_field(fields: &[(String, AvroValue)], name: &str) -> Result<f64> {
    match field(fields, name)? {
        AvroValue::Double(value) => Ok(*value),
        other => bail!("field {name} expected double, got {other:?}"),
    }
}

fn string_field<'a>(fields: &'a [(String, AvroValue)], name: &str) -> Result<&'a str> {
    match field(fields, name)? {
        AvroValue::String(value) => Ok(value.as_str()),
        other => bail!("field {name} expected string, got {other:?}"),
    }
}

fn optional_long_union_field(fields: &[(String, AvroValue)], name: &str) -> Result<Option<i64>> {
    match field(fields, name)? {
        AvroValue::Union(0, value) if matches!(value.as_ref(), AvroValue::Null) => Ok(None),
        AvroValue::Union(1, value) => match value.as_ref() {
            AvroValue::Long(value) => Ok(Some(*value)),
            other => bail!("field {name} expected optional long, got {other:?}"),
        },
        other => bail!("field {name} expected optional long union, got {other:?}"),
    }
}

fn string_array_field(fields: &[(String, AvroValue)], name: &str) -> Result<Vec<String>> {
    match field(fields, name)? {
        AvroValue::Array(values) => values
            .iter()
            .map(|value| match value {
                AvroValue::String(value) => Ok(value.clone()),
                other => bail!("field {name} expected string array, got item {other:?}"),
            })
            .collect(),
        other => bail!("field {name} expected string array, got {other:?}"),
    }
}

fn array_field<'a>(fields: &'a [(String, AvroValue)], name: &str) -> Result<&'a [AvroValue]> {
    match field(fields, name)? {
        AvroValue::Array(values) => Ok(values),
        other => bail!("field {name} expected array, got {other:?}"),
    }
}

fn union_record_field<'a>(
    fields: &'a [(String, AvroValue)],
    name: &str,
) -> Result<(u32, &'a [(String, AvroValue)])> {
    match field(fields, name)? {
        AvroValue::Union(index, value) => Ok((*index, record_fields(value)?)),
        other => bail!("field {name} expected union record, got {other:?}"),
    }
}

fn enum_string_field<'a>(fields: &'a [(String, AvroValue)], name: &str) -> Result<&'a str> {
    match field(fields, name)? {
        AvroValue::Enum(_, value) => Ok(value.as_str()),
        other => bail!("field {name} expected enum, got {other:?}"),
    }
}

fn side_field(fields: &[(String, AvroValue)], name: &str) -> Result<Side> {
    match enum_string_field(fields, name)? {
        "Buy" => Ok(Side::Buy),
        "Sell" => Ok(Side::Sell),
        other => bail!("field {name} expected Buy/Sell enum, got {other}"),
    }
}

fn decimal_field(fields: &[(String, AvroValue)], name: &str) -> Result<BigInt> {
    match field(fields, name)? {
        AvroValue::Decimal(value) => Ok(BigInt::from(value.clone())),
        other => bail!("field {name} expected decimal, got {other:?}"),
    }
}

fn decimal_string_field(fields: &[(String, AvroValue)], name: &str) -> Result<String> {
    Ok(decimal_field(fields, name)?.to_string())
}

fn decimal_to_f64(fields: &[(String, AvroValue)], name: &str, scale: i32) -> Result<f64> {
    let value = decimal_field(fields, name)?
        .to_f64()
        .ok_or_else(|| anyhow!("decimal field {name} does not fit in f64"))?;
    Ok(value / 10_f64.powi(scale))
}

fn fixed_hex_field(fields: &[(String, AvroValue)], name: &str) -> Result<String> {
    match field(fields, name)? {
        AvroValue::Fixed(_, bytes) => Ok(format!("0x{}", hex::encode(bytes))),
        other => bail!("field {name} expected fixed bytes, got {other:?}"),
    }
}

fn market_data_file_path(
    market_data_root: &Path,
    dataset: &str,
    market_address: &str,
    window_start_ns: i64,
) -> PathBuf {
    let dt = Utc.timestamp_nanos(window_start_ns);
    market_data_root
        .join("kuru")
        .join(dataset)
        .join(market_address)
        .join(format!("{:04}", dt.year()))
        .join(format!("{:02}", dt.month()))
        .join(format!("{:02}", dt.day()))
        .join(format!("{window_start_ns}.avro"))
}

fn hyperliquid_event_file_path(
    market_data_root: &Path,
    coin: &str,
    window_start_ns: i64,
) -> PathBuf {
    let dt = Utc.timestamp_nanos(window_start_ns);
    market_data_root
        .join("hyperliquid")
        .join("events")
        .join(coin)
        .join(format!("{:04}", dt.year()))
        .join(format!("{:02}", dt.month()))
        .join(format!("{:02}", dt.day()))
        .join(format!("{window_start_ns}.avro"))
}

fn coinbase_event_file_path(
    market_data_root: &Path,
    product_id: &str,
    window_start_ns: i64,
) -> PathBuf {
    let dt = Utc.timestamp_nanos(window_start_ns);
    market_data_root
        .join("coinbase")
        .join("events")
        .join(product_id)
        .join(format!("{:04}", dt.year()))
        .join(format!("{:02}", dt.month()))
        .join(format!("{:02}", dt.day()))
        .join(format!("{window_start_ns}.avro"))
}

fn floor_to_window_start(timestamp_ns: i64) -> i64 {
    timestamp_ns.div_euclid(THREE_HOURS_NS) * THREE_HOURS_NS
}

fn format_timestamp(timestamp_ns: i64) -> String {
    DateTime::<Utc>::from_timestamp_nanos(timestamp_ns).to_rfc3339_opts(SecondsFormat::Nanos, true)
}

fn timestamp_u64(timestamp_ns: i64) -> Result<Timestamp> {
    Timestamp::try_from(timestamp_ns).context("market-data timestamp must be non-negative")
}

fn side_label(side: Side) -> &'static str {
    match side {
        Side::Buy => "Buy",
        Side::Sell => "Sell",
    }
}

fn better_price(side: Side, candidate: f64, current: f64) -> bool {
    match side {
        Side::Buy => candidate > current,
        Side::Sell => candidate < current,
    }
}

fn normalize_address(value: &str) -> Result<String> {
    let raw = value.trim_start_matches("0x");
    let bytes = hex::decode(raw).with_context(|| format!("invalid hex address {value}"))?;
    if bytes.len() != 20 {
        bail!("expected 20 byte address, got {} for {value}", bytes.len());
    }
    Ok(format!("0x{}", hex::encode(bytes)))
}

fn normalize_hyperliquid_coin(value: &str) -> String {
    value.trim().to_ascii_uppercase()
}

fn normalize_hyperliquid_symbol(value: &str) -> String {
    value.replace('/', "").to_ascii_uppercase()
}

fn normalize_coinbase_product_id(value: &str) -> String {
    value.trim().replace('/', "-").to_ascii_uppercase()
}

fn normalize_coinbase_symbol(value: &str) -> String {
    value.replace(['/', '-', '_'], "").to_ascii_uppercase()
}

fn coinbase_product_id_from_symbol(value: &str) -> String {
    let normalized = value.trim().replace('/', "-").to_ascii_uppercase();
    if normalized.contains('-') {
        return normalized;
    }

    for quote in ["USDC", "USDT", "USD", "BTC", "ETH", "EUR", "GBP"] {
        if let Some(base) = normalized.strip_suffix(quote) {
            if !base.is_empty() {
                return format!("{base}-{quote}");
            }
        }
    }
    normalized
}

fn env_var_any(keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| env::var(key).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn event(action: KuruAction) -> KuruIncrementalEvent {
        KuruIncrementalEvent {
            event_type: "event".to_owned(),
            block_number: 1,
            transaction_index: 2,
            log_index: 3,
            timestamp_ns: 4,
            transaction_hash: "0x00".to_owned(),
            action,
        }
    }

    fn create_order(order_id: i64, side: Side, price: f64, size: f64) -> KuruAction {
        KuruAction::OrderCreated {
            order_id,
            owner: "0x00".to_owned(),
            side,
            price_raw: "0".to_owned(),
            price,
            size_raw: "0".to_owned(),
            size,
        }
    }

    fn hyper_level(price: f64, size: f64, num_orders: i64) -> HyperliquidLevel {
        HyperliquidLevel {
            price,
            size,
            num_orders,
        }
    }

    fn hyper_event(payload: HyperliquidPayload) -> HyperliquidMarketEvent {
        HyperliquidMarketEvent {
            event_type: match &payload {
                HyperliquidPayload::L2Book { .. } => "L2Book",
                HyperliquidPayload::Bbo { .. } => "Bbo",
                HyperliquidPayload::Trade { .. } => "Trade",
            }
            .to_owned(),
            sequence_number: 1,
            timestamp_ns: 2,
            received_timestamp_ns: 3,
            payload,
        }
    }

    fn coinbase_level(price: f64, size: f64) -> CoinbaseLevel {
        CoinbaseLevel { price, size }
    }

    fn coinbase_event(payload: CoinbasePayload) -> CoinbaseMarketEvent {
        CoinbaseMarketEvent {
            event_type: match &payload {
                CoinbasePayload::Snapshot { .. } => "Snapshot",
                CoinbasePayload::L2Update { .. } => "L2Update",
                CoinbasePayload::Trade { .. } => "Trade",
            }
            .to_owned(),
            sequence_number: 1,
            source_sequence: Some(2),
            timestamp_ns: 3,
            received_timestamp_ns: 4,
            product_id: "MON-USD".to_owned(),
            payload,
        }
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
    fn args_accept_feed_book_flag() {
        let args = parse_args(&["--feed-book"]);

        assert!(args.print_feed_book);
    }

    #[test]
    fn event_type_filter_matches_any_requested_flag() {
        let mut filter = EventTypeFilter::empty();
        filter.add_arg("trades,bbo_price").unwrap();

        assert!(filter.matches(EventTypeMatch {
            trade: true,
            ..EventTypeMatch::default()
        }));
        assert!(filter.matches(EventTypeMatch {
            bbo_price: true,
            ..EventTypeMatch::default()
        }));
        assert!(!filter.matches(EventTypeMatch {
            bbo_quantity: true,
            ..EventTypeMatch::default()
        }));
    }

    #[test]
    fn event_type_match_distinguishes_bbo_quantity_from_bbo_price() {
        let mut book = KuruBookState::default();
        book.apply_event(&event(create_order(1, Side::Buy, 100.0, 5.0)));
        book.apply_event(&event(create_order(2, Side::Sell, 101.0, 4.0)));

        let quantity_event = event(create_order(3, Side::Buy, 100.0, 2.0));
        let before_bbo = book.bbo();
        book.apply_event(&quantity_event);
        let quantity_match = EventTypeMatch::from_event(&quantity_event, &before_bbo, &book.bbo());

        assert!(quantity_match.bbo_quantity);
        assert!(!quantity_match.bbo_price);
        assert!(!quantity_match.trade);

        let price_event = event(create_order(4, Side::Sell, 99.0, 1.0));
        let before_bbo = book.bbo();
        book.apply_event(&price_event);
        let price_match = EventTypeMatch::from_event(&price_event, &before_bbo, &book.bbo());

        assert!(price_match.bbo_quantity);
        assert!(price_match.bbo_price);
        assert!(!price_match.trade);
    }

    #[test]
    fn level_index_numbers_innermost_as_zero() {
        let bid_indices = (0..BOOK_DEPTH)
            .map(|idx| level_index(idx, BOOK_DEPTH, true))
            .collect::<Vec<_>>();
        let ask_indices = (0..BOOK_DEPTH)
            .map(|idx| level_index(idx, BOOK_DEPTH, false))
            .collect::<Vec<_>>();

        assert_eq!(bid_indices, vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
        assert_eq!(ask_indices, vec![9, 8, 7, 6, 5, 4, 3, 2, 1, 0]);
    }

    #[test]
    fn total_width_accommodates_large_coinbase_size() {
        let total = format_total(11_287_288.0);

        assert_eq!(total, "11287288.000000");
        assert_eq!(total.len(), TOTAL_WIDTH);
    }

    #[test]
    fn hyperliquid_replay_updates_aggregate_book_and_event_type_match() {
        let mut book = HyperliquidBookState::default();
        let l2 = hyper_event(HyperliquidPayload::L2Book {
            bids: vec![hyper_level(100.0, 5.0, 2)],
            asks: vec![hyper_level(101.0, 6.0, 3), hyper_level(102.0, 7.0, 4)],
        });

        let before_bbo = book.bbo();
        book.apply_event(&l2);
        let l2_match = EventTypeMatch::from_hyperliquid_event(&l2, &before_bbo, &book.bbo());

        assert!(l2_match.bbo_quantity);
        assert!(l2_match.bbo_price);
        assert_eq!(book.displayed_levels(Side::Sell)[0].price, 102.0);
        assert_eq!(book.displayed_levels(Side::Sell)[1].price, 101.0);

        let bbo = hyper_event(HyperliquidPayload::Bbo {
            bid: Some(hyper_level(100.0, 8.0, 4)),
            ask: Some(hyper_level(101.0, 6.0, 3)),
        });
        let before_bbo = book.bbo();
        book.apply_event(&bbo);
        let bbo_match = EventTypeMatch::from_hyperliquid_event(&bbo, &before_bbo, &book.bbo());

        assert!(bbo_match.bbo_quantity);
        assert!(!bbo_match.bbo_price);
        assert_eq!(book.bbo().bid, Some((100.0, 8.0)));

        let trade = hyper_event(HyperliquidPayload::Trade {
            side: Side::Buy,
            price: 101.0,
            size: 1.0,
            hash: "0xabc".to_owned(),
            trade_id: "1".to_owned(),
            users: vec![],
        });
        let before_bbo = book.bbo();
        book.apply_event(&trade);
        let trade_match = EventTypeMatch::from_hyperliquid_event(&trade, &before_bbo, &book.bbo());

        assert!(trade_match.trade);
        assert!(!trade_match.bbo_quantity);
        assert!(!trade_match.bbo_price);
    }

    #[test]
    fn coinbase_replay_updates_aggregate_book_and_event_type_match() {
        let mut book = CoinbaseBookState::default();
        let snapshot = coinbase_event(CoinbasePayload::Snapshot {
            bids: vec![coinbase_level(100.0, 5.0)],
            asks: vec![coinbase_level(101.0, 6.0), coinbase_level(102.0, 7.0)],
        });

        let before_bbo = book.bbo();
        book.apply_event(&snapshot);
        let snapshot_match =
            EventTypeMatch::from_coinbase_event(&snapshot, &before_bbo, &book.bbo());

        assert!(snapshot_match.bbo_quantity);
        assert!(snapshot_match.bbo_price);
        assert_eq!(book.displayed_levels(Side::Sell)[0].price, 102.0);
        assert_eq!(book.displayed_levels(Side::Sell)[1].price, 101.0);

        let quantity_update = coinbase_event(CoinbasePayload::L2Update {
            changes: vec![CoinbaseLevelChange {
                side: Side::Buy,
                price: 100.0,
                size: 8.0,
            }],
        });
        let before_bbo = book.bbo();
        book.apply_event(&quantity_update);
        let quantity_match =
            EventTypeMatch::from_coinbase_event(&quantity_update, &before_bbo, &book.bbo());

        assert!(quantity_match.bbo_quantity);
        assert!(!quantity_match.bbo_price);
        assert_eq!(book.bbo().bid, Some((100.0, 8.0)));

        let price_update = coinbase_event(CoinbasePayload::L2Update {
            changes: vec![CoinbaseLevelChange {
                side: Side::Sell,
                price: 100.5,
                size: 1.0,
            }],
        });
        let before_bbo = book.bbo();
        book.apply_event(&price_update);
        let price_match =
            EventTypeMatch::from_coinbase_event(&price_update, &before_bbo, &book.bbo());

        assert!(price_match.bbo_quantity);
        assert!(price_match.bbo_price);
        assert_eq!(book.bbo().ask, Some((100.5, 1.0)));

        let trade = coinbase_event(CoinbasePayload::Trade {
            side: Side::Sell,
            price: 100.5,
            size: 2.0,
            trade_id: "1".to_owned(),
        });
        let before_bbo = book.bbo();
        book.apply_event(&trade);
        let trade_match = EventTypeMatch::from_coinbase_event(&trade, &before_bbo, &book.bbo());

        assert!(trade_match.trade);
        assert!(!trade_match.bbo_quantity);
        assert!(!trade_match.bbo_price);
    }
}
