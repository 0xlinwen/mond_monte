//! `MarketDataCounter` signal.
//!
//! Parameters:
//! - `instrument`: feed instrument to observe.
//! - `mode`: `packets` or `updates`.
//!
//! Behavior:
//! - Subscribes to book and trade updates for `instrument`.
//! - Starts valid at integer `0`.
//! - `updates` increments on every subscribed book or trade callback.
//! - `packets` increments only on the first subscribed callback within a market
//!   data packet. The per-packet flag resets during `on_end_of_packet`.

use algo_mm_config::SignalConfig;
use algo_mm_core::{InstrumentId, SignalId};
use algo_mm_feed::{FeedBookUpdate, FeedTradeUpdate};

use crate::{
    BuildError, MutableSignalState, Signal, SignalContext, SignalUpdate, SignalValue, required_id,
    required_string_param,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MarketDataCounterMode {
    Packets,
    Updates,
}

#[derive(Clone, Debug)]
struct MarketDataCounterSignal {
    id: SignalId,
    book_update_subscriptions: Vec<InstrumentId>,
    trade_update_subscriptions: Vec<InstrumentId>,
    mode: MarketDataCounterMode,
    count: i128,
    counted_current_packet: bool,
    value: SignalValue,
    is_valid: bool,
    dependencies: Vec<SignalId>,
}

impl Signal for MarketDataCounterSignal {
    fn id(&self) -> &SignalId {
        &self.id
    }

    fn dependencies(&self) -> &[SignalId] {
        &self.dependencies
    }

    fn book_update_subscriptions(&self) -> &[InstrumentId] {
        &self.book_update_subscriptions
    }

    fn trade_update_subscriptions(&self) -> &[InstrumentId] {
        &self.trade_update_subscriptions
    }

    fn end_of_packet_subscribed(&self) -> bool {
        self.mode == MarketDataCounterMode::Packets
    }

    fn on_book_update(&mut self, _ctx: &SignalContext, _event: &FeedBookUpdate) -> SignalUpdate {
        self.increment_for_callback()
    }

    fn on_trade_update(&mut self, _ctx: &SignalContext, _event: &FeedTradeUpdate) -> SignalUpdate {
        self.increment_for_callback()
    }

    fn on_end_of_packet(&mut self, _ctx: &SignalContext) -> SignalUpdate {
        self.counted_current_packet = false;
        SignalUpdate::none()
    }

    fn value(&self) -> SignalValue {
        self.value.clone()
    }

    fn is_valid(&self) -> bool {
        self.is_valid
    }
}

impl MarketDataCounterSignal {
    fn increment_for_callback(&mut self) -> SignalUpdate {
        match self.mode {
            MarketDataCounterMode::Updates => self.increment(),
            MarketDataCounterMode::Packets => {
                if self.counted_current_packet {
                    SignalUpdate::none()
                } else {
                    self.counted_current_packet = true;
                    self.increment()
                }
            }
        }
    }

    fn increment(&mut self) -> SignalUpdate {
        self.count += 1;
        self.set_value_and_validity(Some(SignalValue::Integer(self.count)))
    }
}

impl MutableSignalState for MarketDataCounterSignal {
    fn value_mut(&mut self) -> &mut SignalValue {
        &mut self.value
    }

    fn valid_mut(&mut self) -> &mut bool {
        &mut self.is_valid
    }
}

pub(crate) fn build_market_data_counter_signal(
    config: &SignalConfig,
) -> Result<Box<dyn Signal>, BuildError> {
    let mode = match required_string_param(config, "mode")?.as_str() {
        "packets" => MarketDataCounterMode::Packets,
        "updates" => MarketDataCounterMode::Updates,
        other => {
            return Err(BuildError::InvalidField {
                signal: config.id.clone(),
                field: "mode".to_owned(),
                message: format!("must be packets or updates, got {other}"),
            });
        }
    };
    let instrument: InstrumentId = required_string_param(config, "instrument")?.into();

    Ok(Box::new(MarketDataCounterSignal {
        id: required_id(config)?,
        book_update_subscriptions: vec![instrument.clone()],
        trade_update_subscriptions: vec![instrument],
        mode,
        count: 0,
        counted_current_packet: false,
        value: SignalValue::Integer(0),
        is_valid: true,
        dependencies: Vec::new(),
    }))
}
