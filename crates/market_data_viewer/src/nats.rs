use crate::apply::apply_envelope;
use crate::config::ViewerConfig;
use crate::state::SharedState;
use algo_mm_core::InstrumentId;
use algo_mm_engine::MarketDataEngine;
use algo_mm_market_data::live_consume::{NatsClient, parse_market_data_envelope};
use algo_mm_valuation::{SignalRegistry, ValuationRuntime};
use anyhow::Result;
use std::thread;
use std::time::Duration;

pub(crate) fn nats_worker(config: ViewerConfig, shared: SharedState) {
    let registry = SignalRegistry::with_builtins();
    let valuation =
        ValuationRuntime::from_configs(&[], &registry).expect("empty valuation runtime must build");
    let mut engine = MarketDataEngine::new(valuation, Vec::<InstrumentId>::new());

    loop {
        shared.set_connection(
            "connecting",
            format!("connecting to NATS at {}", config.nats_label),
        );
        match run_nats_once(&config, &shared, &mut engine) {
            Ok(()) => {
                shared.set_connection("disconnected", "NATS connection closed");
            }
            Err(error) => {
                eprintln!("market data viewer NATS loop failed: {error:#}");
                shared.set_connection("disconnected", format!("{error:#}"));
            }
        }
        thread::sleep(Duration::from_secs(2));
    }
}

fn run_nats_once(
    config: &ViewerConfig,
    shared: &SharedState,
    engine: &mut MarketDataEngine,
) -> Result<()> {
    let mut client = NatsClient::connect(
        &config.nats_addr,
        "algo-mm-market-data-viewer",
        &config.subjects,
    )?;
    shared.set_connection(
        "connected",
        format!("subscribed to {}", config.subjects.join(", ")),
    );

    loop {
        let message = client.next_message()?;
        match parse_market_data_envelope(&message.payload) {
            Ok(Some(envelope)) => {
                if let Some(applied) = apply_envelope(envelope, engine, config.book_depth)? {
                    shared.apply_books(applied);
                }
            }
            Ok(None) => {}
            Err(error) => {
                eprintln!(
                    "failed to parse market data envelope on {}: {error:#}",
                    message.subject
                );
                shared.set_connection("connected", format!("bad envelope: {error:#}"));
            }
        }
    }
}
