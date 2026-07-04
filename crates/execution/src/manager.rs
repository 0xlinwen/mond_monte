use crate::transitions::{
    apply_accepted, apply_cancel_accepted, apply_cancel_rejected, apply_expired, apply_fill,
    apply_modify_accepted, apply_modify_rejected, apply_rejected, validate_positive_finite,
};
use crate::{
    CancelOrderRequest, LiveOrder, ModifyOrderRequest, OrderEvent, OrderManagerError, OrderRequest,
    OrderStatus, SubmitOrderRequest,
};
use algo_mm_actors::{ActorOrderStatus, OrderIntent, RestingOrder};
use algo_mm_core::{
    ActorId, ClientOrderId, InstrumentId, OrderType, Side, StrategyId, TimeInForce, Timestamp,
};
use std::collections::{BTreeMap, BTreeSet};

pub struct OrderManager {
    strategy_id: StrategyId,
    next_nonce: u64,
    orders: BTreeMap<ClientOrderId, LiveOrder>,
}

struct OrderDraft {
    actor_id: ActorId,
    instrument: InstrumentId,
    side: Side,
    order_type: OrderType,
    time_in_force: TimeInForce,
    price: f64,
    quantity: f64,
}

impl OrderManager {
    pub fn new(strategy_id: impl Into<StrategyId>) -> Self {
        Self {
            strategy_id: strategy_id.into(),
            next_nonce: 1,
            orders: BTreeMap::new(),
        }
    }

    pub fn strategy_id(&self) -> &StrategyId {
        &self.strategy_id
    }

    pub fn orders(&self) -> &BTreeMap<ClientOrderId, LiveOrder> {
        &self.orders
    }

    pub fn live_order(&self, client_order_id: &ClientOrderId) -> Option<&LiveOrder> {
        self.orders.get(client_order_id)
    }

    pub fn resting_orders_for(
        &self,
        actor_id: &ActorId,
        instrument: &InstrumentId,
    ) -> Vec<RestingOrder> {
        self.orders
            .values()
            .filter(|order| {
                &order.actor_id == actor_id && &order.instrument == instrument && order.is_resting()
            })
            .map(|order| RestingOrder {
                side: order.side,
                price: order.pending_price.unwrap_or(order.price),
                quantity: order.pending_quantity.unwrap_or(order.remaining_quantity),
                status: actor_order_status(order.status),
            })
            .collect()
    }

    pub fn apply_intents(
        &mut self,
        intents: impl IntoIterator<Item = OrderIntent>,
        timestamp: Timestamp,
    ) -> Result<Vec<OrderRequest>, OrderManagerError> {
        let mut requests = Vec::new();
        for intent in intents {
            match intent {
                OrderIntent::SubmitLimit {
                    actor_id,
                    instrument,
                    side,
                    price,
                    quantity,
                } => {
                    requests.push(self.submit_order(
                        OrderDraft {
                            actor_id,
                            instrument,
                            side,
                            order_type: OrderType::Limit,
                            time_in_force: TimeInForce::Gtc,
                            price,
                            quantity,
                        },
                        timestamp,
                    )?);
                }
                OrderIntent::SubmitIoc {
                    actor_id,
                    instrument,
                    side,
                    limit_price,
                    quantity,
                } => {
                    requests.push(self.submit_order(
                        OrderDraft {
                            actor_id,
                            instrument,
                            side,
                            order_type: OrderType::Ioc,
                            time_in_force: TimeInForce::Ioc,
                            price: limit_price,
                            quantity,
                        },
                        timestamp,
                    )?);
                }
                OrderIntent::ModifyLimit {
                    actor_id,
                    instrument,
                    side,
                    price,
                    quantity,
                } => {
                    if let Some(request) =
                        self.modify_one(&actor_id, &instrument, side, price, quantity, timestamp)?
                    {
                        requests.push(request);
                    }
                }
                OrderIntent::Cancel {
                    actor_id,
                    instrument,
                    side,
                } => {
                    if let Some(request) =
                        self.cancel_one(&actor_id, &instrument, side, timestamp)?
                    {
                        requests.push(request);
                    }
                }
                OrderIntent::CancelAllForActor {
                    actor_id,
                    instrument,
                } => {
                    requests.extend(self.cancel_all_for_actor(
                        &actor_id,
                        &instrument,
                        timestamp,
                    )?);
                }
            }
        }
        Ok(requests)
    }

