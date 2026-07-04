#[path = "market_data_viewer/apply.rs"]
mod apply;
#[path = "market_data_viewer/config.rs"]
mod config;
#[path = "market_data_viewer/http.rs"]
mod http;
#[path = "market_data_viewer/nats.rs"]
mod nats;
#[path = "market_data_viewer/parser.rs"]
mod parser;
#[path = "market_data_viewer/state.rs"]
mod state;
#[path = "market_data_viewer/ui.rs"]
mod ui;

use anyhow::Result;
use config::{ViewerConfig, usage};
use http::serve_http;
use nats::nats_worker;
use state::SharedState;
use std::{env, thread};

fn main() -> Result<()> {
    let config = ViewerConfig::from_env_and_args(env::args().skip(1))?;
    if config.show_help {
        println!("{}", usage());
        return Ok(());
    }

    let shared = SharedState::new(config.clone());
    let worker_state = shared.clone();
    let worker_config = config.clone();
    thread::spawn(move || nats_worker(worker_config, worker_state));

    serve_http(config, shared)
}

#[cfg(test)]
#[path = "market_data_viewer/tests.rs"]
mod tests;
