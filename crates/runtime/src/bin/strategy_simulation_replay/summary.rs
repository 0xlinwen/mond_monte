use algo_mm_core::SignalId;
use algo_mm_strategy::{StrategyEngine, StrategyMetrics, StrategyState};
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

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub(crate) struct SimulationSummary {
    pub(crate) pnl: f64,
    pub(crate) num_orders_sent: usize,
    pub(crate) num_orders_cancelled: usize,
    pub(crate) num_fills: usize,
    pub(crate) ending_position: f64,
}

pub(crate) fn final_pnl(
    engine: &StrategyEngine,
    last_metrics: Option<StrategyMetrics>,
) -> Result<f64> {
    if let Some(snapshot) = engine.market_data.signal_snapshot(&engine.pnl_valuation)
        && snapshot.is_valid
        && let Some(fair_value) = snapshot.value.as_f64()
    {
        return Ok(engine.strategy.state.pnl(fair_value));
    }
    last_metrics
        .map(|metrics| metrics.pnl)
        .ok_or_else(|| anyhow!("strategy produced no valid PnL valuation during simulation"))
}

pub(crate) fn final_pnl_from_snapshots(
    state: &StrategyState,
    pnl_valuation: &SignalId,
    fair_values: &BTreeMap<SignalId, SignalSnapshot>,
    last_metrics: Option<StrategyMetrics>,
) -> Result<f64> {
    if let Some(snapshot) = fair_values.get(pnl_valuation)
        && snapshot.is_valid
        && let Some(fair_value) = snapshot.value.as_f64()
    {
        return Ok(state.pnl(fair_value));
    }
    last_metrics
        .map(|metrics| metrics.pnl)
        .ok_or_else(|| anyhow!("strategy produced no valid PnL valuation during simulation"))
}
