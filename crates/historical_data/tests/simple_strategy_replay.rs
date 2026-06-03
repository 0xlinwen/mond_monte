use algo_mm_config::StrategyConfig;
use algo_mm_core::{InstrumentId, OrderType, Side, TimeInForce, Timestamp};
use algo_mm_execution::OrderRequest;
use algo_mm_feed::{BlockchainAttrs, BookOrder, BookUpdate, FeedBookLevel, TradeUpdate};
use algo_mm_strategy::{BookSnapshot, MarketDataPacket, RuntimeBuildOptions, StrategyEngine};
use algo_mm_valuation::SignalRegistry;
use anyhow::{Context, Result, anyhow, bail};
use apache_avro::{Reader, types::Value as AvroValue};
use num_bigint::BigInt;
use num_traits::ToPrimitive;
use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};

const KURU_MONUSDC_ADDRESS: &str = "0x065c9d28e428a0db40191a54d33d5b7c71a9c394";
const THREE_HOURS_NS: i64 = 3 * 60 * 60 * 1_000_000_000;

#[test]
fn simple_strategy_replays_coinbase_valuation_and_kuru_orders() -> Result<()> {
    let start_ns = 1_780_480_188_000_000_000;
    let end_ns = 1_780_480_198_000_000_000;

    let config = StrategyConfig::from_json(
        r#"{
            "actors": [
                {
                    "id": "Quoter:simple",
                    "type": "Quoter",
                    "valuation": "LinearCombination:val",
                    "instrument": "KURU.MONUSDC",
                    "quantity": 1000,
                    "max_position": 5000,
                    "baseline_edge_bps": 2,
                    "prop_skew_entry": 0.5,
                    "prop_skew_exit": 0.25,
                    "prop_maintain": 0
                }
            ],
            "signals": [
                {
                    "id": "Midpoint:coinbase",
                    "type": "Midpoint",
                    "instrument": "COINBASE.MONUSD"
                },
                {
                    "id": "PriceForSize:coinbase",
                    "type": "PriceForSize",
                    "instrument": "COINBASE.MONUSD",
                    "target_qty": 1000000
                },
                {
                    "id": "LinearCombination:val",
                    "type": "LinearCombination",
                    "weights": [0.2, 0.8],
                    "signals": ["Midpoint:coinbase", "PriceForSize:coinbase"]
                }
            ],
            "feeds": [
                { "instrument": "COINBASE.MONUSD" },
                { "instrument": "KURU.MONUSDC" }
            ],
            "pnl_monitor_params": {
                "drawdown_reduce": 500,
                "drawdown_shutdown": 1500
            },
            "max_short_position": 10000
        }"#,
    )?;
    let options = RuntimeBuildOptions::new(0.000001);
    let mut engine =
        StrategyEngine::from_config(&config, &options, &SignalRegistry::with_builtins())?;

    let mut packets = Vec::new();
    let fixture_start_ns = floor_to_window_start(start_ns);
    packets.extend(load_coinbase_packets(
        &coinbase_fixture_path(),
        fixture_start_ns,
        end_ns,
    )?);
    packets.extend(load_kuru_packets(
        &kuru_fixture_path(),
        start_ns,
        end_ns,
        "KURU.MONUSDC",
    )?);

    let mut sequenced_packets: Vec<_> = packets.into_iter().enumerate().collect();
    sequenced_packets.sort_by_key(|(sequence, packet)| (packet.timestamp(), *sequence));

    let mut submitted_prices = Vec::new();
    for (_, packet) in sequenced_packets {
        let cycle = engine.on_market_data_packet(packet)?;
        for request in cycle.order_requests {
            if let OrderRequest::Submit(request) = request {
                submitted_prices.push((request.side, request.price));
                assert_eq!(request.instrument.as_str(), "KURU.MONUSDC");
                assert_eq!(request.order_type, OrderType::Limit);
                assert_eq!(request.time_in_force, TimeInForce::Gtc);
                assert_eq!(request.quantity, 1000.0);
            }
        }
    }

    assert!(
        !submitted_prices.is_empty(),
        "strategy did not submit any orders"
    );
    assert_eq!(
        submitted_prices.iter().take(2).copied().collect::<Vec<_>>(),
        vec![(Side::Buy, 0.021015), (Side::Sell, 0.021025)]
    );
    Ok(())
}

