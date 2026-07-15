use super::*;

pub(super) struct MarketRuntime {
    pub(super) config: MarketConfig,
    pub(super) publisher: BestEffortNatsPublisher,
    pub(super) publisher_session_id: String,
    pub(super) live_sequence_number: i64,
    pub(super) orders: HashMap<u64, ActiveOrder>,
    pub(super) next_queue_sequence: u64,
    pub(super) last_position: Option<PersistedPosition>,
    pub(super) last_snapshot_minute_ns: Option<i64>,
    pub(super) event_writer: RotatingAvroWriter,
    pub(super) snapshot_writer: RotatingAvroWriter,
}

impl MarketRuntime {
    pub(super) fn next_snapshot_boundary(&mut self, target_minute_ns: i64) -> bool {
        let next = self
            .last_snapshot_minute_ns
            .unwrap_or(target_minute_ns - MINUTE_NS)
            + MINUTE_NS;
        if next <= target_minute_ns {
            self.last_snapshot_minute_ns = Some(next);
            return true;
        }
        false
    }

    pub(super) fn publish_live_updates(
        &mut self,
        timestamp_ns: i64,
        updates: Vec<LiveMarketDataUpdate>,
    ) {
        let sequence_number = self.live_sequence_number;
        self.live_sequence_number += 1;
        let meta = LiveEnvelopeMeta::new(
            "DRAKE",
            self.config.symbol.clone(),
            sequence_number,
            &self.publisher_session_id,
            timestamp_ns,
            timestamp_ns,
        )
        .with_market_type("perp");
        self.publisher.publish_envelope(meta, updates);
    }

    pub(super) fn publish_live_snapshot(&mut self, snapshot_time_ns: i64) {
        match self.live_snapshot_update() {
            Ok(update) => self.publish_live_updates(snapshot_time_ns, vec![update]),
            Err(error) => eprintln!(
                "failed to build Drake live market-data snapshot for {}: {error:#}",
                self.config.symbol
            ),
        }
    }

