use algo_mm_config::RuntimeConfig;
use algo_mm_runtime::{
    RuntimeBuildError, build_kuru_runner_with_prod_strategy_id, open_post_trade_sink,
};
use algo_mm_valuation::SignalRegistry;
use algo_mm_venues::kuru::{
    KuruCancelOrderRequest, KuruClientError, KuruExecutionClient, KuruIocOrderRequest,
    KuruLimitOrderRequest, KuruModifyOrderRequest, KuruOrderEvent,
};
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
                "--validate-only" => set_mode(&mut mode, CliMode::ValidateOnly)?,
                "--dry-run" => set_mode(&mut mode, CliMode::DryRun)?,
                "--help" | "-h" => return Err(CliError::Usage(usage().to_owned())),
                unknown => {
                    return Err(CliError::Usage(format!(
                        "unknown argument {unknown}\n{}",
                        usage()
                    )));
                }
            }
        }

        Ok(Self {
            config_path: config_path
                .ok_or_else(|| CliError::Usage(format!("missing --config <PATH>\n{}", usage())))?,
            mode: mode.ok_or_else(|| {
                CliError::Usage(format!(
                    "choose exactly one mode: --validate-only or --dry-run\n{}",
                    usage()
                ))
            })?,
            prod_strategy_id,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CliMode {
    ValidateOnly,
    DryRun,
}

fn set_mode(mode: &mut Option<CliMode>, next: CliMode) -> Result<(), CliError> {
    if mode.replace(next).is_some() {
        return Err(CliError::Usage(
            "choose only one mode: --validate-only or --dry-run".to_owned(),
        ));
    }
    Ok(())
}

fn usage() -> &'static str {
    "usage: algo_mm_bot --config <PATH> [--prod-strategy-id ID] (--validate-only | --dry-run)"
}

#[derive(Debug)]
enum CliError {
    Usage(String),
    Io(std::io::Error),
    Config(algo_mm_config::ConfigError),
    Build(RuntimeBuildError),
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usage(message) => message.fmt(f),
            Self::Io(error) => error.fmt(f),
            Self::Config(error) => error.fmt(f),
            Self::Build(error) => error.fmt(f),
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
}
