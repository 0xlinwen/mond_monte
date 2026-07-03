use algo_mm_actors::{ActorOrderStatus, OrderIntent, RestingOrder};
use algo_mm_core::{
    ActorId, ClientOrderId, InstrumentId, OrderType, Side, StrategyId, TimeInForce, Timestamp,
    VenueOrderId,
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderStatus {
    PendingSubmit,
    Live,
    PartiallyFilled,
    Filled,
    PendingCancel,
    PendingModify,
    Canceled,
    Rejected,
    Expired,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LiveOrder {
    pub client_order_id: ClientOrderId,
    pub venue_order_id: Option<VenueOrderId>,
    pub strategy_id: StrategyId,
    pub actor_id: ActorId,
    pub instrument: InstrumentId,
    pub side: Side,
    pub order_type: OrderType,
    pub time_in_force: TimeInForce,
    pub price: f64,
    pub quantity: f64,
    pub remaining_quantity: f64,
    pub filled_quantity: f64,
    pub fee_quote: f64,
    pub status: OrderStatus,
    pub created_timestamp: Timestamp,
    pub updated_timestamp: Timestamp,
    pub pending_price: Option<f64>,
    pub pending_quantity: Option<f64>,
    fill_ids: BTreeSet<String>,
}

impl LiveOrder {
    pub fn is_open(&self) -> bool {
        matches!(
            self.status,
            OrderStatus::PendingSubmit
                | OrderStatus::Live
                | OrderStatus::PartiallyFilled
                | OrderStatus::PendingCancel
                | OrderStatus::PendingModify
        )
    }

    pub fn is_cancelable(&self) -> bool {
        matches!(
            self.status,
            OrderStatus::PendingSubmit
                | OrderStatus::Live
                | OrderStatus::PartiallyFilled
                | OrderStatus::PendingModify
        ) && self.time_in_force == TimeInForce::Gtc
    }

    pub fn is_modifiable(&self) -> bool {
        matches!(
            self.status,
            OrderStatus::Live | OrderStatus::PartiallyFilled
        ) && self.order_type == OrderType::Limit
            && self.time_in_force == TimeInForce::Gtc
    }

    pub fn is_resting(&self) -> bool {
        self.is_open() && self.time_in_force == TimeInForce::Gtc
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum OrderRequest {
    Submit(SubmitOrderRequest),
    Modify(ModifyOrderRequest),
    Cancel(CancelOrderRequest),
}

impl OrderRequest {
    pub fn client_order_id(&self) -> &ClientOrderId {
        match self {
            Self::Submit(request) => &request.client_order_id,
            Self::Modify(request) => &request.client_order_id,
            Self::Cancel(request) => &request.client_order_id,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SubmitOrderRequest {
    pub timestamp: Timestamp,
    pub client_order_id: ClientOrderId,
    pub actor_id: ActorId,
    pub instrument: InstrumentId,
    pub side: Side,
    pub order_type: OrderType,
    pub time_in_force: TimeInForce,
    pub price: f64,
    pub quantity: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModifyOrderRequest {
    pub timestamp: Timestamp,
    pub client_order_id: ClientOrderId,
    pub venue_order_id: Option<VenueOrderId>,
    pub actor_id: ActorId,
    pub instrument: InstrumentId,
    pub side: Side,
    pub price: f64,
    pub quantity: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CancelOrderRequest {
    pub timestamp: Timestamp,
    pub client_order_id: ClientOrderId,
    pub venue_order_id: Option<VenueOrderId>,
    pub actor_id: ActorId,
    pub instrument: InstrumentId,
    pub side: Side,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GenericOrder {
    pub local_order_id: ClientOrderId,
    pub side: Side,
    pub price: f64,
    pub size: f64,
}

impl GenericOrder {
    pub fn new(
        local_order_id: impl Into<ClientOrderId>,
        side: Side,
        price: f64,
        size: f64,
    ) -> Self {
        Self {
            local_order_id: local_order_id.into(),
            side,
            price,
            size,
        }
    }
}

impl From<&SubmitOrderRequest> for GenericOrder {
    fn from(request: &SubmitOrderRequest) -> Self {
        Self::new(
            request.client_order_id.clone(),
            request.side,
            request.price,
            request.quantity,
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GenericModify {
    pub local_order_id: ClientOrderId,
    pub exchange_order_id: Option<VenueOrderId>,
    pub side: Side,
    pub price: f64,
    pub size: f64,
}

impl GenericModify {
    pub fn new(
        local_order_id: impl Into<ClientOrderId>,
        exchange_order_id: Option<VenueOrderId>,
        side: Side,
        price: f64,
        size: f64,
    ) -> Self {
        Self {
            local_order_id: local_order_id.into(),
            exchange_order_id,
            side,
            price,
            size,
        }
    }
}

impl From<&ModifyOrderRequest> for GenericModify {
    fn from(request: &ModifyOrderRequest) -> Self {
        Self::new(
            request.client_order_id.clone(),
            request.venue_order_id.clone(),
            request.side,
            request.price,
            request.quantity,
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GenericCancel {
    pub local_order_id: ClientOrderId,
    pub exchange_order_id: Option<VenueOrderId>,
}

impl GenericCancel {
    pub fn new(
        local_order_id: impl Into<ClientOrderId>,
        exchange_order_id: Option<VenueOrderId>,
    ) -> Self {
        Self {
            local_order_id: local_order_id.into(),
            exchange_order_id,
        }
    }
}

impl From<&CancelOrderRequest> for GenericCancel {
    fn from(request: &CancelOrderRequest) -> Self {
        Self::new(
            request.client_order_id.clone(),
            request.venue_order_id.clone(),
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum OrderEvent {
    Accepted {
        timestamp: Timestamp,
        client_order_id: ClientOrderId,
        venue_order_id: VenueOrderId,
    },
    Rejected {
        timestamp: Timestamp,
        client_order_id: ClientOrderId,
        reason: String,
    },
    CancelAccepted {
        timestamp: Timestamp,
        client_order_id: ClientOrderId,
    },
    CancelRejected {
        timestamp: Timestamp,
        client_order_id: ClientOrderId,
        reason: String,
    },
    ModifyAccepted {
        timestamp: Timestamp,
        client_order_id: ClientOrderId,
        price: f64,
        quantity: f64,
    },
    ModifyRejected {
        timestamp: Timestamp,
        client_order_id: ClientOrderId,
        reason: String,
    },
    Filled {
        timestamp: Timestamp,
        client_order_id: ClientOrderId,
        fill_id: String,
        side: Side,
        price: f64,
        quantity: f64,
        fee_quote: f64,
    },
    Expired {
        timestamp: Timestamp,
        client_order_id: ClientOrderId,
    },
}

impl OrderEvent {
    pub fn client_order_id(&self) -> &ClientOrderId {
        match self {
            Self::Accepted {
                client_order_id, ..
            }
            | Self::Rejected {
                client_order_id, ..
            }
            | Self::CancelAccepted {
                client_order_id, ..
            }
            | Self::CancelRejected {
                client_order_id, ..
            }
            | Self::ModifyAccepted {
                client_order_id, ..
            }
            | Self::ModifyRejected {
                client_order_id, ..
            }
            | Self::Filled {
                client_order_id, ..
            }
            | Self::Expired {
                client_order_id, ..
            } => client_order_id,
        }
    }

    pub fn timestamp(&self) -> Timestamp {
        match self {
            Self::Accepted { timestamp, .. }
            | Self::Rejected { timestamp, .. }
            | Self::CancelAccepted { timestamp, .. }
            | Self::CancelRejected { timestamp, .. }
            | Self::ModifyAccepted { timestamp, .. }
            | Self::ModifyRejected { timestamp, .. }
            | Self::Filled { timestamp, .. }
            | Self::Expired { timestamp, .. } => *timestamp,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum OrderManagerError {
    InvalidOrder {
        field: &'static str,
        message: String,
    },
    UnknownOrder(ClientOrderId),
    InvalidTransition {
        client_order_id: ClientOrderId,
        status: OrderStatus,
        event: &'static str,
    },
}

impl fmt::Display for OrderManagerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidOrder { field, message } => {
                write!(f, "invalid order field {field}: {message}")
            }
            Self::UnknownOrder(client_order_id) => {
                write!(f, "unknown order {client_order_id}")
            }
            Self::InvalidTransition {
                client_order_id,
                status,
                event,
            } => {
                write!(
                    f,
                    "cannot apply {event} to order {client_order_id} in status {status:?}"
                )
            }
        }
    }
}

impl std::error::Error for OrderManagerError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecutionError {
    message: String,
}

impl ExecutionError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for ExecutionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.message.fmt(f)
    }
}

impl std::error::Error for ExecutionError {}

pub trait ExecutionVenue {
    fn submit(&mut self, request: SubmitOrderRequest) -> Result<(), ExecutionError>;
    fn modify(&mut self, request: ModifyOrderRequest) -> Result<(), ExecutionError>;
    fn cancel(&mut self, request: CancelOrderRequest) -> Result<(), ExecutionError>;
    fn poll(&mut self) -> Vec<OrderEvent>;

    fn send(&mut self, request: OrderRequest) -> Result<(), ExecutionError> {
        match request {
            OrderRequest::Submit(request) => self.submit(request),
            OrderRequest::Modify(request) => self.modify(request),
            OrderRequest::Cancel(request) => self.cancel(request),
        }
    }
}

pub trait Gateway {
    type ExchangeOrder;
    type ExchangeModify;
    type ExchangeCancel;

    fn submit_order(
        &mut self,
        timestamp: Timestamp,
        order: GenericOrder,
    ) -> Result<Self::ExchangeOrder, ExecutionError>;
    fn modify_order(
        &mut self,
        timestamp: Timestamp,
        modify: GenericModify,
    ) -> Result<Self::ExchangeModify, ExecutionError>;
    fn cancel_order(
        &mut self,
        timestamp: Timestamp,
        cancel: GenericCancel,
    ) -> Result<Self::ExchangeCancel, ExecutionError>;
    fn poll_order_events(&mut self) -> Vec<OrderEvent>;
}

#[derive(Default)]
pub struct RecordingExecutionVenue {
    requests: Vec<OrderRequest>,
    events: VecDeque<OrderEvent>,
}

impl RecordingExecutionVenue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn requests(&self) -> &[OrderRequest] {
        &self.requests
    }

    pub fn push_event(&mut self, event: OrderEvent) {
        self.events.push_back(event);
    }
}

impl ExecutionVenue for RecordingExecutionVenue {
    fn submit(&mut self, request: SubmitOrderRequest) -> Result<(), ExecutionError> {
        self.requests.push(OrderRequest::Submit(request));
        Ok(())
    }

    fn cancel(&mut self, request: CancelOrderRequest) -> Result<(), ExecutionError> {
        self.requests.push(OrderRequest::Cancel(request));
        Ok(())
    }

    fn modify(&mut self, request: ModifyOrderRequest) -> Result<(), ExecutionError> {
        self.requests.push(OrderRequest::Modify(request));
        Ok(())
    }

    fn poll(&mut self) -> Vec<OrderEvent> {
        self.events.drain(..).collect()
    }
}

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

fn apply_accepted(
    order: &mut LiveOrder,
    timestamp: Timestamp,
    venue_order_id: VenueOrderId,
) -> Result<bool, OrderManagerError> {
    match order.status {
        OrderStatus::PendingSubmit => {
            order.venue_order_id = Some(venue_order_id);
            order.status = OrderStatus::Live;
            order.updated_timestamp = timestamp;
            Ok(true)
        }
        OrderStatus::PendingCancel => {
            order.venue_order_id = Some(venue_order_id);
            order.updated_timestamp = timestamp;
            Ok(true)
        }
        OrderStatus::PendingModify => {
            order.venue_order_id = Some(venue_order_id);
            order.updated_timestamp = timestamp;
            Ok(true)
        }
        OrderStatus::Live | OrderStatus::PartiallyFilled => Ok(false),
        _ => Err(invalid_transition(order, "accepted")),
    }
}

fn apply_rejected(
    order: &mut LiveOrder,
    timestamp: Timestamp,
    _reason: &str,
) -> Result<bool, OrderManagerError> {
    match order.status {
        OrderStatus::PendingSubmit => {
            order.status = OrderStatus::Rejected;
            order.remaining_quantity = 0.0;
            order.updated_timestamp = timestamp;
            Ok(true)
        }
        OrderStatus::Rejected => Ok(false),
        _ => Err(invalid_transition(order, "rejected")),
    }
}

fn apply_cancel_accepted(
    order: &mut LiveOrder,
    timestamp: Timestamp,
) -> Result<bool, OrderManagerError> {
    match order.status {
        OrderStatus::PendingCancel => {
            order.status = OrderStatus::Canceled;
            order.remaining_quantity = 0.0;
            order.pending_price = None;
            order.pending_quantity = None;
            order.updated_timestamp = timestamp;
            Ok(true)
        }
        OrderStatus::Canceled => Ok(false),
        _ => Err(invalid_transition(order, "cancel_accepted")),
    }
}

fn apply_cancel_rejected(
    order: &mut LiveOrder,
    timestamp: Timestamp,
    _reason: &str,
) -> Result<bool, OrderManagerError> {
    match order.status {
        OrderStatus::PendingCancel => {
            order.status = if order.filled_quantity > 0.0 {
                OrderStatus::PartiallyFilled
            } else {
                OrderStatus::Live
            };
            order.updated_timestamp = timestamp;
            Ok(true)
        }
        OrderStatus::Live | OrderStatus::PartiallyFilled => Ok(false),
        _ => Err(invalid_transition(order, "cancel_rejected")),
    }
}

fn apply_modify_accepted(
    order: &mut LiveOrder,
    timestamp: Timestamp,
    price: f64,
    quantity: f64,
) -> Result<bool, OrderManagerError> {
    validate_positive_finite("price", price)?;
    validate_positive_finite("quantity", quantity)?;

    match order.status {
        OrderStatus::PendingModify => {
            order.price = price;
            order.remaining_quantity = quantity;
            order.quantity = order.filled_quantity + quantity;
            order.status = if order.filled_quantity > 0.0 {
                OrderStatus::PartiallyFilled
            } else {
                OrderStatus::Live
            };
            order.pending_price = None;
            order.pending_quantity = None;
            order.updated_timestamp = timestamp;
            Ok(true)
        }
        OrderStatus::Live | OrderStatus::PartiallyFilled => Ok(false),
        _ => Err(invalid_transition(order, "modify_accepted")),
    }
}

fn apply_modify_rejected(
    order: &mut LiveOrder,
    timestamp: Timestamp,
    _reason: &str,
) -> Result<bool, OrderManagerError> {
    match order.status {
        OrderStatus::PendingModify => {
            order.status = if order.filled_quantity > 0.0 {
                OrderStatus::PartiallyFilled
            } else {
                OrderStatus::Live
            };
            order.pending_price = None;
            order.pending_quantity = None;
            order.updated_timestamp = timestamp;
            Ok(true)
        }
        OrderStatus::Live | OrderStatus::PartiallyFilled => Ok(false),
        _ => Err(invalid_transition(order, "modify_rejected")),
    }
}

fn apply_fill(
    order: &mut LiveOrder,
    timestamp: Timestamp,
    fill_id: &str,
    side: Side,
    price: f64,
    quantity: f64,
    fee_quote: f64,
) -> Result<bool, OrderManagerError> {
    validate_positive_finite("price", price)?;
    validate_positive_finite("quantity", quantity)?;
    validate_nonnegative_finite("fee_quote", fee_quote)?;

    if order.fill_ids.contains(fill_id) {
        return Ok(false);
    }

    if !matches!(
        order.status,
        OrderStatus::PendingSubmit
            | OrderStatus::Live
            | OrderStatus::PartiallyFilled
            | OrderStatus::PendingCancel
            | OrderStatus::PendingModify
    ) {
        return Err(invalid_transition(order, "filled"));
    }
    if order.side != side {
        return Err(OrderManagerError::InvalidOrder {
            field: "side",
            message: "fill side does not match order side".to_owned(),
        });
    }
    if quantity > order.remaining_quantity + f64::EPSILON {
        return Err(OrderManagerError::InvalidOrder {
            field: "quantity",
            message: "fill quantity exceeds remaining order quantity".to_owned(),
        });
    }

    let was_pending_cancel = order.status == OrderStatus::PendingCancel;
    order.fill_ids.insert(fill_id.to_owned());
    order.filled_quantity += quantity;
    order.remaining_quantity = (order.remaining_quantity - quantity).max(0.0);
    if let Some(pending_quantity) = &mut order.pending_quantity {
        *pending_quantity = (*pending_quantity - quantity).max(0.0);
    }
    order.fee_quote += fee_quote;
    order.status = if order.remaining_quantity <= f64::EPSILON {
        order.remaining_quantity = 0.0;
        order.pending_price = None;
        order.pending_quantity = None;
        OrderStatus::Filled
    } else if was_pending_cancel {
        OrderStatus::PendingCancel
    } else {
        OrderStatus::PartiallyFilled
    };
    order.updated_timestamp = timestamp;
    Ok(true)
}

fn apply_expired(order: &mut LiveOrder, timestamp: Timestamp) -> Result<bool, OrderManagerError> {
    match order.status {
        OrderStatus::PendingSubmit
        | OrderStatus::Live
        | OrderStatus::PartiallyFilled
        | OrderStatus::PendingCancel
        | OrderStatus::PendingModify => {
            order.status = OrderStatus::Expired;
            order.remaining_quantity = 0.0;
            order.pending_price = None;
            order.pending_quantity = None;
            order.updated_timestamp = timestamp;
            Ok(true)
        }
        OrderStatus::Expired => Ok(false),
        _ => Err(invalid_transition(order, "expired")),
    }
}

fn invalid_transition(order: &LiveOrder, event: &'static str) -> OrderManagerError {
    OrderManagerError::InvalidTransition {
        client_order_id: order.client_order_id.clone(),
        status: order.status,
        event,
    }
}

fn validate_positive_finite(field: &'static str, value: f64) -> Result<(), OrderManagerError> {
    if value.is_finite() && value > 0.0 {
        Ok(())
    } else {
        Err(OrderManagerError::InvalidOrder {
            field,
            message: "must be positive and finite".to_owned(),
        })
    }
}

fn validate_nonnegative_finite(field: &'static str, value: f64) -> Result<(), OrderManagerError> {
    if value.is_finite() && value >= 0.0 {
        Ok(())
    } else {
        Err(OrderManagerError::InvalidOrder {
            field,
            message: "must be nonnegative and finite".to_owned(),
        })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn submit_limit_creates_pending_order_and_venue_request() {
        let mut manager = OrderManager::new("Strategy:test");

        let requests = manager
            .apply_intents(
                [OrderIntent::SubmitLimit {
                    actor_id: ActorId::from("Quoter:q1"),
                    instrument: InstrumentId::from("KURU.MONUSDC"),
                    side: Side::Buy,
                    price: 99.5,
                    quantity: 10.0,
                }],
                100,
            )
            .unwrap();

        let client_order_id = ClientOrderId::from("Strategy:test|Quoter:q1|buy|1");
        assert_eq!(
            requests,
            vec![OrderRequest::Submit(SubmitOrderRequest {
                timestamp: 100,
                client_order_id: client_order_id.clone(),
                actor_id: ActorId::from("Quoter:q1"),
                instrument: InstrumentId::from("KURU.MONUSDC"),
                side: Side::Buy,
                order_type: OrderType::Limit,
                time_in_force: TimeInForce::Gtc,
                price: 99.5,
                quantity: 10.0,
            })]
        );

        let order = manager.live_order(&client_order_id).unwrap();
        assert_eq!(order.status, OrderStatus::PendingSubmit);
        assert_eq!(order.remaining_quantity, 10.0);
    }

    #[test]
    fn accepted_and_cancel_lifecycle_updates_status() {
        let mut manager = manager_with_live_bid();
        let client_order_id = ClientOrderId::from("Strategy:test|Quoter:q1|buy|1");

        let requests = manager
            .apply_intents(
                [OrderIntent::Cancel {
                    actor_id: ActorId::from("Quoter:q1"),
                    instrument: InstrumentId::from("KURU.MONUSDC"),
                    side: Side::Buy,
                }],
                120,
            )
            .unwrap();

        assert_eq!(
            requests,
            vec![OrderRequest::Cancel(CancelOrderRequest {
                timestamp: 120,
                client_order_id: client_order_id.clone(),
                venue_order_id: Some(VenueOrderId::from("venue-1")),
                actor_id: ActorId::from("Quoter:q1"),
                instrument: InstrumentId::from("KURU.MONUSDC"),
                side: Side::Buy,
            })]
        );
        assert_eq!(
            manager.live_order(&client_order_id).unwrap().status,
            OrderStatus::PendingCancel
        );

        let applied = manager
            .apply_order_event(OrderEvent::CancelAccepted {
                timestamp: 130,
                client_order_id: client_order_id.clone(),
            })
            .unwrap();

        assert!(applied.is_some());
        let order = manager.live_order(&client_order_id).unwrap();
        assert_eq!(order.status, OrderStatus::Canceled);
        assert_eq!(order.remaining_quantity, 0.0);
    }

    #[test]
    fn modify_limit_marks_pending_and_updates_on_acceptance() {
        let mut manager = manager_with_live_bid();
        let client_order_id = ClientOrderId::from("Strategy:test|Quoter:q1|buy|1");

        let requests = manager
            .apply_intents(
                [OrderIntent::ModifyLimit {
                    actor_id: ActorId::from("Quoter:q1"),
                    instrument: InstrumentId::from("KURU.MONUSDC"),
                    side: Side::Buy,
                    price: 99.25,
                    quantity: 6.0,
                }],
                120,
            )
            .unwrap();

        assert_eq!(
            requests,
            vec![OrderRequest::Modify(ModifyOrderRequest {
                timestamp: 120,
                client_order_id: client_order_id.clone(),
                venue_order_id: Some(VenueOrderId::from("venue-1")),
                actor_id: ActorId::from("Quoter:q1"),
                instrument: InstrumentId::from("KURU.MONUSDC"),
                side: Side::Buy,
                price: 99.25,
                quantity: 6.0,
            })]
        );
        assert_eq!(
            manager.live_order(&client_order_id).unwrap().status,
            OrderStatus::PendingModify
        );
        assert_eq!(
            manager.resting_orders_for(
                &ActorId::from("Quoter:q1"),
                &InstrumentId::from("KURU.MONUSDC")
            ),
            vec![RestingOrder {
                side: Side::Buy,
                price: 99.25,
                quantity: 6.0,
                status: ActorOrderStatus::PendingModify,
            }]
        );

        let applied = manager
            .apply_order_event(OrderEvent::ModifyAccepted {
                timestamp: 130,
                client_order_id: client_order_id.clone(),
                price: 99.25,
                quantity: 6.0,
            })
            .unwrap();

        assert!(applied.is_some());
        let order = manager.live_order(&client_order_id).unwrap();
        assert_eq!(order.status, OrderStatus::Live);
        assert_eq!(order.price, 99.25);
        assert_eq!(order.quantity, 6.0);
        assert_eq!(order.remaining_quantity, 6.0);
        assert_eq!(order.pending_price, None);
        assert_eq!(order.pending_quantity, None);
    }

    #[test]
    fn pending_cancel_can_receive_late_accept() {
        let mut manager = OrderManager::new("Strategy:test");
        let submit_requests = manager
            .apply_intents(
                [OrderIntent::SubmitLimit {
                    actor_id: ActorId::from("Quoter:q1"),
                    instrument: InstrumentId::from("KURU.MONUSDC"),
                    side: Side::Sell,
                    price: 101.0,
                    quantity: 7.0,
                }],
                100,
            )
            .unwrap();
        let client_order_id = submit_requests[0].client_order_id().clone();

        manager
            .apply_intents(
                [OrderIntent::Cancel {
                    actor_id: ActorId::from("Quoter:q1"),
                    instrument: InstrumentId::from("KURU.MONUSDC"),
                    side: Side::Sell,
                }],
                101,
            )
            .unwrap();
        assert_eq!(
            manager.live_order(&client_order_id).unwrap().status,
            OrderStatus::PendingCancel
        );

        let applied = manager
            .apply_order_event(OrderEvent::Accepted {
                timestamp: 102,
                client_order_id: client_order_id.clone(),
                venue_order_id: VenueOrderId::from("venue-1"),
            })
            .unwrap();

        assert!(applied.is_some());
        let order = manager.live_order(&client_order_id).unwrap();
        assert_eq!(order.status, OrderStatus::PendingCancel);
        assert_eq!(order.venue_order_id, Some(VenueOrderId::from("venue-1")));
        assert_eq!(order.updated_timestamp, 102);

        manager
            .apply_order_event(OrderEvent::CancelAccepted {
                timestamp: 103,
                client_order_id: client_order_id.clone(),
            })
            .unwrap();
        assert_eq!(
            manager.live_order(&client_order_id).unwrap().status,
            OrderStatus::Canceled
        );
    }

    #[test]
    fn pending_cancel_remains_cancelable_after_partial_fill() {
        let mut manager = OrderManager::new("Strategy:test");
        let submit_requests = manager
            .apply_intents(
                [OrderIntent::SubmitLimit {
                    actor_id: ActorId::from("Quoter:q1"),
                    instrument: InstrumentId::from("KURU.MONUSDC"),
                    side: Side::Sell,
                    price: 101.0,
                    quantity: 7.0,
                }],
                100,
            )
            .unwrap();
        let client_order_id = submit_requests[0].client_order_id().clone();

        manager
            .apply_order_event(OrderEvent::Accepted {
                timestamp: 101,
                client_order_id: client_order_id.clone(),
                venue_order_id: VenueOrderId::from("venue-1"),
            })
            .unwrap();
        manager
            .apply_intents(
                [OrderIntent::Cancel {
                    actor_id: ActorId::from("Quoter:q1"),
                    instrument: InstrumentId::from("KURU.MONUSDC"),
                    side: Side::Sell,
                }],
                102,
            )
            .unwrap();

        manager
            .apply_order_event(OrderEvent::Filled {
                timestamp: 103,
                client_order_id: client_order_id.clone(),
                fill_id: "fill-1".to_owned(),
                side: Side::Sell,
                price: 101.0,
                quantity: 3.0,
                fee_quote: 0.0,
            })
            .unwrap();
        let order = manager.live_order(&client_order_id).unwrap();
        assert_eq!(order.status, OrderStatus::PendingCancel);
        assert_eq!(order.remaining_quantity, 4.0);

        manager
            .apply_order_event(OrderEvent::CancelAccepted {
                timestamp: 104,
                client_order_id: client_order_id.clone(),
            })
            .unwrap();
        let order = manager.live_order(&client_order_id).unwrap();
        assert_eq!(order.status, OrderStatus::Canceled);
        assert_eq!(order.remaining_quantity, 0.0);
        assert_eq!(order.filled_quantity, 3.0);
    }

    #[test]
    fn cancel_all_for_actor_only_cancels_matching_open_resting_orders() {
        let mut manager = OrderManager::new("Strategy:test");
        let requests = manager
            .apply_intents(
                [
                    OrderIntent::SubmitLimit {
                        actor_id: ActorId::from("Quoter:q1"),
                        instrument: InstrumentId::from("KURU.MONUSDC"),
                        side: Side::Buy,
                        price: 99.0,
                        quantity: 5.0,
                    },
                    OrderIntent::SubmitLimit {
                        actor_id: ActorId::from("Quoter:q1"),
                        instrument: InstrumentId::from("KURU.MONUSDC"),
                        side: Side::Sell,
                        price: 101.0,
                        quantity: 7.0,
                    },
                    OrderIntent::SubmitLimit {
                        actor_id: ActorId::from("Quoter:q2"),
                        instrument: InstrumentId::from("KURU.MONUSDC"),
                        side: Side::Sell,
                        price: 102.0,
                        quantity: 11.0,
                    },
                ],
                100,
            )
            .unwrap();
        for request in requests {
            let client_order_id = request.client_order_id().clone();
            manager
                .apply_order_event(OrderEvent::Accepted {
                    timestamp: 101,
                    client_order_id,
                    venue_order_id: VenueOrderId::from("venue"),
                })
                .unwrap();
        }

        let cancel_requests = manager
            .apply_intents(
                [OrderIntent::CancelAllForActor {
                    actor_id: ActorId::from("Quoter:q1"),
                    instrument: InstrumentId::from("KURU.MONUSDC"),
                }],
                200,
            )
            .unwrap();

        assert_eq!(cancel_requests.len(), 2);
        assert!(matches!(cancel_requests[0], OrderRequest::Cancel(_)));
        assert!(matches!(cancel_requests[1], OrderRequest::Cancel(_)));
        assert_eq!(
            manager
                .resting_orders_for(
                    &ActorId::from("Quoter:q2"),
                    &InstrumentId::from("KURU.MONUSDC")
                )
                .len(),
            1
        );
    }

    #[test]
    fn ioc_submit_can_fill_partially_and_expire_remaining_quantity() {
        let mut manager = OrderManager::new("Strategy:test");
        let requests = manager
            .apply_intents(
                [OrderIntent::SubmitIoc {
                    actor_id: ActorId::from("Aggressor:a1"),
                    instrument: InstrumentId::from("KURU.MONUSDC"),
                    side: Side::Sell,
                    limit_price: 100.5,
                    quantity: 12.0,
                }],
                100,
            )
            .unwrap();
        let client_order_id = requests[0].client_order_id().clone();

        assert_eq!(
            manager.live_order(&client_order_id).unwrap().time_in_force,
            TimeInForce::Ioc
        );
        manager
            .apply_order_event(OrderEvent::Accepted {
                timestamp: 101,
                client_order_id: client_order_id.clone(),
                venue_order_id: VenueOrderId::from("venue-ioc"),
            })
            .unwrap();
        manager
            .apply_order_event(OrderEvent::Filled {
                timestamp: 102,
                client_order_id: client_order_id.clone(),
                fill_id: "fill-1".to_owned(),
                side: Side::Sell,
                price: 100.6,
                quantity: 5.0,
                fee_quote: 0.02,
            })
            .unwrap();

        let order = manager.live_order(&client_order_id).unwrap();
        assert_eq!(order.status, OrderStatus::PartiallyFilled);
        assert_eq!(order.filled_quantity, 5.0);
        assert_eq!(order.remaining_quantity, 7.0);

        manager
            .apply_order_event(OrderEvent::Expired {
                timestamp: 103,
                client_order_id: client_order_id.clone(),
            })
            .unwrap();

        let order = manager.live_order(&client_order_id).unwrap();
        assert_eq!(order.status, OrderStatus::Expired);
        assert_eq!(order.remaining_quantity, 0.0);
    }

    #[test]
    fn duplicate_events_are_idempotent() {
        let mut manager = manager_with_live_bid();
        let client_order_id = ClientOrderId::from("Strategy:test|Quoter:q1|buy|1");
        let fill = OrderEvent::Filled {
            timestamp: 120,
            client_order_id: client_order_id.clone(),
            fill_id: "fill-1".to_owned(),
            side: Side::Buy,
            price: 99.0,
            quantity: 4.0,
            fee_quote: 0.01,
        };

        assert!(manager.apply_order_event(fill.clone()).unwrap().is_some());
        assert!(manager.apply_order_event(fill).unwrap().is_none());

        let order = manager.live_order(&client_order_id).unwrap();
        assert_eq!(order.filled_quantity, 4.0);
        assert_eq!(order.remaining_quantity, 6.0);
        assert_eq!(order.fee_quote, 0.01);
    }

    #[test]
    fn resting_orders_exclude_iocs_and_completed_orders() {
        let mut manager = manager_with_live_bid();
        manager
            .apply_intents(
                [OrderIntent::SubmitIoc {
                    actor_id: ActorId::from("Quoter:q1"),
                    instrument: InstrumentId::from("KURU.MONUSDC"),
                    side: Side::Sell,
                    limit_price: 101.0,
                    quantity: 2.0,
                }],
                150,
            )
            .unwrap();

        assert_eq!(
            manager.resting_orders_for(
                &ActorId::from("Quoter:q1"),
                &InstrumentId::from("KURU.MONUSDC")
            ),
            vec![RestingOrder {
                side: Side::Buy,
                price: 99.5,
                quantity: 10.0,
                status: ActorOrderStatus::Live,
            }]
        );
    }

    fn manager_with_live_bid() -> OrderManager {
        let mut manager = OrderManager::new("Strategy:test");
        let requests = manager
            .apply_intents(
                [OrderIntent::SubmitLimit {
                    actor_id: ActorId::from("Quoter:q1"),
                    instrument: InstrumentId::from("KURU.MONUSDC"),
                    side: Side::Buy,
                    price: 99.5,
                    quantity: 10.0,
                }],
                100,
            )
            .unwrap();
        let client_order_id = requests[0].client_order_id().clone();
        manager
            .apply_order_event(OrderEvent::Accepted {
                timestamp: 110,
                client_order_id,
                venue_order_id: VenueOrderId::from("venue-1"),
            })
            .unwrap();
        manager
    }

    #[test]
    fn recording_venue_records_requests_and_drains_events() {
        let submit = SubmitOrderRequest {
            timestamp: 100,
            client_order_id: ClientOrderId::from("Strategy:test|Quoter:q1|buy|1"),
            actor_id: ActorId::from("Quoter:q1"),
            instrument: InstrumentId::from("KURU.MONUSDC"),
            side: Side::Buy,
            order_type: OrderType::Limit,
            time_in_force: TimeInForce::Gtc,
            price: 99.5,
            quantity: 10.0,
        };
        let mut venue = RecordingExecutionVenue::new();

        venue.send(OrderRequest::Submit(submit.clone())).unwrap();
        venue.push_event(OrderEvent::Accepted {
            timestamp: 101,
            client_order_id: submit.client_order_id.clone(),
            venue_order_id: VenueOrderId::from("venue-1"),
        });

        assert_eq!(venue.requests(), &[OrderRequest::Submit(submit.clone())]);
        assert_eq!(
            venue.poll(),
            vec![OrderEvent::Accepted {
                timestamp: 101,
                client_order_id: submit.client_order_id,
                venue_order_id: VenueOrderId::from("venue-1"),
            }]
        );
        assert!(venue.poll().is_empty());
    }
}
