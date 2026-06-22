use crate::avro_files::discover_avro_files;
use algo_mm_core::{InstrumentId, Side, Timestamp};
use algo_mm_feed::{
    BlockchainAttrs, BookOrder, BookUpdate, FeedBookLevel, OrderBookUpdate, TradeUpdate,
};
use algo_mm_strategy::{
    BookSnapshot, MarketDataPacket, MarketDataUpdate, PerplMakerOrderFilledUpdate,
    PerplSourceEventType,
};
use anyhow::{Context, Result, anyhow, bail};
use apache_avro::{Reader, types::Value as AvroValue};
use serde::Deserialize;
use std::{
    collections::HashMap,
    fs::{self, File},
    path::{Path, PathBuf},
};

use super::{
    THREE_HOURS_NS, array_field, blockchain_attrs, canonical_market_data_config_path,
    collect_packets, decimal_field, decimal_to_f64, long_field, record_fields, side_field,
    union_record_field,
};

pub(crate) struct PerplHistoricalSource {
    markets: Vec<PerplMarketConfig>,
}

impl PerplHistoricalSource {
    pub(crate) fn new(market_data_config: Option<PathBuf>) -> Result<Self> {
        let config = PerplMarketDataConfigFile::load(market_data_config)?;
        Ok(Self {
            markets: config
                .markets
                .into_iter()
                .map(|market| {
                    let id = market.id.context("Perpl market missing id")?;
                    let symbol = market
                        .symbol
                        .with_context(|| format!("Perpl market {id} missing symbol"))?;
                    Ok(PerplMarketConfig {
                        id,
                        symbol: normalize_perpl_symbol(&symbol),
                    })
                })
                .collect::<Result<Vec<_>>>()?,
        })
    }

    pub(crate) fn load_packets(
        &self,
        market_data_root: &Path,
        instrument: &InstrumentId,
        start_ns: Timestamp,
        end_ns: Timestamp,
    ) -> Result<Vec<MarketDataPacket>> {
        let market = self.market_for_instrument(instrument)?;
        let start_ns_i64 = i64::try_from(start_ns).context("start_ts exceeds i64")?;
        let end_ns_i64 = i64::try_from(end_ns).context("end_ts exceeds i64")?;
        let seed_start_ns = start_ns_i64.saturating_sub(THREE_HOURS_NS);

        let seed_snapshot =
            latest_snapshot(market_data_root, market.id, seed_start_ns, start_ns_i64)?;
        let event_start_ns = seed_snapshot
            .as_ref()
            .map(|snapshot| snapshot.timestamp_ns)
            .unwrap_or(seed_start_ns);

        let mut book = PerplOrderBookState::default();
        let mut packets = Vec::new();
        if let Some(snapshot) = seed_snapshot {
            let updates = book.apply_to_updates(snapshot, instrument.clone())?;
            if !updates.is_empty() {
                packets.push(MarketDataPacket::new(updates));
            }
        }

        let mut raw_events = Vec::new();
        read_order_events(
            market_data_root,
            market.id,
            event_start_ns,
            end_ns_i64,
            &mut raw_events,
        )?;
        packets.extend(collect_packets(
            raw_events,
            |event| event.timestamp_ns,
            i64::MAX,
            |event| book.apply_to_updates(event, instrument.clone()),
        )?);
        Ok(packets)
    }

    fn market_for_instrument(&self, instrument: &InstrumentId) -> Result<PerplMarketConfig> {
        self.markets
            .iter()
            .find(|market| market.instrument() == instrument.as_str())
            .cloned()
            .ok_or_else(|| anyhow!("no Perpl market configured for instrument {instrument}"))
    }
}

#[derive(Default, Deserialize)]
struct PerplMarketDataConfigFile {
    #[serde(default)]
    markets: Vec<PerplMarketDataConfigMarket>,
}

