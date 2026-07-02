use algo_mm_core::{
    ClientOrderId, InstrumentId, OrderId, OrderType, Side, TimeInForce, Timestamp, VenueOrderId,
};
use algo_mm_engine::{BookSnapshot, MarketDataPacket, MarketDataUpdate};
use algo_mm_execution::{
    CancelOrderRequest, ExecutionError, ExecutionVenue, Gateway, GenericCancel, GenericOrder,
    OrderEvent, SubmitOrderRequest,
};
use algo_mm_feed::{BookOrder, FeedBookLevel, OrderBookUpdate, TradeUpdate};
use std::{
    collections::{BTreeMap, VecDeque},
    fs::{self, File},
    io::{self, Write},
    path::Path,
};

const NS_PER_MS: Timestamp = 1_000_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OrderBookExchangeSimulatorConfig {
    pub submit_latency_to_md_ms: u64,
    pub cancel_latency_to_md_ms: u64,
}

impl OrderBookExchangeSimulatorConfig {
    pub fn new(submit_latency_to_md_ms: u64, cancel_latency_to_md_ms: u64) -> Self {
        Self {
            submit_latency_to_md_ms,
            cancel_latency_to_md_ms,
        }
    }

    fn submit_latency_ns(self) -> Timestamp {
        self.submit_latency_to_md_ms.saturating_mul(NS_PER_MS)
    }

