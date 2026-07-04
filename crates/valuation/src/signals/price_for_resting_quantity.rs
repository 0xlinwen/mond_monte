//! `PriceForRestingQuantity` signal.
//!
//! Parameters:
//! - `instrument`: feed instrument to observe.
//! - `metric`: `mean`, `bid`, or `ask`. Defaults to `mean` when omitted.
//! - `levels`: positive number of inside levels to use when summing resting
//!   quantity. Defaults to `1`.
//!
//! Behavior:
//! - Subscribes to book updates for `instrument`.
//! - `ask` sums quantity resting on the inside `levels` bids, then walks ask
//!   depth and emits the average fill price to buy that quantity.
//! - `bid` sums quantity resting on the inside `levels` asks, then walks bid
//!   depth and emits the average fill price to sell that quantity.
//! - `mean` emits the average of those two prices. It is invalid unless both
//!   component prices are valid.

use algo_mm_config::SignalConfig;
use algo_mm_core::{InstrumentId, Side, SignalId};
use algo_mm_feed::{Feed, FeedBookUpdate, FeedMultiLevelBookUpdate};

use crate::{
    BuildError, MutableSignalState, Signal, SignalContext, SignalUpdate, SignalValue,
    optional_usize_param, required_id, required_string_param,
};

#[derive(Clone, Debug)]
struct PriceForRestingQuantitySignal {
    id: SignalId,
    book_update_subscriptions: Vec<InstrumentId>,
    metric: PriceForRestingQuantityMetric,
    levels: usize,
    value: SignalValue,
    is_valid: bool,
    dependencies: Vec<SignalId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PriceForRestingQuantityMetric {
    Bid,
    Ask,
    Mean,
}

impl Signal for PriceForRestingQuantitySignal {
    fn id(&self) -> &SignalId {
        &self.id
    }

    fn dependencies(&self) -> &[SignalId] {
        &self.dependencies
    }

    fn book_update_subscriptions(&self) -> &[InstrumentId] {
        &self.book_update_subscriptions
    }

    fn on_book_update(&mut self, ctx: &SignalContext, event: &FeedBookUpdate) -> SignalUpdate {
        self.update_from_book(ctx, &event.feed)
    }

    fn on_multi_level_book_update(
        &mut self,
        ctx: &SignalContext,
        event: &FeedMultiLevelBookUpdate,
    ) -> SignalUpdate {
        self.update_from_book(ctx, &event.feed)
    }

    fn value(&self) -> SignalValue {
        self.value.clone()
    }

    fn is_valid(&self) -> bool {
        self.is_valid
    }
}

impl PriceForRestingQuantitySignal {
    fn update_from_book(&mut self, ctx: &SignalContext, feed: &Feed) -> SignalUpdate {
        let bid_price = || {
            ctx.resting_quantity(feed, Side::Sell, self.levels)
                .and_then(|target_qty| ctx.price_for_size(feed, Side::Buy, target_qty, true))
        };
        let ask_price = || {
            ctx.resting_quantity(feed, Side::Buy, self.levels)
                .and_then(|target_qty| ctx.price_for_size(feed, Side::Sell, target_qty, true))
        };
        self.set_number_and_validity(match self.metric {
            PriceForRestingQuantityMetric::Bid => bid_price(),
            PriceForRestingQuantityMetric::Ask => ask_price(),
            PriceForRestingQuantityMetric::Mean => match (bid_price(), ask_price()) {
                (Some(bid), Some(ask)) => Some((bid + ask) / 2.0),
                _ => None,
            },
        })
    }
}

impl MutableSignalState for PriceForRestingQuantitySignal {
    fn value_mut(&mut self) -> &mut SignalValue {
        &mut self.value
    }

