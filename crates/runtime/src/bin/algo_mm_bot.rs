use algo_mm_config::RuntimeConfig;
use algo_mm_core::{InstrumentId, VenueOrderId};
use algo_mm_market_data::live_consume::{
    EnvelopeMeta, NatsClient, market_data_subject_for_instrument, parse_market_data_envelope,
};
use algo_mm_market_data::live_publish::nats_addr_from_url;
use algo_mm_runtime::{
    KuruRuntime, RuntimeBuildError, build_kuru_runner_with_prod_strategy_id, open_post_trade_sink,
};
use algo_mm_valuation::SignalRegistry;
use algo_mm_venues::kuru::{
    KuruCancelOrderRequest, KuruClientError, KuruExecutionClient, KuruIocOrderRequest,
    KuruLimitOrderRequest, KuruModifyOrderRequest, KuruOrderEvent, KuruTradeSideMode,
};
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};
use std::env;
use std::fmt;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    match run(env::args().skip(1)) {
        Ok(message) => {
            println!("{message}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: impl IntoIterator<Item = String>) -> Result<String, CliError> {
    let args = CliArgs::parse(args)?;
    let config = read_config(&args.config_path)?;

    match args.mode {
        CliMode::ValidateOnly => Ok(format!(
            "valid runtime config: {}",
            args.config_path.to_string_lossy()
        )),
        CliMode::DryRun => {
            let sink = open_post_trade_sink(&config)?;
            let _runner = build_kuru_runner_with_prod_strategy_id(
                &config,
                NoopKuruClient,
                sink,
                &SignalRegistry::with_builtins(),
                args.prod_strategy_id,
            )?;
            Ok(format!(
                "dry-run runtime assembled: {}",
                args.config_path.to_string_lossy()
            ))
        }
        CliMode::ShadowLive(settings) => {
            run_shadow_live(&config, &args.config_path, args.prod_strategy_id, settings)
        }
    }
}

fn read_config(path: &PathBuf) -> Result<RuntimeConfig, CliError> {
    let input = fs::read_to_string(path)?;
    Ok(RuntimeConfig::from_json(&input)?)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CliArgs {
    config_path: PathBuf,
    mode: CliMode,
    prod_strategy_id: u64,
}

impl CliArgs {
    fn parse(args: impl IntoIterator<Item = String>) -> Result<Self, CliError> {
        let mut config_path = None;
        let mut mode = None;
        let mut prod_strategy_id = 0;
        let mut nats_label = env::var("NATS_URL")
            .or_else(|_| env::var("NATS_ADDR"))
            .unwrap_or_else(|_| "nats://127.0.0.1:4222".to_owned());
        let mut subjects = Vec::new();
        let mut max_messages = None;
        let mut status_every_messages = 1_000;
        let mut args = args.into_iter();

        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--config" => {
                    let Some(path) = args.next() else {
                        return Err(CliError::Usage("--config requires a path".to_owned()));
                    };
                    config_path = Some(PathBuf::from(path));
                }
                "--prod-strategy-id" => {
                    let Some(value) = args.next() else {
                        return Err(CliError::Usage(
                            "--prod-strategy-id requires an unsigned integer".to_owned(),
                        ));
                    };
                    prod_strategy_id = value.parse::<u64>().map_err(|_| {
                        CliError::Usage(
                            "--prod-strategy-id requires an unsigned integer".to_owned(),
                        )
                    })?;
                }
                "--nats-url" | "--nats-addr" => {
                    let Some(value) = args.next() else {
                        return Err(CliError::Usage(format!(
                            "{arg} requires a URL or host:port"
                        )));
                    };
                    nats_label = value;
                }
                "--subject" => {
                    let Some(value) = args.next() else {
                        return Err(CliError::Usage("--subject requires a subject".to_owned()));
                    };
                    subjects.push(value);
                }
                "--clear-subjects" => subjects.clear(),
                "--max-messages" => {
                    let Some(value) = args.next() else {
                        return Err(CliError::Usage(
                            "--max-messages requires an unsigned integer".to_owned(),
                        ));
                    };
                    max_messages = Some(value.parse::<u64>().map_err(|_| {
                        CliError::Usage("--max-messages requires an unsigned integer".to_owned())
                    })?);
                }
                "--status-every-messages" => {
                    let Some(value) = args.next() else {
                        return Err(CliError::Usage(
                            "--status-every-messages requires an unsigned integer".to_owned(),
                        ));
                    };
                    status_every_messages = value.parse::<u64>().map_err(|_| {
                        CliError::Usage(
                            "--status-every-messages requires an unsigned integer".to_owned(),
                        )
                    })?;
                }
                "--validate-only" => set_mode(&mut mode, CliMode::ValidateOnly)?,
                "--dry-run" => set_mode(&mut mode, CliMode::DryRun)?,
                "--shadow-live" => set_mode(
                    &mut mode,
                    CliMode::ShadowLive(ShadowLiveSettings::default()),
                )?,
                "--help" | "-h" => return Err(CliError::Usage(usage().to_owned())),
                unknown => {
                    return Err(CliError::Usage(format!(
                        "unknown argument {unknown}\n{}",
                        usage()
                    )));
                }
            }
        }

        if matches!(mode, Some(CliMode::ShadowLive(_))) {
            let nats_addr = nats_addr_from_url(&nats_label).map_err(|error| {
                CliError::Usage(format!("invalid NATS address {nats_label}: {error}"))
            })?;
            mode = Some(CliMode::ShadowLive(ShadowLiveSettings {
                nats_label,
                nats_addr,
                subjects,
                max_messages,
                status_every_messages,
            }));
        }

        Ok(Self {
            config_path: config_path
                .ok_or_else(|| CliError::Usage(format!("missing --config <PATH>\n{}", usage())))?,
            mode: mode.ok_or_else(|| {
                CliError::Usage(format!(
                    "choose exactly one mode: --validate-only, --dry-run, or --shadow-live\n{}",
                    usage()
                ))
            })?,
            prod_strategy_id,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum CliMode {
    ValidateOnly,
    DryRun,
    ShadowLive(ShadowLiveSettings),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ShadowLiveSettings {
    nats_label: String,
    nats_addr: String,
    subjects: Vec<String>,
    max_messages: Option<u64>,
    status_every_messages: u64,
}

fn set_mode(mode: &mut Option<CliMode>, next: CliMode) -> Result<(), CliError> {
    if mode.replace(next).is_some() {
        return Err(CliError::Usage(
            "choose only one mode: --validate-only, --dry-run, or --shadow-live".to_owned(),
        ));
    }
    Ok(())
}

fn usage() -> &'static str {
    "usage: algo_mm_bot --config <PATH> [--prod-strategy-id ID] (--validate-only | --dry-run | --shadow-live [--nats-url URL] [--subject SUBJECT]... [--max-messages N])"
}

#[derive(Debug)]
enum CliError {
    Usage(String),
    Io(std::io::Error),
    Config(algo_mm_config::ConfigError),
    Build(RuntimeBuildError),
    Shadow(String),
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usage(message) => message.fmt(f),
            Self::Io(error) => error.fmt(f),
            Self::Config(error) => error.fmt(f),
            Self::Build(error) => error.fmt(f),
            Self::Shadow(message) => message.fmt(f),
        }
    }
}

impl From<std::io::Error> for CliError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<algo_mm_config::ConfigError> for CliError {
    fn from(error: algo_mm_config::ConfigError) -> Self {
        Self::Config(error)
    }
}

impl From<RuntimeBuildError> for CliError {
    fn from(error: RuntimeBuildError) -> Self {
        Self::Build(error)
    }
}

fn run_shadow_live(
    config: &RuntimeConfig,
    config_path: &PathBuf,
    prod_strategy_id: u64,
    settings: ShadowLiveSettings,
) -> Result<String, CliError> {
    let sink = open_post_trade_sink(config)?;
    let subjects = shadow_subjects(config, &settings.subjects)?;
    let mut runtime = KuruRuntime::from_config_with_prod_strategy_id(
        config,
        ShadowKuruClient::default(),
        sink,
        &SignalRegistry::with_builtins(),
        KuruTradeSideMode::MakerOrder,
        prod_strategy_id,
    )?;

    if settings.max_messages == Some(0) {
        return Ok(format!(
            "shadow-live runtime assembled: {} subjects={}",
            config_path.to_string_lossy(),
            subjects.join(",")
        ));
    }

    println!(
        "shadow-live connecting to {} subscribed to {}",
        settings.nats_label,
        subjects.join(",")
    );
    let mut client = NatsClient::connect(&settings.nats_addr, "algo-mm-shadow-bot", &subjects)
        .map_err(|error| CliError::Shadow(format!("{error:#}")))?;
    let mut stats = ShadowLiveStats::default();

    loop {
        let message = client
            .next_message()
            .map_err(|error| CliError::Shadow(format!("{error:#}")))?;
        stats.messages += 1;

        match parse_market_data_envelope(&message.payload) {
            Ok(Some(envelope)) => {
                stats.record_meta(&envelope.meta);
                if let Some(packet) = envelope.packet {
                    stats.packets += 1;
                    let cycles = runtime
                        .on_market_data_packet(packet)
                        .map_err(|error| CliError::Shadow(format!("{error:?}")))?;
                    stats.record_market_cycles(&cycles);
                    drain_shadow_venue(&mut runtime, &mut stats)?;
                }
            }
            Ok(None) => stats.heartbeats += 1,
            Err(error) => {
                stats.bad_envelopes += 1;
                eprintln!(
                    "failed to parse market data envelope on {}: {error:#}",
                    message.subject
                );
            }
        }

        if settings.status_every_messages > 0
            && stats
                .messages
                .is_multiple_of(settings.status_every_messages)
        {
            println!("{}", stats.status_line());
        }

        if settings
            .max_messages
            .is_some_and(|max_messages| stats.messages >= max_messages)
        {
            return Ok(stats.status_line());
        }
    }
}

fn drain_shadow_venue(
    runtime: &mut KuruRuntime<ShadowKuruClient, algo_mm_runtime::RuntimeJsonlPostTradeSink>,
    stats: &mut ShadowLiveStats,
) -> Result<(), CliError> {
    loop {
        let cycles = runtime
            .poll_venue()
            .map_err(|error| CliError::Shadow(format!("{error:?}")))?;
        if cycles.is_empty() {
            return Ok(());
        }
        stats.record_order_event_cycles(&cycles);
    }
}

fn shadow_subjects(
    config: &RuntimeConfig,
    configured_subjects: &[String],
) -> Result<Vec<String>, CliError> {
    if !configured_subjects.is_empty() {
        return Ok(configured_subjects.to_vec());
    }

    let mut subjects = Vec::new();
    for feed in &config.strategy.feeds {
        let Some(instrument) = feed.params.get("instrument").and_then(Value::as_str) else {
            return Err(CliError::Shadow(
                "strategy feed is missing string instrument".to_owned(),
            ));
        };
        subjects.push(market_data_subject_for_instrument(
            &InstrumentId::from(instrument),
            "default",
        ));
    }
    subjects.sort();
    subjects.dedup();
    if subjects.is_empty() {
        return Err(CliError::Shadow(
            "shadow-live requires at least one strategy feed or --subject".to_owned(),
        ));
    }
    Ok(subjects)
}

#[derive(Default)]
struct ShadowLiveStats {
    messages: u64,
    heartbeats: u64,
    bad_envelopes: u64,
    packets: u64,
    market_cycles: u64,
    order_event_cycles: u64,
    order_requests: u64,
    action_records: u64,
    fill_records: u64,
    last_event_ts_by_instrument: BTreeMap<String, u64>,
}

impl ShadowLiveStats {
    fn record_meta(&mut self, meta: &EnvelopeMeta) {
        if let Some(timestamp) = meta
            .event_ts_ns
            .or(meta.normalized_ts_ns)
            .or(meta.received_ts_ns)
            .or(meta.published_ts_ns)
        {
            self.last_event_ts_by_instrument
                .insert(meta.instrument.to_string(), timestamp);
        }
    }

    fn record_market_cycles(&mut self, cycles: &[algo_mm_strategy::StrategyEngineCycle]) {
        self.market_cycles += cycles.len() as u64;
        for cycle in cycles {
            self.order_requests += cycle.order_requests.len() as u64;
            self.action_records += cycle.action_records.len() as u64;
        }
    }

    fn record_order_event_cycles(
        &mut self,
        cycles: &[algo_mm_strategy::StrategyEngineOrderEventCycle],
    ) {
        self.order_event_cycles += cycles.len() as u64;
        for cycle in cycles {
            self.order_requests += cycle.order_requests.len() as u64;
            self.action_records += cycle.action_records.len() as u64;
            if cycle.fill_record.is_some() {
                self.fill_records += 1;
            }
        }
    }

    fn status_line(&self) -> String {
        let feeds = self
            .last_event_ts_by_instrument
            .iter()
            .map(|(instrument, timestamp)| format!("{instrument}:{timestamp}"))
            .collect::<Vec<_>>()
            .join(",");
        format!(
            "shadow-live messages={} packets={} heartbeats={} bad_envelopes={} market_cycles={} order_event_cycles={} order_requests={} action_records={} fills={} last_event_ts=[{}]",
            self.messages,
            self.packets,
            self.heartbeats,
            self.bad_envelopes,
            self.market_cycles,
            self.order_event_cycles,
            self.order_requests,
            self.action_records,
            self.fill_records,
            feeds
        )
    }
}

struct NoopKuruClient;

impl KuruExecutionClient for NoopKuruClient {
    fn submit_limit(&mut self, _request: KuruLimitOrderRequest) -> Result<(), KuruClientError> {
        Ok(())
    }

    fn submit_ioc(&mut self, _request: KuruIocOrderRequest) -> Result<(), KuruClientError> {
        Ok(())
    }

    fn modify_order(&mut self, _request: KuruModifyOrderRequest) -> Result<(), KuruClientError> {
        Ok(())
    }

    fn cancel_order(&mut self, _request: KuruCancelOrderRequest) -> Result<(), KuruClientError> {
        Ok(())
    }

    fn poll_events(&mut self) -> Vec<KuruOrderEvent> {
        Vec::new()
    }
}

#[derive(Default)]
struct ShadowKuruClient {
    next_venue_order_id: u64,
    events: VecDeque<KuruOrderEvent>,
}

impl ShadowKuruClient {
    fn next_venue_order_id(&mut self) -> VenueOrderId {
        self.next_venue_order_id += 1;
        VenueOrderId::from(format!("shadow-{}", self.next_venue_order_id))
    }
}

impl KuruExecutionClient for ShadowKuruClient {
    fn submit_limit(&mut self, request: KuruLimitOrderRequest) -> Result<(), KuruClientError> {
        let venue_order_id = self.next_venue_order_id();
        self.events.push_back(KuruOrderEvent::Accepted {
            timestamp: request.timestamp,
            client_order_id: request.client_order_id,
            venue_order_id,
        });
        Ok(())
    }

    fn submit_ioc(&mut self, request: KuruIocOrderRequest) -> Result<(), KuruClientError> {
        let venue_order_id = self.next_venue_order_id();
        let timestamp = request.timestamp;
        let client_order_id = request.client_order_id;
        self.events.push_back(KuruOrderEvent::Accepted {
            timestamp,
            client_order_id: client_order_id.clone(),
            venue_order_id,
        });
        self.events.push_back(KuruOrderEvent::Expired {
            timestamp,
            client_order_id,
        });
        Ok(())
    }

    fn modify_order(&mut self, request: KuruModifyOrderRequest) -> Result<(), KuruClientError> {
        self.events.push_back(KuruOrderEvent::ModifyAccepted {
            timestamp: request.timestamp,
            client_order_id: request.client_order_id,
            price: request.price,
            quantity: request.size,
        });
        Ok(())
    }

    fn cancel_order(&mut self, request: KuruCancelOrderRequest) -> Result<(), KuruClientError> {
        self.events.push_back(KuruOrderEvent::CancelAccepted {
            timestamp: request.timestamp,
            client_order_id: request.client_order_id,
        });
        Ok(())
    }

    fn poll_events(&mut self) -> Vec<KuruOrderEvent> {
        self.events.drain(..).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_validate_only_args() {
        assert_eq!(
            CliArgs::parse([
                "--config".to_owned(),
                "bot.json".to_owned(),
                "--validate-only".to_owned()
            ])
            .unwrap(),
            CliArgs {
                config_path: PathBuf::from("bot.json"),
                mode: CliMode::ValidateOnly,
                prod_strategy_id: 0,
            }
        );
    }

    #[test]
    fn parses_dry_run_args() {
        assert_eq!(
            CliArgs::parse([
                "--dry-run".to_owned(),
                "--config".to_owned(),
                "bot.json".to_owned(),
            ])
            .unwrap(),
            CliArgs {
                config_path: PathBuf::from("bot.json"),
                mode: CliMode::DryRun,
                prod_strategy_id: 0,
            }
        );
    }

    #[test]
    fn parses_prod_strategy_id() {
        assert_eq!(
            CliArgs::parse([
                "--dry-run".to_owned(),
                "--prod-strategy-id".to_owned(),
                "42".to_owned(),
                "--config".to_owned(),
                "bot.json".to_owned(),
            ])
            .unwrap(),
            CliArgs {
                config_path: PathBuf::from("bot.json"),
                mode: CliMode::DryRun,
                prod_strategy_id: 42,
            }
        );
    }

    #[test]
    fn parses_shadow_live_args_after_mode_flag() {
        assert_eq!(
            CliArgs::parse([
                "--config".to_owned(),
                "bot.json".to_owned(),
                "--shadow-live".to_owned(),
                "--nats-url".to_owned(),
                "nats://localhost:4223".to_owned(),
                "--subject".to_owned(),
                "md.kuru.xaut0usdc.default".to_owned(),
                "--max-messages".to_owned(),
                "10".to_owned(),
                "--status-every-messages".to_owned(),
                "5".to_owned(),
            ])
            .unwrap(),
            CliArgs {
                config_path: PathBuf::from("bot.json"),
                mode: CliMode::ShadowLive(ShadowLiveSettings {
                    nats_label: "nats://localhost:4223".to_owned(),
                    nats_addr: "localhost:4223".to_owned(),
                    subjects: vec!["md.kuru.xaut0usdc.default".to_owned()],
                    max_messages: Some(10),
                    status_every_messages: 5,
                }),
                prod_strategy_id: 0,
            }
        );
    }

    #[test]
    fn derives_shadow_subjects_from_strategy_feeds() {
        let config = RuntimeConfig::from_json(runtime_config_json()).unwrap();

        assert_eq!(
            shadow_subjects(&config, &[]).unwrap(),
            vec![
                "md.binance.xautusdtp.default".to_owned(),
                "md.kuru.xaut0usdc.default".to_owned(),
                "md.okx.xauusdtp.default".to_owned(),
            ]
        );
    }

    #[test]
    fn shadow_client_accepts_submits_and_cancels_locally() {
        let mut client = ShadowKuruClient::default();
        client
            .submit_limit(KuruLimitOrderRequest {
                timestamp: 10,
                client_order_id: "client-1".into(),
                instrument: "KURU.XAUT0USDC".into(),
                market_address: "0xmarket".to_owned(),
                side: algo_mm_core::Side::Buy,
                is_buy: true,
                price: 1.0,
                size: 2.0,
                post_only: true,
            })
            .unwrap();

        assert_eq!(
            client.poll_events(),
            vec![KuruOrderEvent::Accepted {
                timestamp: 10,
                client_order_id: "client-1".into(),
                venue_order_id: "shadow-1".into(),
            }]
        );

        client
            .cancel_order(KuruCancelOrderRequest {
                timestamp: 11,
                client_order_id: "client-1".into(),
                venue_order_id: "shadow-1".into(),
                instrument: "KURU.XAUT0USDC".into(),
                market_address: "0xmarket".to_owned(),
                side: algo_mm_core::Side::Buy,
                is_buy: true,
            })
            .unwrap();

        assert_eq!(
            client.poll_events(),
            vec![KuruOrderEvent::CancelAccepted {
                timestamp: 11,
                client_order_id: "client-1".into(),
            }]
        );
    }

    #[test]
    fn rejects_missing_mode() {
        let error = CliArgs::parse(["--config".to_owned(), "bot.json".to_owned()]).unwrap_err();

        assert!(error.to_string().contains("choose exactly one mode"));
    }

    #[test]
    fn rejects_conflicting_modes() {
        let error = CliArgs::parse([
            "--config".to_owned(),
            "bot.json".to_owned(),
            "--validate-only".to_owned(),
            "--dry-run".to_owned(),
        ])
        .unwrap_err();

        assert!(error.to_string().contains("choose only one mode"));
    }

    #[test]
    fn rejects_invalid_prod_strategy_id() {
        let error = CliArgs::parse([
            "--config".to_owned(),
            "bot.json".to_owned(),
            "--dry-run".to_owned(),
            "--prod-strategy-id".to_owned(),
            "prod".to_owned(),
        ])
        .unwrap_err();

        assert!(
            error
                .to_string()
                .contains("--prod-strategy-id requires an unsigned integer")
        );
    }

    fn runtime_config_json() -> &'static str {
        r#"
        {
          "strategy_id": "Strategy:test",
          "default_tick_size": 0.000001,
          "pnl_valuation": "Midpoint:fair",
          "venue": {
            "type": "Kuru",
            "instrument": "KURU.XAUT0USDC",
            "market_address": "0xmarket",
            "symbol": "XAUT0_USDC",
            "limit_post_only": true,
            "ioc_fill_or_kill": false,
            "ioc_use_margin": false
          },
          "strategy": {
            "actors": [
              {
                "id": "Quoter:q",
                "type": "Quoter",
                "valuation": "Midpoint:fair",
                "instrument": "KURU.XAUT0USDC",
                "quantity": 0.05,
                "max_position": 0.4,
                "baseline_edge_bps": 2,
                "prop_skew_entry": 0.3,
                "prop_skew_exit": 0.15,
                "prop_maintain": 0.1,
                "price_change_mode": "cancel_and_submit"
              }
            ],
            "signals": [
              {
                "id": "Midpoint:fair",
                "type": "Midpoint",
                "instrument": "KURU.XAUT0USDC"
              }
            ],
            "feeds": [
              {"instrument": "KURU.XAUT0USDC"},
              {"instrument": "OKX.XAUUSDTP"},
              {"instrument": "BINANCE.XAUTUSDTP"}
            ],
            "starting_position": 0,
            "pnl_valuation": "Midpoint:fair",
            "pnl_monitor_params": {
              "drawdown_reduce": 500,
              "drawdown_shutdown": 1000
            }
          },
          "post_trade": {
            "jsonl_path": "target/test-post-trade.jsonl"
          }
        }
        "#
    }
}
