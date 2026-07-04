use algo_mm_config::LookaheadConfig;
use algo_mm_core::{InstrumentId, SignalId, Timestamp};
use algo_mm_engine::MarketDataEngine;
use anyhow::{Result, anyhow, bail};
use serde_json::Value as JsonValue;
use std::collections::BTreeSet;

#[derive(Clone)]
pub(crate) struct LookaheadNode {
    pub(crate) id: String,
    signal: SignalId,
    condition: LookaheadCondition,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LookaheadKind {
    Time,
    MarketUpdate,
    Volume,
    Signal,
}

#[derive(Clone)]
enum LookaheadCondition {
    Time {
        delay_ns: Timestamp,
    },
    MarketUpdate(MarketUpdateCondition),
    Volume {
        instrument: InstrumentId,
        volume: f64,
    },
    Signal {
        clock_signal: SignalId,
        threshold_signal: SignalId,
    },
}

#[derive(Clone)]
struct MarketUpdateCondition {
    length: usize,
    trades: bool,
    bbo_updates: bool,
    book_updates: bool,
}

pub(crate) struct LookaheadInstance {
    pub(crate) row_index: usize,
    pub(crate) lookahead_index: usize,
    pub(crate) signal: SignalId,
    condition: LookaheadInstanceCondition,
}

enum LookaheadInstanceCondition {
    Time {
        target_ns: Timestamp,
    },
    MarketUpdate(MarketUpdateInstance),
    Volume {
        instrument: InstrumentId,
        remaining: f64,
    },
    Signal {
        clock_signal: SignalId,
        target: f64,
    },
}

struct MarketUpdateInstance {
    remaining: usize,
    trades: bool,
    bbo_updates: bool,
    book_updates: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct MarketUpdateMatch {
    pub(crate) trade: bool,
    pub(crate) book: bool,
    pub(crate) bbo: bool,
}

impl LookaheadNode {
    pub(crate) fn from_config(config: &LookaheadConfig) -> Result<Self> {
        let id = config
            .id
            .clone()
            .ok_or_else(|| anyhow!("lookahead missing id"))?;
        let lookahead_type = config
            .lookahead_type
            .as_deref()
            .ok_or_else(|| anyhow!("lookahead missing type"))?;
        let (signal, condition) = match lookahead_type {
            "TimeLookahead" => {
                let signal = string_param(config, "signal")?.into();
                let seconds = positive_f64_param(config, "seconds")?;
                let delay_ns = seconds_to_ns(seconds)?;
                (signal, LookaheadCondition::Time { delay_ns })
            }
            "MarketUpdateLookahead" => {
                let signal = string_param(config, "signal")?.into();
                let length = positive_usize_param(config, "length")?;
                let trades = bool_param(config, "trades")?;
                let bbo_updates = bool_param(config, "bbo_updates")?;
                let book_updates = bool_param(config, "book_updates")?;
                if !trades && !bbo_updates && !book_updates {
                    bail!(
                        "MarketUpdateLookahead requires at least one of trades, bbo_updates, or book_updates"
                    );
                }
                (
                    signal,
                    LookaheadCondition::MarketUpdate(MarketUpdateCondition {
                        length,
                        trades,
                        bbo_updates,
                        book_updates,
                    }),
                )
            }
            "VolumeLookahead" => {
                let signal = string_param(config, "signal")?.into();
                let instrument = string_param(config, "instrument")?.into();
                let volume = positive_f64_param(config, "volume")?;
                (signal, LookaheadCondition::Volume { instrument, volume })
            }
            "SignalLookahead" => {
                let signal = string_param(config, "observation_signal")?.into();
                let clock_signal = string_param(config, "clock_signal")?.into();
                let threshold_signal = string_param(config, "threshold_signal")?.into();
                (
                    signal,
                    LookaheadCondition::Signal {
                        clock_signal,
                        threshold_signal,
                    },
                )
            }
            other => bail!(
                "SignalDump currently supports TimeLookahead, MarketUpdateLookahead, VolumeLookahead, and SignalLookahead, got {other}"
            ),
        };

        Ok(Self {
            id,
            signal,
            condition,
        })
    }

    pub(crate) fn instantiate(
        &self,
        row_index: usize,
        lookahead_index: usize,
        timestamp_ns: Timestamp,
        engine: &MarketDataEngine,
        end_ns: Timestamp,
    ) -> Option<LookaheadInstance> {
        let condition = match &self.condition {
            LookaheadCondition::Time { delay_ns } => {
                let target_ns = timestamp_ns.saturating_add(*delay_ns);
                if target_ns >= end_ns {
                    return None;
                }
                LookaheadInstanceCondition::Time { target_ns }
            }
            LookaheadCondition::MarketUpdate(condition) => {
                LookaheadInstanceCondition::MarketUpdate(MarketUpdateInstance {
                    remaining: condition.length,
                    trades: condition.trades,
                    bbo_updates: condition.bbo_updates,
                    book_updates: condition.book_updates,
                })
            }
            LookaheadCondition::Volume { instrument, volume } => {
                LookaheadInstanceCondition::Volume {
                    instrument: instrument.clone(),
                    remaining: *volume,
                }
            }
            LookaheadCondition::Signal {
                clock_signal,
                threshold_signal,
            } => {
                let initial_clock = signal_number(engine, clock_signal)?;
                let threshold = signal_number(engine, threshold_signal)?;
                LookaheadInstanceCondition::Signal {
                    clock_signal: clock_signal.clone(),
                    target: initial_clock + threshold,
                }
            }
        };

        Some(LookaheadInstance {
            row_index,
            lookahead_index,
            signal: self.signal.clone(),
            condition,
        })
    }

