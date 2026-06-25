use algo_mm_core::{ActorId, InstrumentId, SignalId, StrategyId};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct BotConfig {
    #[serde(default)]
    pub strategy_id: Option<StrategyId>,
    #[serde(default)]
    pub default_tick_size: Option<f64>,
    #[serde(default)]
    pub pnl_valuation: Option<SignalId>,
    pub venue: VenueConfig,
    pub strategy: StrategyConfig,
    #[serde(default)]
    pub post_trade: Option<PostTradeConfig>,
}

impl BotConfig {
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
        validate_pnl_valuation(self.pnl_valuation.as_ref(), &self.strategy, &mut errors);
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
pub struct VenueConfig {
    #[serde(default, rename = "type")]
    pub venue_type: Option<String>,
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
    pub starting_position: Option<f64>,
    #[serde(default)]
    pub max_short_position: Option<f64>,
    pub pnl_monitor_params: PnlMonitorParams,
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
        validate_actors(
            &self.actors,
            &signal_graph.signal_ids,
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
        validate_optional_number(
            self.max_short_position,
            "max_short_position",
            AllowNegative::No,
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

impl SignalConfig {
    pub fn dependencies(&self) -> BTreeSet<SignalId> {
        let mut dependencies = BTreeSet::new();
        for value in self.params.values() {
            collect_signal_references(value, &mut dependencies);
        }
        dependencies
    }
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
    #[serde(flatten)]
    pub params: Map<String, Value>,
}

#[derive(Clone, Debug)]
pub struct ValidationRegistry {
    signal_types: BTreeSet<String>,
    actor_types: BTreeSet<String>,
    sampler_types: BTreeSet<String>,
}

impl ValidationRegistry {
    pub fn new(
        signal_types: impl IntoIterator<Item = impl Into<String>>,
        actor_types: impl IntoIterator<Item = impl Into<String>>,
        sampler_types: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            signal_types: signal_types.into_iter().map(Into::into).collect(),
            actor_types: actor_types.into_iter().map(Into::into).collect(),
            sampler_types: sampler_types.into_iter().map(Into::into).collect(),
        }
    }

    pub fn contains_signal_type(&self, signal_type: &str) -> bool {
        self.signal_types.contains(signal_type)
    }

    pub fn contains_actor_type(&self, actor_type: &str) -> bool {
        self.actor_types.contains(actor_type)
    }

    pub fn contains_sampler_type(&self, sampler_type: &str) -> bool {
        self.sampler_types.contains(sampler_type)
    }
}

impl Default for ValidationRegistry {
    fn default() -> Self {
        Self::new(
            [
                "PriceForSize",
                "PriceForNotional",
                "Midpoint",
                "LinearCombination",
                "Constant",
                "Cond",
                "EMA",
                "Expression",
                "Accumulator",
                "Hold",
                "BookField",
                "BlockchainAttr",
                "TradeAttrImpulse",
                "TradePacketAccumulatorImpulse",
                "MarketDataCounter",
            ],
            ["Quoter", "Aggressor"],
            [
                "BookSampler",
                "TradeSampler",
                "ClockSampler",
                "EOPSignalSampler",
                "ImpulseSampler",
            ],
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidationError {
    pub path: String,
    pub message: String,
}

impl ValidationError {
    fn new(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path, self.message)
    }
}

#[derive(Debug)]
pub enum ConfigError {
    Json(serde_json::Error),
    Validation(Vec<ValidationError>),
}

impl ConfigError {
    pub fn validation_errors(&self) -> &[ValidationError] {
        match self {
            Self::Validation(errors) => errors,
            Self::Json(_) => &[],
        }
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(error) => error.fmt(f),
            Self::Validation(errors) => {
                write!(f, "config validation failed")?;
                for error in errors {
                    write!(f, "\n- {error}")?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for ConfigError {}

impl From<serde_json::Error> for ConfigError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

#[derive(Default)]
struct SignalGraph {
    signal_ids: BTreeSet<SignalId>,
    dependencies: BTreeMap<SignalId, BTreeSet<SignalId>>,
}

fn validate_signals(
    signals: &[SignalConfig],
    registry: &ValidationRegistry,
    errors: &mut Vec<ValidationError>,
) -> SignalGraph {
    let mut graph = SignalGraph::default();

    for (index, signal) in signals.iter().enumerate() {
        let path = format!("signals[{index}]");
        let Some(id) = &signal.id else {
            errors.push(ValidationError::new(path, "missing signal id"));
            continue;
        };

        if !is_valid_signal_id(id.as_str()) {
            errors.push(ValidationError::new(
                format!("{path}.id"),
                "signal id must have the form SignalName:identifier",
            ));
        }

        if !graph.signal_ids.insert(id.clone()) {
            errors.push(ValidationError::new(
                format!("{path}.id"),
                format!("duplicate signal id {id}"),
            ));
        }

        let Some(signal_type) = &signal.signal_type else {
            errors.push(ValidationError::new(
                format!("{path}.type"),
                "missing signal type",
            ));
            continue;
        };

        if !registry.contains_signal_type(signal_type) {
            errors.push(ValidationError::new(
                format!("{path}.type"),
                format!("unknown signal type {signal_type}"),
            ));
        }

        if let Some((family, _)) = id.as_str().split_once(':')
            && family != signal_type
        {
            errors.push(ValidationError::new(
                format!("{path}.id"),
                format!("signal id family {family} does not match type {signal_type}"),
            ));
        }
    }

    for (index, signal) in signals.iter().enumerate() {
        let Some(id) = &signal.id else {
            continue;
        };
        let dependencies = signal.dependencies();

        for dependency in &dependencies {
            if !graph.signal_ids.contains(dependency) {
                errors.push(ValidationError::new(
                    format!("signals[{index}]"),
                    format!("unknown signal dependency {dependency}"),
                ));
            }
        }

        graph.dependencies.insert(id.clone(), dependencies);
    }

    if let Some(cycle) = find_signal_cycle(&graph.dependencies) {
        let cycle = cycle
            .into_iter()
            .map(|id| id.to_string())
            .collect::<Vec<_>>()
            .join(" -> ");
        errors.push(ValidationError::new(
            "signals",
            format!("signal dependency cycle detected: {cycle}"),
        ));
    }

    graph
}

fn validate_capture_signals(
    capture_signals: &[SignalId],
    signal_ids: &BTreeSet<SignalId>,
    errors: &mut Vec<ValidationError>,
) {
    let mut seen = BTreeSet::new();
    for (index, signal_id) in capture_signals.iter().enumerate() {
        if !signal_ids.contains(signal_id) {
            errors.push(ValidationError::new(
                format!("capture_signals[{index}]"),
                format!("unknown capture signal {signal_id}"),
            ));
        }
        if !seen.insert(signal_id.clone()) {
            errors.push(ValidationError::new(
                format!("capture_signals[{index}]"),
                format!("duplicate capture signal {signal_id}"),
            ));
        }
    }
}

fn validate_lookaheads(
    lookaheads: &[LookaheadConfig],
    signal_ids: &BTreeSet<SignalId>,
    errors: &mut Vec<ValidationError>,
) {
    let mut lookahead_ids = BTreeSet::new();
    for (index, lookahead) in lookaheads.iter().enumerate() {
        let path = format!("lookaheads[{index}]");
        match &lookahead.id {
            Some(id) if lookahead_ids.insert(id.clone()) => {}
            Some(id) => errors.push(ValidationError::new(
                format!("{path}.id"),
                format!("duplicate lookahead id {id}"),
            )),
            None => errors.push(ValidationError::new(
                format!("{path}.id"),
                "missing lookahead id",
            )),
        }

        let Some(lookahead_type) = &lookahead.lookahead_type else {
            errors.push(ValidationError::new(
                format!("{path}.type"),
                "missing lookahead type",
            ));
            continue;
        };

        match lookahead_type.as_str() {
            "TimeLookahead" => {
                validate_lookahead_signal_ref(
                    &lookahead.params,
                    &path,
                    "signal",
                    signal_ids,
                    errors,
                );
                validate_positive_param(&lookahead.params, &path, "seconds", errors);
            }
            "MarketUpdateLookahead" => {
                validate_lookahead_signal_ref(
                    &lookahead.params,
                    &path,
                    "signal",
                    signal_ids,
                    errors,
                );
                validate_positive_integer_param(&lookahead.params, &path, "length", errors);
                for field in ["trades", "bbo_updates", "book_updates"] {
                    match lookahead.params.get(field) {
                        Some(value) => validate_bool_value(value, &path, field, errors),
                        None => errors.push(ValidationError::new(
                            format!("{path}.{field}"),
                            "missing boolean field",
                        )),
                    }
                }
                let has_update_type =
                    ["trades", "bbo_updates", "book_updates"]
                        .into_iter()
                        .any(|field| {
                            lookahead
                                .params
                                .get(field)
                                .and_then(Value::as_bool)
                                .unwrap_or(false)
                        });
                if !has_update_type {
                    errors.push(ValidationError::new(
                        path,
                        "at least one of trades, bbo_updates, or book_updates must be true",
                    ));
                }
            }
            "VolumeLookahead" => {
                validate_lookahead_signal_ref(
                    &lookahead.params,
                    &path,
                    "signal",
                    signal_ids,
                    errors,
                );
                validate_string_param(&lookahead.params, &path, "instrument", errors);
                validate_positive_param(&lookahead.params, &path, "volume", errors);
            }
            "SignalLookahead" => {
                for field in ["observation_signal", "clock_signal", "threshold_signal"] {
                    validate_lookahead_signal_ref(
                        &lookahead.params,
                        &path,
                        field,
                        signal_ids,
                        errors,
                    );
                }
            }
            other => errors.push(ValidationError::new(
                format!("{path}.type"),
                format!("unknown lookahead type {other}"),
            )),
        }
    }
}

fn validate_actors(
    actors: &[ActorConfig],
    signal_ids: &BTreeSet<SignalId>,
    registry: &ValidationRegistry,
    errors: &mut Vec<ValidationError>,
) {
    let mut actor_ids = BTreeSet::new();

    for (index, actor) in actors.iter().enumerate() {
        let path = format!("actors[{index}]");
        let owner = actor
            .id
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_else(|| path.clone());

        let Some(actor_id) = &actor.id else {
            errors.push(ValidationError::new(
                format!("{path}.id"),
                "missing actor id",
            ));
            continue;
        };

        if !actor_ids.insert(actor_id.clone()) {
            errors.push(ValidationError::new(
                format!("{path}.id"),
                format!("duplicate actor id {actor_id}"),
            ));
        }

        let Some(actor_type) = &actor.actor_type else {
            errors.push(ValidationError::new(
                format!("{path}.type"),
                "missing actor type",
            ));
            continue;
        };

        if !registry.contains_actor_type(actor_type) {
            errors.push(ValidationError::new(
                format!("{path}.type"),
                format!("unknown actor type {actor_type}"),
            ));
        }

        match &actor.valuation {
            Some(valuation) if !signal_ids.contains(valuation) => {
                errors.push(ValidationError::new(
                    format!("{path}.valuation"),
                    format!("unknown valuation signal {valuation}"),
                ));
            }
            None => errors.push(ValidationError::new(
                format!("{path}.valuation"),
                "missing valuation signal",
            )),
            _ => {}
        }

        if actor.instrument.is_none() {
            errors.push(ValidationError::new(
                format!("{path}.instrument"),
                "missing instrument",
            ));
        }

        for field in [
            "quantity",
            "max_position",
            "baseline_edge_bps",
            "prop_skew_entry",
            "prop_skew_exit",
        ] {
            validate_non_negative_param(&actor.params, &owner, field, errors);
        }

        if actor_type == "Quoter" {
            validate_non_negative_param(&actor.params, &owner, "prop_maintain", errors);
        }
    }
}

fn validate_pnl_monitor_params(params: &PnlMonitorParams, errors: &mut Vec<ValidationError>) {
    let reduce = validate_non_negative_option(
        params.drawdown_reduce,
        "pnl_monitor_params.drawdown_reduce",
        errors,
    );
    let shutdown = validate_non_negative_option(
        params.drawdown_shutdown,
        "pnl_monitor_params.drawdown_shutdown",
        errors,
    );

    if let (Some(reduce), Some(shutdown)) = (reduce, shutdown)
        && reduce > shutdown
    {
        errors.push(ValidationError::new(
            "pnl_monitor_params",
            "drawdown_reduce must be less than or equal to drawdown_shutdown",
        ));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AllowNegative {
    Yes,
    No,
}

fn validate_optional_number(
    value: Option<f64>,
    path: &str,
    allow_negative: AllowNegative,
    errors: &mut Vec<ValidationError>,
) -> Option<f64> {
    let value = value?;
    if !value.is_finite() {
        errors.push(ValidationError::new(path, "must be finite"));
        return None;
    }
    if allow_negative == AllowNegative::No && value < 0.0 {
        errors.push(ValidationError::new(path, "must be non-negative"));
        return None;
    }
    Some(value)
}

fn validate_samplers(
    samplers: &[SamplerConfig],
    registry: &ValidationRegistry,
    signal_ids: &BTreeSet<SignalId>,
    errors: &mut Vec<ValidationError>,
) {
    let mut sampler_ids = BTreeSet::new();
    for (index, sampler) in samplers.iter().enumerate() {
        let path = format!("samplers[{index}]");
        if let Some(id) = &sampler.id
            && !sampler_ids.insert(id.clone())
        {
            errors.push(ValidationError::new(
                format!("{path}.id"),
                format!("duplicate sampler id {id}"),
            ));
        }

        let Some(sampler_type) = &sampler.sampler_type else {
            errors.push(ValidationError::new(
                format!("{path}.type"),
                "missing sampler type",
            ));
            continue;
        };

        if !registry.contains_sampler_type(sampler_type) {
            errors.push(ValidationError::new(
                format!("{path}.type"),
                format!("unknown sampler type {sampler_type}"),
            ));
        }

        match sampler_type.as_str() {
            "BookSampler" => {
                validate_string_param(&sampler.params, &path, "instrument", errors);
                if sampler.params.contains_key("bbo_only") {
                    errors.push(ValidationError::new(
                        format!("{path}.bbo_only"),
                        "use bbo_price_only or bbo_quantity_only",
                    ));
                }
                if let Some(value) = sampler.params.get("bbo_price_only") {
                    validate_bool_value(value, &path, "bbo_price_only", errors);
                }
                if let Some(value) = sampler.params.get("bbo_quantity_only") {
                    validate_bool_value(value, &path, "bbo_quantity_only", errors);
                }
            }
            "TradeSampler" => {
                validate_string_param(&sampler.params, &path, "instrument", errors);
                if sampler.params.contains_key("min_quantity") {
                    validate_non_negative_param(&sampler.params, &path, "min_quantity", errors);
                }
                if let Some(value) = sampler.params.get("end_of_packet") {
                    validate_bool_value(value, &path, "end_of_packet", errors);
                }
            }
            "ClockSampler" => {
                validate_positive_param(&sampler.params, &path, "interval_ms", errors);
            }
            "EOPSignalSampler" => {
                validate_sampler_signal_ref(
                    &sampler.params,
                    &path,
                    "input_signal",
                    signal_ids,
                    errors,
                );
                validate_sampler_signal_ref(
                    &sampler.params,
                    &path,
                    "threshold",
                    signal_ids,
                    errors,
                );
                match sampler.params.get("mode").and_then(Value::as_str) {
                    Some("absolute" | "relative") => {}
                    Some(other) => errors.push(ValidationError::new(
                        format!("{path}.mode"),
                        format!("must be absolute or relative, got {other}"),
                    )),
                    None if sampler.params.contains_key("mode") => errors.push(
                        ValidationError::new(format!("{path}.mode"), "must be a string"),
                    ),
                    None => errors.push(ValidationError::new(
                        format!("{path}.mode"),
                        "missing string field",
                    )),
                }
            }
            "ImpulseSampler" => {
                validate_sampler_signal_ref(
                    &sampler.params,
                    &path,
                    "input_signal",
                    signal_ids,
                    errors,
                );
            }
            _ => {}
        }
    }
}

fn validate_sampler_signal_ref(
    params: &Map<String, Value>,
    owner: &str,
    field: &str,
    signal_ids: &BTreeSet<SignalId>,
    errors: &mut Vec<ValidationError>,
) {
    let path = format!("{owner}.{field}");
    match params.get(field) {
        Some(Value::String(value)) => {
            let id = SignalId::from(value.as_str());
            if !signal_ids.contains(&id) {
                errors.push(ValidationError::new(
                    path,
                    format!("unknown signal {value}"),
                ));
            }
        }
        Some(_) => errors.push(ValidationError::new(path, "must be a string")),
        None => errors.push(ValidationError::new(path, "missing string field")),
    }
}

fn validate_lookahead_signal_ref(
    params: &Map<String, Value>,
    owner: &str,
    field: &str,
    signal_ids: &BTreeSet<SignalId>,
    errors: &mut Vec<ValidationError>,
) {
    let path = format!("{owner}.{field}");
    match params.get(field) {
        Some(Value::String(value)) => {
            let id = SignalId::from(value.as_str());
            if !signal_ids.contains(&id) {
                errors.push(ValidationError::new(
                    path,
                    format!("unknown signal {value}"),
                ));
            }
        }
        Some(_) => errors.push(ValidationError::new(path, "must be a string")),
        None => errors.push(ValidationError::new(path, "missing string field")),
    }
}

fn validate_feeds(feeds: &[FeedConfig], errors: &mut Vec<ValidationError>) {
    for (index, feed) in feeds.iter().enumerate() {
        validate_string_param(
            &feed.params,
            &format!("feeds[{index}]"),
            "instrument",
            errors,
        );
    }
}

fn validate_strategy_id(strategy_id: Option<&StrategyId>, errors: &mut Vec<ValidationError>) {
    let Some(strategy_id) = strategy_id else {
        errors.push(ValidationError::new("strategy_id", "missing strategy id"));
        return;
    };

    if !is_valid_component_id(strategy_id.as_str()) {
        errors.push(ValidationError::new(
            "strategy_id",
            "strategy id must have the form StrategyName:identifier",
        ));
    }
}

fn validate_venue(venue: &VenueConfig, errors: &mut Vec<ValidationError>) {
    match venue.venue_type.as_deref() {
        Some("Kuru") => {}
        Some(venue_type) => errors.push(ValidationError::new(
            "venue.type",
            format!("unknown venue type {venue_type}"),
        )),
        None => errors.push(ValidationError::new("venue.type", "missing venue type")),
    }

    if venue.instrument.is_none() {
        errors.push(ValidationError::new(
            "venue.instrument",
            "missing instrument",
        ));
    }
    validate_required_string_option(
        venue.market_address.as_deref(),
        "venue.market_address",
        errors,
    );
    validate_required_string_option(venue.symbol.as_deref(), "venue.symbol", errors);
}

fn validate_post_trade(post_trade: Option<&PostTradeConfig>, errors: &mut Vec<ValidationError>) {
    let Some(post_trade) = post_trade else {
        return;
    };
    validate_required_string_option(
        post_trade.jsonl_path.as_deref(),
        "post_trade.jsonl_path",
        errors,
    );
}

fn validate_output_format(output_format: Option<&str>, errors: &mut Vec<ValidationError>) {
    match output_format {
        Some("hdf5" | "csv") | None => {}
        Some(output_format) => errors.push(ValidationError::new(
            "output_format",
            format!("unknown output format {output_format}"),
        )),
    }
}

fn validate_strategy_venue_compatibility(
    strategy: &StrategyConfig,
    venue: &VenueConfig,
    errors: &mut Vec<ValidationError>,
) {
    let Some(venue_instrument) = &venue.instrument else {
        return;
    };
    for (index, actor) in strategy.actors.iter().enumerate() {
        if let Some(actor_instrument) = &actor.instrument
            && actor_instrument != venue_instrument
        {
            errors.push(ValidationError::new(
                format!("strategy.actors[{index}].instrument"),
                format!(
                    "actor instrument {actor_instrument} does not match venue instrument {venue_instrument}"
                ),
            ));
        }
    }
}

fn validate_pnl_valuation(
    pnl_valuation: Option<&SignalId>,
    strategy: &StrategyConfig,
    errors: &mut Vec<ValidationError>,
) {
    let Some(pnl_valuation) = pnl_valuation else {
        return;
    };
    if !strategy
        .signals
        .iter()
        .any(|signal| signal.id.as_ref() == Some(pnl_valuation))
    {
        errors.push(ValidationError::new(
            "pnl_valuation",
            format!("unknown PnL valuation signal {pnl_valuation}"),
        ));
    }
}

fn validate_non_negative_param(
    params: &Map<String, Value>,
    owner: &str,
    field: &str,
    errors: &mut Vec<ValidationError>,
) -> Option<f64> {
    let path = format!("{owner}.{field}");
    let Some(value) = params.get(field) else {
        errors.push(ValidationError::new(path, "missing numeric field"));
        return None;
    };
    validate_non_negative_value(value, &path, errors)
}

fn validate_positive_param(
    params: &Map<String, Value>,
    owner: &str,
    field: &str,
    errors: &mut Vec<ValidationError>,
) -> Option<f64> {
    let path = format!("{owner}.{field}");
    let Some(value) = params.get(field) else {
        errors.push(ValidationError::new(path, "missing numeric field"));
        return None;
    };
    let value = validate_number_value(value, &path, errors)?;
    if value <= 0.0 {
        errors.push(ValidationError::new(path, "must be positive"));
        return None;
    }
    Some(value)
}

fn validate_positive_integer_param(
    params: &Map<String, Value>,
    owner: &str,
    field: &str,
    errors: &mut Vec<ValidationError>,
) -> Option<u64> {
    let path = format!("{owner}.{field}");
    match params.get(field).and_then(Value::as_u64) {
        Some(value) if value > 0 => Some(value),
        Some(_) => {
            errors.push(ValidationError::new(path, "must be positive"));
            None
        }
        None if params.contains_key(field) => {
            errors.push(ValidationError::new(path, "must be a positive integer"));
            None
        }
        None => {
            errors.push(ValidationError::new(path, "missing integer field"));
            None
        }
    }
}

fn validate_non_negative_option(
    value: Option<f64>,
    path: &str,
    errors: &mut Vec<ValidationError>,
) -> Option<f64> {
    let Some(value) = value else {
        errors.push(ValidationError::new(path, "missing numeric field"));
        return None;
    };
    if value < 0.0 {
        errors.push(ValidationError::new(path, "must be non-negative"));
        return None;
    }
    Some(value)
}

fn validate_positive_option(
    value: Option<f64>,
    path: &str,
    errors: &mut Vec<ValidationError>,
) -> Option<f64> {
    let Some(value) = value else {
        errors.push(ValidationError::new(path, "missing numeric field"));
        return None;
    };
    if !value.is_finite() {
        errors.push(ValidationError::new(path, "must be finite"));
        return None;
    }
    if value <= 0.0 {
        errors.push(ValidationError::new(path, "must be positive"));
        return None;
    }
    Some(value)
}

fn validate_non_negative_value(
    value: &Value,
    path: &str,
    errors: &mut Vec<ValidationError>,
) -> Option<f64> {
    let value = validate_number_value(value, path, errors)?;
    if value < 0.0 {
        errors.push(ValidationError::new(path, "must be non-negative"));
        return None;
    }
    Some(value)
}

fn validate_number_value(
    value: &Value,
    path: &str,
    errors: &mut Vec<ValidationError>,
) -> Option<f64> {
    match value.as_f64() {
        Some(value) => Some(value),
        None => {
            errors.push(ValidationError::new(path, "must be a number"));
            None
        }
    }
}

fn validate_string_param(
    params: &Map<String, Value>,
    owner: &str,
    field: &str,
    errors: &mut Vec<ValidationError>,
) {
    let path = format!("{owner}.{field}");
    match params.get(field) {
        Some(Value::String(_)) => {}
        Some(_) => errors.push(ValidationError::new(path, "must be a string")),
        None => errors.push(ValidationError::new(path, "missing string field")),
    }
}

fn validate_required_string_option(
    value: Option<&str>,
    path: &str,
    errors: &mut Vec<ValidationError>,
) {
    match value {
        Some(value) if !value.trim().is_empty() => {}
        Some(_) => errors.push(ValidationError::new(path, "must be non-empty")),
        None => errors.push(ValidationError::new(path, "missing string field")),
    }
}

fn validate_bool_value(value: &Value, owner: &str, field: &str, errors: &mut Vec<ValidationError>) {
    if !value.is_boolean() {
        errors.push(ValidationError::new(
            format!("{owner}.{field}"),
            "must be a boolean",
        ));
    }
}

fn finish_validation(errors: Vec<ValidationError>) -> Result<(), ConfigError> {
    if errors.is_empty() {
        Ok(())
    } else {
        Err(ConfigError::Validation(errors))
    }
}

fn collect_signal_references(value: &Value, dependencies: &mut BTreeSet<SignalId>) {
    match value {
        Value::String(value) if is_valid_signal_id(value) => {
            dependencies.insert(SignalId::from(value.as_str()));
        }
        Value::Array(values) => {
            for value in values {
                collect_signal_references(value, dependencies);
            }
        }
        Value::Object(values) => {
            for value in values.values() {
                collect_signal_references(value, dependencies);
            }
        }
        _ => {}
    }
}

fn is_valid_signal_id(value: &str) -> bool {
    is_valid_component_id(value)
}

fn is_valid_component_id(value: &str) -> bool {
    let Some((family, identifier)) = value.split_once(':') else {
        return false;
    };
    !family.is_empty()
        && !identifier.is_empty()
        && family
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '_')
        && identifier.chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '_' || character == '-'
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VisitState {
    Visiting,
    Visited,
}

fn find_signal_cycle(graph: &BTreeMap<SignalId, BTreeSet<SignalId>>) -> Option<Vec<SignalId>> {
    let mut states = BTreeMap::new();
    let mut stack = Vec::new();

    for signal_id in graph.keys() {
        if states.get(signal_id) == Some(&VisitState::Visited) {
            continue;
        }
        if let Some(cycle) = visit_signal(signal_id, graph, &mut states, &mut stack) {
            return Some(cycle);
        }
    }

    None
}

fn visit_signal(
    signal_id: &SignalId,
    graph: &BTreeMap<SignalId, BTreeSet<SignalId>>,
    states: &mut BTreeMap<SignalId, VisitState>,
    stack: &mut Vec<SignalId>,
) -> Option<Vec<SignalId>> {
    match states.get(signal_id) {
        Some(VisitState::Visited) => return None,
        Some(VisitState::Visiting) => {
            let start = stack
                .iter()
                .position(|stacked_id| stacked_id == signal_id)
                .unwrap_or(0);
            let mut cycle = stack[start..].to_vec();
            cycle.push(signal_id.clone());
            return Some(cycle);
        }
        None => {}
    }

    states.insert(signal_id.clone(), VisitState::Visiting);
    stack.push(signal_id.clone());

    if let Some(dependencies) = graph.get(signal_id) {
        for dependency in dependencies {
            if graph.contains_key(dependency)
                && let Some(cycle) = visit_signal(dependency, graph, states, stack)
            {
                return Some(cycle);
            }
        }
    }

    stack.pop();
    states.insert(signal_id.clone(), VisitState::Visited);
    None
}

#[cfg(test)]
mod tests;
