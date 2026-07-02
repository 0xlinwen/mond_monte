use algo_mm_config::StrategyConfig;
use algo_mm_core::{InstrumentId, OrderType, Side, TimeInForce, Timestamp};
use algo_mm_execution::{OrderEvent, OrderRequest};
use algo_mm_market_data::replay::{HistoricalMarketDataReader, HistoricalReplayRun};
use algo_mm_post_trade::InMemoryPostTradeSink;
use algo_mm_simulator::{OrderBookExchangeSimulator, OrderBookExchangeSimulatorConfig};
use algo_mm_strategy::{RuntimeBuildOptions, StrategyEngine, StrategyRunner};
use algo_mm_valuation::SignalRegistry;
use anyhow::{Result, anyhow};
use std::{env, path::PathBuf};

#[test]
fn simple_strategy_replays_coinbase_valuation_and_kuru_orders() -> Result<()> {
    let init_ns = 1_780_477_200_000_000_000;
    let start_ns = 1_780_480_188_000_000_000;
    let end_ns = 1_780_480_198_000_000_000;

    let config = StrategyConfig::from_json(
        r#"{
            "actors": [
                {
                    "id": "Quoter:simple",
                    "type": "Quoter",
                    "valuation": "LinearCombination:val",
                    "instrument": "KURU.MONUSDC",
                    "quantity": 1000,
                    "max_position": 5000,
                    "baseline_edge_bps": 2,
                    "prop_skew_entry": 0.5,
                    "prop_skew_exit": 0.25,
                    "prop_maintain": 0
                }
            ],
            "signals": [
                {
                    "id": "Midpoint:coinbase",
                    "type": "Midpoint",
                    "instrument": "COINBASE.MONUSD"
                },
                {
                    "id": "PriceForSize:coinbase",
                    "type": "PriceForSize",
                    "instrument": "COINBASE.MONUSD",
                    "target_qty": 1000000
                },
                {
                    "id": "LinearCombination:val",
                    "type": "LinearCombination",
                    "weights": [0.2, 0.8],
                    "signals": ["Midpoint:coinbase", "PriceForSize:coinbase"]
                }
            ],
            "feeds": [
                { "instrument": "COINBASE.MONUSD" },
                { "instrument": "KURU.MONUSDC" }
            ],
            "pnl_monitor_params": {
                "drawdown_reduce": 500,
                "drawdown_shutdown": 1500
            },
            "max_short_position": 10000
        }"#,
    )?;
    let options = RuntimeBuildOptions::new(0.000001);
    let mut engine =
        StrategyEngine::from_config(&config, &options, &SignalRegistry::with_builtins())?;

    let coinbase_instrument = InstrumentId::from("COINBASE.MONUSD");
    let kuru_instrument = InstrumentId::from("KURU.MONUSDC");
    let replay = HistoricalReplayRun::new(
        HistoricalMarketDataReader::new(Some(fixture_root()), None)?,
        [coinbase_instrument, kuru_instrument],
        init_ns,
        end_ns,
    )?;

    let mut submitted_prices = Vec::new();
    for packet in replay.load_packets()? {
        let cycle = engine.on_market_data_packet_with_start_time(packet, start_ns)?;
        for request in cycle.order_requests {
            if let OrderRequest::Submit(request) = request {
                submitted_prices.push((request.side, request.price));
                assert_eq!(request.instrument.as_str(), "KURU.MONUSDC");
                assert_eq!(request.order_type, OrderType::Limit);
                assert_eq!(request.time_in_force, TimeInForce::Gtc);
                assert_eq!(request.quantity, 1000.0);
            }
        }
    }

    assert!(
        !submitted_prices.is_empty(),
        "strategy did not submit any orders"
    );
    assert_eq!(
        submitted_prices.iter().take(2).copied().collect::<Vec<_>>(),
        vec![(Side::Buy, 0.021015), (Side::Sell, 0.021025)]
    );
    Ok(())
}