    pub fn apply_order_event(
        &mut self,
        event: OrderEvent,
    ) -> Result<Option<OrderEvent>, OrderManagerError> {
        let client_order_id = event.client_order_id().clone();
        let order = self
            .orders
            .get_mut(&client_order_id)
            .ok_or_else(|| OrderManagerError::UnknownOrder(client_order_id.clone()))?;

        let changed = match &event {
            OrderEvent::Accepted {
                timestamp,
                venue_order_id,
                ..
            } => apply_accepted(order, *timestamp, venue_order_id.clone())?,
            OrderEvent::Rejected {
                timestamp, reason, ..
            } => apply_rejected(order, *timestamp, reason)?,
            OrderEvent::CancelAccepted { timestamp, .. } => {
                apply_cancel_accepted(order, *timestamp)?
            }
            OrderEvent::CancelRejected {
                timestamp, reason, ..
            } => apply_cancel_rejected(order, *timestamp, reason)?,
            OrderEvent::ModifyAccepted {
                timestamp,
                price,
                quantity,
                ..
            } => apply_modify_accepted(order, *timestamp, *price, *quantity)?,
            OrderEvent::ModifyRejected {
                timestamp, reason, ..
            } => apply_modify_rejected(order, *timestamp, reason)?,
            OrderEvent::Filled {
                timestamp,
                fill_id,
                side,
                price,
                quantity,
                fee_quote,
                ..
            } => apply_fill(
                order, *timestamp, fill_id, *side, *price, *quantity, *fee_quote,
            )?,
            OrderEvent::Expired { timestamp, .. } => apply_expired(order, *timestamp)?,
        };

        Ok(changed.then_some(event))
    }

    fn submit_order(
        &mut self,
        draft: OrderDraft,
        timestamp: Timestamp,
    ) -> Result<OrderRequest, OrderManagerError> {
        validate_positive_finite("price", draft.price)?;
        validate_positive_finite("quantity", draft.quantity)?;

        let client_order_id = self.next_client_order_id(&draft.actor_id, draft.side);
        let order = LiveOrder {
            client_order_id: client_order_id.clone(),
            venue_order_id: None,
            strategy_id: self.strategy_id.clone(),
            actor_id: draft.actor_id.clone(),
            instrument: draft.instrument.clone(),
            side: draft.side,
            order_type: draft.order_type,
            time_in_force: draft.time_in_force,
            price: draft.price,
            quantity: draft.quantity,
            remaining_quantity: draft.quantity,
            filled_quantity: 0.0,
            fee_quote: 0.0,
            status: OrderStatus::PendingSubmit,
            created_timestamp: timestamp,
            updated_timestamp: timestamp,
            pending_price: None,
            pending_quantity: None,
            fill_ids: BTreeSet::new(),
        };
        self.orders.insert(client_order_id.clone(), order);

        Ok(OrderRequest::Submit(SubmitOrderRequest {
            timestamp,
            client_order_id,
            actor_id: draft.actor_id,
            instrument: draft.instrument,
            side: draft.side,
            order_type: draft.order_type,
            time_in_force: draft.time_in_force,
            price: draft.price,
            quantity: draft.quantity,
        }))
    }

    fn cancel_one(
        &mut self,
        actor_id: &ActorId,
        instrument: &InstrumentId,
        side: Side,
        timestamp: Timestamp,
    ) -> Result<Option<OrderRequest>, OrderManagerError> {
        let Some(client_order_id) = self
            .orders
            .iter()
            .find(|(_, order)| {
                &order.actor_id == actor_id
                    && &order.instrument == instrument
                    && order.side == side
                    && order.is_cancelable()
            })
            .map(|(client_order_id, _)| client_order_id.clone())
        else {
            return Ok(None);
        };

        self.cancel_by_id(&client_order_id, timestamp).map(Some)
    }

    fn modify_one(
        &mut self,
        actor_id: &ActorId,
        instrument: &InstrumentId,
        side: Side,
        price: f64,
        quantity: f64,
        timestamp: Timestamp,
    ) -> Result<Option<OrderRequest>, OrderManagerError> {
        validate_positive_finite("price", price)?;
        validate_positive_finite("quantity", quantity)?;

        let Some(client_order_id) = self
            .orders
            .iter()
            .find(|(_, order)| {
                &order.actor_id == actor_id
                    && &order.instrument == instrument
                    && order.side == side
                    && order.is_modifiable()
            })
            .map(|(client_order_id, _)| client_order_id.clone())
        else {
            return Ok(None);
        };

        self.modify_by_id(&client_order_id, price, quantity, timestamp)
            .map(Some)
    }

