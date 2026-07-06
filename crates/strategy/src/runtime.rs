use crate::{
    DEFAULT_PNL_VALUATION_RESUME_DELAY_SECONDS, DrawdownParams, StrategyBuildError, StrategyState,
};
use algo_mm_actors::{
    Actor, ActorContext, ActorOrderEvent, ActorOrderStatus, OrderIntent, QuoterPriceChangeMode,
    RestingOrder, StrategyMode,
};
use algo_mm_config::{ActorConfig, PnlMonitorParams, StrategyConfig};
use algo_mm_core::{ActorId, BookEvent, InstrumentId, Side, SignalId, StrategyId};
use algo_mm_execution::OrderManager;
use algo_mm_valuation::{SignalNotification, SignalSnapshot};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

pub struct ActorSlot {
    pub actor: Box<dyn Actor>,
    pub actor_type: String,
    pub valuation: SignalId,
    pub instrument: InstrumentId,
    pub tick_size: f64,
    pub resting_orders: Vec<RestingOrder>,
}

impl ActorSlot {
    pub fn new(
        actor: Box<dyn Actor>,
        valuation: impl Into<SignalId>,
        instrument: impl Into<InstrumentId>,
        tick_size: f64,
    ) -> Self {
        Self {
            actor,
            actor_type: "Actor".to_owned(),
            valuation: valuation.into(),
            instrument: instrument.into(),
            tick_size,
            resting_orders: Vec::new(),
        }
    }

    pub fn with_actor_type(mut self, actor_type: impl Into<String>) -> Self {
        self.actor_type = actor_type.into();
        self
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

#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeBuildOptions {
    pub strategy_id: StrategyId,
    pub prod_strategy_id: u64,
    pub default_tick_size: f64,
    pub tick_sizes: BTreeMap<InstrumentId, f64>,
    pub pnl_valuation: Option<SignalId>,
}

impl RuntimeBuildOptions {
    pub fn new(default_tick_size: f64) -> Self {
        Self {
            strategy_id: StrategyId::from("Strategy:default"),
            prod_strategy_id: 0,
            default_tick_size,
            tick_sizes: BTreeMap::new(),
            pnl_valuation: None,
        }
    }

    pub fn with_strategy_id(mut self, strategy_id: impl Into<StrategyId>) -> Self {
        self.strategy_id = strategy_id.into();
        self
    }

    pub fn with_prod_strategy_id(mut self, prod_strategy_id: u64) -> Self {
        self.prod_strategy_id = prod_strategy_id;
        self
    }

    pub fn with_tick_size(mut self, instrument: impl Into<InstrumentId>, tick_size: f64) -> Self {
        self.tick_sizes.insert(instrument.into(), tick_size);
        self
    }

    pub fn with_pnl_valuation(mut self, pnl_valuation: impl Into<SignalId>) -> Self {
        self.pnl_valuation = Some(pnl_valuation.into());
        self
    }

    fn tick_size_for(&self, instrument: &InstrumentId) -> Result<f64, StrategyBuildError> {
        let tick_size = self
            .tick_sizes
            .get(instrument)
            .copied()
            .unwrap_or(self.default_tick_size);
        if tick_size <= 0.0 || !tick_size.is_finite() {
            return Err(StrategyBuildError::InvalidTickSize {
                instrument: instrument.clone(),
                tick_size,
            });
        }
        Ok(tick_size)
    }
}

impl StrategyRuntime {
    pub fn new(state: StrategyState) -> Self {
        Self {
            state,
            actors: Vec::new(),
        }
    }

