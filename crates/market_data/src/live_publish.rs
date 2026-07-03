use algo_mm_core::Side;
use serde_json::{Value as JsonValue, json};
use std::{
    env,
    io::{BufRead, BufReader, Write},
    net::TcpStream,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const DEFAULT_NATS_QUEUE_CAPACITY: usize = 8192;
const DEFAULT_CHANNEL: &str = "default";

#[derive(Clone)]
pub struct BestEffortNatsPublisher {
    inner: Option<Arc<PublisherInner>>,
}

struct PublisherInner {
    sender: SyncSender<PublishMessage>,
    dropped_messages: AtomicU64,
}

struct PublishMessage {
    subject: String,
    payload: Vec<u8>,
}

impl BestEffortNatsPublisher {
    pub fn from_env(name: &str) -> Self {
        let Some(url) = env_var_any(&["MARKET_DATA_NATS_URL", "NATS_URL", "NATS_ADDR"]) else {
            return Self::disabled();
        };
        let addr = match nats_addr_from_url(&url) {
            Ok(addr) => addr,
            Err(error) => {
                eprintln!("live market-data NATS disabled: invalid address {url}: {error}");
                return Self::disabled();
            }
        };
        let queue_capacity = env::var("MARKET_DATA_NATS_QUEUE_CAPACITY")
            .ok()
            .and_then(|value| value.parse::<usize>().ok())
            .filter(|value| *value > 0)
            .unwrap_or(DEFAULT_NATS_QUEUE_CAPACITY);
        let (sender, receiver) = mpsc::sync_channel(queue_capacity);
        let client_name = format!("algo-mm-{name}");
        let thread_name = format!("live-nats-{name}");
        match thread::Builder::new().name(thread_name).spawn(move || {
            publisher_loop(addr, client_name, receiver);
        }) {
            Ok(_) => Self {
                inner: Some(Arc::new(PublisherInner {
                    sender,
                    dropped_messages: AtomicU64::new(0),
                })),
            },
            Err(error) => {
                eprintln!("live market-data NATS disabled: failed to spawn publisher: {error}");
                Self::disabled()
            }
        }
    }

    pub fn disabled() -> Self {
        Self { inner: None }
    }

    pub fn publish_envelope(&self, meta: LiveEnvelopeMeta, updates: Vec<LiveMarketDataUpdate>) {
        let Some(inner) = &self.inner else {
            return;
        };
        let subject = market_data_subject(&meta.exchange, &meta.instrument, &meta.channel);
        let payload = match serde_json::to_vec(&market_data_envelope(meta, updates)) {
            Ok(payload) => payload,
            Err(error) => {
                eprintln!("failed to serialize live market-data envelope: {error}");
                return;
            }
        };
        match inner.sender.try_send(PublishMessage { subject, payload }) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                let dropped = inner.dropped_messages.fetch_add(1, Ordering::Relaxed) + 1;
                if dropped == 1 || dropped.is_power_of_two() {
                    eprintln!("dropped {dropped} live market-data NATS messages");
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LiveEnvelopeMeta {
    pub exchange: String,
    pub instrument: String,
    pub market_type: Option<String>,
    pub channel: String,
    pub publisher_sequence: u64,
    pub publisher_session_id: String,
    pub event_ts_ns: u64,
    pub received_ts_ns: u64,
    pub normalized_ts_ns: u64,
    pub source_sequence: Option<i64>,
}

impl LiveEnvelopeMeta {
    pub fn new(
        exchange: impl Into<String>,
        instrument: impl Into<String>,
        publisher_sequence: i64,
        publisher_session_id: impl Into<String>,
        event_ts_ns: i64,
        received_ts_ns: i64,
    ) -> Self {
        let event_ts_ns = ns_i64_to_u64(event_ts_ns);
        let received_ts_ns = ns_i64_to_u64(received_ts_ns);
        Self {
            exchange: exchange.into(),
            instrument: instrument.into(),
            market_type: None,
            channel: DEFAULT_CHANNEL.to_string(),
            publisher_sequence: publisher_sequence.max(0) as u64,
            publisher_session_id: publisher_session_id.into(),
            event_ts_ns,
            received_ts_ns,
            normalized_ts_ns: event_ts_ns,
            source_sequence: None,
        }
    }

    pub fn with_market_type(mut self, market_type: impl Into<String>) -> Self {
        self.market_type = Some(market_type.into());
        self
    }

    pub fn with_source_sequence(mut self, source_sequence: Option<i64>) -> Self {
        self.source_sequence = source_sequence;
        self
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum LiveMarketDataUpdate {
    BookSnapshot {
        bids: Vec<LiveBookLevel>,
        asks: Vec<LiveBookLevel>,
    },
    BookDelta {
        side: LiveSide,
        price: f64,
        qty_before: Option<f64>,
        qty_after: f64,
        level: Option<u64>,
    },
    OrderBookDelta {
        side: LiveSide,
        price: f64,
        qty_before: Option<f64>,
        qty_after: f64,
        order_id: String,
        order_qty_after: f64,
        previous_order_side: Option<LiveSide>,
        previous_order_price: Option<f64>,
    },
    Trade {
        side: LiveSide,
        price: f64,
        quantity: f64,
        trade_id: Option<String>,
    },
    Status {
        message: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveSide {
    Buy,
    Sell,
}

impl From<Side> for LiveSide {
    fn from(side: Side) -> Self {
        match side {
            Side::Buy => Self::Buy,
            Side::Sell => Self::Sell,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LiveBookLevel {
    pub price: f64,
    pub quantity: f64,
}

impl LiveBookLevel {
    pub fn new(price: f64, quantity: f64) -> Self {
        Self { price, quantity }
    }
}

pub fn new_publisher_session_id(prefix: &str) -> String {
    format!(
        "{}-{}-{}",
        subject_token(prefix),
        std::process::id(),
        now_unix_nanos()
    )
}

pub fn market_data_subject(exchange: &str, instrument: &str, channel: &str) -> String {
    format!(
        "md.{}.{}.{}",
        subject_token(exchange),
        subject_token(instrument),
        subject_token(channel)
    )
}

pub fn nats_addr_from_url(value: &str) -> Result<String, String> {
    let raw = value.trim();
    if raw.is_empty() {
        return Err("address is empty".to_string());
    }
    let stripped = raw
        .strip_prefix("nats://")
        .or_else(|| raw.strip_prefix("tcp://"))
        .unwrap_or(raw);
    if stripped.starts_with("tls://") {
        return Err("tls:// URLs are not supported by the built-in publisher".to_string());
    }
    let without_path = stripped.split('/').next().unwrap_or(stripped);
    if without_path.is_empty() {
        return Err("address must include host:port".to_string());
    }
    Ok(without_path.to_string())
}

fn publisher_loop(addr: String, client_name: String, receiver: Receiver<PublishMessage>) {
    let mut reconnect_delay = Duration::from_millis(250);
    loop {
        match NatsPublishClient::connect(&addr, &client_name) {
            Ok(mut client) => {
                reconnect_delay = Duration::from_millis(250);
                loop {
                    match receiver.recv() {
                        Ok(message) => {
                            if let Err(error) = client.publish(&message.subject, &message.payload) {
                                eprintln!("live market-data NATS publish failed: {error}");
                                break;
                            }
                        }
                        Err(_) => return,
                    }
                }
            }
            Err(error) => {
                eprintln!("live market-data NATS connect failed: {error}");
                thread::sleep(reconnect_delay);
                reconnect_delay = (reconnect_delay * 2).min(Duration::from_secs(10));
            }
        }
    }
}

struct NatsPublishClient {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
}

impl NatsPublishClient {
    fn connect(addr: &str, client_name: &str) -> std::io::Result<Self> {
        let stream = TcpStream::connect(addr)?;
        stream.set_nodelay(true)?;
        let writer = stream.try_clone()?;
        let mut client = Self {
            reader: BufReader::new(stream),
            writer,
        };
        client.read_info_line()?;
        client.write_line(&format!(
            r#"CONNECT {{"verbose":false,"pedantic":false,"name":"{client_name}"}}"#
        ))?;
        client.write_line("PING")?;
        client.writer.flush()?;
        Ok(client)
    }

    fn read_info_line(&mut self) -> std::io::Result<()> {
        let mut line = String::new();
        self.reader.read_line(&mut line)?;
        Ok(())
    }

    fn publish(&mut self, subject: &str, payload: &[u8]) -> std::io::Result<()> {
        write!(self.writer, "PUB {subject} {}\r\n", payload.len())?;
        self.writer.write_all(payload)?;
        self.writer.write_all(b"\r\n")?;
        Ok(())
    }

    fn write_line(&mut self, line: &str) -> std::io::Result<()> {
        self.writer.write_all(line.as_bytes())?;
        self.writer.write_all(b"\r\n")
    }
}

fn market_data_envelope(meta: LiveEnvelopeMeta, updates: Vec<LiveMarketDataUpdate>) -> JsonValue {
    let mut source = serde_json::Map::new();
    if let Some(source_sequence) = meta.source_sequence {
        source.insert("source_sequence".to_string(), json!(source_sequence));
    }
    let feed_instrument = if meta.instrument.contains('.') {
        meta.instrument.to_ascii_uppercase()
    } else {
        format!(
            "{}.{}",
            meta.exchange.to_ascii_uppercase(),
            meta.instrument.to_ascii_uppercase()
        )
    };
    json!({
        "schema_version": 1,
        "feed_id": format!("{}.{}", feed_instrument, meta.channel),
        "exchange": meta.exchange.to_ascii_uppercase(),
        "instrument": meta.instrument,
        "market_type": meta.market_type,
        "channel": meta.channel,
        "publisher_sequence": meta.publisher_sequence,
        "publisher_session_id": meta.publisher_session_id,
        "packet_type": "Data",
        "event_ts_ns": meta.event_ts_ns,
        "received_ts_ns": meta.received_ts_ns,
        "normalized_ts_ns": meta.normalized_ts_ns,
        "published_ts_ns": now_unix_nanos(),
        "source": JsonValue::Object(source),
        "updates": updates.into_iter().map(update_json).collect::<Vec<_>>(),
    })
}

fn update_json(update: LiveMarketDataUpdate) -> JsonValue {
    match update {
        LiveMarketDataUpdate::BookSnapshot { bids, asks } => json!({
            "type": "BookSnapshot",
            "bids": bids.into_iter().map(level_json).collect::<Vec<_>>(),
            "asks": asks.into_iter().map(level_json).collect::<Vec<_>>(),
        }),
        LiveMarketDataUpdate::BookDelta {
            side,
            price,
            qty_before,
            qty_after,
            level,
        } => {
            let mut value = serde_json::Map::new();
            value.insert("type".to_string(), json!("BookDelta"));
            value.insert("side".to_string(), json!(side.as_str()));
            value.insert("price".to_string(), json!(price));
            if let Some(qty_before) = qty_before {
                value.insert("qty_before".to_string(), json!(qty_before));
            }
            value.insert("qty_after".to_string(), json!(qty_after));
            if let Some(level) = level {
                value.insert("level".to_string(), json!(level));
            }
            JsonValue::Object(value)
        }
        LiveMarketDataUpdate::OrderBookDelta {
            side,
            price,
            qty_before,
            qty_after,
            order_id,
            order_qty_after,
            previous_order_side,
            previous_order_price,
        } => {
            let mut value = serde_json::Map::new();
            value.insert("type".to_string(), json!("OrderBookDelta"));
            value.insert("side".to_string(), json!(side.as_str()));
            value.insert("price".to_string(), json!(price));
            if let Some(qty_before) = qty_before {
                value.insert("qty_before".to_string(), json!(qty_before));
            }
            value.insert("qty_after".to_string(), json!(qty_after));
            value.insert("order_id".to_string(), json!(order_id));
            value.insert("order_qty_after".to_string(), json!(order_qty_after));
            if let Some(previous_order_side) = previous_order_side {
                value.insert(
                    "previous_order_side".to_string(),
                    json!(previous_order_side.as_str()),
                );
            }
            if let Some(previous_order_price) = previous_order_price {
                value.insert(
                    "previous_order_price".to_string(),
                    json!(previous_order_price),
                );
            }
            JsonValue::Object(value)
        }
        LiveMarketDataUpdate::Trade {
            side,
            price,
            quantity,
            trade_id,
        } => {
            let mut value = serde_json::Map::new();
            value.insert("type".to_string(), json!("Trade"));
            value.insert("side".to_string(), json!(side.as_str()));
            value.insert("price".to_string(), json!(price));
            value.insert("quantity".to_string(), json!(quantity));
            if let Some(trade_id) = trade_id {
                value.insert("trade_id".to_string(), json!(trade_id));
            }
            JsonValue::Object(value)
        }
        LiveMarketDataUpdate::Status { message } => json!({
            "type": "Status",
            "message": message,
        }),
    }
}

fn level_json(level: LiveBookLevel) -> JsonValue {
    json!({
        "price": level.price,
        "quantity": level.quantity,
    })
}

fn subject_token(value: &str) -> String {
    let token = value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim_matches('_')
        .to_string();
    if token.is_empty() {
        "unknown".to_string()
    } else {
        token
    }
}

impl LiveSide {
    fn as_str(self) -> &'static str {
        match self {
            Self::Buy => "buy",
            Self::Sell => "sell",
        }
    }
}

fn ns_i64_to_u64(value: i64) -> u64 {
    value.max(0) as u64
}

fn now_unix_nanos() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        .min(u64::MAX as u128) as u64
}

fn env_var_any(names: &[&str]) -> Option<String> {
    names
        .iter()
        .find_map(|name| env::var(name).ok())
        .filter(|value| !value.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nats_addresses() {
        assert_eq!(
            nats_addr_from_url("nats://127.0.0.1:4222").unwrap(),
            "127.0.0.1:4222"
        );
        assert_eq!(
            nats_addr_from_url("127.0.0.1:4222").unwrap(),
            "127.0.0.1:4222"
        );
        assert!(nats_addr_from_url("").is_err());
        assert!(nats_addr_from_url("tls://127.0.0.1:4222").is_err());
    }

    #[test]
    fn builds_sanitized_subjects() {
        assert_eq!(
            market_data_subject("OKX", "MON-USDT-SWAP", "default"),
            "md.okx.mon_usdt_swap.default"
        );
    }

    #[test]
    fn serializes_viewer_compatible_envelope() {
        let envelope = market_data_envelope(
            LiveEnvelopeMeta::new("coinbase", "MONUSD", 7, "session-1", 11, 12)
                .with_market_type("spot")
                .with_source_sequence(Some(99)),
            vec![
                LiveMarketDataUpdate::BookDelta {
                    side: LiveSide::Buy,
                    price: 1.23,
                    qty_before: None,
                    qty_after: 4.56,
                    level: Some(0),
                },
                LiveMarketDataUpdate::Trade {
                    side: LiveSide::Sell,
                    price: 1.24,
                    quantity: 3.0,
                    trade_id: Some("abc".to_string()),
                },
            ],
        );
        assert_eq!(envelope["schema_version"], json!(1));
        assert_eq!(envelope["feed_id"], json!("COINBASE.MONUSD.default"));
        assert_eq!(envelope["updates"][0]["type"], json!("BookDelta"));
        assert_eq!(envelope["updates"][0]["qty_after"], json!(4.56));
        assert_eq!(envelope["updates"][1]["quantity"], json!(3.0));
    }

    #[test]
    fn serializes_order_book_delta() {
        let envelope = market_data_envelope(
            LiveEnvelopeMeta::new("kuru", "MONUSDC", 1, "session-1", 11, 12),
            vec![LiveMarketDataUpdate::OrderBookDelta {
                side: LiveSide::Buy,
                price: 1.0,
                qty_before: None,
                qty_after: 2.0,
                order_id: "42".to_string(),
                order_qty_after: 2.0,
                previous_order_side: None,
                previous_order_price: None,
            }],
        );
        assert_eq!(envelope["updates"][0]["type"], json!("OrderBookDelta"));
        assert_eq!(envelope["updates"][0]["order_id"], json!("42"));
        assert_eq!(envelope["updates"][0]["order_qty_after"], json!(2.0));
    }
}
