use algo_mm_core::{BookEvent, BookLevel, InstrumentId, Side, Timestamp};
use algo_mm_engine::{
    BookSnapshot, ChangeOrderUpdate, MarketDataEngine, MarketDataPacket, MarketDataUpdate,
    MarketDataUpdatePayload, OrderUpdate,
};
use algo_mm_feed::{BookUpdate, FeedBookLevel, OrderBookUpdate, TradeUpdate};
use algo_mm_valuation::{SignalRegistry, ValuationRuntime};
use anyhow::{Context, Result, anyhow, bail};
use serde::Serialize;
use serde_json::Value as JsonValue;
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const DEFAULT_BIND_ADDR: &str = "127.0.0.1:8787";
const DEFAULT_NATS_ADDR: &str = "127.0.0.1:4222";
const DEFAULT_SUBJECT: &str = "md.*.*.*";
const DEFAULT_BOOK_DEPTH: usize = 50;
const SSE_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);
const SSE_UPDATE_INTERVAL: Duration = Duration::from_millis(50);

fn main() -> Result<()> {
    let config = ViewerConfig::from_env_and_args(env::args().skip(1))?;
    if config.show_help {
        println!("{}", usage());
        return Ok(());
    }

    let shared = SharedState::new(config.clone());
    let worker_state = shared.clone();
    let worker_config = config.clone();
    thread::spawn(move || nats_worker(worker_config, worker_state));

    serve_http(config, shared)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ViewerConfig {
    bind_addr: String,
    nats_addr: String,
    nats_label: String,
    subjects: Vec<String>,
    book_depth: usize,
    show_help: bool,
}

impl ViewerConfig {
    fn from_env_and_args(args: impl IntoIterator<Item = String>) -> Result<Self> {
        let mut config = Self {
            bind_addr: env::var("MARKET_DATA_VIEWER_BIND")
                .unwrap_or_else(|_| DEFAULT_BIND_ADDR.to_owned()),
            nats_label: env::var("NATS_URL")
                .or_else(|_| env::var("NATS_ADDR"))
                .unwrap_or_else(|_| DEFAULT_NATS_ADDR.to_owned()),
            nats_addr: String::new(),
            subjects: parse_subjects_env().unwrap_or_else(|| vec![DEFAULT_SUBJECT.to_owned()]),
            book_depth: env::var("MARKET_DATA_VIEWER_BOOK_DEPTH")
                .ok()
                .map(|value| parse_book_depth(&value))
                .transpose()?
                .unwrap_or(DEFAULT_BOOK_DEPTH),
            show_help: false,
        };
        config.nats_addr = nats_addr_from_url(&config.nats_label)?;

        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--bind" => {
                    config.bind_addr = next_arg(&mut args, "--bind")?;
                }
                "--nats-url" | "--nats-addr" => {
                    config.nats_label = next_arg(&mut args, arg.as_str())?;
                    config.nats_addr = nats_addr_from_url(&config.nats_label)?;
                }
                "--subject" => {
                    config.subjects.push(next_arg(&mut args, "--subject")?);
                }
                "--clear-subjects" => {
                    config.subjects.clear();
                }
                "--book-depth" => {
                    config.book_depth = parse_book_depth(&next_arg(&mut args, "--book-depth")?)?;
                }
                "--help" | "-h" => {
                    config.show_help = true;
                }
                unknown => {
                    bail!("unknown argument {unknown}\n{}", usage());
                }
            }
        }
        if config.subjects.is_empty() && !config.show_help {
            bail!("at least one --subject is required");
        }
        Ok(config)
    }
}

fn parse_subjects_env() -> Option<Vec<String>> {
    env::var("MARKET_DATA_VIEWER_SUBJECTS")
        .ok()
        .map(|raw| {
            raw.split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(ToOwned::to_owned)
                .collect::<Vec<_>>()
        })
        .filter(|items| !items.is_empty())
}

fn next_arg(args: &mut impl Iterator<Item = String>, flag: &str) -> Result<String> {
    args.next()
        .ok_or_else(|| anyhow!("{flag} requires a value"))
}

fn parse_book_depth(value: &str) -> Result<usize> {
    let depth = value
        .parse::<usize>()
        .with_context(|| format!("invalid book depth {value}"))?;
    if depth == 0 {
        bail!("book depth must be positive");
    }
    Ok(depth)
}

fn nats_addr_from_url(value: &str) -> Result<String> {
    let raw = value.trim();
    if raw.is_empty() {
        bail!("NATS address must be non-empty");
    }
    let stripped = raw
        .strip_prefix("nats://")
        .or_else(|| raw.strip_prefix("tcp://"))
        .unwrap_or(raw);
    if stripped.starts_with("tls://") {
        bail!("tls:// NATS URLs are not supported by the built-in viewer client");
    }
    let without_path = stripped.split('/').next().unwrap_or(stripped);
    if without_path.is_empty() {
        bail!("NATS address must include host:port");
    }
    Ok(without_path.to_owned())
}

fn usage() -> &'static str {
    "usage: market_data_viewer [--bind HOST:PORT] [--nats-url nats://HOST:PORT] [--clear-subjects] [--subject SUBJECT] [--book-depth N]"
}

#[derive(Clone)]
struct SharedState {
    inner: Arc<Mutex<ViewerState>>,
}

impl SharedState {
    fn new(config: ViewerConfig) -> Self {
        Self {
            inner: Arc::new(Mutex::new(ViewerState::new(config))),
        }
    }

    fn snapshot(&self) -> ViewerSnapshot {
        self.inner.lock().expect("viewer state poisoned").snapshot()
    }

    fn subscribe(&self) -> Receiver<String> {
        let (tx, rx) = mpsc::channel();
        self.inner
            .lock()
            .expect("viewer state poisoned")
            .clients
            .push(tx);
        rx
    }

    fn set_connection(&self, connection: impl Into<String>, message: impl Into<String>) {
        let event = {
            let mut state = self.inner.lock().expect("viewer state poisoned");
            state.status.connection = connection.into();
            state.status.message = message.into();
            state.status.updated_unix_ms = unix_time_ms();
            sse_event("status", &state.snapshot())
        };
        self.broadcast(event);
    }

    fn apply_books(&self, update: AppliedEnvelope) {
        let event = {
            let mut state = self.inner.lock().expect("viewer state poisoned");
            state.status.connection = "connected".to_owned();
            state.status.message = "receiving market data".to_owned();
            state.status.updated_unix_ms = unix_time_ms();
            for book in update.books {
                state.books.insert(book.instrument.clone(), book);
            }
            for feed in update.feeds {
                state.feeds.insert(feed.instrument.clone(), feed);
            }
            state.snapshot_sequence = state.snapshot_sequence.saturating_add(1);
            sse_event("books", &state.snapshot())
        };
        self.broadcast(event);
    }

    fn broadcast(&self, event: String) {
        let mut state = self.inner.lock().expect("viewer state poisoned");
        state
            .clients
            .retain(|client| client.send(event.clone()).is_ok());
    }
}