impl PerplMarketDataConfigFile {
    fn load(path: Option<PathBuf>) -> Result<Self> {
        let path =
            path.unwrap_or_else(|| canonical_market_data_config_path("perpl-market-data.json"));
        let raw = fs::read_to_string(&path)
            .with_context(|| format!("failed to read config {}", path.display()))?;
        serde_json::from_str(&raw)
            .with_context(|| format!("failed to parse config {}", path.display()))
    }
}

#[derive(Deserialize)]
struct PerplMarketDataConfigMarket {
    #[serde(default, alias = "market_id", alias = "marketId")]
    id: Option<u64>,
    #[serde(default)]
    symbol: Option<String>,
}

#[derive(Clone, Debug)]
struct PerplMarketConfig {
    id: u64,
    symbol: String,
}

impl PerplMarketConfig {
    fn instrument(&self) -> String {
        format!("PERPL.{}", self.symbol)
    }
}

#[derive(Clone, Debug)]
struct PerplRawEvent {
    timestamp_ns: i64,
    blockchain_attrs: Option<BlockchainAttrs>,
    kind: PerplRawEventKind,
}

#[derive(Clone, Debug)]
enum PerplRawEventKind {
    Snapshot {
        bids: Vec<PerplOrder>,
        asks: Vec<PerplOrder>,
    },
    OrderPlaced(PerplOrder),
    OrderChanged(PerplOrder),
    OrderCancelled {
        order_id: u64,
    },
    MakerOrderFilled {
        account_id: u64,
        order_id: u64,
        price_raw: String,
        price: f64,
        filled_lot_raw: String,
        filled_lot: f64,
        remaining_lot: Option<f64>,
    },
}

#[derive(Clone, Debug)]
struct PerplOrder {
    order_id: u64,
    side: Side,
    price: f64,
    lot: f64,
}

#[derive(Default)]
struct PerplOrderBookState {
    orders: HashMap<u64, PerplOrder>,
}

impl PerplOrderBookState {
    fn apply_to_updates(
        &mut self,
        event: PerplRawEvent,
        instrument: InstrumentId,
    ) -> Result<Vec<MarketDataUpdate>> {
        let timestamp =
            Timestamp::try_from(event.timestamp_ns).context("market-data timestamp is negative")?;
        match event.kind {
            PerplRawEventKind::Snapshot { bids, asks } => {
                self.orders = bids
                    .into_iter()
                    .chain(asks)
                    .map(|order| (order.order_id, order))
                    .collect();
                Ok(vec![MarketDataUpdate::book_snapshot(BookSnapshot::new(
                    timestamp,
                    instrument,
                    self.feed_levels(Side::Buy),
                    self.feed_levels(Side::Sell),
                ))])
            }
            PerplRawEventKind::OrderPlaced(order) => Ok(vec![self.upsert_order(
                timestamp,
                instrument,
                order,
                PerplSourceEventType::OrderPlaced,
                event.blockchain_attrs,
            )]),
            PerplRawEventKind::OrderChanged(order) => Ok(vec![self.upsert_order(
                timestamp,
                instrument,
                order,
                PerplSourceEventType::OrderChanged,
                event.blockchain_attrs,
            )]),
            PerplRawEventKind::OrderCancelled { order_id } => {
                let Some(order) = self.orders.remove(&order_id) else {
                    return Ok(Vec::new());
                };
                let qty_after = self.quantity_at(order.side, order.price);
                Ok(vec![MarketDataUpdate::perpl_order_update(
                    instrument,
                    PerplSourceEventType::OrderCancelled,
                    order_book_update_with_attrs(
                        timestamp,
                        order.side,
                        order.price,
                        qty_after + order.lot,
                        qty_after,
                        order.order_id,
                        0.0,
                        None,
                        event.blockchain_attrs,
                    ),
                )])
            }
            PerplRawEventKind::MakerOrderFilled {
                account_id,
                order_id,
                price_raw,
                price,
                filled_lot_raw,
                filled_lot,
                remaining_lot,
            } => {
                let Some(previous) = self.orders.get(&order_id).cloned() else {
                    return Ok(Vec::new());
                };
                let remaining_lot =
                    remaining_lot.unwrap_or_else(|| (previous.lot - filled_lot).max(0.0));
                let updated = PerplOrder {
                    price,
                    lot: remaining_lot,
                    ..previous
                };
                let book_market_update = self.upsert_order(
                    timestamp,
                    instrument.clone(),
                    updated,
                    PerplSourceEventType::MakerOrderFilled,
                    event.blockchain_attrs,
                );
                let order_book_update = book_market_update
                    .as_order_book_update()
                    .expect("Perpl upsert_order must return a book update")
                    .clone();
                let trade_update = TradeUpdate::new(timestamp, previous.side, price, filled_lot);
                Ok(vec![MarketDataUpdate::perpl_maker_order_filled(
                    instrument,
                    PerplMakerOrderFilledUpdate {
                        order_book_update,
                        trade_update,
                        order_id,
                        account_id,
                        maker_side: previous.side,
                        taker_side: opposite_side(previous.side),
                        price_raw,
                        price,
                        filled_lot_raw,
                        filled_lot,
                        remaining_lot: Some(remaining_lot),
                    },
                )])
            }
        }
    }