    fn valid_mut(&mut self) -> &mut bool {
        &mut self.is_valid
    }
}

pub(crate) fn build_price_for_resting_quantity_signal(
    config: &SignalConfig,
) -> Result<Box<dyn Signal>, BuildError> {
    let metric = price_for_resting_quantity_metric(config)?;
    let levels = optional_usize_param(config, "levels", 1)?;
    if levels == 0 {
        return Err(BuildError::InvalidField {
            signal: config.id.clone(),
            field: "levels".to_owned(),
            message: "must be positive".to_owned(),
        });
    }

    Ok(Box::new(PriceForRestingQuantitySignal {
        id: required_id(config)?,
        book_update_subscriptions: vec![required_string_param(config, "instrument")?.into()],
        metric,
        levels,
        value: SignalValue::default(),
        is_valid: false,
        dependencies: Vec::new(),
    }))
}

fn price_for_resting_quantity_metric(
    config: &SignalConfig,
) -> Result<PriceForRestingQuantityMetric, BuildError> {
    let Some(value) = config.params.get("metric") else {
        return Ok(PriceForRestingQuantityMetric::Mean);
    };
    let Some(metric) = value.as_str() else {
        return Err(BuildError::InvalidField {
            signal: config.id.clone(),
            field: "metric".to_owned(),
            message: "must be a string".to_owned(),
        });
    };
    match metric {
        "bid" => Ok(PriceForRestingQuantityMetric::Bid),
        "ask" => Ok(PriceForRestingQuantityMetric::Ask),
        "mean" => Ok(PriceForRestingQuantityMetric::Mean),
        _ => Err(BuildError::InvalidField {
            signal: config.id.clone(),
            field: "metric".to_owned(),
            message: "must be 'bid', 'ask', or 'mean'".to_owned(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        SignalRegistry, ValuationRuntime,
        test_support::{apply_book_from_levels, assert_signal_number_close, signal_config},
    };
    use serde_json::Value;

    #[test]
    fn price_for_resting_quantity_defaults_to_inside_level_mean() {
        let mut runtime = ValuationRuntime::from_configs(
            &[signal_config(
                "PriceForRestingQuantity:depth",
                "PriceForRestingQuantity",
                vec![("instrument", Value::String("EX.A".to_owned()))],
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

        assert_signal_number_close(&runtime, "PriceForRestingQuantity:depth", 9.5);
        assert!(runtime.is_valid(&SignalId::from("PriceForRestingQuantity:depth")));
    }

    #[test]
    fn price_for_resting_quantity_metric_selects_bid_ask_or_mean_price() {
        let mut runtime = ValuationRuntime::from_configs(
            &[
                signal_config(
                    "PriceForRestingQuantity:bid",
                    "PriceForRestingQuantity",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("metric", Value::String("bid".to_owned())),
                        ("levels", Value::from(2)),
                    ],
                ),
                signal_config(
                    "PriceForRestingQuantity:ask",
                    "PriceForRestingQuantity",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("metric", Value::String("ask".to_owned())),
                        ("levels", Value::from(2)),
                    ],
                ),
                signal_config(
                    "PriceForRestingQuantity:mean",
                    "PriceForRestingQuantity",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("metric", Value::String("mean".to_owned())),
                        ("levels", Value::from(2)),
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

        assert_signal_number_close(&runtime, "PriceForRestingQuantity:bid", 61.0 / 7.0);
        assert_signal_number_close(&runtime, "PriceForRestingQuantity:ask", 72.0 / 7.0);
        assert_signal_number_close(&runtime, "PriceForRestingQuantity:mean", 133.0 / 14.0);
    }

    #[test]
    fn price_for_resting_quantity_single_side_metrics_require_relevant_depth() {
        let mut runtime = ValuationRuntime::from_configs(
            &[
                signal_config(
                    "PriceForRestingQuantity:bid",
                    "PriceForRestingQuantity",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("metric", Value::String("bid".to_owned())),
                        ("levels", Value::from(2)),
                    ],
                ),
                signal_config(
                    "PriceForRestingQuantity:ask",
                    "PriceForRestingQuantity",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("metric", Value::String("ask".to_owned())),
                        ("levels", Value::from(2)),
                    ],
                ),
                signal_config(
                    "PriceForRestingQuantity:mean",
                    "PriceForRestingQuantity",
                    vec![
                        ("instrument", Value::String("EX.A".to_owned())),
                        ("levels", Value::from(2)),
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
            vec![(10.0, 7.0)],
        );

        assert!(!runtime.is_valid(&SignalId::from("PriceForRestingQuantity:bid")));
        assert!(runtime.is_valid(&SignalId::from("PriceForRestingQuantity:ask")));
        assert!(!runtime.is_valid(&SignalId::from("PriceForRestingQuantity:mean")));
    }

    #[test]
    fn price_for_resting_quantity_rejects_unknown_metric() {
        let error = ValuationRuntime::from_configs(
            &[signal_config(
                "PriceForRestingQuantity:depth",
                "PriceForRestingQuantity",
                vec![
                    ("instrument", Value::String("EX.A".to_owned())),
                    ("metric", Value::String("mid".to_owned())),
                ],
            )],
            &SignalRegistry::with_builtins(),
        )
        .unwrap_err();

        assert_eq!(
            error,
            BuildError::InvalidField {
                signal: Some(SignalId::from("PriceForRestingQuantity:depth")),
                field: "metric".to_owned(),
                message: "must be 'bid', 'ask', or 'mean'".to_owned(),
            }
        );
    }

    #[test]
    fn price_for_resting_quantity_rejects_zero_levels() {
        let error = ValuationRuntime::from_configs(
            &[signal_config(
                "PriceForRestingQuantity:depth",
                "PriceForRestingQuantity",
                vec![
                    ("instrument", Value::String("EX.A".to_owned())),
                    ("levels", Value::from(0)),
                ],
            )],
            &SignalRegistry::with_builtins(),
        )
        .unwrap_err();

        assert_eq!(
            error,
            BuildError::InvalidField {
                signal: Some(SignalId::from("PriceForRestingQuantity:depth")),
                field: "levels".to_owned(),
                message: "must be positive".to_owned(),
            }
        );
    }
}
