//! Runtime support for signal dependency graphs.
//!
//! Signals can subscribe to feed-level book/trade updates and can also depend
//! on other signals. The runtime invokes callbacks in topological order so
//! downstream signals observe upstream changes in the same packet.
//!
//! An impulse is a signal whose value is meaningful only within the market data
//! packet that produced it. Impulse signals typically set a non-zero value from
//! a feed callback, allow downstream readers to observe it, then subscribe to
//! `on_after_packet` and reset themselves before the next packet.
//! Signals that need final packet values before after-packet cleanup subscribe
//! to `on_before_end_of_packet`, which runs after packet feed callbacks and
//! before `on_after_packet`.

use algo_mm_config::SignalConfig;
use algo_mm_core::{InstrumentId, Side, SignalId};
use algo_mm_feed::{Feed, FeedBookLevel, FeedBookUpdate, FeedSubscriptions, FeedTradeUpdate};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
#[cfg(feature = "profiling")]
use std::time::{Duration, Instant};

mod signals;

use signals::{
    build_accumulator_signal, build_blockchain_attr_signal, build_book_field_signal,
    build_cond_signal, build_constant_signal, build_ema_signal, build_expression_signal,
    build_hold_signal, build_linear_combination_signal, build_market_data_counter_signal,
    build_midpoint_signal, build_price_for_notional_signal, build_price_for_size_signal,
    build_trade_attr_impulse_signal, build_trade_packet_accumulator_impulse_signal,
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
    /// Marks the signal's value path dirty for downstream consumers.
    ///
    /// Most signals set this when their stored value changes. Impulse signals
    /// may also set it when a same-valued event should still be observed.
    pub value_dirty: bool,
    /// Marks the signal's validity path dirty for downstream consumers.
    pub validity_changed: bool,
}

impl SignalUpdate {
    pub fn none() -> Self {
        Self::default()
    }

