use crate::records::{SimulationResponseRecord, SimulationStateRecord};
use algo_mm_core::{OrderType, Side, TimeInForce, Timestamp};
use algo_mm_post_trade::{ActionRecord, ActionTriggerType, ActionType, PostTradeRecord};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, BufWriter, Write},
    path::Path,
};

pub(crate) fn write_simulation_csv_logs(
    records: &[PostTradeRecord],
    responses: &[SimulationResponseRecord],
    states: &[SimulationStateRecord],
    action_log_path: &Path,
    response_log_path: &Path,
    state_log_path: &Path,
) -> io::Result<(usize, usize, usize, usize)> {
    let actions = records
        .iter()
        .filter_map(|record| match record {
            PostTradeRecord::Action(record) => Some(record),
            PostTradeRecord::Fill(_) => None,
        })
        .collect::<Vec<_>>();
    let fills = records
        .iter()
        .filter_map(|record| match record {
            PostTradeRecord::Action(_) => None,
            PostTradeRecord::Fill(record) => Some(record),
        })
        .collect::<Vec<_>>();
    let submits = actions
        .iter()
        .filter(|record| {
            matches!(
                record.action_type,
                ActionType::Submit | ActionType::IocSubmit
            )
        })
        .count();
    let cancels = actions
        .iter()
        .filter(|record| record.action_type == ActionType::Cancel)
        .count();
    let response_fills = responses
        .iter()
        .filter(|record| matches!(record, SimulationResponseRecord::Fill(_)))
        .count();
    let csv_context = SimulationCsvContext::new(&actions);

    write_csv(
        action_log_path,
        &[
            "timestamp",
            "strategy_id",
            "prod_strategy_id",
            "actor_id",
            "actor_type",
            "strategy_mode",
            "action_type",
            "trigger_type",
            "client_order_id",
            "instrument",
            "side",
            "price",
            "quantity",
            "order_type",
            "time_in_force",
            "position_instr",
            "strategy_position",
            "fair_value_signal_id",
            "fair_value",
            "fair_value_is_valid",
            "best_bid_price",
            "best_bid_quantity",
            "best_ask_price",
            "best_ask_quantity",
        ],
        actions
            .into_iter()
            .map(|record| action_csv_row(record, &csv_context)),
    )?;
    write_csv(
        response_log_path,
        &[
            "timestamp",
            "response_type",
            "strategy_id",
            "prod_strategy_id",
            "actor_id",
            "actor_type",
            "client_order_id",
            "venue_order_id",
            "transaction_hash",
            "instrument",
            "side",
            "price",
            "quantity",
            "remaining_quantity",
            "fee_quote",
            "position_instr_after_fill",
            "strategy_position_after_fill",
            "fair_value_signal_id",
            "fair_value",
            "fair_value_is_valid",
            "fill_edge_bps",
            "best_bid_price",
            "best_bid_quantity",
            "best_ask_price",
            "best_ask_quantity",
        ],
        responses
            .iter()
            .map(|record| response_csv_row(record, &csv_context)),
    )?;
    write_csv(
        state_log_path,
        &[
            "timestamp",
            "state",
            "position",
            "pnl",
            "high_water_mark",
            "drawdown",
            "fair_value",
            "fair_value_is_valid",
        ],
        states.iter().map(state_csv_row),
    )?;

    Ok((submits, cancels, fills.len(), response_fills))
}

struct SimulationCsvContext<'a> {
    display_client_order_ids: BTreeMap<String, String>,
    submit_actions: BTreeMap<String, &'a ActionRecord>,
    cancel_actions: BTreeMap<String, &'a ActionRecord>,
    modify_actions: BTreeMap<String, &'a ActionRecord>,
}