    pub(crate) fn kind(&self) -> LookaheadKind {
        match &self.condition {
            LookaheadCondition::Time { .. } => LookaheadKind::Time,
            LookaheadCondition::MarketUpdate(_) => LookaheadKind::MarketUpdate,
            LookaheadCondition::Volume { .. } => LookaheadKind::Volume,
            LookaheadCondition::Signal { .. } => LookaheadKind::Signal,
        }
    }
}

impl LookaheadInstance {
    pub(crate) fn kind(&self) -> LookaheadKind {
        match &self.condition {
            LookaheadInstanceCondition::Time { .. } => LookaheadKind::Time,
            LookaheadInstanceCondition::MarketUpdate(_) => LookaheadKind::MarketUpdate,
            LookaheadInstanceCondition::Volume { .. } => LookaheadKind::Volume,
            LookaheadInstanceCondition::Signal { .. } => LookaheadKind::Signal,
        }
    }

    pub(crate) fn time_target(&self) -> Option<Timestamp> {
        match &self.condition {
            LookaheadInstanceCondition::Time { target_ns } => Some(*target_ns),
            _ => None,
        }
    }

    pub(crate) fn on_market_update(&mut self, update_match: MarketUpdateMatch) -> bool {
        match &mut self.condition {
            LookaheadInstanceCondition::MarketUpdate(instance) => {
                if !instance.matches(update_match) {
                    return false;
                }
                instance.remaining = instance.remaining.saturating_sub(1);
                instance.remaining == 0
            }
            _ => false,
        }
    }

    pub(crate) fn volume_instrument(&self) -> Option<&InstrumentId> {
        match &self.condition {
            LookaheadInstanceCondition::Volume {
                instrument,
                remaining: _,
            } => Some(instrument),
            _ => None,
        }
    }

    pub(crate) fn on_volume_trade(&mut self, quantity: f64) -> bool {
        match &mut self.condition {
            LookaheadInstanceCondition::Volume { remaining, .. } => {
                *remaining -= quantity;
                *remaining <= 0.0
            }
            _ => false,
        }
    }

    pub(crate) fn on_end_of_packet(&mut self, engine: &MarketDataEngine) -> bool {
        match &self.condition {
            LookaheadInstanceCondition::Signal {
                clock_signal,
                target,
            } => signal_number(engine, clock_signal)
                .map(|value| value >= *target)
                .unwrap_or(false),
            _ => false,
        }
    }

    pub(crate) fn clock_signal_changed(&self, dirty_signals: &BTreeSet<SignalId>) -> bool {
        match &self.condition {
            LookaheadInstanceCondition::Signal { clock_signal, .. } => {
                dirty_signals.contains(clock_signal)
            }
            _ => false,
        }
    }
}

impl MarketUpdateInstance {
    fn matches(&self, update_match: MarketUpdateMatch) -> bool {
        (self.trades && update_match.trade)
            || (self.book_updates && update_match.book)
            || (self.bbo_updates && update_match.bbo)
    }
}

fn signal_number(engine: &MarketDataEngine, signal_id: &SignalId) -> Option<f64> {
    engine
        .signal_snapshot(signal_id)
        .filter(|snapshot| snapshot.is_valid)
        .and_then(|snapshot| snapshot.value.as_f64())
}

fn string_param(config: &LookaheadConfig, field: &str) -> Result<String> {
    match config.params.get(field) {
        Some(JsonValue::String(value)) => Ok(value.clone()),
        Some(_) => bail!("Lookahead.{field} must be a string"),
        None => bail!("Lookahead missing {field}"),
    }
}

fn bool_param(config: &LookaheadConfig, field: &str) -> Result<bool> {
    match config.params.get(field) {
        Some(JsonValue::Bool(value)) => Ok(*value),
        Some(_) => bail!("Lookahead.{field} must be a boolean"),
        None => bail!("Lookahead missing {field}"),
    }
}

fn positive_f64_param(config: &LookaheadConfig, field: &str) -> Result<f64> {
    let value = config
        .params
        .get(field)
        .and_then(JsonValue::as_f64)
        .ok_or_else(|| anyhow!("Lookahead.{field} must be a number"))?;
    if value <= 0.0 || !value.is_finite() {
        bail!("Lookahead.{field} must be positive and finite");
    }
    Ok(value)
}

fn positive_usize_param(config: &LookaheadConfig, field: &str) -> Result<usize> {
    let value = config
        .params
        .get(field)
        .and_then(JsonValue::as_u64)
        .ok_or_else(|| anyhow!("Lookahead.{field} must be a positive integer"))?;
    if value == 0 {
        bail!("Lookahead.{field} must be positive");
    }
    usize::try_from(value).map_err(|_| anyhow!("Lookahead.{field} is too large"))
}

fn seconds_to_ns(seconds: f64) -> Result<Timestamp> {
    let ns = seconds * 1_000_000_000.0;
    if !ns.is_finite() || ns <= 0.0 || ns > Timestamp::MAX as f64 {
        bail!("TimeLookahead.seconds is out of range");
    }
    Ok(ns.ceil() as Timestamp)
}
