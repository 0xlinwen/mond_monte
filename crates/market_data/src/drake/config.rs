use super::*;

#[derive(Clone)]
pub(super) struct Config {
    pub(super) http_rpc_url: String,
    pub(super) ws_rpc_url: String,
    pub(super) clickhouse_url: Option<String>,
    pub(super) data_dir: PathBuf,
    pub(super) checkpoint_path: PathBuf,
    pub(super) trading_address: Address20,
    pub(super) common_helper_address: Address20,
    pub(super) platform_manager_address: Address20,
    pub(super) confirmations: u64,
    pub(super) start_block: Option<u64>,
    pub(super) end_block: Option<u64>,
    pub(super) write_start_ns: Option<i64>,
    pub(super) write_end_ns: Option<i64>,
    pub(super) rpc_timeout_secs: u64,
    pub(super) rpc_log_block_span: u64,
    pub(super) snapshot_depth: u64,
    pub(super) avro_codec: AvroCodecChoice,
    pub(super) segment_duration: Option<Duration>,
    pub(super) markets: Vec<MarketConfigSpec>,
}

impl Config {
    pub(super) fn from_env() -> Result<Self> {
        let file_config = DrakeMarketDataConfigFile::load_from_env()?;
        let http_rpc_url = env_var_any(&["RPC_URL", "HTTP_RPC_URL"])
            .unwrap_or_else(|| "https://rpc.monad.xyz".to_string());
        let ws_rpc_url = env_var_any(&["RPC_WEBSOCKET_URL", "WS_RPC_URL", "ws_rpc_url"])
            .unwrap_or_else(|| "wss://rpc.monad.xyz".to_string());
        let clickhouse_url = env::var("CLICKHOUSE_URL").ok();
        let market_data_root = env_var_any(&["MARKET_DATA_ROOT", "DATA_DIR"])
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("data"));
        let data_dir = market_data_root.join(DRAKE_DATA_DIR_NAME);

        let contracts = file_config.contracts.unwrap_or_default();
        let trading_address = env_var_any(&["DRAKE_TRADING_ADDRESS", "TRADING_ADDRESS"])
            .or(contracts.trading)
            .unwrap_or_else(|| DEFAULT_TRADING_ADDRESS.to_string());
        let common_helper_address =
            env_var_any(&["DRAKE_COMMON_HELPER_ADDRESS", "COMMON_HELPER_ADDRESS"])
                .or(contracts.common_helper)
                .unwrap_or_else(|| DEFAULT_COMMON_HELPER_ADDRESS.to_string());
        let platform_manager_address =
            env_var_any(&["DRAKE_PLATFORM_MANAGER_ADDRESS", "PLATFORM_MANAGER_ADDRESS"])
                .or(contracts.platform_manager)
                .unwrap_or_else(|| DEFAULT_PLATFORM_MANAGER_ADDRESS.to_string());