impl<'a> SimulationCsvContext<'a> {
    fn new(actions: &[&'a ActionRecord]) -> Self {
        let mut display_client_order_ids = BTreeMap::new();
        let mut submit_actions = BTreeMap::new();
        let mut cancel_actions = BTreeMap::new();
        let mut modify_actions = BTreeMap::new();

        for action in actions {
            let Some(client_order_id) = action.client_order_id.as_ref() else {
                continue;
            };
            let raw_id = client_order_id.to_string();
            match action.action_type {
                ActionType::Submit | ActionType::IocSubmit => {
                    let next_id = (display_client_order_ids.len() + 1).to_string();
                    display_client_order_ids
                        .entry(raw_id.clone())
                        .or_insert(next_id);
                    submit_actions.entry(raw_id).or_insert(*action);
                }
                ActionType::Cancel => {
                    cancel_actions.insert(raw_id, *action);
                }
                ActionType::Modify => {
                    modify_actions.insert(raw_id, *action);
                }
            }
        }

        Self {
            display_client_order_ids,
            submit_actions,
            cancel_actions,
            modify_actions,
        }
    }

    fn display_client_order_id(&self, client_order_id: &str) -> String {
        self.display_client_order_ids
            .get(client_order_id)
            .cloned()
            .unwrap_or_else(|| client_order_id.to_owned())
    }

    fn submit_action(&self, client_order_id: &str) -> Option<&'a ActionRecord> {
        self.submit_actions.get(client_order_id).copied()
    }

    fn cancel_action(&self, client_order_id: &str) -> Option<&'a ActionRecord> {
        self.cancel_actions.get(client_order_id).copied()
    }

    fn modify_action(&self, client_order_id: &str) -> Option<&'a ActionRecord> {
        self.modify_actions.get(client_order_id).copied()
    }
}

fn action_csv_row(record: &ActionRecord, context: &SimulationCsvContext<'_>) -> Vec<String> {
    vec![
        record.timestamp.to_string(),
        record.strategy_id.to_string(),
        record.prod_strategy_id.to_string(),
        record.actor_id.to_string(),
        record.actor_type.clone(),
        strategy_mode_text(record.strategy_mode).to_owned(),
        action_type_text(record.action_type).to_owned(),
        trigger_type_text(record.trigger_type).to_owned(),
        record
            .client_order_id
            .as_ref()
            .map(|client_order_id| context.display_client_order_id(client_order_id.as_str()))
            .unwrap_or_default(),
        record.instrument.to_string(),
        side_text(record.side).to_owned(),
        option_to_string(record.price),
        option_to_string(record.quantity),
        record
            .order_type
            .map(order_type_text)
            .unwrap_or_default()
            .to_owned(),
        record
            .time_in_force
            .map(time_in_force_text)
            .unwrap_or_default()
            .to_owned(),
        record.position_instr.to_string(),
        record.strategy_position.to_string(),
        record.fair_value_signal_id.to_string(),
        record.fair_value.to_string(),
        record.fair_value_is_valid.to_string(),
        option_to_string(record.bbo.best_bid_price),
        option_to_string(record.bbo.best_bid_quantity),
        option_to_string(record.bbo.best_ask_price),
        option_to_string(record.bbo.best_ask_quantity),
    ]
}

