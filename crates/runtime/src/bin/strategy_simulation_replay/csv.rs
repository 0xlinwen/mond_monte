use crate::records::{SimulationResponseRecord, SimulationStateRecord};
use algo_mm_core::{OrderType, Side, TimeInForce, Timestamp};
use algo_mm_post_trade::{ActionRecord, ActionTriggerType, ActionType, PostTradeRecord};
use std::{
    collections::BTreeMap,
    fmt::{Display, Write as FmtWrite},
    fs::{self, File},
    io::{self, BufWriter, Write},
    path::Path,
};

const CSV_BUFFER_CAPACITY: usize = 1024 * 1024;

pub(crate) fn write_simulation_csv_logs(
    records: &[PostTradeRecord],
    responses: &[SimulationResponseRecord],
    states: &[SimulationStateRecord],
    action_log_path: &Path,
    response_log_path: &Path,
    state_log_path: &Path,
) -> io::Result<(usize, usize, usize, usize)> {
    let response_fills = responses
        .iter()
        .filter(|record| matches!(record, SimulationResponseRecord::Fill(_)))
        .count();
    let csv_context = SimulationCsvContext::new(records);

    let mut actions_csv = CsvFile::create(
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
    )?;
    for record in records {
        if let PostTradeRecord::Action(record) = record {
            actions_csv.write_row(|row| write_action_csv_row(row, record, &csv_context))?;
        }
    }
    actions_csv.flush()?;

    let mut responses_csv = CsvFile::create(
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
    )?;
    for record in responses {
        responses_csv.write_row(|row| write_response_csv_row(row, record, &csv_context))?;
    }
    responses_csv.flush()?;

    let mut states_csv = CsvFile::create(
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
    )?;
    for record in states {
        states_csv.write_row(|row| write_state_csv_row(row, record))?;
    }
    states_csv.flush()?;

    Ok((
        csv_context.submits,
        csv_context.cancels,
        csv_context.fills,
        response_fills,
    ))
}

struct SimulationCsvContext<'a> {
    display_client_order_ids: BTreeMap<&'a str, usize>,
    submit_actions: BTreeMap<&'a str, &'a ActionRecord>,
    cancel_actions: BTreeMap<&'a str, &'a ActionRecord>,
    modify_actions: BTreeMap<&'a str, &'a ActionRecord>,
    submits: usize,
    cancels: usize,
    fills: usize,
}

impl<'a> SimulationCsvContext<'a> {
    fn new(records: &'a [PostTradeRecord]) -> Self {
        let mut display_client_order_ids = BTreeMap::new();
        let mut submit_actions = BTreeMap::new();
        let mut cancel_actions = BTreeMap::new();
        let mut modify_actions = BTreeMap::new();
        let mut submits = 0;
        let mut cancels = 0;
        let mut fills = 0;

        for record in records {
            let PostTradeRecord::Action(action) = record else {
                fills += 1;
                continue;
            };
            match action.action_type {
                ActionType::Submit | ActionType::IocSubmit => submits += 1,
                ActionType::Cancel => cancels += 1,
                ActionType::Modify => {}
            }
            let Some(client_order_id) = action.client_order_id.as_ref() else {
                continue;
            };
            let raw_id = client_order_id.as_str();
            match action.action_type {
                ActionType::Submit | ActionType::IocSubmit => {
                    let next_id = display_client_order_ids.len() + 1;
                    display_client_order_ids.entry(raw_id).or_insert(next_id);
                    submit_actions.entry(raw_id).or_insert(action);
                }
                ActionType::Cancel => {
                    cancel_actions.insert(raw_id, action);
                }
                ActionType::Modify => {
                    modify_actions.insert(raw_id, action);
                }
            }
        }

        Self {
            display_client_order_ids,
            submit_actions,
            cancel_actions,
            modify_actions,
            submits,
            cancels,
            fills,
        }
    }