struct ViewerState {
    config: ViewerConfig,
    status: ViewerStatus,
    books: BTreeMap<String, ViewerBook>,
    feeds: BTreeMap<String, ViewerFeed>,
    clients: Vec<Sender<String>>,
    snapshot_sequence: u64,
}

impl ViewerState {
    fn new(config: ViewerConfig) -> Self {
        Self {
            status: ViewerStatus {
                connection: "starting".to_owned(),
                message: "starting viewer".to_owned(),
                nats_url: config.nats_label.clone(),
                subjects: config.subjects.clone(),
                updated_unix_ms: unix_time_ms(),
            },
            config,
            books: BTreeMap::new(),
            feeds: BTreeMap::new(),
            clients: Vec::new(),
            snapshot_sequence: 0,
        }
    }

    fn snapshot(&self) -> ViewerSnapshot {
        ViewerSnapshot {
            sequence: self.snapshot_sequence,
            book_depth: self.config.book_depth,
            status: self.status.clone(),
            feeds: self.feeds.values().cloned().collect(),
            books: self.books.values().cloned().collect(),
        }
    }
}

#[derive(Clone, Serialize)]
struct ViewerSnapshot {
    sequence: u64,
    book_depth: usize,
    status: ViewerStatus,
    feeds: Vec<ViewerFeed>,
    books: Vec<ViewerBook>,
}

#[derive(Clone, Serialize)]
struct ViewerStatus {
    connection: String,
    message: String,
    nats_url: String,
    subjects: Vec<String>,
    updated_unix_ms: u128,
}

#[derive(Clone, Serialize)]
struct ViewerFeed {
    feed_id: String,
    instrument: String,
    exchange: String,
    channel: String,
    publisher_sequence: Option<u64>,
    publisher_session_id: Option<String>,
    event_ts_ns: Option<u64>,
    received_ts_ns: Option<u64>,
    normalized_ts_ns: Option<u64>,
    published_ts_ns: Option<u64>,
}

#[derive(Clone, Serialize)]
struct ViewerBook {
    instrument: String,
    bids: Vec<ViewerLevel>,
    asks: Vec<ViewerLevel>,
    best_bid: Option<ViewerLevel>,
    best_ask: Option<ViewerLevel>,
    mid: Option<f64>,
    spread_bps: Option<f64>,
    last_update_ns: Option<u64>,
    publisher_sequence: Option<u64>,
}

#[derive(Clone, Serialize)]
struct ViewerLevel {
    price: f64,
    quantity: f64,
}

struct AppliedEnvelope {
    feeds: Vec<ViewerFeed>,
    books: Vec<ViewerBook>,
}

fn sse_event(event: &str, snapshot: &ViewerSnapshot) -> String {
    let data = serde_json::to_string(snapshot).expect("viewer snapshot must serialize");
    format!("event: {event}\ndata: {data}\n\n")
}

fn unix_time_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

fn nats_worker(config: ViewerConfig, shared: SharedState) {
    let registry = SignalRegistry::with_builtins();
    let valuation =
        ValuationRuntime::from_configs(&[], &registry).expect("empty valuation runtime must build");
    let mut engine = MarketDataEngine::new(valuation, Vec::<InstrumentId>::new());

    loop {
        shared.set_connection(
            "connecting",
            format!("connecting to NATS at {}", config.nats_label),
        );
        match run_nats_once(&config, &shared, &mut engine) {
            Ok(()) => {
                shared.set_connection("disconnected", "NATS connection closed");
            }
            Err(error) => {
                eprintln!("market data viewer NATS loop failed: {error:#}");
                shared.set_connection("disconnected", format!("{error:#}"));
            }
        }
        thread::sleep(Duration::from_secs(2));
    }
}

fn run_nats_once(
    config: &ViewerConfig,
    shared: &SharedState,
    engine: &mut MarketDataEngine,
) -> Result<()> {
    let mut client = NatsClient::connect(&config.nats_addr, &config.subjects)?;
    shared.set_connection(
        "connected",
        format!("subscribed to {}", config.subjects.join(", ")),
    );

    loop {
        let message = client.next_message()?;
        match parse_market_data_envelope(&message.payload) {
            Ok(Some(envelope)) => {
                if let Some(applied) = apply_envelope(envelope, engine, config.book_depth)? {
                    shared.apply_books(applied);
                }
            }
            Ok(None) => {}
            Err(error) => {
                eprintln!(
                    "failed to parse market data envelope on {}: {error:#}",
                    message.subject
                );
                shared.set_connection("connected", format!("bad envelope: {error:#}"));
            }
        }
    }
}

struct NatsClient {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
}

impl NatsClient {
    fn connect(addr: &str, subjects: &[String]) -> Result<Self> {
        let stream =
            TcpStream::connect(addr).with_context(|| format!("failed to connect {addr}"))?;
        stream
            .set_nodelay(true)
            .context("failed to set TCP_NODELAY")?;
        let writer = stream
            .try_clone()
            .context("failed to clone NATS TCP stream")?;
        let mut client = Self {
            reader: BufReader::new(stream),
            writer,
        };
        client.read_info_line()?;
        client.write_line(
            r#"CONNECT {"verbose":false,"pedantic":false,"name":"algo-mm-market-data-viewer"}"#,
        )?;
        for (index, subject) in subjects.iter().enumerate() {
            client.write_line(&format!("SUB {subject} {}", index + 1))?;
        }
        client.write_line("PING")?;
        client.flush()?;
        Ok(client)
    }

    fn read_info_line(&mut self) -> Result<()> {
        let mut line = String::new();
        self.reader
            .read_line(&mut line)
            .context("failed to read NATS INFO line")?;
        if !line.starts_with("INFO ") {
            bail!("expected NATS INFO line, received {}", line.trim_end());
        }
        Ok(())
    }

    fn write_line(&mut self, line: &str) -> Result<()> {
        self.writer
            .write_all(line.as_bytes())
            .context("failed to write NATS command")?;
        self.writer
            .write_all(b"\r\n")
            .context("failed to write NATS command terminator")?;
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        self.writer.flush().context("failed to flush NATS client")
    }

    fn next_message(&mut self) -> Result<NatsMessage> {
        loop {
            let mut line = String::new();
            let bytes = self
                .reader
                .read_line(&mut line)
                .context("failed to read NATS protocol line")?;
            if bytes == 0 {
                bail!("NATS connection closed");
            }
            let line = line.trim_end_matches(['\r', '\n']);
            if line == "PING" {
                self.write_line("PONG")?;
                self.flush()?;
                continue;
            }
            if line == "PONG" || line == "+OK" || line.starts_with("INFO ") {
                continue;
            }
            if let Some(message) = self.read_message(line)? {
                return Ok(message);
            }
            if line.starts_with("-ERR") {
                bail!("NATS server error: {line}");
            }
        }
    }

