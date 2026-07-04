use anyhow::{Result, anyhow, bail};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CliArgs {
    pub(crate) config_path: PathBuf,
}

impl CliArgs {
    pub(crate) fn parse(args: impl IntoIterator<Item = String>) -> Result<Self> {
        let mut config_path = None;
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--config" => {
                    let Some(path) = args.next() else {
                        bail!("--config requires a path");
                    };
                    config_path = Some(PathBuf::from(path));
                }
                "--help" | "-h" => bail!("usage: strategy_simulation_replay --config <PATH>"),
                unknown => bail!("unknown argument {unknown}"),
            }
        }

        Ok(Self {
            config_path: config_path.ok_or_else(|| {
                anyhow!(
                    "missing --config <PATH>\nusage: strategy_simulation_replay --config <PATH>"
                )
            })?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_config_arg() {
        assert_eq!(
            CliArgs::parse(["--config".to_owned(), "sim.json".to_owned()]).unwrap(),
            CliArgs {
                config_path: PathBuf::from("sim.json"),
            }
        );
    }
}
