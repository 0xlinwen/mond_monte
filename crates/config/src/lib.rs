use algo_mm_core::{ActorId, InstrumentId, SignalId, StrategyId};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

mod validation;

use validation::{
    AllowNegative, finish_validation, validate_actors, validate_capture_signals, validate_feeds,
    validate_global_position_projectors, validate_lookaheads, validate_optional_number,
    validate_output_format, validate_pnl_monitor_params, validate_pnl_valuation,
    validate_positive_option, validate_post_trade, validate_samplers, validate_signals,
    validate_strategy_id, validate_strategy_venue_compatibility, validate_venue,
};
pub use validation::{ConfigError, ValidationError, ValidationRegistry};

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct RuntimeConfig {
    #[serde(default)]
    pub strategy_id: Option<StrategyId>,
    #[serde(default)]
    pub default_tick_size: Option<f64>,
    #[serde(default)]
    pub pnl_valuation: Option<PnlValuationConfig>,
    pub venue: VenueConfig,
    pub strategy: StrategyConfig,
    #[serde(default)]
    pub post_trade: Option<PostTradeConfig>,
}

impl RuntimeConfig {
    pub fn from_json(input: &str) -> Result<Self, ConfigError> {
        let config = serde_json::from_str(input)?;
        Self::validate_and_return(config, &ValidationRegistry::default())
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        self.validate_with_registry(&ValidationRegistry::default())
    }

    pub fn validate_with_registry(&self, registry: &ValidationRegistry) -> Result<(), ConfigError> {
        let mut errors = Vec::new();
        validate_strategy_id(self.strategy_id.as_ref(), &mut errors);
        validate_positive_option(self.default_tick_size, "default_tick_size", &mut errors);
        if let Err(ConfigError::Validation(mut strategy_errors)) =
            self.strategy.validate_with_registry(registry)
        {
            errors.append(&mut strategy_errors);
        }
        validate_venue(&self.venue, &mut errors);
        validate_post_trade(self.post_trade.as_ref(), &mut errors);
        validate_strategy_venue_compatibility(&self.strategy, &self.venue, &mut errors);
        validate_pnl_valuation(
            self.pnl_valuation.as_ref(),
            &self.strategy,
            "pnl_valuation",
            &mut errors,
        );
        finish_validation(errors)
    }

    fn validate_and_return(
        config: Self,
        registry: &ValidationRegistry,
    ) -> Result<Self, ConfigError> {
        config.validate_with_registry(registry)?;
        Ok(config)
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "type")]
pub enum VenueConfig {
    Kuru(KuruVenueConfig),
}

