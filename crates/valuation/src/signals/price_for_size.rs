//! `PriceForSize` signal.
//!
//! Parameters:
//! - `instrument`: feed instrument to observe.
//! - `target_qty`: positive quantity to walk on each side of the aggregate book.
//!
//! Behavior:
//! - Subscribes to book updates for `instrument`.
//! - On each subscribed book update, finds the bid price and ask price needed
//!   to fill `target_qty` using aggregate book depth.
//! - Emits the average of those two depth prices.
//! - Becomes invalid when either side does not have enough displayed quantity.

use algo_mm_config::SignalConfig;
use algo_mm_core::{BookLevel, InstrumentId, SignalId};
use algo_mm_feed::FeedBookUpdate;

use crate::{
    BuildError, MutableSignalState, Signal, SignalContext, SignalUpdate, SignalValue,
    required_f64_param, required_id, required_string_param,
};

#[derive(Clone, Debug)]
struct PriceForSizeSignal {
    id: SignalId,
    book_update_subscriptions: Vec<InstrumentId>,
    target_qty: f64,
    value: SignalValue,
    is_valid: bool,
    dependencies: Vec<SignalId>,
}

impl Signal for PriceForSizeSignal {
    fn id(&self) -> &SignalId {
        &self.id
    }

    fn dependencies(&self) -> &[SignalId] {
        &self.dependencies
    }

    fn book_update_subscriptions(&self) -> &[InstrumentId] {
        &self.book_update_subscriptions
    }

    fn on_book_update(&mut self, _ctx: &SignalContext, event: &FeedBookUpdate) -> SignalUpdate {
        let bid_price = price_for_size(&event.feed.buy_book().aggregate_levels(), self.target_qty);
        let ask_price = price_for_size(&event.feed.sell_book().aggregate_levels(), self.target_qty);
        self.set_number_and_validity(match (bid_price, ask_price) {
            (Some(bid), Some(ask)) => Some((bid + ask) / 2.0),
            _ => None,
        })
    }

    fn value(&self) -> SignalValue {
        self.value.clone()
    }

    fn is_valid(&self) -> bool {
        self.is_valid
    }
}

impl MutableSignalState for PriceForSizeSignal {
    fn value_mut(&mut self) -> &mut SignalValue {
        &mut self.value
    }

    fn valid_mut(&mut self) -> &mut bool {
        &mut self.is_valid
    }
}

pub(crate) fn build_price_for_size_signal(
    config: &SignalConfig,
) -> Result<Box<dyn Signal>, BuildError> {
    let target_qty = required_f64_param(config, "target_qty")?;
    if target_qty <= 0.0 {
        return Err(BuildError::InvalidField {
            signal: config.id.clone(),
            field: "target_qty".to_owned(),
            message: "must be positive".to_owned(),
        });
    }

    Ok(Box::new(PriceForSizeSignal {
        id: required_id(config)?,
        book_update_subscriptions: vec![required_string_param(config, "instrument")?.into()],
        target_qty,
        value: SignalValue::default(),
        is_valid: false,
        dependencies: Vec::new(),
    }))
}

fn price_for_size(levels: &[BookLevel], target_qty: f64) -> Option<f64> {
    let mut remaining = target_qty;
    for level in levels {
        remaining -= level.quantity;
        if remaining <= 0.0 {
            return Some(level.price);
        }
    }
    None
}