    pub fn from_config(
        config: &StrategyConfig,
        options: &RuntimeBuildOptions,
    ) -> Result<Self, StrategyBuildError> {
        let mut state = StrategyState::waiting_for_initial_fair_value(
            config.starting_position.unwrap_or(0.0),
            drawdown_params_from_config(&config.pnl_monitor_params),
        );
        if let Some(max_short_position) = config.max_short_position {
            state = state.with_max_short_position(max_short_position);
        }

        let signal_ids = config
            .signals
            .iter()
            .filter_map(|signal| signal.id.clone())
            .collect::<BTreeSet<_>>();

        let mut runtime = Self::new(state);
        for (index, actor) in config.actors.iter().enumerate() {
            runtime.add_actor(build_actor_slot(actor, index, &signal_ids, options)?);
        }
        Ok(runtime)
    }

    pub fn add_actor(&mut self, actor: ActorSlot) {
        self.actors.push(actor);
    }

    pub fn actors(&self) -> &[ActorSlot] {
        &self.actors
    }

    pub fn actor_slot(&self, actor_id: &ActorId, instrument: &InstrumentId) -> Option<&ActorSlot> {
        self.actors
            .iter()
            .find(|slot| slot.actor.id() == actor_id && &slot.instrument == instrument)
    }

    pub fn sync_resting_orders(&mut self, order_manager: &OrderManager) {
        for slot in &mut self.actors {
            slot.resting_orders =
                order_manager.resting_orders_for(slot.actor.id(), &slot.instrument);
        }
    }

    pub fn collect_actor_intents(
        &self,
        fair_value: SignalSnapshot,
        books: &BTreeMap<InstrumentId, BookEvent>,
    ) -> Vec<OrderIntent> {
        self.collect_actor_intents_with(
            books,
            |_| Some(fair_value.clone()),
            |slot, ctx| slot.actor.on_signal_update(ctx),
        )
    }

    pub fn collect_actor_intents_from_snapshots(
        &self,
        fair_values: &BTreeMap<SignalId, SignalSnapshot>,
        books: &BTreeMap<InstrumentId, BookEvent>,
    ) -> Vec<OrderIntent> {
        self.collect_actor_intents_with(
            books,
            |slot| fair_values.get(&slot.valuation).cloned(),
            |slot, ctx| slot.actor.on_signal_update(ctx),
        )
    }

    pub fn collect_actor_intents_from_updates(
        &self,
        fair_values: &BTreeMap<SignalId, SignalSnapshot>,
        books: &BTreeMap<InstrumentId, BookEvent>,
        signal_notifications: &[SignalNotification],
        force_all: bool,
    ) -> Vec<OrderIntent> {
        let value_dirty = signal_notifications
            .iter()
            .filter(|notification| notification.update.value_dirty)
            .map(|notification| notification.id.clone())
            .collect::<BTreeSet<_>>();
        let validity_changed = signal_notifications
            .iter()
            .filter(|notification| notification.update.validity_changed)
            .map(|notification| notification.id.clone())
            .collect::<BTreeSet<_>>();

        let mut projected_sell_quantity = self.working_sell_quantity();
        let mut intents = Vec::new();

        self.collect_actor_intents_phase(
            books,
            &mut projected_sell_quantity,
            &mut intents,
            |slot| fair_values.get(&slot.valuation).cloned(),
            |slot, ctx| {
                let mut intents = Vec::new();
                if force_all || value_dirty.contains(&slot.valuation) {
                    intents.extend(slot.actor.on_signal_update(ctx));
                }
                if validity_changed.contains(&slot.valuation) {
                    intents.extend(slot.actor.on_signal_valid_update(ctx));
                }
                intents
            },
        );

        intents
    }

    pub(crate) fn actor_valuation_notifications_changed(
        &self,
        signal_notifications: &[SignalNotification],
    ) -> bool {
        signal_notifications.iter().any(|notification| {
            notification.update.has_changes()
                && self
                    .actors
                    .iter()
                    .any(|slot| slot.valuation == notification.id)
        })
    }