    pub fn combine(&mut self, other: Self) {
        self.value_dirty |= other.value_dirty;
        self.validity_changed |= other.validity_changed;
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SignalSnapshot {
    pub value: SignalValue,
    pub is_valid: bool,
}

#[derive(Debug)]
pub struct SignalContext {
    signal_indices: BTreeMap<SignalId, usize>,
    snapshots: Vec<SignalSnapshot>,
    book_pricing_cache: RefCell<BookPricingCache>,
}

impl Clone for SignalContext {
    fn clone(&self) -> Self {
        Self {
            signal_indices: self.signal_indices.clone(),
            snapshots: self.snapshots.clone(),
            book_pricing_cache: RefCell::new(BookPricingCache::default()),
        }
    }
}

impl SignalContext {
    fn new(signal_indices: BTreeMap<SignalId, usize>, snapshots: Vec<SignalSnapshot>) -> Self {
        Self {
            signal_indices,
            snapshots,
            book_pricing_cache: RefCell::new(BookPricingCache::default()),
        }
    }

    fn update_snapshot(&mut self, index: usize, snapshot: SignalSnapshot) {
        self.snapshots[index] = snapshot;
    }

    pub fn snapshot(&self, id: &SignalId) -> Option<&SignalSnapshot> {
        self.signal_indices
            .get(id)
            .and_then(|index| self.snapshots.get(*index))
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

    fn clear_book_pricing_cache(&self) {
        self.book_pricing_cache.borrow_mut().clear();
    }

    pub fn price_for_size(
        &self,
        feed: &Feed,
        side: Side,
        target_qty: f64,
        invalid_if_out_of_size: bool,
    ) -> Option<f64> {
        self.book_pricing_cache.borrow_mut().price_for_size(
            feed,
            side,
            target_qty,
            invalid_if_out_of_size,
        )
    }

    pub fn price_for_notional(
        &self,
        feed: &Feed,
        side: Side,
        target_notional: f64,
        invalid_if_out_of_size: bool,
    ) -> Option<f64> {
        self.book_pricing_cache.borrow_mut().price_for_notional(
            feed,
            side,
            target_notional,
            invalid_if_out_of_size,
        )
    }
}

#[derive(Clone, Debug, Default)]
struct BookPricingCache {
    instrument: Option<InstrumentId>,
    bid: Option<BookSidePricing>,
    ask: Option<BookSidePricing>,
}

impl BookPricingCache {
    fn clear(&mut self) {
        self.instrument = None;
        self.bid = None;
        self.ask = None;
    }

    fn price_for_size(
        &mut self,
        feed: &Feed,
        side: Side,
        target_qty: f64,
        invalid_if_out_of_size: bool,
    ) -> Option<f64> {
        self.ensure_feed(feed);
        match side {
            Side::Buy => self
                .bid
                .get_or_insert_with(BookSidePricing::default)
                .price_for_size(feed.buy_book().levels(), target_qty, invalid_if_out_of_size),
            Side::Sell => self
                .ask
                .get_or_insert_with(BookSidePricing::default)
                .price_for_size(
                    feed.sell_book().levels(),
                    target_qty,
                    invalid_if_out_of_size,
                ),
        }
    }

    fn price_for_notional(
        &mut self,
        feed: &Feed,
        side: Side,
        target_notional: f64,
        invalid_if_out_of_size: bool,
    ) -> Option<f64> {
        self.ensure_feed(feed);
        match side {
            Side::Buy => self
                .bid
                .get_or_insert_with(BookSidePricing::default)
                .price_for_notional(
                    feed.buy_book().levels(),
                    target_notional,
                    invalid_if_out_of_size,
                ),
            Side::Sell => self
                .ask
                .get_or_insert_with(BookSidePricing::default)
                .price_for_notional(
                    feed.sell_book().levels(),
                    target_notional,
                    invalid_if_out_of_size,
                ),
        }
    }

    fn ensure_feed(&mut self, feed: &Feed) {
        if self.instrument.as_ref() != Some(feed.instrument()) {
            self.instrument = Some(feed.instrument().clone());
            self.bid = None;
            self.ask = None;
        }
    }
}

#[derive(Clone, Debug, Default)]
struct BookSidePricing {
    levels: Vec<BookPricingLevel>,
    next_level_index: usize,
}

impl BookSidePricing {
    fn price_for_size(
        &mut self,
        feed_levels: &[FeedBookLevel],
        target_qty: f64,
        invalid_if_out_of_size: bool,
    ) -> Option<f64> {
        self.extend_until(feed_levels, |level| level.cumulative_qty >= target_qty);
        let index = self
            .levels
            .partition_point(|level| level.cumulative_qty < target_qty);
        if let Some(level) = self.levels.get(index) {
            let prior = index
                .checked_sub(1)
                .and_then(|prior_index| self.levels.get(prior_index));
            let prior_qty = prior.map(|level| level.cumulative_qty).unwrap_or(0.0);
            let prior_notional = prior.map(|level| level.cumulative_notional).unwrap_or(0.0);
            let remaining = target_qty - prior_qty;
            return Some((prior_notional + remaining * level.price) / target_qty);
        }

        if invalid_if_out_of_size {
            None
        } else {
            self.levels.last().map(|level| {
                let remaining = target_qty - level.cumulative_qty;
                (level.cumulative_notional + remaining * level.price) / target_qty
            })
        }
    }

    fn price_for_notional(
        &mut self,
        feed_levels: &[FeedBookLevel],
        target_notional: f64,
        invalid_if_out_of_size: bool,
    ) -> Option<f64> {
        self.extend_until(feed_levels, |level| {
            level.cumulative_notional >= target_notional
        });
        let index = self
            .levels
            .partition_point(|level| level.cumulative_notional < target_notional);
        if let Some(level) = self.levels.get(index) {
            let prior = index
                .checked_sub(1)
                .and_then(|prior_index| self.levels.get(prior_index));
            let prior_qty = prior.map(|level| level.cumulative_qty).unwrap_or(0.0);
            let prior_notional = prior.map(|level| level.cumulative_notional).unwrap_or(0.0);
            let remaining_notional = target_notional - prior_notional;
            let filled_qty = prior_qty + remaining_notional / level.price;
            return Some(target_notional / filled_qty);
        }

        if invalid_if_out_of_size {
            None
        } else {
            self.levels.last().map(|level| {
                let remaining_notional = target_notional - level.cumulative_notional;
                target_notional / (level.cumulative_qty + remaining_notional / level.price)
            })
        }
    }

    fn extend_until(
        &mut self,
        feed_levels: &[FeedBookLevel],
        mut done: impl FnMut(&BookPricingLevel) -> bool,
    ) {
        while self.levels.last().map_or(true, |level| !done(level))
            && self.next_level_index < feed_levels.len()
        {
            let feed_level = &feed_levels[self.next_level_index];
            let prior = self.levels.last().copied().unwrap_or_default();
            let quantity = feed_level.quantity();
            self.levels.push(BookPricingLevel {
                price: feed_level.price,
                cumulative_qty: prior.cumulative_qty + quantity,
                cumulative_notional: prior.cumulative_notional + feed_level.price * quantity,
            });
            self.next_level_index += 1;
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct BookPricingLevel {
    price: f64,
    cumulative_qty: f64,
    cumulative_notional: f64,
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

    fn after_packet_subscribed(&self) -> bool {
        false
    }

    fn before_end_of_packet_subscribed(&self) -> bool {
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

    fn on_after_packet(&mut self, _ctx: &SignalContext) -> SignalUpdate {
        SignalUpdate::none()
    }

    fn on_before_end_of_packet(&mut self, _ctx: &SignalContext) -> SignalUpdate {
        SignalUpdate::none()
    }

    fn on_after_packet_signal_changed(&mut self, _ctx: &SignalContext) -> SignalUpdate {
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
        registry.register("Accumulator", build_accumulator_signal);
        registry.register("Hold", build_hold_signal);
        registry.register("BookField", build_book_field_signal);
        registry.register("BlockchainAttr", build_blockchain_attr_signal);
        registry.register("TradeAttrImpulse", build_trade_attr_impulse_signal);
        registry.register(
            "TradePacketAccumulatorImpulse",
            build_trade_packet_accumulator_impulse_signal,
        );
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

#[cfg(feature = "profiling")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TimedCounter {
    pub count: u64,
    pub total: Duration,
}

#[cfg(feature = "profiling")]
impl TimedCounter {
    pub fn record(&mut self, elapsed: Duration) {
        self.count += 1;
        self.total += elapsed;
    }

    pub fn average_ns(&self) -> Option<u128> {
        if self.count == 0 {
            None
        } else {
            Some(self.total.as_nanos() / u128::from(self.count))
        }
    }
}

#[cfg(feature = "profiling")]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SignalProfile {
    pub feed_callbacks: TimedCounter,
    pub signal_updates: TimedCounter,
    pub signal_valid_updates: TimedCounter,
    pub after_packet_callbacks: TimedCounter,
    pub after_packet_signal_changes: TimedCounter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ValuationEventKind {
    Book,
    Trade,
}

#[cfg(feature = "profiling")]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ValuationEventPhaseProfile {
    pub subscriber_clone: TimedCounter,
    pub subscriber_set_build: TimedCounter,
    pub order_clone: TimedCounter,
    pub subscriber_scan: TimedCounter,
    pub context_build: TimedCounter,
    pub feed_callback: TimedCounter,
    pub feed_record_update: TimedCounter,
    pub dependency_total: TimedCounter,
    pub dependency_order_clone: TimedCounter,
    pub dependency_clone: TimedCounter,
    pub dependency_dirty_check: TimedCounter,
    pub dependency_value_context_build: TimedCounter,
    pub dependency_value_callback: TimedCounter,
    pub dependency_value_record_update: TimedCounter,
    pub dependency_valid_context_build: TimedCounter,
    pub dependency_valid_callback: TimedCounter,
    pub dependency_valid_record_update: TimedCounter,
}

#[cfg(feature = "profiling")]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ValuationProfile {
    enabled: bool,
    pub book_updates: TimedCounter,
    pub trade_updates: TimedCounter,
    pub after_packets: TimedCounter,
    pub feed_callbacks: TimedCounter,
    pub signal_updates: TimedCounter,
    pub signal_valid_updates: TimedCounter,
    pub after_packet_callbacks: TimedCounter,
    pub after_packet_signal_changes: TimedCounter,
    pub book_event: ValuationEventPhaseProfile,
    pub trade_event: ValuationEventPhaseProfile,
    pub signals: BTreeMap<SignalId, SignalProfile>,
}

#[cfg(feature = "profiling")]
impl ValuationProfile {
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    fn record_book_update(&mut self, elapsed: Duration) {
        self.book_updates.record(elapsed);
    }

    fn record_trade_update(&mut self, elapsed: Duration) {
        self.trade_updates.record(elapsed);
    }

    fn record_after_packet(&mut self, elapsed: Duration) {
        self.after_packets.record(elapsed);
    }

    fn record_feed_callback(&mut self, id: &SignalId, elapsed: Duration) {
        self.feed_callbacks.record(elapsed);
        self.signal_profile(id).feed_callbacks.record(elapsed);
    }

    fn record_signal_update(&mut self, id: &SignalId, elapsed: Duration) {
        self.signal_updates.record(elapsed);
        self.signal_profile(id).signal_updates.record(elapsed);
    }

    fn record_signal_valid_update(&mut self, id: &SignalId, elapsed: Duration) {
        self.signal_valid_updates.record(elapsed);
        self.signal_profile(id).signal_valid_updates.record(elapsed);
    }

    fn record_after_packet_callback(&mut self, id: &SignalId, elapsed: Duration) {
        self.after_packet_callbacks.record(elapsed);
        self.signal_profile(id)
            .after_packet_callbacks
            .record(elapsed);
    }

    fn record_after_packet_signal_change(&mut self, id: &SignalId, elapsed: Duration) {
        self.after_packet_signal_changes.record(elapsed);
        self.signal_profile(id)
            .after_packet_signal_changes
            .record(elapsed);
    }

    fn event_profile_mut(
        &mut self,
        event_kind: ValuationEventKind,
    ) -> &mut ValuationEventPhaseProfile {
        match event_kind {
            ValuationEventKind::Book => &mut self.book_event,
            ValuationEventKind::Trade => &mut self.trade_event,
        }
    }

    fn signal_profile(&mut self, id: &SignalId) -> &mut SignalProfile {
        self.signals.entry(id.clone()).or_default()
    }
}

pub struct ValuationRuntime {
    signals: Vec<Box<dyn Signal>>,
    context: SignalContext,
    order: Vec<SignalId>,
    signal_indices: BTreeMap<SignalId, usize>,
    dependents_by_index: Vec<Vec<usize>>,
    after_packet_subscribers: Vec<usize>,
    before_end_of_packet_subscribers: Vec<usize>,
    feed_subscriptions: BTreeMap<InstrumentId, FeedSubscriptions>,
    #[cfg(feature = "profiling")]
    profile: ValuationProfile,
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
        let signal_indices = Self::build_signal_indices(&order);
        let dependents_by_index =
            Self::build_dependents_by_index(&dependencies, &signal_indices, order.len());
        let after_packet_subscribers = Self::build_after_packet_subscribers(&signals, &order);
        let before_end_of_packet_subscribers =
            Self::build_before_end_of_packet_subscribers(&signals, &order);
        let feed_subscriptions = Self::build_feed_subscriptions(&signals, &order);
        let context = Self::build_context(&signals, &order, &signal_indices);
        let signals = Self::build_ordered_signals(signals, &order);
        let mut runtime = Self {
            signals,
            context,
            order,
            signal_indices,
            dependents_by_index,
            after_packet_subscribers,
            before_end_of_packet_subscribers,
            feed_subscriptions,
            #[cfg(feature = "profiling")]
            profile: ValuationProfile::default(),
        };
        runtime.initialize_dependency_signals();
        Ok(runtime)
    }

    #[cfg(feature = "profiling")]
    pub fn set_profiling_enabled(&mut self, enabled: bool) {
        self.profile.set_enabled(enabled);
    }

    #[cfg(feature = "profiling")]
    pub fn profile(&self) -> &ValuationProfile {
        &self.profile
    }

    #[cfg(feature = "profiling")]
    pub fn reset_profile(&mut self) {
        let enabled = self.profile.enabled();
        self.profile = ValuationProfile::default();
        self.profile.set_enabled(enabled);
    }

    pub fn signal_snapshot(&self, id: &SignalId) -> Option<SignalSnapshot> {
        self.context.snapshot(id).cloned()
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
        #[cfg(feature = "profiling")]
        let start = self.profile.enabled().then(Instant::now);
        self.context.clear_book_pricing_cache();
        let subscribers = event.feed.subscriptions().book_update_subscribers();
        let notifications =
            self.process_event_for(&subscribers, ValuationEventKind::Book, |signal, ctx| {
                signal.on_book_update(ctx, event)
            });
        #[cfg(feature = "profiling")]
        if let Some(start) = start {
            self.profile.record_book_update(start.elapsed());
        }
        notifications
    }

    pub fn on_trade_update(&mut self, event: &FeedTradeUpdate) -> Vec<SignalNotification> {
        #[cfg(feature = "profiling")]
        let start = self.profile.enabled().then(Instant::now);
        let subscribers = event.feed.subscriptions().trade_update_subscribers();
        let notifications =
            self.process_event_for(&subscribers, ValuationEventKind::Trade, |signal, ctx| {
                signal.on_trade_update(ctx, event)
            });
        #[cfg(feature = "profiling")]
        if let Some(start) = start {
            self.profile.record_trade_update(start.elapsed());
        }
        notifications
    }

    pub fn on_after_packet(&mut self) -> Vec<SignalNotification> {
        #[cfg(feature = "profiling")]
        let start = self.profile.enabled().then(Instant::now);
        let mut value_pending = BTreeSet::new();
        let mut validity_pending = BTreeSet::new();
        let mut notifications = Vec::new();

        for subscriber_index in 0..self.after_packet_subscribers.len() {
            let index = self.after_packet_subscribers[subscriber_index];
            let id = self.order[index].clone();
            #[cfg(feature = "profiling")]
            let callback_start = self.profile.enabled().then(Instant::now);
            let update = {
                let signal = self.signals[index].as_mut();
                signal.on_after_packet(&self.context)
            };
            #[cfg(feature = "profiling")]
            if let Some(callback_start) = callback_start {
                self.profile
                    .record_after_packet_callback(&id, callback_start.elapsed());
            }
            self.refresh_context_snapshot(index);
            Self::record_update(&mut notifications, &id, update);
            self.schedule_dependents_for_update(
                index,
                update,
                &mut value_pending,
                &mut validity_pending,
            );
        }

        self.process_after_packet_signal_changes(
            &mut value_pending,
            &mut validity_pending,
            &mut notifications,
        );
        #[cfg(feature = "profiling")]
        if let Some(start) = start {
            self.profile.record_after_packet(start.elapsed());
        }
        notifications
    }

    pub fn on_before_end_of_packet(&mut self) -> Vec<SignalNotification> {
        let mut value_pending = BTreeSet::new();
        let mut validity_pending = BTreeSet::new();
        let mut notifications = Vec::new();

        for subscriber_index in 0..self.before_end_of_packet_subscribers.len() {
            let index = self.before_end_of_packet_subscribers[subscriber_index];
            let id = self.order[index].clone();
            let update = {
                let signal = self.signals[index].as_mut();
                signal.on_before_end_of_packet(&self.context)
            };
            self.refresh_context_snapshot(index);
            Self::record_update(&mut notifications, &id, update);
            self.schedule_dependents_for_update(
                index,
                update,
                &mut value_pending,
                &mut validity_pending,
            );
        }

        self.process_signal_dependency_changes(
            &mut value_pending,
            &mut validity_pending,
            &mut notifications,
            None,
        );
        notifications
    }

    fn process_event_for(
        &mut self,
        subscribers: &[SignalId],
        event_kind: ValuationEventKind,
        mut callback: impl FnMut(&mut dyn Signal, &SignalContext) -> SignalUpdate,
    ) -> Vec<SignalNotification> {
        if subscribers.is_empty() {
            return Vec::new();
        }
        let mut value_pending = BTreeSet::new();
        let mut validity_pending = BTreeSet::new();
        let mut notifications = Vec::new();

        // Feed callback phase.
        for id in subscribers {
            let Some(index) = self.signal_indices.get(id).copied() else {
                continue;
            };
            #[cfg(feature = "profiling")]
            let callback_start = self.profile.enabled().then(Instant::now);
            let update = {
                let signal = self.signals[index].as_mut();
                callback(signal, &self.context)
            };
            #[cfg(feature = "profiling")]
            if let Some(callback_start) = callback_start {
                let elapsed = callback_start.elapsed();
                self.profile.record_feed_callback(&id, elapsed);
                self.profile
                    .event_profile_mut(event_kind)
                    .feed_callback
                    .record(elapsed);
            }
            self.refresh_context_snapshot(index);
            #[cfg(feature = "profiling")]
            let phase_start = self.profile.enabled().then(Instant::now);
            Self::record_update(&mut notifications, &id, update);
            self.schedule_dependents_for_update(
                index,
                update,
                &mut value_pending,
                &mut validity_pending,
            );
            #[cfg(feature = "profiling")]
            if let Some(phase_start) = phase_start {
                self.profile
                    .event_profile_mut(event_kind)
                    .feed_record_update
                    .record(phase_start.elapsed());
            }
        }

        #[cfg(feature = "profiling")]
        let phase_start = self.profile.enabled().then(Instant::now);
        self.process_signal_dependency_changes(
            &mut value_pending,
            &mut validity_pending,
            &mut notifications,
            Some(event_kind),
        );
        #[cfg(feature = "profiling")]
        if let Some(phase_start) = phase_start {
            self.profile
                .event_profile_mut(event_kind)
                .dependency_total
                .record(phase_start.elapsed());
        }

        notifications
    }

    fn initialize_dependency_signals(&mut self) {
        let mut value_pending = BTreeSet::new();
        let mut validity_pending = BTreeSet::new();
        for (index, signal) in self.signals.iter().enumerate() {
            if signal.is_valid() {
                self.schedule_dependents_for_index(index, &mut value_pending);
                self.schedule_dependents_for_index(index, &mut validity_pending);
            }
        }
        let mut notifications = Vec::new();

        self.process_signal_dependency_changes(
            &mut value_pending,
            &mut validity_pending,
            &mut notifications,
            None,
        );
    }

    fn process_signal_dependency_changes(
        &mut self,
        value_pending: &mut BTreeSet<usize>,
        validity_pending: &mut BTreeSet<usize>,
        notifications: &mut Vec<SignalNotification>,
        _event_kind: Option<ValuationEventKind>,
    ) {
        // Signal dependency phase. For each node, value callbacks run before
        // validity callbacks, and any mutation marks that node dirty immediately
        // for downstream nodes later in this same topological propagation.
        while !value_pending.is_empty() || !validity_pending.is_empty() {
            #[cfg(feature = "profiling")]
            let phase_start = self.profile.enabled().then(Instant::now);
            let (index, dependency_value_dirty, dependency_validity_changed) =
                Self::pop_next_dependency(value_pending, validity_pending)
                    .expect("pending dependency exists");
            #[cfg(feature = "profiling")]
            if let (Some(event_kind), Some(phase_start)) = (_event_kind, phase_start) {
                self.profile
                    .event_profile_mut(event_kind)
                    .dependency_dirty_check
                    .record(phase_start.elapsed());
            }

            let id = self.order[index].clone();

            if dependency_value_dirty {
                #[cfg(feature = "profiling")]
                let callback_start = self.profile.enabled().then(Instant::now);
                let update = {
                    let signal = self.signals[index].as_mut();
                    signal.on_signal_update(&self.context)
                };
                #[cfg(feature = "profiling")]
                if let Some(callback_start) = callback_start {
                    let elapsed = callback_start.elapsed();
                    self.profile.record_signal_update(&id, elapsed);
                    if let Some(event_kind) = _event_kind {
                        self.profile
                            .event_profile_mut(event_kind)
                            .dependency_value_callback
                            .record(elapsed);
                    }
                }
                self.refresh_context_snapshot(index);
                #[cfg(feature = "profiling")]
                let phase_start = self.profile.enabled().then(Instant::now);
                Self::record_update(notifications, &id, update);
                self.schedule_dependents_for_update(index, update, value_pending, validity_pending);
                #[cfg(feature = "profiling")]
                if let (Some(event_kind), Some(phase_start)) = (_event_kind, phase_start) {
                    self.profile
                        .event_profile_mut(event_kind)
                        .dependency_value_record_update
                        .record(phase_start.elapsed());
                }
            }

            if dependency_validity_changed {
                #[cfg(feature = "profiling")]
                let callback_start = self.profile.enabled().then(Instant::now);
                let update = {
                    let signal = self.signals[index].as_mut();
                    signal.on_signal_valid_update(&self.context)
                };
                #[cfg(feature = "profiling")]
                if let Some(callback_start) = callback_start {
                    let elapsed = callback_start.elapsed();
                    self.profile.record_signal_valid_update(&id, elapsed);
                    if let Some(event_kind) = _event_kind {
                        self.profile
                            .event_profile_mut(event_kind)
                            .dependency_valid_callback
                            .record(elapsed);
                    }
                }
                self.refresh_context_snapshot(index);
                #[cfg(feature = "profiling")]
                let phase_start = self.profile.enabled().then(Instant::now);
                Self::record_update(notifications, &id, update);
                self.schedule_dependents_for_update(index, update, value_pending, validity_pending);
                #[cfg(feature = "profiling")]
                if let (Some(event_kind), Some(phase_start)) = (_event_kind, phase_start) {
                    self.profile
                        .event_profile_mut(event_kind)
                        .dependency_valid_record_update
                        .record(phase_start.elapsed());
                }
            }
        }
    }

    fn process_after_packet_signal_changes(
        &mut self,
        value_pending: &mut BTreeSet<usize>,
        validity_pending: &mut BTreeSet<usize>,
        notifications: &mut Vec<SignalNotification>,
    ) {
        let mut pending = std::mem::take(value_pending);
        pending.append(validity_pending);

        while let Some(index) = Self::pop_next_pending(&mut pending) {
            let id = self.order[index].clone();
            let signal = self.signals[index].as_mut();
            #[cfg(feature = "profiling")]
            let callback_start = self.profile.enabled().then(Instant::now);
            let update = signal.on_after_packet_signal_changed(&self.context);
            #[cfg(feature = "profiling")]
            if let Some(callback_start) = callback_start {
                self.profile
                    .record_after_packet_signal_change(&id, callback_start.elapsed());
            }
            self.refresh_context_snapshot(index);
            Self::record_update(notifications, &id, update);
            if update.value_dirty || update.validity_changed {
                self.schedule_dependents_for_index(index, &mut pending);
            }
        }
    }

    fn build_signal_indices(order: &[SignalId]) -> BTreeMap<SignalId, usize> {
        order
            .iter()
            .enumerate()
            .map(|(index, id)| (id.clone(), index))
            .collect()
    }

    fn build_dependents_by_index(
        dependencies: &BTreeMap<SignalId, Vec<SignalId>>,
        signal_indices: &BTreeMap<SignalId, usize>,
        signal_count: usize,
    ) -> Vec<Vec<usize>> {
        let mut dependents_by_index = vec![Vec::new(); signal_count];
        for (id, dependencies) in dependencies {
            let dependent_index = *signal_indices.get(id).expect("topological id exists");
            for dependency in dependencies {
                let dependency_index = *signal_indices
                    .get(dependency)
                    .expect("dependency id exists");
                dependents_by_index[dependency_index].push(dependent_index);
            }
        }
        for dependents in &mut dependents_by_index {
            dependents.sort_unstable();
            dependents.dedup();
        }
        dependents_by_index
    }

    fn build_after_packet_subscribers(
        signals: &BTreeMap<SignalId, Box<dyn Signal>>,
        order: &[SignalId],
    ) -> Vec<usize> {
        order
            .iter()
            .enumerate()
            .filter_map(|(index, id)| {
                signals
                    .get(id)
                    .is_some_and(|signal| signal.after_packet_subscribed())
                    .then_some(index)
            })
            .collect()
    }

    fn build_before_end_of_packet_subscribers(
        signals: &BTreeMap<SignalId, Box<dyn Signal>>,
        order: &[SignalId],
    ) -> Vec<usize> {
        order
            .iter()
            .enumerate()
            .filter_map(|(index, id)| {
                signals
                    .get(id)
                    .is_some_and(|signal| signal.before_end_of_packet_subscribed())
                    .then_some(index)
            })
            .collect()
    }

    fn schedule_dependents_for_update(
        &self,
        index: usize,
        update: SignalUpdate,
        value_pending: &mut BTreeSet<usize>,
        validity_pending: &mut BTreeSet<usize>,
    ) {
        if update.value_dirty {
            self.schedule_dependents_for_index(index, value_pending);
        }
        if update.validity_changed {
            self.schedule_dependents_for_index(index, validity_pending);
        }
    }

    fn schedule_dependents_for_index(&self, index: usize, pending: &mut BTreeSet<usize>) {
        for dependent in &self.dependents_by_index[index] {
            pending.insert(*dependent);
        }
    }

    fn pop_next_dependency(
        value_pending: &mut BTreeSet<usize>,
        validity_pending: &mut BTreeSet<usize>,
    ) -> Option<(usize, bool, bool)> {
        let next = match (value_pending.first(), validity_pending.first()) {
            (Some(value), Some(validity)) => Some((*value).min(*validity)),
            (Some(value), None) => Some(*value),
            (None, Some(validity)) => Some(*validity),
            (None, None) => None,
        }?;
        let value_dirty = value_pending.remove(&next);
        let validity_changed = validity_pending.remove(&next);
        Some((next, value_dirty, validity_changed))
    }

    fn pop_next_pending(pending: &mut BTreeSet<usize>) -> Option<usize> {
        let next = *pending.first()?;
        pending.remove(&next);
        Some(next)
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
        notifications: &mut Vec<SignalNotification>,
        id: &SignalId,
        update: SignalUpdate,
    ) {
        if update.value_dirty || update.validity_changed {
            notifications.push(SignalNotification {
                id: id.clone(),
                update,
            });
        }
    }

    fn build_context(
        signals: &BTreeMap<SignalId, Box<dyn Signal>>,
        order: &[SignalId],
        signal_indices: &BTreeMap<SignalId, usize>,
    ) -> SignalContext {
        let snapshots = order
            .iter()
            .map(|id| {
                let signal = signals.get(id).expect("topological id exists");
                SignalSnapshot {
                    value: signal.value(),
                    is_valid: signal.is_valid(),
                }
            })
            .collect();
        SignalContext::new(signal_indices.clone(), snapshots)
    }

    fn build_ordered_signals(
        mut signals: BTreeMap<SignalId, Box<dyn Signal>>,
        order: &[SignalId],
    ) -> Vec<Box<dyn Signal>> {
        order
            .iter()
            .map(|id| signals.remove(id).expect("topological id exists"))
            .collect()
    }

    fn refresh_context_snapshot(&mut self, index: usize) {
        let snapshot = {
            let signal = &self.signals[index];
            SignalSnapshot {
                value: signal.value(),
                is_valid: signal.is_valid(),
            }
        };
        self.context.update_snapshot(index, snapshot);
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
            value_dirty: old_value != new_value,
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
pub(crate) mod test_support {
    use super::*;
    use algo_mm_core::Side;
    use algo_mm_feed::{BookUpdate, Feed, FeedBookLevel, FeedBookUpdate};

    pub(crate) fn signal_config(
        id: &str,
        signal_type: &str,
        params: Vec<(&str, Value)>,
    ) -> SignalConfig {
        SignalConfig {
            id: Some(SignalId::from(id)),
            signal_type: Some(signal_type.to_owned()),
            params: params
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value))
                .collect(),
        }
    }

    pub(crate) fn apply_book(
        runtime: &mut ValuationRuntime,
        instrument: &str,
        bid: f64,
        ask: f64,
    ) -> Vec<SignalNotification> {
        let update = book(runtime, instrument, bid, ask);
        runtime.on_book_update(&update)
    }

    pub(crate) fn apply_book_from_levels(
        runtime: &mut ValuationRuntime,
        instrument: &str,
        bids: Vec<(f64, f64)>,
        asks: Vec<(f64, f64)>,
    ) -> Vec<SignalNotification> {
        let update = book_from_levels(runtime, instrument, bids, asks);
        runtime.on_book_update(&update)
    }

    pub(crate) fn book(
        runtime: &ValuationRuntime,
        instrument: &str,
        bid: f64,
        ask: f64,
    ) -> FeedBookUpdate {
        book_from_levels(runtime, instrument, vec![(bid, 1.0)], vec![(ask, 1.0)])
    }

    pub(crate) fn book_from_levels(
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

    pub(crate) fn assert_notification(
        notifications: &[SignalNotification],
        id: &str,
        value_dirty: bool,
        validity_changed: bool,
    ) {
        assert!(
            notifications.iter().any(|notification| {
                notification.id == SignalId::from(id)
                    && notification.update
                        == SignalUpdate {
                            value_dirty,
                            validity_changed,
                        }
            }),
            "missing notification {id} value_dirty={value_dirty} validity_changed={validity_changed}; got {notifications:?}"
        );
    }

    pub(crate) fn assert_signal_number_close(runtime: &ValuationRuntime, id: &str, expected: f64) {
        let actual = match runtime.signal_value(&SignalId::from(id)) {
            Some(SignalValue::Number(value)) => value,
            value => panic!("expected numeric signal value for {id}, got {value:?}"),
        };
        assert!(
            (actual - expected).abs() < 1e-12,
            "expected {id} to be {expected}, got {actual}"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{
        apply_book, apply_book_from_levels, assert_notification, signal_config,
    };
    use super::*;
    use algo_mm_core::Side;
    use algo_mm_feed::{BookUpdate, Feed, FeedBookLevel, FeedBookUpdate};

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
    fn after_packet_subscribers_run_in_topological_order() {
        let mut registry = SignalRegistry::with_builtins();
        registry.register("AfterPacketProbe", build_after_packet_probe_signal);
        let configs = [
            signal_config(
                "AfterPacketProbe:root",
                "AfterPacketProbe",
                vec![("signals", Value::Array(Vec::new()))],
            ),
            signal_config(
                "AfterPacketProbe:child",
                "AfterPacketProbe",
                vec![(
                    "signals",
                    Value::Array(vec![Value::String("AfterPacketProbe:root".to_owned())]),
                )],
            ),
        ];
        let mut runtime = ValuationRuntime::from_configs(&configs, &registry).unwrap();

        let updates = runtime.on_after_packet();

        assert_eq!(
            notification_summary(&updates),
            vec![
                ("AfterPacketProbe:root".to_owned(), true, true),
                ("AfterPacketProbe:child".to_owned(), true, true),
            ]
        );
        assert_eq!(
            runtime.signal_value(&SignalId::from("AfterPacketProbe:root")),
            Some(SignalValue::Number(1.0))
        );
        assert_eq!(
            runtime.signal_value(&SignalId::from("AfterPacketProbe:child")),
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
    struct AfterPacketProbeSignal {
        id: SignalId,
        dependencies: Vec<SignalId>,
        value: SignalValue,
        is_valid: bool,
    }

    impl Signal for AfterPacketProbeSignal {
        fn id(&self) -> &SignalId {
            &self.id
        }

        fn dependencies(&self) -> &[SignalId] {
            &self.dependencies
        }

        fn after_packet_subscribed(&self) -> bool {
            true
        }

        fn on_after_packet(&mut self, ctx: &SignalContext) -> SignalUpdate {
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

    impl AfterPacketProbeSignal {
        fn set_value(&mut self, value: f64) -> SignalUpdate {
            let old_value = self.value.clone();
            let old_validity = self.is_valid;
            self.value = SignalValue::Number(value);
            self.is_valid = true;
            SignalUpdate {
                value_dirty: old_value != self.value,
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
                value_dirty: old_value != self.value,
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

    fn build_after_packet_probe_signal(
        config: &SignalConfig,
    ) -> Result<Box<dyn Signal>, BuildError> {
        Ok(Box::new(AfterPacketProbeSignal {
            id: required_id(config)?,
            dependencies: required_signal_id_array_param(config, "signals")?,
            value: SignalValue::default(),
            is_valid: false,
        }))
    }

    fn notification_summary(notifications: &[SignalNotification]) -> Vec<(String, bool, bool)> {
        notifications
            .iter()
            .map(|notification| {
                (
                    notification.id.to_string(),
                    notification.update.value_dirty,
                    notification.update.validity_changed,
                )
            })
            .collect()
    }
}
