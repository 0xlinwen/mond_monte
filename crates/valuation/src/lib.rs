//! Runtime support for signal dependency graphs.
//!
//! Signals can subscribe to feed-level book/trade updates and can also depend
//! on other signals. The runtime invokes callbacks in topological order so
//! downstream signals observe upstream changes in the same packet.
//!
//! An impulse is a signal whose value is meaningful only within the market data
//! packet that produced it. Impulse signals typically set a non-zero value from
//! a feed callback, allow downstream readers to observe it, then subscribe to
//! `on_end_of_packet` and reset themselves before the next packet.

use algo_mm_config::SignalConfig;
use algo_mm_core::{InstrumentId, SignalId};
use algo_mm_feed::{Feed, FeedBookUpdate, FeedSubscriptions, FeedTradeUpdate};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

mod signals;

use signals::{
    build_blockchain_attr_signal, build_book_field_signal, build_cond_signal,
    build_constant_signal, build_ema_signal, build_expression_signal,
    build_linear_combination_signal, build_market_data_counter_signal, build_midpoint_signal,
    build_price_for_notional_signal, build_price_for_size_signal, build_trade_attr_impulse_signal,
};

#[derive(Clone, Debug, PartialEq)]
pub enum SignalValue {
    Number(f64),
    Integer(i128),
    Text(String),
}

impl SignalValue {
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Number(value) => Some(*value),
            Self::Integer(value) => Some(*value as f64),
            Self::Text(_) => None,
        }
    }
}

