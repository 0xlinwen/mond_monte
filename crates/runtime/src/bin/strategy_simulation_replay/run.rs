#[cfg(feature = "profiling")]
use crate::profile::{SimulationProfile, profile_start, record_profile_counter};
use crate::{
    csv::write_simulation_csv_logs,
    handler::{MultiSimulationReplayHandler, SimulationReplayHandler, SimulationStrategyCase},
    spec::{SimulationSpec, SimulationStrategyCaseSpec},
    summary::{
        SimulationRunSummary, SimulationSummary, ending_positions, final_pnl,
        final_pnl_from_snapshots, final_pnl_valuations, final_pnl_valuations_from_snapshots,
    },
};
use algo_mm_config::SignalConfig;
use algo_mm_core::{SignalId, Timestamp};
use algo_mm_engine::{EventLoopClockConfig, MarketDataEngine, VenueEventLoop};
use algo_mm_market_data::replay::{HistoricalMarketDataReader, HistoricalReplayRun};
use algo_mm_post_trade::InMemoryPostTradeSink;
use algo_mm_simulator::{
    MultiInstrumentOrderBookExchangeSimulator, OrderBookExchangeSimulatorConfig,
};
use algo_mm_strategy::{RuntimeBuildOptions, StrategyEngine, StrategyRunner};
use algo_mm_valuation::SignalRegistry;
use anyhow::{Context, Result, bail};
use std::collections::{BTreeMap, btree_map::Entry};

const DEFAULT_INIT_LOOKBACK_NS: Timestamp = 10 * 1_000_000_000;

pub(crate) fn run_simulation(
    spec: SimulationSpec,
    profile_enabled: bool,
) -> Result<SimulationRunSummary> {
    if spec.strategy_cases.len() == 1 {
        return Ok(SimulationRunSummary::Single(run_single_simulation(
            &spec,
            &spec.strategy_cases[0],
            profile_enabled,
        )?));
    }

    Ok(SimulationRunSummary::Multi {
        strategies: run_multi_simulation(&spec, profile_enabled)?,
    })
}

fn run_single_simulation(
    spec: &SimulationSpec,
    case: &SimulationStrategyCaseSpec,
    profile_enabled: bool,
) -> Result<SimulationSummary> {
    #[cfg(not(feature = "profiling"))]
    let _ = profile_enabled;
    #[cfg(feature = "profiling")]
    let mut profile = {
        let mut profile = SimulationProfile::default();
        profile.set_enabled(profile_enabled);
        profile
    };
    #[cfg(feature = "profiling")]
    let total_start = profile_start(profile.enabled());

    let init_ns = init_ns(spec);
    let options = runtime_options(spec, case);
    let registry = SignalRegistry::with_builtins();

    #[cfg(feature = "profiling")]
    let strategy_build_start = profile_start(profile.enabled());
    let engine = StrategyEngine::from_config(&case.strategy, &options, &registry)?;
    #[cfg(feature = "profiling")]
    let engine = {
        let mut engine = engine;
        record_profile_counter(&mut profile.strategy_build, strategy_build_start);
        engine.set_profiling_enabled(profile.enabled());
        engine
    };

    let runner = StrategyRunner::new(
        engine,
        simulator_from_spec(spec)?,
        InMemoryPostTradeSink::new(),
    );
    let replay = replay_from_spec(spec, init_ns)?;
    #[cfg(feature = "profiling")]
    let replay = {
        let mut replay = replay;
        replay.set_profiling_enabled(profile.enabled());
        replay
    };
    let mut event_loop = VenueEventLoop::new(
        init_ns,
        spec.end_ns,
        EventLoopClockConfig::from_signal_configs(&case.strategy.signals)?,
    )?;
    let mut handler = SimulationReplayHandler::new(runner, spec.start_ns, profile_enabled);
    #[cfg(feature = "profiling")]
    let replay_load_start = profile_start(profile.enabled());
    let packet_stream = replay.load_packet_stream()?;
    #[cfg(feature = "profiling")]
    {
        profile.packets_loaded = packet_stream.packet_count() as u64;
        profile.updates_loaded = packet_stream.update_count() as u64;
        record_profile_counter(&mut profile.replay_load_total, replay_load_start);
    }
    #[cfg(feature = "profiling")]
    let event_loop_start = profile_start(profile.enabled());
    let run_summary = event_loop.run_replay(packet_stream, &mut handler)?;
    #[cfg(feature = "profiling")]
    {
        profile.packets_seen = run_summary.packets_seen as u64;
        profile.packets_in_window = run_summary.packets_in_window as u64;
        record_profile_counter(&mut profile.event_loop, event_loop_start);
    }

    #[cfg(feature = "profiling")]
    let final_poll_start = profile_start(profile.enabled());
    handler.runner.venue.advance_to(spec.end_ns);
    handler.poll_venue_and_record("at end", spec.end_ns)?;
    #[cfg(feature = "profiling")]
    record_profile_counter(&mut profile.final_venue_poll, final_poll_start);

    if run_summary.packets_seen == 0 {
        bail!("historical replay loaded no packets");
    }
    if handler.packets_in_window == 0 {
        bail!("historical replay loaded no packets in the requested simulation window");
    }

    let summary = summarize_single_case(&mut handler, &case.output)?;

    #[cfg(feature = "profiling")]
    if profile.enabled() {
        record_profile_counter(&mut profile.total, total_start);
        let mut summary_text = profile.summary();
        summary_text.push_str(&replay.profiling_summary());
        summary_text.push_str(&handler.profile.summary());
        summary_text.push_str(&handler.runner.engine.profiling_summary());
        summary_text.push_str(&handler.runner.engine.market_data.profiling_summary());
        eprint!("{summary_text}");
    }

    Ok(summary)
}

