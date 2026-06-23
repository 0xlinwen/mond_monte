//! `PriceForSize` signal.
//!
//! Parameters:
//! - `instrument`: feed instrument to observe.
//! - `target_qty`: positive quantity to walk through aggregate book depth.
//! - `metric`: `mean`, `bid`, or `ask`. Defaults to `mean` for older configs.
//! - `invalid_if_out_of_size`: if `true`, insufficient displayed depth makes
//!   the signal invalid. Defaults to `true`.
//!
//! Behavior:
//! - Subscribes to book updates for `instrument`.
//! - `mean` walks bid depth to price a sale of `target_qty`, walks ask depth to
//!   price a purchase of `target_qty`, and emits the average of those two VWAP
//!   prices. It is invalid unless both sides have enough displayed quantity.
//! - `bid` walks only bid depth and emits the average fill price to sell
//!   `target_qty`.
//! - `ask` walks only ask depth and emits the average fill price to buy
//!   `target_qty`.
//! - When `invalid_if_out_of_size` is `false`, the outermost available level on
//!   a non-empty side is treated as having all remaining size.

use algo_mm_config::SignalConfig;
use algo_mm_core::{BookLevel, InstrumentId, SignalId};
use algo_mm_feed::FeedBookUpdate;

use crate::{
    BuildError, MutableSignalState, Signal, SignalContext, SignalUpdate, SignalValue,
    optional_bool_param, required_f64_param, required_id, required_string_param,
};

#[derive(Clone, Debug)]
struct PriceForSizeSignal {
    id: SignalId,
    book_update_subscriptions: Vec<InstrumentId>,
    target_qty: f64,
    metric: PriceForSizeMetric,
    invalid_if_out_of_size: bool,
    value: SignalValue,
    is_valid: bool,
    dependencies: Vec<SignalId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PriceForSizeMetric {
    Bid,
    Ask,
    Mean,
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
        let bid_price = || {
            price_for_size(
                &event.feed.buy_book().aggregate_levels(),
                self.target_qty,
                self.invalid_if_out_of_size,
            )
        };
        let ask_price = || {
            price_for_size(
                &event.feed.sell_book().aggregate_levels(),
                self.target_qty,
                self.invalid_if_out_of_size,
            )
        };
        self.set_number_and_validity(match self.metric {
            PriceForSizeMetric::Bid => bid_price(),
            PriceForSizeMetric::Ask => ask_price(),
            PriceForSizeMetric::Mean => match (bid_price(), ask_price()) {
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
    let metric = price_for_size_metric(config)?;
    let invalid_if_out_of_size = optional_bool_param(config, "invalid_if_out_of_size", true)?;

    Ok(Box::new(PriceForSizeSignal {
        id: required_id(config)?,
        book_update_subscriptions: vec![required_string_param(config, "instrument")?.into()],
        target_qty,
        metric,
        invalid_if_out_of_size,
        value: SignalValue::default(),
        is_valid: false,
        dependencies: Vec::new(),
    }))
}

fn price_for_size_metric(config: &SignalConfig) -> Result<PriceForSizeMetric, BuildError> {
    let Some(value) = config.params.get("metric") else {
        return Ok(PriceForSizeMetric::Mean);
    };
    let Some(metric) = value.as_str() else {
        return Err(BuildError::InvalidField {
            signal: config.id.clone(),
            field: "metric".to_owned(),
            message: "must be a string".to_owned(),
        });
    };
    match metric {
        "bid" => Ok(PriceForSizeMetric::Bid),
        "ask" => Ok(PriceForSizeMetric::Ask),
        "mean" => Ok(PriceForSizeMetric::Mean),
        _ => Err(BuildError::InvalidField {
            signal: config.id.clone(),
            field: "metric".to_owned(),
            message: "must be 'bid', 'ask', or 'mean'".to_owned(),
        }),
    }
}

fn price_for_size(
    levels: &[BookLevel],
    target_qty: f64,
    invalid_if_out_of_size: bool,
) -> Option<f64> {
    let mut remaining = target_qty;
    let mut notional = 0.0;
    let mut outermost_price = None;
    for level in levels {
        outermost_price = Some(level.price);
        let filled_qty = remaining.min(level.quantity);
        notional += filled_qty * level.price;
        remaining -= filled_qty;
        if remaining <= 0.0 {
            return Some(notional / target_qty);
        }
    }
    if invalid_if_out_of_size {
        None
    } else {
        outermost_price.map(|price| (notional + remaining * price) / target_qty)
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
    fn price_for_size_averages_bid_and_ask_fill_prices() {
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
            vec![(10.0, 2.0), (12.0, 5.0)],
        );

        assert_signal_number_close(&runtime, "PriceForSize:depth", 141.0 / 14.0);
        assert!(runtime.is_valid(&SignalId::from("PriceForSize:depth")));
    }

    #[test]
    fn price_for_size_metric_selects_bid_ask_or_mean_fill_price() {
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

        assert_signal_number_close(&runtime, "PriceForSize:bid", 61.0 / 7.0);
        assert_signal_number_close(&runtime, "PriceForSize:ask", 72.0 / 7.0);
        assert_signal_number_close(&runtime, "PriceForSize:mean", 133.0 / 14.0);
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

        assert_signal_number_close(&runtime, "PriceForSize:bid", 8.05);
        assert_signal_number_close(&runtime, "PriceForSize:ask", 10.0);
        assert_signal_number_close(&runtime, "PriceForSize:mean", 9.025);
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
}