    fn read_message(&mut self, line: &str) -> Result<Option<NatsMessage>> {
        let parts = line.split_whitespace().collect::<Vec<_>>();
        if parts.first().copied() != Some("MSG") {
            return Ok(None);
        }
        if parts.len() != 4 && parts.len() != 5 {
            bail!("invalid NATS MSG line: {line}");
        }
        let subject = parts[1].to_owned();
        let size_index = parts.len() - 1;
        let size = parts[size_index]
            .parse::<usize>()
            .with_context(|| format!("invalid NATS message size in {line}"))?;
        let mut payload = vec![0_u8; size];
        self.reader
            .read_exact(&mut payload)
            .context("failed to read NATS payload")?;
        let mut terminator = [0_u8; 2];
        self.reader
            .read_exact(&mut terminator)
            .context("failed to read NATS payload terminator")?;
        if terminator != *b"\r\n" {
            bail!("invalid NATS payload terminator");
        }
        Ok(Some(NatsMessage { subject, payload }))
    }
}

struct NatsMessage {
    subject: String,
    payload: Vec<u8>,
}

#[derive(Clone, Debug)]
struct ParsedEnvelope {
    meta: EnvelopeMeta,
    packet: Option<MarketDataPacket>,
}

#[derive(Clone, Debug)]
struct EnvelopeMeta {
    feed_id: String,
    exchange: String,
    instrument: InstrumentId,
    channel: String,
    publisher_sequence: Option<u64>,
    publisher_session_id: Option<String>,
    event_ts_ns: Option<u64>,
    received_ts_ns: Option<u64>,
    normalized_ts_ns: Option<u64>,
    published_ts_ns: Option<u64>,
}

fn parse_market_data_envelope(payload: &[u8]) -> Result<Option<ParsedEnvelope>> {
    let value: JsonValue =
        serde_json::from_slice(payload).context("market data envelope is not valid JSON")?;
    if value
        .get("packet_type")
        .or_else(|| value.get("packetType"))
        .and_then(JsonValue::as_str)
        .is_some_and(|packet_type| normalized_token(packet_type) == "heartbeat")
    {
        return Ok(None);
    }

    let exchange = required_string(&value, &["exchange"])?;
    let raw_instrument = required_string(&value, &["instrument"])?;
    let instrument = canonical_instrument(&exchange, &raw_instrument);
    let channel = string_field(&value, &["channel"]).unwrap_or_else(|| "default".to_owned());
    let feed_id = string_field(&value, &["feed_id", "feedId"])
        .unwrap_or_else(|| format!("{instrument}.{channel}"));
    let event_ts_ns = optional_u64(&value, &["event_ts_ns", "eventTsNs"])?;
    let received_ts_ns = optional_u64(&value, &["received_ts_ns", "receivedTsNs"])?;
    let normalized_ts_ns = optional_u64(&value, &["normalized_ts_ns", "normalizedTsNs"])?;
    let published_ts_ns = optional_u64(&value, &["published_ts_ns", "publishedTsNs"])?;
    let timestamp_ns = event_ts_ns
        .or(normalized_ts_ns)
        .or(received_ts_ns)
        .or(published_ts_ns)
        .unwrap_or_else(|| unix_time_ms().saturating_mul(1_000_000) as u64);
    let updates = value
        .get("updates")
        .and_then(JsonValue::as_array)
        .ok_or_else(|| anyhow!("market data envelope must contain an updates array"))?;

    let meta = EnvelopeMeta {
        feed_id,
        exchange,
        instrument: InstrumentId::from(instrument.as_str()),
        channel,
        publisher_sequence: optional_u64(&value, &["publisher_sequence", "publisherSequence"])?,
        publisher_session_id: string_field(&value, &["publisher_session_id", "publisherSessionId"]),
        event_ts_ns,
        received_ts_ns,
        normalized_ts_ns,
        published_ts_ns,
    };

    if updates.is_empty() {
        return Ok(Some(ParsedEnvelope { meta, packet: None }));
    }

    let mut parsed_updates = Vec::with_capacity(updates.len());
    for update in updates {
        parsed_updates.extend(parse_normalized_update(
            update,
            meta.instrument.clone(),
            timestamp_ns,
        )?);
    }

    let packet = if parsed_updates.is_empty() {
        None
    } else {
        Some(MarketDataPacket::new(parsed_updates))
    };
    Ok(Some(ParsedEnvelope { meta, packet }))
}

fn parse_normalized_update(
    value: &JsonValue,
    instrument: InstrumentId,
    timestamp_ns: Timestamp,
) -> Result<Vec<MarketDataUpdate>> {
    let update_type = update_type(value)?;
    match update_type.as_str() {
        "booksnapshot" => {
            let bids = book_levels(value, &["bids"])?;
            let asks = book_levels(value, &["asks"])?;
            let snapshot = BookSnapshot::new(timestamp_ns, instrument, bids, asks);
            Ok(vec![MarketDataUpdate::book_snapshot(snapshot)])
        }
        "bookdelta" => {
            let update = book_update_from_value(value, timestamp_ns)?;
            Ok(vec![MarketDataUpdate::book_update(instrument, update)])
        }
        "orderbookdelta" => {
            let update = order_book_update_from_value(value, timestamp_ns)?;
            Ok(vec![MarketDataUpdate::new(
                algo_mm_engine::MarketUpdateHeader::new(
                    timestamp_ns,
                    instrument,
                    algo_mm_engine::SourceEventType::Generic(
                        algo_mm_engine::GenericSourceEventType::LevelUpdate,
                    ),
                ),
                MarketDataUpdatePayload::Order(OrderUpdate::Change(ChangeOrderUpdate::BookUpdate(
                    update,
                ))),
            )])
        }
        "trade" => {
            let update = TradeUpdate::new(
                timestamp_ns,
                side_from_value(value, &["side", "trade_side", "tradeSide"])?,
                required_f64(value, &["price"])?,
                required_f64(value, &["quantity", "qty", "size"])?,
            );
            Ok(vec![MarketDataUpdate::trade_update(instrument, update)])
        }
        "status" => Ok(Vec::new()),
        other => bail!("unsupported normalized update type {other}"),
    }
}

fn update_type(value: &JsonValue) -> Result<String> {
    let raw = string_field(
        value,
        &[
            "type",
            "kind",
            "update_type",
            "updateType",
            "packet_type",
            "packetType",
        ],
    )
    .ok_or_else(|| anyhow!("normalized update is missing type"))?;
    Ok(normalized_token(&raw))
}