    fn cancel_latency_ns(self) -> Timestamp {
        self.cancel_latency_to_md_ms.saturating_mul(NS_PER_MS)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SimulatedExchangeOrder {
    pub timestamp: Timestamp,
    pub visible_timestamp: Timestamp,
    pub local_order_id: ClientOrderId,
    pub side: Side,
    pub price: f64,
    pub size: f64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SimulatedCancelRequest {
    pub timestamp: Timestamp,
    pub visible_timestamp: Timestamp,
    pub local_order_id: ClientOrderId,
    pub exchange_order_id: Option<VenueOrderId>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SimulatedOrder {
    pub local_order_id: ClientOrderId,
    pub exchange_order_id: VenueOrderId,
    pub side: Side,
    pub price: f64,
    pub size: f64,
    pub remaining_size: f64,
    pub attached_behind_order_id: Option<OrderId>,
    pub accepted_timestamp: Timestamp,
    sequence: u64,
}

#[derive(Clone, Debug)]
struct PendingSubmission {
    visible_timestamp: Timestamp,
    sequence: u64,
    order: GenericOrder,
}

#[derive(Clone, Debug)]
struct PendingCancel {
    visible_timestamp: Timestamp,
    sequence: u64,
    cancel: GenericCancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct LevelKey {
    side: u8,
    price: u64,
}

impl LevelKey {
    fn new(side: Side, price: f64) -> Self {
        Self {
            side: side_rank(side),
            price: price.to_bits(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SimulatedOrderLogRecord {
    pub timestamp: Timestamp,
    pub event: String,
    pub local_order_id: ClientOrderId,
    pub exchange_order_id: Option<VenueOrderId>,
    pub side: Option<Side>,
    pub price: Option<f64>,
    pub size: Option<f64>,
    pub remaining_size: Option<f64>,
    pub visible_timestamp: Option<Timestamp>,
    pub attached_behind_order_id: Option<OrderId>,
    pub reason: Option<String>,
}

impl SimulatedOrderLogRecord {
    fn submit_requested(
        timestamp: Timestamp,
        visible_timestamp: Timestamp,
        order: &GenericOrder,
    ) -> Self {
        Self {
            timestamp,
            event: "submit_requested".to_owned(),
            local_order_id: order.local_order_id.clone(),
            exchange_order_id: None,
            side: Some(order.side),
            price: Some(order.price),
            size: Some(order.size),
            remaining_size: None,
            visible_timestamp: Some(visible_timestamp),
            attached_behind_order_id: None,
            reason: None,
        }
    }

    fn cancel_requested(
        timestamp: Timestamp,
        visible_timestamp: Timestamp,
        cancel: &GenericCancel,
    ) -> Self {
        Self {
            timestamp,
            event: "cancel_requested".to_owned(),
            local_order_id: cancel.local_order_id.clone(),
            exchange_order_id: cancel.exchange_order_id.clone(),
            side: None,
            price: None,
            size: None,
            remaining_size: None,
            visible_timestamp: Some(visible_timestamp),
            attached_behind_order_id: None,
            reason: None,
        }
    }

    fn accepted(timestamp: Timestamp, order: &SimulatedOrder) -> Self {
        Self {
            timestamp,
            event: "accepted".to_owned(),
            local_order_id: order.local_order_id.clone(),
            exchange_order_id: Some(order.exchange_order_id.clone()),
            side: Some(order.side),
            price: Some(order.price),
            size: Some(order.size),
            remaining_size: Some(order.remaining_size),
            visible_timestamp: Some(order.accepted_timestamp),
            attached_behind_order_id: order.attached_behind_order_id.clone(),
            reason: None,
        }
    }

    fn rejected(timestamp: Timestamp, order: &GenericOrder, reason: impl Into<String>) -> Self {
        Self {
            timestamp,
            event: "rejected".to_owned(),
            local_order_id: order.local_order_id.clone(),
            exchange_order_id: None,
            side: Some(order.side),
            price: Some(order.price),
            size: Some(order.size),
            remaining_size: None,
            visible_timestamp: None,
            attached_behind_order_id: None,
            reason: Some(reason.into()),
        }
    }

    fn cancel_accepted(
        timestamp: Timestamp,
        local_order_id: ClientOrderId,
        order: Option<&SimulatedOrder>,
    ) -> Self {
        Self {
            timestamp,
            event: "cancel_accepted".to_owned(),
            local_order_id,
            exchange_order_id: order.map(|order| order.exchange_order_id.clone()),
            side: order.map(|order| order.side),
            price: order.map(|order| order.price),
            size: order.map(|order| order.size),
            remaining_size: order.map(|order| order.remaining_size),
            visible_timestamp: None,
            attached_behind_order_id: order
                .and_then(|order| order.attached_behind_order_id.clone()),
            reason: None,
        }
    }

    fn pending_cancel_accepted(timestamp: Timestamp, order: &GenericOrder) -> Self {
        Self {
            timestamp,
            event: "cancel_accepted".to_owned(),
            local_order_id: order.local_order_id.clone(),
            exchange_order_id: None,
            side: Some(order.side),
            price: Some(order.price),
            size: Some(order.size),
            remaining_size: Some(order.size),
            visible_timestamp: None,
            attached_behind_order_id: None,
            reason: None,
        }
    }

    fn cancel_rejected(
        timestamp: Timestamp,
        local_order_id: ClientOrderId,
        exchange_order_id: Option<VenueOrderId>,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            timestamp,
            event: "cancel_rejected".to_owned(),
            local_order_id,
            exchange_order_id,
            side: None,
            price: None,
            size: None,
            remaining_size: None,
            visible_timestamp: None,
            attached_behind_order_id: None,
            reason: Some(reason.into()),
        }
    }

    fn filled(
        timestamp: Timestamp,
        local_order_id: ClientOrderId,
        side: Side,
        price: f64,
        fill_quantity: f64,
        remaining_size: f64,
    ) -> Self {
        Self {
            timestamp,
            event: "filled".to_owned(),
            local_order_id,
            exchange_order_id: None,
            side: Some(side),
            price: Some(price),
            size: Some(fill_quantity),
            remaining_size: Some(remaining_size),
            visible_timestamp: None,
            attached_behind_order_id: None,
            reason: None,
        }
    }

    fn to_csv_row(&self) -> Vec<String> {
        vec![
            self.timestamp.to_string(),
            self.event.clone(),
            self.local_order_id.to_string(),
            option_to_string(self.exchange_order_id.as_ref()),
            self.side.map(side_text).unwrap_or_default().to_owned(),
            option_to_string(self.price),
            option_to_string(self.size),
            option_to_string(self.remaining_size),
            option_to_string(self.visible_timestamp),
            option_to_string(self.attached_behind_order_id.as_ref()),
            self.reason.clone().unwrap_or_default(),
        ]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SimulatedFillLogRecord {
    pub timestamp: Timestamp,
    pub fill_id: String,
    pub local_order_id: ClientOrderId,
    pub side: Side,
    pub price: f64,
    pub quantity: f64,
    pub fee_quote: f64,
    pub remaining_size: f64,
    pub fully_filled: bool,
}

impl SimulatedFillLogRecord {
    fn to_csv_row(&self) -> Vec<String> {
        vec![
            self.timestamp.to_string(),
            self.fill_id.clone(),
            self.local_order_id.to_string(),
            side_text(self.side).to_owned(),
            self.price.to_string(),
            self.quantity.to_string(),
            self.fee_quote.to_string(),
            self.remaining_size.to_string(),
            self.fully_filled.to_string(),
        ]
    }
}

pub struct OrderBookExchangeSimulator {
    instrument: InstrumentId,
    config: OrderBookExchangeSimulatorConfig,
    next_request_sequence: u64,
    next_exchange_order_sequence: u64,
    next_fill_sequence: u64,
    pending_submissions: Vec<PendingSubmission>,
    pending_cancels: Vec<PendingCancel>,
    live_orders: BTreeMap<ClientOrderId, SimulatedOrder>,
    real_queues: BTreeMap<LevelKey, VecDeque<OrderId>>,
    real_order_locations: BTreeMap<OrderId, LevelKey>,
    events: VecDeque<OrderEvent>,
    order_log: Vec<SimulatedOrderLogRecord>,
    fill_log: Vec<SimulatedFillLogRecord>,
}

impl OrderBookExchangeSimulator {
    pub fn new(
        instrument: impl Into<InstrumentId>,
        config: OrderBookExchangeSimulatorConfig,
    ) -> Self {
        Self {
            instrument: instrument.into(),
            config,
            next_request_sequence: 1,
            next_exchange_order_sequence: 1,
            next_fill_sequence: 1,
            pending_submissions: Vec::new(),
            pending_cancels: Vec::new(),
            live_orders: BTreeMap::new(),
            real_queues: BTreeMap::new(),
            real_order_locations: BTreeMap::new(),
            events: VecDeque::new(),
            order_log: Vec::new(),
            fill_log: Vec::new(),
        }
    }

    pub fn instrument(&self) -> &InstrumentId {
        &self.instrument
    }

    pub fn config(&self) -> OrderBookExchangeSimulatorConfig {
        self.config
    }

    pub fn live_order(&self, local_order_id: &ClientOrderId) -> Option<&SimulatedOrder> {
        self.live_orders.get(local_order_id)
    }

    pub fn real_queue(&self, side: Side, price: f64) -> Vec<OrderId> {
        self.real_queues
            .get(&LevelKey::new(side, price))
            .map(|queue| queue.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn order_log(&self) -> &[SimulatedOrderLogRecord] {
        &self.order_log
    }

    pub fn fill_log(&self) -> &[SimulatedFillLogRecord] {
        &self.fill_log
    }

    pub fn write_order_log_csv(&self, path: impl AsRef<Path>) -> io::Result<()> {
        write_csv(
            path.as_ref(),
            &[
                "timestamp",
                "event",
                "local_order_id",
                "exchange_order_id",
                "side",
                "price",
                "size",
                "remaining_size",
                "visible_timestamp",
                "attached_behind_order_id",
                "reason",
            ],
            self.order_log
                .iter()
                .map(SimulatedOrderLogRecord::to_csv_row),
        )
    }

    pub fn write_fill_log_csv(&self, path: impl AsRef<Path>) -> io::Result<()> {
        write_csv(
            path.as_ref(),
            &[
                "timestamp",
                "fill_id",
                "local_order_id",
                "side",
                "price",
                "quantity",
                "fee_quote",
                "remaining_size",
                "fully_filled",
            ],
            self.fill_log.iter().map(SimulatedFillLogRecord::to_csv_row),
        )
    }

    pub fn write_csv_logs(
        &self,
        order_log_path: impl AsRef<Path>,
        fill_log_path: impl AsRef<Path>,
    ) -> io::Result<()> {
        self.write_order_log_csv(order_log_path)?;
        self.write_fill_log_csv(fill_log_path)?;
        Ok(())
    }

    pub fn submit_generic(
        &mut self,
        timestamp: Timestamp,
        order: GenericOrder,
    ) -> Result<SimulatedExchangeOrder, ExecutionError> {
        validate_positive_finite("price", order.price)?;
        validate_positive_finite("size", order.size)?;
        let visible_timestamp = timestamp.saturating_add(self.config.submit_latency_ns());
        let exchange_order = SimulatedExchangeOrder {
            timestamp,
            visible_timestamp,
            local_order_id: order.local_order_id.clone(),
            side: order.side,
            price: order.price,
            size: order.size,
        };
        self.order_log
            .push(SimulatedOrderLogRecord::submit_requested(
                timestamp,
                visible_timestamp,
                &order,
            ));
        let sequence = self.next_sequence();
        self.pending_submissions.push(PendingSubmission {
            visible_timestamp,
            sequence,
            order,
        });
        Ok(exchange_order)
    }

    pub fn cancel_generic(
        &mut self,
        timestamp: Timestamp,
        cancel: GenericCancel,
    ) -> Result<SimulatedCancelRequest, ExecutionError> {
        let visible_timestamp = timestamp.saturating_add(self.config.cancel_latency_ns());
        let request = SimulatedCancelRequest {
            timestamp,
            visible_timestamp,
            local_order_id: cancel.local_order_id.clone(),
            exchange_order_id: cancel.exchange_order_id.clone(),
        };
        self.order_log
            .push(SimulatedOrderLogRecord::cancel_requested(
                timestamp,
                visible_timestamp,
                &cancel,
            ));
        if self.can_cancel(&cancel.local_order_id) {
            let sequence = self.next_sequence();
            self.pending_cancels.push(PendingCancel {
                visible_timestamp,
                sequence,
                cancel,
            });
        } else {
            let reason = "unknown simulated order".to_owned();
            self.order_log
                .push(SimulatedOrderLogRecord::cancel_rejected(
                    timestamp,
                    cancel.local_order_id.clone(),
                    cancel.exchange_order_id.clone(),
                    reason.clone(),
                ));
            self.events.push_back(OrderEvent::CancelRejected {
                timestamp,
                client_order_id: cancel.local_order_id,
                reason,
            });
        }
        Ok(request)
    }

    pub fn poll_events(&mut self) -> Vec<OrderEvent> {
        self.events.drain(..).collect()
    }

    pub fn advance_to(&mut self, timestamp: Timestamp) {
        loop {
            let submit = self.next_due_submission(timestamp);
            let cancel = self.next_due_cancel(timestamp);
            match (submit, cancel) {
                (Some((submit_index, submit_key)), Some((cancel_index, cancel_key))) => {
                    if submit_key <= cancel_key {
                        let pending = self.pending_submissions.remove(submit_index);
                        self.activate_submission(pending);
                    } else {
                        let pending = self.pending_cancels.remove(cancel_index);
                        self.activate_cancel(pending);
                    }
                }
                (Some((submit_index, _)), None) => {
                    let pending = self.pending_submissions.remove(submit_index);
                    self.activate_submission(pending);
                }
                (None, Some((cancel_index, _))) => {
                    let pending = self.pending_cancels.remove(cancel_index);
                    self.activate_cancel(pending);
                }
                (None, None) => break,
            }
        }
    }

    pub fn on_market_data_packet(&mut self, packet: &MarketDataPacket) {
        for update in packet.updates() {
            self.on_market_data_update(update);
        }
    }

    pub fn on_market_data_update(&mut self, update: &MarketDataUpdate) {
        self.advance_to(update.timestamp());
        if update.instrument() != &self.instrument {
            return;
        }
        if let Some(snapshot) = update.as_book_snapshot() {
            self.on_book_snapshot(snapshot);
        }
        if let Some(trade) = update.as_trade_update() {
            self.on_trade_update(update.instrument(), trade);
        }
        if let Some(order_update) = update.as_order_book_update() {
            self.on_order_book_update(update.instrument(), order_update);
        }
    }

    pub fn on_book_snapshot(&mut self, snapshot: &BookSnapshot) {
        if snapshot.instrument != self.instrument {
            return;
        }
        self.advance_to(snapshot.timestamp);
        self.real_queues.clear();
        self.real_order_locations.clear();
        self.insert_snapshot_levels(Side::Buy, &snapshot.bids);
        self.insert_snapshot_levels(Side::Sell, &snapshot.asks);
        self.refresh_front_attachments();
    }

    pub fn on_order_book_update(&mut self, instrument: &InstrumentId, update: &OrderBookUpdate) {
        if instrument != &self.instrument {
            return;
        }
        self.advance_to(update.book_update.timestamp);
        self.apply_real_order_update(update);
    }

    pub fn on_trade_update(&mut self, instrument: &InstrumentId, update: &TradeUpdate) {
        if instrument != &self.instrument {
            return;
        }
        self.advance_to(update.timestamp);
        let resting_side = opposite_side(update.side);
        self.fill_front_orders(update.timestamp, resting_side, update.price, update.size);
    }

    fn insert_snapshot_levels(&mut self, side: Side, levels: &[FeedBookLevel]) {
        for level in levels {
            let key = LevelKey::new(side, level.price);
            for order in &level.orders {
                self.insert_snapshot_order(key, order);
            }
        }
    }

    fn insert_snapshot_order(&mut self, key: LevelKey, order: &BookOrder) {
        let Some(order_id) = &order.order_id else {
            return;
        };
        self.real_queues
            .entry(key)
            .or_default()
            .push_back(order_id.clone());
        self.real_order_locations.insert(order_id.clone(), key);
    }

    fn apply_real_order_update(&mut self, update: &OrderBookUpdate) {
        let order_id = update.order_id.clone();
        if let (Some(previous_side), Some(previous_price)) =
            (update.previous_order_side, update.previous_order_price)
        {
            self.remove_real_order_from_key(
                &order_id,
                LevelKey::new(previous_side, previous_price),
            );
        }

        let key = LevelKey::new(update.book_update.side, update.book_update.price);
        if update.order_qty_after <= 0.0 {
            self.remove_real_order(&order_id, key);
            return;
        }

        if let Some(current_key) = self.real_order_locations.get(&order_id).copied() {
            if current_key == key {
                return;
            }
            self.remove_real_order_from_key(&order_id, current_key);
        }
        self.real_queues
            .entry(key)
            .or_default()
            .push_back(order_id.clone());
        self.real_order_locations.insert(order_id, key);
    }

    fn remove_real_order(&mut self, order_id: &OrderId, fallback_key: LevelKey) {
        let key = self
            .real_order_locations
            .remove(order_id)
            .unwrap_or(fallback_key);
        self.remove_real_order_from_key(order_id, key);
    }

    fn remove_real_order_from_key(&mut self, order_id: &OrderId, key: LevelKey) {
        let Some(previous_ahead_order_id) = self.remove_from_queue(order_id, key) else {
            return;
        };
        self.real_order_locations.remove(order_id);
        self.reanchor_simulated_orders(order_id, key, previous_ahead_order_id);
    }

    fn remove_from_queue(&mut self, order_id: &OrderId, key: LevelKey) -> Option<Option<OrderId>> {
        let queue = self.real_queues.get_mut(&key)?;
        let index = queue.iter().position(|queued_id| queued_id == order_id)?;
        let previous_ahead_order_id = (index > 0).then(|| queue[index - 1].clone());
        queue.remove(index);
        if queue.is_empty() {
            self.real_queues.remove(&key);
        }
        Some(previous_ahead_order_id)
    }

    fn reanchor_simulated_orders(
        &mut self,
        removed_order_id: &OrderId,
        key: LevelKey,
        previous_ahead_order_id: Option<OrderId>,
    ) {
        for order in self.live_orders.values_mut() {
            if LevelKey::new(order.side, order.price) == key
                && order.attached_behind_order_id.as_ref() == Some(removed_order_id)
            {
                order.attached_behind_order_id = previous_ahead_order_id.clone();
            }
        }
    }

    fn refresh_front_attachments(&mut self) {
        let attachments = self
            .live_orders
            .iter()
            .map(|(local_order_id, order)| {
                let key = LevelKey::new(order.side, order.price);
                let attachment = self
                    .real_queues
                    .get(&key)
                    .and_then(|queue| queue.back().cloned());
                (local_order_id.clone(), attachment)
            })
            .collect::<Vec<_>>();
        for (local_order_id, attachment) in attachments {
            if let Some(order) = self.live_orders.get_mut(&local_order_id) {
                order.attached_behind_order_id = attachment;
            }
        }
    }

    fn fill_front_orders(
        &mut self,
        timestamp: Timestamp,
        resting_side: Side,
        price: f64,
        quantity: f64,
    ) {
        if quantity <= 0.0 {
            return;
        }
        let price_key = price.to_bits();
        let mut remaining_trade_size = quantity;
        let mut candidates = self
            .live_orders
            .iter()
            .filter_map(|(local_order_id, order)| {
                (order.side == resting_side
                    && order.price.to_bits() == price_key
                    && order.attached_behind_order_id.is_none())
                .then_some((order.sequence, local_order_id.clone()))
            })
            .collect::<Vec<_>>();
        candidates.sort_by_key(|(sequence, _)| *sequence);

        for (_, local_order_id) in candidates {
            if remaining_trade_size <= 0.0 {
                break;
            }
            let Some((fill_quantity, side, remaining_size, fully_filled)) = ({
                let Some(order) = self.live_orders.get_mut(&local_order_id) else {
                    continue;
                };
                let fill_quantity = order.remaining_size.min(remaining_trade_size);
                if fill_quantity <= 0.0 {
                    continue;
                }
                remaining_trade_size -= fill_quantity;
                order.remaining_size = (order.remaining_size - fill_quantity).max(0.0);
                let fully_filled = order.remaining_size <= f64::EPSILON;
                if fully_filled {
                    order.remaining_size = 0.0;
                }
                Some((
                    fill_quantity,
                    order.side,
                    order.remaining_size,
                    fully_filled,
                ))
            }) else {
                continue;
            };
            let fill_id = self.next_fill_id();
            self.order_log.push(SimulatedOrderLogRecord::filled(
                timestamp,
                local_order_id.clone(),
                side,
                price,
                fill_quantity,
                remaining_size,
            ));
            self.fill_log.push(SimulatedFillLogRecord {
                timestamp,
                fill_id: fill_id.clone(),
                local_order_id: local_order_id.clone(),
                side,
                price,
                quantity: fill_quantity,
                fee_quote: 0.0,
                remaining_size,
                fully_filled,
            });
            self.events.push_back(OrderEvent::Filled {
                timestamp,
                client_order_id: local_order_id.clone(),
                fill_id,
                side,
                price,
                quantity: fill_quantity,
                fee_quote: 0.0,
            });
            if fully_filled {
                self.live_orders.remove(&local_order_id);
                self.remove_pending_cancels_for(&local_order_id);
            }
        }
    }

    fn activate_submission(&mut self, pending: PendingSubmission) {
        if self.live_orders.contains_key(&pending.order.local_order_id) {
            let reason = "duplicate simulated order".to_owned();
            self.order_log.push(SimulatedOrderLogRecord::rejected(
                pending.visible_timestamp,
                &pending.order,
                reason.clone(),
            ));
            self.events.push_back(OrderEvent::Rejected {
                timestamp: pending.visible_timestamp,
                client_order_id: pending.order.local_order_id,
                reason,
            });
            return;
        }
        let exchange_order_id = self.next_exchange_order_id();
        let key = LevelKey::new(pending.order.side, pending.order.price);
        let attached_behind_order_id = self
            .real_queues
            .get(&key)
            .and_then(|queue| queue.back().cloned());
        let order = SimulatedOrder {
            local_order_id: pending.order.local_order_id.clone(),
            exchange_order_id: exchange_order_id.clone(),
            side: pending.order.side,
            price: pending.order.price,
            size: pending.order.size,
            remaining_size: pending.order.size,
            attached_behind_order_id,
            accepted_timestamp: pending.visible_timestamp,
            sequence: self.next_exchange_order_sequence - 1,
        };
        self.order_log.push(SimulatedOrderLogRecord::accepted(
            pending.visible_timestamp,
            &order,
        ));
        self.live_orders
            .insert(pending.order.local_order_id.clone(), order);
        self.events.push_back(OrderEvent::Accepted {
            timestamp: pending.visible_timestamp,
            client_order_id: pending.order.local_order_id,
            venue_order_id: exchange_order_id,
        });
    }

    fn activate_cancel(&mut self, pending: PendingCancel) {
        if let Some(pending_submission) =
            self.remove_pending_submission(&pending.cancel.local_order_id)
        {
            self.order_log
                .push(SimulatedOrderLogRecord::pending_cancel_accepted(
                    pending.visible_timestamp,
                    &pending_submission.order,
                ));
            self.events.push_back(OrderEvent::CancelAccepted {
                timestamp: pending.visible_timestamp,
                client_order_id: pending.cancel.local_order_id,
            });
            return;
        }

        if let Some(order) = self.live_orders.remove(&pending.cancel.local_order_id) {
            self.order_log
                .push(SimulatedOrderLogRecord::cancel_accepted(
                    pending.visible_timestamp,
                    pending.cancel.local_order_id.clone(),
                    Some(&order),
                ));
            self.events.push_back(OrderEvent::CancelAccepted {
                timestamp: pending.visible_timestamp,
                client_order_id: pending.cancel.local_order_id,
            });
        } else {
            let reason = "unknown simulated order".to_owned();
            self.order_log
                .push(SimulatedOrderLogRecord::cancel_rejected(
                    pending.visible_timestamp,
                    pending.cancel.local_order_id.clone(),
                    pending.cancel.exchange_order_id.clone(),
                    reason.clone(),
                ));
            self.events.push_back(OrderEvent::CancelRejected {
                timestamp: pending.visible_timestamp,
                client_order_id: pending.cancel.local_order_id,
                reason,
            });
        }
    }

    fn next_due_submission(&self, timestamp: Timestamp) -> Option<(usize, (Timestamp, u64))> {
        self.pending_submissions
            .iter()
            .enumerate()
            .filter(|(_, pending)| pending.visible_timestamp <= timestamp)
            .map(|(index, pending)| (index, (pending.visible_timestamp, pending.sequence)))
            .min_by_key(|(_, key)| *key)
    }

    fn next_due_cancel(&self, timestamp: Timestamp) -> Option<(usize, (Timestamp, u64))> {
        self.pending_cancels
            .iter()
            .enumerate()
            .filter(|(_, pending)| pending.visible_timestamp <= timestamp)
            .map(|(index, pending)| (index, (pending.visible_timestamp, pending.sequence)))
            .min_by_key(|(_, key)| *key)
    }

    fn can_cancel(&self, local_order_id: &ClientOrderId) -> bool {
        self.live_orders.contains_key(local_order_id)
            || self
                .pending_submissions
                .iter()
                .any(|pending| &pending.order.local_order_id == local_order_id)
    }

    fn remove_pending_submission(
        &mut self,
        local_order_id: &ClientOrderId,
    ) -> Option<PendingSubmission> {
        let index = self
            .pending_submissions
            .iter()
            .position(|pending| &pending.order.local_order_id == local_order_id)?;
        Some(self.pending_submissions.remove(index))
    }

    fn remove_pending_cancels_for(&mut self, local_order_id: &ClientOrderId) {
        self.pending_cancels
            .retain(|pending| &pending.cancel.local_order_id != local_order_id);
    }

    fn next_sequence(&mut self) -> u64 {
        let sequence = self.next_request_sequence;
        self.next_request_sequence += 1;
        sequence
    }

    fn next_exchange_order_id(&mut self) -> VenueOrderId {
        let sequence = self.next_exchange_order_sequence;
        self.next_exchange_order_sequence += 1;
        VenueOrderId::from(format!("sim-{sequence}"))
    }

    fn next_fill_id(&mut self) -> String {
        let sequence = self.next_fill_sequence;
        self.next_fill_sequence += 1;
        format!("sim-fill-{sequence}")
    }
}

impl Gateway for OrderBookExchangeSimulator {
    type ExchangeOrder = SimulatedExchangeOrder;
    type ExchangeCancel = SimulatedCancelRequest;

    fn submit_order(
        &mut self,
        timestamp: Timestamp,
        order: GenericOrder,
    ) -> Result<Self::ExchangeOrder, ExecutionError> {
        self.submit_generic(timestamp, order)
    }

    fn cancel_order(
        &mut self,
        timestamp: Timestamp,
        cancel: GenericCancel,
    ) -> Result<Self::ExchangeCancel, ExecutionError> {
        self.cancel_generic(timestamp, cancel)
    }

    fn poll_order_events(&mut self) -> Vec<OrderEvent> {
        self.poll_events()
    }
}

impl ExecutionVenue for OrderBookExchangeSimulator {
    fn submit(&mut self, request: SubmitOrderRequest) -> Result<(), ExecutionError> {
        ensure_instrument(&self.instrument, &request.instrument)?;
        if request.order_type != OrderType::Limit || request.time_in_force != TimeInForce::Gtc {
            return Err(ExecutionError::new(
                "simulator only supports GTC limit orders",
            ));
        }
        self.submit_generic(request.timestamp, GenericOrder::from(&request))?;
        Ok(())
    }

    fn cancel(&mut self, request: CancelOrderRequest) -> Result<(), ExecutionError> {
        ensure_instrument(&self.instrument, &request.instrument)?;
        self.cancel_generic(request.timestamp, GenericCancel::from(&request))?;
        Ok(())
    }

    fn poll(&mut self) -> Vec<OrderEvent> {
        self.poll_events()
    }
}

fn validate_positive_finite(field: &'static str, value: f64) -> Result<(), ExecutionError> {
    if value.is_finite() && value > 0.0 {
        Ok(())
    } else {
        Err(ExecutionError::new(format!(
            "{field} must be positive and finite"
        )))
    }
}

fn ensure_instrument(expected: &InstrumentId, actual: &InstrumentId) -> Result<(), ExecutionError> {
    if expected == actual {
        Ok(())
    } else {
        Err(ExecutionError::new(format!(
            "simulator instrument {expected} does not match request instrument {actual}"
        )))
    }
}

fn side_rank(side: Side) -> u8 {
    match side {
        Side::Buy => 0,
        Side::Sell => 1,
    }
}

fn opposite_side(side: Side) -> Side {
    match side {
        Side::Buy => Side::Sell,
        Side::Sell => Side::Buy,
    }
}

fn side_text(side: Side) -> &'static str {
    match side {
        Side::Buy => "buy",
        Side::Sell => "sell",
    }
}

fn option_to_string<T: ToString>(value: Option<T>) -> String {
    value.map(|value| value.to_string()).unwrap_or_default()
}

fn write_csv(
    path: &Path,
    header: &[&str],
    rows: impl IntoIterator<Item = Vec<String>>,
) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let mut file = File::create(path)?;
    write_csv_row(
        &mut file,
        header.iter().map(|cell| (*cell).to_owned()).collect(),
    )?;
    for row in rows {
        write_csv_row(&mut file, row)?;
    }
    Ok(())
}

fn write_csv_row(writer: &mut impl Write, cells: Vec<String>) -> io::Result<()> {
    for (index, cell) in cells.into_iter().enumerate() {
        if index > 0 {
            writer.write_all(b",")?;
        }
        writer.write_all(csv_escape(&cell).as_bytes())?;
    }
    writer.write_all(b"\n")
}

fn csv_escape(value: &str) -> String {
    if value.contains(',') || value.contains('"') || value.contains('\n') || value.contains('\r') {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use algo_mm_engine::MarketDataUpdate;
    use algo_mm_feed::{BookUpdate, FeedBookLevel, OrderBookUpdate};

    #[test]
    fn submit_accepts_when_market_data_reaches_submit_latency() {
        let mut simulator = simulator(5, 0);
        let local_order_id = ClientOrderId::from("local-1");
        simulator
            .submit_order(
                1_000,
                GenericOrder::new(local_order_id.clone(), Side::Buy, 100.0, 10.0),
            )
            .unwrap();

        simulator.advance_to(5_000_999);
        assert!(simulator.poll_order_events().is_empty());

        simulator.advance_to(5_001_000);
        assert_eq!(
            simulator.poll_order_events(),
            vec![OrderEvent::Accepted {
                timestamp: 5_001_000,
                client_order_id: local_order_id,
                venue_order_id: VenueOrderId::from("sim-1"),
            }]
        );
    }

    #[test]
    fn submitted_order_reanchors_when_attached_real_order_cancels() {
        let mut simulator = simulator(0, 0);
        simulator.on_book_snapshot(&BookSnapshot::new(
            0,
            "KURU.MONUSDC",
            vec![FeedBookLevel::new(
                100.0,
                vec![BookOrder::new("real-a", 3.0), BookOrder::new("real-b", 4.0)],
            )],
            Vec::<FeedBookLevel>::new(),
        ));
        let local_order_id = ClientOrderId::from("local-1");
        simulator
            .submit_order(
                1,
                GenericOrder::new(local_order_id.clone(), Side::Buy, 100.0, 5.0),
            )
            .unwrap();
        simulator.advance_to(1);
        simulator.poll_order_events();

        assert_eq!(
            simulator
                .live_order(&local_order_id)
                .unwrap()
                .attached_behind_order_id,
            Some(OrderId::from("real-b"))
        );

        simulator.on_order_book_update(
            &InstrumentId::from("KURU.MONUSDC"),
            &OrderBookUpdate::new(
                BookUpdate::new(2, Side::Buy, 100.0, 7.0, 3.0),
                "real-b",
                0.0,
            ),
        );
        assert_eq!(
            simulator
                .live_order(&local_order_id)
                .unwrap()
                .attached_behind_order_id,
            Some(OrderId::from("real-a"))
        );

        simulator.on_order_book_update(
            &InstrumentId::from("KURU.MONUSDC"),
            &OrderBookUpdate::new(
                BookUpdate::new(3, Side::Buy, 100.0, 3.0, 0.0),
                "real-a",
                0.0,
            ),
        );
        assert_eq!(
            simulator
                .live_order(&local_order_id)
                .unwrap()
                .attached_behind_order_id,
            None
        );
    }

    #[test]
    fn front_order_fills_from_trade_without_creating_market_data() {
        let mut simulator = simulator(0, 0);
        let local_order_id = ClientOrderId::from("local-1");
        simulator
            .submit_order(
                1,
                GenericOrder::new(local_order_id.clone(), Side::Sell, 101.0, 10.0),
            )
            .unwrap();
        simulator.advance_to(1);
        simulator.poll_order_events();

        simulator.on_trade_update(
            &InstrumentId::from("KURU.MONUSDC"),
            &TradeUpdate::new(2, Side::Buy, 101.0, 4.0),
        );

        assert_eq!(
            simulator.poll_order_events(),
            vec![OrderEvent::Filled {
                timestamp: 2,
                client_order_id: local_order_id.clone(),
                fill_id: "sim-fill-1".to_owned(),
                side: Side::Sell,
                price: 101.0,
                quantity: 4.0,
                fee_quote: 0.0,
            }]
        );
        assert_eq!(
            simulator
                .live_order(&local_order_id)
                .unwrap()
                .remaining_size,
            6.0
        );
    }

    #[test]
    fn writes_order_and_fill_csv_logs() {
        let mut simulator = simulator(0, 0);
        let local_order_id = ClientOrderId::from("local-1");
        simulator
            .submit_order(
                1,
                GenericOrder::new(local_order_id.clone(), Side::Sell, 101.0, 10.0),
            )
            .unwrap();
        simulator.advance_to(1);
        simulator.poll_order_events();

        simulator.on_trade_update(
            &InstrumentId::from("KURU.MONUSDC"),
            &TradeUpdate::new(2, Side::Buy, 101.0, 4.0),
        );

        let root =
            std::env::temp_dir().join(format!("algo-mm-simulator-log-test-{}", std::process::id()));
        let order_path = root.join("orders.csv");
        let fill_path = root.join("fills.csv");
        simulator.write_csv_logs(&order_path, &fill_path).unwrap();

        let orders = fs::read_to_string(&order_path).unwrap();
        assert!(orders.starts_with(
            "timestamp,event,local_order_id,exchange_order_id,side,price,size,remaining_size,visible_timestamp,attached_behind_order_id,reason\n"
        ));
        assert!(orders.contains("1,submit_requested,local-1,,sell,101,10,,1,,"));
        assert!(orders.contains("1,accepted,local-1,sim-1,sell,101,10,10,1,,"));
        assert!(orders.contains("2,filled,local-1,,sell,101,4,6,,,"));

        let fills = fs::read_to_string(&fill_path).unwrap();
        assert!(fills.starts_with(
            "timestamp,fill_id,local_order_id,side,price,quantity,fee_quote,remaining_size,fully_filled\n"
        ));
        assert!(fills.contains("2,sim-fill-1,local-1,sell,101,4,0,6,false"));

        let _ = fs::remove_file(order_path);
        let _ = fs::remove_file(fill_path);
        let _ = fs::remove_dir(root);
    }

    #[test]
    fn cancel_accepts_when_market_data_reaches_cancel_latency() {
        let mut simulator = simulator(0, 5);
        let local_order_id = ClientOrderId::from("local-1");
        simulator
            .submit_order(
                1,
                GenericOrder::new(local_order_id.clone(), Side::Buy, 100.0, 10.0),
            )
            .unwrap();
        simulator.advance_to(1);
        simulator.poll_order_events();

        simulator
            .cancel_order(10, GenericCancel::new(local_order_id.clone(), None))
            .unwrap();
        simulator.advance_to(5_000_009);
        assert!(simulator.poll_order_events().is_empty());

        simulator.advance_to(5_000_010);
        assert_eq!(
            simulator.poll_order_events(),
            vec![OrderEvent::CancelAccepted {
                timestamp: 5_000_010,
                client_order_id: local_order_id.clone(),
            }]
        );
        assert!(simulator.live_order(&local_order_id).is_none());
    }

    #[test]
    fn market_data_update_entrypoint_processes_order_stream() {
        let mut simulator = simulator(0, 0);
        simulator.on_market_data_update(&MarketDataUpdate::book_snapshot(BookSnapshot::new(
            1,
            "KURU.MONUSDC",
            vec![FeedBookLevel::new(
                100.0,
                vec![BookOrder::new("real-a", 3.0)],
            )],
            Vec::<FeedBookLevel>::new(),
        )));

        assert_eq!(
            simulator.real_queue(Side::Buy, 100.0),
            vec![OrderId::from("real-a")]
        );
    }

    fn simulator(
        submit_latency_to_md_ms: u64,
        cancel_latency_to_md_ms: u64,
    ) -> OrderBookExchangeSimulator {
        OrderBookExchangeSimulator::new(
            "KURU.MONUSDC",
            OrderBookExchangeSimulatorConfig::new(submit_latency_to_md_ms, cancel_latency_to_md_ms),
        )
    }
}
