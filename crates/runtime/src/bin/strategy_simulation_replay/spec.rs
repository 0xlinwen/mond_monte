use algo_mm_config::{PnlValuationConfig, StrategyConfig};
use algo_mm_core::{InstrumentId, Timestamp};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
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
    pnl_valuation: Option<PnlValuationConfig>,
    #[serde(default)]
    simulator: Option<SimulatorSpec>,
    #[serde(default)]
    simulators: Vec<SimulatorSpec>,
    #[serde(default)]
    output: Option<OutputSpec>,
    #[serde(default)]
    strategy_cases: Vec<RawSimulationCaseSpec>,
}

#[derive(Clone, Debug, Deserialize)]
struct RawSimulationCaseSpec {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    strategy: Option<StrategyConfig>,
    #[serde(default)]
    strategy_path: Option<PathBuf>,
    #[serde(default)]
    pnl_valuation: Option<PnlValuationConfig>,
    output: OutputSpec,
}

#[derive(Clone, Debug)]
pub(crate) struct SimulationSpec {
    pub(crate) strategy_cases: Vec<SimulationStrategyCaseSpec>,
    pub(crate) market_data_root: PathBuf,
    pub(crate) market_data_config: Option<PathBuf>,
    pub(crate) instruments: Vec<InstrumentId>,
    pub(crate) start_ns: Timestamp,
    pub(crate) end_ns: Timestamp,
    pub(crate) init_ns: Option<Timestamp>,
    pub(crate) default_tick_size: f64,
    pub(crate) tick_sizes: BTreeMap<InstrumentId, f64>,
    pub(crate) pnl_valuation: Option<PnlValuationConfig>,
    pub(crate) simulators: Vec<SimulatorSpec>,
}

#[derive(Clone, Debug)]
pub(crate) struct SimulationStrategyCaseSpec {
    pub(crate) name: String,
    pub(crate) strategy: StrategyConfig,
    pub(crate) pnl_valuation: Option<PnlValuationConfig>,
    pub(crate) output: OutputSpec,
}

impl SimulationSpec {
    pub(crate) fn from_path(path: &Path) -> Result<Self> {
        let input = fs::read_to_string(path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        let raw: RawSimulationSpec = serde_json::from_str(&input)
            .with_context(|| format!("failed to parse {}", path.display()))?;
        let strategy_cases = raw.load_strategy_cases(path)?;
        let simulators = raw.load_simulators()?;
        let spec = Self {
            strategy_cases,
            market_data_root: raw.market_data_root,
            market_data_config: raw.market_data_config,
            instruments: raw.instruments,
            start_ns: raw.start_ns,
            end_ns: raw.end_ns,
            init_ns: raw.init_ns,
            default_tick_size: raw.default_tick_size,
            tick_sizes: raw.tick_sizes,
            pnl_valuation: raw.pnl_valuation,
            simulators,
        };
        spec.validate()?;
        Ok(spec)
    }

    fn validate(&self) -> Result<()> {
        if self.strategy_cases.is_empty() {
            bail!("simulation requires at least one strategy case");
        }
        let mut case_names = BTreeSet::new();
        for case in &self.strategy_cases {
            if case.name.is_empty() {
                bail!("simulation strategy case names cannot be empty");
            }
            if !case_names.insert(case.name.clone()) {
                bail!("duplicate simulation strategy case name {}", case.name);
            }
            case.strategy.validate()?;
        }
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
        if self.simulators.is_empty() {
            bail!("simulation requires at least one simulator");
        }
        Ok(())
    }
}

impl RawSimulationSpec {
    fn load_simulators(&self) -> Result<Vec<SimulatorSpec>> {
        match (&self.simulator, self.simulators.is_empty()) {
            (Some(simulator), true) => Ok(vec![simulator.clone()]),
            (None, false) => Ok(self.simulators.clone()),
            (Some(_), false) => {
                bail!("simulation must specify either simulator or simulators, not both")
            }
            (None, true) => bail!("simulation requires simulator"),
        }
    }

