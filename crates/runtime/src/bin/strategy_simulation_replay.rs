use algo_mm_config::StrategyConfig;
use algo_mm_core::{InstrumentId, OrderType, Side, SignalId, TimeInForce, Timestamp};
use algo_mm_engine::{
    ClockTick, EventLoopClockConfig, EventLoopHandler, MarketDataPacket, VenueEventLoop,
};
use algo_mm_execution::{OrderEvent, OrderRequest};
use algo_mm_market_data::replay::{HistoricalMarketDataReader, HistoricalReplayRun};
use algo_mm_post_trade::{
    ActionRecord, ActionTriggerType, ActionType, FillRecord, InMemoryPostTradeSink, PostTradeRecord,
};
use algo_mm_simulator::{OrderBookExchangeSimulator, OrderBookExchangeSimulatorConfig};
use algo_mm_strategy::{
    RuntimeBuildOptions, StrategyEngine, StrategyEngineCycle, StrategyEngineOrderEventCycle,
    StrategyMetrics, StrategyMode, StrategyRunner, StrategyState,
};
use algo_mm_valuation::SignalRegistry;
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    env,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};

const DEFAULT_INIT_LOOKBACK_NS: Timestamp = 10 * 1_000_000_000;

fn main() -> Result<()> {
    let args = CliArgs::parse(env::args().skip(1))?;
    let spec = SimulationSpec::from_path(&args.config_path)?;
    let summary = run_simulation(spec)?;
    println!("{}", serde_json::to_string(&summary)?);
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CliArgs {
    config_path: PathBuf,
}

impl CliArgs {
    fn parse(args: impl IntoIterator<Item = String>) -> Result<Self> {
        let mut config_path = None;
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--config" => {
                    let Some(path) = args.next() else {
                        bail!("--config requires a path");
                    };
                    config_path = Some(PathBuf::from(path));
                }
                "--help" | "-h" => bail!("usage: strategy_simulation_replay --config <PATH>"),
                unknown => bail!("unknown argument {unknown}"),
            }
        }

        Ok(Self {
            config_path: config_path.ok_or_else(|| {
                anyhow!(
                    "missing --config <PATH>\nusage: strategy_simulation_replay --config <PATH>"
                )
            })?,
        })
    }
}

#[derive(Clone, Debug, Deserialize)]
struct SimulationSpec {
    strategy: StrategyConfig,
    market_data_root: PathBuf,
    #[serde(default)]
    market_data_config: Option<PathBuf>,
    instruments: Vec<InstrumentId>,
    start_ns: Timestamp,
    end_ns: Timestamp,
    #[serde(default)]
    init_ns: Option<Timestamp>,
    default_tick_size: f64,
    #[serde(default)]
    tick_sizes: BTreeMap<InstrumentId, f64>,
    #[serde(default)]
    pnl_valuation: Option<SignalId>,
    simulator: SimulatorSpec,
    output: OutputSpec,
}