fn response_csv_row(
    record: &SimulationResponseRecord,
    context: &SimulationCsvContext<'_>,
) -> Vec<String> {
    match record {
        SimulationResponseRecord::Accepted {
            timestamp,
            prod_strategy_id,
            client_order_id,
            venue_order_id,
        } => response_event_csv_row(
            *timestamp,
            "accepted",
            *prod_strategy_id,
            client_order_id,
            Some(venue_order_id.as_str()),
            context.submit_action(client_order_id),
            context,
        ),
        SimulationResponseRecord::CancelAccepted {
            timestamp,
            prod_strategy_id,
            client_order_id,
        } => response_event_csv_row(
            *timestamp,
            "cancel_accepted",
            *prod_strategy_id,
            client_order_id,
            None,
            context.cancel_action(client_order_id),
            context,
        ),
        SimulationResponseRecord::ModifyAccepted {
            timestamp,
            prod_strategy_id,
            client_order_id,
        } => response_event_csv_row(
            *timestamp,
            "modify_accepted",
            *prod_strategy_id,
            client_order_id,
            None,
            context.modify_action(client_order_id),
            context,
        ),
        SimulationResponseRecord::Expired {
            timestamp,
            prod_strategy_id,
            client_order_id,
        } => response_event_csv_row(
            *timestamp,
            "expired",
            *prod_strategy_id,
            client_order_id,
            None,
            context.submit_action(client_order_id),
            context,
        ),
        SimulationResponseRecord::Fill(record) => vec![
            record.timestamp.to_string(),
            "fill".to_owned(),
            record.strategy_id.to_string(),
            record.prod_strategy_id.to_string(),
            record.actor_id.to_string(),
            record.actor_type.clone(),
            context.display_client_order_id(record.client_order_id.as_str()),
            String::new(),
            record.transaction_hash.clone(),
            record.instrument.to_string(),
            side_text(record.side).to_owned(),
            record.price.to_string(),
            record.quantity.to_string(),
            record.remaining_quantity.to_string(),
            record.fee_quote.to_string(),
            record.position_instr_after_fill.to_string(),
            record.strategy_position_after_fill.to_string(),
            record.fair_value_signal_id.to_string(),
            record.fair_value.to_string(),
            record.fair_value_is_valid.to_string(),
            option_to_string(record.fill_edge_bps),
            option_to_string(record.bbo.best_bid_price),
            option_to_string(record.bbo.best_bid_quantity),
            option_to_string(record.bbo.best_ask_price),
            option_to_string(record.bbo.best_ask_quantity),
        ],
    }
}

fn state_csv_row(record: &SimulationStateRecord) -> Vec<String> {
    vec![
        record.timestamp.to_string(),
        strategy_mode_text(record.mode.into()).to_owned(),
        record.position.to_string(),
        option_to_string(record.pnl),
        record.high_water_mark.to_string(),
        option_to_string(record.drawdown),
        option_to_string(record.fair_value),
        record.fair_value_is_valid.to_string(),
    ]
}

fn response_event_csv_row(
    timestamp: Timestamp,
    response_type: &str,
    prod_strategy_id: u64,
    client_order_id: &str,
    venue_order_id: Option<&str>,
    action: Option<&ActionRecord>,
    context: &SimulationCsvContext<'_>,
) -> Vec<String> {
    let display_client_order_id = context.display_client_order_id(client_order_id);
    if let Some(action) = action {
        return vec![
            timestamp.to_string(),
            response_type.to_owned(),
            action.strategy_id.to_string(),
            action.prod_strategy_id.to_string(),
            action.actor_id.to_string(),
            action.actor_type.clone(),
            display_client_order_id,
            venue_order_id.unwrap_or_default().to_owned(),
            String::new(),
            action.instrument.to_string(),
            side_text(action.side).to_owned(),
            option_to_string(action.price),
            option_to_string(action.quantity),
            response_event_remaining_quantity(response_type, action),
            "0".to_owned(),
            action.position_instr.to_string(),
            action.strategy_position.to_string(),
            action.fair_value_signal_id.to_string(),
            action.fair_value.to_string(),
            action.fair_value_is_valid.to_string(),
            String::new(),
            option_to_string(action.bbo.best_bid_price),
            option_to_string(action.bbo.best_bid_quantity),
            option_to_string(action.bbo.best_ask_price),
            option_to_string(action.bbo.best_ask_quantity),
        ];
    }

    vec![
        timestamp.to_string(),
        response_type.to_owned(),
        String::new(),
        prod_strategy_id.to_string(),
        String::new(),
        String::new(),
        display_client_order_id,
        venue_order_id.unwrap_or_default().to_owned(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
    ]
}

fn response_event_remaining_quantity(response_type: &str, action: &ActionRecord) -> String {
    match response_type {
        "accepted" => option_to_string(action.quantity),
        "modify_accepted" => option_to_string(action.quantity),
        "cancel_accepted" => "0".to_owned(),
        _ => String::new(),
    }
}

fn write_csv(
    path: &Path,
    header: &[&str],
    rows: impl IntoIterator<Item = Vec<String>>,
) -> io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let mut file = BufWriter::new(File::create(path)?);
    write_csv_line(&mut file, header.iter().copied())?;
    for row in rows {
        write_csv_line(&mut file, row)?;
    }
    file.flush()
}

