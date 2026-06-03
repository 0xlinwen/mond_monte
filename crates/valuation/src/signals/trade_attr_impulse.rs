//! `TradeAttrImpulse` signal.
//!
//! Parameters:
//! - `instrument`: feed instrument to observe.
//! - `attr`: one of `side`, `price`, `quantity`, or `signed_quantity`.
//!
//! Behavior:
//! - Subscribes to trade updates for `instrument`.
//! - On each subscribed trade update, emits the selected trade attribute.
//! - `side` emits `+1` for buys and `-1` for sells.
//! - `quantity` emits the trade size.
//! - `signed_quantity` emits trade size multiplied by the side sign.
//! - Starts valid at `0.0`.
//! - Behaves as an impulse: after downstream packet consumers have observed a
//!   trade value, the end-of-packet callback resets the value to `0.0`.

use algo_mm_config::SignalConfig;
use algo_mm_core::{InstrumentId, Side, SignalId};
use algo_mm_feed::FeedTradeUpdate;

use crate::{
    BuildError, MutableSignalState, Signal, SignalContext, SignalUpdate, SignalValue, required_id,
    required_string_param,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TradeAttrImpulseKind {
    Side,
    Price,
    Quantity,
    SignedQuantity,
}

#[derive(Clone, Debug)]
struct TradeAttrImpulseSignal {
    id: SignalId,
    trade_update_subscriptions: Vec<InstrumentId>,
    attr: TradeAttrImpulseKind,
    value: SignalValue,
    is_valid: bool,
    dependencies: Vec<SignalId>,
}

impl Signal for TradeAttrImpulseSignal {
    fn id(&self) -> &SignalId {
        &self.id
    }

    fn dependencies(&self) -> &[SignalId] {
        &self.dependencies
    }

    fn trade_update_subscriptions(&self) -> &[InstrumentId] {
        &self.trade_update_subscriptions
    }

    fn end_of_packet_subscribed(&self) -> bool {
        true
    }

    fn on_trade_update(&mut self, _ctx: &SignalContext, event: &FeedTradeUpdate) -> SignalUpdate {
        let side = side_sign(event.update.side);
        let next = match self.attr {
            TradeAttrImpulseKind::Side => side,
            TradeAttrImpulseKind::Price => event.update.price,
            TradeAttrImpulseKind::Quantity => event.update.size,
            TradeAttrImpulseKind::SignedQuantity => side * event.update.size,
        };
        self.set_number_and_validity(Some(next))
    }

    fn on_end_of_packet(&mut self, _ctx: &SignalContext) -> SignalUpdate {
        self.set_number_and_validity(Some(0.0))
    }

    fn value(&self) -> SignalValue {
        self.value.clone()
    }

    fn is_valid(&self) -> bool {
        self.is_valid
    }
}

impl MutableSignalState for TradeAttrImpulseSignal {
    fn value_mut(&mut self) -> &mut SignalValue {
        &mut self.value
    }

    fn valid_mut(&mut self) -> &mut bool {
        &mut self.is_valid
    }
}

pub(crate) fn build_trade_attr_impulse_signal(
    config: &SignalConfig,
) -> Result<Box<dyn Signal>, BuildError> {
    let attr = match required_string_param(config, "attr")?.as_str() {
        "side" => TradeAttrImpulseKind::Side,
        "price" => TradeAttrImpulseKind::Price,
        "quantity" => TradeAttrImpulseKind::Quantity,
        "signed_quantity" => TradeAttrImpulseKind::SignedQuantity,
        other => {
            return Err(BuildError::InvalidField {
                signal: config.id.clone(),
                field: "attr".to_owned(),
                message: format!("must be side, price, quantity, or signed_quantity, got {other}"),
            });
        }
    };

    Ok(Box::new(TradeAttrImpulseSignal {
        id: required_id(config)?,
        trade_update_subscriptions: vec![required_string_param(config, "instrument")?.into()],
        attr,
        value: SignalValue::default(),
        is_valid: true,
        dependencies: Vec::new(),
    }))
}

fn side_sign(side: Side) -> f64 {
    match side {
        Side::Buy => 1.0,
        Side::Sell => -1.0,
    }
}