    fn load_strategy_cases(&self, config_path: &Path) -> Result<Vec<SimulationStrategyCaseSpec>> {
        if self.strategy_cases.is_empty() {
            let output = self
                .output
                .clone()
                .ok_or_else(|| anyhow::anyhow!("simulation requires output"))?;
            let strategy = load_strategy_choice(
                config_path,
                &self.strategy,
                &self.strategy_path,
                "simulation",
            )?;
            return Ok(vec![SimulationStrategyCaseSpec {
                name: "default".to_owned(),
                strategy,
                pnl_valuation: None,
                output,
            }]);
        }

        if self.strategy.is_some() || self.strategy_path.is_some() || self.output.is_some() {
            bail!(
                "simulation must specify either top-level strategy/output or strategy_cases, not both"
            );
        }

        self.strategy_cases
            .iter()
            .enumerate()
            .map(|(index, case)| {
                let strategy = load_strategy_choice(
                    config_path,
                    &case.strategy,
                    &case.strategy_path,
                    "simulation strategy case",
                )?;
                Ok(SimulationStrategyCaseSpec {
                    name: case
                        .name
                        .clone()
                        .unwrap_or_else(|| format!("strategy_{}", index + 1)),
                    strategy,
                    pnl_valuation: case.pnl_valuation.clone(),
                    output: case.output.clone(),
                })
            })
            .collect()
    }
}

fn load_strategy_choice(
    config_path: &Path,
    strategy: &Option<StrategyConfig>,
    strategy_path: &Option<PathBuf>,
    context: &str,
) -> Result<StrategyConfig> {
    match (strategy, strategy_path) {
        (Some(_), Some(_)) => bail!("{context} must specify only one of strategy or strategy_path"),
        (Some(strategy), None) => Ok(strategy.clone()),
        (None, Some(strategy_path)) => load_strategy_config(config_path, strategy_path),
        (None, None) => bail!("{context} requires strategy_path"),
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

        assert_eq!(spec.strategy_cases.len(), 1);
        assert_eq!(spec.strategy_cases[0].name, "default");
        assert_eq!(spec.strategy_cases[0].strategy.feeds.len(), 1);
        assert_eq!(
            spec.strategy_cases[0].strategy.feeds[0].params["instrument"],
            serde_json::json!("KURU.MONUSDC")
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn loads_named_strategy_cases() {
        let dir = test_dir("loads-strategy-cases");
        let strategy_path = dir.join("strategy.json");
        let simulation_path = dir.join("simulation.json");
        std::fs::write(&strategy_path, minimal_strategy_json()).unwrap();
        std::fs::write(
            &simulation_path,
            r#"{
              "market_data_root": "/data/market_data",
              "instruments": ["KURU.MONUSDC"],
              "start_ns": 1,
              "end_ns": 2,
              "default_tick_size": 0.000001,
              "simulator": {
                "instrument": "KURU.MONUSDC"
              },
              "strategy_cases": [
                {
                  "name": "edge_1bps",
                  "strategy_path": "strategy.json",
                  "output": {
                    "actions_csv": "edge_1bps/actions.csv",
                    "responses_csv": "edge_1bps/responses.csv"
                  }
                },
                {
                  "name": "edge_2bps",
                  "strategy_path": "strategy.json",
                  "output": {
                    "actions_csv": "edge_2bps/actions.csv",
                    "responses_csv": "edge_2bps/responses.csv"
                  }
                }
              ]
            }"#,
        )
        .unwrap();

        let spec = SimulationSpec::from_path(&simulation_path).unwrap();

        assert_eq!(spec.strategy_cases.len(), 2);
        assert_eq!(spec.strategy_cases[0].name, "edge_1bps");
        assert_eq!(spec.strategy_cases[1].name, "edge_2bps");
        assert_eq!(
            spec.strategy_cases[1].output.states_csv_path(),
            PathBuf::from("edge_2bps/states.csv")
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn loads_multiple_simulators() {
        let dir = test_dir("loads-multiple-simulators");
        let strategy_path = dir.join("strategy.json");
        let simulation_path = dir.join("simulation.json");
        std::fs::write(&strategy_path, minimal_strategy_json()).unwrap();
        std::fs::write(
            &simulation_path,
            r#"{
              "strategy_path": "strategy.json",
              "market_data_root": "/data/market_data",
              "instruments": ["KURU.MONUSDC", "PERPL.MONAUSDP"],
              "start_ns": 1,
              "end_ns": 2,
              "default_tick_size": 0.000001,
              "simulators": [
                {
                  "instrument": "KURU.MONUSDC",
                  "submit_latency_to_md_ms": 1
                },
                {
                  "instrument": "PERPL.MONAUSDP",
                  "submit_latency_to_md_ms": 2
                }
              ],
              "output": {
                "actions_csv": "actions.csv",
                "responses_csv": "responses.csv"
              }
            }"#,
        )
        .unwrap();

        let spec = SimulationSpec::from_path(&simulation_path).unwrap();

        assert_eq!(spec.simulators.len(), 2);
        assert_eq!(spec.simulators[0].instrument, "KURU.MONUSDC".into());
        assert_eq!(spec.simulators[0].submit_latency_to_md_ms, 1);
        assert_eq!(spec.simulators[1].instrument, "PERPL.MONAUSDP".into());
        assert_eq!(spec.simulators[1].submit_latency_to_md_ms, 2);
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