    pub fn collect_actor_intents_from_end_of_packet_updates(
        &self,
        fair_values: &BTreeMap<SignalId, SignalSnapshot>,
        books: &BTreeMap<InstrumentId, BookEvent>,
        signal_notifications: &[SignalNotification],
    ) -> Vec<OrderIntent> {
        let changed = signal_notifications
            .iter()
            .filter(|notification| {
                notification.update.value_dirty || notification.update.validity_changed
            })
            .map(|notification| notification.id.clone())
            .collect::<BTreeSet<_>>();

        if changed.is_empty() {
            return Vec::new();
        }

        let mut projected_sell_quantity = self.working_sell_quantity();
        let mut intents = Vec::new();

        self.collect_actor_intents_phase(
            books,
            &mut projected_sell_quantity,
            &mut intents,
            |slot| fair_values.get(&slot.valuation).cloned(),
            |slot, ctx| {
                if changed.contains(&slot.valuation) {
                    slot.actor.on_end_of_packet_signal_changed(ctx)
                } else {
                    Vec::new()
                }
            },
        );

        intents
    }

    pub fn collect_actor_intents_from_order_event(
        &self,
        fair_values: &BTreeMap<SignalId, SignalSnapshot>,
        books: &BTreeMap<InstrumentId, BookEvent>,
        event: &ActorOrderEvent,
    ) -> Vec<OrderIntent> {
        let mut projected_sell_quantity = self.working_sell_quantity();
        let mut intents = Vec::new();

        self.collect_actor_intents_phase(
            books,
            &mut projected_sell_quantity,
            &mut intents,
            |slot| fair_values.get(&slot.valuation).cloned(),
            |slot, ctx| {
                if slot.actor.id() == &event.actor_id && slot.instrument == event.instrument {
                    slot.actor.on_order_event(ctx, event)
                } else {
                    Vec::new()
                }
            },
        );

        intents
    }

    fn collect_actor_intents_with(
        &self,
        books: &BTreeMap<InstrumentId, BookEvent>,
        fair_value_for_slot: impl FnMut(&ActorSlot) -> Option<SignalSnapshot>,
        actor_intents: impl FnMut(&ActorSlot, &ActorContext) -> Vec<OrderIntent>,
    ) -> Vec<OrderIntent> {
        let mut projected_sell_quantity = self.working_sell_quantity();
        let mut intents = Vec::new();

        self.collect_actor_intents_phase(
            books,
            &mut projected_sell_quantity,
            &mut intents,
            fair_value_for_slot,
            actor_intents,
        );

        intents
    }