fn run_multi_simulation(
    spec: &SimulationSpec,
    profile_enabled: bool,
) -> Result<BTreeMap<String, SimulationSummary>> {
    #[cfg(not(feature = "profiling"))]
    let _ = profile_enabled;
    #[cfg(feature = "profiling")]
    let mut profile = {
        let mut profile = SimulationProfile::default();
        profile.set_enabled(profile_enabled);
        profile
    };
    #[cfg(feature = "profiling")]
    let total_start = profile_start(profile.enabled());

    let init_ns = init_ns(spec);
    let registry = SignalRegistry::with_builtins();
    let signal_configs = combined_signal_configs(&spec.strategy_cases)?;
    let market_data = MarketDataEngine::from_signal_configs(
        &signal_configs,
        spec.instruments.clone(),
        &registry,
    )?;
    #[cfg(feature = "profiling")]
    let market_data = {
        let mut market_data = market_data;
        market_data.set_profiling_enabled(profile.enabled());
        market_data
    };

    let mut cases = Vec::with_capacity(spec.strategy_cases.len());
    for case in &spec.strategy_cases {
        let options = runtime_options(spec, case);
        let engine = StrategyEngine::from_config(&case.strategy, &options, &registry)
            .with_context(|| format!("failed to build strategy case {}", case.name))?;
        #[cfg(feature = "profiling")]
        let engine = {
            let mut engine = engine;
            engine.set_profiling_enabled(profile.enabled());
            engine
        };
        let runner = StrategyRunner::new(
            engine,
            simulator_from_spec(spec)?,
            InMemoryPostTradeSink::new(),
        );
        cases.push(SimulationStrategyCase::new(case.name.clone(), runner));
    }

    let replay = replay_from_spec(spec, init_ns)?;
    #[cfg(feature = "profiling")]
    let replay = {
        let mut replay = replay;
        replay.set_profiling_enabled(profile.enabled());
        replay
    };
    let mut event_loop = VenueEventLoop::new(
        init_ns,
        spec.end_ns,
        EventLoopClockConfig::from_signal_configs(&signal_configs)?,
    )?;
    let mut handler =
        MultiSimulationReplayHandler::new(market_data, cases, spec.start_ns, profile_enabled);
    #[cfg(feature = "profiling")]
    let replay_load_start = profile_start(profile.enabled());
    let packet_stream = replay.load_packet_stream()?;
    #[cfg(feature = "profiling")]
    {
        profile.packets_loaded = packet_stream.packet_count() as u64;
        profile.updates_loaded = packet_stream.update_count() as u64;
        record_profile_counter(&mut profile.replay_load_total, replay_load_start);
    }
    #[cfg(feature = "profiling")]
    let event_loop_start = profile_start(profile.enabled());
    let run_summary = event_loop.run_replay(packet_stream, &mut handler)?;
    #[cfg(feature = "profiling")]
    {
        profile.packets_seen = run_summary.packets_seen as u64;
        profile.packets_in_window = run_summary.packets_in_window as u64;
        record_profile_counter(&mut profile.event_loop, event_loop_start);
    }

    let final_fair_values = handler.market_data.signal_snapshots();
    let final_books = handler.market_data.aggregate_books();
    for case in &mut handler.cases {
        case.runner.venue.advance_to(spec.end_ns);
    }
    for case in &mut handler.cases {
        case.poll_venue_and_record_with_context(
            "at end",
            spec.end_ns,
            &final_fair_values,
            &final_books,
        )?;
    }

    if run_summary.packets_seen == 0 {
        bail!("historical replay loaded no packets");
    }
    if handler.packets_in_window == 0 {
        bail!("historical replay loaded no packets in the requested simulation window");
    }

    let final_fair_values = handler.market_data.signal_snapshots();
    let mut summaries = BTreeMap::new();
    for (case_spec, case) in spec.strategy_cases.iter().zip(handler.cases.iter_mut()) {
        let summary = summarize_multi_case(case, case_spec, &final_fair_values)?;
        summaries.insert(case.name.clone(), summary);
    }

    #[cfg(feature = "profiling")]
    if profile.enabled() {
        record_profile_counter(&mut profile.total, total_start);
        let mut summary_text = profile.summary();
        summary_text.push_str(&replay.profiling_summary());
        summary_text.push_str(&handler.profile.summary());
        summary_text.push_str(&handler.market_data.profiling_summary());
        for case in &handler.cases {
            summary_text.push_str(&case.runner.engine.profiling_summary());
        }
        eprint!("{summary_text}");
    }

    Ok(summaries)
}