fn normalized_token(value: &str) -> String {
    value
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn book_update_from_value(value: &JsonValue, timestamp_ns: Timestamp) -> Result<BookUpdate> {
    let mut update = BookUpdate::new(
        timestamp_ns,
        side_from_value(value, &["side"])?,
        required_f64(value, &["price"])?,
        optional_f64(value, &["qty_before", "qtyBefore"])?.unwrap_or(0.0),
        required_f64(value, &["qty_after", "qtyAfter", "quantity", "qty", "size"])?,
    );
    if let Some(level) = optional_u64(value, &["level"])? {
        update = update.with_level(level as usize);
    }
    Ok(update)
}

fn order_book_update_from_value(
    value: &JsonValue,
    timestamp_ns: Timestamp,
) -> Result<OrderBookUpdate> {
    let book_update_value = value.get("book_update").or_else(|| value.get("bookUpdate"));
    let book_update = match book_update_value {
        Some(nested) => book_update_from_value(nested, timestamp_ns)?,
        None => book_update_from_value(value, timestamp_ns)?,
    };
    let order_id = required_string(value, &["order_id", "orderId"])?;
    let order_qty_after = required_f64(
        value,
        &[
            "order_qty_after",
            "orderQtyAfter",
            "order_quantity",
            "orderQuantity",
        ],
    )?;
    let mut update = OrderBookUpdate::new(book_update, order_id, order_qty_after);
    let previous_side = optional_side(value, &["previous_order_side", "previousOrderSide"])?;
    let previous_price = optional_f64(value, &["previous_order_price", "previousOrderPrice"])?;
    if let (Some(side), Some(price)) = (previous_side, previous_price) {
        update = update.with_previous_order_location(side, price);
    }
    Ok(update)
}

fn book_levels(value: &JsonValue, keys: &[&str]) -> Result<Vec<FeedBookLevel>> {
    let levels = field(value, keys)
        .and_then(JsonValue::as_array)
        .ok_or_else(|| anyhow!("book snapshot is missing {} levels", keys.join("/")))?;
    levels
        .iter()
        .map(|level| {
            let price = required_f64(level, &["price", "px"])?;
            let quantity = required_f64(level, &["quantity", "qty", "size"])?;
            Ok(FeedBookLevel::aggregate(price, quantity))
        })
        .collect()
}

fn canonical_instrument(exchange: &str, instrument: &str) -> String {
    if instrument.contains('.') {
        instrument.to_owned()
    } else {
        format!(
            "{}.{}",
            exchange.to_ascii_uppercase(),
            instrument.to_ascii_uppercase()
        )
    }
}

fn required_string(value: &JsonValue, keys: &[&str]) -> Result<String> {
    string_field(value, keys).ok_or_else(|| anyhow!("missing string field {}", keys.join("/")))
}

fn string_field(value: &JsonValue, keys: &[&str]) -> Option<String> {
    field(value, keys).and_then(|item| match item {
        JsonValue::String(value) => Some(value.clone()),
        JsonValue::Number(value) => Some(value.to_string()),
        _ => None,
    })
}

fn required_f64(value: &JsonValue, keys: &[&str]) -> Result<f64> {
    optional_f64(value, keys)?.ok_or_else(|| anyhow!("missing numeric field {}", keys.join("/")))
}

fn optional_f64(value: &JsonValue, keys: &[&str]) -> Result<Option<f64>> {
    field(value, keys)
        .map(|item| match item {
            JsonValue::Number(value) => value
                .as_f64()
                .ok_or_else(|| anyhow!("numeric field {} is not an f64", keys.join("/"))),
            JsonValue::String(value) => value
                .parse::<f64>()
                .with_context(|| format!("invalid numeric field {}={value}", keys.join("/"))),
            _ => bail!("field {} must be numeric", keys.join("/")),
        })
        .transpose()
}

fn optional_u64(value: &JsonValue, keys: &[&str]) -> Result<Option<u64>> {
    field(value, keys)
        .map(|item| match item {
            JsonValue::Number(value) => value
                .as_u64()
                .ok_or_else(|| anyhow!("numeric field {} is not a u64", keys.join("/"))),
            JsonValue::String(value) => value
                .parse::<u64>()
                .with_context(|| format!("invalid u64 field {}={value}", keys.join("/"))),
            _ => bail!("field {} must be an unsigned integer", keys.join("/")),
        })
        .transpose()
}

fn side_from_value(value: &JsonValue, keys: &[&str]) -> Result<Side> {
    optional_side(value, keys)?.ok_or_else(|| anyhow!("missing side field {}", keys.join("/")))
}

fn optional_side(value: &JsonValue, keys: &[&str]) -> Result<Option<Side>> {
    string_field(value, keys)
        .map(|side| match normalized_token(&side).as_str() {
            "buy" | "bid" | "b" => Ok(Side::Buy),
            "sell" | "ask" | "a" => Ok(Side::Sell),
            _ => bail!("invalid side {side}"),
        })
        .transpose()
}

fn field<'a>(value: &'a JsonValue, keys: &[&str]) -> Option<&'a JsonValue> {
    keys.iter().find_map(|key| value.get(*key))
}

fn apply_envelope(
    envelope: ParsedEnvelope,
    engine: &mut MarketDataEngine,
    book_depth: usize,
) -> Result<Option<AppliedEnvelope>> {
    engine.ensure_feed(envelope.meta.instrument.clone());
    let Some(packet) = envelope.packet else {
        return Ok(Some(AppliedEnvelope {
            feeds: vec![viewer_feed(envelope.meta)],
            books: Vec::new(),
        }));
    };
    let affected = packet
        .updates()
        .iter()
        .map(|update| update.instrument().clone())
        .collect::<BTreeSet<_>>();

    let cycles = engine.on_packet(packet);
    drop(cycles);
    let before_end = engine.on_before_end_of_packet();
    drop(before_end);
    let after_packet = engine.on_after_packet();
    drop(after_packet);

    let books_by_instrument = engine.aggregate_books();
    let books = affected
        .iter()
        .filter_map(|instrument| books_by_instrument.get(instrument))
        .map(|book| viewer_book(book, &envelope.meta, book_depth))
        .collect::<Vec<_>>();
    Ok(Some(AppliedEnvelope {
        feeds: vec![viewer_feed(envelope.meta)],
        books,
    }))
}

fn viewer_feed(meta: EnvelopeMeta) -> ViewerFeed {
    ViewerFeed {
        feed_id: meta.feed_id,
        instrument: meta.instrument.to_string(),
        exchange: meta.exchange,
        channel: meta.channel,
        publisher_sequence: meta.publisher_sequence,
        publisher_session_id: meta.publisher_session_id,
        event_ts_ns: meta.event_ts_ns,
        received_ts_ns: meta.received_ts_ns,
        normalized_ts_ns: meta.normalized_ts_ns,
        published_ts_ns: meta.published_ts_ns,
    }
}

fn viewer_book(book: &BookEvent, meta: &EnvelopeMeta, depth: usize) -> ViewerBook {
    let bids = book
        .bids
        .iter()
        .take(depth)
        .map(viewer_level)
        .collect::<Vec<_>>();
    let asks = book
        .asks
        .iter()
        .take(depth)
        .map(viewer_level)
        .collect::<Vec<_>>();
    let best_bid = bids.first().cloned();
    let best_ask = asks.first().cloned();
    let (mid, spread_bps) = match (&best_bid, &best_ask) {
        (Some(bid), Some(ask)) if bid.price > 0.0 && ask.price > 0.0 => {
            let mid = (bid.price + ask.price) / 2.0;
            let spread_bps = if mid > 0.0 {
                Some((ask.price - bid.price) / mid * 10_000.0)
            } else {
                None
            };
            (Some(mid), spread_bps)
        }
        _ => (None, None),
    };
    ViewerBook {
        instrument: book.instrument.to_string(),
        bids,
        asks,
        best_bid,
        best_ask,
        mid,
        spread_bps,
        last_update_ns: meta
            .event_ts_ns
            .or(meta.normalized_ts_ns)
            .or(meta.received_ts_ns)
            .or(meta.published_ts_ns),
        publisher_sequence: meta.publisher_sequence,
    }
}