    fn cancel_all_for_actor(
        &mut self,
        actor_id: &ActorId,
        instrument: &InstrumentId,
        timestamp: Timestamp,
    ) -> Result<Vec<OrderRequest>, OrderManagerError> {
        let client_order_ids = self
            .orders
            .iter()
            .filter(|(_, order)| {
                &order.actor_id == actor_id
                    && &order.instrument == instrument
                    && order.is_cancelable()
            })
            .map(|(client_order_id, _)| client_order_id.clone())
            .collect::<Vec<_>>();

        client_order_ids
            .iter()
            .map(|client_order_id| self.cancel_by_id(client_order_id, timestamp))
            .collect()
    }

    fn cancel_by_id(
        &mut self,
        client_order_id: &ClientOrderId,
        timestamp: Timestamp,
    ) -> Result<OrderRequest, OrderManagerError> {
        let order = self
            .orders
            .get_mut(client_order_id)
            .ok_or_else(|| OrderManagerError::UnknownOrder(client_order_id.clone()))?;

        if !order.is_cancelable() {
            return Err(OrderManagerError::InvalidTransition {
                client_order_id: client_order_id.clone(),
                status: order.status,
                event: "cancel",
            });
        }

        order.status = OrderStatus::PendingCancel;
        order.pending_price = None;
        order.pending_quantity = None;
        order.updated_timestamp = timestamp;

        Ok(OrderRequest::Cancel(CancelOrderRequest {
            timestamp,
            client_order_id: order.client_order_id.clone(),
            venue_order_id: order.venue_order_id.clone(),
            actor_id: order.actor_id.clone(),
            instrument: order.instrument.clone(),
            side: order.side,
        }))
    }

    fn modify_by_id(
        &mut self,
        client_order_id: &ClientOrderId,
        price: f64,
        quantity: f64,
        timestamp: Timestamp,
    ) -> Result<OrderRequest, OrderManagerError> {
        let order = self
            .orders
            .get_mut(client_order_id)
            .ok_or_else(|| OrderManagerError::UnknownOrder(client_order_id.clone()))?;

        if !order.is_modifiable() {
            return Err(OrderManagerError::InvalidTransition {
                client_order_id: client_order_id.clone(),
                status: order.status,
                event: "modify",
            });
        }

        order.status = OrderStatus::PendingModify;
        order.pending_price = Some(price);
        order.pending_quantity = Some(quantity);
        order.updated_timestamp = timestamp;

        Ok(OrderRequest::Modify(ModifyOrderRequest {
            timestamp,
            client_order_id: order.client_order_id.clone(),
            venue_order_id: order.venue_order_id.clone(),
            actor_id: order.actor_id.clone(),
            instrument: order.instrument.clone(),
            side: order.side,
            price,
            quantity,
        }))
    }

    fn next_client_order_id(&mut self, actor_id: &ActorId, side: Side) -> ClientOrderId {
        let nonce = self.next_nonce;
        self.next_nonce += 1;
        ClientOrderId::from(format!(
            "{}|{}|{}|{}",
            self.strategy_id,
            actor_id,
            side_label(side),
            nonce
        ))
    }
}

fn side_label(side: Side) -> &'static str {
    match side {
        Side::Buy => "buy",
        Side::Sell => "sell",
    }
}

fn actor_order_status(status: OrderStatus) -> ActorOrderStatus {
    match status {
        OrderStatus::PendingSubmit => ActorOrderStatus::PendingSubmit,
        OrderStatus::Live => ActorOrderStatus::Live,
        OrderStatus::PartiallyFilled => ActorOrderStatus::PartiallyFilled,
        OrderStatus::Filled => ActorOrderStatus::Filled,
        OrderStatus::PendingCancel => ActorOrderStatus::PendingCancel,
        OrderStatus::PendingModify => ActorOrderStatus::PendingModify,
        OrderStatus::Canceled => ActorOrderStatus::Canceled,
        OrderStatus::Rejected => ActorOrderStatus::Rejected,
        OrderStatus::Expired => ActorOrderStatus::Expired,
    }
}