    fn upsert_order(
        &mut self,
        timestamp: Timestamp,
        instrument: InstrumentId,
        order: PerplOrder,
        source_event_type: PerplSourceEventType,
        blockchain_attrs: Option<BlockchainAttrs>,
    ) -> MarketDataUpdate {
        let side = order.side;
        let price = order.price;
        let order_id = order.order_id;
        let order_lot = order.lot;
        let qty_before = self.quantity_at(side, price);
        let replaced = if order.lot > 0.0 {
            self.orders.insert(order.order_id, order)
        } else {
            self.orders.remove(&order.order_id)
        };
        let qty_after = self.quantity_at(side, price);
        let previous_location = previous_order_location(replaced.as_ref(), side, price);
        MarketDataUpdate::perpl_order_update(
            instrument,
            source_event_type,
            order_book_update_with_attrs(
                timestamp,
                side,
                price,
                qty_before,
                qty_after,
                order_id,
                order_lot,
                previous_location,
                blockchain_attrs,
            ),
        )
    }

    fn quantity_at(&self, side: Side, price: f64) -> f64 {
        self.orders
            .values()
            .filter(|order| order.side == side && order.price == price)
            .map(|order| order.lot)
            .sum()
    }

    fn feed_levels(&self, side: Side) -> Vec<FeedBookLevel> {
        let mut levels: Vec<FeedBookLevel> = Vec::new();
        for order in self.orders.values().filter(|order| order.side == side) {
            if let Some(level) = levels.iter_mut().find(|level| level.price == order.price) {
                level
                    .orders
                    .push(BookOrder::new(order.order_id.to_string(), order.lot));
            } else {
                levels.push(FeedBookLevel::new(
                    order.price,
                    vec![BookOrder::new(order.order_id.to_string(), order.lot)],
                ));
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
        levels
    }
}

fn previous_order_location(
    previous: Option<&PerplOrder>,
    next_side: Side,
    next_price: f64,
) -> Option<(Side, f64)> {
    previous.and_then(|order| {
        (order.side != next_side || order.price != next_price).then_some((order.side, order.price))
    })
}

fn order_book_update_with_attrs(
    timestamp: Timestamp,
    side: Side,
    price: f64,
    qty_before: f64,
    qty_after: f64,
    order_id: u64,
    order_qty_after: f64,
    previous_order_location: Option<(Side, f64)>,
    blockchain_attrs: Option<BlockchainAttrs>,
) -> OrderBookUpdate {
    let mut update = OrderBookUpdate::new(
        BookUpdate::new(timestamp, side, price, qty_before, qty_after),
        order_id.to_string(),
        order_qty_after,
    );
    if let Some((previous_side, previous_price)) = previous_order_location {
        update = update.with_previous_order_location(previous_side, previous_price);
    }
    if let Some(attrs) = blockchain_attrs {
        update.with_blockchain_attrs(attrs)
    } else {
        update
    }
}

fn latest_snapshot(
    market_data_root: &Path,
    market_id: u64,
    start_ns: i64,
    target_ns: i64,
) -> Result<Option<PerplRawEvent>> {
    let mut latest = None;
    let partition_root =
        market_data_partition_root(market_data_root, "orderbook_snapshots", market_id);
    for path in discover_avro_files(&partition_root, start_ns, target_ns.saturating_add(1))? {
        read_latest_snapshot_file(&path, start_ns, target_ns, &mut latest)?;
    }
    Ok(latest)
}

fn read_latest_snapshot_file(
    path: &Path,
    start_ns: i64,
    target_ns: i64,
    latest: &mut Option<PerplRawEvent>,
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
        *latest = Some(PerplRawEvent {
            timestamp_ns,
            blockchain_attrs: None,
            kind: PerplRawEventKind::Snapshot {
                bids: snapshot_orders(array_field(fields, "bids")?, Side::Buy)?,
                asks: snapshot_orders(array_field(fields, "asks")?, Side::Sell)?,
            },
        });
    }
    Ok(())
}

fn snapshot_orders(values: &[AvroValue], side: Side) -> Result<Vec<PerplOrder>> {
    values
        .iter()
        .map(|value| {
            let fields = record_fields(value)?;
            Ok(PerplOrder {
                order_id: u64::try_from(long_field(fields, "orderId")?)
                    .context("Perpl orderId must be non-negative")?,
                side,
                price: decimal_to_f64(fields, "price", 6)?,
                lot: decimal_to_f64(fields, "lot", 6)?,
            })
        })
        .collect()
}

fn read_order_events(
    market_data_root: &Path,
    market_id: u64,
    start_ns: i64,
    end_ns: i64,
    events: &mut Vec<PerplRawEvent>,
) -> Result<()> {
    let partition_root = market_data_partition_root(market_data_root, "order_events", market_id);
    for path in discover_avro_files(&partition_root, start_ns, end_ns)? {
        read_order_event_file(&path, start_ns, end_ns, events)?;
    }
    Ok(())
}

fn read_order_event_file(
    path: &Path,
    start_ns: i64,
    end_ns: i64,
    events: &mut Vec<PerplRawEvent>,
) -> Result<()> {
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let reader = Reader::new(file).with_context(|| format!("failed to read {}", path.display()))?;
    for value in reader {
        let value = value.with_context(|| format!("failed to decode {}", path.display()))?;
        let fields = record_fields(&value)?;
        let timestamp_ns = long_field(fields, "timestampNs")?;
        if timestamp_ns < start_ns || timestamp_ns >= end_ns {
            continue;
        }
        let Some(kind) = order_event_kind(fields)? else {
            continue;
        };
        events.push(PerplRawEvent {
            timestamp_ns,
            blockchain_attrs: Some(blockchain_attrs(fields)?),
            kind,
        });
    }
    Ok(())
}

fn order_event_kind(fields: &[(String, AvroValue)]) -> Result<Option<PerplRawEventKind>> {
    let (payload_index, payload_fields) = union_record_field(fields, "payload")?;
    match payload_index {
        1 => Ok(Some(PerplRawEventKind::OrderPlaced(order(payload_fields)?))),
        2 => Ok(Some(PerplRawEventKind::OrderChanged(order(
            payload_fields,
        )?))),
        3 | 4 | 7 => Ok(Some(PerplRawEventKind::OrderCancelled {
            order_id: u64::try_from(long_field(payload_fields, "orderId")?)
                .context("Perpl orderId must be non-negative")?,
        })),
        5 => Ok(Some(PerplRawEventKind::MakerOrderFilled {
            account_id: u64::try_from(long_field(payload_fields, "accountId")?)
                .context("Perpl accountId must be non-negative")?,
            order_id: u64::try_from(long_field(payload_fields, "orderId")?)
                .context("Perpl orderId must be non-negative")?,
            price_raw: decimal_string_field(payload_fields, "priceRaw")?,
            price: decimal_to_f64(payload_fields, "price", 6)?,
            filled_lot_raw: decimal_string_field(payload_fields, "filledLotRaw")?,
            filled_lot: decimal_to_f64(payload_fields, "filledLot", 6)?,
            remaining_lot: None,
        })),
        0 | 6 | 8 | 9 | 10 => Ok(None),
        other => bail!("unsupported Perpl order event payload union index {other}"),
    }
}

fn order(fields: &[(String, AvroValue)]) -> Result<PerplOrder> {
    Ok(PerplOrder {
        order_id: u64::try_from(long_field(fields, "orderId")?)
            .context("Perpl orderId must be non-negative")?,
        side: side_field(fields, "side")?,
        price: decimal_to_f64(fields, "price", 6)?,
        lot: decimal_to_f64(fields, "lot", 6)?,
    })
}

fn decimal_string_field(fields: &[(String, AvroValue)], name: &str) -> Result<String> {
    Ok(decimal_field(fields, name)?.to_str_radix(10))
}

fn opposite_side(side: Side) -> Side {
    match side {
        Side::Buy => Side::Sell,
        Side::Sell => Side::Buy,
    }
}

fn market_data_partition_root(
    market_data_root: &Path,
    dataset_kind: &str,
    market_id: u64,
) -> PathBuf {
    market_data_root
        .join("perpl")
        .join(dataset_kind)
        .join(market_id.to_string())
}

fn normalize_perpl_symbol(value: &str) -> String {
    value.replace(['/', '-', '_'], "").to_ascii_uppercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_config_includes_perpl_context_markets() {
        // Perpl market ids and display metadata are published at:
        // https://app.perpl.xyz/api/v1/pub/context
        let source = PerplHistoricalSource::new(None).unwrap();
        for instrument in [
            "PERPL.BTCAUSDP",
            "PERPL.MONAUSDP",
            "PERPL.ETHAUSDP",
            "PERPL.SOLAUSDP",
            "PERPL.HYPEAUSDP",
        ] {
            assert!(
                source
                    .market_for_instrument(&InstrumentId::from(instrument))
                    .is_ok(),
                "{instrument} should be configured"
            );
        }
    }

    #[test]
    fn order_events_emit_order_level_book_updates_with_attrs() {
        let mut book = PerplOrderBookState::default();
        let instrument = InstrumentId::from("PERPL.MONAUSDP");
        let attrs = BlockchainAttrs::new(79532051, 12, 34).with_transaction_hash("0xabc");

        let placed = PerplRawEvent {
            timestamp_ns: 1,
            blockchain_attrs: Some(attrs.clone()),
            kind: PerplRawEventKind::OrderPlaced(PerplOrder {
                order_id: 42,
                side: Side::Buy,
                price: 0.021,
                lot: 100.0,
            }),
        };
        let updates = book.apply_to_updates(placed, instrument.clone()).unwrap();
        let order_update = updates[0]
            .as_order_book_update()
            .unwrap_or_else(|| panic!("expected order book update, got {:?}", updates[0]));
        assert_eq!(order_update.order_id.to_string(), "42".to_string());
        assert_eq!(order_update.order_qty_after, 100.0);
        let update = updates[0]
            .as_book_update()
            .unwrap_or_else(|| panic!("expected book update, got {:?}", updates[0]));
        assert_eq!(update.blockchain_attrs.as_ref(), Some(&attrs));

        let cancelled = PerplRawEvent {
            timestamp_ns: 2,
            blockchain_attrs: Some(attrs),
            kind: PerplRawEventKind::OrderCancelled { order_id: 42 },
        };
        let updates = book.apply_to_updates(cancelled, instrument).unwrap();
        let order_update = updates[0]
            .as_order_book_update()
            .unwrap_or_else(|| panic!("expected order book update, got {:?}", updates[0]));
        assert_eq!(order_update.order_qty_after, 0.0);
        let update = updates[0]
            .as_book_update()
            .unwrap_or_else(|| panic!("expected book update, got {:?}", updates[0]));
        assert_eq!(update.qty_before, 100.0);
        assert_eq!(update.qty_after, 0.0);
    }
}