fn fixture_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("tests/fixtures/market_data")
}

fn coinbase_fixture_path() -> PathBuf {
    fixture_root().join("coinbase/events/MON-USD/2026/06/03/1780477200000000000.avro")
}

fn kuru_fixture_path() -> PathBuf {
    fixture_root()
        .join("kuru/incremental")
        .join(KURU_MONUSDC_ADDRESS)
        .join("2026/06/03/1780477200000000000.avro")
}

fn load_coinbase_packets(
    path: &Path,
    start_ns: Timestamp,
    end_ns: Timestamp,
) -> Result<Vec<MarketDataPacket>> {
    let start_ns = i64::try_from(start_ns).context("start timestamp exceeds i64")?;
    let end_ns = i64::try_from(end_ns).context("end timestamp exceeds i64")?;
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let reader = Reader::new(file).with_context(|| format!("failed to read {}", path.display()))?;
    let instrument = InstrumentId::from("COINBASE.MONUSD");
    let mut book = CoinbaseBookState::default();
    let mut packets = Vec::new();

    for value in reader {
        let value = value.with_context(|| format!("failed to decode {}", path.display()))?;
        let fields = record_fields(&value)?;
        let timestamp_ns = long_field(fields, "timestampNs")?;
        if timestamp_ns < start_ns || timestamp_ns >= end_ns {
            continue;
        }
        packets.extend(book.apply(
            timestamp_ns,
            coinbase_event_kind(fields)?,
            instrument.clone(),
        )?);
    }
    Ok(packets)
}

fn load_kuru_packets(
    path: &Path,
    start_ns: Timestamp,
    end_ns: Timestamp,
    instrument: impl Into<InstrumentId>,
) -> Result<Vec<MarketDataPacket>> {
    let start_ns = i64::try_from(start_ns).context("start timestamp exceeds i64")?;
    let end_ns = i64::try_from(end_ns).context("end timestamp exceeds i64")?;
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let reader = Reader::new(file).with_context(|| format!("failed to read {}", path.display()))?;
    let instrument = instrument.into();
    let mut book = KuruBookState::default();
    let mut packets = Vec::new();

    for value in reader {
        let value = value.with_context(|| format!("failed to decode {}", path.display()))?;
        let fields = record_fields(&value)?;
        let timestamp_ns = long_field(fields, "timestampNs")?;
        if timestamp_ns < start_ns || timestamp_ns >= end_ns {
            continue;
        }
        packets.extend(book.apply(
            timestamp_ns,
            blockchain_attrs(fields)?,
            kuru_incremental_action(fields)?,
            instrument.clone(),
        )?);
    }
    Ok(packets)
}

#[derive(Clone, Debug)]
enum CoinbaseEventKind {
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

#[derive(Default)]
struct CoinbaseBookState {
    bids: Vec<CoinbaseLevel>,
    asks: Vec<CoinbaseLevel>,
}

impl CoinbaseBookState {
    fn apply(
        &mut self,
        timestamp_ns: i64,
        event: CoinbaseEventKind,
        instrument: InstrumentId,
    ) -> Result<Vec<MarketDataPacket>> {
        let timestamp =
            Timestamp::try_from(timestamp_ns).context("market-data timestamp is negative")?;
        match event {
            CoinbaseEventKind::Snapshot { bids, asks } => {
                self.bids = bids;
                self.asks = asks;
                self.sort();
                Ok(vec![MarketDataPacket::book_snapshot(BookSnapshot::new(
                    timestamp,
                    instrument,
                    self.feed_levels(Side::Buy),
                    self.feed_levels(Side::Sell),
                ))])
            }
            CoinbaseEventKind::L2Update { changes } => {
                let has_updates = !changes.is_empty();
                for change in changes {
                    self.set_level(
                        change.side,
                        CoinbaseLevel {
                            price: change.price,
                            size: change.size,
                        },
                    );
                }
                if has_updates {
                    Ok(vec![MarketDataPacket::book_snapshot(BookSnapshot::new(
                        timestamp,
                        instrument,
                        self.feed_levels(Side::Buy),
                        self.feed_levels(Side::Sell),
                    ))])
                } else {
                    Ok(Vec::new())
                }
            }
            CoinbaseEventKind::Trade { side, price, size } => {
                Ok(vec![MarketDataPacket::trade_update(
                    instrument,
                    TradeUpdate::new(timestamp, side, price, size),
                )])
            }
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
            existing.size = level.size;
        } else {
            levels.push(level);
        }
        self.sort();
    }