    fn write_display_client_order_id<W: Write>(
        &self,
        row: &mut CsvRow<'_, W>,
        client_order_id: &str,
    ) -> io::Result<()> {
        if let Some(display_id) = self.display_client_order_ids.get(client_order_id) {
            row.field_display(*display_id)
        } else {
            row.field_str(client_order_id)
        }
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

fn write_action_csv_row(
    row: &mut CsvRow<'_, impl Write>,
    record: &ActionRecord,
    context: &SimulationCsvContext<'_>,
) -> io::Result<()> {
    row.field_display(record.timestamp)?;
    row.field_display_escaped(&record.strategy_id)?;
    row.field_display(record.prod_strategy_id)?;
    row.field_display_escaped(&record.actor_id)?;
    row.field_str(&record.actor_type)?;
    row.field_str(strategy_mode_text(record.strategy_mode))?;
    row.field_str(action_type_text(record.action_type))?;
    row.field_str(trigger_type_text(record.trigger_type))?;
    if let Some(client_order_id) = record.client_order_id.as_ref() {
        context.write_display_client_order_id(row, client_order_id.as_str())?;
    } else {
        row.empty_field()?;
    }
    row.field_display_escaped(&record.instrument)?;
    row.field_str(side_text(record.side))?;
    row.field_option_display(record.price)?;
    row.field_option_display(record.quantity)?;
    row.field_option_str(record.order_type.map(order_type_text))?;
    row.field_option_str(record.time_in_force.map(time_in_force_text))?;
    row.field_display(record.position_instr)?;
    row.field_display(record.strategy_position)?;
    row.field_display_escaped(&record.fair_value_signal_id)?;
    row.field_display(record.fair_value)?;
    row.field_display(record.fair_value_is_valid)?;
    row.field_option_display(record.bbo.best_bid_price)?;
    row.field_option_display(record.bbo.best_bid_quantity)?;
    row.field_option_display(record.bbo.best_ask_price)?;
    row.field_option_display(record.bbo.best_ask_quantity)
}

fn write_response_csv_row(
    row: &mut CsvRow<'_, impl Write>,
    record: &SimulationResponseRecord,
    context: &SimulationCsvContext<'_>,
) -> io::Result<()> {
    match record {
        SimulationResponseRecord::Accepted {
            timestamp,
            prod_strategy_id,
            client_order_id,
            venue_order_id,
        } => write_response_event_csv_row(
            row,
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
        } => write_response_event_csv_row(
            row,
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
        } => write_response_event_csv_row(
            row,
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
        } => write_response_event_csv_row(
            row,
            *timestamp,
            "expired",
            *prod_strategy_id,
            client_order_id,
            None,
            context.submit_action(client_order_id),
            context,
        ),
        SimulationResponseRecord::Fill(record) => {
            row.field_display(record.timestamp)?;
            row.field_str("fill")?;
            row.field_display_escaped(&record.strategy_id)?;
            row.field_display(record.prod_strategy_id)?;
            row.field_display_escaped(&record.actor_id)?;
            row.field_str(&record.actor_type)?;
            context.write_display_client_order_id(row, record.client_order_id.as_str())?;
            row.empty_field()?;
            row.field_str(&record.transaction_hash)?;
            row.field_display_escaped(&record.instrument)?;
            row.field_str(side_text(record.side))?;
            row.field_display(record.price)?;
            row.field_display(record.quantity)?;
            row.field_display(record.remaining_quantity)?;
            row.field_display(record.fee_quote)?;
            row.field_display(record.position_instr_after_fill)?;
            row.field_display(record.strategy_position_after_fill)?;
            row.field_display_escaped(&record.fair_value_signal_id)?;
            row.field_display(record.fair_value)?;
            row.field_display(record.fair_value_is_valid)?;
            row.field_option_display(record.fill_edge_bps)?;
            row.field_option_display(record.bbo.best_bid_price)?;
            row.field_option_display(record.bbo.best_bid_quantity)?;
            row.field_option_display(record.bbo.best_ask_price)?;
            row.field_option_display(record.bbo.best_ask_quantity)
        }
    }
}

fn write_state_csv_row(
    row: &mut CsvRow<'_, impl Write>,
    record: &SimulationStateRecord,
) -> io::Result<()> {
    row.field_display(record.timestamp)?;
    row.field_str(strategy_mode_text(record.mode.into()))?;
    row.field_display(record.position)?;
    row.field_option_display(record.pnl)?;
    row.field_display(record.high_water_mark)?;
    row.field_option_display(record.drawdown)?;
    row.field_option_display(record.fair_value)?;
    row.field_display(record.fair_value_is_valid)
}

fn write_response_event_csv_row(
    row: &mut CsvRow<'_, impl Write>,
    timestamp: Timestamp,
    response_type: &str,
    prod_strategy_id: u64,
    client_order_id: &str,
    venue_order_id: Option<&str>,
    action: Option<&ActionRecord>,
    context: &SimulationCsvContext<'_>,
) -> io::Result<()> {
    if let Some(action) = action {
        row.field_display(timestamp)?;
        row.field_str(response_type)?;
        row.field_display_escaped(&action.strategy_id)?;
        row.field_display(action.prod_strategy_id)?;
        row.field_display_escaped(&action.actor_id)?;
        row.field_str(&action.actor_type)?;
        context.write_display_client_order_id(row, client_order_id)?;
        row.field_option_str(venue_order_id)?;
        row.empty_field()?;
        row.field_display_escaped(&action.instrument)?;
        row.field_str(side_text(action.side))?;
        row.field_option_display(action.price)?;
        row.field_option_display(action.quantity)?;
        write_response_event_remaining_quantity(row, response_type, action)?;
        row.field_str("0")?;
        row.field_display(action.position_instr)?;
        row.field_display(action.strategy_position)?;
        row.field_display_escaped(&action.fair_value_signal_id)?;
        row.field_display(action.fair_value)?;
        row.field_display(action.fair_value_is_valid)?;
        row.empty_field()?;
        row.field_option_display(action.bbo.best_bid_price)?;
        row.field_option_display(action.bbo.best_bid_quantity)?;
        row.field_option_display(action.bbo.best_ask_price)?;
        return row.field_option_display(action.bbo.best_ask_quantity);
    }

    row.field_display(timestamp)?;
    row.field_str(response_type)?;
    row.empty_field()?;
    row.field_display(prod_strategy_id)?;
    row.empty_field()?;
    row.empty_field()?;
    context.write_display_client_order_id(row, client_order_id)?;
    row.field_option_str(venue_order_id)?;
    for _ in 0..17 {
        row.empty_field()?;
    }
    Ok(())
}

fn write_response_event_remaining_quantity(
    row: &mut CsvRow<'_, impl Write>,
    response_type: &str,
    action: &ActionRecord,
) -> io::Result<()> {
    match response_type {
        "accepted" | "modify_accepted" => row.field_option_display(action.quantity),
        "cancel_accepted" => row.field_str("0"),
        _ => row.empty_field(),
    }
}

struct CsvFile<W> {
    file: W,
    scratch: String,
}

impl CsvFile<BufWriter<File>> {
    fn create(path: &Path, header: &[&str]) -> io::Result<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let mut file = BufWriter::with_capacity(CSV_BUFFER_CAPACITY, File::create(path)?);
        write_csv_line(&mut file, header.iter().copied())?;
        Ok(Self {
            file,
            scratch: String::with_capacity(64),
        })
    }
}

impl<W: Write> CsvFile<W> {
    fn write_row(
        &mut self,
        write_fields: impl FnOnce(&mut CsvRow<'_, W>) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut row = CsvRow {
            file: &mut self.file,
            first: true,
            scratch: &mut self.scratch,
        };
        write_fields(&mut row)?;
        row.finish()
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

struct CsvRow<'a, W> {
    file: &'a mut W,
    first: bool,
    scratch: &'a mut String,
}

impl<W: Write> CsvRow<'_, W> {
    fn empty_field(&mut self) -> io::Result<()> {
        self.field_str("")
    }

    fn field_str(&mut self, field: &str) -> io::Result<()> {
        self.write_separator()?;
        write_csv_field(self.file, field)
    }

    fn field_option_str(&mut self, field: Option<&str>) -> io::Result<()> {
        self.field_str(field.unwrap_or_default())
    }

    fn field_display(&mut self, value: impl Display) -> io::Result<()> {
        self.write_separator()?;
        write!(self.file, "{value}")
    }

    fn field_option_display<T: Display>(&mut self, value: Option<T>) -> io::Result<()> {
        if let Some(value) = value {
            self.field_display(value)
        } else {
            self.empty_field()
        }
    }

    fn field_display_escaped(&mut self, value: impl Display) -> io::Result<()> {
        self.write_separator()?;
        self.scratch.clear();
        write!(self.scratch, "{value}").expect("write to string");
        write_csv_field(self.file, self.scratch)
    }

    fn finish(&mut self) -> io::Result<()> {
        self.file.write_all(b"\n")
    }

    fn write_separator(&mut self) -> io::Result<()> {
        if self.first {
            self.first = false;
            Ok(())
        } else {
            self.file.write_all(b",")
        }
    }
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