    fn collect_actor_intents_phase(
        &self,
        books: &BTreeMap<InstrumentId, BookEvent>,
        projected_sell_quantity: &mut f64,
        intents: &mut Vec<OrderIntent>,
        mut fair_value_for_slot: impl FnMut(&ActorSlot) -> Option<SignalSnapshot>,
        mut actor_intents: impl FnMut(&ActorSlot, &ActorContext) -> Vec<OrderIntent>,
    ) {
        for slot in &self.actors {
            let Some(book) = books.get(&slot.instrument) else {
                continue;
            };
            let Some(fair_value) = fair_value_for_slot(slot) else {
                continue;
            };
            let ctx = ActorContext {
                strategy_position: self.state.position(),
                mode: self.state.mode,
                fair_value,
                book: book.clone(),
                tick_size: slot.tick_size,
                resting_orders: slot.resting_orders.clone(),
            };

            for intent in actor_intents(slot, &ctx) {
                let Some(intent) = self.gate_intent(intent) else {
                    continue;
                };
                project_cancelled_sell_quantity(&intent, slot, projected_sell_quantity);
                if let Some(intent) =
                    self.gate_short_capacity(intent, slot, projected_sell_quantity)
                {
                    intents.push(intent);
                }
            }
        }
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
            StrategyMode::NormalPaused
            | StrategyMode::ReducePositionPaused
            | StrategyMode::Stopped => match intent {
                OrderIntent::Cancel { .. } | OrderIntent::CancelAllForActor { .. } => Some(intent),
                OrderIntent::SubmitLimit { .. }
                | OrderIntent::SubmitIoc { .. }
                | OrderIntent::ModifyLimit { .. } => None,
            },
            StrategyMode::ReducePosition => match intent {
                OrderIntent::SubmitLimit { side, .. }
                | OrderIntent::SubmitIoc { side, .. }
                | OrderIntent::ModifyLimit { side, .. } => {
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
        slot: &ActorSlot,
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
            OrderIntent::ModifyLimit {
                side: Side::Sell,
                quantity,
                ..
            } => {
                let existing = preferred_resting_quantity(slot, Side::Sell).unwrap_or(0.0);
                (*quantity - existing).max(0.0)
            }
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

fn project_cancelled_sell_quantity(
    intent: &OrderIntent,
    slot: &ActorSlot,
    projected_sell_quantity: &mut f64,
) {
    let cancelled_quantity = match intent {
        OrderIntent::Cancel {
            side: Side::Sell, ..
        } => preferred_resting_quantity(slot, Side::Sell).unwrap_or(0.0),
        OrderIntent::CancelAllForActor { .. } => slot
            .resting_orders
            .iter()
            .filter(|order| {
                order.side == Side::Sell && order.status != ActorOrderStatus::PendingCancel
            })
            .map(|order| order.quantity)
            .sum(),
        _ => 0.0,
    };

    *projected_sell_quantity = (*projected_sell_quantity - cancelled_quantity).max(0.0);
}

fn preferred_resting_quantity(slot: &ActorSlot, side: Side) -> Option<f64> {
    slot.resting_orders
        .iter()
        .filter(|order| order.side == side)
        .min_by_key(|order| resting_order_priority(order.status))
        .map(|order| order.quantity)
}

fn resting_order_priority(status: ActorOrderStatus) -> u8 {
    match status {
        ActorOrderStatus::PendingSubmit
        | ActorOrderStatus::PendingModify
        | ActorOrderStatus::Live
        | ActorOrderStatus::PartiallyFilled => 0,
        ActorOrderStatus::PendingCancel => 1,
        ActorOrderStatus::Filled
        | ActorOrderStatus::Canceled
        | ActorOrderStatus::Rejected
        | ActorOrderStatus::Expired => 2,
    }
}

fn drawdown_params_from_config(config: &PnlMonitorParams) -> DrawdownParams {
    DrawdownParams::new(
        config.drawdown_reduce.unwrap_or(0.0),
        config.drawdown_shutdown.unwrap_or(0.0),
    )
    .with_pnl_valuation_resume_delay_seconds(
        config
            .pnl_valuation_resume_delay_seconds
            .unwrap_or(DEFAULT_PNL_VALUATION_RESUME_DELAY_SECONDS),
    )
}

fn build_actor_slot(
    config: &ActorConfig,
    index: usize,
    signal_ids: &BTreeSet<SignalId>,
    options: &RuntimeBuildOptions,
) -> Result<ActorSlot, StrategyBuildError> {
    let owner = actor_owner(config, index);
    let actor_id = required_actor_id(config, index)?;
    let actor_type = required_actor_type(config, index)?;
    let valuation = required_valuation(config, index)?;
    if !signal_ids.contains(&valuation) {
        return Err(StrategyBuildError::UnknownValuationSignal { owner, valuation });
    }
    let instrument = required_instrument(config, index)?;
    let params = actor_params(config, actor_id, instrument.clone(), index)?;
    let tick_size = options.tick_size_for(&instrument)?;

    let actor: Box<dyn Actor> = match actor_type.as_str() {
        "Quoter" => {
            let owner = actor_owner(config, index);
            Box::new(algo_mm_actors::Quoter::with_price_change_mode(
                params,
                required_numeric_param(&config.params, &owner, "prop_maintain")?,
                optional_quoter_price_change_mode(&config.params, &owner)?,
            ))
        }
        "Aggressor" => Box::new(algo_mm_actors::Aggressor::new(params)),
        _ => {
            return Err(StrategyBuildError::UnknownActorType { owner, actor_type });
        }
    };

    Ok(ActorSlot::new(actor, valuation, instrument, tick_size).with_actor_type(actor_type))
}

fn actor_params(
    config: &ActorConfig,
    actor_id: ActorId,
    instrument: InstrumentId,
    index: usize,
) -> Result<algo_mm_actors::ActorParams, StrategyBuildError> {
    let owner = actor_owner(config, index);
    Ok(algo_mm_actors::ActorParams::new(
        actor_id,
        instrument,
        required_numeric_param(&config.params, &owner, "quantity")?,
        required_numeric_param(&config.params, &owner, "max_position")?,
        required_numeric_param(&config.params, &owner, "baseline_edge_bps")?,
        required_numeric_param(&config.params, &owner, "prop_skew_entry")?,
        required_numeric_param(&config.params, &owner, "prop_skew_exit")?,
    ))
}

fn actor_owner(config: &ActorConfig, index: usize) -> String {
    config
        .id
        .as_ref()
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("actors[{index}]"))
}

fn required_actor_id(config: &ActorConfig, index: usize) -> Result<ActorId, StrategyBuildError> {
    config
        .id
        .clone()
        .ok_or_else(|| StrategyBuildError::MissingField {
            owner: format!("actors[{index}]"),
            field: "id",
        })
}

fn required_actor_type(config: &ActorConfig, index: usize) -> Result<String, StrategyBuildError> {
    config
        .actor_type
        .clone()
        .ok_or_else(|| StrategyBuildError::MissingField {
            owner: actor_owner(config, index),
            field: "type",
        })
}

fn required_valuation(config: &ActorConfig, index: usize) -> Result<SignalId, StrategyBuildError> {
    config
        .valuation
        .clone()
        .ok_or_else(|| StrategyBuildError::MissingField {
            owner: actor_owner(config, index),
            field: "valuation",
        })
}

fn required_instrument(
    config: &ActorConfig,
    index: usize,
) -> Result<InstrumentId, StrategyBuildError> {
    config
        .instrument
        .clone()
        .ok_or_else(|| StrategyBuildError::MissingField {
            owner: actor_owner(config, index),
            field: "instrument",
        })
}

fn required_numeric_param(
    params: &Map<String, Value>,
    owner: &str,
    field: &'static str,
) -> Result<f64, StrategyBuildError> {
    let value = params
        .get(field)
        .ok_or_else(|| StrategyBuildError::MissingField {
            owner: owner.to_owned(),
            field,
        })?
        .as_f64()
        .ok_or_else(|| StrategyBuildError::InvalidNumericField {
            owner: owner.to_owned(),
            field,
        })?;

    if !value.is_finite() {
        return Err(StrategyBuildError::InvalidNumericField {
            owner: owner.to_owned(),
            field,
        });
    }

    Ok(value)
}

fn optional_quoter_price_change_mode(
    params: &Map<String, Value>,
    owner: &str,
) -> Result<QuoterPriceChangeMode, StrategyBuildError> {
    let Some(value) = params.get("price_change_mode") else {
        return Ok(QuoterPriceChangeMode::CancelAndSubmit);
    };
    let Some(value) = value.as_str() else {
        return Err(StrategyBuildError::InvalidField {
            owner: owner.to_owned(),
            field: "price_change_mode",
            message: "must be a string".to_owned(),
        });
    };

    match value {
        "cancel_then_submit" => Ok(QuoterPriceChangeMode::CancelThenSubmit),
        "cancel_and_submit" => Ok(QuoterPriceChangeMode::CancelAndSubmit),
        "modify" => Ok(QuoterPriceChangeMode::Modify),
        _ => Err(StrategyBuildError::InvalidField {
            owner: owner.to_owned(),
            field: "price_change_mode",
            message: "must be one of cancel_then_submit, cancel_and_submit, modify".to_owned(),
        }),
    }
}

fn side_reduces_position(side: Side, position: f64) -> bool {
    match side {
        Side::Buy => position < 0.0,
        Side::Sell => position > 0.0,
    }
}
