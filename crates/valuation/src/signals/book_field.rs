//! `BookField` signal.
//!
//! Parameters:
//! - `instrument`: feed instrument to observe.
//! - `side`: `bid` or `ask`.
//! - `field`: `price` or `quantity`.
//! - `level`: zero-based aggregate book level index.
//!
//! Behavior:
//! - Subscribes to book updates for `instrument`.
//! - On each subscribed book update, reads the requested aggregate book level
//!   from the requested side.
//! - Emits either that level's price or aggregate quantity.
//! - Becomes invalid when the requested level is not present.

use algo_mm_config::SignalConfig;
use algo_mm_core::{InstrumentId, SignalId};
use algo_mm_feed::FeedBookUpdate;

use crate::{
    BuildError, MutableSignalState, Signal, SignalContext, SignalUpdate, SignalValue, required_id,
    required_string_param, required_usize_param,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BookFieldSide {
    Bid,
    Ask,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BookFieldKind {
    Price,
    Quantity,
}

#[derive(Clone, Debug)]
struct BookFieldSignal {
    id: SignalId,
    book_update_subscriptions: Vec<InstrumentId>,
    side: BookFieldSide,
    field: BookFieldKind,
    level: usize,
    value: SignalValue,
    is_valid: bool,
    dependencies: Vec<SignalId>,
}

impl Signal for BookFieldSignal {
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
        let levels = match self.side {
            BookFieldSide::Bid => event.feed.buy_book().aggregate_levels(),
            BookFieldSide::Ask => event.feed.sell_book().aggregate_levels(),
        };
        let next = levels.get(self.level).map(|level| match self.field {
            BookFieldKind::Price => level.price,
            BookFieldKind::Quantity => level.quantity,
        });
        self.set_number_and_validity(next)
    }

    fn value(&self) -> SignalValue {
        self.value.clone()
    }

    fn is_valid(&self) -> bool {
        self.is_valid
    }
}

impl MutableSignalState for BookFieldSignal {
    fn value_mut(&mut self) -> &mut SignalValue {
        &mut self.value
    }

    fn valid_mut(&mut self) -> &mut bool {
        &mut self.is_valid
    }
}

pub(crate) fn build_book_field_signal(
    config: &SignalConfig,
) -> Result<Box<dyn Signal>, BuildError> {
    let side = match required_string_param(config, "side")?.as_str() {
        "bid" => BookFieldSide::Bid,
        "ask" => BookFieldSide::Ask,
        other => {
            return Err(BuildError::InvalidField {
                signal: config.id.clone(),
                field: "side".to_owned(),
                message: format!("must be bid or ask, got {other}"),
            });
        }
    };
    let field = match required_string_param(config, "field")?.as_str() {
        "price" => BookFieldKind::Price,
        "quantity" => BookFieldKind::Quantity,
        other => {
            return Err(BuildError::InvalidField {
                signal: config.id.clone(),
                field: "field".to_owned(),
                message: format!("must be price or quantity, got {other}"),
            });
        }
    };

    Ok(Box::new(BookFieldSignal {
        id: required_id(config)?,
        book_update_subscriptions: vec![required_string_param(config, "instrument")?.into()],
        side,
        field,
        level: required_usize_param(config, "level")?,
        value: SignalValue::default(),
        is_valid: false,
        dependencies: Vec::new(),
    }))
}