impl Default for SignalValue {
    fn default() -> Self {
        Self::Number(0.0)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SignalUpdate {
    pub value_changed: bool,
    pub validity_changed: bool,
}

impl SignalUpdate {
    pub fn none() -> Self {
        Self::default()
    }

    pub fn combine(&mut self, other: Self) {
        self.value_changed |= other.value_changed;
        self.validity_changed |= other.validity_changed;
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SignalSnapshot {
    pub value: SignalValue,
    pub is_valid: bool,
}

#[derive(Clone, Debug)]
pub struct SignalContext {
    snapshots: BTreeMap<SignalId, SignalSnapshot>,
}

impl SignalContext {
    fn new(snapshots: BTreeMap<SignalId, SignalSnapshot>) -> Self {
        Self { snapshots }
    }

    pub fn snapshot(&self, id: &SignalId) -> Option<&SignalSnapshot> {
        self.snapshots.get(id)
    }

    pub fn number(&self, id: &SignalId) -> Option<f64> {
        self.snapshot(id)
            .and_then(|snapshot| snapshot.value.as_f64())
    }

    pub fn is_valid(&self, id: &SignalId) -> bool {
        self.snapshot(id)
            .map(|snapshot| snapshot.is_valid)
            .unwrap_or(false)
    }
}

pub trait Signal {
    fn id(&self) -> &SignalId;
    fn dependencies(&self) -> &[SignalId];

    fn book_update_subscriptions(&self) -> &[InstrumentId] {
        &[]
    }

    fn trade_update_subscriptions(&self) -> &[InstrumentId] {
        &[]
    }

    fn end_of_packet_subscribed(&self) -> bool {
        false
    }

    fn on_book_update(&mut self, _ctx: &SignalContext, _event: &FeedBookUpdate) -> SignalUpdate {
        SignalUpdate::none()
    }

    fn on_trade_update(&mut self, _ctx: &SignalContext, _event: &FeedTradeUpdate) -> SignalUpdate {
        SignalUpdate::none()
    }

    fn on_signal_update(&mut self, _ctx: &SignalContext) -> SignalUpdate {
        SignalUpdate::none()
    }

    fn on_signal_valid_update(&mut self, _ctx: &SignalContext) -> SignalUpdate {
        SignalUpdate::none()
    }

    fn on_end_of_packet(&mut self, _ctx: &SignalContext) -> SignalUpdate {
        SignalUpdate::none()
    }

    fn on_end_of_packet_signal_changed(&mut self, _ctx: &SignalContext) -> SignalUpdate {
        SignalUpdate::none()
    }

    fn value(&self) -> SignalValue;
    fn is_valid(&self) -> bool;
}

type SignalConstructor = fn(&SignalConfig) -> Result<Box<dyn Signal>, BuildError>;

#[derive(Default)]
pub struct SignalRegistry {
    constructors: BTreeMap<String, SignalConstructor>,
}

impl SignalRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_builtins() -> Self {
        let mut registry = Self::new();
        registry.register("Midpoint", build_midpoint_signal);
        registry.register("PriceForSize", build_price_for_size_signal);
        registry.register("PriceForNotional", build_price_for_notional_signal);
        registry.register("LinearCombination", build_linear_combination_signal);
        registry.register("Constant", build_constant_signal);
        registry.register("Cond", build_cond_signal);
        registry.register("EMA", build_ema_signal);
        registry.register("Expression", build_expression_signal);
        registry.register("BookField", build_book_field_signal);
        registry.register("BlockchainAttr", build_blockchain_attr_signal);
        registry.register("TradeAttrImpulse", build_trade_attr_impulse_signal);
        registry.register("MarketDataCounter", build_market_data_counter_signal);
        registry
    }

    pub fn register(&mut self, signal_type: impl Into<String>, constructor: SignalConstructor) {
        self.constructors.insert(signal_type.into(), constructor);
    }

    fn build(&self, config: &SignalConfig) -> Result<Box<dyn Signal>, BuildError> {
        let signal_type = required_signal_type(config)?;
        let Some(constructor) = self.constructors.get(signal_type) else {
            return Err(BuildError::UnknownSignalType(signal_type.to_owned()));
        };
        constructor(config)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SignalNotification {
    pub id: SignalId,
    pub update: SignalUpdate,
}

pub struct ValuationRuntime {
    signals: BTreeMap<SignalId, Box<dyn Signal>>,
    order: Vec<SignalId>,
    feed_subscriptions: BTreeMap<InstrumentId, FeedSubscriptions>,
}

impl fmt::Debug for ValuationRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ValuationRuntime")
            .field("order", &self.order)
            .field("feed_subscriptions", &self.feed_subscriptions)
            .finish_non_exhaustive()
    }
}

impl ValuationRuntime {
    pub fn from_configs(
        configs: &[SignalConfig],
        registry: &SignalRegistry,
    ) -> Result<Self, BuildError> {
        let mut signals = BTreeMap::new();

        for config in configs {
            let signal = registry.build(config)?;
            let id = signal.id().clone();
            if signals.insert(id.clone(), signal).is_some() {
                return Err(BuildError::DuplicateSignal(id));
            }
        }

        let dependencies = signals
            .iter()
            .map(|(id, signal)| (id.clone(), signal.dependencies().to_vec()))
            .collect::<BTreeMap<_, _>>();

        for (id, deps) in &dependencies {
            for dependency in deps {
                if !signals.contains_key(dependency) {
                    return Err(BuildError::UnknownDependency {
                        signal: id.clone(),
                        dependency: dependency.clone(),
                    });
                }
            }
        }

        let order = topological_order(&dependencies)?;
        let feed_subscriptions = Self::build_feed_subscriptions(&signals, &order);
        let mut runtime = Self {
            signals,
            order,
            feed_subscriptions,
        };
        runtime.initialize_dependency_signals();
        Ok(runtime)
    }

    pub fn signal_snapshot(&self, id: &SignalId) -> Option<SignalSnapshot> {
        self.signals.get(id).map(|signal| SignalSnapshot {
            value: signal.value(),
            is_valid: signal.is_valid(),
        })
    }

    pub fn signal_value(&self, id: &SignalId) -> Option<SignalValue> {
        self.signal_snapshot(id).map(|snapshot| snapshot.value)
    }

    pub fn is_valid(&self, id: &SignalId) -> bool {
        self.signal_snapshot(id)
            .map(|snapshot| snapshot.is_valid)
            .unwrap_or(false)
    }

    pub fn topological_order(&self) -> &[SignalId] {
        &self.order
    }

    pub fn feed_subscriptions(&self, instrument: &InstrumentId) -> FeedSubscriptions {
        self.feed_subscriptions
            .get(instrument)
            .cloned()
            .unwrap_or_default()
    }

    pub fn apply_feed_subscriptions(&self, feed: &mut Feed) {
        let subscriptions = self.feed_subscriptions(feed.instrument());
        *feed.subscriptions_mut() = subscriptions;
    }

    pub fn on_book_update(&mut self, event: &FeedBookUpdate) -> Vec<SignalNotification> {
        let subscribers = event
            .feed
            .subscriptions()
            .book_update_subscribers()
            .to_vec();
        self.process_event_for(&subscribers, |signal, ctx| {
            signal.on_book_update(ctx, event)
        })
    }

    pub fn on_trade_update(&mut self, event: &FeedTradeUpdate) -> Vec<SignalNotification> {
        let subscribers = event
            .feed
            .subscriptions()
            .trade_update_subscribers()
            .to_vec();
        self.process_event_for(&subscribers, |signal, ctx| {
            signal.on_trade_update(ctx, event)
        })
    }

    pub fn on_end_of_packet(&mut self) -> Vec<SignalNotification> {
        let mut value_dirty = BTreeSet::new();
        let mut validity_dirty = BTreeSet::new();
        let mut notifications = Vec::new();

        for id in self.order.clone() {
            let Some(signal) = self.signals.get(&id) else {
                continue;
            };
            if !signal.end_of_packet_subscribed() {
                continue;
            }

            let ctx = self.context();
            let signal = self.signals.get_mut(&id).expect("topological id exists");
            let update = signal.on_end_of_packet(&ctx);
            Self::record_update(
                &mut value_dirty,
                &mut validity_dirty,
                &mut notifications,
                id,
                update,
            );
        }

        self.process_end_of_packet_signal_changes(
            &mut value_dirty,
            &mut validity_dirty,
            &mut notifications,
        );
        notifications
    }

    fn process_event_for(
        &mut self,
        subscribers: &[SignalId],
        mut callback: impl FnMut(&mut dyn Signal, &SignalContext) -> SignalUpdate,
    ) -> Vec<SignalNotification> {
        let subscribers = subscribers.iter().cloned().collect::<BTreeSet<_>>();
        let mut value_dirty = BTreeSet::new();
        let mut validity_dirty = BTreeSet::new();
        let mut notifications = Vec::new();

        // Feed callback phase.
        for id in self.order.clone() {
            if !subscribers.contains(&id) {
                continue;
            }
            let ctx = self.context();
            let Some(signal) = self.signals.get_mut(&id) else {
                continue;
            };
            let update = callback(signal.as_mut(), &ctx);
            Self::record_update(
                &mut value_dirty,
                &mut validity_dirty,
                &mut notifications,
                id,
                update,
            );
        }

        self.process_signal_dependency_changes(
            &mut value_dirty,
            &mut validity_dirty,
            &mut notifications,
        );

        notifications
    }

    fn initialize_dependency_signals(&mut self) {
        let mut value_dirty = self
            .order
            .iter()
            .filter(|id| {
                self.signals
                    .get(*id)
                    .map(|signal| signal.is_valid())
                    .unwrap_or(false)
            })
            .cloned()
            .collect::<BTreeSet<_>>();
        let mut validity_dirty = value_dirty.clone();
        let mut notifications = Vec::new();

        self.process_signal_dependency_changes(
            &mut value_dirty,
            &mut validity_dirty,
            &mut notifications,
        );
    }

    fn process_signal_dependency_changes(
        &mut self,
        value_dirty: &mut BTreeSet<SignalId>,
        validity_dirty: &mut BTreeSet<SignalId>,
        notifications: &mut Vec<SignalNotification>,
    ) {
        // Signal dependency phase. For each node, value callbacks run before
        // validity callbacks, and any mutation marks that node dirty immediately
        // for downstream nodes later in this same topological walk.
        for id in self.order.clone() {
            let dependencies = self
                .signals
                .get(&id)
                .expect("topological id exists")
                .dependencies()
                .to_vec();
            let dependency_value_changed = dependencies
                .iter()
                .any(|dependency| value_dirty.contains(dependency));
            let dependency_validity_changed = dependencies
                .iter()
                .any(|dependency| validity_dirty.contains(dependency));

            if !dependency_value_changed && !dependency_validity_changed {
                continue;
            }

            if dependency_value_changed {
                let ctx = self.context();
                let signal = self.signals.get_mut(&id).expect("topological id exists");
                let update = signal.on_signal_update(&ctx);
                Self::record_update(
                    value_dirty,
                    validity_dirty,
                    notifications,
                    id.clone(),
                    update,
                );
            }

            if dependency_validity_changed {
                let ctx = self.context();
                let signal = self.signals.get_mut(&id).expect("topological id exists");
                let update = signal.on_signal_valid_update(&ctx);
                Self::record_update(value_dirty, validity_dirty, notifications, id, update);
            }
        }
    }

    fn process_end_of_packet_signal_changes(
        &mut self,
        value_dirty: &mut BTreeSet<SignalId>,
        validity_dirty: &mut BTreeSet<SignalId>,
        notifications: &mut Vec<SignalNotification>,
    ) {
        for id in self.order.clone() {
            let dependencies = self
                .signals
                .get(&id)
                .expect("topological id exists")
                .dependencies()
                .to_vec();
            let dependency_changed = dependencies
                .iter()
                .any(|dependency| value_dirty.contains(dependency))
                || dependencies
                    .iter()
                    .any(|dependency| validity_dirty.contains(dependency));

            if !dependency_changed {
                continue;
            }

            let ctx = self.context();
            let signal = self.signals.get_mut(&id).expect("topological id exists");
            let update = signal.on_end_of_packet_signal_changed(&ctx);
            Self::record_update(value_dirty, validity_dirty, notifications, id, update);
        }
    }

    fn build_feed_subscriptions(
        signals: &BTreeMap<SignalId, Box<dyn Signal>>,
        order: &[SignalId],
    ) -> BTreeMap<InstrumentId, FeedSubscriptions> {
        let mut subscriptions = BTreeMap::new();
        for id in order {
            let signal = signals.get(id).expect("topological id exists");
            for instrument in signal.book_update_subscriptions() {
                subscriptions
                    .entry(instrument.clone())
                    .or_insert_with(FeedSubscriptions::new)
                    .subscribe_book_updates(id.clone());
            }
            for instrument in signal.trade_update_subscriptions() {
                subscriptions
                    .entry(instrument.clone())
                    .or_insert_with(FeedSubscriptions::new)
                    .subscribe_trade_updates(id.clone());
            }
        }
        subscriptions
    }

    fn record_update(
        value_dirty: &mut BTreeSet<SignalId>,
        validity_dirty: &mut BTreeSet<SignalId>,
        notifications: &mut Vec<SignalNotification>,
        id: SignalId,
        update: SignalUpdate,
    ) {
        if update.value_changed {
            value_dirty.insert(id.clone());
        }
        if update.validity_changed {
            validity_dirty.insert(id.clone());
        }
        if update.value_changed || update.validity_changed {
            notifications.push(SignalNotification { id, update });
        }
    }

    fn context(&self) -> SignalContext {
        let snapshots = self
            .signals
            .iter()
            .map(|(id, signal)| {
                (
                    id.clone(),
                    SignalSnapshot {
                        value: signal.value(),
                        is_valid: signal.is_valid(),
                    },
                )
            })
            .collect();
        SignalContext::new(snapshots)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum BuildError {
    MissingField {
        signal: Option<SignalId>,
        field: String,
    },
    InvalidField {
        signal: Option<SignalId>,
        field: String,
        message: String,
    },
    UnknownSignalType(String),
    DuplicateSignal(SignalId),
    UnknownDependency {
        signal: SignalId,
        dependency: SignalId,
    },
    DependencyCycle(Vec<SignalId>),
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingField { signal, field } => {
                write!(f, "{} missing field {field}", display_signal(signal))
            }
            Self::InvalidField {
                signal,
                field,
                message,
            } => {
                write!(
                    f,
                    "{} invalid field {field}: {message}",
                    display_signal(signal)
                )
            }
            Self::UnknownSignalType(signal_type) => {
                write!(f, "unknown signal type {signal_type}")
            }
            Self::DuplicateSignal(id) => write!(f, "duplicate signal {id}"),
            Self::UnknownDependency { signal, dependency } => {
                write!(f, "signal {signal} depends on unknown signal {dependency}")
            }
            Self::DependencyCycle(cycle) => {
                let cycle = cycle
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(" -> ");
                write!(f, "signal dependency cycle detected: {cycle}")
            }
        }
    }
}

impl std::error::Error for BuildError {}

pub(crate) trait MutableSignalState {
    fn value_mut(&mut self) -> &mut SignalValue;
    fn valid_mut(&mut self) -> &mut bool;

    fn set_number_and_validity(&mut self, next: Option<f64>) -> SignalUpdate {
        self.set_value_and_validity(next.map(SignalValue::Number))
    }

    fn set_value_and_validity(&mut self, next: Option<SignalValue>) -> SignalUpdate {
        let old_value = self.value_mut().clone();
        let old_validity = *self.valid_mut();
        let (new_value, new_validity) = match next {
            Some(value) => (value, true),
            None => (old_value.clone(), false),
        };

        *self.value_mut() = new_value.clone();
        *self.valid_mut() = new_validity;

        SignalUpdate {
            value_changed: old_value != new_value,
            validity_changed: old_validity != new_validity,
        }
    }
}

pub(crate) fn required_id(config: &SignalConfig) -> Result<SignalId, BuildError> {
    config.id.clone().ok_or_else(|| BuildError::MissingField {
        signal: None,
        field: "id".to_owned(),
    })
}

fn required_signal_type(config: &SignalConfig) -> Result<&str, BuildError> {
    config
        .signal_type
        .as_deref()
        .ok_or_else(|| BuildError::MissingField {
            signal: config.id.clone(),
            field: "type".to_owned(),
        })
}

pub(crate) fn required_string_param(
    config: &SignalConfig,
    field: &str,
) -> Result<String, BuildError> {
    match config.params.get(field) {
        Some(Value::String(value)) => Ok(value.clone()),
        Some(_) => Err(BuildError::InvalidField {
            signal: config.id.clone(),
            field: field.to_owned(),
            message: "must be a string".to_owned(),
        }),
        None => Err(BuildError::MissingField {
            signal: config.id.clone(),
            field: field.to_owned(),
        }),
    }
}

pub(crate) fn required_f64_param(config: &SignalConfig, field: &str) -> Result<f64, BuildError> {
    match config.params.get(field).and_then(Value::as_f64) {
        Some(value) => Ok(value),
        None if config.params.contains_key(field) => Err(BuildError::InvalidField {
            signal: config.id.clone(),
            field: field.to_owned(),
            message: "must be a number".to_owned(),
        }),
        None => Err(BuildError::MissingField {
            signal: config.id.clone(),
            field: field.to_owned(),
        }),
    }
}

pub(crate) fn optional_bool_param(
    config: &SignalConfig,
    field: &str,
    default: bool,
) -> Result<bool, BuildError> {
    match config.params.get(field).and_then(Value::as_bool) {
        Some(value) => Ok(value),
        None if config.params.contains_key(field) => Err(BuildError::InvalidField {
            signal: config.id.clone(),
            field: field.to_owned(),
            message: "must be a boolean".to_owned(),
        }),
        None => Ok(default),
    }
}

pub(crate) fn required_usize_param(
    config: &SignalConfig,
    field: &str,
) -> Result<usize, BuildError> {
    match config.params.get(field).and_then(Value::as_u64) {
        Some(value) => usize::try_from(value).map_err(|_| BuildError::InvalidField {
            signal: config.id.clone(),
            field: field.to_owned(),
            message: "must fit in usize".to_owned(),
        }),
        None if config.params.contains_key(field) => Err(BuildError::InvalidField {
            signal: config.id.clone(),
            field: field.to_owned(),
            message: "must be a non-negative integer".to_owned(),
        }),
        None => Err(BuildError::MissingField {
            signal: config.id.clone(),
            field: field.to_owned(),
        }),
    }
}

pub(crate) fn required_f64_array_param(
    config: &SignalConfig,
    field: &str,
) -> Result<Vec<f64>, BuildError> {
    let Some(Value::Array(values)) = config.params.get(field) else {
        return if config.params.contains_key(field) {
            Err(BuildError::InvalidField {
                signal: config.id.clone(),
                field: field.to_owned(),
                message: "must be an array".to_owned(),
            })
        } else {
            Err(BuildError::MissingField {
                signal: config.id.clone(),
                field: field.to_owned(),
            })
        };
    };

    values
        .iter()
        .map(|value| {
            value.as_f64().ok_or_else(|| BuildError::InvalidField {
                signal: config.id.clone(),
                field: field.to_owned(),
                message: "array values must be numbers".to_owned(),
            })
        })
        .collect()
}

pub(crate) fn required_signal_id_array_param(
    config: &SignalConfig,
    field: &str,
) -> Result<Vec<SignalId>, BuildError> {
    let Some(Value::Array(values)) = config.params.get(field) else {
        return if config.params.contains_key(field) {
            Err(BuildError::InvalidField {
                signal: config.id.clone(),
                field: field.to_owned(),
                message: "must be an array".to_owned(),
            })
        } else {
            Err(BuildError::MissingField {
                signal: config.id.clone(),
                field: field.to_owned(),
            })
        };
    };

    values
        .iter()
        .map(|value| match value {
            Value::String(value) => Ok(SignalId::from(value.as_str())),
            _ => Err(BuildError::InvalidField {
                signal: config.id.clone(),
                field: field.to_owned(),
                message: "array values must be signal id strings".to_owned(),
            }),
        })
        .collect()
}

pub(crate) fn required_signal_id_param(
    config: &SignalConfig,
    field: &str,
) -> Result<SignalId, BuildError> {
    match config.params.get(field) {
        Some(Value::String(value)) => Ok(SignalId::from(value.as_str())),
        Some(_) => Err(BuildError::InvalidField {
            signal: config.id.clone(),
            field: field.to_owned(),
            message: "must be a signal id string".to_owned(),
        }),
        None => Err(BuildError::MissingField {
            signal: config.id.clone(),
            field: field.to_owned(),
        }),
    }
}

fn topological_order(
    dependencies: &BTreeMap<SignalId, Vec<SignalId>>,
) -> Result<Vec<SignalId>, BuildError> {
    let mut states = BTreeMap::new();
    let mut stack = Vec::new();
    let mut order = Vec::new();

    for id in dependencies.keys() {
        visit(id, dependencies, &mut states, &mut stack, &mut order)?;
    }

    Ok(order)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VisitState {
    Visiting,
    Visited,
}

fn visit(
    id: &SignalId,
    dependencies: &BTreeMap<SignalId, Vec<SignalId>>,
    states: &mut BTreeMap<SignalId, VisitState>,
    stack: &mut Vec<SignalId>,
    order: &mut Vec<SignalId>,
) -> Result<(), BuildError> {
    match states.get(id) {
        Some(VisitState::Visited) => return Ok(()),
        Some(VisitState::Visiting) => {
            let start = stack
                .iter()
                .position(|stacked_id| stacked_id == id)
                .unwrap_or(0);
            let mut cycle = stack[start..].to_vec();
            cycle.push(id.clone());
            return Err(BuildError::DependencyCycle(cycle));
        }
        None => {}
    }

    states.insert(id.clone(), VisitState::Visiting);
    stack.push(id.clone());

    if let Some(deps) = dependencies.get(id) {
        for dependency in deps {
            visit(dependency, dependencies, states, stack, order)?;
        }
    }

    stack.pop();
    states.insert(id.clone(), VisitState::Visited);
    order.push(id.clone());
    Ok(())
}

fn display_signal(signal: &Option<SignalId>) -> String {
    signal
        .as_ref()
        .map(|id| format!("signal {id}"))
        .unwrap_or_else(|| "signal".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use algo_mm_core::Side;
    use algo_mm_feed::{
        BlockchainAttrs, BookUpdate, Feed, FeedBookLevel, FeedBookUpdate, FeedTradeUpdate,
        TradeUpdate,
    };

    #[test]
    fn builds_runtime_in_topological_order() {
        let runtime = sample_runtime();

        assert_eq!(
            runtime.topological_order(),
            &[
                SignalId::from("Midpoint:a"),
                SignalId::from("Midpoint:b"),
                SignalId::from("LinearCombination:fair"),
            ]
        );
    }

    #[test]
    fn builds_feed_local_book_subscriptions() {
        let mut runtime = sample_runtime();

        assert_eq!(
            runtime
                .feed_subscriptions(&InstrumentId::from("EX.A"))
                .book_update_subscribers(),
            &[SignalId::from("Midpoint:a")]
        );
        assert_eq!(
            runtime
                .feed_subscriptions(&InstrumentId::from("EX.B"))
                .book_update_subscribers(),
            &[SignalId::from("Midpoint:b")]
        );

        let unsubscribed_feed = Feed::from_levels(
            "EX.A",
            vec![FeedBookLevel::aggregate(10.0, 1.0)],
            vec![FeedBookLevel::aggregate(12.0, 1.0)],
        );
        let updates = runtime.on_book_update(&FeedBookUpdate::new(
            unsubscribed_feed,
            BookUpdate::new(1, Side::Buy, 0.0, 0.0, 0.0),
        ));

        assert!(updates.is_empty());
        assert!(!runtime.is_valid(&SignalId::from("Midpoint:a")));
    }

    #[test]
    fn propagates_value_and_validity_updates_to_dependent_signals() {
        let mut runtime = sample_runtime();

        let first = apply_book(&mut runtime, "EX.A", 10.0, 12.0);
        assert_notification(&first, "Midpoint:a", true, true);
        assert!(!runtime.is_valid(&SignalId::from("LinearCombination:fair")));

        let second = apply_book(&mut runtime, "EX.B", 100.0, 104.0);
        assert_notification(&second, "Midpoint:b", true, true);
        assert_notification(&second, "LinearCombination:fair", true, true);
        assert_eq!(
            runtime.signal_value(&SignalId::from("LinearCombination:fair")),
            Some(SignalValue::Number(56.5))
        );
        assert!(runtime.is_valid(&SignalId::from("LinearCombination:fair")));
    }

    #[test]
    fn propagates_validity_changes_without_value_changes() {
        let mut runtime = sample_runtime();
        apply_book(&mut runtime, "EX.A", 10.0, 12.0);
        apply_book(&mut runtime, "EX.B", 100.0, 104.0);

        let updates = apply_book_from_levels(&mut runtime, "EX.A", vec![(10.0, 1.0)], vec![]);

        assert_notification(&updates, "Midpoint:a", false, true);
        assert_notification(&updates, "LinearCombination:fair", false, true);
        assert!(!runtime.is_valid(&SignalId::from("LinearCombination:fair")));
        assert_eq!(
            runtime.signal_value(&SignalId::from("LinearCombination:fair")),
            Some(SignalValue::Number(56.5))
        );
    }

    #[test]
    fn linear_combination_is_invalid_when_any_constituent_is_invalid() {
        let mut runtime = sample_runtime();
        apply_book(&mut runtime, "EX.A", 10.0, 12.0);
        apply_book(&mut runtime, "EX.B", 100.0, 104.0);
        assert!(runtime.is_valid(&SignalId::from("LinearCombination:fair")));

        let updates = apply_book_from_levels(&mut runtime, "EX.B", vec![(100.0, 1.0)], vec![]);

        assert!(runtime.is_valid(&SignalId::from("Midpoint:a")));
        assert!(!runtime.is_valid(&SignalId::from("Midpoint:b")));
        assert!(!runtime.is_valid(&SignalId::from("LinearCombination:fair")));
        assert_notification(&updates, "Midpoint:b", false, true);
        assert_notification(&updates, "LinearCombination:fair", false, true);
    }

    #[test]
    fn propagates_value_changes_when_validity_is_unchanged() {
        let mut runtime = sample_runtime();
        apply_book(&mut runtime, "EX.A", 10.0, 12.0);
        apply_book(&mut runtime, "EX.B", 100.0, 104.0);

        let updates = apply_book(&mut runtime, "EX.A", 12.0, 14.0);

        assert_notification(&updates, "Midpoint:a", true, false);
        assert_notification(&updates, "LinearCombination:fair", true, false);
        assert_eq!(
            runtime.signal_value(&SignalId::from("LinearCombination:fair")),
            Some(SignalValue::Number(57.5))
        );
    }

    #[test]
    fn ema_updates_when_clock_is_nonzero() {
        let configs = [
            signal_config(
                "Midpoint:a",
                "Midpoint",
                vec![("instrument", Value::String("EX.A".to_owned()))],
            ),
            signal_config(
                "Constant:clock",
                "Constant",
                vec![("value", Value::from(1.0))],
            ),
            signal_config(
                "Constant:length",
                "Constant",
                vec![("value", Value::from(3.0))],
            ),
            signal_config(
                "EMA:a",
                "EMA",
                vec![
                    ("input", Value::String("Midpoint:a".to_owned())),
                    ("clock", Value::String("Constant:clock".to_owned())),
                    ("length", Value::String("Constant:length".to_owned())),
                ],
            ),
        ];
        let mut runtime =
            ValuationRuntime::from_configs(&configs, &SignalRegistry::with_builtins()).unwrap();

        apply_book(&mut runtime, "EX.A", 10.0, 12.0);
        assert_eq!(
            runtime.signal_value(&SignalId::from("EMA:a")),
            Some(SignalValue::Number(11.0))
        );
        assert!(runtime.is_valid(&SignalId::from("EMA:a")));

        apply_book(&mut runtime, "EX.A", 14.0, 16.0);
        assert_eq!(
            runtime.signal_value(&SignalId::from("EMA:a")),
            Some(SignalValue::Number(13.0))
        );
    }

    #[test]
    fn ema_clamps_length_to_two() {
        let configs = [
            signal_config(
                "Midpoint:a",
                "Midpoint",
                vec![("instrument", Value::String("EX.A".to_owned()))],
            ),
            signal_config(
                "Constant:clock",
                "Constant",
                vec![("value", Value::from(1.0))],
            ),
            signal_config(
                "Constant:length",
                "Constant",
                vec![("value", Value::from(1.0))],
            ),
            signal_config(
                "EMA:a",
                "EMA",
                vec![
                    ("input", Value::String("Midpoint:a".to_owned())),
                    ("clock", Value::String("Constant:clock".to_owned())),
                    ("length", Value::String("Constant:length".to_owned())),
                ],
            ),
        ];
        let mut runtime =
            ValuationRuntime::from_configs(&configs, &SignalRegistry::with_builtins()).unwrap();

        apply_book(&mut runtime, "EX.A", 10.0, 12.0);
        apply_book(&mut runtime, "EX.A", 14.0, 16.0);

        let Some(SignalValue::Number(value)) = runtime.signal_value(&SignalId::from("EMA:a"))
        else {
            panic!("EMA should have a numeric value");
        };
        assert!((value - 13.666_666_666_666_666).abs() < 1e-12);
    }

    #[test]
    fn ema_does_not_update_when_clock_is_zero() {
        let configs = [
            signal_config(
                "Midpoint:a",
                "Midpoint",
                vec![("instrument", Value::String("EX.A".to_owned()))],
            ),
            signal_config(
                "Constant:clock",
                "Constant",
                vec![("value", Value::from(0.0))],
            ),
            signal_config(
                "Constant:length",
                "Constant",
                vec![("value", Value::from(3.0))],
            ),
            signal_config(
                "EMA:a",
                "EMA",
                vec![
                    ("input", Value::String("Midpoint:a".to_owned())),
                    ("clock", Value::String("Constant:clock".to_owned())),
                    ("length", Value::String("Constant:length".to_owned())),
                ],
            ),
        ];
        let mut runtime =
            ValuationRuntime::from_configs(&configs, &SignalRegistry::with_builtins()).unwrap();

        apply_book(&mut runtime, "EX.A", 10.0, 12.0);

        assert!(!runtime.is_valid(&SignalId::from("EMA:a")));
    }

    #[test]
    fn value_dirty_bits_set_during_signal_update_trigger_downstream_signals() {
        let configs = [
            signal_config(
                "Midpoint:a",
                "Midpoint",
                vec![("instrument", Value::String("EX.A".to_owned()))],
            ),
            signal_config(
                "LinearCombination:intermediate",
                "LinearCombination",
                vec![
                    ("weights", Value::Array(vec![Value::from(1.0)])),
                    (
                        "signals",
                        Value::Array(vec![Value::String("Midpoint:a".to_owned())]),
                    ),
                ],
            ),
            signal_config(
                "LinearCombination:downstream",
                "LinearCombination",
                vec![
                    ("weights", Value::Array(vec![Value::from(1.0)])),
                    (
                        "signals",
                        Value::Array(vec![Value::String(
                            "LinearCombination:intermediate".to_owned(),
                        )]),
                    ),
                ],
            ),
        ];
        let mut runtime =
            ValuationRuntime::from_configs(&configs, &SignalRegistry::with_builtins()).unwrap();

        let updates = apply_book(&mut runtime, "EX.A", 10.0, 12.0);

        assert_notification(&updates, "Midpoint:a", true, true);
        assert_notification(&updates, "LinearCombination:intermediate", true, true);
        assert_notification(&updates, "LinearCombination:downstream", true, true);
        assert_eq!(
            runtime.signal_value(&SignalId::from("LinearCombination:downstream")),
            Some(SignalValue::Number(11.0))
        );
    }

    #[test]
    fn constant_is_always_valid() {
        let runtime = ValuationRuntime::from_configs(
            &[signal_config(
                "Constant:answer",
                "Constant",
                vec![("value", Value::from(42.5))],
            )],
            &SignalRegistry::with_builtins(),
        )
        .unwrap();

        assert!(runtime.is_valid(&SignalId::from("Constant:answer")));
        assert_eq!(
            runtime.signal_value(&SignalId::from("Constant:answer")),
            Some(SignalValue::Number(42.5))
        );
    }

    #[test]
    fn cond_selects_branch_from_nonzero_condition() {
        let mut runtime = ValuationRuntime::from_configs(
            &[
                signal_config(
                    "TradeAttrImpulse:signed_quantity",
                    "TradeAttrImpulse",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("attr", Value::String("signed_quantity".to_owned())),
                    ],
                ),
                signal_config(
                    "Constant:true",
                    "Constant",
                    vec![("value", Value::from(1.0))],
                ),
                signal_config(
                    "Constant:false",
                    "Constant",
                    vec![("value", Value::from(0.0))],
                ),
                signal_config(
                    "Cond:is_trade",
                    "Cond",
                    vec![
                        (
                            "condition",
                            Value::String("TradeAttrImpulse:signed_quantity".to_owned()),
                        ),
                        ("signal_if_true", Value::String("Constant:true".to_owned())),
                        (
                            "signal_if_false",
                            Value::String("Constant:false".to_owned()),
                        ),
                    ],
                ),
            ],
            &SignalRegistry::with_builtins(),
        )
        .unwrap();

        assert!(runtime.is_valid(&SignalId::from("Cond:is_trade")));
        assert_eq!(
            runtime.signal_value(&SignalId::from("Cond:is_trade")),
            Some(SignalValue::Number(0.0))
        );

        let mut feed = Feed::new("EX.A");
        runtime.apply_feed_subscriptions(&mut feed);
        let updates = runtime.on_trade_update(&FeedTradeUpdate::new(
            feed,
            TradeUpdate::new(1, Side::Buy, 10.25, 7.5),
        ));

        assert_notification(&updates, "Cond:is_trade", true, false);
        assert_eq!(
            runtime.signal_value(&SignalId::from("Cond:is_trade")),
            Some(SignalValue::Number(1.0))
        );

        let updates = runtime.on_end_of_packet();

        assert_notification(&updates, "Cond:is_trade", true, false);
        assert_eq!(
            runtime.signal_value(&SignalId::from("Cond:is_trade")),
            Some(SignalValue::Number(0.0))
        );
    }

    #[test]
    fn expression_evaluates_arithmetic_functions_and_comparisons() {
        let runtime = ValuationRuntime::from_configs(
            &[
                signal_config("Constant:a", "Constant", vec![("value", Value::from(2.0))]),
                signal_config("Constant:b", "Constant", vec![("value", Value::from(3.0))]),
                signal_config("Constant:c", "Constant", vec![("value", Value::from(-4.0))]),
                signal_config(
                    "Expression:math",
                    "Expression",
                    vec![
                        (
                            "expression",
                            Value::String("min(s0 + s1 * 2, max(s2, -1), exp(0))".to_owned()),
                        ),
                        (
                            "signals",
                            Value::Array(vec![
                                Value::String("Constant:a".to_owned()),
                                Value::String("Constant:b".to_owned()),
                                Value::String("Constant:c".to_owned()),
                            ]),
                        ),
                    ],
                ),
                signal_config(
                    "Expression:compare",
                    "Expression",
                    vec![
                        (
                            "expression",
                            Value::String(
                                "!(s0 == 0) + (s1 >= 3) + (s0 != s1) + (s0 != 2) + -s2".to_owned(),
                            ),
                        ),
                        (
                            "signals",
                            Value::Array(vec![
                                Value::String("Constant:a".to_owned()),
                                Value::String("Constant:b".to_owned()),
                                Value::String("Constant:c".to_owned()),
                            ]),
                        ),
                    ],
                ),
            ],
            &SignalRegistry::with_builtins(),
        )
        .unwrap();

        assert!(runtime.is_valid(&SignalId::from("Expression:math")));
        assert_eq!(
            runtime.signal_value(&SignalId::from("Expression:math")),
            Some(SignalValue::Number(-1.0))
        );
        assert!(runtime.is_valid(&SignalId::from("Expression:compare")));
        assert_eq!(
            runtime.signal_value(&SignalId::from("Expression:compare")),
            Some(SignalValue::Number(7.0))
        );
    }

    #[test]
    fn expression_updates_with_trade_attr_impulse_and_resets_at_end_of_packet() {
        let mut runtime = ValuationRuntime::from_configs(
            &[
                signal_config(
                    "TradeAttrImpulse:signed_quantity",
                    "TradeAttrImpulse",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("attr", Value::String("signed_quantity".to_owned())),
                    ],
                ),
                signal_config(
                    "Expression:is_trade",
                    "Expression",
                    vec![
                        ("expression", Value::String("!(s0 == 0)".to_owned())),
                        (
                            "signals",
                            Value::Array(vec![Value::String(
                                "TradeAttrImpulse:signed_quantity".to_owned(),
                            )]),
                        ),
                    ],
                ),
            ],
            &SignalRegistry::with_builtins(),
        )
        .unwrap();

        assert!(runtime.is_valid(&SignalId::from("Expression:is_trade")));
        assert_eq!(
            runtime.signal_value(&SignalId::from("Expression:is_trade")),
            Some(SignalValue::Number(0.0))
        );

        let mut feed = Feed::new("EX.A");
        runtime.apply_feed_subscriptions(&mut feed);
        let updates = runtime.on_trade_update(&FeedTradeUpdate::new(
            feed,
            TradeUpdate::new(1, Side::Buy, 10.25, 7.5),
        ));

        assert_notification(&updates, "Expression:is_trade", true, false);
        assert_eq!(
            runtime.signal_value(&SignalId::from("Expression:is_trade")),
            Some(SignalValue::Number(1.0))
        );

        let updates = runtime.on_end_of_packet();

        assert_notification(&updates, "Expression:is_trade", true, false);
        assert_eq!(
            runtime.signal_value(&SignalId::from("Expression:is_trade")),
            Some(SignalValue::Number(0.0))
        );
    }

    #[test]
    fn rejects_expression_signal_with_unknown_variable_reference() {
        let error = ValuationRuntime::from_configs(
            &[
                signal_config("Constant:a", "Constant", vec![("value", Value::from(2.0))]),
                signal_config(
                    "Expression:bad",
                    "Expression",
                    vec![
                        ("expression", Value::String("s1 + 1".to_owned())),
                        (
                            "signals",
                            Value::Array(vec![Value::String("Constant:a".to_owned())]),
                        ),
                    ],
                ),
            ],
            &SignalRegistry::with_builtins(),
        )
        .unwrap_err();

        assert_eq!(
            error,
            BuildError::InvalidField {
                signal: Some(SignalId::from("Expression:bad")),
                field: "expression".to_owned(),
                message: "references s1, but only 1 input signals were provided".to_owned(),
            }
        );
    }

    #[test]
    fn rejects_expression_signal_with_invalid_syntax() {
        let error = ValuationRuntime::from_configs(
            &[signal_config(
                "Expression:bad",
                "Expression",
                vec![
                    ("expression", Value::String("min()".to_owned())),
                    ("signals", Value::Array(Vec::new())),
                ],
            )],
            &SignalRegistry::with_builtins(),
        )
        .unwrap_err();

        assert_eq!(
            error,
            BuildError::InvalidField {
                signal: Some(SignalId::from("Expression:bad")),
                field: "expression".to_owned(),
                message: "min requires at least one argument".to_owned(),
            }
        );
    }

    #[test]
    fn signal_value_callbacks_run_before_signal_validity_callbacks() {
        let mut registry = SignalRegistry::with_builtins();
        registry.register("PhaseProbe", build_phase_probe_signal);
        let configs = [
            signal_config(
                "Midpoint:a",
                "Midpoint",
                vec![("instrument", Value::String("EX.A".to_owned()))],
            ),
            signal_config(
                "PhaseProbe:probe",
                "PhaseProbe",
                vec![(
                    "signals",
                    Value::Array(vec![Value::String("Midpoint:a".to_owned())]),
                )],
            ),
            signal_config(
                "LinearCombination:downstream",
                "LinearCombination",
                vec![
                    ("weights", Value::Array(vec![Value::from(1.0)])),
                    (
                        "signals",
                        Value::Array(vec![Value::String("PhaseProbe:probe".to_owned())]),
                    ),
                ],
            ),
        ];
        let mut runtime = ValuationRuntime::from_configs(&configs, &registry).unwrap();

        let updates = apply_book(&mut runtime, "EX.A", 10.0, 12.0);

        assert_eq!(
            notification_summary(&updates),
            vec![
                ("Midpoint:a".to_owned(), true, true),
                ("PhaseProbe:probe".to_owned(), true, true),
                ("PhaseProbe:probe".to_owned(), true, false),
                ("LinearCombination:downstream".to_owned(), true, true),
            ]
        );
        assert_eq!(
            runtime.signal_value(&SignalId::from("LinearCombination:downstream")),
            Some(SignalValue::Number(11.0))
        );
    }

    #[test]
    fn price_for_size_averages_bid_and_ask_depth_prices() {
        let mut runtime = ValuationRuntime::from_configs(
            &[signal_config(
                "PriceForSize:depth",
                "PriceForSize",
                vec![
                    ("instrument", Value::String("EX.A".to_owned())),
                    ("target_qty", Value::from(7)),
                ],
            )],
            &SignalRegistry::with_builtins(),
        )
        .unwrap();

        apply_book_from_levels(
            &mut runtime,
            "EX.A",
            vec![(9.0, 5.0), (8.0, 2.0)],
            vec![(10.0, 5.0), (11.0, 2.0)],
        );

        assert_eq!(
            runtime.signal_value(&SignalId::from("PriceForSize:depth")),
            Some(SignalValue::Number(9.5))
        );
        assert!(runtime.is_valid(&SignalId::from("PriceForSize:depth")));
    }

    #[test]
    fn price_for_size_metric_selects_bid_ask_or_mean_depth_price() {
        let mut runtime = ValuationRuntime::from_configs(
            &[
                signal_config(
                    "PriceForSize:bid",
                    "PriceForSize",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("target_qty", Value::from(7)),
                        ("metric", Value::String("bid".to_owned())),
                    ],
                ),
                signal_config(
                    "PriceForSize:ask",
                    "PriceForSize",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("target_qty", Value::from(7)),
                        ("metric", Value::String("ask".to_owned())),
                    ],
                ),
                signal_config(
                    "PriceForSize:mean",
                    "PriceForSize",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("target_qty", Value::from(7)),
                        ("metric", Value::String("mean".to_owned())),
                    ],
                ),
            ],
            &SignalRegistry::with_builtins(),
        )
        .unwrap();

        apply_book_from_levels(
            &mut runtime,
            "EX.A",
            vec![(9.0, 5.0), (8.0, 2.0)],
            vec![(10.0, 5.0), (11.0, 2.0)],
        );

        assert_eq!(
            runtime.signal_value(&SignalId::from("PriceForSize:bid")),
            Some(SignalValue::Number(8.0))
        );
        assert_eq!(
            runtime.signal_value(&SignalId::from("PriceForSize:ask")),
            Some(SignalValue::Number(11.0))
        );
        assert_eq!(
            runtime.signal_value(&SignalId::from("PriceForSize:mean")),
            Some(SignalValue::Number(9.5))
        );
    }

