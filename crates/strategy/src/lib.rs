pub use algo_mm_actors::StrategyMode;
use algo_mm_actors::{
    Actor, ActorContext, ActorOrderEvent, ActorOrderEventKind, ActorOrderStatus, OrderIntent,
    RestingOrder,
};
use algo_mm_config::{ActorConfig, FeedConfig, PnlMonitorParams, SignalConfig, StrategyConfig};
use algo_mm_core::{ActorId, BookEvent, InstrumentId, Side, SignalId, StrategyId, Timestamp};
use algo_mm_execution::{
    ExecutionError, ExecutionVenue, LiveOrder, OrderEvent, OrderManager, OrderManagerError,
    OrderRequest, OrderStatus,
};
use algo_mm_feed::{
    BookUpdate, Feed, FeedBookLevel, FeedBookUpdate, FeedTradeUpdate, OrderBookUpdate, TradeUpdate,
};
use algo_mm_post_trade::{
    ActionRecord, DecisionContextRecord, FillRecord, PostTradeSink, SignalRecord,
};
use algo_mm_valuation::{
    BuildError as ValuationBuildError, SignalNotification, SignalRegistry, SignalSnapshot,
    ValuationRuntime,
};
#[cfg(feature = "profiling")]
use algo_mm_valuation::{TimedCounter, ValuationEventPhaseProfile, ValuationProfile};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
#[cfg(feature = "profiling")]
use std::fmt::Write as _;
#[cfg(feature = "profiling")]
use std::time::{Duration, Instant};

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
    pub launch_fair_value_initialized: bool,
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
            launch_fair_value_initialized: true,
            high_water_mark: 0.0,
            mode: StrategyMode::Normal,
            drawdown_params,
            max_short_position: None,
        }
    }

    pub fn waiting_for_initial_fair_value(
        starting_position: f64,
        drawdown_params: DrawdownParams,
    ) -> Self {
        Self {
            position: starting_position,
            quote_pnl: 0.0,
            starting_position,
            starting_position_fair_value: 0.0,
            launch_fair_value_initialized: false,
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
        if !self.launch_fair_value_initialized {
            return 0.0;
        }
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
            if !self.launch_fair_value_initialized {
                return None;
            }
            self.mode = StrategyMode::Stopped;
            return None;
        }

        let Some(fair_value) = fair_value.value.as_f64() else {
            self.mode = StrategyMode::Stopped;
            return None;
        };
        if !self.launch_fair_value_initialized {
            self.starting_position_fair_value = fair_value;
            self.launch_fair_value_initialized = true;
            self.high_water_mark = 0.0;
        }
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
    pub default_tick_size: f64,
    pub tick_sizes: BTreeMap<InstrumentId, f64>,
    pub pnl_valuation: Option<SignalId>,
}

impl RuntimeBuildOptions {
    pub fn new(default_tick_size: f64) -> Self {
        Self {
            strategy_id: StrategyId::from("Strategy:default"),
            default_tick_size,
            tick_sizes: BTreeMap::new(),
            pnl_valuation: None,
        }
    }

