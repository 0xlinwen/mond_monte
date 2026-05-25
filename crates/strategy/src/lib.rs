pub use algo_mm_actors::StrategyMode;
use algo_mm_actors::{Actor, ActorContext, OrderIntent, RestingOrder};
use algo_mm_core::{BookEvent, InstrumentId, Side};
use algo_mm_valuation::SignalSnapshot;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawdownParams {
    pub drawdown_reduce: f64,
    pub drawdown_shutdown: f64,
}

impl DrawdownParams {
    pub fn new(drawdown_reduce: f64, drawdown_shutdown: f64) -> Self {
        Self {
            drawdown_reduce,
            drawdown_shutdown,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StrategyMetrics {
    pub fair_value: f64,
    pub position: f64,
    pub pnl: f64,
    pub high_water_mark: f64,
    pub drawdown: f64,
    pub mode: StrategyMode,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StrategyState {
    pub position: f64,
    pub quote_pnl: f64,
    pub starting_position: f64,
    pub starting_position_fair_value: f64,
    pub high_water_mark: f64,
    pub mode: StrategyMode,
    pub drawdown_params: DrawdownParams,
    pub max_short_position: Option<f64>,
}

impl StrategyState {
    pub fn new(
        starting_position: f64,
        initial_fair_value: f64,
        drawdown_params: DrawdownParams,
    ) -> Self {
        Self {
            position: starting_position,
            quote_pnl: 0.0,
            starting_position,
            starting_position_fair_value: initial_fair_value,
            high_water_mark: 0.0,
            mode: StrategyMode::Normal,
            drawdown_params,
            max_short_position: None,
        }
    }

    pub fn with_max_short_position(mut self, max_short_position: f64) -> Self {
        self.max_short_position = Some(max_short_position);
        self
    }

    pub fn position(&self) -> f64 {
        self.position
    }

    pub fn pnl(&self, fair_value: f64) -> f64 {
        self.quote_pnl + self.position * fair_value
            - self.starting_position * self.starting_position_fair_value
    }

    pub fn short_exposure(&self, working_sell_quantity: f64) -> f64 {
        (working_sell_quantity - self.position).max(0.0)
    }

    pub fn reset_high_water_mark(&mut self, fair_value: f64) {
        self.high_water_mark = self.pnl(fair_value);
    }

    pub fn mark_to_fair_value(&mut self, fair_value: &SignalSnapshot) -> Option<StrategyMetrics> {
        if !fair_value.is_valid {
            self.mode = StrategyMode::Stopped;
            return None;
        }

        let fair_value = fair_value.value.as_f64();
        let pnl = self.pnl(fair_value);
        if pnl > self.high_water_mark {
            self.high_water_mark = pnl;
        }

        let drawdown = self.high_water_mark - pnl;
        if threshold_enabled(self.drawdown_params.drawdown_shutdown)
            && drawdown >= self.drawdown_params.drawdown_shutdown
        {
            self.mode = StrategyMode::Stopped;
        } else if self.mode != StrategyMode::Stopped
            && threshold_enabled(self.drawdown_params.drawdown_reduce)
            && drawdown >= self.drawdown_params.drawdown_reduce
        {
            self.mode = StrategyMode::ReducePosition;
        }

        Some(StrategyMetrics {
            fair_value,
            position: self.position(),
            pnl,
            high_water_mark: self.high_water_mark,
            drawdown,
            mode: self.mode,
        })
    }

    pub fn apply_fill(&mut self, fill: Fill) {
        match fill.side {
            Side::Buy => {
                self.position += fill.quantity;
                self.quote_pnl -= fill.price * fill.quantity + fill.fee_quote;
            }
            Side::Sell => {
                self.position -= fill.quantity;
                self.quote_pnl += fill.price * fill.quantity - fill.fee_quote;
            }
        }
    }

    pub fn reset_to_normal(&mut self) {
        self.mode = StrategyMode::Normal;
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fill {
    pub side: Side,
    pub price: f64,
    pub quantity: f64,
    pub fee_quote: f64,
}

impl Fill {
    pub fn new(side: Side, price: f64, quantity: f64, fee_quote: f64) -> Self {
        Self {
            side,
            price,
            quantity,
            fee_quote,
        }
    }
}

pub struct ActorSlot {
    pub actor: Box<dyn Actor>,
    pub instrument: InstrumentId,
    pub tick_size: f64,
    pub resting_orders: Vec<RestingOrder>,
}

impl ActorSlot {
    pub fn new(actor: Box<dyn Actor>, instrument: impl Into<InstrumentId>, tick_size: f64) -> Self {
        Self {
            actor,
            instrument: instrument.into(),
            tick_size,
            resting_orders: Vec::new(),
        }
    }

    pub fn with_resting_orders(mut self, resting_orders: Vec<RestingOrder>) -> Self {
        self.resting_orders = resting_orders;
        self
    }
}

pub struct StrategyRuntime {
    pub state: StrategyState,
    actors: Vec<ActorSlot>,
}

impl StrategyRuntime {
    pub fn new(state: StrategyState) -> Self {
        Self {
            state,
            actors: Vec::new(),
        }
    }

    pub fn add_actor(&mut self, actor: ActorSlot) {
        self.actors.push(actor);
    }

    pub fn actors(&self) -> &[ActorSlot] {
        &self.actors
    }

    pub fn collect_actor_intents(
        &self,
        fair_value: SignalSnapshot,
        books: &BTreeMap<InstrumentId, BookEvent>,
    ) -> Vec<OrderIntent> {
        let mut projected_sell_quantity = self.working_sell_quantity();
        let mut intents = Vec::new();

        for slot in &self.actors {
            let Some(book) = books.get(&slot.instrument) else {
                continue;
            };
            let ctx = ActorContext {
                strategy_position: self.state.position(),
                mode: self.state.mode,
                fair_value: fair_value.clone(),
                book: book.clone(),
                tick_size: slot.tick_size,
                resting_orders: slot.resting_orders.clone(),
            };

            for intent in slot.actor.on_valuation_update(&ctx) {
                let Some(intent) = self.gate_intent(intent) else {
                    continue;
                };
                if let Some(intent) = self.gate_short_capacity(intent, &mut projected_sell_quantity)
                {
                    intents.push(intent);
                }
            }
        }

        intents
    }

    pub fn working_sell_quantity(&self) -> f64 {
        self.actors
            .iter()
            .flat_map(|slot| &slot.resting_orders)
            .filter_map(|order| {
                if order.side == Side::Sell {
                    Some(order.quantity)
                } else {
                    None
                }
            })
            .sum()
    }

    pub fn gate_intent(&self, intent: OrderIntent) -> Option<OrderIntent> {
        match self.state.mode {
            StrategyMode::Normal => Some(intent),
            StrategyMode::Stopped => match intent {
                OrderIntent::Cancel { .. } | OrderIntent::CancelAllForActor { .. } => Some(intent),
                OrderIntent::SubmitLimit { .. } | OrderIntent::SubmitIoc { .. } => None,
            },
            StrategyMode::ReducePosition => match intent {
                OrderIntent::SubmitLimit { side, .. } | OrderIntent::SubmitIoc { side, .. } => {
                    if side_reduces_position(side, self.state.position()) {
                        Some(intent)
                    } else {
                        None
                    }
                }
                OrderIntent::Cancel { .. } | OrderIntent::CancelAllForActor { .. } => Some(intent),
            },
        }
    }

    fn gate_short_capacity(
        &self,
        intent: OrderIntent,
        projected_sell_quantity: &mut f64,
    ) -> Option<OrderIntent> {
        let Some(max_short_position) = self.state.max_short_position else {
            return Some(intent);
        };

        let sell_quantity = match &intent {
            OrderIntent::SubmitLimit {
                side: Side::Sell,
                quantity,
                ..
            }
            | OrderIntent::SubmitIoc {
                side: Side::Sell,
                quantity,
                ..
            } => *quantity,
            _ => return Some(intent),
        };

        let next_projected_sell_quantity = *projected_sell_quantity + sell_quantity;
        if self.state.short_exposure(next_projected_sell_quantity) > max_short_position {
            return None;
        }

        *projected_sell_quantity = next_projected_sell_quantity;
        Some(intent)
    }
}

fn side_reduces_position(side: Side, position: f64) -> bool {
    match side {
        Side::Buy => position < 0.0,
        Side::Sell => position > 0.0,
    }
}

fn threshold_enabled(value: f64) -> bool {
    value > 0.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use algo_mm_actors::{ActorParams, Aggressor, Quoter};
    use algo_mm_core::{ActorId, BookLevel};
    use algo_mm_valuation::SignalValue;

    #[test]
    fn computes_position_and_pnl_from_process_launch() {
        let state = StrategyState::new(-50_000.0, 5.0, DrawdownParams::new(500.0, 1500.0));

        assert_eq!(state.position(), -50_000.0);
        assert_eq!(state.pnl(5.0), 0.0);
        assert_eq!(state.pnl(5.50), -25_000.0);
    }

    #[test]
    fn pnl_monitor_enters_reduce_and_shutdown_modes() {
        let mut state = flat_state(DrawdownParams::new(500.0, 1500.0));
        state.quote_pnl = -600.0;

        let reduce = state.mark_to_fair_value(&fair_value(100.0, true)).unwrap();
        assert_eq!(reduce.mode, StrategyMode::ReducePosition);
        assert_eq!(reduce.drawdown, 600.0);

        state.quote_pnl = -1600.0;
        let shutdown = state.mark_to_fair_value(&fair_value(100.0, true)).unwrap();
        assert_eq!(shutdown.mode, StrategyMode::Stopped);
        assert_eq!(shutdown.drawdown, 1600.0);
    }

    #[test]
    fn invalid_fair_value_stops_strategy() {
        let mut state = flat_state(DrawdownParams::new(500.0, 1500.0));

        assert_eq!(state.mark_to_fair_value(&fair_value(100.0, false)), None);
        assert_eq!(state.mode, StrategyMode::Stopped);
    }

    #[test]
    fn reset_high_water_mark_uses_current_pnl() {
        let mut state = flat_state(DrawdownParams::new(500.0, 1500.0));
        state.quote_pnl = 750.0;
        state.mark_to_fair_value(&fair_value(100.0, true));
        assert_eq!(state.high_water_mark, 750.0);

        state.quote_pnl = 250.0;
        state.reset_high_water_mark(100.0);
        assert_eq!(state.high_water_mark, 250.0);
    }

    #[test]
    fn fills_update_quote_pnl_and_position() {
        let mut state = flat_state(DrawdownParams::new(500.0, 1500.0));

        state.apply_fill(Fill::new(Side::Buy, 5.0, 10.0, 0.10));
        assert_eq!(state.position(), 10.0);
        assert_eq!(state.quote_pnl, -50.10);

        state.apply_fill(Fill::new(Side::Sell, 6.0, 5.0, 0.05));
        assert_eq!(state.position(), 5.0);
        assert_close(state.quote_pnl, -20.15);
    }

    #[test]
    fn short_exposure_accounts_for_position_and_working_sells() {
        let mut state = flat_state(DrawdownParams::new(500.0, 1500.0));

        state.position = 500.0;
        assert_eq!(state.short_exposure(400.0), 0.0);
        assert_eq!(state.short_exposure(700.0), 200.0);

        state.position = -600.0;
        assert_eq!(state.short_exposure(0.0), 600.0);
        assert_eq!(state.short_exposure(300.0), 900.0);
    }

    #[test]
    fn runtime_collects_actor_intents_from_context() {
        let mut runtime = StrategyRuntime::new(flat_state(DrawdownParams::new(500.0, 1500.0)));
        runtime.add_actor(ActorSlot::new(
            Box::new(sample_quoter()),
            "KURU.MONUSDC",
            0.01,
        ));

        let intents = runtime.collect_actor_intents(fair_value(100.0, true), &books());

        assert_eq!(intents.len(), 2);
        assert!(matches!(
            intents[0],
            OrderIntent::SubmitLimit {
                side: Side::Buy,
                ..
            }
        ));
        assert!(matches!(
            intents[1],
            OrderIntent::SubmitLimit {
                side: Side::Sell,
                ..
            }
        ));
    }

    #[test]
    fn runtime_global_gating_blocks_risk_increasing_intents_in_reduce_only() {
        let mut state = flat_state(DrawdownParams::new(500.0, 1500.0));
        state.position = 500.0;
        state.mode = StrategyMode::ReducePosition;
        let runtime = StrategyRuntime::new(state);

        assert_eq!(runtime.gate_intent(submit_ioc(Side::Buy)), None,);
        assert_eq!(
            runtime.gate_intent(submit_ioc(Side::Sell)),
            Some(submit_ioc(Side::Sell)),
        );
        assert_eq!(
            runtime.gate_intent(cancel(Side::Buy)),
            Some(cancel(Side::Buy)),
        );
    }

    #[test]
    fn runtime_allows_only_cancels_when_stopped() {
        let mut state = flat_state(DrawdownParams::new(500.0, 1500.0));
        state.mode = StrategyMode::Stopped;
        let runtime = StrategyRuntime::new(state);

        assert_eq!(runtime.gate_intent(submit_ioc(Side::Sell)), None);
        assert_eq!(
            runtime.gate_intent(cancel(Side::Sell)),
            Some(cancel(Side::Sell))
        );
    }

    #[test]
    fn runtime_collects_reduce_only_aggressor_sell_after_drawdown() {
        let mut state = flat_state(DrawdownParams::new(500.0, 1500.0));
        state.position = 500.0;
        state.mode = StrategyMode::ReducePosition;

        let mut runtime = StrategyRuntime::new(state);
        runtime.add_actor(ActorSlot::new(
            Box::new(sample_aggressor()),
            "KURU.MONUSDC",
            0.01,
        ));

        let mut books = books();
        books.insert(
            InstrumentId::from("KURU.MONUSDC"),
            BookEvent::new(
                "KURU.MONUSDC",
                vec![BookLevel::new(100.02, 700.0)],
                vec![BookLevel::new(99.98, 600.0)],
            ),
        );

        assert_eq!(
            runtime.collect_actor_intents(fair_value(100.0, true), &books),
            vec![OrderIntent::SubmitIoc {
                actor_id: ActorId::from("Aggressor:a1"),
                instrument: InstrumentId::from("KURU.MONUSDC"),
                side: Side::Sell,
                limit_price: 100.00998750000001,
                quantity: 500.0,
            }]
        );
    }

    #[test]
    fn runtime_blocks_sell_intents_that_would_exceed_max_short_position() {
        let mut state =
            flat_state(DrawdownParams::new(500.0, 1500.0)).with_max_short_position(1000.0);
        state.position = -600.0;

        let mut runtime = StrategyRuntime::new(state);
        runtime.add_actor(ActorSlot::new(
            Box::new(sample_aggressor()),
            "KURU.MONUSDC",
            0.01,
        ));

        let books = BTreeMap::from([(
            InstrumentId::from("KURU.MONUSDC"),
            BookEvent::new(
                "KURU.MONUSDC",
                vec![BookLevel::new(100.02, 700.0)],
                vec![BookLevel::new(101.0, 600.0)],
            ),
        )]);

        assert!(
            runtime
                .collect_actor_intents(fair_value(100.0, true), &books)
                .is_empty()
        );
    }

    fn flat_state(drawdown_params: DrawdownParams) -> StrategyState {
        StrategyState::new(0.0, 100.0, drawdown_params)
    }

    fn fair_value(value: f64, is_valid: bool) -> SignalSnapshot {
        SignalSnapshot {
            value: SignalValue::Number(value),
            is_valid,
        }
    }

    fn books() -> BTreeMap<InstrumentId, BookEvent> {
        BTreeMap::from([(
            InstrumentId::from("KURU.MONUSDC"),
            BookEvent::new(
                "KURU.MONUSDC",
                vec![BookLevel::new(99.0, 1000.0)],
                vec![BookLevel::new(101.0, 1000.0)],
            ),
        )])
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

    fn submit_ioc(side: Side) -> OrderIntent {
        OrderIntent::SubmitIoc {
            actor_id: ActorId::from("Actor:test"),
            instrument: InstrumentId::from("KURU.MONUSDC"),
            side,
            limit_price: 100.0,
            quantity: 1.0,
        }
    }

    fn cancel(side: Side) -> OrderIntent {
        OrderIntent::Cancel {
            actor_id: ActorId::from("Actor:test"),
            instrument: InstrumentId::from("KURU.MONUSDC"),
            side,
        }
    }

    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "expected {expected}, got {actual}"
        );
    }
}