impl VenueConfig {
    pub fn venue_type(&self) -> &'static str {
        match self {
            Self::Kuru(_) => "Kuru",
        }
    }

    pub fn instrument(&self) -> Option<&InstrumentId> {
        match self {
            Self::Kuru(config) => config.instrument.as_ref(),
        }
    }

    pub fn as_kuru(&self) -> Option<&KuruVenueConfig> {
        match self {
            Self::Kuru(config) => Some(config),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct KuruVenueConfig {
    #[serde(default)]
    pub instrument: Option<InstrumentId>,
    #[serde(default)]
    pub market_address: Option<String>,
    #[serde(default)]
    pub symbol: Option<String>,
    #[serde(default)]
    pub limit_post_only: Option<bool>,
    #[serde(default)]
    pub ioc_fill_or_kill: Option<bool>,
    #[serde(default)]
    pub ioc_use_margin: Option<bool>,
    #[serde(flatten)]
    pub params: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct PostTradeConfig {
    #[serde(default)]
    pub jsonl_path: Option<String>,
    #[serde(default)]
    pub actions_csv_path: Option<String>,
    #[serde(default)]
    pub responses_csv_path: Option<String>,
    #[serde(default)]
    pub async_queue_capacity: Option<usize>,
    #[serde(flatten)]
    pub params: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct StrategyConfig {
    #[serde(default)]
    pub actors: Vec<ActorConfig>,
    #[serde(default)]
    pub signals: Vec<SignalConfig>,
    #[serde(default)]
    pub feeds: Vec<FeedConfig>,
    #[serde(default)]
    pub global_position_projectors: Vec<GlobalPositionProjectorConfig>,
    #[serde(default)]
    pub starting_position: Option<f64>,
    #[serde(default)]
    pub starting_positions: BTreeMap<InstrumentId, f64>,
    #[serde(default)]
    pub max_short_position: Option<f64>,
    #[serde(default)]
    pub pnl_valuation: Option<PnlValuationConfig>,
    pub pnl_monitor_params: PnlMonitorParams,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PnlValuationConfig {
    Single(SignalId),
    ByInstrument(BTreeMap<InstrumentId, SignalId>),
}

impl PnlValuationConfig {
    pub fn single(signal_id: impl Into<SignalId>) -> Self {
        Self::Single(signal_id.into())
    }

    pub fn signal_ids(&self) -> Vec<(Option<&InstrumentId>, &SignalId)> {
        match self {
            Self::Single(signal_id) => vec![(None, signal_id)],
            Self::ByInstrument(signals) => signals
                .iter()
                .map(|(instrument, signal_id)| (Some(instrument), signal_id))
                .collect(),
        }
    }
}

impl<'de> Deserialize<'de> for PnlValuationConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum RawPnlValuationConfig {
            Single(SignalId),
            ByInstrument(BTreeMap<InstrumentId, SignalId>),
        }

        match RawPnlValuationConfig::deserialize(deserializer)? {
            RawPnlValuationConfig::Single(signal_id) => Ok(Self::Single(signal_id)),
            RawPnlValuationConfig::ByInstrument(signals) => Ok(Self::ByInstrument(signals)),
        }
    }
}

impl StrategyConfig {
    pub fn from_json(input: &str) -> Result<Self, ConfigError> {
        let config = serde_json::from_str(input)?;
        Self::validate_and_return(config, &ValidationRegistry::default())
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        self.validate_with_registry(&ValidationRegistry::default())
    }

    pub fn validate_with_registry(&self, registry: &ValidationRegistry) -> Result<(), ConfigError> {
        let mut errors = Vec::new();
        let signal_graph = validate_signals(&self.signals, registry, &mut errors);
        let global_projectors =
            validate_global_position_projectors(&self.global_position_projectors, &mut errors);
        validate_actors(
            &self.actors,
            &signal_graph.signal_ids,
            &global_projectors,
            registry,
            &mut errors,
        );
        validate_feeds(&self.feeds, &mut errors);
        validate_optional_number(
            self.starting_position,
            "starting_position",
            AllowNegative::Yes,
            &mut errors,
        );
        for (instrument, position) in &self.starting_positions {
            validate_optional_number(
                Some(*position),
                &format!("starting_positions.{instrument}"),
                AllowNegative::Yes,
                &mut errors,
            );
        }
        validate_optional_number(
            self.max_short_position,
            "max_short_position",
            AllowNegative::No,
            &mut errors,
        );
        validate_pnl_valuation(
            self.pnl_valuation.as_ref(),
            self,
            "pnl_valuation",
            &mut errors,
        );
        validate_pnl_monitor_params(&self.pnl_monitor_params, &mut errors);
        finish_validation(errors)
    }

    fn validate_and_return(
        config: Self,
        registry: &ValidationRegistry,
    ) -> Result<Self, ConfigError> {
        config.validate_with_registry(registry)?;
        Ok(config)
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct StrategyRunConfig {
    pub strategy: StrategyConfig,
    #[serde(default)]
    pub init_ts: Option<Value>,
    pub start_ts: Value,
    pub end_ts: Value,
    #[serde(flatten)]
    pub params: Map<String, Value>,
}

impl StrategyRunConfig {
    pub fn from_json(input: &str) -> Result<Self, ConfigError> {
        let config = serde_json::from_str(input)?;
        Self::validate_and_return(config, &ValidationRegistry::default())
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        self.validate_with_registry(&ValidationRegistry::default())
    }

    pub fn validate_with_registry(&self, registry: &ValidationRegistry) -> Result<(), ConfigError> {
        self.strategy.validate_with_registry(registry)
    }

    fn validate_and_return(
        config: Self,
        registry: &ValidationRegistry,
    ) -> Result<Self, ConfigError> {
        config.validate_with_registry(registry)?;
        Ok(config)
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct DataCaptureConfig {
    #[serde(default)]
    pub samplers: Vec<SamplerConfig>,
    #[serde(default)]
    pub signals: Vec<SignalConfig>,
    pub capture_signals: Vec<SignalId>,
    #[serde(default)]
    pub lookaheads: Vec<LookaheadConfig>,
    #[serde(default)]
    pub feeds: Vec<FeedConfig>,
    #[serde(default)]
    pub init_ts: Option<Value>,
    #[serde(default)]
    pub start_ts: Option<Value>,
    #[serde(default)]
    pub end_ts: Option<Value>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub output_path: Option<String>,
    #[serde(default)]
    pub output_format: Option<String>,
}

impl DataCaptureConfig {
    pub fn from_json(input: &str) -> Result<Self, ConfigError> {
        let config = serde_json::from_str(input)?;
        Self::validate_and_return(config, &ValidationRegistry::default())
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        self.validate_with_registry(&ValidationRegistry::default())
    }

    pub fn validate_with_registry(&self, registry: &ValidationRegistry) -> Result<(), ConfigError> {
        let mut errors = Vec::new();
        let signal_graph = validate_signals(&self.signals, registry, &mut errors);
        validate_capture_signals(&self.capture_signals, &signal_graph.signal_ids, &mut errors);
        validate_lookaheads(&self.lookaheads, &signal_graph.signal_ids, &mut errors);
        validate_samplers(
            &self.samplers,
            registry,
            &signal_graph.signal_ids,
            &mut errors,
        );
        validate_feeds(&self.feeds, &mut errors);
        validate_output_format(self.output_format.as_deref(), &mut errors);
        finish_validation(errors)
    }

    fn validate_and_return(
        config: Self,
        registry: &ValidationRegistry,
    ) -> Result<Self, ConfigError> {
        config.validate_with_registry(registry)?;
        Ok(config)
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct SignalConfig {
    #[serde(default)]
    pub id: Option<SignalId>,
    #[serde(default, rename = "type")]
    pub signal_type: Option<String>,
    #[serde(flatten)]
    pub params: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ActorConfig {
    #[serde(default)]
    pub id: Option<ActorId>,
    #[serde(default, rename = "type")]
    pub actor_type: Option<String>,
    #[serde(default)]
    pub valuation: Option<SignalId>,
    #[serde(default)]
    pub instrument: Option<InstrumentId>,
    #[serde(flatten)]
    pub params: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct GlobalPositionProjectorConfig {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default, rename = "type")]
    pub projector_type: Option<String>,
    #[serde(flatten)]
    pub params: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct SamplerConfig {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default, rename = "type")]
    pub sampler_type: Option<String>,
    #[serde(flatten)]
    pub params: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct LookaheadConfig {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default, rename = "type")]
    pub lookahead_type: Option<String>,
    #[serde(flatten)]
    pub params: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct FeedConfig {
    #[serde(flatten)]
    pub params: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct PnlMonitorParams {
    #[serde(default)]
    pub drawdown_reduce: Option<f64>,
    #[serde(default)]
    pub drawdown_shutdown: Option<f64>,
    #[serde(default)]
    pub pnl_valuation_resume_delay_seconds: Option<f64>,
    #[serde(flatten)]
    pub params: Map<String, Value>,
}

#[cfg(test)]
mod tests;
