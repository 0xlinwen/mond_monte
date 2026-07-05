mod capture;
mod cli;
mod dump;
mod formatting;
mod lookaheads;
mod profile;
mod samplers;
mod trace;
mod util;

use algo_mm_config::DataCaptureConfig;
use anyhow::{Context, Result};
use cli::{Args, create_output_parent, resolve_output_path};
use dump::HistoricalSignalDumpRun;
use std::{env, fs};
use trace::HistoricalSignalTraceRun;

fn main() -> Result<()> {
    dotenvy::dotenv().ok();

    let args = Args::parse(env::args().skip(1))?;
    let spec_json = args.read_spec()?;
    let config = DataCaptureConfig::from_json(&spec_json)?;
    let output_path = resolve_output_path(args.output_path, &config)?;

    let output = if args.trace_json {
        let mut run = HistoricalSignalTraceRun::new(
            config,
            args.market_data_root,
            args.market_data_config,
            args.viewer_instruments,
        )?;
        run.run_json(args.book_depth, args.viewer_instrument_depths)?
    } else {
        let mut run =
            HistoricalSignalDumpRun::new(config, args.market_data_root, args.market_data_config)?;
        let csv = run.run_csv()?;
        #[cfg(feature = "profiling")]
        if let Some(summary) = run.profiling_summary() {
            eprintln!("{summary}");
        }
        csv
    };
    create_output_parent(&output_path)?;
    fs::write(&output_path, output)
        .with_context(|| format!("failed to write {}", output_path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests;
