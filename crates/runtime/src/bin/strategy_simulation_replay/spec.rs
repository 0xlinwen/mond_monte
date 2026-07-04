use algo_mm_config::StrategyConfig;
use algo_mm_core::{InstrumentId, SignalId, Timestamp};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct SimulationSpec {
    pub(crate) strategy: StrategyConfig,
    pub(crate) market_data_root: PathBuf,
    #[serde(default)]
    pub(crate) market_data_config: Option<PathBuf>,
    pub(crate) instruments: Vec<InstrumentId>,
    pub(crate) start_ns: Timestamp,
    pub(crate) end_ns: Timestamp,
    #[serde(default)]
    pub(crate) init_ns: Option<Timestamp>,
    pub(crate) default_tick_size: f64,
    #[serde(default)]
    pub(crate) tick_sizes: BTreeMap<InstrumentId, f64>,
    #[serde(default)]
    pub(crate) pnl_valuation: Option<SignalId>,
    pub(crate) simulator: SimulatorSpec,
    pub(crate) output: OutputSpec,
}

impl SimulationSpec {
    pub(crate) fn from_path(path: &Path) -> Result<Self> {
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
pub(crate) struct SimulatorSpec {
    pub(crate) instrument: InstrumentId,
    #[serde(default)]
    pub(crate) submit_latency_to_md_ms: u64,
    #[serde(default)]
    pub(crate) cancel_latency_to_md_ms: u64,
    #[serde(default)]
    pub(crate) modify_latency_to_md_ms: Option<u64>,
    #[serde(default)]
    pub(crate) fill_delta_vs_md_ms: i64,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct OutputSpec {
    pub(crate) actions_csv: PathBuf,
    pub(crate) responses_csv: PathBuf,
    #[serde(default)]
    pub(crate) states_csv: Option<PathBuf>,
}

impl OutputSpec {
    pub(crate) fn states_csv_path(&self) -> PathBuf {
        self.states_csv
            .clone()
            .unwrap_or_else(|| self.actions_csv.with_file_name("states.csv"))
    }
}