    fn feed_levels(&self, side: Side) -> Vec<FeedBookLevel> {
        let levels = match side {
            Side::Buy => &self.bids,
            Side::Sell => &self.asks,
        };
        levels
            .iter()
            .map(|level| {
                FeedBookLevel::new(
                    level.price,
                    vec![BookOrder::new(
                        format!("coinbase-level:{:.12}", level.price),
                        level.size,
                    )],
                )
            })
            .collect()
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

#[derive(Clone, Debug)]
enum KuruIncrementalAction {
    OrderCreated(KuruRestingOrder),
    OrderCanceled {
        order_id: i64,
    },
    Trade {
        resting_order: KuruRestingOrder,
        filled_size: f64,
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
    fn apply(
        &mut self,
        timestamp_ns: i64,
        blockchain_attrs: BlockchainAttrs,
        action: KuruIncrementalAction,
        instrument: InstrumentId,
    ) -> Result<Vec<MarketDataPacket>> {
        let timestamp =
            Timestamp::try_from(timestamp_ns).context("market-data timestamp is negative")?;
        match action {
            KuruIncrementalAction::OrderCreated(order) => {
                let side = order.side;
                let price = order.price;
                let order_id = order.order_id;
                let order_size = order.size;
                let qty_before = self.quantity_at(side, price);
                let replaced = self.orders.insert(order_id, order);
                let qty_after = self.quantity_at(side, price);
                Ok(vec![MarketDataPacket::book_update(
                    instrument,
                    book_update_with_attrs(
                        timestamp,
                        side,
                        price,
                        qty_before,
                        qty_after,
                        Some(order_id),
                        Some(order_size),
                        previous_order_location(replaced.as_ref(), side, price),
                        blockchain_attrs,
                    ),
                )])
            }
            KuruIncrementalAction::OrderCanceled { order_id } => {
                let Some(order) = self.orders.remove(&order_id) else {
                    return Ok(Vec::new());
                };
                let qty_after = self.quantity_at(order.side, order.price);
                Ok(vec![MarketDataPacket::book_update(
                    instrument,
                    book_update_with_attrs(
                        timestamp,
                        order.side,
                        order.price,
                        qty_after + order.size,
                        qty_after,
                        Some(order.order_id),
                        Some(0.0),
                        None,
                        blockchain_attrs,
                    ),
                )])
            }
            KuruIncrementalAction::Trade {
                resting_order,
                filled_size,
            } => {
                let side = resting_order.side;
                let price = resting_order.price;
                let order_id = resting_order.order_id;
                let order_size = resting_order.size;
                let qty_before = self.quantity_at(side, price);
                let replaced = if resting_order.size > 0.0 {
                    self.orders.insert(resting_order.order_id, resting_order)
                } else {
                    self.orders.remove(&resting_order.order_id)
                };
                let qty_after = self.quantity_at(side, price);
                Ok(vec![
                    MarketDataPacket::book_update(
                        instrument.clone(),
                        book_update_with_attrs(
                            timestamp,
                            side,
                            price,
                            qty_before,
                            qty_after,
                            Some(order_id),
                            Some(order_size),
                            previous_order_location(replaced.as_ref(), side, price),
                            blockchain_attrs,
                        ),
                    ),
                    MarketDataPacket::trade_update(
                        instrument,
                        TradeUpdate::new(timestamp, side, price, filled_size),
                    ),
                ])
            }
        }
    }

    fn quantity_at(&self, side: Side, price: f64) -> f64 {
        self.orders
            .values()
            .filter(|order| order.side == side && order.price == price)
            .map(|order| order.size)
            .sum()
    }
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

fn book_update_with_attrs(
    timestamp: Timestamp,
    side: Side,
    price: f64,
    qty_before: f64,
    qty_after: f64,
    order_id: Option<i64>,
    order_qty_after: Option<f64>,
    previous_order_location: Option<(Side, f64)>,
    blockchain_attrs: BlockchainAttrs,
) -> BookUpdate {
    let mut update = BookUpdate::new(timestamp, side, price, qty_before, qty_after);
    if let (Some(order_id), Some(order_qty_after)) = (order_id, order_qty_after) {
        update = update.with_order_quantity(order_id.to_string(), order_qty_after);
    }
    if let Some((previous_side, previous_price)) = previous_order_location {
        update = update.with_previous_order_location(previous_side, previous_price);
    }
    update.with_blockchain_attrs(blockchain_attrs)
}

fn coinbase_event_kind(fields: &[(String, AvroValue)]) -> Result<CoinbaseEventKind> {
    let (payload_index, payload_fields) = union_record_field(fields, "payload")?;
    match payload_index {
        0 => Ok(CoinbaseEventKind::Snapshot {
            bids: coinbase_levels(array_field(payload_fields, "bids")?)?,
            asks: coinbase_levels(array_field(payload_fields, "asks")?)?,
        }),
        1 => Ok(CoinbaseEventKind::L2Update {
            changes: coinbase_level_changes(array_field(payload_fields, "changes")?)?,
        }),
        2 => Ok(CoinbaseEventKind::Trade {
            side: side_field(payload_fields, "side")?,
            price: double_field(payload_fields, "price")?,
            size: double_field(payload_fields, "size")?,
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

fn kuru_incremental_action(fields: &[(String, AvroValue)]) -> Result<KuruIncrementalAction> {
    let (payload_index, payload_fields) = union_record_field(fields, "payload")?;
    match payload_index {
        0 => Ok(KuruIncrementalAction::OrderCreated(KuruRestingOrder {
            order_id: long_field(payload_fields, "orderId")?,
            side: side_field(payload_fields, "side")?,
            price: decimal_to_f64(payload_fields, "price", 6)?,
            size: decimal_to_f64(payload_fields, "size", 6)?,
        })),
        1 => Ok(KuruIncrementalAction::OrderCanceled {
            order_id: long_field(payload_fields, "orderId")?,
        }),
        2 => Ok(KuruIncrementalAction::Trade {
            resting_order: KuruRestingOrder {
                order_id: long_field(payload_fields, "orderId")?,
                side: side_field(payload_fields, "side")?,
                price: decimal_to_f64(payload_fields, "price", 6)?,
                size: decimal_to_f64(payload_fields, "remainingSize", 6)?,
            },
            filled_size: decimal_to_f64(payload_fields, "filledSize", 6)?,
        }),
        other => bail!("unsupported Kuru incremental payload union index {other}"),
    }
}

fn blockchain_attrs(fields: &[(String, AvroValue)]) -> Result<BlockchainAttrs> {
    Ok(BlockchainAttrs::new(
        u64::try_from(long_field(fields, "blockNumber")?).context("blockNumber is negative")?,
        u64::try_from(long_field(fields, "transactionIndex")?)
            .context("transactionIndex is negative")?,
        u64::try_from(long_field(fields, "logIndex")?).context("logIndex is negative")?,
    ))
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

fn side_field(fields: &[(String, AvroValue)], name: &str) -> Result<Side> {
    match field(fields, name)? {
        AvroValue::Enum(_, value) if value == "Buy" => Ok(Side::Buy),
        AvroValue::Enum(_, value) if value == "Sell" => Ok(Side::Sell),
        other => bail!("field {name} expected Buy/Sell enum, got {other:?}"),
    }
}

fn decimal_field(fields: &[(String, AvroValue)], name: &str) -> Result<BigInt> {
    match field(fields, name)? {
        AvroValue::Decimal(value) => Ok(BigInt::from(value.clone())),
        other => bail!("field {name} expected decimal, got {other:?}"),
    }
}

fn decimal_to_f64(fields: &[(String, AvroValue)], name: &str, scale: i32) -> Result<f64> {
    let value = decimal_field(fields, name)?
        .to_f64()
        .ok_or_else(|| anyhow!("decimal value does not fit in f64"))?;
    Ok(value / 10_f64.powi(scale))
}

fn floor_to_window_start(timestamp_ns: Timestamp) -> Timestamp {
    let timestamp_ns = i64::try_from(timestamp_ns).expect("fixture timestamp exceeds i64");
    timestamp_ns.div_euclid(THREE_HOURS_NS) as Timestamp * THREE_HOURS_NS as Timestamp
}
