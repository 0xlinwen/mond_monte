use super::*;

pub(super) struct MarketRuntime {
    pub(super) config: MarketConfig,
    pub(super) params: MarketParams,
    pub(super) publisher: BestEffortNatsPublisher,
    pub(super) publisher_session_id: String,
    pub(super) live_sequence_number: i64,
    pub(super) orders: HashMap<u64, ActiveOrder>,
    pub(super) last_position: Option<PersistedPosition>,
    pub(super) last_snapshot_minute_ns: Option<i64>,
    pub(super) incremental_writer: RotatingAvroWriter,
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

    pub(super) fn publish_live_incremental_event(&mut self, event: &DecodedEvent) {
        match self.live_incremental_updates(event) {
            Ok(updates) => self.publish_live_updates(event.timestamp_ns, updates),
            Err(error) => eprintln!(
                "failed to build Kuru live market-data update for {}: {error:#}",
                self.config.symbol
            ),
        }
    }

    pub(super) fn publish_live_snapshot(&mut self, snapshot_time_ns: i64) {
        match self.live_snapshot_update() {
            Ok(update) => self.publish_live_updates(snapshot_time_ns, vec![update]),
            Err(error) => eprintln!(
                "failed to build Kuru live market-data snapshot for {}: {error:#}",
                self.config.symbol
            ),
        }
    }

    pub(super) fn publish_live_updates(
        &mut self,
        timestamp_ns: i64,
        updates: Vec<LiveMarketDataUpdate>,
    ) {
        let sequence_number = self.live_sequence_number;
        self.live_sequence_number += 1;
        let meta = LiveEnvelopeMeta::new(
            "KURU",
            live_instrument_symbol(&self.config.symbol),
            sequence_number,
            &self.publisher_session_id,
            timestamp_ns,
            timestamp_ns,
        )
        .with_market_type("spot");
        self.publisher.publish_envelope(meta, updates);
    }

    pub(super) fn live_incremental_updates(
        &self,
        event: &DecodedEvent,
    ) -> Result<Vec<LiveMarketDataUpdate>> {
        match &event.payload {
            EventPayload::OrderCreated {
                order_id,
                side,
                price_raw,
                size_raw,
                ..
            } => {
                let price = price_raw_to_f64(*price_raw, self.params.price_precision)?;
                let size = scaled_biguint_to_f64(size_raw, &self.params.size_precision)?;
                Ok(vec![LiveMarketDataUpdate::OrderBookDelta {
                    side: side.live_side(),
                    price,
                    qty_before: None,
                    qty_after: size,
                    order_id: order_id.to_string(),
                    order_qty_after: size,
                    previous_order_side: None,
                    previous_order_price: None,
                }])
            }
            EventPayload::OrderCanceled {
                order_id,
                side,
                price_raw,
                ..
            } => {
                let price = price_raw_to_f64(*price_raw, self.params.price_precision)?;
                Ok(vec![LiveMarketDataUpdate::OrderBookDelta {
                    side: side.live_side(),
                    price,
                    qty_before: None,
                    qty_after: 0.0,
                    order_id: order_id.to_string(),
                    order_qty_after: 0.0,
                    previous_order_side: None,
                    previous_order_price: None,
                }])
            }
            EventPayload::Trade {
                order_id,
                side,
                price_raw,
                filled_size_raw,
                remaining_size_raw,
                ..
            } => {
                let maker_order = self.orders.get(order_id);
                let maker_side = maker_order
                    .map(|order| order.side)
                    .unwrap_or_else(|| side.opposite());
                let maker_price = maker_order
                    .map(|order| price_raw_to_f64(order.price_raw, self.params.price_precision))
                    .transpose()?
                    .unwrap_or(scaled_biguint_to_f64(price_raw, &pow10_biguint(18))?);
                let trade_price = scaled_biguint_to_f64(price_raw, &pow10_biguint(18))?;
                let filled_size =
                    scaled_biguint_to_f64(filled_size_raw, &self.params.size_precision)?;
                let remaining_size =
                    scaled_biguint_to_f64(remaining_size_raw, &self.params.size_precision)?;
                Ok(vec![
                    LiveMarketDataUpdate::OrderBookDelta {
                        side: maker_side.live_side(),
                        price: maker_price,
                        qty_before: None,
                        qty_after: remaining_size,
                        order_id: order_id.to_string(),
                        order_qty_after: remaining_size,
                        previous_order_side: None,
                        previous_order_price: None,
                    },
                    LiveMarketDataUpdate::Trade {
                        side: side.live_side(),
                        price: trade_price,
                        quantity: filled_size,
                        trade_id: Some(format!(
                            "{}:{}",
                            hash_hex(&event.transaction_hash),
                            event.log_index
                        )),
                    },
                ])
            }
        }
    }

    pub(super) fn live_snapshot_update(&self) -> Result<LiveMarketDataUpdate> {
        let mut bid_levels: BTreeMap<u64, BigUint> = BTreeMap::new();
        let mut ask_levels: BTreeMap<u64, BigUint> = BTreeMap::new();
        for order in self.orders.values() {
            let levels = match order.side {
                Side::Buy => &mut bid_levels,
                Side::Sell => &mut ask_levels,
            };
            let entry = levels.entry(order.price_raw).or_insert_with(BigUint::zero);
            *entry += &order.size_raw;
        }
        let bids = bid_levels
            .iter()
            .rev()
            .map(|(price_raw, size_raw)| {
                Ok(LiveBookLevel::new(
                    price_raw_to_f64(*price_raw, self.params.price_precision)?,
                    scaled_biguint_to_f64(size_raw, &self.params.size_precision)?,
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        let asks = ask_levels
            .iter()
            .map(|(price_raw, size_raw)| {
                Ok(LiveBookLevel::new(
                    price_raw_to_f64(*price_raw, self.params.price_precision)?,
                    scaled_biguint_to_f64(size_raw, &self.params.size_precision)?,
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(LiveMarketDataUpdate::BookSnapshot { bids, asks })
    }
}
