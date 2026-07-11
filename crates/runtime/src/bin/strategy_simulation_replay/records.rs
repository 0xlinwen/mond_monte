use algo_mm_core::{BookEvent, InstrumentId, Timestamp};
use algo_mm_execution::OrderEvent;
use algo_mm_post_trade::{
    ActionRecord, ActionType, BboRecord, FillRecord, PostTradeRecord, PostTradeResponseRecord,
};
use algo_mm_strategy::{StrategyMetrics, StrategyMode, StrategyState};
use std::collections::BTreeMap;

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

pub(crate) type SimulationResponseRecord = PostTradeResponseRecord;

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
    records: &[PostTradeRecord],
    books: &BTreeMap<InstrumentId, BookEvent>,
    responses: &mut Vec<SimulationResponseRecord>,
) {
    if let Some(event) = event
        && let Some(record) = PostTradeResponseRecord::from_order_event_with_bbo(
            event,
            fill_record,
            prod_strategy_id,
            response_bbo(event, records, books),
        )
    {
        responses.push(record);
    }
}

fn response_bbo(
    event: &OrderEvent,
    records: &[PostTradeRecord],
    books: &BTreeMap<InstrumentId, BookEvent>,
) -> Option<BboRecord> {
    let action = response_action(event, records)?;
    books.get(&action.instrument).map(BboRecord::from_book)
}

fn response_action<'a>(
    event: &OrderEvent,
    records: &'a [PostTradeRecord],
) -> Option<&'a ActionRecord> {
    let client_order_id = event.client_order_id();
    records.iter().rev().find_map(|record| {
        let PostTradeRecord::Action(action) = record else {
            return None;
        };
        let action_client_order_id = action.client_order_id.as_ref()?;
        (action_client_order_id == client_order_id && response_matches_action(event, action))
            .then_some(action)
    })
}

fn response_matches_action(event: &OrderEvent, action: &ActionRecord) -> bool {
    match event {
        OrderEvent::Accepted { .. } | OrderEvent::Rejected { .. } | OrderEvent::Expired { .. } => {
            matches!(
                action.action_type,
                ActionType::Submit | ActionType::IocSubmit
            )
        }
        OrderEvent::CancelAccepted { .. } | OrderEvent::CancelRejected { .. } => {
            action.action_type == ActionType::Cancel
        }
        OrderEvent::ModifyAccepted { .. } | OrderEvent::ModifyRejected { .. } => {
            action.action_type == ActionType::Modify
        }
        OrderEvent::Filled { .. } => false,
    }
}
