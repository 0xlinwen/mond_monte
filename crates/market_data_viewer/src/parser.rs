use crate::state::unix_time_ms;
use algo_mm_core::{InstrumentId, Side, Timestamp};
use algo_mm_engine::{
    BookSnapshot, ChangeOrderUpdate, GenericSourceEventType, MarketDataPacket, MarketDataUpdate,
    MarketDataUpdatePayload, MarketUpdateHeader, OrderUpdate, SourceEventType,
};
use algo_mm_feed::{BookUpdate, FeedBookLevel, MultiLevelBookUpdate, OrderBookUpdate, TradeUpdate};
use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value as JsonValue;

#[derive(Clone, Debug)]
pub(crate) struct ParsedEnvelope {
    pub(crate) meta: EnvelopeMeta,
    pub(crate) packet: Option<MarketDataPacket>,
}

#[derive(Clone, Debug)]
pub(crate) struct EnvelopeMeta {
    pub(crate) feed_id: String,
    pub(crate) exchange: String,
    pub(crate) instrument: InstrumentId,
    pub(crate) channel: String,
    pub(crate) publisher_sequence: Option<u64>,
    pub(crate) publisher_session_id: Option<String>,
    pub(crate) event_ts_ns: Option<u64>,
    pub(crate) received_ts_ns: Option<u64>,
    pub(crate) normalized_ts_ns: Option<u64>,
    pub(crate) published_ts_ns: Option<u64>,
}

pub(crate) fn parse_market_data_envelope(payload: &[u8]) -> Result<Option<ParsedEnvelope>> {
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
    let mut pending_book_updates = Vec::new();
    for update in updates {
        if update_type(update)? == "bookdelta" {
            pending_book_updates.push(book_update_from_value(update, timestamp_ns)?);
            continue;
        }
        flush_pending_book_updates(
            &mut parsed_updates,
            &mut pending_book_updates,
            meta.instrument.clone(),
            timestamp_ns,
        );
        parsed_updates.extend(parse_normalized_update(
            update,
            meta.instrument.clone(),
            timestamp_ns,
        )?);
    }
    flush_pending_book_updates(
        &mut parsed_updates,
        &mut pending_book_updates,
        meta.instrument.clone(),
        timestamp_ns,
    );

    let packet = if parsed_updates.is_empty() {
        None
    } else {
        Some(MarketDataPacket::new(parsed_updates))
    };
    Ok(Some(ParsedEnvelope { meta, packet }))
}

fn flush_pending_book_updates(
    parsed_updates: &mut Vec<MarketDataUpdate>,
    pending_book_updates: &mut Vec<BookUpdate>,
    instrument: InstrumentId,
    timestamp_ns: Timestamp,
) {
    if pending_book_updates.is_empty() {
        return;
    }
    parsed_updates.push(MarketDataUpdate::multi_level_book_update(
        instrument,
        MultiLevelBookUpdate::new(timestamp_ns, std::mem::take(pending_book_updates)),
    ));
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
                MarketUpdateHeader::new(
                    timestamp_ns,
                    instrument,
                    SourceEventType::Generic(GenericSourceEventType::LevelUpdate),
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