fn viewer_level(level: &BookLevel) -> ViewerLevel {
    ViewerLevel {
        price: level.price,
        quantity: level.quantity,
    }
}

fn serve_http(config: ViewerConfig, shared: SharedState) -> Result<()> {
    let listener = TcpListener::bind(&config.bind_addr)
        .with_context(|| format!("failed to bind {}", config.bind_addr))?;
    let address = listener
        .local_addr()
        .context("failed to read listener address")?;
    println!("market data viewer: http://{address}/");
    for stream in listener.incoming() {
        let stream = stream.context("failed to accept HTTP connection")?;
        let shared = shared.clone();
        thread::spawn(move || {
            if let Err(error) = handle_http_client(stream, shared) {
                eprintln!("market data viewer HTTP error: {error:#}");
            }
        });
    }
    Ok(())
}

fn handle_http_client(mut stream: TcpStream, shared: SharedState) -> Result<()> {
    let request = HttpRequest::read(&stream)?;
    match request.path.as_str() {
        "/" | "/index.html" => send_response(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            INDEX_HTML.as_bytes(),
        ),
        "/state.json" => {
            let body = serde_json::to_vec(&shared.snapshot())?;
            send_response(
                &mut stream,
                "200 OK",
                "application/json; charset=utf-8",
                &body,
            )
        }
        "/events" => send_sse(stream, shared),
        "/healthz" => send_response(&mut stream, "200 OK", "text/plain; charset=utf-8", b"ok\n"),
        _ => send_response(
            &mut stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            b"not found\n",
        ),
    }
}

struct HttpRequest {
    path: String,
}

impl HttpRequest {
    fn read(stream: &TcpStream) -> Result<Self> {
        let mut reader = BufReader::new(stream.try_clone()?);
        let mut first_line = String::new();
        reader
            .read_line(&mut first_line)
            .context("failed to read HTTP request line")?;
        if first_line.trim().is_empty() {
            bail!("empty HTTP request");
        }
        let parts = first_line.split_whitespace().collect::<Vec<_>>();
        if parts.len() < 2 {
            bail!("invalid HTTP request line {}", first_line.trim_end());
        }
        let path = parts[1].split('?').next().unwrap_or(parts[1]).to_owned();
        loop {
            let mut line = String::new();
            reader
                .read_line(&mut line)
                .context("failed to read HTTP header")?;
            if line == "\r\n" || line == "\n" || line.is_empty() {
                break;
            }
        }
        Ok(Self { path })
    }
}

fn send_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .context("failed to write HTTP response headers")?;
    stream
        .write_all(body)
        .context("failed to write HTTP response body")?;
    Ok(())
}

