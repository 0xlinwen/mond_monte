use algo_mm_core::{
    ClientOrderId, InstrumentId, OrderType, Side, TimeInForce, Timestamp, VenueOrderId,
};
use algo_mm_execution::{
    CancelOrderRequest, ExecutionError, ExecutionVenue, OrderEvent, SubmitOrderRequest,
};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KuruMarket {
    pub instrument: InstrumentId,
    pub market_address: String,
}

impl KuruMarket {
    pub fn new(instrument: impl Into<InstrumentId>, market_address: impl Into<String>) -> Self {
        Self {
            instrument: instrument.into(),
            market_address: market_address.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KuruVenueOptions {
    pub limit_post_only: bool,
    pub ioc_fill_or_kill: bool,
    pub ioc_use_margin: bool,
}

impl Default for KuruVenueOptions {
    fn default() -> Self {
        Self {
            limit_post_only: true,
            ioc_fill_or_kill: false,
            ioc_use_margin: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KuruLimitOrderRequest {
    pub timestamp: Timestamp,
    pub client_order_id: ClientOrderId,
    pub instrument: InstrumentId,
    pub market_address: String,
    pub side: Side,
    pub is_buy: bool,
    pub price: f64,
    pub size: f64,
    pub post_only: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KuruIocOrderRequest {
    pub timestamp: Timestamp,
    pub client_order_id: ClientOrderId,
    pub instrument: InstrumentId,
    pub market_address: String,
    pub side: Side,
    pub is_buy: bool,
    pub limit_price: f64,
    pub base_quantity: f64,
    pub size: f64,
    pub min_amount_out: f64,
    pub fill_or_kill: bool,
    pub is_margin: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KuruCancelOrderRequest {
    pub timestamp: Timestamp,
    pub client_order_id: ClientOrderId,
    pub venue_order_id: VenueOrderId,
    pub instrument: InstrumentId,
    pub market_address: String,
    pub side: Side,
    pub is_buy: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum KuruOrderEvent {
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

impl From<KuruOrderEvent> for OrderEvent {
    fn from(event: KuruOrderEvent) -> Self {
        match event {
            KuruOrderEvent::Accepted {
                timestamp,
                client_order_id,
                venue_order_id,
            } => Self::Accepted {
                timestamp,
                client_order_id,
                venue_order_id,
            },
            KuruOrderEvent::Rejected {
                timestamp,
                client_order_id,
                reason,
            } => Self::Rejected {
                timestamp,
                client_order_id,
                reason,
            },
            KuruOrderEvent::CancelAccepted {
                timestamp,
                client_order_id,
            } => Self::CancelAccepted {
                timestamp,
                client_order_id,
            },
            KuruOrderEvent::CancelRejected {
                timestamp,
                client_order_id,
                reason,
            } => Self::CancelRejected {
                timestamp,
                client_order_id,
                reason,
            },
            KuruOrderEvent::Filled {
                timestamp,
                client_order_id,
                fill_id,
                side,
                price,
                quantity,
                fee_quote,
            } => Self::Filled {
                timestamp,
                client_order_id,
                fill_id,
                side,
                price,
                quantity,
                fee_quote,
            },
            KuruOrderEvent::Expired {
                timestamp,
                client_order_id,
            } => Self::Expired {
                timestamp,
                client_order_id,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum KuruRequestError {
    UnsupportedInstrument {
        expected: InstrumentId,
        actual: InstrumentId,
    },
    UnsupportedSubmitShape {
        order_type: OrderType,
        time_in_force: TimeInForce,
    },
    MissingVenueOrderId {
        client_order_id: ClientOrderId,
    },
    InvalidQuantity {
        field: &'static str,
        value: f64,
    },
}

impl fmt::Display for KuruRequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedInstrument { expected, actual } => {
                write!(
                    f,
                    "request instrument {actual} does not match Kuru market instrument {expected}"
                )
            }
            Self::UnsupportedSubmitShape {
                order_type,
                time_in_force,
            } => {
                write!(
                    f,
                    "unsupported Kuru submit shape: order_type={order_type:?}, time_in_force={time_in_force:?}"
                )
            }
            Self::MissingVenueOrderId { client_order_id } => {
                write!(
                    f,
                    "cannot cancel Kuru order {client_order_id} without a venue order id"
                )
            }
            Self::InvalidQuantity { field, value } => {
                write!(f, "invalid Kuru {field}: {value}")
            }
        }
    }
}

impl std::error::Error for KuruRequestError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KuruClientError {
    message: String,
}

impl KuruClientError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for KuruClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.message.fmt(f)
    }
}

impl std::error::Error for KuruClientError {}

pub trait KuruExecutionClient {
    fn submit_limit(&mut self, request: KuruLimitOrderRequest) -> Result<(), KuruClientError>;
    fn submit_ioc(&mut self, request: KuruIocOrderRequest) -> Result<(), KuruClientError>;
    fn cancel_order(&mut self, request: KuruCancelOrderRequest) -> Result<(), KuruClientError>;
    fn poll_events(&mut self) -> Vec<KuruOrderEvent>;
}

pub struct KuruExecutionVenue<C> {
    client: C,
    market: KuruMarket,
    options: KuruVenueOptions,
    pending_events: VecDeque<OrderEvent>,
}

impl<C> KuruExecutionVenue<C> {
    pub fn new(client: C, market: KuruMarket) -> Self {
        Self::with_options(client, market, KuruVenueOptions::default())
    }

    pub fn with_options(client: C, market: KuruMarket, options: KuruVenueOptions) -> Self {
        Self {
            client,
            market,
            options,
            pending_events: VecDeque::new(),
        }
    }

    pub fn market(&self) -> &KuruMarket {
        &self.market
    }

    pub fn options(&self) -> KuruVenueOptions {
        self.options
    }

    pub fn client(&self) -> &C {
        &self.client
    }

    pub fn client_mut(&mut self) -> &mut C {
        &mut self.client
    }

    pub fn into_inner(self) -> C {
        self.client
    }
}

impl<C: KuruExecutionClient> ExecutionVenue for KuruExecutionVenue<C> {
    fn submit(&mut self, request: SubmitOrderRequest) -> Result<(), ExecutionError> {
        match (request.order_type, request.time_in_force) {
            (OrderType::Limit, TimeInForce::Gtc) => {
                let request = to_kuru_limit_order(&request, &self.market, self.options)
                    .map_err(request_error)?;
                self.client.submit_limit(request).map_err(client_error)
            }
            (OrderType::Ioc, TimeInForce::Ioc) => {
                let request = to_kuru_ioc_order(&request, &self.market, self.options)
                    .map_err(request_error)?;
                self.client.submit_ioc(request).map_err(client_error)
            }
            (order_type, time_in_force) => {
                Err(request_error(KuruRequestError::UnsupportedSubmitShape {
                    order_type,
                    time_in_force,
                }))
            }
        }
    }

    fn cancel(&mut self, request: CancelOrderRequest) -> Result<(), ExecutionError> {
        let request = to_kuru_cancel_order(&request, &self.market).map_err(request_error)?;
        self.client.cancel_order(request).map_err(client_error)
    }

    fn poll(&mut self) -> Vec<OrderEvent> {
        self.pending_events
            .extend(self.client.poll_events().into_iter().map(OrderEvent::from));
        self.pending_events.drain(..).collect()
    }
}

pub fn to_kuru_limit_order(
    request: &SubmitOrderRequest,
    market: &KuruMarket,
    options: KuruVenueOptions,
) -> Result<KuruLimitOrderRequest, KuruRequestError> {
    ensure_market_instrument(&request.instrument, market)?;
    ensure_positive("price", request.price)?;
    ensure_positive("size", request.quantity)?;

    if request.order_type != OrderType::Limit || request.time_in_force != TimeInForce::Gtc {
        return Err(KuruRequestError::UnsupportedSubmitShape {
            order_type: request.order_type,
            time_in_force: request.time_in_force,
        });
    }

    Ok(KuruLimitOrderRequest {
        timestamp: request.timestamp,
        client_order_id: request.client_order_id.clone(),
        instrument: request.instrument.clone(),
        market_address: market.market_address.clone(),
        side: request.side,
        is_buy: side_to_is_buy(request.side),
        price: request.price,
        size: request.quantity,
        post_only: options.limit_post_only,
    })
}

pub fn to_kuru_ioc_order(
    request: &SubmitOrderRequest,
    market: &KuruMarket,
    options: KuruVenueOptions,
) -> Result<KuruIocOrderRequest, KuruRequestError> {
    ensure_market_instrument(&request.instrument, market)?;
    ensure_positive("limit_price", request.price)?;
    ensure_positive("base_quantity", request.quantity)?;

    if request.order_type != OrderType::Ioc || request.time_in_force != TimeInForce::Ioc {
        return Err(KuruRequestError::UnsupportedSubmitShape {
            order_type: request.order_type,
            time_in_force: request.time_in_force,
        });
    }

    let (size, min_amount_out) = match request.side {
        Side::Buy => (request.price * request.quantity, request.quantity),
        Side::Sell => (request.quantity, request.price * request.quantity),
    };

    Ok(KuruIocOrderRequest {
        timestamp: request.timestamp,
        client_order_id: request.client_order_id.clone(),
        instrument: request.instrument.clone(),
        market_address: market.market_address.clone(),
        side: request.side,
        is_buy: side_to_is_buy(request.side),
        limit_price: request.price,
        base_quantity: request.quantity,
        size,
        min_amount_out,
        fill_or_kill: options.ioc_fill_or_kill,
        is_margin: options.ioc_use_margin,
    })
}

pub fn to_kuru_cancel_order(
    request: &CancelOrderRequest,
    market: &KuruMarket,
) -> Result<KuruCancelOrderRequest, KuruRequestError> {
    ensure_market_instrument(&request.instrument, market)?;
    let venue_order_id =
        request
            .venue_order_id
            .clone()
            .ok_or_else(|| KuruRequestError::MissingVenueOrderId {
                client_order_id: request.client_order_id.clone(),
            })?;

    Ok(KuruCancelOrderRequest {
        timestamp: request.timestamp,
        client_order_id: request.client_order_id.clone(),
        venue_order_id,
        instrument: request.instrument.clone(),
        market_address: market.market_address.clone(),
        side: request.side,
        is_buy: side_to_is_buy(request.side),
    })
}

pub fn side_to_is_buy(side: Side) -> bool {
    side == Side::Buy
}

pub fn is_buy_to_side(is_buy: bool) -> Side {
    if is_buy { Side::Buy } else { Side::Sell }
}

fn ensure_market_instrument(
    instrument: &InstrumentId,
    market: &KuruMarket,
) -> Result<(), KuruRequestError> {
    if instrument == &market.instrument {
        Ok(())
    } else {
        Err(KuruRequestError::UnsupportedInstrument {
            expected: market.instrument.clone(),
            actual: instrument.clone(),
        })
    }
}

fn ensure_positive(field: &'static str, value: f64) -> Result<(), KuruRequestError> {
    if value.is_finite() && value > 0.0 {
        Ok(())
    } else {
        Err(KuruRequestError::InvalidQuantity { field, value })
    }
}

fn request_error(error: KuruRequestError) -> ExecutionError {
    ExecutionError::new(error.to_string())
}

fn client_error(error: KuruClientError) -> ExecutionError {
    ExecutionError::new(format!("Kuru client error: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq)]
    enum KuruCall {
        SubmitLimit(KuruLimitOrderRequest),
        SubmitIoc(KuruIocOrderRequest),
        Cancel(KuruCancelOrderRequest),
    }

    #[derive(Default)]
    struct FakeKuruClient {
        calls: Vec<KuruCall>,
        events: VecDeque<KuruOrderEvent>,
        next_error: Option<KuruClientError>,
    }

    impl FakeKuruClient {
        fn push_event(&mut self, event: KuruOrderEvent) {
            self.events.push_back(event);
        }
    }

    impl KuruExecutionClient for FakeKuruClient {
        fn submit_limit(&mut self, request: KuruLimitOrderRequest) -> Result<(), KuruClientError> {
            self.calls.push(KuruCall::SubmitLimit(request));
            self.next_error.take().map_or(Ok(()), Err)
        }

        fn submit_ioc(&mut self, request: KuruIocOrderRequest) -> Result<(), KuruClientError> {
            self.calls.push(KuruCall::SubmitIoc(request));
            self.next_error.take().map_or(Ok(()), Err)
        }

        fn cancel_order(&mut self, request: KuruCancelOrderRequest) -> Result<(), KuruClientError> {
            self.calls.push(KuruCall::Cancel(request));
            self.next_error.take().map_or(Ok(()), Err)
        }

        fn poll_events(&mut self) -> Vec<KuruOrderEvent> {
            self.events.drain(..).collect()
        }
    }

    #[test]
    fn limit_submit_maps_to_post_only_kuru_request() {
        let market = market();
        let mut venue = KuruExecutionVenue::new(FakeKuruClient::default(), market);

        venue.submit(limit_submit(Side::Buy)).unwrap();

        assert_eq!(
            venue.client().calls,
            vec![KuruCall::SubmitLimit(KuruLimitOrderRequest {
                timestamp: 100,
                client_order_id: ClientOrderId::from("Strategy:s|Quoter:q|buy|1"),
                instrument: InstrumentId::from("KURU.MONUSDC"),
                market_address: "0xmarket".to_owned(),
                side: Side::Buy,
                is_buy: true,
                price: 99.5,
                size: 10.0,
                post_only: true,
            })]
        );
    }

    #[test]
    fn ioc_buy_converts_base_quantity_to_quote_size_and_min_base_out() {
        let market = market();
        let request = SubmitOrderRequest {
            timestamp: 100,
            client_order_id: ClientOrderId::from("Strategy:s|Aggressor:a|buy|1"),
            actor_id: algo_mm_core::ActorId::from("Aggressor:a"),
            instrument: InstrumentId::from("KURU.MONUSDC"),
            side: Side::Buy,
            order_type: OrderType::Ioc,
            time_in_force: TimeInForce::Ioc,
            price: 100.0,
            quantity: 2.5,
        };

        let kuru = to_kuru_ioc_order(&request, &market, KuruVenueOptions::default()).unwrap();

        assert_eq!(kuru.size, 250.0);
        assert_eq!(kuru.min_amount_out, 2.5);
        assert_eq!(kuru.base_quantity, 2.5);
        assert!(kuru.is_buy);
        assert!(!kuru.fill_or_kill);
    }

    #[test]
    fn ioc_sell_converts_base_quantity_to_min_quote_out() {
        let market = market();
        let request = SubmitOrderRequest {
            timestamp: 100,
            client_order_id: ClientOrderId::from("Strategy:s|Aggressor:a|sell|1"),
            actor_id: algo_mm_core::ActorId::from("Aggressor:a"),
            instrument: InstrumentId::from("KURU.MONUSDC"),
            side: Side::Sell,
            order_type: OrderType::Ioc,
            time_in_force: TimeInForce::Ioc,
            price: 100.0,
            quantity: 2.5,
        };

        let kuru = to_kuru_ioc_order(&request, &market, KuruVenueOptions::default()).unwrap();

        assert_eq!(kuru.size, 2.5);
        assert_eq!(kuru.min_amount_out, 250.0);
        assert_eq!(kuru.base_quantity, 2.5);
        assert!(!kuru.is_buy);
    }

    #[test]
    fn cancel_submit_requires_venue_order_id() {
        let market = market();
        let request = CancelOrderRequest {
            timestamp: 200,
            client_order_id: ClientOrderId::from("Strategy:s|Quoter:q|buy|1"),
            venue_order_id: None,
            actor_id: algo_mm_core::ActorId::from("Quoter:q"),
            instrument: InstrumentId::from("KURU.MONUSDC"),
            side: Side::Buy,
        };

        assert_eq!(
            to_kuru_cancel_order(&request, &market).unwrap_err(),
            KuruRequestError::MissingVenueOrderId {
                client_order_id: ClientOrderId::from("Strategy:s|Quoter:q|buy|1")
            }
        );
    }

    #[test]
    fn cancel_submit_maps_venue_order_id_to_kuru_cancel() {
        let market = market();
        let mut venue = KuruExecutionVenue::new(FakeKuruClient::default(), market);

        venue
            .cancel(CancelOrderRequest {
                timestamp: 200,
                client_order_id: ClientOrderId::from("Strategy:s|Quoter:q|sell|1"),
                venue_order_id: Some(VenueOrderId::from("11560335")),
                actor_id: algo_mm_core::ActorId::from("Quoter:q"),
                instrument: InstrumentId::from("KURU.MONUSDC"),
                side: Side::Sell,
            })
            .unwrap();

        assert_eq!(
            venue.client().calls,
            vec![KuruCall::Cancel(KuruCancelOrderRequest {
                timestamp: 200,
                client_order_id: ClientOrderId::from("Strategy:s|Quoter:q|sell|1"),
                venue_order_id: VenueOrderId::from("11560335"),
                instrument: InstrumentId::from("KURU.MONUSDC"),
                market_address: "0xmarket".to_owned(),
                side: Side::Sell,
                is_buy: false,
            })]
        );
    }

    #[test]
    fn poll_normalizes_kuru_order_events() {
        let market = market();
        let mut venue = KuruExecutionVenue::new(FakeKuruClient::default(), market);
        venue.client_mut().push_event(KuruOrderEvent::Accepted {
            timestamp: 101,
            client_order_id: ClientOrderId::from("Strategy:s|Quoter:q|buy|1"),
            venue_order_id: VenueOrderId::from("11560335"),
        });
        venue.client_mut().push_event(KuruOrderEvent::Filled {
            timestamp: 102,
            client_order_id: ClientOrderId::from("Strategy:s|Quoter:q|buy|1"),
            fill_id: "tx-1:0".to_owned(),
            side: Side::Buy,
            price: 99.0,
            quantity: 3.0,
            fee_quote: 0.01,
        });

        assert_eq!(
            venue.poll(),
            vec![
                OrderEvent::Accepted {
                    timestamp: 101,
                    client_order_id: ClientOrderId::from("Strategy:s|Quoter:q|buy|1"),
                    venue_order_id: VenueOrderId::from("11560335"),
                },
                OrderEvent::Filled {
                    timestamp: 102,
                    client_order_id: ClientOrderId::from("Strategy:s|Quoter:q|buy|1"),
                    fill_id: "tx-1:0".to_owned(),
                    side: Side::Buy,
                    price: 99.0,
                    quantity: 3.0,
                    fee_quote: 0.01,
                }
            ]
        );
        assert!(venue.poll().is_empty());
    }

    #[test]
    fn unsupported_instrument_is_rejected_before_client_call() {
        let market = market();
        let mut venue = KuruExecutionVenue::new(FakeKuruClient::default(), market);
        let mut request = limit_submit(Side::Buy);
        request.instrument = InstrumentId::from("KURU.OTHER");

        let error = venue.submit(request).unwrap_err();

        assert!(error.message().contains("does not match Kuru market"));
        assert!(venue.client().calls.is_empty());
    }

    fn market() -> KuruMarket {
        KuruMarket::new("KURU.MONUSDC", "0xmarket")
    }

    fn limit_submit(side: Side) -> SubmitOrderRequest {
        SubmitOrderRequest {
            timestamp: 100,
            client_order_id: ClientOrderId::from(format!(
                "Strategy:s|Quoter:q|{}|1",
                if side == Side::Buy { "buy" } else { "sell" }
            )),
            actor_id: algo_mm_core::ActorId::from("Quoter:q"),
            instrument: InstrumentId::from("KURU.MONUSDC"),
            side,
            order_type: OrderType::Limit,
            time_in_force: TimeInForce::Gtc,
            price: 99.5,
            quantity: 10.0,
        }
    }
}
