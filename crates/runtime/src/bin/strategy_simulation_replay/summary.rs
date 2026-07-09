use algo_mm_core::{InstrumentId, SignalId};
use algo_mm_strategy::{StrategyEngine, StrategyMetrics, StrategyRuntime};
use algo_mm_valuation::SignalSnapshot;
use anyhow::{Result, anyhow};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub(crate) enum SimulationRunSummary {
    Single(SimulationSummary),
    Multi {
        strategies: BTreeMap<String, SimulationSummary>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct SimulationSummary {
    pub(crate) pnl: f64,
    pub(crate) pnl_valuation: BTreeMap<InstrumentId, f64>,
    pub(crate) num_orders_sent: usize,
    pub(crate) num_orders_cancelled: usize,
    pub(crate) num_fills: usize,
    pub(crate) ending_position: BTreeMap<InstrumentId, f64>,
}

pub(crate) fn final_pnl(
    engine: &StrategyEngine,
    last_pnl_valuations: Option<&BTreeMap<InstrumentId, f64>>,
    last_metrics: Option<StrategyMetrics>,
) -> Result<f64> {
    let valuations = final_pnl_valuations(engine, last_pnl_valuations, last_metrics)?;
    pnl_from_valuations(&engine.strategy, &valuations)
}

pub(crate) fn final_pnl_from_snapshots(
    engine: &StrategyEngine,
    fair_values: &BTreeMap<SignalId, SignalSnapshot>,
    last_pnl_valuations: Option<&BTreeMap<InstrumentId, f64>>,
    last_metrics: Option<StrategyMetrics>,
) -> Result<f64> {
    let valuations = final_pnl_valuations_from_snapshots(
        engine,
        fair_values,
        last_pnl_valuations,
        last_metrics,
    )?;
    pnl_from_valuations(&engine.strategy, &valuations)
}

pub(crate) fn final_pnl_valuations(
    engine: &StrategyEngine,
    last_pnl_valuations: Option<&BTreeMap<InstrumentId, f64>>,
    last_metrics: Option<StrategyMetrics>,
) -> Result<BTreeMap<InstrumentId, f64>> {
    engine
        .pnl_valuation_values()
        .or_else(|| last_pnl_valuations.cloned())
        .or_else(|| last_metrics.map(|metrics| fallback_valuations(engine, metrics.fair_value)))
        .ok_or_else(|| anyhow!("strategy produced no valid PnL valuation during simulation"))
}

pub(crate) fn final_pnl_valuations_from_snapshots(
    engine: &StrategyEngine,
    fair_values: &BTreeMap<SignalId, SignalSnapshot>,
    last_pnl_valuations: Option<&BTreeMap<InstrumentId, f64>>,
    last_metrics: Option<StrategyMetrics>,
) -> Result<BTreeMap<InstrumentId, f64>> {
    engine
        .pnl_valuation_values_from(fair_values)
        .or_else(|| last_pnl_valuations.cloned())
        .or_else(|| last_metrics.map(|metrics| fallback_valuations(engine, metrics.fair_value)))
        .ok_or_else(|| anyhow!("strategy produced no valid PnL valuation during simulation"))
}

pub(crate) fn ending_positions(engine: &StrategyEngine) -> BTreeMap<InstrumentId, f64> {
    let mut positions = BTreeMap::new();
    for slot in engine.strategy.actors() {
        positions.entry(slot.instrument.clone()).or_insert(0.0);
    }
    for (instrument, position) in engine.strategy.positions_by_instrument() {
        positions.insert(instrument.clone(), *position);
    }
    positions
}

fn pnl_from_valuations(
    strategy: &StrategyRuntime,
    valuations: &BTreeMap<InstrumentId, f64>,
) -> Result<f64> {
    let position_value = strategy
        .position_value(valuations)
        .ok_or_else(|| anyhow!("strategy has no PnL valuation for an open position"))?;
    Ok(strategy.state.pnl_from_position_value(position_value))
}

fn fallback_valuations(engine: &StrategyEngine, fair_value: f64) -> BTreeMap<InstrumentId, f64> {
    engine
        .pnl_valuations
        .keys()
        .map(|instrument| (instrument.clone(), fair_value))
        .collect()
}
