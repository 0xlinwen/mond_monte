use algo_mm_core::Side;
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
const FIELD_NAME_WIDTH: usize = 20;

fn main() -> Result<()> {
    dotenvy::dotenv().ok();
    let args = Args::parse(env::args().skip(1))?;
    KuruBookReplay::new(args)?.run()
}

#[derive(Debug)]
struct Args {
    instrument: String,
    date: NaiveDate,
    start_time: NaiveTime,
    stop_time: NaiveTime,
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
        "usage: feed_replay --instrument KURU.MONUSDC --date YYYY-MM-DD --start-time HH:MM[:SS[.frac]] --stop-time HH:MM[:SS[.frac]] [--market-data-root PATH] [--market-data-config PATH]"
    );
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
        if let Some(snapshot) = seed_snapshot {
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
            let should_print =
                event.timestamp_ns >= self.start_ns && event.timestamp_ns < self.stop_ns;
            let warning = book.apply_event(event);
            if should_print {
                event_index += 1;
                print_event(event_index, event, warning.as_deref(), &book);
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

#[derive(Clone, Debug)]
struct KuruRestingOrder {
    order_id: i64,
    side: Side,
    price: f64,
    size: f64,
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
                right
                    .price
                    .partial_cmp(&left.price)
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

fn print_event(
    event_index: usize,
    event: &KuruIncrementalEvent,
    warning: Option<&str>,
    book: &KuruBookState,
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
}

fn print_field(name: &str, value: impl std::fmt::Display) {
    let label = format!("{name}:");
    println!("  {:<width$} {}", label, value, width = FIELD_NAME_WIDTH);
}

fn print_book(book: &KuruBookState) {
    println!("book top_{}:", BOOK_DEPTH);
    print_side("asks", book.levels(Side::Sell));
    print_side("bids", book.levels(Side::Buy));
}

fn print_side(label: &str, levels: Vec<BookLevelView<'_>>) {
    println!("  {label}:");
    for (idx, level) in levels.iter().take(BOOK_DEPTH).enumerate() {
        let total: f64 = level.orders.iter().map(|order| order.size).sum();
        let orders = level
            .orders
            .iter()
            .map(|order| format!("{}:{:.6}", order.order_id, order.size))
            .collect::<Vec<_>>()
            .join(", ");
        println!(
            "    {} price={:.6} total={:14.6} orders=[{}]",
            idx + 1,
            level.price,
            total,
            orders
        );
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

fn floor_to_window_start(timestamp_ns: i64) -> i64 {
    timestamp_ns.div_euclid(THREE_HOURS_NS) * THREE_HOURS_NS
}

fn format_timestamp(timestamp_ns: i64) -> String {
    DateTime::<Utc>::from_timestamp_nanos(timestamp_ns).to_rfc3339_opts(SecondsFormat::Nanos, true)
}

fn side_label(side: Side) -> &'static str {
    match side {
        Side::Buy => "Buy",
        Side::Sell => "Sell",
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

fn env_var_any(keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| env::var(key).ok())
}