fn summarize_single_case(
    handler: &mut SimulationReplayHandler,
    output: &crate::spec::OutputSpec,
) -> Result<SimulationSummary> {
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
            &output.actions_csv,
            &output.responses_csv,
            &output.states_csv_path(),
        )?;
    validate_case_counts(
        "default",
        handler.submitted_orders,
        handler.cancel_requests,
        handler.filled_orders,
        simulator_submitted_orders,
        simulator_fills,
        action_submits,
        action_cancels,
        post_trade_fills,
        response_fills,
    )?;

    let ending_position = ending_positions(&handler.runner.engine);
    let pnl_valuation = final_pnl_valuations(
        &handler.runner.engine,
        handler.last_pnl_valuations.as_ref(),
        handler.last_metrics,
    )?;

    Ok(SimulationSummary {
        pnl: final_pnl(
            &handler.runner.engine,
            handler.last_pnl_valuations.as_ref(),
            handler.last_metrics,
        )?,
        pnl_valuation,
        num_orders_sent: handler.submitted_orders,
        num_orders_cancelled: handler.cancelled_orders,
        num_fills: handler.filled_orders,
        ending_position,
    })
}

fn summarize_multi_case(
    case: &mut SimulationStrategyCase,
    case_spec: &SimulationStrategyCaseSpec,
    final_fair_values: &BTreeMap<SignalId, algo_mm_valuation::SignalSnapshot>,
) -> Result<SimulationSummary> {
    let simulator_submitted_orders = case
        .runner
        .venue
        .order_log()
        .iter()
        .filter(|record| record.event == "submit_requested")
        .count();
    let simulator_fills = case.runner.venue.fill_log().len();
    let (action_submits, action_cancels, post_trade_fills, response_fills) =
        write_simulation_csv_logs(
            case.runner.post_trade_sink.records(),
            &case.responses,
            &case.state_records,
            &case_spec.output.actions_csv,
            &case_spec.output.responses_csv,
            &case_spec.output.states_csv_path(),
        )?;
    validate_case_counts(
        &case.name,
        case.submitted_orders,
        case.cancel_requests,
        case.filled_orders,
        simulator_submitted_orders,
        simulator_fills,
        action_submits,
        action_cancels,
        post_trade_fills,
        response_fills,
    )?;

    let ending_position = ending_positions(&case.runner.engine);
    let pnl_valuation = final_pnl_valuations_from_snapshots(
        &case.runner.engine,
        final_fair_values,
        case.last_pnl_valuations.as_ref(),
        case.last_metrics,
    )?;

    Ok(SimulationSummary {
        pnl: final_pnl_from_snapshots(
            &case.runner.engine,
            final_fair_values,
            case.last_pnl_valuations.as_ref(),
            case.last_metrics,
        )?,
        pnl_valuation,
        num_orders_sent: case.submitted_orders,
        num_orders_cancelled: case.cancelled_orders,
        num_fills: case.filled_orders,
        ending_position,
    })
}