        let confirmations = env::var("CONFIRMATIONS")
            .ok()
            .map(|v| v.parse())
            .transpose()
            .context("invalid CONFIRMATIONS")?
            .unwrap_or(3);
        let start_block = env::var("START_BLOCK")
            .ok()
            .map(|v| v.parse())
            .transpose()
            .context("invalid START_BLOCK")?;
        let end_block = env::var("END_BLOCK")
            .ok()
            .map(|v| v.parse())
            .transpose()
            .context("invalid END_BLOCK")?;
        let write_start_ns = env::var("WRITE_START_NS")
            .ok()
            .map(|v| v.parse())
            .transpose()
            .context("invalid WRITE_START_NS")?;
        let write_end_ns = env::var("WRITE_END_NS")
            .ok()
            .map(|v| v.parse())
            .transpose()
            .context("invalid WRITE_END_NS")?;
        let rpc_timeout_secs = env::var("RPC_TIMEOUT_SECS")
            .ok()
            .map(|v| v.parse())
            .transpose()
            .context("invalid RPC_TIMEOUT_SECS")?
            .unwrap_or(30);
        let rpc_log_block_span = env::var("RPC_LOG_BLOCK_SPAN")
            .ok()
            .map(|v| v.parse())
            .transpose()
            .context("invalid RPC_LOG_BLOCK_SPAN")?
            .unwrap_or(100);
        let snapshot_depth = env::var("DRAKE_SNAPSHOT_DEPTH")
            .ok()
            .map(|v| v.parse())
            .transpose()
            .context("invalid DRAKE_SNAPSHOT_DEPTH")?
            .unwrap_or(200);
        let avro_codec = env::var("AVRO_CODEC")
            .ok()
            .map(|v| AvroCodecChoice::parse(&v))
            .transpose()?
            .unwrap_or(AvroCodecChoice::Zstandard);
        let segment_duration = parse_segment_duration_env()?;
        let checkpoint_path = env::var("CHECKPOINT_PATH")
            .ok()
            .map(PathBuf::from)
            .map(|path| resolve_data_path(&data_dir, path))
            .unwrap_or_else(|| default_checkpoint_path(&data_dir));
        let markets = parse_market_specs(file_config.markets)?;

        let config = Self {
            http_rpc_url,
            ws_rpc_url,
            clickhouse_url,
            data_dir,
            checkpoint_path,
            trading_address: parse_address(&trading_address)?,
            common_helper_address: parse_address(&common_helper_address)?,
            platform_manager_address: parse_address(&platform_manager_address)?,
            confirmations,
            start_block,
            end_block,
            write_start_ns,
            write_end_ns,
            rpc_timeout_secs,
            rpc_log_block_span,
            snapshot_depth,
            avro_codec,
            segment_duration,
            markets,
        };
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
        if self.markets.is_empty() {
            bail!("Drake config must contain at least one market");
        }
        if self.rpc_log_block_span == 0 {
            bail!("RPC_LOG_BLOCK_SPAN must be greater than zero");
        }
        if let (Some(start), Some(end)) = (self.start_block, self.end_block) {
            if start > end {
                bail!("START_BLOCK must be <= END_BLOCK");
            }
        }
        if self.start_block.is_some() && self.end_block.is_none() {
            bail!("START_BLOCK requires END_BLOCK; live Drake capture resumes from checkpoint");
        }
        if let (Some(start), Some(end)) = (self.write_start_ns, self.write_end_ns) {
            if start >= end {
                bail!("WRITE_START_NS must be < WRITE_END_NS");
            }
        }
        Ok(())
    }
}

#[derive(Clone)]
pub(super) struct MarketConfigSpec {
    pub(super) id: u64,
    pub(super) symbol: String,
    pub(super) order_book_address: Option<Address20>,
    pub(super) price_scale: Option<Scale>,
    pub(super) size_scale: Option<Scale>,
}

#[derive(Clone)]
pub(super) struct MarketConfig {
    pub(super) id: u64,
    pub(super) symbol: String,
    pub(super) order_book_address: Address20,
    pub(super) price_scale: Scale,
    pub(super) size_scale: Scale,
}

#[derive(Default, Deserialize)]
struct DrakeMarketDataConfigFile {
    #[serde(default)]
    contracts: Option<DrakeContractsConfig>,
    #[serde(default)]
    markets: Vec<DrakeMarketDataConfigMarket>,
}

