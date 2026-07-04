mod cli;
mod csv;
mod handler;
mod records;
mod run;
mod spec;
mod summary;

use anyhow::Result;
use cli::CliArgs;
use run::run_simulation;
use spec::SimulationSpec;
use std::env;

fn main() -> Result<()> {
    let args = CliArgs::parse(env::args().skip(1))?;
    let spec = SimulationSpec::from_path(&args.config_path)?;
    let summary = run_simulation(spec)?;
    println!("{}", serde_json::to_string(&summary)?);
    Ok(())
}
