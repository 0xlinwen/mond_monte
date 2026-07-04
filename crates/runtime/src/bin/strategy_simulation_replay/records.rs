use algo_mm_core::Timestamp;
use algo_mm_execution::OrderEvent;
use algo_mm_post_trade::FillRecord;
use algo_mm_strategy::{StrategyMetrics, StrategyMode, StrategyState};

pub(crate) fn record_latest_metrics_and_state(
    timestamp: Timestamp,
    metrics: Option<StrategyMetrics>,
    state: &StrategyState,
    last_metrics: &mut Option<StrategyMetrics>,
    state_records: &mut Vec<SimulationStateRecord>,
) {
    let mode_changed = state_records
        .last()
        .is_some_and(|record| record.mode != state.mode);
    let initial_mode_ready =
        state_records.is_empty() && (metrics.is_some() || state.mode != StrategyMode::Normal);
    if initial_mode_ready || mode_changed {
        state_records.push(SimulationStateRecord::new(timestamp, state, metrics));
    }
    if let Some(metrics) = metrics {
        *last_metrics = Some(metrics);
    }
}

#[derive(Clone, Debug)]
pub(crate) enum SimulationResponseRecord {
    Accepted {
        timestamp: Timestamp,
        prod_strategy_id: u64,
        client_order_id: String,
        venue_order_id: String,
    },
    CancelAccepted {
        timestamp: Timestamp,
        prod_strategy_id: u64,
        client_order_id: String,
    },
    ModifyAccepted {
        timestamp: Timestamp,
        prod_strategy_id: u64,
        client_order_id: String,
    },
    Expired {
        timestamp: Timestamp,
        prod_strategy_id: u64,
        client_order_id: String,
    },
    Fill(FillRecord),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SimulationStateRecord {
    pub(crate) timestamp: Timestamp,
    pub(crate) mode: StrategyMode,
    pub(crate) position: f64,
    pub(crate) pnl: Option<f64>,
    pub(crate) high_water_mark: f64,
    pub(crate) drawdown: Option<f64>,
    pub(crate) fair_value: Option<f64>,
    pub(crate) fair_value_is_valid: bool,
}

impl SimulationStateRecord {
    fn new(timestamp: Timestamp, state: &StrategyState, metrics: Option<StrategyMetrics>) -> Self {
        Self {
            timestamp,
            mode: state.mode,
            position: metrics.map_or_else(|| state.position(), |metrics| metrics.position),
            pnl: metrics.map(|metrics| metrics.pnl),
            high_water_mark: metrics
                .map_or(state.high_water_mark, |metrics| metrics.high_water_mark),
            drawdown: metrics.map(|metrics| metrics.drawdown),
            fair_value: metrics.map(|metrics| metrics.fair_value),
            fair_value_is_valid: metrics.is_some(),
        }
    }
}

pub(crate) fn record_response(
    event: Option<&OrderEvent>,
    fill_record: Option<&FillRecord>,
    prod_strategy_id: u64,
    responses: &mut Vec<SimulationResponseRecord>,
) {
    match event {
        Some(OrderEvent::Accepted {
            timestamp,
            client_order_id,
            venue_order_id,
        }) => responses.push(SimulationResponseRecord::Accepted {
            timestamp: *timestamp,
            prod_strategy_id,
            client_order_id: client_order_id.to_string(),
            venue_order_id: venue_order_id.to_string(),
        }),
        Some(OrderEvent::CancelAccepted {
            timestamp,
            client_order_id,
        }) => responses.push(SimulationResponseRecord::CancelAccepted {
            timestamp: *timestamp,
            prod_strategy_id,
            client_order_id: client_order_id.to_string(),
        }),
        Some(OrderEvent::ModifyAccepted {
            timestamp,
            client_order_id,
            ..
        }) => responses.push(SimulationResponseRecord::ModifyAccepted {
            timestamp: *timestamp,
            prod_strategy_id,
            client_order_id: client_order_id.to_string(),
        }),
        Some(OrderEvent::Expired {
            timestamp,
            client_order_id,
        }) => responses.push(SimulationResponseRecord::Expired {
            timestamp: *timestamp,
            prod_strategy_id,
            client_order_id: client_order_id.to_string(),
        }),
        Some(OrderEvent::Filled { .. }) => {
            if let Some(fill_record) = fill_record {
                responses.push(SimulationResponseRecord::Fill(fill_record.clone()));
            }
        }
        _ => {}
    }
}
