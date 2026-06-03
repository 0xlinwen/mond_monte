use algo_mm_core::{ActorId, BookEvent, BookLevel, ClientOrderId, InstrumentId, Side, Timestamp};
use algo_mm_valuation::SignalSnapshot;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrategyMode {
    Normal,
    ReducePosition,
    Stopped,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RestingOrder {
    pub side: Side,
    pub price: f64,
    pub quantity: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ActorContext {
    pub strategy_position: f64,
    pub mode: StrategyMode,
    pub fair_value: SignalSnapshot,
    pub book: BookEvent,
    pub tick_size: f64,
    pub resting_orders: Vec<RestingOrder>,
}

impl ActorContext {
    pub fn fair_value_number(&self) -> Option<f64> {
        if !self.fair_value.is_valid {
            return None;
        }
        Some(self.fair_value.value.as_f64())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum OrderIntent {
    SubmitLimit {
        actor_id: ActorId,
        instrument: InstrumentId,
        side: Side,
        price: f64,
        quantity: f64,
    },
    Cancel {
        actor_id: ActorId,
        instrument: InstrumentId,
        side: Side,
    },
    SubmitIoc {
        actor_id: ActorId,
        instrument: InstrumentId,
        side: Side,
        limit_price: f64,
        quantity: f64,
    },
    CancelAllForActor {
        actor_id: ActorId,
        instrument: InstrumentId,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActorOrderStatus {
    PendingSubmit,
    Live,
    PartiallyFilled,
    Filled,
    PendingCancel,
    Canceled,
    Rejected,
    Expired,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ActorOrderEventKind {
    Accepted,
    Rejected {
        reason: String,
    },
    CancelAccepted,
    CancelRejected {
        reason: String,
    },
    Filled {
        fill_id: String,
        price: f64,
        quantity: f64,
        fee_quote: f64,
    },
    Expired,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ActorOrderEvent {
    pub timestamp: Timestamp,
    pub client_order_id: ClientOrderId,
    pub actor_id: ActorId,
    pub instrument: InstrumentId,
    pub side: Side,
    pub status: ActorOrderStatus,
    pub remaining_quantity: f64,
    pub filled_quantity: f64,
    pub event: ActorOrderEventKind,
}

pub trait Actor {
    fn id(&self) -> &ActorId;
    fn on_signal_update(&self, ctx: &ActorContext) -> Vec<OrderIntent>;
    fn on_signal_valid_update(&self, ctx: &ActorContext) -> Vec<OrderIntent>;
    fn on_end_of_packet_signal_changed(&self, _ctx: &ActorContext) -> Vec<OrderIntent> {
        Vec::new()
    }
    fn on_order_event(&self, _ctx: &ActorContext, _event: &ActorOrderEvent) -> Vec<OrderIntent> {
        Vec::new()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ActorParams {
    pub id: ActorId,
    pub instrument: InstrumentId,
    pub quantity: f64,
    pub max_position: f64,
    pub baseline_edge_bps: f64,
    pub prop_skew_entry: f64,
    pub prop_skew_exit: f64,
}

impl ActorParams {
    pub fn new(
        id: impl Into<ActorId>,
        instrument: impl Into<InstrumentId>,
        quantity: f64,
        max_position: f64,
        baseline_edge_bps: f64,
        prop_skew_entry: f64,
        prop_skew_exit: f64,
    ) -> Self {
        Self {
            id: id.into(),
            instrument: instrument.into(),
            quantity,
            max_position,
            baseline_edge_bps,
            prop_skew_entry,
            prop_skew_exit,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Quoter {
    params: ActorParams,
    prop_maintain: f64,
}

impl Quoter {
    pub fn new(params: ActorParams, prop_maintain: f64) -> Self {
        Self {
            params,
            prop_maintain,
        }
    }
}

impl Actor for Quoter {
    fn id(&self) -> &ActorId {
        &self.params.id
    }

    fn on_signal_update(&self, ctx: &ActorContext) -> Vec<OrderIntent> {
        if ctx.mode == StrategyMode::Stopped {
            return self.cancel_all();
        }

        let Some(fair_value) = ctx.fair_value_number() else {
            return self.cancel_all();
        };

        let mut intents = Vec::new();
        let edges = skewed_edges(&self.params, ctx.strategy_position);

        if side_allowed(Side::Buy, ctx.mode, ctx.strategy_position) {
            let price = round_down_to_tick(
                fair_value * (1.0 - edges.buy_edge_bps / 10_000.0),
                ctx.tick_size,
            );
            let quantity = clipped_quantity(
                Side::Buy,
                self.params.quantity,
                ctx.mode,
                ctx.strategy_position,
            );
            self.sync_limit_side(
                ctx,
                Side::Buy,
                price,
                quantity,
                edges.buy_edge_bps,
                &mut intents,
            );
        } else {
            self.cancel_side(ctx, Side::Buy, &mut intents);
        }

        if side_allowed(Side::Sell, ctx.mode, ctx.strategy_position) {
            let price = round_up_to_tick(
                fair_value * (1.0 + edges.sell_edge_bps / 10_000.0),
                ctx.tick_size,
            );
            let quantity = clipped_quantity(
                Side::Sell,
                self.params.quantity,
                ctx.mode,
                ctx.strategy_position,
            );
            self.sync_limit_side(
                ctx,
                Side::Sell,
                price,
                quantity,
                edges.sell_edge_bps,
                &mut intents,
            );
        } else {
            self.cancel_side(ctx, Side::Sell, &mut intents);
        }

        intents
    }

    fn on_signal_valid_update(&self, ctx: &ActorContext) -> Vec<OrderIntent> {
        if ctx.fair_value.is_valid {
            Vec::new()
        } else {
            self.cancel_all()
        }
    }
}

impl Quoter {
    fn cancel_all(&self) -> Vec<OrderIntent> {
        vec![OrderIntent::CancelAllForActor {
            actor_id: self.params.id.clone(),
            instrument: self.params.instrument.clone(),
        }]
    }

    fn sync_limit_side(
        &self,
        ctx: &ActorContext,
        side: Side,
        desired_price: f64,
        desired_quantity: f64,
        submit_edge_bps: f64,
        intents: &mut Vec<OrderIntent>,
    ) {
        if desired_quantity <= 0.0 {
            self.cancel_side(ctx, side, intents);
            return;
        }

        let resting = ctx.resting_orders.iter().find(|order| order.side == side);
        let Some(resting) = resting else {
            intents.push(OrderIntent::SubmitLimit {
                actor_id: self.params.id.clone(),
                instrument: self.params.instrument.clone(),
                side,
                price: desired_price,
                quantity: desired_quantity,
            });
            return;
        };

        let Some(fair_value) = ctx.fair_value_number() else {
            self.cancel_side(ctx, side, intents);
            return;
        };

        let cancel_edge_bps = submit_edge_bps * (1.0 - self.prop_maintain);
        if !maintains_edge(side, resting.price, fair_value, cancel_edge_bps)
            || resting.quantity > desired_quantity
        {
            intents.push(OrderIntent::Cancel {
                actor_id: self.params.id.clone(),
                instrument: self.params.instrument.clone(),
                side,
            });
        }
    }

    fn cancel_side(&self, ctx: &ActorContext, side: Side, intents: &mut Vec<OrderIntent>) {
        if ctx.resting_orders.iter().any(|order| order.side == side) {
            intents.push(OrderIntent::Cancel {
                actor_id: self.params.id.clone(),
                instrument: self.params.instrument.clone(),
                side,
            });
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Aggressor {
    params: ActorParams,
}

impl Aggressor {
    pub fn new(params: ActorParams) -> Self {
        Self { params }
    }
}

impl Actor for Aggressor {
    fn id(&self) -> &ActorId {
        &self.params.id
    }

    fn on_signal_update(&self, ctx: &ActorContext) -> Vec<OrderIntent> {
        if ctx.mode == StrategyMode::Stopped {
            return Vec::new();
        }

        let Some(fair_value) = ctx.fair_value_number() else {
            return Vec::new();
        };

        let edges = skewed_edges(&self.params, ctx.strategy_position);
        let buy_limit = fair_value * (1.0 - edges.buy_edge_bps / 10_000.0);
        let sell_limit = fair_value * (1.0 + edges.sell_edge_bps / 10_000.0);
        let mut intents = Vec::new();

        if side_allowed(Side::Buy, ctx.mode, ctx.strategy_position)
            && let Some((price, quantity)) =
                executable_buy(&ctx.book.asks, buy_limit, self.params.quantity)
        {
            intents.push(OrderIntent::SubmitIoc {
                actor_id: self.params.id.clone(),
                instrument: self.params.instrument.clone(),
                side: Side::Buy,
                limit_price: price,
                quantity: clipped_quantity(Side::Buy, quantity, ctx.mode, ctx.strategy_position),
            });
        }

        if side_allowed(Side::Sell, ctx.mode, ctx.strategy_position)
            && let Some((price, quantity)) =
                executable_sell(&ctx.book.bids, sell_limit, self.params.quantity)
        {
            intents.push(OrderIntent::SubmitIoc {
                actor_id: self.params.id.clone(),
                instrument: self.params.instrument.clone(),
                side: Side::Sell,
                limit_price: price,
                quantity: clipped_quantity(Side::Sell, quantity, ctx.mode, ctx.strategy_position),
            });
        }

        intents
            .into_iter()
            .filter(|intent| match intent {
                OrderIntent::SubmitIoc { quantity, .. } => *quantity > 0.0,
                _ => true,
            })
            .collect()
    }

    fn on_signal_valid_update(&self, _ctx: &ActorContext) -> Vec<OrderIntent> {
        Vec::new()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct EdgePair {
    buy_edge_bps: f64,
    sell_edge_bps: f64,
}

fn skewed_edges(params: &ActorParams, position: f64) -> EdgePair {
    let prop = if params.max_position <= 0.0 {
        0.0
    } else {
        (position / params.max_position).clamp(-1.0, 1.0)
    };
    let abs_prop = prop.abs();

    if position > 0.0 {
        EdgePair {
            buy_edge_bps: params.baseline_edge_bps * (1.0 + abs_prop * params.prop_skew_entry),
            sell_edge_bps: params.baseline_edge_bps * (1.0 - abs_prop * params.prop_skew_exit),
        }
    } else if position < 0.0 {
        EdgePair {
            buy_edge_bps: params.baseline_edge_bps * (1.0 - abs_prop * params.prop_skew_exit),
            sell_edge_bps: params.baseline_edge_bps * (1.0 + abs_prop * params.prop_skew_entry),
        }
    } else {
        EdgePair {
            buy_edge_bps: params.baseline_edge_bps,
            sell_edge_bps: params.baseline_edge_bps,
        }
    }
}

fn side_allowed(side: Side, mode: StrategyMode, position: f64) -> bool {
    match mode {
        StrategyMode::Normal => true,
        StrategyMode::Stopped => false,
        StrategyMode::ReducePosition => match side {
            Side::Buy => position < 0.0,
            Side::Sell => position > 0.0,
        },
    }
}

fn clipped_quantity(side: Side, quantity: f64, mode: StrategyMode, position: f64) -> f64 {
    if mode != StrategyMode::ReducePosition {
        return quantity;
    }

    match side {
        Side::Buy if position < 0.0 => quantity.min(position.abs()),
        Side::Sell if position > 0.0 => quantity.min(position),
        _ => 0.0,
    }
}

fn maintains_edge(side: Side, price: f64, fair_value: f64, min_edge_bps: f64) -> bool {
    match side {
        Side::Buy => ((fair_value / price) - 1.0) * 10_000.0 >= min_edge_bps,
        Side::Sell => ((price / fair_value) - 1.0) * 10_000.0 >= min_edge_bps,
    }
}

fn executable_buy(asks: &[BookLevel], limit_price: f64, max_quantity: f64) -> Option<(f64, f64)> {
    let ask = asks.first()?;
    if ask.price <= limit_price {
        Some((limit_price, max_quantity.min(ask.quantity)))
    } else {
        None
    }
}

fn executable_sell(bids: &[BookLevel], limit_price: f64, max_quantity: f64) -> Option<(f64, f64)> {
    let bid = bids.first()?;
    if bid.price >= limit_price {
        Some((limit_price, max_quantity.min(bid.quantity)))
    } else {
        None
    }
}

fn round_down_to_tick(price: f64, tick_size: f64) -> f64 {
    if tick_size <= 0.0 {
        return price;
    }
    (price / tick_size).floor() * tick_size
}

fn round_up_to_tick(price: f64, tick_size: f64) -> f64 {
    if tick_size <= 0.0 {
        return price;
    }
    (price / tick_size).ceil() * tick_size
}

#[cfg(test)]
mod tests {
    use super::*;
    use algo_mm_valuation::SignalValue;

    #[test]
    fn quoter_submits_symmetric_quotes_when_flat() {
        let quoter = sample_quoter();
        let intents = quoter.on_signal_update(&ctx(0.0, StrategyMode::Normal, true, vec![]));

        assert_eq!(
            intents,
            vec![
                OrderIntent::SubmitLimit {
                    actor_id: ActorId::from("Quoter:q1"),
                    instrument: InstrumentId::from("KURU.MONUSDC"),
                    side: Side::Buy,
                    price: 99.98,
                    quantity: 1000.0,
                },
                OrderIntent::SubmitLimit {
                    actor_id: ActorId::from("Quoter:q1"),
                    instrument: InstrumentId::from("KURU.MONUSDC"),
                    side: Side::Sell,
                    price: 100.02,
                    quantity: 1000.0,
                },
            ]
        );
    }

    #[test]
    fn quoter_skews_when_long() {
        let quoter = sample_quoter();
        let intents = quoter.on_signal_update(&ctx(50_000.0, StrategyMode::Normal, true, vec![]));

        assert_eq!(
            intents,
            vec![
                OrderIntent::SubmitLimit {
                    actor_id: ActorId::from("Quoter:q1"),
                    instrument: InstrumentId::from("KURU.MONUSDC"),
                    side: Side::Buy,
                    price: 99.97,
                    quantity: 1000.0,
                },
                OrderIntent::SubmitLimit {
                    actor_id: ActorId::from("Quoter:q1"),
                    instrument: InstrumentId::from("KURU.MONUSDC"),
                    side: Side::Sell,
                    price: 100.02,
                    quantity: 1000.0,
                },
            ]
        );
    }

    #[test]
    fn quoter_reduce_only_quotes_only_position_reducing_side() {
        let quoter = sample_quoter();
        let intents =
            quoter.on_signal_update(&ctx(-500.0, StrategyMode::ReducePosition, true, vec![]));

        assert_eq!(
            intents,
            vec![OrderIntent::SubmitLimit {
                actor_id: ActorId::from("Quoter:q1"),
                instrument: InstrumentId::from("KURU.MONUSDC"),
                side: Side::Buy,
                price: 99.98,
                quantity: 500.0,
            }]
        );
    }

    #[test]
    fn quoter_cancels_when_stopped_or_fair_value_invalid() {
        let quoter = sample_quoter();

        assert_eq!(
            quoter.on_signal_update(&ctx(0.0, StrategyMode::Stopped, true, vec![])),
            vec![OrderIntent::CancelAllForActor {
                actor_id: ActorId::from("Quoter:q1"),
                instrument: InstrumentId::from("KURU.MONUSDC"),
            }]
        );
        assert_eq!(
            quoter.on_signal_update(&ctx(0.0, StrategyMode::Normal, false, vec![])),
            vec![OrderIntent::CancelAllForActor {
                actor_id: ActorId::from("Quoter:q1"),
                instrument: InstrumentId::from("KURU.MONUSDC"),
            }]
        );
        assert_eq!(
            quoter.on_signal_valid_update(&ctx(0.0, StrategyMode::Normal, false, vec![])),
            vec![OrderIntent::CancelAllForActor {
                actor_id: ActorId::from("Quoter:q1"),
                instrument: InstrumentId::from("KURU.MONUSDC"),
            }]
        );
        assert!(
            quoter
                .on_signal_valid_update(&ctx(0.0, StrategyMode::Normal, true, vec![]))
                .is_empty()
        );
    }

    #[test]
    fn quoter_maintains_existing_order_with_sufficient_edge() {
        let quoter = sample_quoter();
        let resting = vec![
            RestingOrder {
                side: Side::Buy,
                price: 99.99,
                quantity: 1000.0,
            },
            RestingOrder {
                side: Side::Sell,
                price: 100.02,
                quantity: 1000.0,
            },
        ];

        let intents = quoter.on_signal_update(&ctx(0.0, StrategyMode::Normal, true, resting));

        assert!(intents.is_empty());
    }

    #[test]
    fn aggressor_submits_iocs_when_book_crosses_required_edge() {
        let aggressor = sample_aggressor();
        let mut context = ctx(0.0, StrategyMode::Normal, true, vec![]);
        context.book = BookEvent::new(
            "KURU.MONUSDC",
            vec![BookLevel::new(100.02, 700.0)],
            vec![BookLevel::new(99.98, 600.0)],
        );

        let intents = aggressor.on_signal_update(&context);

        assert_eq!(
            intents,
            vec![
                OrderIntent::SubmitIoc {
                    actor_id: ActorId::from("Aggressor:a1"),
                    instrument: InstrumentId::from("KURU.MONUSDC"),
                    side: Side::Buy,
                    limit_price: 99.99,
                    quantity: 600.0,
                },
                OrderIntent::SubmitIoc {
                    actor_id: ActorId::from("Aggressor:a1"),
                    instrument: InstrumentId::from("KURU.MONUSDC"),
                    side: Side::Sell,
                    limit_price: 100.01,
                    quantity: 700.0,
                },
            ]
        );
    }

    #[test]
    fn aggressor_respects_reduce_only_and_invalid_fair_value() {
        let aggressor = sample_aggressor();
        let mut context = ctx(500.0, StrategyMode::ReducePosition, true, vec![]);
        context.book = BookEvent::new(
            "KURU.MONUSDC",
            vec![BookLevel::new(100.02, 700.0)],
            vec![BookLevel::new(99.98, 600.0)],
        );

        assert_eq!(
            aggressor.on_signal_update(&context),
            vec![OrderIntent::SubmitIoc {
                actor_id: ActorId::from("Aggressor:a1"),
                instrument: InstrumentId::from("KURU.MONUSDC"),
                side: Side::Sell,
                limit_price: 100.00998750000001,
                quantity: 500.0,
            }]
        );

        context.fair_value.is_valid = false;
        assert!(aggressor.on_signal_update(&context).is_empty());
        assert!(aggressor.on_signal_valid_update(&context).is_empty());
    }

    fn sample_quoter() -> Quoter {
        Quoter::new(
            ActorParams::new(
                "Quoter:q1",
                "KURU.MONUSDC",
                1000.0,
                100_000.0,
                2.0,
                0.5,
                0.25,
            ),
            0.5,
        )
    }

    fn sample_aggressor() -> Aggressor {
        Aggressor::new(ActorParams::new(
            "Aggressor:a1",
            "KURU.MONUSDC",
            1000.0,
            100_000.0,
            1.0,
            0.5,
            0.25,
        ))
    }

    fn ctx(
        strategy_position: f64,
        mode: StrategyMode,
        fair_value_valid: bool,
        resting_orders: Vec<RestingOrder>,
    ) -> ActorContext {
        ActorContext {
            strategy_position,
            mode,
            fair_value: SignalSnapshot {
                value: SignalValue::Number(100.0),
                is_valid: fair_value_valid,
            },
            book: BookEvent::new(
                "KURU.MONUSDC",
                vec![BookLevel::new(99.0, 1000.0)],
                vec![BookLevel::new(101.0, 1000.0)],
            ),
            tick_size: 0.01,
            resting_orders,
        }
    }
}
