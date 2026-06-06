//! `BlockchainAttr` signal.
//!
//! Parameters:
//! - `instrument`: feed instrument to observe.
//! - `attr`: one of `BlockNumber`, `TransactionIndex`, `LogIndex`, or
//!   `TransactionHash`.
//!
//! Behavior:
//! - Subscribes to book updates for `instrument`.
//! - On each subscribed book update, reads the latest blockchain
//!   attributes carried by the feed.
//! - Emits the selected numeric attribute as an integer.
//! - Emits `TransactionHash` as a text value.
//! - Becomes invalid when the feed does not currently have that attribute.

use algo_mm_config::SignalConfig;
use algo_mm_core::{InstrumentId, SignalId};
use algo_mm_feed::FeedBookUpdate;

use crate::{
    BuildError, MutableSignalState, Signal, SignalContext, SignalUpdate, SignalValue, required_id,
    required_string_param,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BlockchainAttrKind {
    BlockNumber,
    TransactionIndex,
    LogIndex,
    TransactionHash,
}

#[derive(Clone, Debug)]
struct BlockchainAttrSignal {
    id: SignalId,
    book_update_subscriptions: Vec<InstrumentId>,
    attr: BlockchainAttrKind,
    value: SignalValue,
    is_valid: bool,
    dependencies: Vec<SignalId>,
}

impl Signal for BlockchainAttrSignal {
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
        let next = match self.attr {
            BlockchainAttrKind::BlockNumber => event
                .feed
                .block_number()
                .map(|value| SignalValue::Integer(i128::from(value))),
            BlockchainAttrKind::TransactionIndex => event
                .feed
                .transaction_index()
                .map(|value| SignalValue::Integer(i128::from(value))),
            BlockchainAttrKind::LogIndex => event
                .feed
                .log_index()
                .map(|value| SignalValue::Integer(i128::from(value))),
            BlockchainAttrKind::TransactionHash => event
                .feed
                .transaction_hash()
                .map(|value| SignalValue::Text(value.to_owned())),
        };
        self.set_value_and_validity(next)
    }

    fn value(&self) -> SignalValue {
        self.value.clone()
    }

    fn is_valid(&self) -> bool {
        self.is_valid
    }
}

impl MutableSignalState for BlockchainAttrSignal {
    fn value_mut(&mut self) -> &mut SignalValue {
        &mut self.value
    }

    fn valid_mut(&mut self) -> &mut bool {
        &mut self.is_valid
    }
}

pub(crate) fn build_blockchain_attr_signal(
    config: &SignalConfig,
) -> Result<Box<dyn Signal>, BuildError> {
    let attr = match required_string_param(config, "attr")?.as_str() {
        "BlockNumber" => BlockchainAttrKind::BlockNumber,
        "TransactionIndex" => BlockchainAttrKind::TransactionIndex,
        "LogIndex" => BlockchainAttrKind::LogIndex,
        "TransactionHash" => BlockchainAttrKind::TransactionHash,
        other => {
            return Err(BuildError::InvalidField {
                signal: config.id.clone(),
                field: "attr".to_owned(),
                message: format!(
                    "must be BlockNumber, TransactionIndex, LogIndex, or TransactionHash, got {other}"
                ),
            });
        }
    };

    Ok(Box::new(BlockchainAttrSignal {
        id: required_id(config)?,
        book_update_subscriptions: vec![required_string_param(config, "instrument")?.into()],
        attr,
        value: SignalValue::default(),
        is_valid: false,
        dependencies: Vec::new(),
    }))
}