    #[test]
    fn price_for_size_single_side_metrics_only_require_the_selected_side() {
        let mut runtime = ValuationRuntime::from_configs(
            &[
                signal_config(
                    "PriceForSize:bid",
                    "PriceForSize",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("target_qty", Value::from(7)),
                        ("metric", Value::String("bid".to_owned())),
                    ],
                ),
                signal_config(
                    "PriceForSize:ask",
                    "PriceForSize",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("target_qty", Value::from(7)),
                        ("metric", Value::String("ask".to_owned())),
                    ],
                ),
                signal_config(
                    "PriceForSize:mean",
                    "PriceForSize",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("target_qty", Value::from(7)),
                    ],
                ),
            ],
            &SignalRegistry::with_builtins(),
        )
        .unwrap();

        apply_book_from_levels(
            &mut runtime,
            "EX.A",
            vec![(9.0, 5.0), (8.0, 2.0)],
            vec![(10.0, 1.0)],
        );

        assert!(runtime.is_valid(&SignalId::from("PriceForSize:bid")));
        assert!(!runtime.is_valid(&SignalId::from("PriceForSize:ask")));
        assert!(!runtime.is_valid(&SignalId::from("PriceForSize:mean")));
    }

    #[test]
    fn price_for_size_can_use_outermost_price_when_out_of_size_is_allowed() {
        let mut runtime = ValuationRuntime::from_configs(
            &[
                signal_config(
                    "PriceForSize:bid",
                    "PriceForSize",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("target_qty", Value::from(100)),
                        ("metric", Value::String("bid".to_owned())),
                        ("invalid_if_out_of_size", Value::Bool(false)),
                    ],
                ),
                signal_config(
                    "PriceForSize:ask",
                    "PriceForSize",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("target_qty", Value::from(100)),
                        ("metric", Value::String("ask".to_owned())),
                        ("invalid_if_out_of_size", Value::Bool(false)),
                    ],
                ),
                signal_config(
                    "PriceForSize:mean",
                    "PriceForSize",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("target_qty", Value::from(100)),
                        ("invalid_if_out_of_size", Value::Bool(false)),
                    ],
                ),
            ],
            &SignalRegistry::with_builtins(),
        )
        .unwrap();

        apply_book_from_levels(
            &mut runtime,
            "EX.A",
            vec![(9.0, 5.0), (8.0, 2.0)],
            vec![(10.0, 1.0)],
        );

        assert_eq!(
            runtime.signal_value(&SignalId::from("PriceForSize:bid")),
            Some(SignalValue::Number(8.0))
        );
        assert_eq!(
            runtime.signal_value(&SignalId::from("PriceForSize:ask")),
            Some(SignalValue::Number(10.0))
        );
        assert_eq!(
            runtime.signal_value(&SignalId::from("PriceForSize:mean")),
            Some(SignalValue::Number(9.0))
        );
        assert!(runtime.is_valid(&SignalId::from("PriceForSize:bid")));
        assert!(runtime.is_valid(&SignalId::from("PriceForSize:ask")));
        assert!(runtime.is_valid(&SignalId::from("PriceForSize:mean")));
    }

    #[test]
    fn price_for_size_rejects_unknown_metric() {
        let error = ValuationRuntime::from_configs(
            &[signal_config(
                "PriceForSize:depth",
                "PriceForSize",
                vec![
                    ("instrument", Value::String("EX.A".to_owned())),
                    ("target_qty", Value::from(7)),
                    ("metric", Value::String("mid".to_owned())),
                ],
            )],
            &SignalRegistry::with_builtins(),
        )
        .unwrap_err();

        assert_eq!(
            error,
            BuildError::InvalidField {
                signal: Some(SignalId::from("PriceForSize:depth")),
                field: "metric".to_owned(),
                message: "must be 'bid', 'ask', or 'mean'".to_owned(),
            }
        );
    }

    #[test]
    fn price_for_size_rejects_non_bool_out_of_size_param() {
        let error = ValuationRuntime::from_configs(
            &[signal_config(
                "PriceForSize:depth",
                "PriceForSize",
                vec![
                    ("instrument", Value::String("EX.A".to_owned())),
                    ("target_qty", Value::from(7)),
                    ("invalid_if_out_of_size", Value::String("false".to_owned())),
                ],
            )],
            &SignalRegistry::with_builtins(),
        )
        .unwrap_err();

        assert_eq!(
            error,
            BuildError::InvalidField {
                signal: Some(SignalId::from("PriceForSize:depth")),
                field: "invalid_if_out_of_size".to_owned(),
                message: "must be a boolean".to_owned(),
            }
        );
    }

    #[test]
    fn price_for_notional_averages_bid_and_ask_depth_prices() {
        let mut runtime = ValuationRuntime::from_configs(
            &[signal_config(
                "PriceForNotional:depth",
                "PriceForNotional",
                vec![
                    ("instrument", Value::String("EX.A".to_owned())),
                    ("target_notional", Value::from(60)),
                ],
            )],
            &SignalRegistry::with_builtins(),
        )
        .unwrap();

        apply_book_from_levels(
            &mut runtime,
            "EX.A",
            vec![(9.0, 5.0), (8.0, 2.0)],
            vec![(10.0, 5.0), (11.0, 2.0)],
        );

        assert_eq!(
            runtime.signal_value(&SignalId::from("PriceForNotional:depth")),
            Some(SignalValue::Number(9.5))
        );
        assert!(runtime.is_valid(&SignalId::from("PriceForNotional:depth")));
    }

    #[test]
    fn price_for_notional_metric_selects_bid_ask_or_mean_depth_price() {
        let mut runtime = ValuationRuntime::from_configs(
            &[
                signal_config(
                    "PriceForNotional:bid",
                    "PriceForNotional",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("target_notional", Value::from(60)),
                        ("metric", Value::String("bid".to_owned())),
                    ],
                ),
                signal_config(
                    "PriceForNotional:ask",
                    "PriceForNotional",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("target_notional", Value::from(60)),
                        ("metric", Value::String("ask".to_owned())),
                    ],
                ),
                signal_config(
                    "PriceForNotional:mean",
                    "PriceForNotional",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("target_notional", Value::from(60)),
                        ("metric", Value::String("mean".to_owned())),
                    ],
                ),
            ],
            &SignalRegistry::with_builtins(),
        )
        .unwrap();

        apply_book_from_levels(
            &mut runtime,
            "EX.A",
            vec![(9.0, 5.0), (8.0, 2.0)],
            vec![(10.0, 5.0), (11.0, 2.0)],
        );

        assert_eq!(
            runtime.signal_value(&SignalId::from("PriceForNotional:bid")),
            Some(SignalValue::Number(8.0))
        );
        assert_eq!(
            runtime.signal_value(&SignalId::from("PriceForNotional:ask")),
            Some(SignalValue::Number(11.0))
        );
        assert_eq!(
            runtime.signal_value(&SignalId::from("PriceForNotional:mean")),
            Some(SignalValue::Number(9.5))
        );
    }

    #[test]
    fn price_for_notional_single_side_metrics_only_require_the_selected_side() {
        let mut runtime = ValuationRuntime::from_configs(
            &[
                signal_config(
                    "PriceForNotional:bid",
                    "PriceForNotional",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("target_notional", Value::from(60)),
                        ("metric", Value::String("bid".to_owned())),
                    ],
                ),
                signal_config(
                    "PriceForNotional:ask",
                    "PriceForNotional",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("target_notional", Value::from(60)),
                        ("metric", Value::String("ask".to_owned())),
                    ],
                ),
                signal_config(
                    "PriceForNotional:mean",
                    "PriceForNotional",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("target_notional", Value::from(60)),
                    ],
                ),
            ],
            &SignalRegistry::with_builtins(),
        )
        .unwrap();

        apply_book_from_levels(
            &mut runtime,
            "EX.A",
            vec![(9.0, 5.0), (8.0, 2.0)],
            vec![(10.0, 1.0)],
        );

        assert!(runtime.is_valid(&SignalId::from("PriceForNotional:bid")));
        assert!(!runtime.is_valid(&SignalId::from("PriceForNotional:ask")));
        assert!(!runtime.is_valid(&SignalId::from("PriceForNotional:mean")));
    }

    #[test]
    fn price_for_notional_can_use_outermost_price_when_out_of_size_is_allowed() {
        let mut runtime = ValuationRuntime::from_configs(
            &[
                signal_config(
                    "PriceForNotional:bid",
                    "PriceForNotional",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("target_notional", Value::from(1000)),
                        ("metric", Value::String("bid".to_owned())),
                        ("invalid_if_out_of_size", Value::Bool(false)),
                    ],
                ),
                signal_config(
                    "PriceForNotional:ask",
                    "PriceForNotional",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("target_notional", Value::from(1000)),
                        ("metric", Value::String("ask".to_owned())),
                        ("invalid_if_out_of_size", Value::Bool(false)),
                    ],
                ),
                signal_config(
                    "PriceForNotional:mean",
                    "PriceForNotional",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("target_notional", Value::from(1000)),
                        ("invalid_if_out_of_size", Value::Bool(false)),
                    ],
                ),
            ],
            &SignalRegistry::with_builtins(),
        )
        .unwrap();

        apply_book_from_levels(
            &mut runtime,
            "EX.A",
            vec![(9.0, 5.0), (8.0, 2.0)],
            vec![(10.0, 1.0)],
        );

        assert_eq!(
            runtime.signal_value(&SignalId::from("PriceForNotional:bid")),
            Some(SignalValue::Number(8.0))
        );
        assert_eq!(
            runtime.signal_value(&SignalId::from("PriceForNotional:ask")),
            Some(SignalValue::Number(10.0))
        );
        assert_eq!(
            runtime.signal_value(&SignalId::from("PriceForNotional:mean")),
            Some(SignalValue::Number(9.0))
        );
        assert!(runtime.is_valid(&SignalId::from("PriceForNotional:bid")));
        assert!(runtime.is_valid(&SignalId::from("PriceForNotional:ask")));
        assert!(runtime.is_valid(&SignalId::from("PriceForNotional:mean")));
    }

    #[test]
    fn price_for_notional_rejects_unknown_metric() {
        let error = ValuationRuntime::from_configs(
            &[signal_config(
                "PriceForNotional:depth",
                "PriceForNotional",
                vec![
                    ("instrument", Value::String("EX.A".to_owned())),
                    ("target_notional", Value::from(60)),
                    ("metric", Value::String("mid".to_owned())),
                ],
            )],
            &SignalRegistry::with_builtins(),
        )
        .unwrap_err();

        assert_eq!(
            error,
            BuildError::InvalidField {
                signal: Some(SignalId::from("PriceForNotional:depth")),
                field: "metric".to_owned(),
                message: "must be 'bid', 'ask', or 'mean'".to_owned(),
            }
        );
    }

    #[test]
    fn price_for_notional_rejects_non_positive_target() {
        let error = ValuationRuntime::from_configs(
            &[signal_config(
                "PriceForNotional:depth",
                "PriceForNotional",
                vec![
                    ("instrument", Value::String("EX.A".to_owned())),
                    ("target_notional", Value::from(0)),
                ],
            )],
            &SignalRegistry::with_builtins(),
        )
        .unwrap_err();

        assert_eq!(
            error,
            BuildError::InvalidField {
                signal: Some(SignalId::from("PriceForNotional:depth")),
                field: "target_notional".to_owned(),
                message: "must be positive".to_owned(),
            }
        );
    }

    #[test]
    fn book_field_reads_requested_book_level() {
        let mut runtime = ValuationRuntime::from_configs(
            &[
                signal_config(
                    "BookField:bid_price",
                    "BookField",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("side", Value::String("bid".to_owned())),
                        ("field", Value::String("price".to_owned())),
                        ("level", Value::from(1)),
                    ],
                ),
                signal_config(
                    "BookField:ask_quantity",
                    "BookField",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("side", Value::String("ask".to_owned())),
                        ("field", Value::String("quantity".to_owned())),
                        ("level", Value::from(0)),
                    ],
                ),
            ],
            &SignalRegistry::with_builtins(),
        )
        .unwrap();

        let updates = apply_book_from_levels(
            &mut runtime,
            "EX.A",
            vec![(9.0, 5.0), (8.0, 2.0)],
            vec![(10.0, 7.0), (11.0, 3.0)],
        );

        assert_notification(&updates, "BookField:bid_price", true, true);
        assert_eq!(
            runtime.signal_value(&SignalId::from("BookField:bid_price")),
            Some(SignalValue::Number(8.0))
        );
        assert_eq!(
            runtime.signal_value(&SignalId::from("BookField:ask_quantity")),
            Some(SignalValue::Number(7.0))
        );
    }

    #[test]
    fn book_field_is_invalid_when_level_is_missing() {
        let mut runtime = ValuationRuntime::from_configs(
            &[signal_config(
                "BookField:missing",
                "BookField",
                vec![
                    ("instrument", Value::String("EX.A".to_owned())),
                    ("side", Value::String("bid".to_owned())),
                    ("field", Value::String("quantity".to_owned())),
                    ("level", Value::from(2)),
                ],
            )],
            &SignalRegistry::with_builtins(),
        )
        .unwrap();

        let updates =
            apply_book_from_levels(&mut runtime, "EX.A", vec![(9.0, 5.0)], vec![(10.0, 7.0)]);

        assert!(updates.is_empty());
        assert!(!runtime.is_valid(&SignalId::from("BookField:missing")));
    }

    #[test]
    fn blockchain_attr_reads_latest_feed_attrs() {
        let mut runtime = ValuationRuntime::from_configs(
            &[
                signal_config(
                    "BlockchainAttr:block",
                    "BlockchainAttr",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("attr", Value::String("BlockNumber".to_owned())),
                    ],
                ),
                signal_config(
                    "BlockchainAttr:tx",
                    "BlockchainAttr",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("attr", Value::String("TransactionIndex".to_owned())),
                    ],
                ),
                signal_config(
                    "BlockchainAttr:log",
                    "BlockchainAttr",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("attr", Value::String("LogIndex".to_owned())),
                    ],
                ),
                signal_config(
                    "BlockchainAttr:hash",
                    "BlockchainAttr",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("attr", Value::String("TransactionHash".to_owned())),
                    ],
                ),
            ],
            &SignalRegistry::with_builtins(),
        )
        .unwrap();

        let mut feed = Feed::from_levels(
            "EX.A",
            vec![FeedBookLevel::aggregate(9.0, 5.0)],
            vec![FeedBookLevel::aggregate(10.0, 7.0)],
        );
        let update = BookUpdate::new(1, Side::Buy, 9.0, 5.0, 6.0).with_blockchain_attrs(
            BlockchainAttrs::new(77_013_785, 12, 34).with_transaction_hash("0xabcdef"),
        );
        feed.apply_book_update(&update);
        runtime.apply_feed_subscriptions(&mut feed);
        let updates = runtime.on_book_update(&FeedBookUpdate::new(feed, update));

        assert_notification(&updates, "BlockchainAttr:block", true, true);
        assert_notification(&updates, "BlockchainAttr:tx", true, true);
        assert_notification(&updates, "BlockchainAttr:log", true, true);
        assert_notification(&updates, "BlockchainAttr:hash", true, true);
        assert_eq!(
            runtime.signal_value(&SignalId::from("BlockchainAttr:block")),
            Some(SignalValue::Integer(77_013_785))
        );
        assert_eq!(
            runtime.signal_value(&SignalId::from("BlockchainAttr:tx")),
            Some(SignalValue::Integer(12))
        );
        assert_eq!(
            runtime.signal_value(&SignalId::from("BlockchainAttr:log")),
            Some(SignalValue::Integer(34))
        );
        assert_eq!(
            runtime.signal_value(&SignalId::from("BlockchainAttr:hash")),
            Some(SignalValue::Text("0xabcdef".to_owned()))
        );
    }

    #[test]
    fn trade_attr_impulse_reads_trade_update_attrs() {
        let mut runtime = ValuationRuntime::from_configs(
            &[
                signal_config(
                    "TradeAttrImpulse:side",
                    "TradeAttrImpulse",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("attr", Value::String("side".to_owned())),
                    ],
                ),
                signal_config(
                    "TradeAttrImpulse:price",
                    "TradeAttrImpulse",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("attr", Value::String("price".to_owned())),
                    ],
                ),
                signal_config(
                    "TradeAttrImpulse:quantity",
                    "TradeAttrImpulse",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("attr", Value::String("quantity".to_owned())),
                    ],
                ),
                signal_config(
                    "TradeAttrImpulse:signed_quantity",
                    "TradeAttrImpulse",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("attr", Value::String("signed_quantity".to_owned())),
                    ],
                ),
            ],
            &SignalRegistry::with_builtins(),
        )
        .unwrap();

        for id in [
            "TradeAttrImpulse:side",
            "TradeAttrImpulse:price",
            "TradeAttrImpulse:quantity",
            "TradeAttrImpulse:signed_quantity",
        ] {
            assert!(runtime.is_valid(&SignalId::from(id)));
            assert_eq!(
                runtime.signal_value(&SignalId::from(id)),
                Some(SignalValue::Number(0.0))
            );
        }

        let mut feed = Feed::new("EX.A");
        runtime.apply_feed_subscriptions(&mut feed);
        let updates = runtime.on_trade_update(&FeedTradeUpdate::new(
            feed,
            TradeUpdate::new(1, Side::Buy, 10.25, 7.5),
        ));

        assert_notification(&updates, "TradeAttrImpulse:side", true, false);
        assert_notification(&updates, "TradeAttrImpulse:price", true, false);
        assert_notification(&updates, "TradeAttrImpulse:quantity", true, false);
        assert_notification(&updates, "TradeAttrImpulse:signed_quantity", true, false);
        assert_eq!(
            runtime.signal_value(&SignalId::from("TradeAttrImpulse:side")),
            Some(SignalValue::Number(1.0))
        );
        assert_eq!(
            runtime.signal_value(&SignalId::from("TradeAttrImpulse:price")),
            Some(SignalValue::Number(10.25))
        );
        assert_eq!(
            runtime.signal_value(&SignalId::from("TradeAttrImpulse:quantity")),
            Some(SignalValue::Number(7.5))
        );
        assert_eq!(
            runtime.signal_value(&SignalId::from("TradeAttrImpulse:signed_quantity")),
            Some(SignalValue::Number(7.5))
        );

        let mut feed = Feed::new("EX.A");
        runtime.apply_feed_subscriptions(&mut feed);
        runtime.on_trade_update(&FeedTradeUpdate::new(
            feed,
            TradeUpdate::new(2, Side::Sell, 10.2, 3.0),
        ));

        assert_eq!(
            runtime.signal_value(&SignalId::from("TradeAttrImpulse:side")),
            Some(SignalValue::Number(-1.0))
        );
        assert_eq!(
            runtime.signal_value(&SignalId::from("TradeAttrImpulse:signed_quantity")),
            Some(SignalValue::Number(-3.0))
        );
    }

    #[test]
    fn market_data_counter_counts_updates_and_packets() {
        let mut runtime = ValuationRuntime::from_configs(
            &[
                signal_config(
                    "MarketDataCounter:packets",
                    "MarketDataCounter",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("mode", Value::String("packets".to_owned())),
                    ],
                ),
                signal_config(
                    "MarketDataCounter:updates",
                    "MarketDataCounter",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("mode", Value::String("updates".to_owned())),
                    ],
                ),
            ],
            &SignalRegistry::with_builtins(),
        )
        .unwrap();

        for id in ["MarketDataCounter:packets", "MarketDataCounter:updates"] {
            assert!(runtime.is_valid(&SignalId::from(id)));
            assert_eq!(
                runtime.signal_value(&SignalId::from(id)),
                Some(SignalValue::Integer(0))
            );
        }

        let updates = apply_book(&mut runtime, "EX.A", 10.0, 12.0);
        assert_notification(&updates, "MarketDataCounter:packets", true, false);
        assert_notification(&updates, "MarketDataCounter:updates", true, false);
        assert_eq!(
            runtime.signal_value(&SignalId::from("MarketDataCounter:packets")),
            Some(SignalValue::Integer(1))
        );
        assert_eq!(
            runtime.signal_value(&SignalId::from("MarketDataCounter:updates")),
            Some(SignalValue::Integer(1))
        );

        let mut feed = Feed::new("EX.A");
        runtime.apply_feed_subscriptions(&mut feed);
        let updates = runtime.on_trade_update(&FeedTradeUpdate::new(
            feed,
            TradeUpdate::new(1, Side::Buy, 10.25, 7.5),
        ));
        assert!(
            updates
                .iter()
                .all(|notification| notification.id != SignalId::from("MarketDataCounter:packets"))
        );
        assert_notification(&updates, "MarketDataCounter:updates", true, false);
        assert_eq!(
            runtime.signal_value(&SignalId::from("MarketDataCounter:packets")),
            Some(SignalValue::Integer(1))
        );
        assert_eq!(
            runtime.signal_value(&SignalId::from("MarketDataCounter:updates")),
            Some(SignalValue::Integer(2))
        );

        assert!(runtime.on_end_of_packet().is_empty());
        let updates = apply_book(&mut runtime, "EX.A", 10.0, 12.0);
        assert_notification(&updates, "MarketDataCounter:packets", true, false);
        assert_notification(&updates, "MarketDataCounter:updates", true, false);
        assert_eq!(
            runtime.signal_value(&SignalId::from("MarketDataCounter:packets")),
            Some(SignalValue::Integer(2))
        );
        assert_eq!(
            runtime.signal_value(&SignalId::from("MarketDataCounter:updates")),
            Some(SignalValue::Integer(3))
        );
    }

    #[test]
    fn market_data_counter_ignores_other_instruments() {
        let mut runtime = ValuationRuntime::from_configs(
            &[signal_config(
                "MarketDataCounter:updates",
                "MarketDataCounter",
                vec![
                    ("instrument", Value::String("EX.A".to_owned())),
                    ("mode", Value::String("updates".to_owned())),
                ],
            )],
            &SignalRegistry::with_builtins(),
        )
        .unwrap();

        apply_book(&mut runtime, "EX.B", 10.0, 12.0);

        assert_eq!(
            runtime.signal_value(&SignalId::from("MarketDataCounter:updates")),
            Some(SignalValue::Integer(0))
        );
    }

    #[test]
    fn market_data_counter_rejects_unknown_mode() {
        let error = ValuationRuntime::from_configs(
            &[signal_config(
                "MarketDataCounter:bad",
                "MarketDataCounter",
                vec![
                    ("instrument", Value::String("EX.A".to_owned())),
                    ("mode", Value::String("events".to_owned())),
                ],
            )],
            &SignalRegistry::with_builtins(),
        )
        .unwrap_err();

        assert_eq!(
            error,
            BuildError::InvalidField {
                signal: Some(SignalId::from("MarketDataCounter:bad")),
                field: "mode".to_owned(),
                message: "must be packets or updates, got events".to_owned(),
            }
        );
    }

    #[test]
    fn trade_attr_impulse_resets_at_end_of_packet_and_updates_dependencies() {
        let mut runtime = ValuationRuntime::from_configs(
            &[
                signal_config(
                    "TradeAttrImpulse:signed_quantity",
                    "TradeAttrImpulse",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("attr", Value::String("signed_quantity".to_owned())),
                    ],
                ),
                signal_config(
                    "LinearCombination:tai1",
                    "LinearCombination",
                    vec![
                        ("weights", Value::Array(vec![Value::from(1.0)])),
                        (
                            "signals",
                            Value::Array(vec![Value::String(
                                "TradeAttrImpulse:signed_quantity".to_owned(),
                            )]),
                        ),
                    ],
                ),
            ],
            &SignalRegistry::with_builtins(),
        )
        .unwrap();

        assert!(runtime.is_valid(&SignalId::from("TradeAttrImpulse:signed_quantity")));
        assert!(runtime.is_valid(&SignalId::from("LinearCombination:tai1")));
        assert_eq!(
            runtime.signal_value(&SignalId::from("TradeAttrImpulse:signed_quantity")),
            Some(SignalValue::Number(0.0))
        );
        assert_eq!(
            runtime.signal_value(&SignalId::from("LinearCombination:tai1")),
            Some(SignalValue::Number(0.0))
        );

        let mut feed = Feed::new("EX.A");
        runtime.apply_feed_subscriptions(&mut feed);
        let updates = runtime.on_trade_update(&FeedTradeUpdate::new(
            feed,
            TradeUpdate::new(1, Side::Buy, 10.25, 7.5),
        ));

        assert_notification(&updates, "TradeAttrImpulse:signed_quantity", true, false);
        assert_notification(&updates, "LinearCombination:tai1", true, false);
        assert_eq!(
            runtime.signal_value(&SignalId::from("TradeAttrImpulse:signed_quantity")),
            Some(SignalValue::Number(7.5))
        );
        assert_eq!(
            runtime.signal_value(&SignalId::from("LinearCombination:tai1")),
            Some(SignalValue::Number(7.5))
        );

        let updates = runtime.on_end_of_packet();

        assert_notification(&updates, "TradeAttrImpulse:signed_quantity", true, false);
        assert_notification(&updates, "LinearCombination:tai1", true, false);
        assert_eq!(
            runtime.signal_value(&SignalId::from("TradeAttrImpulse:signed_quantity")),
            Some(SignalValue::Number(0.0))
        );
        assert_eq!(
            runtime.signal_value(&SignalId::from("LinearCombination:tai1")),
            Some(SignalValue::Number(0.0))
        );
        assert!(runtime.on_end_of_packet().is_empty());
    }

    #[test]
    fn end_of_packet_subscribers_run_in_topological_order() {
        let mut registry = SignalRegistry::with_builtins();
        registry.register("EndOfPacketProbe", build_end_of_packet_probe_signal);
        let configs = [
            signal_config(
                "EndOfPacketProbe:root",
                "EndOfPacketProbe",
                vec![("signals", Value::Array(Vec::new()))],
            ),
            signal_config(
                "EndOfPacketProbe:child",
                "EndOfPacketProbe",
                vec![(
                    "signals",
                    Value::Array(vec![Value::String("EndOfPacketProbe:root".to_owned())]),
                )],
            ),
        ];
        let mut runtime = ValuationRuntime::from_configs(&configs, &registry).unwrap();

        let updates = runtime.on_end_of_packet();

        assert_eq!(
            notification_summary(&updates),
            vec![
                ("EndOfPacketProbe:root".to_owned(), true, true),
                ("EndOfPacketProbe:child".to_owned(), true, true),
            ]
        );
        assert_eq!(
            runtime.signal_value(&SignalId::from("EndOfPacketProbe:root")),
            Some(SignalValue::Number(1.0))
        );
        assert_eq!(
            runtime.signal_value(&SignalId::from("EndOfPacketProbe:child")),
            Some(SignalValue::Number(2.0))
        );
    }

    #[test]
    fn rejects_unknown_signal_type() {
        let error = ValuationRuntime::from_configs(
            &[signal_config("Custom:x", "Custom", vec![])],
            &SignalRegistry::with_builtins(),
        )
        .unwrap_err();

        assert_eq!(error, BuildError::UnknownSignalType("Custom".to_owned()));
    }

    #[test]
    fn rejects_unknown_signal_dependency() {
        let error = ValuationRuntime::from_configs(
            &[signal_config(
                "LinearCombination:fair",
                "LinearCombination",
                vec![
                    ("weights", Value::Array(vec![Value::from(1.0)])),
                    (
                        "signals",
                        Value::Array(vec![Value::String("Midpoint:missing".to_owned())]),
                    ),
                ],
            )],
            &SignalRegistry::with_builtins(),
        )
        .unwrap_err();

        assert_eq!(
            error,
            BuildError::UnknownDependency {
                signal: SignalId::from("LinearCombination:fair"),
                dependency: SignalId::from("Midpoint:missing")
            }
        );
    }

    #[test]
    fn rejects_signal_dependency_cycle() {
        let configs = [
            signal_config(
                "LinearCombination:a",
                "LinearCombination",
                vec![
                    ("weights", Value::Array(vec![Value::from(1.0)])),
                    (
                        "signals",
                        Value::Array(vec![Value::String("LinearCombination:b".to_owned())]),
                    ),
                ],
            ),
            signal_config(
                "LinearCombination:b",
                "LinearCombination",
                vec![
                    ("weights", Value::Array(vec![Value::from(1.0)])),
                    (
                        "signals",
                        Value::Array(vec![Value::String("LinearCombination:a".to_owned())]),
                    ),
                ],
            ),
        ];

        let error =
            ValuationRuntime::from_configs(&configs, &SignalRegistry::with_builtins()).unwrap_err();

        assert!(matches!(error, BuildError::DependencyCycle(_)));
    }

    fn sample_runtime() -> ValuationRuntime {
        let configs = [
            signal_config(
                "Midpoint:a",
                "Midpoint",
                vec![("instrument", Value::String("EX.A".to_owned()))],
            ),
            signal_config(
                "Midpoint:b",
                "Midpoint",
                vec![("instrument", Value::String("EX.B".to_owned()))],
            ),
            signal_config(
                "LinearCombination:fair",
                "LinearCombination",
                vec![
                    (
                        "weights",
                        Value::Array(vec![Value::from(0.5), Value::from(0.5)]),
                    ),
                    (
                        "signals",
                        Value::Array(vec![
                            Value::String("Midpoint:a".to_owned()),
                            Value::String("Midpoint:b".to_owned()),
                        ]),
                    ),
                ],
            ),
        ];

        ValuationRuntime::from_configs(&configs, &SignalRegistry::with_builtins()).unwrap()
    }

    #[derive(Clone, Debug)]
    struct PhaseProbeSignal {
        id: SignalId,
        dependencies: Vec<SignalId>,
        value: SignalValue,
        is_valid: bool,
    }

    impl Signal for PhaseProbeSignal {
        fn id(&self) -> &SignalId {
            &self.id
        }

        fn dependencies(&self) -> &[SignalId] {
            &self.dependencies
        }

        fn on_signal_update(&mut self, _ctx: &SignalContext) -> SignalUpdate {
            self.set_value(1.0)
        }

        fn on_signal_valid_update(&mut self, _ctx: &SignalContext) -> SignalUpdate {
            self.set_value(self.value.as_f64().unwrap_or(0.0) + 10.0)
        }

        fn value(&self) -> SignalValue {
            self.value.clone()
        }

        fn is_valid(&self) -> bool {
            self.is_valid
        }
    }

    #[derive(Clone, Debug)]
    struct EndOfPacketProbeSignal {
        id: SignalId,
        dependencies: Vec<SignalId>,
        value: SignalValue,
        is_valid: bool,
    }

    impl Signal for EndOfPacketProbeSignal {
        fn id(&self) -> &SignalId {
            &self.id
        }

        fn dependencies(&self) -> &[SignalId] {
            &self.dependencies
        }

        fn end_of_packet_subscribed(&self) -> bool {
            true
        }

        fn on_end_of_packet(&mut self, ctx: &SignalContext) -> SignalUpdate {
            let dependency_value = self
                .dependencies
                .first()
                .and_then(|dependency| ctx.number(dependency))
                .unwrap_or(0.0);
            self.set_value(dependency_value + 1.0)
        }

        fn value(&self) -> SignalValue {
            self.value.clone()
        }

        fn is_valid(&self) -> bool {
            self.is_valid
        }
    }

    impl EndOfPacketProbeSignal {
        fn set_value(&mut self, value: f64) -> SignalUpdate {
            let old_value = self.value.clone();
            let old_validity = self.is_valid;
            self.value = SignalValue::Number(value);
            self.is_valid = true;
            SignalUpdate {
                value_changed: old_value != self.value,
                validity_changed: old_validity != self.is_valid,
            }
        }
    }

    impl PhaseProbeSignal {
        fn set_value(&mut self, value: f64) -> SignalUpdate {
            let old_value = self.value.clone();
            let old_validity = self.is_valid;
            self.value = SignalValue::Number(value);
            self.is_valid = true;
            SignalUpdate {
                value_changed: old_value != self.value,
                validity_changed: old_validity != self.is_valid,
            }
        }
    }

    fn build_phase_probe_signal(config: &SignalConfig) -> Result<Box<dyn Signal>, BuildError> {
        Ok(Box::new(PhaseProbeSignal {
            id: required_id(config)?,
            dependencies: required_signal_id_array_param(config, "signals")?,
            value: SignalValue::default(),
            is_valid: false,
        }))
    }

    fn build_end_of_packet_probe_signal(
        config: &SignalConfig,
    ) -> Result<Box<dyn Signal>, BuildError> {
        Ok(Box::new(EndOfPacketProbeSignal {
            id: required_id(config)?,
            dependencies: required_signal_id_array_param(config, "signals")?,
            value: SignalValue::default(),
            is_valid: false,
        }))
    }

    fn signal_config(id: &str, signal_type: &str, params: Vec<(&str, Value)>) -> SignalConfig {
        SignalConfig {
            id: Some(SignalId::from(id)),
            signal_type: Some(signal_type.to_owned()),
            params: params
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value))
                .collect(),
        }
    }

    fn apply_book(
        runtime: &mut ValuationRuntime,
        instrument: &str,
        bid: f64,
        ask: f64,
    ) -> Vec<SignalNotification> {
        let update = book(runtime, instrument, bid, ask);
        runtime.on_book_update(&update)
    }

    fn apply_book_from_levels(
        runtime: &mut ValuationRuntime,
        instrument: &str,
        bids: Vec<(f64, f64)>,
        asks: Vec<(f64, f64)>,
    ) -> Vec<SignalNotification> {
        let update = book_from_levels(runtime, instrument, bids, asks);
        runtime.on_book_update(&update)
    }

    fn book(runtime: &ValuationRuntime, instrument: &str, bid: f64, ask: f64) -> FeedBookUpdate {
        book_from_levels(runtime, instrument, vec![(bid, 1.0)], vec![(ask, 1.0)])
    }

    fn book_from_levels(
        runtime: &ValuationRuntime,
        instrument: &str,
        bids: Vec<(f64, f64)>,
        asks: Vec<(f64, f64)>,
    ) -> FeedBookUpdate {
        let mut feed = Feed::from_levels(
            instrument,
            bids.into_iter()
                .map(|(price, quantity)| FeedBookLevel::aggregate(price, quantity))
                .collect::<Vec<_>>(),
            asks.into_iter()
                .map(|(price, quantity)| FeedBookLevel::aggregate(price, quantity))
                .collect::<Vec<_>>(),
        );
        runtime.apply_feed_subscriptions(&mut feed);
        FeedBookUpdate::new(feed, BookUpdate::new(1, Side::Buy, 0.0, 0.0, 0.0))
    }

    fn assert_notification(
        notifications: &[SignalNotification],
        id: &str,
        value_changed: bool,
        validity_changed: bool,
    ) {
        assert!(
            notifications.iter().any(|notification| {
                notification.id == SignalId::from(id)
                    && notification.update
                        == SignalUpdate {
                            value_changed,
                            validity_changed,
                        }
            }),
            "missing notification {id} value_changed={value_changed} validity_changed={validity_changed}; got {notifications:?}"
        );
    }

    fn notification_summary(notifications: &[SignalNotification]) -> Vec<(String, bool, bool)> {
        notifications
            .iter()
            .map(|notification| {
                (
                    notification.id.to_string(),
                    notification.update.value_changed,
                    notification.update.validity_changed,
                )
            })
            .collect()
    }
}
