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
struct RawSimulationSpec {
    #[serde(default)]
    strategy: Option<StrategyConfig>,
    #[serde(default)]
    strategy_path: Option<PathBuf>,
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

#[derive(Clone, Debug)]
pub(crate) struct SimulationSpec {
    pub(crate) strategy: StrategyConfig,
    pub(crate) market_data_root: PathBuf,
    pub(crate) market_data_config: Option<PathBuf>,
    pub(crate) instruments: Vec<InstrumentId>,
    pub(crate) start_ns: Timestamp,
    pub(crate) end_ns: Timestamp,
    pub(crate) init_ns: Option<Timestamp>,
    pub(crate) default_tick_size: f64,
    pub(crate) tick_sizes: BTreeMap<InstrumentId, f64>,
    pub(crate) pnl_valuation: Option<SignalId>,
    pub(crate) simulator: SimulatorSpec,
    pub(crate) output: OutputSpec,
}

impl SimulationSpec {
    pub(crate) fn from_path(path: &Path) -> Result<Self> {
        let input = fs::read_to_string(path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        let raw: RawSimulationSpec = serde_json::from_str(&input)
            .with_context(|| format!("failed to parse {}", path.display()))?;
        let strategy = raw.load_strategy(path)?;
        let spec = Self {
            strategy,
            market_data_root: raw.market_data_root,
            market_data_config: raw.market_data_config,
            instruments: raw.instruments,
            start_ns: raw.start_ns,
            end_ns: raw.end_ns,
            init_ns: raw.init_ns,
            default_tick_size: raw.default_tick_size,
            tick_sizes: raw.tick_sizes,
            pnl_valuation: raw.pnl_valuation,
            simulator: raw.simulator,
            output: raw.output,
        };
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

impl RawSimulationSpec {
    fn load_strategy(&self, config_path: &Path) -> Result<StrategyConfig> {
        match (&self.strategy, &self.strategy_path) {
            (Some(_), Some(_)) => {
                bail!("simulation must specify only one of strategy or strategy_path")
            }
            (Some(strategy), None) => Ok(strategy.clone()),
            (None, Some(strategy_path)) => load_strategy_config(config_path, strategy_path),
            (None, None) => bail!("simulation requires strategy_path"),
        }
    }
}

fn load_strategy_config(config_path: &Path, strategy_path: &Path) -> Result<StrategyConfig> {
    let resolved_path = if strategy_path.is_absolute() {
        strategy_path.to_path_buf()
    } else {
        config_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(strategy_path)
    };
    let input = fs::read_to_string(&resolved_path)
        .with_context(|| format!("failed to read {}", resolved_path.display()))?;
    serde_json::from_str(&input)
        .with_context(|| format!("failed to parse {}", resolved_path.display()))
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn loads_strategy_path_relative_to_config() {
        let dir = test_dir("loads-strategy-path");
        let strategy_path = dir.join("strategy.json");
        let simulation_path = dir.join("simulation.json");
        std::fs::write(&strategy_path, minimal_strategy_json()).unwrap();
        std::fs::write(
            &simulation_path,
            r#"{
              "strategy_path": "strategy.json",
              "market_data_root": "/data/market_data",
              "instruments": ["KURU.MONUSDC"],
              "start_ns": 1,
              "end_ns": 2,
              "default_tick_size": 0.000001,
              "simulator": {
                "instrument": "KURU.MONUSDC"
              },
              "output": {
                "actions_csv": "actions.csv",
                "responses_csv": "responses.csv"
              }
            }"#,
        )
        .unwrap();

        let spec = SimulationSpec::from_path(&simulation_path).unwrap();

        assert_eq!(spec.strategy.feeds.len(), 1);
        assert_eq!(
            spec.strategy.feeds[0].params["instrument"],
            serde_json::json!("KURU.MONUSDC")
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejects_inline_strategy_with_strategy_path() {
        let dir = test_dir("rejects-duplicate-strategy");
        let strategy_path = dir.join("strategy.json");
        let simulation_path = dir.join("simulation.json");
        std::fs::write(&strategy_path, minimal_strategy_json()).unwrap();
        std::fs::write(
            &simulation_path,
            format!(
                r#"{{
                  "strategy": {},
                  "strategy_path": "strategy.json",
                  "market_data_root": "/data/market_data",
                  "instruments": ["KURU.MONUSDC"],
                  "start_ns": 1,
                  "end_ns": 2,
                  "default_tick_size": 0.000001,
                  "simulator": {{
                    "instrument": "KURU.MONUSDC"
                  }},
                  "output": {{
                    "actions_csv": "actions.csv",
                    "responses_csv": "responses.csv"
                  }}
                }}"#,
                minimal_strategy_json()
            ),
        )
        .unwrap();

        let error = SimulationSpec::from_path(&simulation_path)
            .unwrap_err()
            .to_string();

        assert!(error.contains("only one of strategy or strategy_path"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn minimal_strategy_json() -> &'static str {
        r#"{
          "actors": [],
          "signals": [],
          "feeds": [
            {
              "instrument": "KURU.MONUSDC"
            }
          ],
          "pnl_monitor_params": {
            "drawdown_reduce": 1,
            "drawdown_shutdown": 2
          }
        }"#
    }

    fn test_dir(name: &str) -> PathBuf {
        let id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("algo-mm-{name}-{id}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