impl SimulationSpec {
    fn from_path(path: &Path) -> Result<Self> {
        let input = fs::read_to_string(path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        let spec: Self = serde_json::from_str(&input)
            .with_context(|| format!("failed to parse {}", path.display()))?;
        spec.validate()?;
        Ok(spec)
    }

    fn validate(&self) -> Result<()> {
        self.strategy.validate()?;
        if self.instruments.is_empty() {
            bail!("simulation requires at least one feed instrument");
        }
        if self.start_ns >= self.end_ns {
            bail!("start_ns must be less than end_ns");
        }
        if self.init_ns.is_some_and(|init_ns| init_ns > self.start_ns) {
            bail!("init_ns must be less than or equal to start_ns");
        }
        if self.default_tick_size <= 0.0 || !self.default_tick_size.is_finite() {
            bail!("default_tick_size must be positive and finite");
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize)]
struct SimulatorSpec {
    instrument: InstrumentId,
    #[serde(default)]
    submit_latency_to_md_ms: u64,
    #[serde(default)]
    cancel_latency_to_md_ms: u64,
    #[serde(default)]
    modify_latency_to_md_ms: Option<u64>,
    #[serde(default)]
    fill_delta_vs_md_ms: i64,
}

#[derive(Clone, Debug, Deserialize)]
struct OutputSpec {
    actions_csv: PathBuf,
    responses_csv: PathBuf,
    #[serde(default)]
    states_csv: Option<PathBuf>,
}

impl OutputSpec {
    fn states_csv_path(&self) -> PathBuf {
        self.states_csv
            .clone()
            .unwrap_or_else(|| self.actions_csv.with_file_name("states.csv"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
struct SimulationSummary {
    pnl: f64,
    num_orders_sent: usize,
    num_orders_cancelled: usize,
    num_fills: usize,
    ending_position: f64,
}

fn run_simulation(spec: SimulationSpec) -> Result<SimulationSummary> {
    let init_ns = spec
        .init_ns
        .unwrap_or_else(|| spec.start_ns.saturating_sub(DEFAULT_INIT_LOOKBACK_NS));
    let mut options = RuntimeBuildOptions::new(spec.default_tick_size);
    for (instrument, tick_size) in &spec.tick_sizes {
        options = options.with_tick_size(instrument.clone(), *tick_size);
    }
    if let Some(pnl_valuation) = &spec.pnl_valuation {
        options = options.with_pnl_valuation(pnl_valuation.clone());
    }

    let engine =
        StrategyEngine::from_config(&spec.strategy, &options, &SignalRegistry::with_builtins())?;
    let simulator = OrderBookExchangeSimulator::new(
        spec.simulator.instrument.clone(),
        OrderBookExchangeSimulatorConfig::new(
            spec.simulator.submit_latency_to_md_ms,
            spec.simulator.cancel_latency_to_md_ms,
        )
        .with_modify_latency_to_md_ms(
            spec.simulator
                .modify_latency_to_md_ms
                .unwrap_or(spec.simulator.cancel_latency_to_md_ms),
        )
        .with_fill_delta_vs_md_ms(spec.simulator.fill_delta_vs_md_ms),
    );
    let runner = StrategyRunner::new(engine, simulator, InMemoryPostTradeSink::new());
    let replay = HistoricalReplayRun::new(
        HistoricalMarketDataReader::new(
            Some(spec.market_data_root.clone()),
            spec.market_data_config.clone(),
        )?,
        spec.instruments.clone(),
        init_ns,
        spec.end_ns,
    )?;
    let mut event_loop = VenueEventLoop::new(
        init_ns,
        spec.end_ns,
        EventLoopClockConfig::from_signal_configs(&spec.strategy.signals)?,
    )?;
    let mut handler = SimulationReplayHandler::new(runner, spec.start_ns);
    let run_summary = event_loop.run_replay(replay.load_packet_stream()?, &mut handler)?;

    handler.runner.venue.advance_to(spec.end_ns);
    handler.poll_venue_and_record("at end", spec.end_ns)?;

    if run_summary.packets_seen == 0 {
        bail!("historical replay loaded no packets");
    }
    if handler.packets_in_window == 0 {
        bail!("historical replay loaded no packets in the requested simulation window");
    }

    let simulator_submitted_orders = handler
        .runner
        .venue
        .order_log()
        .iter()
        .filter(|record| record.event == "submit_requested")
        .count();
    let simulator_fills = handler.runner.venue.fill_log().len();
    let (action_submits, action_cancels, post_trade_fills, response_fills) =
        write_simulation_csv_logs(
            handler.runner.post_trade_sink.records(),
            &handler.responses,
            &handler.state_records,
            &spec.output.actions_csv,
            &spec.output.responses_csv,
            &spec.output.states_csv_path(),
        )?;
    if handler.submitted_orders != simulator_submitted_orders {
        bail!(
            "strategy submitted {} orders but simulator logged {simulator_submitted_orders}",
            handler.submitted_orders
        );
    }
    if handler.submitted_orders != action_submits {
        bail!(
            "strategy submitted {} orders but wrote {action_submits} submit actions",
            handler.submitted_orders
        );
    }
    if handler.cancel_requests != action_cancels {
        bail!(
            "strategy requested {} cancels but wrote {action_cancels} cancel actions",
            handler.cancel_requests
        );
    }
    if handler.filled_orders != post_trade_fills
        || simulator_fills != post_trade_fills
        || response_fills != post_trade_fills
    {
        bail!(
            "fill count mismatch: strategy={} simulator={simulator_fills} post_trade={post_trade_fills} responses={response_fills}",
            handler.filled_orders
        );
    }

    Ok(SimulationSummary {
        pnl: final_pnl(&handler.runner.engine, handler.last_metrics)?,
        num_orders_sent: handler.submitted_orders,
        num_orders_cancelled: handler.cancelled_orders,
        num_fills: handler.filled_orders,
        ending_position: handler.runner.engine.strategy.state.position(),
    })
}

struct SimulationReplayHandler {
    runner: StrategyRunner<OrderBookExchangeSimulator, InMemoryPostTradeSink>,
    start_ns: Timestamp,
    submitted_orders: usize,
    cancel_requests: usize,
    cancelled_orders: usize,
    filled_orders: usize,
    packets_in_window: usize,
    last_metrics: Option<StrategyMetrics>,
    responses: Vec<SimulationResponseRecord>,
    state_records: Vec<SimulationStateRecord>,
}

impl SimulationReplayHandler {
    fn new(
        runner: StrategyRunner<OrderBookExchangeSimulator, InMemoryPostTradeSink>,
        start_ns: Timestamp,
    ) -> Self {
        Self {
            runner,
            start_ns,
            submitted_orders: 0,
            cancel_requests: 0,
            cancelled_orders: 0,
            filled_orders: 0,
            packets_in_window: 0,
            last_metrics: None,
            responses: Vec::new(),
            state_records: Vec::new(),
        }
    }

    fn record_strategy_cycle(&mut self, timestamp: Timestamp, cycle: &StrategyEngineCycle) {
        record_latest_metrics_and_state(
            timestamp,
            cycle.metrics,
            &self.runner.engine.strategy.state,
            &mut self.last_metrics,
            &mut self.state_records,
        );
        count_order_requests(
            &cycle.order_requests,
            &mut self.submitted_orders,
            &mut self.cancel_requests,
        );
    }

    fn poll_venue_and_record(
        &mut self,
        context: &str,
        fallback_timestamp: Timestamp,
    ) -> Result<()> {
        for cycle in self
            .runner
            .poll_venue()
            .map_err(|error| anyhow!("failed to poll simulator {context}: {error:?}"))?
        {
            self.record_order_event_cycle(&cycle, fallback_timestamp);
        }
        Ok(())
    }

    fn record_order_event_cycle(
        &mut self,
        cycle: &StrategyEngineOrderEventCycle,
        fallback_timestamp: Timestamp,
    ) {
        count_order_requests(
            &cycle.order_requests,
            &mut self.submitted_orders,
            &mut self.cancel_requests,
        );
        count_order_event(
            cycle.applied_order_event.as_ref(),
            &mut self.cancelled_orders,
            &mut self.filled_orders,
        );
        record_response(
            cycle.applied_order_event.as_ref(),
            cycle.fill_record.as_ref(),
            self.runner.engine.prod_strategy_id,
            &mut self.responses,
        );
        let event_timestamp = cycle
            .applied_order_event
            .as_ref()
            .map(OrderEvent::timestamp)
            .unwrap_or(fallback_timestamp);
        record_latest_metrics_and_state(
            event_timestamp,
            cycle.metrics,
            &self.runner.engine.strategy.state,
            &mut self.last_metrics,
            &mut self.state_records,
        );
    }
}

impl EventLoopHandler for SimulationReplayHandler {
    type Error = anyhow::Error;

    fn on_clock_tick(&mut self, tick: ClockTick) -> Result<()> {
        if !tick.time_clock {
            return Ok(());
        }
        self.runner.venue.advance_to(tick.timestamp_ns);
        self.poll_venue_and_record("before time clock", tick.timestamp_ns)?;

        let cycle = self
            .runner
            .on_time_clock_with_start_time(tick.timestamp_ns, self.start_ns)
            .map_err(|error| anyhow!("failed to process time clock: {error:?}"))?;
        self.record_strategy_cycle(tick.timestamp_ns, &cycle);

        self.runner.venue.advance_to(tick.timestamp_ns);
        self.poll_venue_and_record("after time clock", tick.timestamp_ns)
    }

    fn on_market_data_packet(&mut self, packet: MarketDataPacket) -> Result<()> {
        let timestamp = packet.timestamp();
        if timestamp >= self.start_ns {
            self.packets_in_window += 1;
        }
        self.runner.venue.on_market_data_packet(&packet);
        self.poll_venue_and_record("before packet", timestamp)?;

        let cycle = self
            .runner
            .on_market_data_packet_with_start_time(packet, self.start_ns)
            .map_err(|error| anyhow!("failed to process strategy packet: {error:?}"))?;
        self.record_strategy_cycle(timestamp, &cycle);

        self.runner.venue.advance_to(timestamp);
        self.poll_venue_and_record("after packet", timestamp)
    }
}

fn count_order_requests(
    requests: &[OrderRequest],
    submitted_orders: &mut usize,
    cancel_requests: &mut usize,
) {
    for request in requests {
        match request {
            OrderRequest::Submit(_) => *submitted_orders += 1,
            OrderRequest::Modify(_) => {}
            OrderRequest::Cancel(_) => *cancel_requests += 1,
        }
    }
}

fn count_order_event(
    event: Option<&OrderEvent>,
    cancelled_orders: &mut usize,
    filled_orders: &mut usize,
) {
    match event {
        Some(OrderEvent::CancelAccepted { .. }) => *cancelled_orders += 1,
        Some(OrderEvent::Filled { .. }) => *filled_orders += 1,
        _ => {}
    }
}

fn record_latest_metrics_and_state(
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

fn final_pnl(engine: &StrategyEngine, last_metrics: Option<StrategyMetrics>) -> Result<f64> {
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

#[derive(Clone, Debug)]
enum SimulationResponseRecord {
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
struct SimulationStateRecord {
    timestamp: Timestamp,
    mode: StrategyMode,
    position: f64,
    pnl: Option<f64>,
    high_water_mark: f64,
    drawdown: Option<f64>,
    fair_value: Option<f64>,
    fair_value_is_valid: bool,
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

fn record_response(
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

fn write_simulation_csv_logs(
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
    let mut file = File::create(path)?;
    write_csv_line(
        &mut file,
        header.iter().map(|field| (*field).to_owned()).collect(),
    )?;
    for row in rows {
        write_csv_line(&mut file, row)?;
    }
    Ok(())
}

fn write_csv_line(file: &mut File, fields: Vec<String>) -> io::Result<()> {
    for (index, field) in fields.iter().enumerate() {
        if index > 0 {
            file.write_all(b",")?;
        }
        file.write_all(escape_csv_field(field).as_bytes())?;
    }
    file.write_all(b"\n")
}

fn escape_csv_field(field: &str) -> String {
    if !field
        .bytes()
        .any(|byte| matches!(byte, b',' | b'"' | b'\n' | b'\r'))
    {
        return field.to_owned();
    }
    format!("\"{}\"", field.replace('"', "\"\""))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_config_arg() {
        assert_eq!(
            CliArgs::parse(["--config".to_owned(), "sim.json".to_owned()]).unwrap(),
            CliArgs {
                config_path: PathBuf::from("sim.json"),
            }
        );
    }
}