#[test]
#[ignore = "requires local 2026-06-29 KURU.MONUSDC and COINBASE.MONUSD market data"]
fn strategy_simulates_kuru_quoter_over_2026_06_29_0100_to_011457() -> Result<()> {
    const START_NS: Timestamp = 1_782_694_800_000_000_000;
    const END_NS: Timestamp = 1_782_695_697_083_282_205;

    let config = StrategyConfig::from_json(
        r#"{
            "actors": [
                {
                    "id": "Quoter:kuru_coinbase_midpoint",
                    "type": "Quoter",
                    "valuation": "Midpoint:coinbase",
                    "instrument": "KURU.MONUSDC",
                    "quantity": 1000,
                    "max_position": 3000,
                    "baseline_edge_bps": 0.5,
                    "prop_skew_entry": 0,
                    "prop_skew_exit": 0,
                    "prop_maintain": 0
                }
            ],
            "signals": [
                {
                    "id": "Midpoint:coinbase",
                    "type": "Midpoint",
                    "instrument": "COINBASE.MONUSD"
                }
            ],
            "feeds": [
                { "instrument": "KURU.MONUSDC" },
                { "instrument": "COINBASE.MONUSD" }
            ],
            "pnl_monitor_params": {
                "drawdown_reduce": 500,
                "drawdown_shutdown": 1000
            },
            "max_short_position": 10000
        }"#,
    )?;
    let options = RuntimeBuildOptions::new(0.000001)
        .with_tick_size("KURU.MONUSDC", 0.000001)
        .with_pnl_valuation("Midpoint:coinbase");
    let engine = StrategyEngine::from_config(&config, &options, &SignalRegistry::with_builtins())?;
    let simulator = OrderBookExchangeSimulator::new(
        "KURU.MONUSDC",
        OrderBookExchangeSimulatorConfig::default(),
    );
    let mut runner = StrategyRunner::new(engine, simulator, InMemoryPostTradeSink::new());
    let replay = HistoricalReplayRun::new(
        HistoricalMarketDataReader::new(Some(historical_market_data_root()), None)?,
        [
            InstrumentId::from("KURU.MONUSDC"),
            InstrumentId::from("COINBASE.MONUSD"),
        ],
        START_NS,
        END_NS,
    )?;

    let mut packets_seen = 0usize;
    let mut packets_in_window = 0usize;
    let mut submitted_orders = 0usize;
    let mut cancel_requests = 0usize;
    let mut accepted_orders = 0usize;
    let mut filled_orders = 0usize;

    for packet in replay.load_packets()? {
        let timestamp = packet.timestamp();
        if timestamp >= END_NS {
            break;
        }
        packets_seen += 1;
        if timestamp >= START_NS {
            packets_in_window += 1;
        }

        runner.venue.on_market_data_packet(&packet);
        for cycle in runner
            .poll_venue()
            .map_err(|error| anyhow!("failed to poll simulator before packet: {error:?}"))?
        {
            count_order_requests(
                &cycle.order_requests,
                &mut submitted_orders,
                &mut cancel_requests,
            );
            count_order_event(
                cycle.applied_order_event.as_ref(),
                &mut accepted_orders,
                &mut filled_orders,
            );
        }

        let cycle = runner
            .on_market_data_packet_with_start_time(packet, START_NS)
            .map_err(|error| anyhow!("failed to process strategy packet: {error:?}"))?;
        count_order_requests(
            &cycle.order_requests,
            &mut submitted_orders,
            &mut cancel_requests,
        );

        runner.venue.advance_to(timestamp);
        for cycle in runner
            .poll_venue()
            .map_err(|error| anyhow!("failed to poll simulator after packet: {error:?}"))?
        {
            count_order_requests(
                &cycle.order_requests,
                &mut submitted_orders,
                &mut cancel_requests,
            );
            count_order_event(
                cycle.applied_order_event.as_ref(),
                &mut accepted_orders,
                &mut filled_orders,
            );
        }
    }

    runner.venue.advance_to(END_NS);
    for cycle in runner
        .poll_venue()
        .map_err(|error| anyhow!("failed to poll simulator at end: {error:?}"))?
    {
        count_order_requests(
            &cycle.order_requests,
            &mut submitted_orders,
            &mut cancel_requests,
        );
        count_order_event(
            cycle.applied_order_event.as_ref(),
            &mut accepted_orders,
            &mut filled_orders,
        );
    }

    let simulator_submitted_orders = runner
        .venue
        .order_log()
        .iter()
        .filter(|record| record.event == "submit_requested")
        .count();
    let simulator_fills = runner.venue.fill_log().len();
    let (order_log_path, fill_log_path) = simulation_log_paths();
    runner
        .venue
        .write_csv_logs(&order_log_path, &fill_log_path)?;

    eprintln!(
        "strategy_simulation_orders submitted={submitted_orders} simulator_submitted={simulator_submitted_orders} cancels={cancel_requests} accepted={accepted_orders} fills={filled_orders} simulator_fills={simulator_fills} packets_seen={packets_seen} packets_in_window={packets_in_window} order_log={} fill_log={}",
        order_log_path.display(),
        fill_log_path.display(),
    );
    assert!(packets_seen > 0, "historical replay loaded no packets");
    assert!(
        packets_in_window > 0,
        "historical replay loaded no packets in the requested 2026-06-29 01:00:00Z to 01:14:57.083282Z window"
    );
    assert_eq!(submitted_orders, simulator_submitted_orders);
    assert!(
        submitted_orders > 0,
        "strategy did not submit any orders in the requested window"
    );
    Ok(())
}

fn count_order_requests(
    requests: &[OrderRequest],
    submitted_orders: &mut usize,
    cancel_requests: &mut usize,
) {
    for request in requests {
        match request {
            OrderRequest::Submit(_) => *submitted_orders += 1,
            OrderRequest::Cancel(_) => *cancel_requests += 1,
        }
    }
}

fn count_order_event(
    event: Option<&OrderEvent>,
    accepted_orders: &mut usize,
    filled_orders: &mut usize,
) {
    match event {
        Some(OrderEvent::Accepted { .. }) => *accepted_orders += 1,
        Some(OrderEvent::Filled { .. }) => *filled_orders += 1,
        _ => {}
    }
}

fn historical_market_data_root() -> PathBuf {
    env::var_os("MARKET_DATA_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/Users/keone/algo/market_data"))
}

fn simulation_log_paths() -> (PathBuf, PathBuf) {
    let root = env::var_os("SIMULATOR_LOG_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| env::temp_dir().join("algo-mm-simulator-logs"));
    (
        root.join("kuru_coinbase_2026-06-29_010000_011457_orders.csv"),
        root.join("kuru_coinbase_2026-06-29_010000_011457_fills.csv"),
    )
}

fn fixture_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("tests/fixtures/market_data")
}