fn send_sse(mut stream: TcpStream, shared: SharedState) -> Result<()> {
    stream
        .set_nodelay(true)
        .context("failed to disable SSE TCP delay")?;
    stream
        .write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nCache-Control: no-store\r\nConnection: keep-alive\r\nX-Accel-Buffering: no\r\n\r\n",
        )
        .context("failed to write SSE headers")?;
    stream
        .write_all(sse_event("snapshot", &shared.snapshot()).as_bytes())
        .context("failed to write initial SSE snapshot")?;
    stream
        .flush()
        .context("failed to flush initial SSE snapshot")?;

    let rx = shared.subscribe();
    let mut pending_event: Option<String> = None;
    let mut last_send = Instant::now()
        .checked_sub(SSE_UPDATE_INTERVAL)
        .unwrap_or_else(Instant::now);
    let mut last_keepalive = Instant::now();
    loop {
        let timeout = if pending_event.is_some() {
            SSE_UPDATE_INTERVAL.saturating_sub(last_send.elapsed())
        } else {
            SSE_KEEPALIVE_INTERVAL.saturating_sub(last_keepalive.elapsed())
        };
        match rx.recv_timeout(timeout) {
            Ok(event) => {
                pending_event = Some(event);
                while let Ok(event) = rx.try_recv() {
                    pending_event = Some(event);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }

        if pending_event.is_some() && last_send.elapsed() >= SSE_UPDATE_INTERVAL {
            let event = pending_event.take().expect("pending event disappeared");
            stream
                .write_all(event.as_bytes())
                .context("failed to write SSE event")?;
            stream.flush().context("failed to flush SSE event")?;
            let now = Instant::now();
            last_send = now;
            last_keepalive = now;
        } else if pending_event.is_none() && last_keepalive.elapsed() >= SSE_KEEPALIVE_INTERVAL {
            stream
                .write_all(b": keepalive\n\n")
                .context("failed to write SSE keepalive")?;
            stream.flush().context("failed to flush SSE keepalive")?;
            last_keepalive = Instant::now();
        }
    }
    Ok(())
}

const INDEX_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Market Data Viewer</title>
<style>
:root {
  color-scheme: light;
  --bg: #f7f8fb;
  --panel: #ffffff;
  --line: #d9dee8;
  --soft-line: #edf0f5;
  --text: #1f2937;
  --muted: #697386;
  --bid: #2563eb;
  --bid-soft: rgba(37, 99, 235, 0.14);
  --ask: #b42318;
  --ask-soft: rgba(180, 35, 24, 0.14);
  --accent: #315c96;
  --accent-soft: #e8f0fb;
  --good: #0f766e;
  --warn: #a16207;
  --button-bg: #ffffff;
  --row-bg: #ffffff;
  --nav-bg: #f4f7fb;
  --shadow: rgba(17, 24, 39, 0.08);
  --level-height: 23px;
}
:root[data-theme="dark"] {
  color-scheme: dark;
  --bg: #0f172a;
  --panel: #111827;
  --line: #334155;
  --soft-line: #243247;
  --text: #e5e7eb;
  --muted: #94a3b8;
  --bid: #93c5fd;
  --bid-soft: rgba(147, 197, 253, 0.16);
  --ask: #fca5a5;
  --ask-soft: rgba(252, 165, 165, 0.16);
  --accent: #93c5fd;
  --accent-soft: #1e3a5f;
  --good: #5eead4;
  --warn: #fbbf24;
  --button-bg: #172033;
  --row-bg: #111827;
  --nav-bg: #172033;
  --shadow: rgba(0, 0, 0, 0.28);
}
* { box-sizing: border-box; }
body {
  margin: 0;
  background: var(--bg);
  color: var(--text);
  font: 13px/1.4 ui-sans-serif, system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
}
header {
  align-items: center;
  background: var(--panel);
  border-bottom: 1px solid var(--line);
  display: grid;
  gap: 12px;
  grid-template-columns: minmax(160px, 1fr) auto auto auto;
  padding: 10px 14px;
  position: sticky;
  top: 0;
  z-index: 4;
}
h1 {
  font-size: 15px;
  font-weight: 650;
  margin: 0;
}
button, input {
  font: inherit;
}
button {
  align-items: center;
  background: var(--button-bg);
  border: 1px solid var(--line);
  border-radius: 6px;
  color: var(--text);
  cursor: pointer;
  display: inline-flex;
  height: 32px;
  justify-content: center;
  min-width: 34px;
  padding: 0 10px;
}
button:hover { background: var(--accent-soft); border-color: var(--accent); }
input {
  background: var(--button-bg);
  border: 1px solid var(--line);
  border-radius: 6px;
  color: var(--text);
  height: 32px;
  min-width: 18ch;
  padding: 0 9px;
}
.levels-control {
  align-items: center;
  color: var(--muted);
  display: flex;
  gap: 7px;
  white-space: nowrap;
}
.levels-input {
  min-width: 0;
  text-align: right;
  width: 74px;
}
.add-form {
  align-items: center;
  display: flex;
  gap: 7px;
}
.status {
  align-items: center;
  color: var(--muted);
  display: flex;
  gap: 8px;
  justify-content: flex-end;
  min-width: 0;
}
.status-dot {
  background: var(--warn);
  border-radius: 999px;
  height: 8px;
  width: 8px;
}
.status-dot.connected { background: var(--good); }
.theme-toggle {
  font-size: 16px;
  font-weight: 700;
  width: 34px;
}
main {
  padding: 12px;
}
.available {
  display: grid;
  gap: 6px;
  margin-bottom: 12px;
}
.asset-selector, .feed-selector {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
.asset-chip {
  background: var(--button-bg);
  border: 1px solid var(--line);
  border-radius: 6px;
  color: var(--text);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
  font-weight: 750;
  height: 28px;
  min-width: 58px;
}
.asset-chip.selected {
  background: var(--accent-soft);
  border-color: var(--accent);
}
.feed-chip {
  background: var(--nav-bg);
  border: 1px solid var(--line);
  border-radius: 999px;
  color: var(--text);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 11px;
  height: 25px;
  padding: 0 9px;
}
.ladders {
  align-items: start;
  display: grid;
  gap: 12px;
  grid-template-columns: repeat(auto-fill, minmax(340px, 340px));
  overflow-x: auto;
}
.empty {
  align-items: center;
  border: 1px dashed var(--line);
  border-radius: 8px;
  color: var(--muted);
  display: flex;
  height: 120px;
  justify-content: center;
  max-width: 420px;
}
.ladder {
  background: var(--panel);
  border: 1px solid var(--line);
  border-radius: 8px;
  box-shadow: 0 1px 2px var(--shadow);
  min-width: 0;
  overflow: hidden;
  width: 100%;
}
.ladder-header {
  align-items: center;
  border-bottom: 1px solid var(--line);
  display: grid;
  gap: 8px;
  grid-template-columns: 1fr auto;
  padding: 9px 10px;
}
.instrument {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 13px;
  font-weight: 750;
  overflow-wrap: anywhere;
}
.ladder-meta {
  color: var(--muted);
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  grid-column: 1 / -1;
}
.remove {
  height: 26px;
  min-width: 28px;
  padding: 0;
}
.book-table {
  border-collapse: separate;
  border-spacing: 0;
  table-layout: fixed;
  width: 100%;
}
.book-table th {
  background: var(--nav-bg);
  color: var(--muted);
  font-size: 11px;
  font-weight: 650;
  height: 25px;
}
.book-table th, .book-table td {
  border-bottom: 1px solid var(--soft-line);
  font-variant-numeric: tabular-nums;
  overflow: hidden;
  padding: 2px 7px;
  text-align: right;
  white-space: nowrap;
}
.book-table td {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  height: var(--level-height);
}
.qty { width: 34%; }
.price { width: 34%; }
.depth { position: relative; width: 32%; }
.bar {
  bottom: 4px;
  opacity: 0.88;
  position: absolute;
  right: 7px;
  top: 4px;
}
.ask-row .bar { background: var(--ask-soft); }
.bid-row .bar { background: var(--bid-soft); }
.ask-row .price { color: var(--ask); }
.bid-row .price { color: var(--bid); }
.mid-row td {
  background: var(--nav-bg);
  color: var(--muted);
  font-family: ui-sans-serif, system-ui, sans-serif;
  font-size: 11px;
  height: 28px;
  text-align: center;
}
.waiting {
  color: var(--muted);
  padding: 24px 10px;
  text-align: center;
}
@media (max-width: 720px) {
  header {
    grid-template-columns: 1fr auto;
  }
  .add-form, .levels-control, .status {
    grid-column: 1 / -1;
    justify-content: flex-start;
  }
  .ladders {
    grid-template-columns: minmax(0, 1fr);
  }
  .ladder {
    width: 100%;
  }
}
</style>
</head>
<body>
<header>
  <h1>Market Data Viewer</h1>
  <form class="add-form" id="add-form">
    <input id="instrument-input" list="feed-options" autocomplete="off" placeholder="KURU.MONUSDC">
    <datalist id="feed-options"></datalist>
    <button type="submit" title="Add ladder" aria-label="Add ladder">+</button>
  </form>
  <label class="levels-control" title="Max book levels">
    Levels
    <input class="levels-input" id="levels-input" type="number" min="1" max="200" step="1" inputmode="numeric" aria-label="Max book levels">
  </label>
  <div class="status">
    <span class="status-dot" id="status-dot"></span>
    <span id="status-text">starting</span>
    <button class="theme-toggle" id="theme-toggle" title="Toggle dark mode" aria-label="Toggle dark mode">◐</button>
  </div>
</header>
<main>
  <div class="available" id="available"></div>
  <div class="ladders" id="ladders"></div>
</main>
<script>
const URL_PARAM_LEVELS = "levels";
const URL_PARAM_MARKETS = "markets";
const books = new Map();
const feeds = new Map();
const ladders = new Set(initialMarkets());
const MIN_LEVELS = 1;
const MAX_LEVELS = 200;
let latestStatus = { connection: "starting", message: "starting" };
let serverBookDepth = 50;
let maxLevels = initialMaxLevels();
let maxLevelsIsUserSet = maxLevels != null;
let selectedAsset = "";
let renderedAvailableKey = "";
let renderedDatalistKey = "";
let pendingAvailableRender = false;
let emptyLaddersRendered = false;

const ASSET_GROUPS = [
  { key: "BTC", aliases: ["BTC"] },
  { key: "ETH", aliases: ["ETH", "WETH"] },
  { key: "MON", aliases: ["MON"] },
  { key: "GOLD", aliases: ["GOLD", "XAU", "XAUT", "XAUT0"] },
];

const els = {
  form: document.getElementById("add-form"),
  input: document.getElementById("instrument-input"),
  options: document.getElementById("feed-options"),
  levelsInput: document.getElementById("levels-input"),
  available: document.getElementById("available"),
  ladders: document.getElementById("ladders"),
  statusText: document.getElementById("status-text"),
  statusDot: document.getElementById("status-dot"),
  themeToggle: document.getElementById("theme-toggle"),
};

function applyTheme(theme) {
  document.documentElement.dataset.theme = theme;
}

els.themeToggle.addEventListener("click", () => {
  const current = document.documentElement.dataset.theme === "dark" ? "dark" : "light";
  applyTheme(current === "dark" ? "light" : "dark");
});
applyTheme("light");

els.levelsInput.value = String(maxLevels || serverBookDepth);

els.levelsInput.addEventListener("input", () => {
  maxLevels = parseMaxLevels(els.levelsInput.value) || MIN_LEVELS;
  maxLevelsIsUserSet = true;
  els.levelsInput.value = String(maxLevels);
  syncUrlParams();
  renderLadders();
});

els.form.addEventListener("submit", event => {
  event.preventDefault();
  const instrument = canonicalInstrument(els.input.value);
  if (!instrument) return;
  ladders.add(instrument);
  els.input.value = "";
  syncUrlParams();
  renderLadders();
});

els.input.addEventListener("blur", () => {
  if (pendingAvailableRender) {
    renderAvailable();
  }
});

els.available.addEventListener("click", event => {
  const assetButton = event.target.closest("button[data-asset]");
  if (assetButton) {
    selectedAsset = assetButton.dataset.asset;
    renderAvailable();
    return;
  }
  const button = event.target.closest("button[data-feed]");
  if (!button) return;
  ladders.add(button.dataset.feed);
  syncUrlParams();
  renderLadders();
});

els.ladders.addEventListener("pointerdown", event => {
  if (event.button !== 0) return;
  removeLadderFromEvent(event);
});

els.ladders.addEventListener("click", event => {
  removeLadderFromEvent(event);
});

function canonicalInstrument(value) {
  return String(value || "").trim().toUpperCase();
}

function applySnapshot(snapshot) {
  serverBookDepth = parseMaxLevels(snapshot.book_depth) || serverBookDepth;
  if (!maxLevelsIsUserSet) {
    maxLevels = serverBookDepth;
    els.levelsInput.value = String(maxLevels);
    if (ladders.size > 0 && !urlHasParam(URL_PARAM_LEVELS)) {
      syncUrlParams();
    }
  }
  latestStatus = snapshot.status || latestStatus;
  for (const feed of snapshot.feeds || []) {
    feeds.set(feed.instrument, feed);
  }
  for (const book of snapshot.books || []) {
    books.set(book.instrument, book);
    if (!feeds.has(book.instrument)) {
      feeds.set(book.instrument, { instrument: book.instrument, feed_id: book.instrument, channel: "default" });
    }
  }
  render();
}

function render() {
  renderStatus();
  renderAvailable();
  renderLadders();
}

function renderStatus() {
  const label = latestStatus.connection || "unknown";
  els.statusText.textContent = `${label}: ${latestStatus.message || ""}`;
  els.statusDot.classList.toggle("connected", label === "connected");
}

function renderAvailable() {
  const instruments = Array.from(feeds.keys()).sort();
  const feedListKey = instruments.join("\n");
  if (feedListKey !== renderedDatalistKey && document.activeElement === els.input) {
    pendingAvailableRender = true;
  } else if (feedListKey !== renderedDatalistKey) {
    els.options.innerHTML = instruments.map(instrument => `<option value="${escapeHtml(instrument)}"></option>`).join("");
    renderedDatalistKey = feedListKey;
    pendingAvailableRender = false;
  }

  const availableKey = `${selectedAsset}\n${feedListKey}`;
  if (availableKey === renderedAvailableKey) return;
  const group = ASSET_GROUPS.find(item => item.key === selectedAsset);
  const feedButtons = group
    ? instruments
        .filter(instrument => instrumentMatchesAsset(instrument, group))
        .map(instrument => `<button class="feed-chip" type="button" data-feed="${escapeHtml(instrument)}">${escapeHtml(instrument)}</button>`)
        .join("")
    : "";
  els.available.innerHTML = `<div class="asset-selector" aria-label="Asset">
    ${ASSET_GROUPS.map(item => {
      const selected = item.key === selectedAsset;
      return `<button class="asset-chip${selected ? " selected" : ""}" type="button" data-asset="${item.key}" aria-pressed="${selected}">${item.key}</button>`;
    }).join("")}
  </div><div class="feed-selector">${feedButtons}</div>`;
  renderedAvailableKey = availableKey;
}

function instrumentMatchesAsset(instrument, group) {
  const symbol = instrumentSymbol(instrument);
  return group.aliases.some(alias => symbol.startsWith(alias));
}

function instrumentSymbol(instrument) {
  const normalized = canonicalInstrument(instrument);
  const dot = normalized.indexOf(".");
  return dot >= 0 ? normalized.slice(dot + 1) : normalized;
}

function renderLadders() {
  const instruments = Array.from(ladders);
  if (instruments.length === 0) {
    if (!emptyLaddersRendered) {
      els.ladders.innerHTML = `<div class="empty">0 ladders</div>`;
      emptyLaddersRendered = true;
    }
    return;
  }
  emptyLaddersRendered = false;
  els.ladders.innerHTML = instruments.map(renderLadder).join("");
}

function removeLadderFromEvent(event) {
  const button = event.target.closest("button.remove[data-instrument]");
  if (!button) return;
  event.preventDefault();
  event.stopPropagation();
  ladders.delete(button.dataset.instrument);
  syncUrlParams();
  renderLadders();
}

function renderLadder(instrument) {
  const book = books.get(instrument);
  const feed = feeds.get(instrument) || {};
  const meta = [
    feed.channel || "default",
    book?.publisher_sequence != null ? `seq ${book.publisher_sequence}` : null,
    book?.spread_bps != null ? `${formatNumber(book.spread_bps, 2)} bps` : null,
    book?.mid != null ? `mid ${formatPrice(book.mid)}` : null,
  ].filter(Boolean).join(" · ");
  const body = book ? renderBookRows(book) : `<div class="waiting">waiting for data</div>`;
  return `<section class="ladder">
    <div class="ladder-header">
      <div class="instrument">${escapeHtml(instrument)}</div>
      <button class="remove" type="button" data-instrument="${escapeHtml(instrument)}" title="Remove ladder" aria-label="Remove ladder">×</button>
      <div class="ladder-meta">${escapeHtml(meta || feed.feed_id || "")}</div>
    </div>
    ${body}
  </section>`;
}

function renderBookRows(book) {
  const depth = maxLevels || serverBookDepth;
  const asks = (book.asks || []).slice(0, depth).reverse();
  const bids = (book.bids || []).slice(0, depth);
  const maxQty = Math.max(1, ...asks.map(l => l.quantity || 0), ...bids.map(l => l.quantity || 0));
  return `<table class="book-table">
    <thead><tr><th class="qty">Qty</th><th class="price">Price</th><th class="depth">Depth</th></tr></thead>
    <tbody>
      ${asks.map(level => renderLevel(level, maxQty, "ask-row")).join("")}
      <tr class="mid-row"><td colspan="3">${midLabel(book)}</td></tr>
      ${bids.map(level => renderLevel(level, maxQty, "bid-row")).join("")}
    </tbody>
  </table>`;
}

function renderLevel(level, maxQty, cls) {
  const width = Math.max(2, Math.min(100, (Number(level.quantity || 0) / maxQty) * 100));
  return `<tr class="${cls}">
    <td class="qty">${formatQuantity(level.quantity)}</td>
    <td class="price">${formatPrice(level.price)}</td>
    <td class="depth"><span class="bar" style="width:${width}%"></span></td>
  </tr>`;
}

function midLabel(book) {
  const parts = [];
  if (book.spread_bps != null) parts.push(`${formatNumber(book.spread_bps, 2)} bps`);
  if (book.mid != null) parts.push(`mid ${formatPrice(book.mid)}`);
  return escapeHtml(parts.join(" · ") || "spread");
}

function formatPrice(value) {
  return formatNumber(value, priceDecimals(value));
}

function formatQuantity(value) {
  return formatNumber(value, quantityDecimals(value));
}

function formatNumber(value, decimals) {
  if (!Number.isFinite(Number(value))) return "";
  return Number(value).toFixed(decimals).replace(/[.]?0+$/, "");
}

function priceDecimals(value) {
  const abs = Math.abs(Number(value));
  if (abs >= 1000) return 2;
  if (abs >= 1) return 5;
  return 8;
}

function quantityDecimals(value) {
  const abs = Math.abs(Number(value));
  if (abs >= 1000) return 1;
  if (abs >= 1) return 4;
  return 6;
}

function initialMaxLevels() {
  return parseMaxLevels(new URLSearchParams(window.location.search).get(URL_PARAM_LEVELS));
}

function initialMarkets() {
  const params = new URLSearchParams(window.location.search);
  const rawMarkets = [
    params.get(URL_PARAM_MARKETS) || "",
    ...params.getAll("market"),
  ];
  return rawMarkets
    .flatMap(value => String(value).split(","))
    .map(canonicalInstrument)
    .filter(Boolean);
}

function parseMaxLevels(value) {
  const parsed = Number.parseInt(String(value ?? ""), 10);
  if (!Number.isFinite(parsed)) return null;
  return Math.max(MIN_LEVELS, Math.min(MAX_LEVELS, parsed));
}

function syncUrlParams() {
  const url = new URL(window.location.href);
  const levels = maxLevels || serverBookDepth;
  if (levels) {
    url.searchParams.set(URL_PARAM_LEVELS, String(levels));
  }
  const markets = Array.from(ladders);
  if (markets.length > 0) {
    url.searchParams.set(URL_PARAM_MARKETS, markets.join(","));
  } else {
    url.searchParams.delete(URL_PARAM_MARKETS);
  }
  url.searchParams.delete("market");
  if (url.href !== window.location.href) {
    window.history.replaceState(null, "", url);
  }
}

function urlHasParam(name) {
  return new URLSearchParams(window.location.search).has(name);
}

function escapeHtml(value) {
  return String(value ?? "").replace(/[&<>"']/g, ch => ({
    "&": "&amp;",
    "<": "&lt;",
    ">": "&gt;",
    "\"": "&quot;",
    "'": "&#39;",
  }[ch]));
}

const events = new EventSource("/events");
events.addEventListener("snapshot", event => applySnapshot(JSON.parse(event.data)));
events.addEventListener("books", event => applySnapshot(JSON.parse(event.data)));
events.addEventListener("status", event => applySnapshot(JSON.parse(event.data)));
events.onerror = () => {
  latestStatus = { connection: "disconnected", message: "event stream reconnecting" };
  renderStatus();
};
</script>
</body>
</html>
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_book_snapshot_envelope() {
        let payload = json!({
            "schema_version": 1,
            "feed_id": "KURU.MONUSDC.default",
            "exchange": "KURU",
            "instrument": "MONUSDC",
            "channel": "default",
            "publisher_sequence": 7,
            "publisher_session_id": "session-1",
            "packet_type": "Data",
            "event_ts_ns": 1780000000000000000_u64,
            "received_ts_ns": 1780000000000000100_u64,
            "updates": [{
                "type": "BookSnapshot",
                "bids": [{"price": 1.01, "quantity": 10.0}],
                "asks": [{"price": 1.02, "quantity": 11.0}]
            }]
        });

        let parsed = parse_market_data_envelope(payload.to_string().as_bytes())
            .unwrap()
            .unwrap();
        assert_eq!(parsed.meta.instrument.as_str(), "KURU.MONUSDC");
        assert_eq!(parsed.meta.publisher_sequence, Some(7));
        let packet = parsed.packet.unwrap();
        assert_eq!(packet.len(), 1);
        assert_eq!(packet.instrument().as_str(), "KURU.MONUSDC");
        let snapshot = packet.updates()[0].as_book_snapshot().unwrap();
        assert_eq!(snapshot.bids[0].price, 1.01);
        assert_eq!(snapshot.asks[0].quantity(), 11.0);
    }

    #[test]
    fn applies_delta_through_market_data_engine() {
        let registry = SignalRegistry::with_builtins();
        let valuation = ValuationRuntime::from_configs(&[], &registry).unwrap();
        let mut engine = MarketDataEngine::new(valuation, Vec::<InstrumentId>::new());
        let payload = json!({
            "schema_version": 1,
            "feed_id": "COINBASE.MONUSD.default",
            "exchange": "COINBASE",
            "instrument": "MONUSD",
            "channel": "default",
            "event_ts_ns": 1780000000000000000_u64,
            "updates": [{
                "type": "BookDelta",
                "side": "bid",
                "price": 1.25,
                "qty_after": 3.0
            }]
        });
        let envelope = parse_market_data_envelope(payload.to_string().as_bytes())
            .unwrap()
            .unwrap();
        let applied = apply_envelope(envelope, &mut engine, 10).unwrap().unwrap();

        assert_eq!(applied.books.len(), 1);
        assert_eq!(applied.books[0].instrument, "COINBASE.MONUSD");
        assert_eq!(applied.books[0].bids[0].price, 1.25);
        assert_eq!(applied.books[0].bids[0].quantity, 3.0);
    }

    #[test]
    fn parses_cli_subjects_and_nats_url() {
        let config = ViewerConfig::from_env_and_args([
            "--bind".to_owned(),
            "0.0.0.0:9000".to_owned(),
            "--nats-url".to_owned(),
            "nats://localhost:4222".to_owned(),
            "--clear-subjects".to_owned(),
            "--subject".to_owned(),
            "md.kuru.monusdc.default".to_owned(),
            "--book-depth".to_owned(),
            "25".to_owned(),
        ])
        .unwrap();

        assert_eq!(config.bind_addr, "0.0.0.0:9000");
        assert_eq!(config.nats_addr, "localhost:4222");
        assert_eq!(config.subjects, vec!["md.kuru.monusdc.default"]);
        assert_eq!(config.book_depth, 25);
    }
}
