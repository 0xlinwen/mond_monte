//! `PriceForNotional` signal.
//!
//! Parameters:
//! - `instrument`: feed instrument to observe.
//! - `target_notional`: positive quote-asset notional to walk through aggregate
//!   book depth.
//! - `metric`: `mean`, `bid`, or `ask`. Defaults to `mean` when omitted.
//! - `invalid_if_out_of_size`: if `true`, insufficient displayed depth makes
//!   the signal invalid. Defaults to `true`.
//!
//! Behavior:
//! - Subscribes to book updates for `instrument`.
//! - `mean` walks bid depth to price a sale receiving `target_notional`, walks
//!   ask depth to price a purchase spending `target_notional`, and emits the
//!   average of those two VWAP prices. It is invalid unless both sides have
//!   enough displayed notional.
//! - `bid` walks only bid depth and emits the average fill price for a sale
//!   receiving `target_notional`.
//! - `ask` walks only ask depth and emits the average fill price for a purchase
//!   spending `target_notional`.
//! - When `invalid_if_out_of_size` is `false`, the outermost available level on
//!   a non-empty side is treated as having all remaining notional.

use algo_mm_config::SignalConfig;
use algo_mm_core::{BookLevel, InstrumentId, SignalId};
use algo_mm_feed::FeedBookUpdate;

use crate::{
    BuildError, MutableSignalState, Signal, SignalContext, SignalUpdate, SignalValue,
    optional_bool_param, required_f64_param, required_id, required_string_param,
};

#[derive(Clone, Debug)]
struct PriceForNotionalSignal {
    id: SignalId,
    book_update_subscriptions: Vec<InstrumentId>,
    target_notional: f64,
    metric: PriceForNotionalMetric,
    invalid_if_out_of_size: bool,
    value: SignalValue,
    is_valid: bool,
    dependencies: Vec<SignalId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PriceForNotionalMetric {
    Bid,
    Ask,
    Mean,
}

impl Signal for PriceForNotionalSignal {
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
        let bid_price = || {
            price_for_notional(
                &event.feed.buy_book().aggregate_levels(),
                self.target_notional,
                self.invalid_if_out_of_size,
            )
        };
        let ask_price = || {
            price_for_notional(
                &event.feed.sell_book().aggregate_levels(),
                self.target_notional,
                self.invalid_if_out_of_size,
            )
        };
        self.set_number_and_validity(match self.metric {
            PriceForNotionalMetric::Bid => bid_price(),
            PriceForNotionalMetric::Ask => ask_price(),
            PriceForNotionalMetric::Mean => match (bid_price(), ask_price()) {
                (Some(bid), Some(ask)) => Some((bid + ask) / 2.0),
                _ => None,
            },
        })
    }

    fn value(&self) -> SignalValue {
        self.value.clone()
    }

    fn is_valid(&self) -> bool {
        self.is_valid
    }
}

impl MutableSignalState for PriceForNotionalSignal {
    fn value_mut(&mut self) -> &mut SignalValue {
        &mut self.value
    }

    fn valid_mut(&mut self) -> &mut bool {
        &mut self.is_valid
    }
}

pub(crate) fn build_price_for_notional_signal(
    config: &SignalConfig,
) -> Result<Box<dyn Signal>, BuildError> {
    let target_notional = required_f64_param(config, "target_notional")?;
    if target_notional <= 0.0 {
        return Err(BuildError::InvalidField {
            signal: config.id.clone(),
            field: "target_notional".to_owned(),
            message: "must be positive".to_owned(),
        });
    }
    let metric = price_for_notional_metric(config)?;
    let invalid_if_out_of_size = optional_bool_param(config, "invalid_if_out_of_size", true)?;

    Ok(Box::new(PriceForNotionalSignal {
        id: required_id(config)?,
        book_update_subscriptions: vec![required_string_param(config, "instrument")?.into()],
        target_notional,
        metric,
        invalid_if_out_of_size,
        value: SignalValue::default(),
        is_valid: false,
        dependencies: Vec::new(),
    }))
}

fn price_for_notional_metric(config: &SignalConfig) -> Result<PriceForNotionalMetric, BuildError> {
    let Some(value) = config.params.get("metric") else {
        return Ok(PriceForNotionalMetric::Mean);
    };
    let Some(metric) = value.as_str() else {
        return Err(BuildError::InvalidField {
            signal: config.id.clone(),
            field: "metric".to_owned(),
            message: "must be a string".to_owned(),
        });
    };
    match metric {
        "bid" => Ok(PriceForNotionalMetric::Bid),
        "ask" => Ok(PriceForNotionalMetric::Ask),
        "mean" => Ok(PriceForNotionalMetric::Mean),
        _ => Err(BuildError::InvalidField {
            signal: config.id.clone(),
            field: "metric".to_owned(),
            message: "must be 'bid', 'ask', or 'mean'".to_owned(),
        }),
    }
}

fn price_for_notional(
    levels: &[BookLevel],
    target_notional: f64,
    invalid_if_out_of_size: bool,
) -> Option<f64> {
    let mut remaining = target_notional;
    let mut filled_qty = 0.0;
    let mut outermost_price = None;
    for level in levels {
        outermost_price = Some(level.price);
        let level_notional = level.price * level.quantity;
        let filled_notional = remaining.min(level_notional);
        filled_qty += filled_notional / level.price;
        remaining -= filled_notional;
        if remaining <= 0.0 {
            return Some(target_notional / filled_qty);
        }
    }
    if invalid_if_out_of_size {
        None
    } else {
        outermost_price.map(|price| target_notional / (filled_qty + remaining / price))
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
    fn price_for_notional_averages_bid_and_ask_fill_prices() {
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

        assert_signal_number_close(&runtime, "PriceForNotional:depth", 1350.0 / 143.0);
        assert!(runtime.is_valid(&SignalId::from("PriceForNotional:depth")));
    }

    #[test]
    fn price_for_notional_metric_selects_bid_ask_or_mean_fill_price() {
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

        assert_signal_number_close(&runtime, "PriceForNotional:bid", 96.0 / 11.0);
        assert_signal_number_close(&runtime, "PriceForNotional:ask", 132.0 / 13.0);
        assert_signal_number_close(&runtime, "PriceForNotional:mean", 1350.0 / 143.0);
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

        assert_signal_number_close(&runtime, "PriceForNotional:bid", 1600.0 / 199.0);
        assert_signal_number_close(&runtime, "PriceForNotional:ask", 10.0);
        assert_signal_number_close(&runtime, "PriceForNotional:mean", 1795.0 / 199.0);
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
}