#[allow(clippy::too_many_arguments)]
fn validate_case_counts(
    case_name: &str,
    submitted_orders: usize,
    cancel_requests: usize,
    filled_orders: usize,
    simulator_submitted_orders: usize,
    simulator_fills: usize,
    action_submits: usize,
    action_cancels: usize,
    post_trade_fills: usize,
    response_fills: usize,
) -> Result<()> {
    if submitted_orders != simulator_submitted_orders {
        bail!(
            "strategy case {case_name} submitted {submitted_orders} orders but simulator logged {simulator_submitted_orders}"
        );
    }
    if submitted_orders != action_submits {
        bail!(
            "strategy case {case_name} submitted {submitted_orders} orders but wrote {action_submits} submit actions"
        );
    }
    if cancel_requests != action_cancels {
        bail!(
            "strategy case {case_name} requested {cancel_requests} cancels but wrote {action_cancels} cancel actions"
        );
    }
    if filled_orders != post_trade_fills
        || simulator_fills != post_trade_fills
        || response_fills != post_trade_fills
    {
        bail!(
            "strategy case {case_name} fill count mismatch: strategy={filled_orders} simulator={simulator_fills} post_trade={post_trade_fills} responses={response_fills}"
        );
    }
    Ok(())
}

fn init_ns(spec: &SimulationSpec) -> Timestamp {
    spec.init_ns
        .unwrap_or_else(|| spec.start_ns.saturating_sub(DEFAULT_INIT_LOOKBACK_NS))
}

fn runtime_options(
    spec: &SimulationSpec,
    case: &SimulationStrategyCaseSpec,
) -> RuntimeBuildOptions {
    let mut options = RuntimeBuildOptions::new(spec.default_tick_size);
    for (instrument, tick_size) in &spec.tick_sizes {
        options = options.with_tick_size(instrument.clone(), *tick_size);
    }
    if let Some(pnl_valuation) = case.pnl_valuation.as_ref().or(spec.pnl_valuation.as_ref()) {
        options = options.with_pnl_valuation_config(pnl_valuation.clone());
    }
    options
}

fn simulator_from_spec(spec: &SimulationSpec) -> Result<MultiInstrumentOrderBookExchangeSimulator> {
    MultiInstrumentOrderBookExchangeSimulator::new(spec.simulators.iter().map(|simulator| {
        (
            simulator.instrument.clone(),
            OrderBookExchangeSimulatorConfig::new(
                simulator.submit_latency_to_md_ms,
                simulator.cancel_latency_to_md_ms,
            )
            .with_modify_latency_to_md_ms(
                simulator
                    .modify_latency_to_md_ms
                    .unwrap_or(simulator.cancel_latency_to_md_ms),
            )
            .with_fill_delta_vs_md_ms(simulator.fill_delta_vs_md_ms),
        )
    }))
    .map_err(anyhow::Error::from)
}

fn replay_from_spec(spec: &SimulationSpec, init_ns: Timestamp) -> Result<HistoricalReplayRun> {
    Ok(HistoricalReplayRun::new(
        HistoricalMarketDataReader::new(
            Some(spec.market_data_root.clone()),
            spec.market_data_config.clone(),
        )?,
        spec.instruments.clone(),
        init_ns,
        spec.end_ns,
    )?
    .with_end_coverage_required())
}

fn combined_signal_configs(cases: &[SimulationStrategyCaseSpec]) -> Result<Vec<SignalConfig>> {
    let mut keyed = BTreeMap::new();
    let mut unkeyed = Vec::new();
    for case in cases {
        for signal in &case.strategy.signals {
            let Some(id) = &signal.id else {
                unkeyed.push(signal.clone());
                continue;
            };
            match keyed.entry(id.clone()) {
                Entry::Vacant(entry) => {
                    entry.insert(signal.clone());
                }
                Entry::Occupied(entry) if entry.get() == signal => {}
                Entry::Occupied(_) => {
                    bail!(
                        "strategy case {} defines signal {id} differently from another case",
                        case.name
                    );
                }
            }
        }
    }
    let mut signals = keyed.into_values().collect::<Vec<_>>();
    signals.extend(unkeyed);
    Ok(signals)
}
