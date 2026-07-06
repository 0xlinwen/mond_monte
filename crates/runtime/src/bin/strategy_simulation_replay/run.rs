#[cfg(feature = "profiling")]
use crate::profile::{SimulationProfile, profile_start, record_profile_counter};
use crate::{
    csv::write_simulation_csv_logs,
    handler::SimulationReplayHandler,
    spec::SimulationSpec,
    summary::{SimulationSummary, final_pnl},
};
use algo_mm_core::Timestamp;
use algo_mm_engine::{EventLoopClockConfig, VenueEventLoop};
use algo_mm_market_data::replay::{HistoricalMarketDataReader, HistoricalReplayRun};
use algo_mm_post_trade::InMemoryPostTradeSink;
use algo_mm_simulator::{OrderBookExchangeSimulator, OrderBookExchangeSimulatorConfig};
use algo_mm_strategy::{RuntimeBuildOptions, StrategyEngine, StrategyRunner};
use algo_mm_valuation::SignalRegistry;
use anyhow::{Result, bail};

const DEFAULT_INIT_LOOKBACK_NS: Timestamp = 10 * 1_000_000_000;

pub(crate) fn run_simulation(
    spec: SimulationSpec,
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

    #[cfg(feature = "profiling")]
    let strategy_build_start = profile_start(profile.enabled());
    let engine =
        StrategyEngine::from_config(&spec.strategy, &options, &SignalRegistry::with_builtins())?;
    #[cfg(feature = "profiling")]
    let engine = {
        let mut engine = engine;
        record_profile_counter(&mut profile.strategy_build, strategy_build_start);
        engine.set_profiling_enabled(profile.enabled());
        engine
    };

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
    #[cfg(feature = "profiling")]
    let replay = {
        let mut replay = replay;
        replay.set_profiling_enabled(profile.enabled());
        replay
    };
    let mut event_loop = VenueEventLoop::new(
        init_ns,
        spec.end_ns,
        EventLoopClockConfig::from_signal_configs(&spec.strategy.signals)?,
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

    let simulator_submitted_orders = handler
        .runner
        .venue
        .order_log()
        .iter()
        .filter(|record| record.event == "submit_requested")
        .count();
    let simulator_fills = handler.runner.venue.fill_log().len();
    #[cfg(feature = "profiling")]
    {
        profile.action_records = handler.runner.post_trade_sink.records().len() as u64;
        profile.responses = handler.responses.len() as u64;
        profile.state_records = handler.state_records.len() as u64;
    }
    #[cfg(feature = "profiling")]
    let csv_start = profile_start(profile.enabled());
    let (action_submits, action_cancels, post_trade_fills, response_fills) =
        write_simulation_csv_logs(
            handler.runner.post_trade_sink.records(),
            &handler.responses,
            &handler.state_records,
            &spec.output.actions_csv,
            &spec.output.responses_csv,
            &spec.output.states_csv_path(),
        )?;
    #[cfg(feature = "profiling")]
    record_profile_counter(&mut profile.csv_write, csv_start);
    #[cfg(feature = "profiling")]
    let validation_start = profile_start(profile.enabled());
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
    #[cfg(feature = "profiling")]
    record_profile_counter(&mut profile.summary_validation, validation_start);

    let summary = SimulationSummary {
        pnl: final_pnl(&handler.runner.engine, handler.last_metrics)?,
        num_orders_sent: handler.submitted_orders,
        num_orders_cancelled: handler.cancelled_orders,
        num_fills: handler.filled_orders,
        ending_position: handler.runner.engine.strategy.state.position(),
    };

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