    pub(super) fn live_event_updates(
        &self,
        event: &DecodedEvent,
    ) -> Result<Vec<LiveMarketDataUpdate>> {
        match &event.payload {
            EventPayload::LimitOrderCreated(created) => {
                if created.posted_size_raw.is_zero() {
                    return Ok(Vec::new());
                }
                let Some(side) = created.side.known() else {
                    return Ok(Vec::new());
                };
                let size =
                    scaled_biguint_to_f64(&created.posted_size_raw, &self.config.size_scale)?;
                Ok(vec![LiveMarketDataUpdate::OrderBookDelta {
                    side: side.live_side(),
                    price: scaled_biguint_to_f64(
                        &created.limit_price_raw,
                        &self.config.price_scale,
                    )?,
                    qty_before: None,
                    qty_after: size,
                    order_id: created.order_id.to_string(),
                    order_qty_after: size,
                    previous_order_side: None,
                    previous_order_price: None,
                }])
            }
            EventPayload::LimitOrderModified(modified) => {
                let Some(order) = self.orders.get(&modified.order_id) else {
                    return Ok(Vec::new());
                };
                let size = scaled_biguint_to_f64(
                    &modified.new_remaining_size_raw,
                    &self.config.size_scale,
                )?;
                let previous_order_price = if order.price_raw != modified.new_limit_price_raw {
                    Some(scaled_biguint_to_f64(
                        &order.price_raw,
                        &self.config.price_scale,
                    )?)
                } else {
                    None
                };
                Ok(vec![LiveMarketDataUpdate::OrderBookDelta {
                    side: order
                        .side
                        .known()
                        .expect("active orders have known sides")
                        .live_side(),
                    price: scaled_biguint_to_f64(
                        &modified.new_limit_price_raw,
                        &self.config.price_scale,
                    )?,
                    qty_before: None,
                    qty_after: size,
                    order_id: modified.order_id.to_string(),
                    order_qty_after: size,
                    previous_order_side: previous_order_price.map(|_| {
                        order
                            .side
                            .known()
                            .expect("active orders have known sides")
                            .live_side()
                    }),
                    previous_order_price,
                }])
            }
            EventPayload::OrderCancelled(cancelled) => self.live_order_removal(cancelled.order_id),
            EventPayload::OrderRejectedAndRemoved(rejected) => {
                self.live_order_removal(rejected.order_id)
            }
            EventPayload::OrderStateChanged(changed)
                if changed.new_state == TERMINAL_ORDER_STATE =>
            {
                self.live_order_removal(changed.order_id)
            }
            EventPayload::MakerOrderMatched(fill) => {
                let Some(order) = self.orders.get(&fill.order_id) else {
                    return Ok(Vec::new());
                };
                let remaining = if fill.size_raw >= order.size_raw {
                    BigUint::zero()
                } else {
                    &order.size_raw - &fill.size_raw
                };
                let remaining_size = scaled_biguint_to_f64(&remaining, &self.config.size_scale)?;
                let fill_size = scaled_biguint_to_f64(&fill.size_raw, &self.config.size_scale)?;
                let maker_side = order.side.known().expect("active orders have known sides");
                Ok(vec![
                    LiveMarketDataUpdate::OrderBookDelta {
                        side: maker_side.live_side(),
                        price: scaled_biguint_to_f64(&order.price_raw, &self.config.price_scale)?,
                        qty_before: None,
                        qty_after: remaining_size,
                        order_id: fill.order_id.to_string(),
                        order_qty_after: remaining_size,
                        previous_order_side: None,
                        previous_order_price: None,
                    },
                    LiveMarketDataUpdate::Trade {
                        side: maker_side.opposite().live_side(),
                        price: scaled_biguint_to_f64(&fill.price_raw, &self.config.price_scale)?,
                        quantity: fill_size,
                        trade_id: Some(format!(
                            "{}:{}",
                            hash_hex(&event.transaction_hash),
                            event.log_index
                        )),
                    },
                ])
            }
            EventPayload::TriggerOrderCreated(_)
            | EventPayload::TakerOrderExecuted(_)
            | EventPayload::OrderStateChanged(_)
            | EventPayload::OrderSkipped(_) => Ok(Vec::new()),
        }
    }