fn write_csv_line(
    file: &mut impl Write,
    fields: impl IntoIterator<Item = impl AsRef<str>>,
) -> io::Result<()> {
    for (index, field) in fields.into_iter().enumerate() {
        if index > 0 {
            file.write_all(b",")?;
        }
        write_csv_field(file, field.as_ref())?;
    }
    file.write_all(b"\n")
}

fn write_csv_field(file: &mut impl Write, field: &str) -> io::Result<()> {
    if !field
        .bytes()
        .any(|byte| matches!(byte, b',' | b'"' | b'\n' | b'\r'))
    {
        return file.write_all(field.as_bytes());
    }

    file.write_all(b"\"")?;
    for (index, chunk) in field.split('"').enumerate() {
        if index > 0 {
            file.write_all(b"\"\"")?;
        }
        file.write_all(chunk.as_bytes())?;
    }
    file.write_all(b"\"")
}

fn strategy_mode_text(mode: algo_mm_post_trade::RecordStrategyMode) -> &'static str {
    match mode {
        algo_mm_post_trade::RecordStrategyMode::Normal => "normal",
        algo_mm_post_trade::RecordStrategyMode::ReducePosition => "reduce_position",
        algo_mm_post_trade::RecordStrategyMode::NormalPaused => "normal_paused",
        algo_mm_post_trade::RecordStrategyMode::ReducePositionPaused => "reduce_position_paused",
        algo_mm_post_trade::RecordStrategyMode::Stopped => "stopped",
    }
}

fn action_type_text(action_type: ActionType) -> &'static str {
    match action_type {
        ActionType::Submit => "submit",
        ActionType::Cancel => "cancel",
        ActionType::IocSubmit => "ioc_submit",
        ActionType::Modify => "modify",
    }
}

fn trigger_type_text(trigger_type: ActionTriggerType) -> &'static str {
    match trigger_type {
        ActionTriggerType::MarketData => "market_data",
        ActionTriggerType::EndOfPacket => "end_of_packet",
        ActionTriggerType::TimeClock => "time_clock",
        ActionTriggerType::Accepted => "accepted",
        ActionTriggerType::Rejected => "rejected",
        ActionTriggerType::CancelAccepted => "cancel_accepted",
        ActionTriggerType::CancelRejected => "cancel_rejected",
        ActionTriggerType::ModifyAccepted => "modify_accepted",
        ActionTriggerType::ModifyRejected => "modify_rejected",
        ActionTriggerType::Fill => "fill",
        ActionTriggerType::Expired => "expired",
    }
}

fn side_text(side: Side) -> &'static str {
    match side {
        Side::Buy => "buy",
        Side::Sell => "sell",
    }
}

fn order_type_text(order_type: OrderType) -> &'static str {
    match order_type {
        OrderType::Limit => "limit",
        OrderType::Ioc => "ioc",
    }
}

fn time_in_force_text(time_in_force: TimeInForce) -> &'static str {
    match time_in_force {
        TimeInForce::Gtc => "gtc",
        TimeInForce::Ioc => "ioc",
    }
}

fn option_to_string<T: ToString>(value: Option<T>) -> String {
    value.map(|value| value.to_string()).unwrap_or_default()
}