    pub fn with_strategy_id(mut self, strategy_id: impl Into<StrategyId>) -> Self {
        self.strategy_id = strategy_id.into();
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

#[derive(Clone, Debug, PartialEq)]
pub struct BookSnapshot {
    pub timestamp: Timestamp,
    pub instrument: InstrumentId,
    pub bids: Vec<FeedBookLevel>,
    pub asks: Vec<FeedBookLevel>,
}

impl BookSnapshot {
    pub fn new<Bids, Asks, BidLevel, AskLevel>(
        timestamp: Timestamp,
        instrument: impl Into<InstrumentId>,
        bids: Bids,
        asks: Asks,
    ) -> Self
    where
        Bids: IntoIterator<Item = BidLevel>,
        BidLevel: Into<FeedBookLevel>,
        Asks: IntoIterator<Item = AskLevel>,
        AskLevel: Into<FeedBookLevel>,
    {
        Self {
            timestamp,
            instrument: instrument.into(),
            bids: bids.into_iter().map(Into::into).collect(),
            asks: asks.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceExchange {
    Binance,
    Bybit,
    Coinbase,
    Hyperliquid,
    Kuru,
    Lighter,
    Okx,
    Perpl,
    Other(String),
}

impl SourceExchange {
    pub fn from_instrument(instrument: &InstrumentId) -> Self {
        match instrument
            .as_str()
            .split_once('.')
            .map(|(exchange, _)| exchange)
        {
            Some("BINANCE") => Self::Binance,
            Some("BYBIT") => Self::Bybit,
            Some("COINBASE") => Self::Coinbase,
            Some("HYPERLIQUID") => Self::Hyperliquid,
            Some("KURU") => Self::Kuru,
            Some("LIGHTER") => Self::Lighter,
            Some("OKX") => Self::Okx,
            Some("PERPL") => Self::Perpl,
            Some(other) => Self::Other(other.to_owned()),
            None => Self::Other(String::new()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GenericSourceEventType {
    BookSnapshot,
    LevelUpdate,
    PublicTrade,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KuruSourceEventType {
    OrderBookSnapshot,
    OrderCreated,
    FlipOrderCreated,
    FlippedOrderCreated,
    OrderCanceled,
    Trade,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PerplSourceEventType {
    OrderBookSnapshot,
    OrderPlaced,
    OrderChanged,
    OrderCancelled,
    OrderCancelledByAuthority,
    ClearingOrder,
    MakerOrderFilled,
    TakerOrderFilled,
    OrderRequest,
    OrderPostFailed,
    UnableToCancelOrder,
    MakerOrderSettlementFailed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceEventType {
    Generic(GenericSourceEventType),
    Kuru(KuruSourceEventType),
    Perpl(PerplSourceEventType),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarketUpdateHeader {
    pub timestamp_ns: Timestamp,
    pub instrument: InstrumentId,
    pub source_exchange: SourceExchange,
    pub source_event_type: SourceEventType,
    pub source_received_timestamp_ns: Option<Timestamp>,
    pub writer_sequence: Option<u64>,
    pub source_sequence: Option<u64>,
    pub source_message_id: Option<String>,
}

impl MarketUpdateHeader {
    pub fn new(
        timestamp_ns: Timestamp,
        instrument: impl Into<InstrumentId>,
        source_event_type: SourceEventType,
    ) -> Self {
        let instrument = instrument.into();
        Self {
            timestamp_ns,
            source_exchange: SourceExchange::from_instrument(&instrument),
            instrument,
            source_event_type,
            source_received_timestamp_ns: None,
            writer_sequence: None,
            source_sequence: None,
            source_message_id: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum MarketDataUpdatePayload {
    Snapshot(SnapshotUpdate),
    Level(LevelUpdate),
    Order(OrderUpdate),
    TradeOrder(TradeOrderUpdate),
    PublicTrade(PublicTradeUpdate),
    AccountTrade(AccountTradeUpdate),
    OrderLifecycle(OrderLifecycleUpdate),
}

#[derive(Clone, Debug, PartialEq)]
pub enum SnapshotUpdate {
    BookSnapshot(BookSnapshot),
}

#[derive(Clone, Debug, PartialEq)]
pub enum LevelUpdate {
    BookUpdate(BookUpdate),
}

#[derive(Clone, Debug, PartialEq)]
pub enum OrderUpdate {
    Add(AddOrderUpdate),
    Change(ChangeOrderUpdate),
    Cancel(CancelOrderUpdate),
}

#[derive(Clone, Debug, PartialEq)]
pub enum AddOrderUpdate {
    Kuru(KuruAddOrderUpdate),
    BookUpdate(OrderBookUpdate),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ChangeOrderUpdate {
    BookUpdate(OrderBookUpdate),
}

#[derive(Clone, Debug, PartialEq)]
pub enum CancelOrderUpdate {
    Kuru(KuruCancelOrderUpdate),
    BookUpdate(OrderBookUpdate),
}

#[derive(Clone, Debug, PartialEq)]
pub enum TradeOrderUpdate {
    Kuru(KuruTradeOrderUpdate),
    Perpl(PerplMakerOrderFilledUpdate),
}

#[derive(Clone, Debug, PartialEq)]
pub enum PublicTradeUpdate {
    TradeUpdate(TradeUpdate),
}

#[derive(Clone, Debug, PartialEq)]
pub enum AccountTradeUpdate {
    TradeUpdate(TradeUpdate),
}

#[derive(Clone, Debug, PartialEq)]
pub enum OrderLifecycleUpdate {}

#[derive(Clone, Debug, PartialEq)]
pub struct KuruAddOrderUpdate {
    pub order_book_update: OrderBookUpdate,
    pub order_id: i64,
    pub owner: String,
    pub side: Side,
    pub price_raw: i64,
    pub price: f64,
    pub size_raw: String,
    pub size: f64,
    pub flipped_id: i64,
    pub flipped_price_raw: i64,
    pub flipped_price: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct KuruCancelOrderUpdate {
    pub order_book_update: OrderBookUpdate,
    pub order_id: i64,
    pub owner: String,
    pub side: Side,
    pub price_raw: i64,
    pub price: f64,
    pub size_raw: String,
    pub size: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct KuruTradeOrderUpdate {
    pub order_book_update: OrderBookUpdate,
    pub trade_update: TradeUpdate,
    pub order_id: i64,
    pub maker: String,
    pub taker: String,
    pub maker_side: Side,
    pub taker_side: Side,
    pub price_raw: String,
    pub price: f64,
    pub filled_size_raw: String,
    pub filled_size: f64,
    pub remaining_size_raw: String,
    pub remaining_size: f64,
    pub notional: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PerplMakerOrderFilledUpdate {
    pub order_book_update: OrderBookUpdate,
    pub trade_update: TradeUpdate,
    pub order_id: u64,
    pub account_id: u64,
    pub maker_side: Side,
    pub taker_side: Side,
    pub price_raw: String,
    pub price: f64,
    pub filled_lot_raw: String,
    pub filled_lot: f64,
    pub remaining_lot: Option<f64>,
}

/// A single normalized market-data update.
///
/// Multiple updates that share a timestamp are grouped into a [`MarketDataPacket`] by the parsing
/// layer; downstream code applies them in order before flushing end-of-packet signal updates.
#[derive(Clone, Debug, PartialEq)]
pub struct MarketDataUpdate {
    pub header: MarketUpdateHeader,
    pub payload: MarketDataUpdatePayload,
}

impl MarketDataUpdate {
    pub fn new(header: MarketUpdateHeader, payload: MarketDataUpdatePayload) -> Self {
        Self { header, payload }
    }

    pub fn book_snapshot(snapshot: BookSnapshot) -> Self {
        let header = MarketUpdateHeader::new(
            snapshot.timestamp,
            snapshot.instrument.clone(),
            SourceEventType::Generic(GenericSourceEventType::BookSnapshot),
        );
        Self::new(
            header,
            MarketDataUpdatePayload::Snapshot(SnapshotUpdate::BookSnapshot(snapshot)),
        )
    }

    pub fn book_update(instrument: impl Into<InstrumentId>, update: BookUpdate) -> Self {
        let instrument = instrument.into();
        let header = MarketUpdateHeader::new(
            update.timestamp,
            instrument,
            SourceEventType::Generic(GenericSourceEventType::LevelUpdate),
        );
        Self::new(
            header,
            MarketDataUpdatePayload::Level(LevelUpdate::BookUpdate(update)),
        )
    }

    pub fn trade_update(instrument: impl Into<InstrumentId>, update: TradeUpdate) -> Self {
        let instrument = instrument.into();
        let header = MarketUpdateHeader::new(
            update.timestamp,
            instrument,
            SourceEventType::Generic(GenericSourceEventType::PublicTrade),
        );
        Self::new(
            header,
            MarketDataUpdatePayload::PublicTrade(PublicTradeUpdate::TradeUpdate(update)),
        )
    }

    pub fn kuru_order_book_snapshot(snapshot: BookSnapshot) -> Self {
        let header = MarketUpdateHeader::new(
            snapshot.timestamp,
            snapshot.instrument.clone(),
            SourceEventType::Kuru(KuruSourceEventType::OrderBookSnapshot),
        );
        Self::new(
            header,
            MarketDataUpdatePayload::Snapshot(SnapshotUpdate::BookSnapshot(snapshot)),
        )
    }

    pub fn kuru_add_order(
        instrument: impl Into<InstrumentId>,
        source_event_type: KuruSourceEventType,
        update: KuruAddOrderUpdate,
    ) -> Self {
        let instrument = instrument.into();
        let header = MarketUpdateHeader::new(
            update.order_book_update.book_update.timestamp,
            instrument,
            SourceEventType::Kuru(source_event_type),
        );
        Self::new(
            header,
            MarketDataUpdatePayload::Order(OrderUpdate::Add(AddOrderUpdate::Kuru(update))),
        )
    }

    pub fn kuru_cancel_order(
        instrument: impl Into<InstrumentId>,
        update: KuruCancelOrderUpdate,
    ) -> Self {
        let instrument = instrument.into();
        let header = MarketUpdateHeader::new(
            update.order_book_update.book_update.timestamp,
            instrument,
            SourceEventType::Kuru(KuruSourceEventType::OrderCanceled),
        );
        Self::new(
            header,
            MarketDataUpdatePayload::Order(OrderUpdate::Cancel(CancelOrderUpdate::Kuru(update))),
        )
    }

    pub fn kuru_trade_order(
        instrument: impl Into<InstrumentId>,
        update: KuruTradeOrderUpdate,
    ) -> Self {
        let instrument = instrument.into();
        let header = MarketUpdateHeader::new(
            update.order_book_update.book_update.timestamp,
            instrument,
            SourceEventType::Kuru(KuruSourceEventType::Trade),
        );
        Self::new(
            header,
            MarketDataUpdatePayload::TradeOrder(TradeOrderUpdate::Kuru(update)),
        )
    }

    pub fn perpl_maker_order_filled(
        instrument: impl Into<InstrumentId>,
        update: PerplMakerOrderFilledUpdate,
    ) -> Self {
        let instrument = instrument.into();
        let header = MarketUpdateHeader::new(
            update.order_book_update.book_update.timestamp,
            instrument,
            SourceEventType::Perpl(PerplSourceEventType::MakerOrderFilled),
        );
        Self::new(
            header,
            MarketDataUpdatePayload::TradeOrder(TradeOrderUpdate::Perpl(update)),
        )
    }

    pub fn perpl_order_update(
        instrument: impl Into<InstrumentId>,
        source_event_type: PerplSourceEventType,
        update: OrderBookUpdate,
    ) -> Self {
        let instrument = instrument.into();
        let header = MarketUpdateHeader::new(
            update.book_update.timestamp,
            instrument,
            SourceEventType::Perpl(source_event_type),
        );
        let payload = match source_event_type {
            PerplSourceEventType::OrderPlaced => {
                MarketDataUpdatePayload::Order(OrderUpdate::Add(AddOrderUpdate::BookUpdate(update)))
            }
            PerplSourceEventType::OrderCancelled
            | PerplSourceEventType::OrderCancelledByAuthority
            | PerplSourceEventType::ClearingOrder => MarketDataUpdatePayload::Order(
                OrderUpdate::Cancel(CancelOrderUpdate::BookUpdate(update)),
            ),
            _ => MarketDataUpdatePayload::Order(OrderUpdate::Change(
                ChangeOrderUpdate::BookUpdate(update),
            )),
        };
        Self::new(header, payload)
    }

    pub fn timestamp(&self) -> Timestamp {
        self.header.timestamp_ns
    }

    pub fn instrument(&self) -> &InstrumentId {
        &self.header.instrument
    }

    pub fn as_book_snapshot(&self) -> Option<&BookSnapshot> {
        match &self.payload {
            MarketDataUpdatePayload::Snapshot(SnapshotUpdate::BookSnapshot(snapshot)) => {
                Some(snapshot)
            }
            _ => None,
        }
    }

    pub fn as_book_update(&self) -> Option<&BookUpdate> {
        match &self.payload {
            MarketDataUpdatePayload::Level(LevelUpdate::BookUpdate(update)) => Some(update),
            MarketDataUpdatePayload::Order(OrderUpdate::Add(AddOrderUpdate::Kuru(update))) => {
                Some(&update.order_book_update.book_update)
            }
            MarketDataUpdatePayload::Order(OrderUpdate::Add(AddOrderUpdate::BookUpdate(
                update,
            ))) => Some(&update.book_update),
            MarketDataUpdatePayload::Order(OrderUpdate::Change(ChangeOrderUpdate::BookUpdate(
                update,
            ))) => Some(&update.book_update),
            MarketDataUpdatePayload::Order(OrderUpdate::Cancel(CancelOrderUpdate::Kuru(
                update,
            ))) => Some(&update.order_book_update.book_update),
            MarketDataUpdatePayload::Order(OrderUpdate::Cancel(CancelOrderUpdate::BookUpdate(
                update,
            ))) => Some(&update.book_update),
            MarketDataUpdatePayload::TradeOrder(TradeOrderUpdate::Kuru(update)) => {
                Some(&update.order_book_update.book_update)
            }
            MarketDataUpdatePayload::TradeOrder(TradeOrderUpdate::Perpl(update)) => {
                Some(&update.order_book_update.book_update)
            }
            _ => None,
        }
    }

    pub fn as_order_book_update(&self) -> Option<&OrderBookUpdate> {
        match &self.payload {
            MarketDataUpdatePayload::Order(OrderUpdate::Add(AddOrderUpdate::Kuru(update))) => {
                Some(&update.order_book_update)
            }
            MarketDataUpdatePayload::Order(OrderUpdate::Add(AddOrderUpdate::BookUpdate(
                update,
            ))) => Some(update),
            MarketDataUpdatePayload::Order(OrderUpdate::Change(ChangeOrderUpdate::BookUpdate(
                update,
            ))) => Some(update),
            MarketDataUpdatePayload::Order(OrderUpdate::Cancel(CancelOrderUpdate::Kuru(
                update,
            ))) => Some(&update.order_book_update),
            MarketDataUpdatePayload::Order(OrderUpdate::Cancel(CancelOrderUpdate::BookUpdate(
                update,
            ))) => Some(update),
            MarketDataUpdatePayload::TradeOrder(TradeOrderUpdate::Kuru(update)) => {
                Some(&update.order_book_update)
            }
            MarketDataUpdatePayload::TradeOrder(TradeOrderUpdate::Perpl(update)) => {
                Some(&update.order_book_update)
            }
            _ => None,
        }
    }

    pub fn as_trade_update(&self) -> Option<&TradeUpdate> {
        match &self.payload {
            MarketDataUpdatePayload::PublicTrade(PublicTradeUpdate::TradeUpdate(update)) => {
                Some(update)
            }
            MarketDataUpdatePayload::AccountTrade(AccountTradeUpdate::TradeUpdate(update)) => {
                Some(update)
            }
            MarketDataUpdatePayload::TradeOrder(TradeOrderUpdate::Kuru(update)) => {
                Some(&update.trade_update)
            }
            MarketDataUpdatePayload::TradeOrder(TradeOrderUpdate::Perpl(update)) => {
                Some(&update.trade_update)
            }
            _ => None,
        }
    }
}

/// A collection of [`MarketDataUpdate`]s that share a single timestamp.
///
/// Historical parsers look ahead in the Avro stream and bundle all rows with the same timestamp
/// into one packet. Consumers apply every update in order, then trigger end-of-packet signal
/// processing exactly once per packet.
#[derive(Clone, Debug, PartialEq)]
pub struct MarketDataPacket {
    updates: Vec<MarketDataUpdate>,
}

impl MarketDataPacket {
    /// Build a packet from a non-empty list of updates that share a timestamp.
    pub fn new(updates: Vec<MarketDataUpdate>) -> Self {
        assert!(
            !updates.is_empty(),
            "MarketDataPacket requires at least one update"
        );
        let timestamp = updates[0].timestamp();
        assert!(
            updates.iter().all(|update| update.timestamp() == timestamp),
            "MarketDataPacket updates must share a timestamp"
        );
        Self { updates }
    }

    pub fn single(update: MarketDataUpdate) -> Self {
        Self {
            updates: vec![update],
        }
    }

    pub fn book_snapshot(snapshot: BookSnapshot) -> Self {
        Self::single(MarketDataUpdate::book_snapshot(snapshot))
    }

    pub fn book_update(instrument: impl Into<InstrumentId>, update: BookUpdate) -> Self {
        Self::single(MarketDataUpdate::book_update(instrument, update))
    }

    pub fn trade_update(instrument: impl Into<InstrumentId>, update: TradeUpdate) -> Self {
        Self::single(MarketDataUpdate::trade_update(instrument, update))
    }

    pub fn timestamp(&self) -> Timestamp {
        self.updates[0].timestamp()
    }

    pub fn instrument(&self) -> &InstrumentId {
        self.updates[0].instrument()
    }

    pub fn updates(&self) -> &[MarketDataUpdate] {
        &self.updates
    }

    pub fn into_updates(self) -> Vec<MarketDataUpdate> {
        self.updates
    }

    pub fn len(&self) -> usize {
        self.updates.len()
    }

    pub fn is_empty(&self) -> bool {
        false
    }
}

#[derive(Clone, Debug)]
pub enum MarketDataEngineCycle {
    Book {
        update: FeedBookUpdate,
        signal_notifications: Vec<SignalNotification>,
    },
    Trade {
        update: FeedTradeUpdate,
        signal_notifications: Vec<SignalNotification>,
    },
}

impl MarketDataEngineCycle {
    pub fn timestamp(&self) -> Timestamp {
        match self {
            Self::Book { update, .. } => update.timestamp,
            Self::Trade { update, .. } => update.update.timestamp,
        }
    }

    pub fn instrument(&self) -> &InstrumentId {
        match self {
            Self::Book { update, .. } => update.feed.instrument(),
            Self::Trade { update, .. } => update.feed.instrument(),
        }
    }

    pub fn signal_notifications(&self) -> &[SignalNotification] {
        match self {
            Self::Book {
                signal_notifications,
                ..
            }
            | Self::Trade {
                signal_notifications,
                ..
            } => signal_notifications,
        }
    }
}

#[cfg(feature = "profiling")]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MarketDataEngineProfile {
    enabled: bool,
    pub packets: TimedCounter,
    pub packet_updates: u64,
    pub book_snapshots: TimedCounter,
    pub book_updates: TimedCounter,
    pub order_book_updates: TimedCounter,
    pub trade_updates: TimedCounter,
    pub after_packets: TimedCounter,
    pub feed_apply: TimedCounter,
    pub feed_mutate: TimedCounter,
    pub feed_clone: TimedCounter,
    pub valuation_book: TimedCounter,
    pub valuation_trade: TimedCounter,
    pub valuation_after_packet: TimedCounter,
}

#[cfg(feature = "profiling")]
impl MarketDataEngineProfile {
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    fn record_packet(&mut self, update_count: usize, elapsed: Duration) {
        self.packets.record(elapsed);
        self.packet_updates += update_count as u64;
    }

    pub fn summary(&self, valuation: &ValuationProfile) -> String {
        let mut output = String::new();
        writeln!(&mut output, "profile:").expect("write to string");
        write_counter_line(&mut output, "packets", &self.packets);
        writeln!(&mut output, "  packet_updates: {}", self.packet_updates)
            .expect("write to string");
        write_counter_line(&mut output, "book_snapshots", &self.book_snapshots);
        write_counter_line(&mut output, "book_updates", &self.book_updates);
        write_counter_line(&mut output, "order_book_updates", &self.order_book_updates);
        write_counter_line(&mut output, "trade_updates", &self.trade_updates);
        write_counter_line(&mut output, "after_packets", &self.after_packets);
        write_counter_line(&mut output, "feed_apply", &self.feed_apply);
        write_counter_line(&mut output, "feed_mutate", &self.feed_mutate);
        write_counter_line(&mut output, "feed_clone", &self.feed_clone);
        write_counter_line(&mut output, "valuation_book", &self.valuation_book);
        write_counter_line(&mut output, "valuation_trade", &self.valuation_trade);
        write_counter_line(
            &mut output,
            "valuation_after_packet",
            &self.valuation_after_packet,
        );
        writeln!(&mut output, "valuation:").expect("write to string");
        write_counter_line(&mut output, "book_updates", &valuation.book_updates);
        write_counter_line(&mut output, "trade_updates", &valuation.trade_updates);
        write_counter_line(&mut output, "after_packets", &valuation.after_packets);
        write_counter_line(&mut output, "feed_callbacks", &valuation.feed_callbacks);
        write_counter_line(&mut output, "signal_updates", &valuation.signal_updates);
        write_counter_line(
            &mut output,
            "signal_valid_updates",
            &valuation.signal_valid_updates,
        );
        write_counter_line(
            &mut output,
            "after_packet_callbacks",
            &valuation.after_packet_callbacks,
        );
        write_counter_line(
            &mut output,
            "after_packet_signal_changes",
            &valuation.after_packet_signal_changes,
        );
        write_event_phase_profile(&mut output, "valuation_book_phases", &valuation.book_event);
        write_event_phase_profile(
            &mut output,
            "valuation_trade_phases",
            &valuation.trade_event,
        );

        let mut signal_rows = valuation
            .signals
            .iter()
            .filter_map(|(id, profile)| {
                let count = profile.feed_callbacks.count
                    + profile.signal_updates.count
                    + profile.signal_valid_updates.count
                    + profile.after_packet_callbacks.count
                    + profile.after_packet_signal_changes.count;
                let total = profile.feed_callbacks.total
                    + profile.signal_updates.total
                    + profile.signal_valid_updates.total
                    + profile.after_packet_callbacks.total
                    + profile.after_packet_signal_changes.total;
                (count > 0).then_some((id, profile, count, total))
            })
            .collect::<Vec<_>>();
        signal_rows.sort_by(|left, right| {
            right
                .3
                .cmp(&left.3)
                .then_with(|| left.0.as_str().cmp(right.0.as_str()))
        });

        if !signal_rows.is_empty() {
            writeln!(&mut output, "signals:").expect("write to string");
            for (id, profile, count, total) in signal_rows {
                writeln!(
                    &mut output,
                    "  {id}: count={count} total={} avg={}",
                    format_duration(total),
                    format_average(total, count),
                )
                .expect("write to string");
                write_signal_counter_line(&mut output, "feed_callbacks", &profile.feed_callbacks);
                write_signal_counter_line(&mut output, "signal_updates", &profile.signal_updates);
                write_signal_counter_line(
                    &mut output,
                    "signal_valid_updates",
                    &profile.signal_valid_updates,
                );
                write_signal_counter_line(
                    &mut output,
                    "after_packet_callbacks",
                    &profile.after_packet_callbacks,
                );
                write_signal_counter_line(
                    &mut output,
                    "after_packet_signal_changes",
                    &profile.after_packet_signal_changes,
                );
            }
        }
        output
    }
}

#[cfg(feature = "profiling")]
fn write_counter_line(output: &mut String, label: &str, counter: &TimedCounter) {
    writeln!(
        output,
        "  {label}: count={} total={} avg={}",
        counter.count,
        format_duration(counter.total),
        counter
            .average_ns()
            .map(format_ns)
            .unwrap_or_else(|| "n/a".to_owned())
    )
    .expect("write to string");
}

#[cfg(feature = "profiling")]
fn write_event_phase_profile(
    output: &mut String,
    label: &str,
    profile: &ValuationEventPhaseProfile,
) {
    writeln!(output, "{label}:").expect("write to string");
    write_counter_line(output, "subscriber_clone", &profile.subscriber_clone);
    write_counter_line(
        output,
        "subscriber_set_build",
        &profile.subscriber_set_build,
    );
    write_counter_line(output, "order_clone", &profile.order_clone);
    write_counter_line(output, "subscriber_scan", &profile.subscriber_scan);
    write_counter_line(output, "context_build", &profile.context_build);
    write_counter_line(output, "feed_callback", &profile.feed_callback);
    write_counter_line(output, "feed_record_update", &profile.feed_record_update);
    write_counter_line(output, "dependency_total", &profile.dependency_total);
    write_counter_line(
        output,
        "dependency_order_clone",
        &profile.dependency_order_clone,
    );
    write_counter_line(output, "dependency_clone", &profile.dependency_clone);
    write_counter_line(
        output,
        "dependency_dirty_check",
        &profile.dependency_dirty_check,
    );
    write_counter_line(
        output,
        "dependency_value_context_build",
        &profile.dependency_value_context_build,
    );
    write_counter_line(
        output,
        "dependency_value_callback",
        &profile.dependency_value_callback,
    );
    write_counter_line(
        output,
        "dependency_value_record_update",
        &profile.dependency_value_record_update,
    );
    write_counter_line(
        output,
        "dependency_valid_context_build",
        &profile.dependency_valid_context_build,
    );
    write_counter_line(
        output,
        "dependency_valid_callback",
        &profile.dependency_valid_callback,
    );
    write_counter_line(
        output,
        "dependency_valid_record_update",
        &profile.dependency_valid_record_update,
    );
}

#[cfg(feature = "profiling")]
fn write_signal_counter_line(output: &mut String, label: &str, counter: &TimedCounter) {
    writeln!(
        output,
        "    {label}: count={} total={} avg={}",
        counter.count,
        format_duration(counter.total),
        counter
            .average_ns()
            .map(format_ns)
            .unwrap_or_else(|| "n/a".to_owned())
    )
    .expect("write to string");
}

#[cfg(feature = "profiling")]
fn format_duration(duration: Duration) -> String {
    format!("{:.3}ms", duration.as_secs_f64() * 1_000.0)
}

#[cfg(feature = "profiling")]
fn format_average(total: Duration, count: u64) -> String {
    if count == 0 {
        "n/a".to_owned()
    } else {
        format_ns(total.as_nanos() / u128::from(count))
    }
}

#[cfg(feature = "profiling")]
fn format_ns(ns: u128) -> String {
    if ns >= 1_000_000 {
        format!("{:.3}ms", ns as f64 / 1_000_000.0)
    } else if ns >= 1_000 {
        format!("{:.3}us", ns as f64 / 1_000.0)
    } else {
        format!("{ns}ns")
    }
}

/// Owns feed state and valuation signal state for normalized market-data packets.
///
/// Historical and live readers sit outside this type. They parse exchange-specific input and emit
/// `MarketDataPacket`s; `MarketDataEngine` applies every `MarketDataUpdate` in a packet to the
/// relevant `Feed`, dispatches feed callbacks to subscribed signals, and exposes the resulting
/// signal notifications to the mode-specific consumer such as a strategy runner or signal dump.
pub struct MarketDataEngine {
    pub valuation: ValuationRuntime,
    pub feeds: BTreeMap<InstrumentId, Feed>,
    #[cfg(feature = "profiling")]
    profile: MarketDataEngineProfile,
}

impl MarketDataEngine {
    pub fn new(
        valuation: ValuationRuntime,
        feed_instruments: impl IntoIterator<Item = InstrumentId>,
    ) -> Self {
        let mut engine = Self {
            valuation,
            feeds: BTreeMap::new(),
            #[cfg(feature = "profiling")]
            profile: MarketDataEngineProfile::default(),
        };
        for instrument in feed_instruments {
            engine.insert_empty_feed(instrument);
        }
        engine
    }

    #[cfg(feature = "profiling")]
    pub fn set_profiling_enabled(&mut self, enabled: bool) {
        self.profile.set_enabled(enabled);
        self.valuation.set_profiling_enabled(enabled);
    }

    #[cfg(feature = "profiling")]
    pub fn profiling_enabled(&self) -> bool {
        self.profile.enabled()
    }

    #[cfg(feature = "profiling")]
    pub fn reset_profile(&mut self) {
        let enabled = self.profile.enabled();
        self.profile = MarketDataEngineProfile::default();
        self.profile.set_enabled(enabled);
        self.valuation.reset_profile();
    }

    #[cfg(feature = "profiling")]
    pub fn profile(&self) -> &MarketDataEngineProfile {
        &self.profile
    }

    #[cfg(feature = "profiling")]
    pub fn profiling_summary(&self) -> String {
        self.profile.summary(self.valuation.profile())
    }

    pub fn from_signal_configs(
        configs: &[SignalConfig],
        feed_instruments: impl IntoIterator<Item = InstrumentId>,
        signal_registry: &SignalRegistry,
    ) -> Result<Self, ValuationBuildError> {
        Ok(Self::new(
            ValuationRuntime::from_configs(configs, signal_registry)?,
            feed_instruments,
        ))
    }

    fn insert_empty_feed(&mut self, instrument: InstrumentId) {
        let mut feed = Feed::new(instrument.clone());
        self.valuation.apply_feed_subscriptions(&mut feed);
        self.feeds.insert(instrument, feed);
    }

    pub fn from_signal_configs_and_feeds(
        configs: &[SignalConfig],
        feeds: &[FeedConfig],
        signal_registry: &SignalRegistry,
    ) -> Result<Self, ValuationBuildError> {
        Self::from_signal_configs(
            configs,
            feed_instruments_from_config(feeds),
            signal_registry,
        )
    }

    /// Apply every update in `packet` in order and return the emitted cycles.
    ///
    /// The caller is responsible for running the packet tail after the returned
    /// cycles have been consumed: [`Self::on_before_end_of_packet`] first so
    /// pre-reset Signals can observe packet-final impulse values, then
    /// [`Self::on_after_packet`] for after-packet impulse cleanup.
    pub fn on_packet(&mut self, packet: MarketDataPacket) -> Vec<MarketDataEngineCycle> {
        #[cfg(feature = "profiling")]
        let start = self.profile.enabled().then(Instant::now);
        let updates = packet.into_updates();
        #[cfg(feature = "profiling")]
        let update_count = updates.len();
        let cycles = updates
            .into_iter()
            .flat_map(|update| self.on_update(update))
            .collect();
        #[cfg(feature = "profiling")]
        if let Some(start) = start {
            self.profile.record_packet(update_count, start.elapsed());
        }
        cycles
    }

    pub fn on_update(&mut self, update: MarketDataUpdate) -> Vec<MarketDataEngineCycle> {
        let instrument = update.header.instrument.clone();
        match update.payload {
            MarketDataUpdatePayload::Snapshot(SnapshotUpdate::BookSnapshot(snapshot)) => {
                vec![self.on_book_snapshot(snapshot)]
            }
            MarketDataUpdatePayload::Level(LevelUpdate::BookUpdate(update)) => {
                vec![self.on_book_update(instrument, update)]
            }
            MarketDataUpdatePayload::Order(OrderUpdate::Add(AddOrderUpdate::Kuru(update))) => {
                vec![self.on_order_book_update(instrument, update.order_book_update)]
            }
            MarketDataUpdatePayload::Order(OrderUpdate::Add(AddOrderUpdate::BookUpdate(
                update,
            ))) => {
                vec![self.on_order_book_update(instrument, update)]
            }
            MarketDataUpdatePayload::Order(OrderUpdate::Change(ChangeOrderUpdate::BookUpdate(
                update,
            ))) => vec![self.on_order_book_update(instrument, update)],
            MarketDataUpdatePayload::Order(OrderUpdate::Cancel(CancelOrderUpdate::Kuru(
                update,
            ))) => vec![self.on_order_book_update(instrument, update.order_book_update)],
            MarketDataUpdatePayload::Order(OrderUpdate::Cancel(CancelOrderUpdate::BookUpdate(
                update,
            ))) => vec![self.on_order_book_update(instrument, update)],
            MarketDataUpdatePayload::TradeOrder(TradeOrderUpdate::Kuru(update)) => {
                vec![self.on_order_book_update(instrument.clone(), update.order_book_update)]
                    .into_iter()
                    .chain(self.on_trade_update(instrument, update.trade_update))
                    .collect()
            }
            MarketDataUpdatePayload::TradeOrder(TradeOrderUpdate::Perpl(update)) => {
                vec![self.on_order_book_update(instrument.clone(), update.order_book_update)]
                    .into_iter()
                    .chain(self.on_trade_update(instrument, update.trade_update))
                    .collect()
            }
            MarketDataUpdatePayload::PublicTrade(PublicTradeUpdate::TradeUpdate(update)) => {
                self.on_trade_update(instrument, update)
            }
            MarketDataUpdatePayload::AccountTrade(AccountTradeUpdate::TradeUpdate(update)) => {
                self.on_trade_update(instrument, update)
            }
            MarketDataUpdatePayload::OrderLifecycle(update) => match update {},
        }
    }

    pub fn on_trade_update(
        &mut self,
        instrument: impl Into<InstrumentId>,
        update: TradeUpdate,
    ) -> Vec<MarketDataEngineCycle> {
        let instrument = instrument.into();
        #[cfg(feature = "profiling")]
        let profiling_enabled = self.profile.enabled();
        #[cfg(feature = "profiling")]
        let update_start = profiling_enabled.then(Instant::now);
        #[cfg(feature = "profiling")]
        let feed_start = profiling_enabled.then(Instant::now);
        #[cfg(feature = "profiling")]
        let mut feed_mutate_elapsed: Option<Duration> = None;
        #[cfg(feature = "profiling")]
        let mut feed_clone_elapsed: Option<Duration> = None;
        let (feed, book_cleaned) = {
            let clean_book = trade_update_cleans_book(&instrument);
            let feed = self.feed_mut(instrument);
            #[cfg(feature = "profiling")]
            let mutate_start = profiling_enabled.then(Instant::now);
            let book_cleaned = clean_book && feed.apply_trade_impact(&update);
            #[cfg(feature = "profiling")]
            if let Some(mutate_start) = mutate_start {
                feed_mutate_elapsed = Some(mutate_start.elapsed());
            }
            #[cfg(feature = "profiling")]
            let clone_start = profiling_enabled.then(Instant::now);
            let feed = feed.clone();
            #[cfg(feature = "profiling")]
            if let Some(clone_start) = clone_start {
                feed_clone_elapsed = Some(clone_start.elapsed());
            }
            (feed, book_cleaned)
        };
        #[cfg(feature = "profiling")]
        if let Some(elapsed) = feed_mutate_elapsed {
            self.profile.feed_mutate.record(elapsed);
        }
        #[cfg(feature = "profiling")]
        if let Some(elapsed) = feed_clone_elapsed {
            self.profile.feed_clone.record(elapsed);
        }
        #[cfg(feature = "profiling")]
        if let Some(feed_start) = feed_start {
            let elapsed = feed_start.elapsed();
            self.profile.feed_apply.record(elapsed);
        }
        let feed_update = FeedTradeUpdate::new(feed.clone(), update);
        #[cfg(feature = "profiling")]
        let valuation_start = self.profile.enabled().then(Instant::now);
        let signal_notifications = self.valuation.on_trade_update(&feed_update);
        #[cfg(feature = "profiling")]
        if let Some(valuation_start) = valuation_start {
            self.profile
                .valuation_trade
                .record(valuation_start.elapsed());
        }
        #[cfg(feature = "profiling")]
        if let Some(update_start) = update_start {
            self.profile.trade_updates.record(update_start.elapsed());
        }
        let mut cycles = vec![MarketDataEngineCycle::Trade {
            update: feed_update.clone(),
            signal_notifications,
        }];

        if book_cleaned {
            let synthetic_update = FeedBookUpdate::synthetic(feed, feed_update.update.timestamp);
            #[cfg(feature = "profiling")]
            let valuation_start = self.profile.enabled().then(Instant::now);
            let signal_notifications = self.valuation.on_book_update(&synthetic_update);
            #[cfg(feature = "profiling")]
            if let Some(valuation_start) = valuation_start {
                self.profile
                    .valuation_book
                    .record(valuation_start.elapsed());
            }
            cycles.push(MarketDataEngineCycle::Book {
                update: synthetic_update,
                signal_notifications,
            });
        }

        cycles
    }

    pub fn on_book_snapshot(&mut self, snapshot: BookSnapshot) -> MarketDataEngineCycle {
        #[cfg(feature = "profiling")]
        let update_start = self.profile.enabled().then(Instant::now);
        #[cfg(feature = "profiling")]
        let feed_start = self.profile.enabled().then(Instant::now);
        let timestamp = snapshot.timestamp;
        let instrument = snapshot.instrument.clone();
        assert!(
            self.feeds.contains_key(&instrument),
            "market data feed {instrument} must be constructed at startup"
        );
        #[cfg(feature = "profiling")]
        let mutate_start = self.profile.enabled().then(Instant::now);
        let mut feed = Feed::from_levels(instrument, snapshot.bids, snapshot.asks);
        self.valuation.apply_feed_subscriptions(&mut feed);
        let update = BookUpdate::new(timestamp, Side::Buy, 0.0, 0.0, 0.0);
        #[cfg(feature = "profiling")]
        if let Some(mutate_start) = mutate_start {
            self.profile.feed_mutate.record(mutate_start.elapsed());
        }
        #[cfg(feature = "profiling")]
        let clone_start = self.profile.enabled().then(Instant::now);
        let feed_update = FeedBookUpdate::new(feed.clone(), update);
        #[cfg(feature = "profiling")]
        if let Some(clone_start) = clone_start {
            self.profile.feed_clone.record(clone_start.elapsed());
        }
        self.feeds.insert(feed.instrument().clone(), feed);
        #[cfg(feature = "profiling")]
        if let Some(feed_start) = feed_start {
            let elapsed = feed_start.elapsed();
            self.profile.feed_apply.record(elapsed);
        }
        #[cfg(feature = "profiling")]
        let valuation_start = self.profile.enabled().then(Instant::now);
        let signal_notifications = self.valuation.on_book_update(&feed_update);
        #[cfg(feature = "profiling")]
        if let Some(valuation_start) = valuation_start {
            self.profile
                .valuation_book
                .record(valuation_start.elapsed());
        }
        #[cfg(feature = "profiling")]
        if let Some(update_start) = update_start {
            self.profile.book_snapshots.record(update_start.elapsed());
        }
        MarketDataEngineCycle::Book {
            update: feed_update,
            signal_notifications,
        }
    }

    pub fn on_book_update(
        &mut self,
        instrument: impl Into<InstrumentId>,
        update: BookUpdate,
    ) -> MarketDataEngineCycle {
        let instrument = instrument.into();
        #[cfg(feature = "profiling")]
        let profiling_enabled = self.profile.enabled();
        #[cfg(feature = "profiling")]
        let update_start = profiling_enabled.then(Instant::now);
        #[cfg(feature = "profiling")]
        let feed_start = profiling_enabled.then(Instant::now);
        #[cfg(feature = "profiling")]
        let mut feed_mutate_elapsed: Option<Duration> = None;
        #[cfg(feature = "profiling")]
        let mut feed_clone_elapsed: Option<Duration> = None;
        let feed = {
            let feed = self.feed_mut(instrument);
            #[cfg(feature = "profiling")]
            let mutate_start = profiling_enabled.then(Instant::now);
            feed.apply_book_update(&update);
            #[cfg(feature = "profiling")]
            if let Some(mutate_start) = mutate_start {
                feed_mutate_elapsed = Some(mutate_start.elapsed());
            }
            #[cfg(feature = "profiling")]
            let clone_start = profiling_enabled.then(Instant::now);
            let feed = feed.clone();
            #[cfg(feature = "profiling")]
            if let Some(clone_start) = clone_start {
                feed_clone_elapsed = Some(clone_start.elapsed());
            }
            feed
        };
        #[cfg(feature = "profiling")]
        if let Some(elapsed) = feed_mutate_elapsed {
            self.profile.feed_mutate.record(elapsed);
        }
        #[cfg(feature = "profiling")]
        if let Some(elapsed) = feed_clone_elapsed {
            self.profile.feed_clone.record(elapsed);
        }
        #[cfg(feature = "profiling")]
        if let Some(feed_start) = feed_start {
            let elapsed = feed_start.elapsed();
            self.profile.feed_apply.record(elapsed);
        }
        let feed_update = FeedBookUpdate::new(feed, update);
        #[cfg(feature = "profiling")]
        let valuation_start = self.profile.enabled().then(Instant::now);
        let signal_notifications = self.valuation.on_book_update(&feed_update);
        #[cfg(feature = "profiling")]
        if let Some(valuation_start) = valuation_start {
            self.profile
                .valuation_book
                .record(valuation_start.elapsed());
        }
        #[cfg(feature = "profiling")]
        if let Some(update_start) = update_start {
            self.profile.book_updates.record(update_start.elapsed());
        }
        MarketDataEngineCycle::Book {
            update: feed_update,
            signal_notifications,
        }
    }

    pub fn on_order_book_update(
        &mut self,
        instrument: impl Into<InstrumentId>,
        update: OrderBookUpdate,
    ) -> MarketDataEngineCycle {
        let instrument = instrument.into();
        let book_update = update.book_update.clone();
        #[cfg(feature = "profiling")]
        let profiling_enabled = self.profile.enabled();
        #[cfg(feature = "profiling")]
        let update_start = profiling_enabled.then(Instant::now);
        #[cfg(feature = "profiling")]
        let feed_start = profiling_enabled.then(Instant::now);
        #[cfg(feature = "profiling")]
        let mut feed_mutate_elapsed: Option<Duration> = None;
        #[cfg(feature = "profiling")]
        let mut feed_clone_elapsed: Option<Duration> = None;
        let feed = {
            let feed = self.feed_mut(instrument);
            #[cfg(feature = "profiling")]
            let mutate_start = profiling_enabled.then(Instant::now);
            feed.apply_order_book_update(&update);
            #[cfg(feature = "profiling")]
            if let Some(mutate_start) = mutate_start {
                feed_mutate_elapsed = Some(mutate_start.elapsed());
            }
            #[cfg(feature = "profiling")]
            let clone_start = profiling_enabled.then(Instant::now);
            let feed = feed.clone();
            #[cfg(feature = "profiling")]
            if let Some(clone_start) = clone_start {
                feed_clone_elapsed = Some(clone_start.elapsed());
            }
            feed
        };
        #[cfg(feature = "profiling")]
        if let Some(elapsed) = feed_mutate_elapsed {
            self.profile.feed_mutate.record(elapsed);
        }
        #[cfg(feature = "profiling")]
        if let Some(elapsed) = feed_clone_elapsed {
            self.profile.feed_clone.record(elapsed);
        }
        #[cfg(feature = "profiling")]
        if let Some(feed_start) = feed_start {
            let elapsed = feed_start.elapsed();
            self.profile.feed_apply.record(elapsed);
        }
        let feed_update = FeedBookUpdate::new(feed, book_update);
        #[cfg(feature = "profiling")]
        let valuation_start = self.profile.enabled().then(Instant::now);
        let signal_notifications = self.valuation.on_book_update(&feed_update);
        #[cfg(feature = "profiling")]
        if let Some(valuation_start) = valuation_start {
            self.profile
                .valuation_book
                .record(valuation_start.elapsed());
        }
        #[cfg(feature = "profiling")]
        if let Some(update_start) = update_start {
            self.profile
                .order_book_updates
                .record(update_start.elapsed());
        }
        MarketDataEngineCycle::Book {
            update: feed_update,
            signal_notifications,
        }
    }

    pub fn on_after_packet(&mut self) -> Vec<SignalNotification> {
        #[cfg(feature = "profiling")]
        let start = self.profile.enabled().then(Instant::now);
        let notifications = self.valuation.on_after_packet();
        #[cfg(feature = "profiling")]
        if let Some(start) = start {
            let elapsed = start.elapsed();
            self.profile.after_packets.record(elapsed);
            self.profile.valuation_after_packet.record(elapsed);
        }
        notifications
    }

    pub fn on_before_end_of_packet(&mut self) -> Vec<SignalNotification> {
        self.valuation.on_before_end_of_packet()
    }

    pub fn signal_snapshot(&self, id: &SignalId) -> Option<SignalSnapshot> {
        self.valuation.signal_snapshot(id)
    }

    pub fn signal_snapshots(&self) -> BTreeMap<SignalId, SignalSnapshot> {
        self.valuation
            .topological_order()
            .iter()
            .filter_map(|id| {
                self.valuation
                    .signal_snapshot(id)
                    .map(|snapshot| (id.clone(), snapshot))
            })
            .collect()
    }

    pub fn aggregate_books(&self) -> BTreeMap<InstrumentId, BookEvent> {
        self.feeds
            .iter()
            .filter(|(_, feed)| feed.has_book_data())
            .map(|(instrument, feed)| (instrument.clone(), feed.to_book_event()))
            .collect()
    }

    fn feed_mut(&mut self, instrument: InstrumentId) -> &mut Feed {
        self.feeds.get_mut(&instrument).unwrap_or_else(|| {
            panic!("market data feed {instrument} must be constructed at startup")
        })
    }
}

pub struct StrategyEngine {
    pub market_data: MarketDataEngine,
    pub strategy: StrategyRuntime,
    pub order_manager: OrderManager,
    pub pnl_valuation: SignalId,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StrategyEngineCycle {
    pub signal_notifications: Vec<SignalNotification>,
    pub end_of_packet_signal_notifications: Vec<SignalNotification>,
    pub metrics: Option<StrategyMetrics>,
    pub order_intents: Vec<OrderIntent>,
    pub order_requests: Vec<OrderRequest>,
    pub action_records: Vec<ActionRecord>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StrategyEngineOrderEventCycle {
    pub applied_order_event: Option<OrderEvent>,
    pub metrics: Option<StrategyMetrics>,
    pub order_intents: Vec<OrderIntent>,
    pub order_requests: Vec<OrderRequest>,
    pub action_records: Vec<ActionRecord>,
    pub fill_record: Option<FillRecord>,
}

pub struct StrategyRunner<V, S> {
    pub engine: StrategyEngine,
    pub venue: V,
    pub post_trade_sink: S,
}

#[derive(Debug)]
pub enum StrategyRunnerError<SinkError> {
    Strategy(OrderManagerError),
    Venue(ExecutionError),
    PostTrade(SinkError),
}

impl<SinkError> From<OrderManagerError> for StrategyRunnerError<SinkError> {
    fn from(error: OrderManagerError) -> Self {
        Self::Strategy(error)
    }
}

impl<SinkError> From<ExecutionError> for StrategyRunnerError<SinkError> {
    fn from(error: ExecutionError) -> Self {
        Self::Venue(error)
    }
}

impl<V, S> StrategyRunner<V, S>
where
    V: ExecutionVenue,
    S: PostTradeSink,
{
    pub fn new(engine: StrategyEngine, venue: V, post_trade_sink: S) -> Self {
        Self {
            engine,
            venue,
            post_trade_sink,
        }
    }

    pub fn on_book_update(
        &mut self,
        instrument: impl Into<InstrumentId>,
        update: BookUpdate,
    ) -> Result<StrategyEngineCycle, StrategyRunnerError<S::Error>> {
        let cycle = self.engine.on_book_update(instrument, update)?;
        self.handle_market_data_cycle_outputs(&cycle)?;
        Ok(cycle)
    }

    pub fn on_trade_update(
        &mut self,
        instrument: impl Into<InstrumentId>,
        update: TradeUpdate,
    ) -> Result<StrategyEngineCycle, StrategyRunnerError<S::Error>> {
        let cycle = self.engine.on_trade_update(instrument, update)?;
        self.handle_market_data_cycle_outputs(&cycle)?;
        Ok(cycle)
    }

    pub fn on_market_data_packet(
        &mut self,
        packet: MarketDataPacket,
    ) -> Result<StrategyEngineCycle, StrategyRunnerError<S::Error>> {
        let cycle = self.engine.on_market_data_packet(packet)?;
        self.handle_market_data_cycle_outputs(&cycle)?;
        Ok(cycle)
    }

    pub fn on_market_data_packet_with_start_time(
        &mut self,
        packet: MarketDataPacket,
        start_ns: Timestamp,
    ) -> Result<StrategyEngineCycle, StrategyRunnerError<S::Error>> {
        let cycle = self
            .engine
            .on_market_data_packet_with_start_time(packet, start_ns)?;
        self.handle_market_data_cycle_outputs(&cycle)?;
        Ok(cycle)
    }

    pub fn on_order_event(
        &mut self,
        event: OrderEvent,
    ) -> Result<StrategyEngineOrderEventCycle, StrategyRunnerError<S::Error>> {
        let cycle = self.engine.on_order_event(event)?;
        self.handle_order_event_cycle_outputs(&cycle)?;
        Ok(cycle)
    }

    pub fn poll_venue(
        &mut self,
    ) -> Result<Vec<StrategyEngineOrderEventCycle>, StrategyRunnerError<S::Error>> {
        let mut cycles = Vec::new();
        for event in self.venue.poll() {
            cycles.push(self.on_order_event(event)?);
        }
        Ok(cycles)
    }

    fn handle_market_data_cycle_outputs(
        &mut self,
        cycle: &StrategyEngineCycle,
    ) -> Result<(), StrategyRunnerError<S::Error>> {
        self.send_requests(&cycle.order_requests)?;
        self.write_action_records(&cycle.action_records)?;
        Ok(())
    }

    fn handle_order_event_cycle_outputs(
        &mut self,
        cycle: &StrategyEngineOrderEventCycle,
    ) -> Result<(), StrategyRunnerError<S::Error>> {
        if let Some(fill_record) = &cycle.fill_record {
            self.post_trade_sink
                .write_fill(fill_record.clone())
                .map_err(StrategyRunnerError::PostTrade)?;
        }
        self.send_requests(&cycle.order_requests)?;
        self.write_action_records(&cycle.action_records)?;
        Ok(())
    }

    fn send_requests(
        &mut self,
        requests: &[OrderRequest],
    ) -> Result<(), StrategyRunnerError<S::Error>> {
        for request in requests {
            self.venue.send(request.clone())?;
        }
        Ok(())
    }

    fn write_action_records(
        &mut self,
        records: &[ActionRecord],
    ) -> Result<(), StrategyRunnerError<S::Error>> {
        for record in records {
            self.post_trade_sink
                .write_action(record.clone())
                .map_err(StrategyRunnerError::PostTrade)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum StrategyEngineBuildError {
    Strategy(StrategyBuildError),
    Valuation(ValuationBuildError),
    MissingPnlValuation,
    UnknownPnlValuation(SignalId),
}

impl fmt::Display for StrategyEngineBuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Strategy(error) => error.fmt(f),
            Self::Valuation(error) => error.fmt(f),
            Self::MissingPnlValuation => write!(
                f,
                "missing PnL valuation: set RuntimeBuildOptions::pnl_valuation or configure at least one Actor valuation"
            ),
            Self::UnknownPnlValuation(signal) => {
                write!(f, "unknown PnL valuation signal {signal}")
            }
        }
    }
}

impl std::error::Error for StrategyEngineBuildError {}

impl From<StrategyBuildError> for StrategyEngineBuildError {
    fn from(error: StrategyBuildError) -> Self {
        Self::Strategy(error)
    }
}

impl From<ValuationBuildError> for StrategyEngineBuildError {
    fn from(error: ValuationBuildError) -> Self {
        Self::Valuation(error)
    }
}

impl StrategyEngine {
    pub fn from_config(
        config: &StrategyConfig,
        options: &RuntimeBuildOptions,
        signal_registry: &SignalRegistry,
    ) -> Result<Self, StrategyEngineBuildError> {
        let market_data = MarketDataEngine::from_signal_configs_and_feeds(
            &config.signals,
            &config.feeds,
            signal_registry,
        )?;
        let strategy = StrategyRuntime::from_config(config, options)?;
        let pnl_valuation = pnl_valuation_for_config(config, options)?;
        if market_data.signal_snapshot(&pnl_valuation).is_none() {
            return Err(StrategyEngineBuildError::UnknownPnlValuation(pnl_valuation));
        }

        Ok(Self {
            market_data,
            strategy,
            order_manager: OrderManager::new(options.strategy_id.clone()),
            pnl_valuation,
        })
    }

    pub fn on_book_update(
        &mut self,
        instrument: impl Into<InstrumentId>,
        update: BookUpdate,
    ) -> Result<StrategyEngineCycle, OrderManagerError> {
        self.on_market_data_packet(MarketDataPacket::book_update(instrument, update))
    }

    pub fn on_trade_update(
        &mut self,
        instrument: impl Into<InstrumentId>,
        update: TradeUpdate,
    ) -> Result<StrategyEngineCycle, OrderManagerError> {
        self.on_market_data_packet(MarketDataPacket::trade_update(instrument, update))
    }

    pub fn on_market_data_packet(
        &mut self,
        packet: MarketDataPacket,
    ) -> Result<StrategyEngineCycle, OrderManagerError> {
        let timestamp = packet.timestamp();
        let signal_notifications = flatten_signal_notifications(self.market_data.on_packet(packet));
        let mut strategy_cycle = self.collect_cycle(signal_notifications, timestamp, false)?;
        self.collect_end_of_packet_cycle(timestamp, &mut strategy_cycle)?;
        Ok(strategy_cycle)
    }

    pub fn warm_up_market_data_packet(&mut self, packet: MarketDataPacket) -> StrategyEngineCycle {
        let signal_notifications = flatten_signal_notifications(self.market_data.on_packet(packet));
        let end_of_packet_signal_notifications = self.market_data.on_before_end_of_packet();
        self.market_data.on_after_packet();
        StrategyEngineCycle {
            signal_notifications,
            end_of_packet_signal_notifications,
            metrics: None,
            order_intents: Vec::new(),
            order_requests: Vec::new(),
            action_records: Vec::new(),
        }
    }

    pub fn on_market_data_packet_with_start_time(
        &mut self,
        packet: MarketDataPacket,
        start_ns: Timestamp,
    ) -> Result<StrategyEngineCycle, OrderManagerError> {
        if packet.timestamp() < start_ns {
            Ok(self.warm_up_market_data_packet(packet))
        } else {
            let timestamp = packet.timestamp();
            let force_actor_evaluation = !self.strategy.state.launch_fair_value_initialized;
            let signal_notifications =
                flatten_signal_notifications(self.market_data.on_packet(packet));
            let mut strategy_cycle =
                self.collect_cycle(signal_notifications, timestamp, force_actor_evaluation)?;
            self.collect_end_of_packet_cycle(timestamp, &mut strategy_cycle)?;
            Ok(strategy_cycle)
        }
    }

    pub fn on_order_event(
        &mut self,
        event: OrderEvent,
    ) -> Result<StrategyEngineOrderEventCycle, OrderManagerError> {
        let timestamp = event.timestamp();
        let applied_order_event = self.order_manager.apply_order_event(event)?;
        let mut order_intents = Vec::new();
        let mut order_requests = Vec::new();
        let mut action_records = Vec::new();
        let mut fill_record = None;
        if let Some(OrderEvent::Filled {
            side,
            price,
            quantity,
            fee_quote,
            ..
        }) = &applied_order_event
        {
            self.strategy
                .state
                .apply_fill(Fill::new(*side, *price, *quantity, *fee_quote));
        }
        self.strategy.sync_resting_orders(&self.order_manager);
        if let Some(applied_order_event) = &applied_order_event {
            let client_order_id = applied_order_event.client_order_id();
            let Some(order) = self.order_manager.live_order(client_order_id) else {
                return Err(OrderManagerError::UnknownOrder(client_order_id.clone()));
            };
            let order = order.clone();
            fill_record = self.fill_record_for(applied_order_event, &order);
            let actor_order_event = actor_order_event_from_execution(applied_order_event, &order);
            let fair_values = self.signal_snapshots();
            order_intents = self.strategy.collect_actor_intents_from_order_event(
                &fair_values,
                &self.aggregate_books(),
                &actor_order_event,
            );
            order_requests = self
                .order_manager
                .apply_intents(order_intents.clone(), timestamp)?;
            action_records = self.action_records_for_requests(&order_requests, &fair_values);
            self.strategy.sync_resting_orders(&self.order_manager);
        }
        let metrics = self.mark_to_fair_value();
        Ok(StrategyEngineOrderEventCycle {
            applied_order_event,
            metrics,
            order_intents,
            order_requests,
            action_records,
            fill_record,
        })
    }

    fn collect_cycle(
        &mut self,
        signal_notifications: Vec<SignalNotification>,
        timestamp: Timestamp,
        force_actor_evaluation: bool,
    ) -> Result<StrategyEngineCycle, OrderManagerError> {
        let prior_mode = self.strategy.state.mode;
        let fair_values = self.signal_snapshots();
        let metrics = self.mark_to_fair_value_from(&fair_values);
        let force_all = force_actor_evaluation || self.strategy.state.mode != prior_mode;
        self.strategy.sync_resting_orders(&self.order_manager);
        let order_intents = self.strategy.collect_actor_intents_from_updates(
            &fair_values,
            &self.aggregate_books(),
            &signal_notifications,
            force_all,
        );
        let order_requests = self
            .order_manager
            .apply_intents(order_intents.clone(), timestamp)?;
        let action_records = self.action_records_for_requests(&order_requests, &fair_values);
        self.strategy.sync_resting_orders(&self.order_manager);

        Ok(StrategyEngineCycle {
            signal_notifications,
            end_of_packet_signal_notifications: Vec::new(),
            metrics,
            order_intents,
            order_requests,
            action_records,
        })
    }

    fn collect_end_of_packet_cycle(
        &mut self,
        timestamp: Timestamp,
        cycle: &mut StrategyEngineCycle,
    ) -> Result<(), OrderManagerError> {
        let signal_notifications = self.market_data.on_before_end_of_packet();
        if !signal_notifications.is_empty() {
            let fair_values = self.signal_snapshots();
            self.strategy.sync_resting_orders(&self.order_manager);
            let order_intents = self
                .strategy
                .collect_actor_intents_from_end_of_packet_updates(
                    &fair_values,
                    &self.aggregate_books(),
                    &signal_notifications,
                );
            let order_requests = self
                .order_manager
                .apply_intents(order_intents.clone(), timestamp)?;
            let action_records = self.action_records_for_requests(&order_requests, &fair_values);
            self.strategy.sync_resting_orders(&self.order_manager);

            cycle.order_intents.extend(order_intents);
            cycle.order_requests.extend(order_requests);
            cycle.action_records.extend(action_records);
        }

        cycle.end_of_packet_signal_notifications = signal_notifications;
        self.market_data.on_after_packet();
        Ok(())
    }

    fn mark_to_fair_value(&mut self) -> Option<StrategyMetrics> {
        let fair_values = self.signal_snapshots();
        self.mark_to_fair_value_from(&fair_values)
    }

    fn mark_to_fair_value_from(
        &mut self,
        fair_values: &BTreeMap<SignalId, SignalSnapshot>,
    ) -> Option<StrategyMetrics> {
        fair_values
            .get(&self.pnl_valuation)
            .and_then(|snapshot| self.strategy.state.mark_to_fair_value(snapshot))
    }

    fn signal_snapshots(&self) -> BTreeMap<SignalId, SignalSnapshot> {
        self.market_data.signal_snapshots()
    }

    fn aggregate_books(&self) -> BTreeMap<InstrumentId, BookEvent> {
        self.market_data.aggregate_books()
    }

    fn action_records_for_requests(
        &self,
        requests: &[OrderRequest],
        fair_values: &BTreeMap<SignalId, SignalSnapshot>,
    ) -> Vec<ActionRecord> {
        let books = self.aggregate_books();
        requests
            .iter()
            .filter_map(|request| {
                self.decision_context_for_request(request, fair_values, &books)
                    .map(|context| ActionRecord::from_order_request(request, context))
            })
            .collect()
    }

    fn fill_record_for(&self, event: &OrderEvent, order: &LiveOrder) -> Option<FillRecord> {
        let fair_values = self.signal_snapshots();
        let books = self.aggregate_books();
        let context = self.decision_context_for_order(order, &fair_values, &books)?;
        FillRecord::from_order_event(event, order, context)
    }

    fn decision_context_for_request(
        &self,
        request: &OrderRequest,
        fair_values: &BTreeMap<SignalId, SignalSnapshot>,
        books: &BTreeMap<InstrumentId, BookEvent>,
    ) -> Option<DecisionContextRecord> {
        match request {
            OrderRequest::Submit(request) => self.decision_context_for_actor(
                &request.actor_id,
                &request.instrument,
                fair_values,
                books,
            ),
            OrderRequest::Cancel(request) => self.decision_context_for_actor(
                &request.actor_id,
                &request.instrument,
                fair_values,
                books,
            ),
        }
    }

    fn decision_context_for_order(
        &self,
        order: &LiveOrder,
        fair_values: &BTreeMap<SignalId, SignalSnapshot>,
        books: &BTreeMap<InstrumentId, BookEvent>,
    ) -> Option<DecisionContextRecord> {
        self.decision_context_for_actor(&order.actor_id, &order.instrument, fair_values, books)
    }

    fn decision_context_for_actor(
        &self,
        actor_id: &ActorId,
        instrument: &InstrumentId,
        fair_values: &BTreeMap<SignalId, SignalSnapshot>,
        books: &BTreeMap<InstrumentId, BookEvent>,
    ) -> Option<DecisionContextRecord> {
        let slot = self.strategy.actor_slot(actor_id, instrument)?;
        let fair_value = fair_values.get(&slot.valuation)?;
        let book = books.get(instrument)?;
        Some(
            DecisionContextRecord::new(
                self.order_manager.strategy_id().clone(),
                slot.actor_type.clone(),
                self.strategy.state.mode,
                self.strategy.state.position(),
                slot.valuation.clone(),
                fair_value,
                book,
            )
            .with_top_level_signals(vec![SignalRecord::from_snapshot(
                slot.valuation.clone(),
                fair_value,
            )]),
        )
    }
}

fn feed_instruments_from_config(feeds: &[FeedConfig]) -> Vec<InstrumentId> {
    feeds
        .iter()
        .filter_map(|feed| {
            feed.params
                .get("instrument")
                .and_then(Value::as_str)
                .map(InstrumentId::from)
        })
        .collect()
}

fn trade_update_cleans_book(instrument: &InstrumentId) -> bool {
    matches!(
        instrument
            .as_str()
            .split_once('.')
            .map(|(exchange, _)| exchange),
        Some("BINANCE" | "BYBIT" | "LIGHTER" | "OKX")
    )
}

#[derive(Clone, Debug, PartialEq)]
pub enum StrategyBuildError {
    MissingField {
        owner: String,
        field: &'static str,
    },
    InvalidNumericField {
        owner: String,
        field: &'static str,
    },
    UnknownActorType {
        owner: String,
        actor_type: String,
    },
    UnknownValuationSignal {
        owner: String,
        valuation: SignalId,
    },
    InvalidTickSize {
        instrument: InstrumentId,
        tick_size: f64,
    },
}

impl fmt::Display for StrategyBuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingField { owner, field } => {
                write!(f, "{owner}.{field}: missing required field")
            }
            Self::InvalidNumericField { owner, field } => {
                write!(f, "{owner}.{field}: must be a finite number")
            }
            Self::UnknownActorType { owner, actor_type } => {
                write!(f, "{owner}.type: unknown actor type {actor_type}")
            }
            Self::UnknownValuationSignal { owner, valuation } => {
                write!(f, "{owner}.valuation: unknown signal {valuation}")
            }
            Self::InvalidTickSize {
                instrument,
                tick_size,
            } => {
                write!(
                    f,
                    "{instrument}: tick size must be positive and finite, got {tick_size}"
                )
            }
        }
    }
}

impl std::error::Error for StrategyBuildError {}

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
                if let Some(intent) = self.gate_short_capacity(intent, projected_sell_quantity) {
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

fn drawdown_params_from_config(config: &PnlMonitorParams) -> DrawdownParams {
    DrawdownParams::new(
        config.drawdown_reduce.unwrap_or(0.0),
        config.drawdown_shutdown.unwrap_or(0.0),
    )
}

fn pnl_valuation_for_config(
    config: &StrategyConfig,
    options: &RuntimeBuildOptions,
) -> Result<SignalId, StrategyEngineBuildError> {
    if let Some(pnl_valuation) = &options.pnl_valuation {
        return Ok(pnl_valuation.clone());
    }

    config
        .actors
        .iter()
        .find_map(|actor| actor.valuation.clone())
        .ok_or(StrategyEngineBuildError::MissingPnlValuation)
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
        "Quoter" => Box::new(algo_mm_actors::Quoter::new(
            params,
            required_numeric_param(&config.params, &actor_owner(config, index), "prop_maintain")?,
        )),
        "Aggressor" => Box::new(algo_mm_actors::Aggressor::new(params)),
        _ => {
            return Err(StrategyBuildError::UnknownActorType { owner, actor_type });
        }
    };

    Ok(ActorSlot::new(actor, valuation, instrument, tick_size).with_actor_type(actor_type))
}

fn actor_order_event_from_execution(event: &OrderEvent, order: &LiveOrder) -> ActorOrderEvent {
    ActorOrderEvent {
        timestamp: event.timestamp(),
        client_order_id: event.client_order_id().clone(),
        actor_id: order.actor_id.clone(),
        instrument: order.instrument.clone(),
        side: order.side,
        status: actor_order_status(order.status),
        remaining_quantity: order.remaining_quantity,
        filled_quantity: order.filled_quantity,
        event: actor_order_event_kind(event),
    }
}

fn actor_order_event_kind(event: &OrderEvent) -> ActorOrderEventKind {
    match event {
        OrderEvent::Accepted { .. } => ActorOrderEventKind::Accepted,
        OrderEvent::Rejected { reason, .. } => ActorOrderEventKind::Rejected {
            reason: reason.clone(),
        },
        OrderEvent::CancelAccepted { .. } => ActorOrderEventKind::CancelAccepted,
        OrderEvent::CancelRejected { reason, .. } => ActorOrderEventKind::CancelRejected {
            reason: reason.clone(),
        },
        OrderEvent::Filled {
            fill_id,
            price,
            quantity,
            fee_quote,
            ..
        } => ActorOrderEventKind::Filled {
            fill_id: fill_id.clone(),
            price: *price,
            quantity: *quantity,
            fee_quote: *fee_quote,
        },
        OrderEvent::Expired { .. } => ActorOrderEventKind::Expired,
    }
}

fn actor_order_status(status: OrderStatus) -> ActorOrderStatus {
    match status {
        OrderStatus::PendingSubmit => ActorOrderStatus::PendingSubmit,
        OrderStatus::Live => ActorOrderStatus::Live,
        OrderStatus::PartiallyFilled => ActorOrderStatus::PartiallyFilled,
        OrderStatus::Filled => ActorOrderStatus::Filled,
        OrderStatus::PendingCancel => ActorOrderStatus::PendingCancel,
        OrderStatus::Canceled => ActorOrderStatus::Canceled,
        OrderStatus::Rejected => ActorOrderStatus::Rejected,
        OrderStatus::Expired => ActorOrderStatus::Expired,
    }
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

fn side_reduces_position(side: Side, position: f64) -> bool {
    match side {
        Side::Buy => position < 0.0,
        Side::Sell => position > 0.0,
    }
}

fn threshold_enabled(value: f64) -> bool {
    value > 0.0
}

fn flatten_signal_notifications(cycles: Vec<MarketDataEngineCycle>) -> Vec<SignalNotification> {
    let mut notifications = Vec::new();
    for cycle in cycles {
        match cycle {
            MarketDataEngineCycle::Book {
                signal_notifications,
                ..
            }
            | MarketDataEngineCycle::Trade {
                signal_notifications,
                ..
            } => notifications.extend(signal_notifications),
        }
    }
    notifications
}

#[cfg(test)]
mod tests {
    use super::*;
    use algo_mm_actors::{Actor, ActorContext, ActorParams, Aggressor, Quoter};
    use algo_mm_core::{ActorId, BookLevel, ClientOrderId, OrderType, TimeInForce, VenueOrderId};
    use algo_mm_execution::RecordingExecutionVenue;
    use algo_mm_feed::BookOrder;
    use algo_mm_post_trade::{ActionType, InMemoryPostTradeSink, PostTradeRecord};
    use algo_mm_valuation::{SignalNotification, SignalUpdate, SignalValue};

    #[test]
    fn computes_position_and_pnl_from_process_launch() {
        let state = StrategyState::new(-50_000.0, 5.0, DrawdownParams::new(500.0, 1500.0));

        assert_eq!(state.position(), -50_000.0);
        assert_eq!(state.pnl(5.0), 0.0);
        assert_eq!(state.pnl(5.50), -25_000.0);
    }

    #[test]
    fn first_valid_fair_value_initializes_launch_mark() {
        let mut state =
            StrategyState::waiting_for_initial_fair_value(-50_000.0, DrawdownParams::new(0.0, 0.0));

        assert!(!state.launch_fair_value_initialized);
        assert_eq!(state.mark_to_fair_value(&fair_value(5.0, false)), None);
        assert_eq!(state.mode, StrategyMode::Normal);

        let initial = state.mark_to_fair_value(&fair_value(5.0, true)).unwrap();
        assert!(state.launch_fair_value_initialized);
        assert_eq!(state.starting_position_fair_value, 5.0);
        assert_eq!(initial.pnl, 0.0);

        let repriced = state.mark_to_fair_value(&fair_value(5.50, true)).unwrap();
        assert_eq!(repriced.pnl, -25_000.0);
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
            "Midpoint:fair",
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
            "Midpoint:fair",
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
            "Midpoint:fair",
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

    #[test]
    fn actor_value_callbacks_run_before_actor_validity_callbacks() {
        let mut runtime = StrategyRuntime::new(flat_state(DrawdownParams::new(500.0, 1500.0)));
        runtime.add_actor(ActorSlot::new(
            Box::new(ProbeActor::new("Actor:probe")),
            "Midpoint:fair",
            "KURU.MONUSDC",
            0.01,
        ));
        let fair_values =
            BTreeMap::from([(SignalId::from("Midpoint:fair"), fair_value(100.0, true))]);
        let notifications = [SignalNotification {
            id: SignalId::from("Midpoint:fair"),
            update: SignalUpdate {
                value_dirty: true,
                validity_changed: true,
            },
        }];

        assert_eq!(
            runtime.collect_actor_intents_from_updates(
                &fair_values,
                &books(),
                &notifications,
                false
            ),
            vec![
                OrderIntent::Cancel {
                    actor_id: ActorId::from("Actor:probe"),
                    instrument: InstrumentId::from("KURU.MONUSDC"),
                    side: Side::Buy,
                },
                OrderIntent::Cancel {
                    actor_id: ActorId::from("Actor:probe"),
                    instrument: InstrumentId::from("KURU.MONUSDC"),
                    side: Side::Sell,
                },
            ]
        );
    }

    #[test]
    fn actor_end_of_packet_signal_changes_use_dedicated_callback() {
        let mut runtime = StrategyRuntime::new(flat_state(DrawdownParams::new(500.0, 1500.0)));
        runtime.add_actor(ActorSlot::new(
            Box::new(ProbeActor::new("Actor:probe")),
            "Midpoint:fair",
            "KURU.MONUSDC",
            0.01,
        ));
        let fair_values =
            BTreeMap::from([(SignalId::from("Midpoint:fair"), fair_value(100.0, true))]);
        let notifications = [SignalNotification {
            id: SignalId::from("Midpoint:fair"),
            update: SignalUpdate {
                value_dirty: true,
                validity_changed: false,
            },
        }];

        assert_eq!(
            runtime.collect_actor_intents_from_end_of_packet_updates(
                &fair_values,
                &books(),
                &notifications,
            ),
            vec![OrderIntent::CancelAllForActor {
                actor_id: ActorId::from("Actor:probe"),
                instrument: InstrumentId::from("KURU.MONUSDC"),
            }]
        );
    }

    #[test]
    fn runtime_routes_order_events_to_owner_actor() {
        let mut runtime = StrategyRuntime::new(flat_state(DrawdownParams::new(500.0, 1500.0)));
        runtime.add_actor(ActorSlot::new(
            Box::new(ProbeActor::new("Actor:probe")),
            "Midpoint:fair",
            "KURU.MONUSDC",
            0.01,
        ));
        let fair_values =
            BTreeMap::from([(SignalId::from("Midpoint:fair"), fair_value(100.0, true))]);
        let event = ActorOrderEvent {
            timestamp: 42,
            client_order_id: ClientOrderId::from("Strategy:test|Actor:probe|buy|1"),
            actor_id: ActorId::from("Actor:probe"),
            instrument: InstrumentId::from("KURU.MONUSDC"),
            side: Side::Buy,
            status: ActorOrderStatus::PartiallyFilled,
            remaining_quantity: 5.0,
            filled_quantity: 5.0,
            event: ActorOrderEventKind::Filled {
                fill_id: "fill-1".to_owned(),
                price: 99.0,
                quantity: 5.0,
                fee_quote: 0.01,
            },
        };

        assert_eq!(
            runtime.collect_actor_intents_from_order_event(&fair_values, &books(), &event),
            vec![OrderIntent::SubmitIoc {
                actor_id: ActorId::from("Actor:probe"),
                instrument: InstrumentId::from("KURU.MONUSDC"),
                side: Side::Sell,
                limit_price: 100.0,
                quantity: 1.0,
            }]
        );

        let mut other_actor_event = event;
        other_actor_event.actor_id = ActorId::from("Actor:other");
        assert!(
            runtime
                .collect_actor_intents_from_order_event(&fair_values, &books(), &other_actor_event)
                .is_empty()
        );
    }

    #[test]
    fn market_data_engine_processes_snapshot_packets() {
        let configs = [SignalConfig {
            id: Some(SignalId::from("Midpoint:spot")),
            signal_type: Some("Midpoint".to_owned()),
            params: Map::from_iter([(
                "instrument".to_owned(),
                Value::String("KURU.MONUSDC".to_owned()),
            )]),
        }];
        let mut engine = MarketDataEngine::from_signal_configs(
            &configs,
            vec![InstrumentId::from("KURU.MONUSDC")],
            &SignalRegistry::with_builtins(),
        )
        .unwrap();

        let cycles = engine.on_packet(MarketDataPacket::book_snapshot(BookSnapshot::new(
            123,
            "KURU.MONUSDC",
            vec![FeedBookLevel::new(
                99.0,
                vec![BookOrder::new("bid-1", 4.0), BookOrder::new("bid-2", 6.0)],
            )],
            vec![BookLevel::new(101.0, 11.0)],
        )));

        assert_eq!(cycles.len(), 1);
        assert_eq!(cycles[0].timestamp(), 123);
        assert_eq!(
            engine.signal_snapshot(&SignalId::from("Midpoint:spot")),
            Some(SignalSnapshot {
                value: SignalValue::Number(100.0),
                is_valid: true,
            })
        );
        assert_eq!(
            engine
                .aggregate_books()
                .get(&InstrumentId::from("KURU.MONUSDC"))
                .unwrap()
                .best_bid(),
            Some(BookLevel::new(99.0, 10.0))
        );
        assert_eq!(
            engine
                .feeds
                .get(&InstrumentId::from("KURU.MONUSDC"))
                .unwrap()
                .buy_book()
                .levels()[0]
                .orders,
            vec![BookOrder::new("bid-1", 4.0), BookOrder::new("bid-2", 6.0)]
        );
    }

    #[test]
    fn market_data_engine_processes_each_update_in_a_packet() {
        let configs = [SignalConfig {
            id: Some(SignalId::from("Midpoint:spot")),
            signal_type: Some("Midpoint".to_owned()),
            params: Map::from_iter([(
                "instrument".to_owned(),
                Value::String("KURU.MONUSDC".to_owned()),
            )]),
        }];
        let mut engine = MarketDataEngine::from_signal_configs(
            &configs,
            vec![InstrumentId::from("KURU.MONUSDC")],
            &SignalRegistry::with_builtins(),
        )
        .unwrap();

        let packet = MarketDataPacket::new(vec![
            MarketDataUpdate::book_update(
                "KURU.MONUSDC",
                BookUpdate::new(7, Side::Buy, 99.0, 0.0, 10.0),
            ),
            MarketDataUpdate::book_update(
                "KURU.MONUSDC",
                BookUpdate::new(7, Side::Sell, 101.0, 0.0, 10.0),
            ),
            MarketDataUpdate::trade_update(
                "KURU.MONUSDC",
                TradeUpdate::new(7, Side::Buy, 100.0, 1.0),
            ),
        ]);

        let cycles = engine.on_packet(packet);
        assert_eq!(cycles.len(), 3);
        assert!(cycles.iter().all(|cycle| cycle.timestamp() == 7));
        assert!(matches!(cycles[0], MarketDataEngineCycle::Book { .. }));
        assert!(matches!(cycles[1], MarketDataEngineCycle::Book { .. }));
        assert!(matches!(cycles[2], MarketDataEngineCycle::Trade { .. }));
        assert_eq!(
            engine.signal_snapshot(&SignalId::from("Midpoint:spot")),
            Some(SignalSnapshot {
                value: SignalValue::Number(100.0),
                is_valid: true,
            })
        );
    }

    #[test]
    fn market_data_engine_cleans_supported_feed_books_on_trade_with_synthetic_book_cycle() {
        let instrument = InstrumentId::from("BINANCE.MONUSDTP");
        let signal_id = SignalId::from("BookField:ask_quantity");
        let configs = [SignalConfig {
            id: Some(signal_id.clone()),
            signal_type: Some("BookField".to_owned()),
            params: Map::from_iter([
                (
                    "instrument".to_owned(),
                    Value::String(instrument.to_string()),
                ),
                ("side".to_owned(), Value::String("ask".to_owned())),
                ("field".to_owned(), Value::String("quantity".to_owned())),
                ("level".to_owned(), Value::from(0)),
            ]),
        }];
        let mut engine = MarketDataEngine::from_signal_configs(
            &configs,
            vec![instrument.clone()],
            &SignalRegistry::with_builtins(),
        )
        .unwrap();

        engine.on_packet(MarketDataPacket::book_snapshot(BookSnapshot::new(
            1,
            instrument.clone(),
            vec![FeedBookLevel::aggregate(100.0, 2.0)],
            vec![FeedBookLevel::aggregate(101.0, 3.0)],
        )));
        assert_eq!(
            engine.signal_snapshot(&signal_id),
            Some(SignalSnapshot {
                value: SignalValue::Number(3.0),
                is_valid: true,
            })
        );

        let cycles = engine.on_packet(MarketDataPacket::trade_update(
            instrument.clone(),
            TradeUpdate::new(2, Side::Buy, 101.0, 1.25),
        ));

        assert_eq!(cycles.len(), 2);
        let MarketDataEngineCycle::Trade {
            update,
            signal_notifications,
        } = &cycles[0]
        else {
            panic!("expected trade cycle, got {:?}", cycles[0]);
        };
        assert_eq!(update.feed.sell_book().quantity_at(101.0), 1.75);
        assert!(signal_notifications.is_empty());
        let MarketDataEngineCycle::Book {
            update,
            signal_notifications,
        } = &cycles[1]
        else {
            panic!("expected synthetic book cycle, got {:?}", cycles[1]);
        };
        assert!(update.is_synthetic);
        assert!(update.update.is_none());
        assert_eq!(update.timestamp, 2);
        assert_eq!(update.feed.sell_book().quantity_at(101.0), 1.75);
        assert_eq!(signal_notifications.len(), 1);
        assert_eq!(
            engine.signal_snapshot(&signal_id),
            Some(SignalSnapshot {
                value: SignalValue::Number(1.75),
                is_valid: true,
            })
        );
        assert_eq!(
            engine
                .feeds
                .get(&instrument)
                .unwrap()
                .sell_book()
                .quantity_at(101.0),
            1.75
        );
    }

    #[test]
    fn market_data_engine_does_not_clean_unsupported_feed_books_on_trade() {
        let instrument = InstrumentId::from("COINBASE.MONUSD");
        let mut engine = MarketDataEngine::from_signal_configs(
            &[],
            vec![instrument.clone()],
            &SignalRegistry::with_builtins(),
        )
        .unwrap();

        engine.on_packet(MarketDataPacket::book_snapshot(BookSnapshot::new(
            1,
            instrument.clone(),
            vec![FeedBookLevel::aggregate(100.0, 2.0)],
            vec![FeedBookLevel::aggregate(101.0, 3.0)],
        )));

        let cycles = engine.on_packet(MarketDataPacket::trade_update(
            instrument.clone(),
            TradeUpdate::new(2, Side::Buy, 101.0, 1.25),
        ));

        assert_eq!(cycles.len(), 1);
        let MarketDataEngineCycle::Trade { update, .. } = &cycles[0] else {
            panic!("expected trade cycle, got {:?}", cycles[0]);
        };
        assert_eq!(update.feed.sell_book().quantity_at(101.0), 3.0);
        assert_eq!(
            engine
                .feeds
                .get(&instrument)
                .unwrap()
                .sell_book()
                .quantity_at(101.0),
            3.0
        );
    }

    #[test]
    #[should_panic(expected = "MarketDataPacket updates must share a timestamp")]
    fn market_data_packet_rejects_mixed_timestamps() {
        MarketDataPacket::new(vec![
            MarketDataUpdate::book_update(
                "KURU.MONUSDC",
                BookUpdate::new(1, Side::Buy, 99.0, 0.0, 1.0),
            ),
            MarketDataUpdate::book_update(
                "KURU.MONUSDC",
                BookUpdate::new(2, Side::Buy, 99.0, 1.0, 2.0),
            ),
        ]);
    }

    #[test]
    fn from_config_builds_runtime_with_actor_valuations() {
        let config = StrategyConfig::from_json(
            r#"
            {
              "actors": [
                {
                  "id": "Quoter:json",
                  "type": "Quoter",
                  "valuation": "Midpoint:fair",
                  "instrument": "KURU.MONUSDC",
                  "quantity": 1000,
                  "max_position": 100000,
                  "baseline_edge_bps": 2,
                  "prop_skew_entry": 0.5,
                  "prop_skew_exit": 0.25,
                  "prop_maintain": 0.3
                },
                {
                  "id": "Aggressor:json",
                  "type": "Aggressor",
                  "valuation": "Midpoint:fair",
                  "instrument": "KURU.MONUSDC",
                  "quantity": 1000,
                  "max_position": 100000,
                  "baseline_edge_bps": 1,
                  "prop_skew_entry": 0.3,
                  "prop_skew_exit": 0.15
                }
              ],
              "signals": [
                {
                  "id": "Midpoint:fair",
                  "type": "Midpoint",
                  "instrument": "OKX.MONUSDT"
                }
              ],
              "feeds": [
                {
                  "instrument": "KURU.MONUSDC"
                },
                {
                  "instrument": "OKX.MONUSDT"
                }
              ],
              "starting_position": 0,
              "max_short_position": 10000,
              "pnl_monitor_params": {
                "drawdown_reduce": 500,
                "drawdown_shutdown": 1500
              }
            }
            "#,
        )
        .unwrap();

        let runtime =
            StrategyRuntime::from_config(&config, &RuntimeBuildOptions::new(0.01)).unwrap();
        assert_eq!(runtime.state.position(), 0.0);
        assert_eq!(runtime.state.max_short_position, Some(10_000.0));
        assert!(!runtime.state.launch_fair_value_initialized);
        assert_eq!(runtime.actors().len(), 2);
        assert_eq!(
            runtime.actors()[0].valuation,
            SignalId::from("Midpoint:fair")
        );

        let fair_values =
            BTreeMap::from([(SignalId::from("Midpoint:fair"), fair_value(100.0, true))]);
        assert_eq!(
            runtime.collect_actor_intents_from_snapshots(&fair_values, &books()),
            vec![
                OrderIntent::SubmitLimit {
                    actor_id: ActorId::from("Quoter:json"),
                    instrument: InstrumentId::from("KURU.MONUSDC"),
                    side: Side::Buy,
                    price: 99.98,
                    quantity: 1000.0,
                },
                OrderIntent::SubmitLimit {
                    actor_id: ActorId::from("Quoter:json"),
                    instrument: InstrumentId::from("KURU.MONUSDC"),
                    side: Side::Sell,
                    price: 100.02,
                    quantity: 1000.0,
                },
            ]
        );
    }

    #[test]
    fn engine_processes_book_events_through_valuation_and_strategy() {
        let config = StrategyConfig::from_json(
            r#"
            {
              "actors": [
                {
                  "id": "Quoter:engine",
                  "type": "Quoter",
                  "valuation": "Midpoint:fair",
                  "instrument": "KURU.MONUSDC",
                  "quantity": 1000,
                  "max_position": 100000,
                  "baseline_edge_bps": 2,
                  "prop_skew_entry": 0.5,
                  "prop_skew_exit": 0.25,
                  "prop_maintain": 0.3
                }
              ],
              "signals": [
                {
                  "id": "Midpoint:fair",
                  "type": "Midpoint",
                  "instrument": "REF.MONUSDC"
                }
              ],
              "feeds": [
                {
                  "instrument": "KURU.MONUSDC"
                },
                {
                  "instrument": "REF.MONUSDC"
                }
              ],
              "starting_position": 0,
              "pnl_monitor_params": {
                "drawdown_reduce": 500,
                "drawdown_shutdown": 1500
              }
            }
            "#,
        )
        .unwrap();
        let mut engine = StrategyEngine::from_config(
            &config,
            &RuntimeBuildOptions::new(0.01),
            &SignalRegistry::with_builtins(),
        )
        .unwrap();

        let empty_fair_cycle = engine
            .on_book_update(
                "REF.MONUSDC",
                BookUpdate::new(1, Side::Buy, 98.0, 0.0, 10_000.0),
            )
            .unwrap();

        assert!(empty_fair_cycle.signal_notifications.is_empty());
        assert!(empty_fair_cycle.metrics.is_none());
        assert!(empty_fair_cycle.order_intents.is_empty());
        assert!(empty_fair_cycle.order_requests.is_empty());

        let fair_cycle = engine
            .on_book_update(
                "REF.MONUSDC",
                BookUpdate::new(2, Side::Sell, 100.0, 0.0, 10_000.0),
            )
            .unwrap();
        assert_eq!(fair_cycle.signal_notifications.len(), 1);
        assert_eq!(fair_cycle.metrics.unwrap().pnl, 0.0);
        assert!(fair_cycle.order_intents.is_empty());
        assert!(fair_cycle.order_requests.is_empty());
        assert!(engine.strategy.state.launch_fair_value_initialized);

        let kuru_cycle = engine
            .on_book_update(
                "KURU.MONUSDC",
                BookUpdate::new(3, Side::Buy, 99.0, 0.0, 10_000.0),
            )
            .unwrap();

        assert!(kuru_cycle.signal_notifications.is_empty());
        assert!(kuru_cycle.order_intents.is_empty());
        assert!(kuru_cycle.order_requests.is_empty());

        let complete_kuru_cycle = engine
            .on_book_update(
                "KURU.MONUSDC",
                BookUpdate::new(4, Side::Sell, 101.0, 0.0, 10_000.0),
            )
            .unwrap();

        assert!(complete_kuru_cycle.signal_notifications.is_empty());
        assert!(complete_kuru_cycle.order_intents.is_empty());
        assert!(complete_kuru_cycle.order_requests.is_empty());

        let quote_cycle = engine
            .on_book_update(
                "REF.MONUSDC",
                BookUpdate::new(5, Side::Buy, 100.0, 0.0, 10_000.0),
            )
            .unwrap();

        assert_eq!(
            quote_cycle.order_intents,
            vec![
                OrderIntent::SubmitLimit {
                    actor_id: ActorId::from("Quoter:engine"),
                    instrument: InstrumentId::from("KURU.MONUSDC"),
                    side: Side::Buy,
                    price: 99.98,
                    quantity: 1000.0,
                },
                OrderIntent::SubmitLimit {
                    actor_id: ActorId::from("Quoter:engine"),
                    instrument: InstrumentId::from("KURU.MONUSDC"),
                    side: Side::Sell,
                    price: 100.02,
                    quantity: 1000.0,
                },
            ]
        );
        assert_eq!(quote_cycle.order_requests.len(), 2);
        assert!(matches!(
            quote_cycle.order_requests[0],
            OrderRequest::Submit(_)
        ));
        assert!(matches!(
            quote_cycle.order_requests[1],
            OrderRequest::Submit(_)
        ));
        assert_eq!(quote_cycle.action_records.len(), 2);
        assert_eq!(quote_cycle.action_records[0].actor_type, "Quoter");
        assert_eq!(
            quote_cycle.action_records[0].action_type,
            ActionType::Submit
        );
        assert_eq!(quote_cycle.action_records[0].fair_value, 100.0);

        let maintain_cycle = engine
            .on_book_update(
                "REF.MONUSDC",
                BookUpdate::new(6, Side::Sell, 100.01, 100.0, 10_000.0),
            )
            .unwrap();

        assert!(maintain_cycle.order_intents.is_empty());
        assert!(maintain_cycle.order_requests.is_empty());
        assert!(maintain_cycle.action_records.is_empty());

        let idle_cycle = engine
            .on_trade_update("KURU.MONUSDC", TradeUpdate::new(7, Side::Buy, 100.0, 1.0))
            .unwrap();

        assert!(idle_cycle.signal_notifications.is_empty());
        assert!(idle_cycle.order_intents.is_empty());
        assert!(idle_cycle.order_requests.is_empty());
        assert!(idle_cycle.action_records.is_empty());
    }

    #[test]
    fn engine_routes_end_of_packet_actor_decisions_before_impulse_reset() {
        let packet_signal = SignalId::from("TradePacketAccumulatorImpulse:signed");
        let accumulator_signal = SignalId::from("Accumulator:signed");
        let fair_signal = SignalId::from("Expression:eop_fair");
        let configs = [
            SignalConfig {
                id: Some(packet_signal.clone()),
                signal_type: Some("TradePacketAccumulatorImpulse".to_owned()),
                params: Map::from_iter([
                    (
                        "instrument".to_owned(),
                        Value::String("KURU.MONUSDC".to_owned()),
                    ),
                    (
                        "attr".to_owned(),
                        Value::String("signed_quantity".to_owned()),
                    ),
                ]),
            },
            SignalConfig {
                id: Some(accumulator_signal.clone()),
                signal_type: Some("Accumulator".to_owned()),
                params: Map::from_iter([
                    (
                        "input_signal".to_owned(),
                        Value::String(packet_signal.to_string()),
                    ),
                    (
                        "snap_signal".to_owned(),
                        Value::String(packet_signal.to_string()),
                    ),
                ]),
            },
            SignalConfig {
                id: Some(fair_signal.clone()),
                signal_type: Some("Expression".to_owned()),
                params: Map::from_iter([
                    ("expression".to_owned(), Value::String("s0+s1".to_owned())),
                    (
                        "signals".to_owned(),
                        Value::Array(vec![
                            Value::String(accumulator_signal.to_string()),
                            Value::String(packet_signal.to_string()),
                        ]),
                    ),
                ]),
            },
        ];
        let market_data = MarketDataEngine::from_signal_configs(
            &configs,
            vec![InstrumentId::from("KURU.MONUSDC")],
            &SignalRegistry::with_builtins(),
        )
        .unwrap();
        let mut strategy = StrategyRuntime::new(flat_state(DrawdownParams::new(500.0, 1500.0)));
        strategy.add_actor(ActorSlot::new(
            Box::new(EopFairValueProbeActor::new("Actor:eop")),
            fair_signal.clone(),
            "KURU.MONUSDC",
            0.01,
        ));
        let mut engine = StrategyEngine {
            market_data,
            strategy,
            order_manager: OrderManager::new("Strategy:test"),
            pnl_valuation: fair_signal.clone(),
        };

        engine
            .on_market_data_packet(MarketDataPacket::book_snapshot(BookSnapshot::new(
                1,
                "KURU.MONUSDC",
                vec![FeedBookLevel::aggregate(99.0, 10.0)],
                vec![FeedBookLevel::aggregate(101.0, 10.0)],
            )))
            .unwrap();

        let cycle = engine
            .on_market_data_packet(MarketDataPacket::trade_update(
                "KURU.MONUSDC",
                TradeUpdate::new(2, Side::Buy, 100.0, 3.0),
            ))
            .unwrap();

        assert_eq!(
            cycle.order_intents,
            vec![OrderIntent::Cancel {
                actor_id: ActorId::from("Actor:eop"),
                instrument: InstrumentId::from("KURU.MONUSDC"),
                side: Side::Buy,
            }]
        );
        assert_eq!(
            engine.market_data.signal_snapshot(&fair_signal),
            Some(SignalSnapshot {
                value: SignalValue::Number(3.0),
                is_valid: true,
            })
        );
    }

    #[test]
    fn engine_warmup_updates_market_data_without_trading() {
        let config = StrategyConfig::from_json(
            r#"
            {
              "actors": [
                {
                  "id": "Quoter:engine",
                  "type": "Quoter",
                  "valuation": "Midpoint:fair",
                  "instrument": "KURU.MONUSDC",
                  "quantity": 1000,
                  "max_position": 100000,
                  "baseline_edge_bps": 2,
                  "prop_skew_entry": 0.5,
                  "prop_skew_exit": 0.25,
                  "prop_maintain": 0.3
                }
              ],
              "signals": [
                {
                  "id": "Midpoint:fair",
                  "type": "Midpoint",
                  "instrument": "REF.MONUSDC"
                }
              ],
              "feeds": [
                {
                  "instrument": "KURU.MONUSDC"
                },
                {
                  "instrument": "REF.MONUSDC"
                }
              ],
              "starting_position": 0,
              "pnl_monitor_params": {
                "drawdown_reduce": 500,
                "drawdown_shutdown": 1500
              }
            }
            "#,
        )
        .unwrap();
        let mut engine = StrategyEngine::from_config(
            &config,
            &RuntimeBuildOptions::new(0.01),
            &SignalRegistry::with_builtins(),
        )
        .unwrap();

        for packet in [
            MarketDataPacket::book_update(
                "REF.MONUSDC",
                BookUpdate::new(1, Side::Buy, 99.0, 0.0, 10_000.0),
            ),
            MarketDataPacket::book_update(
                "REF.MONUSDC",
                BookUpdate::new(2, Side::Sell, 101.0, 0.0, 10_000.0),
            ),
            MarketDataPacket::book_update(
                "KURU.MONUSDC",
                BookUpdate::new(3, Side::Buy, 99.0, 0.0, 10_000.0),
            ),
            MarketDataPacket::book_update(
                "KURU.MONUSDC",
                BookUpdate::new(4, Side::Sell, 101.0, 0.0, 10_000.0),
            ),
        ] {
            let cycle = engine
                .on_market_data_packet_with_start_time(packet, 5)
                .unwrap();
            assert!(cycle.order_intents.is_empty());
            assert!(cycle.order_requests.is_empty());
            assert!(cycle.action_records.is_empty());
            assert!(cycle.metrics.is_none());
        }

        assert_eq!(
            engine
                .market_data
                .signal_snapshot(&SignalId::from("Midpoint:fair")),
            Some(SignalSnapshot {
                value: SignalValue::Number(100.0),
                is_valid: true,
            })
        );
        assert!(!engine.strategy.state.launch_fair_value_initialized);

        let quote_cycle = engine
            .on_market_data_packet_with_start_time(
                MarketDataPacket::book_update(
                    "KURU.MONUSDC",
                    BookUpdate::new(5, Side::Buy, 99.0, 10_000.0, 10_000.0),
                ),
                5,
            )
            .unwrap();

        assert!(engine.strategy.state.launch_fair_value_initialized);
        assert_eq!(quote_cycle.order_requests.len(), 2);
        assert!(matches!(
            quote_cycle.order_requests[0],
            OrderRequest::Submit(_)
        ));
        assert!(matches!(
            quote_cycle.order_requests[1],
            OrderRequest::Submit(_)
        ));
    }

    #[test]
    fn engine_applies_order_events_to_execution_and_strategy_state() {
        let config = StrategyConfig::from_json(
            r#"
            {
              "actors": [
                {
                  "id": "Quoter:engine",
                  "type": "Quoter",
                  "valuation": "Midpoint:fair",
                  "instrument": "KURU.MONUSDC",
                  "quantity": 1000,
                  "max_position": 100000,
                  "baseline_edge_bps": 2,
                  "prop_skew_entry": 0.5,
                  "prop_skew_exit": 0.25,
                  "prop_maintain": 0.3
                }
              ],
              "signals": [
                {
                  "id": "Midpoint:fair",
                  "type": "Midpoint",
                  "instrument": "REF.MONUSDC"
                }
              ],
              "feeds": [
                {
                  "instrument": "KURU.MONUSDC"
                },
                {
                  "instrument": "REF.MONUSDC"
                }
              ],
              "starting_position": 0,
              "pnl_monitor_params": {
                "drawdown_reduce": 500,
                "drawdown_shutdown": 1500
              }
            }
            "#,
        )
        .unwrap();
        let mut engine = StrategyEngine::from_config(
            &config,
            &RuntimeBuildOptions::new(0.01).with_strategy_id("Strategy:engine"),
            &SignalRegistry::with_builtins(),
        )
        .unwrap();

        engine
            .on_book_update(
                "REF.MONUSDC",
                BookUpdate::new(1, Side::Buy, 99.0, 0.0, 10_000.0),
            )
            .unwrap();
        engine
            .on_book_update(
                "REF.MONUSDC",
                BookUpdate::new(2, Side::Sell, 101.0, 0.0, 10_000.0),
            )
            .unwrap();
        engine
            .on_book_update(
                "KURU.MONUSDC",
                BookUpdate::new(3, Side::Buy, 99.0, 0.0, 10_000.0),
            )
            .unwrap();
        engine
            .on_book_update(
                "KURU.MONUSDC",
                BookUpdate::new(4, Side::Sell, 101.0, 0.0, 10_000.0),
            )
            .unwrap();
        let quote_cycle = engine
            .on_book_update(
                "REF.MONUSDC",
                BookUpdate::new(5, Side::Buy, 100.0, 10_000.0, 10_000.0),
            )
            .unwrap();

        let (buy_order_id, buy_price) = match &quote_cycle.order_requests[0] {
            OrderRequest::Submit(request) => {
                assert_eq!(request.order_type, OrderType::Limit);
                assert_eq!(request.time_in_force, TimeInForce::Gtc);
                (request.client_order_id.clone(), request.price)
            }
            OrderRequest::Cancel(_) => panic!("expected submit request"),
        };
        assert_eq!(
            buy_order_id,
            ClientOrderId::from("Strategy:engine|Quoter:engine|buy|1")
        );

        engine
            .on_order_event(OrderEvent::Accepted {
                timestamp: 6,
                client_order_id: buy_order_id.clone(),
                venue_order_id: VenueOrderId::from("venue-buy-1"),
            })
            .unwrap();
        let fill_cycle = engine
            .on_order_event(OrderEvent::Filled {
                timestamp: 7,
                client_order_id: buy_order_id.clone(),
                fill_id: "fill-1".to_owned(),
                side: Side::Buy,
                price: buy_price,
                quantity: 100.0,
                fee_quote: 0.10,
            })
            .unwrap();

        assert!(matches!(
            fill_cycle.applied_order_event,
            Some(OrderEvent::Filled { .. })
        ));
        assert!(fill_cycle.order_intents.is_empty());
        assert!(fill_cycle.order_requests.is_empty());
        let fill_record = fill_cycle.fill_record.unwrap();
        assert_eq!(fill_record.actor_type, "Quoter");
        assert_eq!(fill_record.transaction_hash, "fill-1");
        assert_eq!(fill_record.remaining_quantity, 900.0);
        assert_close(
            fill_record.fill_edge_bps.unwrap(),
            (100.5 / buy_price - 1.0) * 10_000.0,
        );
        assert_eq!(engine.strategy.state.position(), 100.0);
        assert_close(engine.strategy.state.quote_pnl, -(buy_price * 100.0 + 0.10));
        assert_close(
            fill_cycle.metrics.unwrap().pnl,
            100.0 * (100.5 - buy_price) - 0.10,
        );

        let duplicate_fill_cycle = engine
            .on_order_event(OrderEvent::Filled {
                timestamp: 8,
                client_order_id: buy_order_id,
                fill_id: "fill-1".to_owned(),
                side: Side::Buy,
                price: buy_price,
                quantity: 100.0,
                fee_quote: 0.10,
            })
            .unwrap();

        assert!(duplicate_fill_cycle.applied_order_event.is_none());
        assert!(duplicate_fill_cycle.order_intents.is_empty());
        assert!(duplicate_fill_cycle.order_requests.is_empty());
        assert!(duplicate_fill_cycle.fill_record.is_none());
        assert_eq!(engine.strategy.state.position(), 100.0);
        assert_close(engine.strategy.state.quote_pnl, -(buy_price * 100.0 + 0.10));
    }

    #[test]
    fn runner_dispatches_requests_and_writes_post_trade_records() {
        let config = StrategyConfig::from_json(
            r#"
            {
              "actors": [
                {
                  "id": "Quoter:runner",
                  "type": "Quoter",
                  "valuation": "Midpoint:fair",
                  "instrument": "KURU.MONUSDC",
                  "quantity": 1000,
                  "max_position": 100000,
                  "baseline_edge_bps": 2,
                  "prop_skew_entry": 0.5,
                  "prop_skew_exit": 0.25,
                  "prop_maintain": 0.3
                }
              ],
              "signals": [
                {
                  "id": "Midpoint:fair",
                  "type": "Midpoint",
                  "instrument": "REF.MONUSDC"
                }
              ],
              "feeds": [
                {
                  "instrument": "KURU.MONUSDC"
                },
                {
                  "instrument": "REF.MONUSDC"
                }
              ],
              "starting_position": 0,
              "pnl_monitor_params": {
                "drawdown_reduce": 500,
                "drawdown_shutdown": 1500
              }
            }
            "#,
        )
        .unwrap();
        let engine = StrategyEngine::from_config(
            &config,
            &RuntimeBuildOptions::new(0.01).with_strategy_id("Strategy:runner"),
            &SignalRegistry::with_builtins(),
        )
        .unwrap();
        let mut runner = StrategyRunner::new(
            engine,
            RecordingExecutionVenue::new(),
            InMemoryPostTradeSink::new(),
        );

        runner
            .on_book_update(
                "REF.MONUSDC",
                BookUpdate::new(1, Side::Buy, 99.0, 0.0, 10_000.0),
            )
            .unwrap();
        runner
            .on_book_update(
                "REF.MONUSDC",
                BookUpdate::new(2, Side::Sell, 101.0, 0.0, 10_000.0),
            )
            .unwrap();
        runner
            .on_book_update(
                "KURU.MONUSDC",
                BookUpdate::new(3, Side::Buy, 99.0, 0.0, 10_000.0),
            )
            .unwrap();
        runner
            .on_book_update(
                "KURU.MONUSDC",
                BookUpdate::new(4, Side::Sell, 101.0, 0.0, 10_000.0),
            )
            .unwrap();
        let quote_cycle = runner
            .on_book_update(
                "REF.MONUSDC",
                BookUpdate::new(5, Side::Buy, 100.0, 99.0, 10_000.0),
            )
            .unwrap();

        assert_eq!(quote_cycle.order_requests.len(), 2);
        assert_eq!(runner.venue.requests().len(), 2);
        assert_eq!(runner.post_trade_sink.records().len(), 2);
        assert!(matches!(
            runner.post_trade_sink.records()[0],
            PostTradeRecord::Action(_)
        ));

        let buy_request = match &runner.venue.requests()[0] {
            OrderRequest::Submit(request) => request.clone(),
            OrderRequest::Cancel(_) => panic!("expected submit request"),
        };
        runner.venue.push_event(OrderEvent::Accepted {
            timestamp: 6,
            client_order_id: buy_request.client_order_id.clone(),
            venue_order_id: VenueOrderId::from("venue-buy-1"),
        });
        runner.venue.push_event(OrderEvent::Filled {
            timestamp: 7,
            client_order_id: buy_request.client_order_id,
            fill_id: "fill-1".to_owned(),
            side: Side::Buy,
            price: buy_request.price,
            quantity: 100.0,
            fee_quote: 0.10,
        });

        let cycles = runner.poll_venue().unwrap();

        assert_eq!(cycles.len(), 2);
        assert!(cycles[0].fill_record.is_none());
        assert!(cycles[1].fill_record.is_some());
        assert_eq!(runner.post_trade_sink.records().len(), 3);
        assert!(matches!(
            runner.post_trade_sink.records()[2],
            PostTradeRecord::Fill(_)
        ));
        assert_eq!(runner.engine.strategy.state.position(), 100.0);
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

    struct ProbeActor {
        id: ActorId,
    }

    impl ProbeActor {
        fn new(id: impl Into<ActorId>) -> Self {
            Self { id: id.into() }
        }
    }

    impl Actor for ProbeActor {
        fn id(&self) -> &ActorId {
            &self.id
        }

        fn on_signal_update(&self, _ctx: &ActorContext) -> Vec<OrderIntent> {
            vec![OrderIntent::Cancel {
                actor_id: self.id.clone(),
                instrument: InstrumentId::from("KURU.MONUSDC"),
                side: Side::Buy,
            }]
        }

        fn on_signal_valid_update(&self, _ctx: &ActorContext) -> Vec<OrderIntent> {
            vec![OrderIntent::Cancel {
                actor_id: self.id.clone(),
                instrument: InstrumentId::from("KURU.MONUSDC"),
                side: Side::Sell,
            }]
        }

        fn on_end_of_packet_signal_changed(&self, _ctx: &ActorContext) -> Vec<OrderIntent> {
            vec![OrderIntent::CancelAllForActor {
                actor_id: self.id.clone(),
                instrument: InstrumentId::from("KURU.MONUSDC"),
            }]
        }

        fn on_order_event(&self, _ctx: &ActorContext, event: &ActorOrderEvent) -> Vec<OrderIntent> {
            if matches!(event.event, ActorOrderEventKind::Filled { .. }) {
                vec![OrderIntent::SubmitIoc {
                    actor_id: self.id.clone(),
                    instrument: InstrumentId::from("KURU.MONUSDC"),
                    side: Side::Sell,
                    limit_price: 100.0,
                    quantity: 1.0,
                }]
            } else {
                Vec::new()
            }
        }
    }

    struct EopFairValueProbeActor {
        id: ActorId,
    }

    impl EopFairValueProbeActor {
        fn new(id: impl Into<ActorId>) -> Self {
            Self { id: id.into() }
        }
    }

    impl Actor for EopFairValueProbeActor {
        fn id(&self) -> &ActorId {
            &self.id
        }

        fn on_signal_update(&self, _ctx: &ActorContext) -> Vec<OrderIntent> {
            Vec::new()
        }

        fn on_signal_valid_update(&self, _ctx: &ActorContext) -> Vec<OrderIntent> {
            Vec::new()
        }

        fn on_end_of_packet_signal_changed(&self, ctx: &ActorContext) -> Vec<OrderIntent> {
            let side = if ctx.fair_value_number().unwrap_or_default() > 5.0 {
                Side::Buy
            } else {
                Side::Sell
            };
            vec![OrderIntent::Cancel {
                actor_id: self.id.clone(),
                instrument: InstrumentId::from("KURU.MONUSDC"),
                side,
            }]
        }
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