    pub(super) fn live_snapshot_update(&self) -> Result<LiveMarketDataUpdate> {
        let mut bid_levels: BTreeMap<BigUint, BigUint> = BTreeMap::new();
        let mut ask_levels: BTreeMap<BigUint, BigUint> = BTreeMap::new();
        for order in self.orders.values() {
            let levels = match order.side {
                Side::Buy => &mut bid_levels,
                Side::Sell => &mut ask_levels,
                Side::Unknown(_) => continue,
            };
            let entry = levels
                .entry(order.price_raw.clone())
                .or_insert_with(BigUint::zero);
            *entry += &order.size_raw;
        }
        let bids = bid_levels
            .iter()
            .rev()
            .map(|(price_raw, size_raw)| {
                Ok(LiveBookLevel::new(
                    scaled_biguint_to_f64(price_raw, &self.config.price_scale)?,
                    scaled_biguint_to_f64(size_raw, &self.config.size_scale)?,
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        let asks = ask_levels
            .iter()
            .map(|(price_raw, size_raw)| {
                Ok(LiveBookLevel::new(
                    scaled_biguint_to_f64(price_raw, &self.config.price_scale)?,
                    scaled_biguint_to_f64(size_raw, &self.config.size_scale)?,
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(LiveMarketDataUpdate::BookSnapshot { bids, asks })
    }

    pub(super) fn insert_order(&mut self, event: &DecodedEvent, order: &LimitOrderCreated) {
        let Some(side) = order.side.known() else {
            eprintln!(
                "Drake skipping order {} with unknown side {} on {}",
                order.order_id,
                order.side.label(),
                self.config.symbol
            );
            return;
        };
        if order.posted_size_raw.is_zero() {
            self.orders.remove(&order.order_id);
            return;
        }
        let queue_sequence = self.allocate_queue_sequence();
        self.orders.insert(
            order.order_id,
            ActiveOrder {
                order_id: order.order_id,
                portfolio: order.portfolio,
                side: match side {
                    KnownSide::Buy => Side::Buy,
                    KnownSide::Sell => Side::Sell,
                },
                price_raw: order.limit_price_raw.clone(),
                size_raw: order.posted_size_raw.clone(),
                reduce_only: order.reduce_only,
                queue_sequence,
                last_block_number: event.block_number,
                last_transaction_hash: event.transaction_hash,
                last_log_index: event.log_index,
                last_timestamp_ns: event.timestamp_ns,
            },
        );
    }

    pub(super) fn modify_order(&mut self, event: &DecodedEvent, modified: &LimitOrderModified) {
        let mut should_remove = false;
        let next_sequence = self.next_queue_sequence;
        if let Some(order) = self.orders.get_mut(&modified.order_id) {
            if order.price_raw != modified.new_limit_price_raw {
                order.queue_sequence = next_sequence;
                self.next_queue_sequence = self.next_queue_sequence.saturating_add(1);
            }
            order.price_raw = modified.new_limit_price_raw.clone();
            order.size_raw = modified.new_remaining_size_raw.clone();
            order.last_block_number = event.block_number;
            order.last_transaction_hash = event.transaction_hash;
            order.last_log_index = event.log_index;
            order.last_timestamp_ns = event.timestamp_ns;
            should_remove = order.size_raw.is_zero();
        }
        if should_remove {
            self.orders.remove(&modified.order_id);
        }
    }

    pub(super) fn fill_order(&mut self, event: &DecodedEvent, fill: &MakerOrderMatched) {
        let mut should_remove = false;
        if let Some(order) = self.orders.get_mut(&fill.order_id) {
            if fill.size_raw >= order.size_raw {
                should_remove = true;
            } else {
                order.size_raw -= &fill.size_raw;
                order.last_block_number = event.block_number;
                order.last_transaction_hash = event.transaction_hash;
                order.last_log_index = event.log_index;
                order.last_timestamp_ns = event.timestamp_ns;
            }
        }
        if should_remove {
            self.orders.remove(&fill.order_id);
        }
    }

    pub(super) fn remove_order(&mut self, order_id: u64) -> bool {
        self.orders.remove(&order_id).is_some()
    }

    pub(super) fn seed_orders(
        &mut self,
        orders: Vec<HistoricalBookOrder>,
        block_number: u64,
        timestamp_ns: i64,
    ) -> usize {
        let mut inserted = 0;
        for order in orders {
            if order.size_raw.is_zero() {
                continue;
            }
            let queue_sequence = self.allocate_queue_sequence();
            self.orders.insert(
                order.order_id,
                ActiveOrder {
                    order_id: order.order_id,
                    portfolio: order.portfolio,
                    side: match order.side {
                        KnownSide::Buy => Side::Buy,
                        KnownSide::Sell => Side::Sell,
                    },
                    price_raw: order.price_raw,
                    size_raw: order.size_raw,
                    reduce_only: false,
                    queue_sequence,
                    last_block_number: block_number,
                    last_transaction_hash: [0u8; 32],
                    last_log_index: 0,
                    last_timestamp_ns: timestamp_ns,
                },
            );
            inserted += 1;
        }
        inserted
    }

    fn live_order_removal(&self, order_id: u64) -> Result<Vec<LiveMarketDataUpdate>> {
        let Some(order) = self.orders.get(&order_id) else {
            return Ok(Vec::new());
        };
        Ok(vec![LiveMarketDataUpdate::OrderBookDelta {
            side: order
                .side
                .known()
                .expect("active orders have known sides")
                .live_side(),
            price: scaled_biguint_to_f64(&order.price_raw, &self.config.price_scale)?,
            qty_before: None,
            qty_after: 0.0,
            order_id: order_id.to_string(),
            order_qty_after: 0.0,
            previous_order_side: None,
            previous_order_price: None,
        }])
    }

    pub(super) fn allocate_queue_sequence(&mut self) -> u64 {
        let sequence = self.next_queue_sequence;
        self.next_queue_sequence = self.next_queue_sequence.saturating_add(1);
        sequence
    }
}