impl DrakeMarketDataConfigFile {
    fn load_from_env() -> Result<Self> {
        let Some(path) =
            env_var_any(&["DRAKE_MARKET_DATA_CONFIG", "MARKET_DATA_CONFIG"]).map(PathBuf::from)
        else {
            return Ok(Self::default());
        };
        let raw = fs::read_to_string(&path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        serde_json::from_str(&raw).with_context(|| format!("failed to parse {}", path.display()))
    }
}

#[derive(Default, Deserialize)]
struct DrakeContractsConfig {
    #[serde(default)]
    trading: Option<String>,
    #[serde(default, alias = "commonHelper")]
    common_helper: Option<String>,
    #[serde(default, alias = "platformManager")]
    platform_manager: Option<String>,
}

#[derive(Deserialize)]
struct DrakeMarketDataConfigMarket {
    #[serde(
        alias = "market_id",
        alias = "marketId",
        alias = "inst_id",
        alias = "instId"
    )]
    id: u64,
    symbol: String,
    #[serde(default, alias = "orderBookAddress")]
    order_book_address: Option<String>,
    #[serde(default, alias = "priceScale")]
    price_scale: Option<String>,
    #[serde(default, alias = "priceScaleNumerator")]
    price_scale_numerator: Option<String>,
    #[serde(default, alias = "priceScaleDenominator")]
    price_scale_denominator: Option<String>,
    #[serde(default, alias = "priceDecimals")]
    price_decimals: Option<u32>,
    #[serde(default, alias = "sizeScale")]
    size_scale: Option<String>,
    #[serde(default, alias = "sizeScaleNumerator")]
    size_scale_numerator: Option<String>,
    #[serde(default, alias = "sizeScaleDenominator")]
    size_scale_denominator: Option<String>,
    #[serde(default, alias = "sizeDecimals")]
    size_decimals: Option<u32>,
}

fn parse_market_specs(markets: Vec<DrakeMarketDataConfigMarket>) -> Result<Vec<MarketConfigSpec>> {
    markets
        .into_iter()
        .map(|market| {
            Ok(MarketConfigSpec {
                id: market.id,
                symbol: market.symbol,
                order_book_address: market
                    .order_book_address
                    .as_deref()
                    .map(parse_address)
                    .transpose()?,
                price_scale: parse_scale(
                    "price",
                    market.price_scale.as_deref(),
                    market.price_scale_numerator.as_deref(),
                    market.price_scale_denominator.as_deref(),
                    market.price_decimals,
                )?,
                size_scale: parse_scale(
                    "size",
                    market.size_scale.as_deref(),
                    market.size_scale_numerator.as_deref(),
                    market.size_scale_denominator.as_deref(),
                    market.size_decimals,
                )?,
            })
        })
        .collect()
}

fn parse_scale(
    label: &str,
    scale: Option<&str>,
    numerator: Option<&str>,
    denominator: Option<&str>,
    decimals: Option<u32>,
) -> Result<Option<Scale>> {
    if let Some(scale) = scale {
        if numerator.is_some() || denominator.is_some() || decimals.is_some() {
            bail!("Drake {label}_scale cannot be combined with numerator/denominator/decimals");
        }
        return Ok(Some(Scale::from_denominator(parse_decimal_biguint(
            scale,
        )?)?));
    }
    if numerator.is_some() || denominator.is_some() {
        let numerator = numerator
            .map(parse_decimal_biguint)
            .transpose()?
            .unwrap_or_else(|| BigUint::from(1u64));
        let denominator = denominator
            .map(parse_decimal_biguint)
            .transpose()?
            .with_context(|| format!("Drake {label}_scale_denominator missing"))?;
        return Ok(Some(Scale::new(numerator, denominator)?));
    }
    if let Some(decimals) = decimals {
        return Ok(Some(Scale::from_denominator(
            BigUint::from(10u32).pow(decimals),
        )?));
    }
    Ok(None)
}

#[derive(Clone, Copy)]
pub(super) enum AvroCodecChoice {
    Null,
    Deflate,
    Zstandard,
}

impl AvroCodecChoice {
    fn parse(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "null" => Ok(Self::Null),
            "deflate" => Ok(Self::Deflate),
            "zstandard" | "zstd" => Ok(Self::Zstandard),
            other => bail!("unsupported AVRO_CODEC {other}"),
        }
    }

    pub(super) fn codec(self) -> Codec {
        match self {
            Self::Null => Codec::Null,
            Self::Deflate => Codec::Deflate,
            Self::Zstandard => Codec::Zstandard(Default::default()),
        }
    }
}
