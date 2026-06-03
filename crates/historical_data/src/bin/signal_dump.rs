use algo_mm_config::{DataCaptureConfig, SamplerConfig};
use algo_mm_core::{InstrumentId, Side, SignalId, Timestamp};
use algo_mm_feed::{BlockchainAttrs, BookOrder, BookUpdate, FeedBookLevel, TradeUpdate};
use algo_mm_strategy::{BookSnapshot, MarketDataEngine, MarketDataEngineCycle, MarketDataPacket};
use algo_mm_valuation::{SignalRegistry, SignalValue};
use anyhow::{Context, Result, anyhow, bail};
use apache_avro::{Reader, types::Value as AvroValue};
use chrono::{DateTime, Datelike, TimeZone, Utc};
use num_bigint::BigInt;
use num_traits::ToPrimitive;
use serde::Deserialize;
use serde_json::Value as JsonValue;
use std::{
    collections::BTreeMap,
    env,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};

const THREE_HOURS_NS: i64 = 3 * 60 * 60 * 1_000_000_000;

fn main() -> Result<()> {
    dotenvy::dotenv().ok();

    let args = Args::parse(env::args().skip(1))?;
    let spec_json = args.read_spec()?;
    let config = DataCaptureConfig::from_json(&spec_json)?;
    let output_path = args
        .output_path
        .or_else(|| config.output_path.as_ref().map(PathBuf::from))
        .context("output_path is required in the spec or as --output-path")?;

    let mut engine = SignalDumpEngine::new(config, args.market_data_root, args.market_data_config)?;
    let csv = engine.run_csv()?;
    fs::write(&output_path, csv)
        .with_context(|| format!("failed to write {}", output_path.display()))?;
    Ok(())
}

#[derive(Default)]
struct Args {
    spec_path: Option<PathBuf>,
    output_path: Option<PathBuf>,
    market_data_root: Option<PathBuf>,
    market_data_config: Option<PathBuf>,
}

impl Args {
    fn parse<I>(mut args: I) -> Result<Self>
    where
        I: Iterator<Item = String>,
    {
        let mut parsed = Self::default();

        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--spec" => {
                    parsed.spec_path = Some(PathBuf::from(required_arg(&mut args, "--spec")?))
                }
                "--output-path" => {
                    parsed.output_path =
                        Some(PathBuf::from(required_arg(&mut args, "--output-path")?))
                }
                "--market-data-root" => {
                    parsed.market_data_root = Some(PathBuf::from(required_arg(
                        &mut args,
                        "--market-data-root",
                    )?))
                }
                "--market-data-config" => {
                    parsed.market_data_config = Some(PathBuf::from(required_arg(
                        &mut args,
                        "--market-data-config",
                    )?))
                }
                "--help" | "-h" => {
                    print_usage();
                    std::process::exit(0);
                }
                other => bail!("unknown argument {other}"),
            }
        }

        Ok(parsed)
    }

    fn read_spec(&self) -> Result<String> {
        if let Some(path) = &self.spec_path {
            return fs::read_to_string(path)
                .with_context(|| format!("failed to read spec {}", path.display()));
        }

        let mut input = String::new();
        io::stdin()
            .read_to_string(&mut input)
            .context("failed to read spec from stdin")?;
        Ok(input)
    }
}

fn required_arg<I>(args: &mut I, flag: &str) -> Result<String>
where
    I: Iterator<Item = String>,
{
    args.next()
        .ok_or_else(|| anyhow!("{flag} requires a value"))
}

fn print_usage() {
    eprintln!(
        "usage: signal_dump [--spec <PATH>] [--output-path <PATH>] [--market-data-root <PATH>] [--market-data-config <PATH>]"
    );
}

struct SignalDumpEngine {
    config: DataCaptureConfig,
    init_ns: Timestamp,
    end_ns: Timestamp,
    source: MarketDataSource,
    market_data: MarketDataEngine,
    data_capture: DataCaptureProcess,
}

impl SignalDumpEngine {
    fn new(
        config: DataCaptureConfig,
        market_data_root: Option<PathBuf>,
        market_data_config: Option<PathBuf>,
    ) -> Result<Self> {
        let output_format = config.output_format.as_deref().unwrap_or("csv");
        if output_format != "csv" {
            bail!("SignalDump currently supports csv output, got {output_format}");
        }

        let start_ns = required_timestamp_ns(config.start_ts.as_ref(), "start_ts")?;
        let end_ns = required_timestamp_ns(config.end_ts.as_ref(), "end_ts")?;
        let init_ns = match config.init_ts.as_ref() {
            Some(value) => required_timestamp_ns(Some(value), "init_ts")?,
            None => start_ns,
        };
        if init_ns > start_ns {
            bail!("init_ts must be <= start_ts");
        }
        if start_ns >= end_ns {
            bail!("start_ts must be < end_ts");
        }

        let registry = SignalRegistry::with_builtins();
        let instruments = feed_instruments_from_config(&config)?;
        let market_data =
            MarketDataEngine::from_signal_configs(&config.signals, instruments.clone(), &registry)?;
        let data_capture = DataCaptureProcess::new(&config, start_ns, end_ns)?;
        let source = MarketDataSource::new(market_data_root, market_data_config)?;

        Ok(Self {
            config,
            init_ns,
            end_ns,
            source,
            market_data,
            data_capture,
        })
    }

    fn run_csv(&mut self) -> Result<String> {
        for packet in self.load_packets()? {
            let cycle = self.market_data.on_packet(packet);
            self.data_capture
                .on_market_data_cycle(&cycle, &self.market_data);
            self.market_data.on_end_of_packet();
        }

        Ok(self.data_capture.to_csv())
    }

    fn load_packets(&self) -> Result<Vec<MarketDataPacket>> {
        let mut packets = Vec::new();
        let instruments = self.feed_instruments()?;

        for instrument in instruments {
            packets.extend(
                self.source
                    .load_packets(&instrument, self.init_ns, self.end_ns)?,
            );
        }
        Ok(packets)
    }

    fn feed_instruments(&self) -> Result<std::collections::BTreeSet<InstrumentId>> {
        feed_instruments_from_config(&self.config)
    }
}

fn feed_instruments_from_config(
    config: &DataCaptureConfig,
) -> Result<std::collections::BTreeSet<InstrumentId>> {
    let mut instruments = std::collections::BTreeSet::new();
    for feed in &config.feeds {
        match feed.params.get("instrument") {
            Some(JsonValue::String(instrument)) => {
                instruments.insert(InstrumentId::from(instrument.as_str()));
            }
            Some(_) => bail!("feeds[].instrument must be a string"),
            None => bail!("feeds[] missing instrument"),
        }
    }
    if instruments.is_empty() {
        bail!("feeds[] must include at least one instrument");
    }
    Ok(instruments)
}

struct DataCaptureProcess {
    start_ns: Timestamp,
    end_ns: Timestamp,
    samplers: Vec<SamplerNode>,
    signal_ids: Vec<SignalId>,
    columns: Vec<String>,
    rows: Vec<String>,
}

impl DataCaptureProcess {
    fn new(config: &DataCaptureConfig, start_ns: Timestamp, end_ns: Timestamp) -> Result<Self> {
        let samplers = config
            .samplers
            .iter()
            .map(SamplerNode::from_config)
            .collect::<Result<Vec<_>>>()?;
        if samplers.is_empty() {
            bail!("SignalDump requires at least one sampler");
        }

        let signals_by_id = config
            .signals
            .iter()
            .map(|signal| {
                let id = signal
                    .id
                    .clone()
                    .ok_or_else(|| anyhow!("validated signal missing id"))?;
                Ok((id, signal))
            })
            .collect::<Result<std::collections::BTreeMap<_, _>>>()?;
        let signal_ids = config.capture_signals.clone();
        let mut columns = vec!["timestamp".to_owned()];
        columns.extend(samplers.iter().map(|sampler| sampler.id.clone()));
        for id in &signal_ids {
            let signal = signals_by_id
                .get(id)
                .ok_or_else(|| anyhow!("capture signal {id} is not defined"))?;
            columns.push(signal_column(signal));
        }

        Ok(Self {
            start_ns,
            end_ns,
            samplers,
            signal_ids,
            columns,
            rows: Vec::new(),
        })
    }

    fn on_market_data_cycle(&mut self, cycle: &MarketDataEngineCycle, engine: &MarketDataEngine) {
        let timestamp_ns = cycle.timestamp();
        if timestamp_ns < self.start_ns || timestamp_ns >= self.end_ns {
            for sampler in &mut self.samplers {
                sampler.on_market_data_cycle(cycle);
            }
            return;
        }

        let mut sampler_fired = Vec::with_capacity(self.samplers.len());
        for sampler in &mut self.samplers {
            sampler_fired.push(sampler.on_market_data_cycle(cycle));
        }
        if sampler_fired.iter().any(|fired| *fired) {
            self.rows
                .push(self.csv_row(timestamp_ns, &sampler_fired, engine));
        }
    }

    fn to_csv(&self) -> String {
        let mut rows = Vec::with_capacity(self.rows.len() + 1);
        rows.push(self.columns.join(","));
        rows.extend(self.rows.iter().cloned());
        rows.join("\n") + "\n"
    }

    fn csv_row(
        &self,
        timestamp_ns: Timestamp,
        sampler_fired: &[bool],
        engine: &MarketDataEngine,
    ) -> String {
        let mut columns = vec![timestamp_ns.to_string()];
        columns.extend(
            sampler_fired
                .iter()
                .map(|fired| if *fired { "1" } else { "0" }.to_owned()),
        );
        for id in &self.signal_ids {
            columns.push(
                engine
                    .signal_snapshot(id)
                    .filter(|snapshot| snapshot.is_valid)
                    .map(|snapshot| format_signal_value(&snapshot.value))
                    .unwrap_or_default(),
            );
        }
        columns.join(",")
    }
}

struct SamplerNode {
    id: String,
    state: SamplerState,
}

enum SamplerState {
    Book(BookSamplerState),
    Trade(TradeSamplerState),
}

impl SamplerNode {
    fn from_config(config: &SamplerConfig) -> Result<Self> {
        let id = config
            .id
            .clone()
            .ok_or_else(|| anyhow!("sampler missing id"))?;
        let sampler_type = config
            .sampler_type
            .as_deref()
            .ok_or_else(|| anyhow!("sampler missing type"))?;
        let state = match sampler_type {
            "BookSampler" => SamplerState::Book(BookSamplerState::from_config(config)?),
            "TradeSampler" => SamplerState::Trade(TradeSamplerState::from_config(config)?),
            other => {
                bail!("SignalDump currently supports BookSampler and TradeSampler, got {other}")
            }
        };
        Ok(Self { id, state })
    }

    fn on_market_data_cycle(&mut self, cycle: &MarketDataEngineCycle) -> bool {
        match &mut self.state {
            SamplerState::Book(sampler) => sampler.on_market_data_cycle(cycle),
            SamplerState::Trade(sampler) => sampler.on_market_data_cycle(cycle),
        }
    }
}

#[derive(Clone)]
struct BookSamplerState {
    instrument: InstrumentId,
    mode: BookSamplerMode,
    last_bbo: Option<BookBbo>,
}

impl BookSamplerState {
    fn from_config(config: &SamplerConfig) -> Result<Self> {
        let sampler_type = config
            .sampler_type
            .as_deref()
            .ok_or_else(|| anyhow!("sampler missing type"))?;
        if sampler_type != "BookSampler" {
            bail!("SignalDump currently supports BookSampler, got {sampler_type}");
        }
        let instrument = string_param(config, "instrument")?.into();
        let bbo_price_only = config
            .params
            .get("bbo_price_only")
            .map(|value| {
                value
                    .as_bool()
                    .ok_or_else(|| anyhow!("BookSampler.bbo_price_only must be a boolean"))
            })
            .transpose()?
            .unwrap_or(false);
        let bbo_quantity_only = config
            .params
            .get("bbo_quantity_only")
            .map(|value| {
                value
                    .as_bool()
                    .ok_or_else(|| anyhow!("BookSampler.bbo_quantity_only must be a boolean"))
            })
            .transpose()?
            .unwrap_or(false);
        let mode = if bbo_price_only {
            BookSamplerMode::BboPrice
        } else if bbo_quantity_only {
            BookSamplerMode::BboPriceOrQuantity
        } else {
            BookSamplerMode::AnyBookUpdate
        };

        Ok(Self {
            instrument,
            mode,
            last_bbo: None,
        })
    }

    fn on_market_data_cycle(&mut self, cycle: &MarketDataEngineCycle) -> bool {
        let MarketDataEngineCycle::Book { update, .. } = cycle else {
            return false;
        };
        if update.feed.instrument() != &self.instrument {
            return false;
        }
        if self.mode == BookSamplerMode::AnyBookUpdate {
            return true;
        }

        let bbo = BookBbo {
            bid: update
                .feed
                .best_bid()
                .map(|level| (level.price, level.quantity)),
            ask: update
                .feed
                .best_ask()
                .map(|level| (level.price, level.quantity)),
        };
        let should_sample = match (&self.mode, &self.last_bbo) {
            (_, None) => true,
            (BookSamplerMode::BboPrice, Some(last_bbo)) => !last_bbo.same_prices(&bbo),
            (BookSamplerMode::BboPriceOrQuantity, Some(last_bbo)) => last_bbo != &bbo,
            (BookSamplerMode::AnyBookUpdate, Some(_)) => true,
        };
        self.last_bbo = Some(bbo);
        should_sample
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum BookSamplerMode {
    AnyBookUpdate,
    BboPrice,
    BboPriceOrQuantity,
}

#[derive(Clone, Debug, PartialEq)]
struct BookBbo {
    bid: Option<(f64, f64)>,
    ask: Option<(f64, f64)>,
}

impl BookBbo {
    fn same_prices(&self, other: &Self) -> bool {
        self.bid.map(|(price, _)| price) == other.bid.map(|(price, _)| price)
            && self.ask.map(|(price, _)| price) == other.ask.map(|(price, _)| price)
    }
}

#[derive(Clone)]
struct TradeSamplerState {
    instrument: InstrumentId,
    min_quantity: f64,
}

impl TradeSamplerState {
    fn from_config(config: &SamplerConfig) -> Result<Self> {
        let instrument = string_param(config, "instrument")?.into();
        let min_quantity = config
            .params
            .get("min_quantity")
            .map(|value| {
                value
                    .as_f64()
                    .ok_or_else(|| anyhow!("TradeSampler.min_quantity must be a number"))
            })
            .transpose()?
            .unwrap_or(0.0);
        if min_quantity < 0.0 || !min_quantity.is_finite() {
            bail!("TradeSampler.min_quantity must be non-negative and finite");
        }

        Ok(Self {
            instrument,
            min_quantity,
        })
    }

    fn on_market_data_cycle(&mut self, cycle: &MarketDataEngineCycle) -> bool {
        let MarketDataEngineCycle::Trade { update, .. } = cycle else {
            return false;
        };
        update.feed.instrument() == &self.instrument && update.update.size >= self.min_quantity
    }
}

fn string_param(config: &SamplerConfig, field: &str) -> Result<String> {
    match config.params.get(field) {
        Some(JsonValue::String(value)) => Ok(value.clone()),
        Some(_) => bail!("Sampler.{field} must be a string"),
        None => bail!("Sampler missing {field}"),
    }
}

struct MarketDataSource {
    market_data_root: PathBuf,
    market_data_config: Option<PathBuf>,
}

impl MarketDataSource {
    fn new(market_data_root: Option<PathBuf>, market_data_config: Option<PathBuf>) -> Result<Self> {
        let market_data_root = market_data_root
            .or_else(|| env_var_any(&["MARKET_DATA_ROOT", "DATA_DIR"]).map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("data"));
        Ok(Self {
            market_data_root,
            market_data_config,
        })
    }

    fn load_packets(
        &self,
        instrument: &InstrumentId,
        start_ns: Timestamp,
        end_ns: Timestamp,
    ) -> Result<Vec<MarketDataPacket>> {
        let (exchange, _) = instrument
            .as_str()
            .split_once('.')
            .ok_or_else(|| anyhow!("instrument must have exchange prefix: {instrument}"))?;
        match exchange {
            "KURU" => KuruHistoricalSource::new(self.market_data_config.clone())?.load_packets(
                &self.market_data_root,
                instrument,
                start_ns,
                end_ns,
            ),
            "HYPERLIQUID" => HyperliquidHistoricalSource::new(self.market_data_config.clone())?
                .load_packets(&self.market_data_root, instrument, start_ns, end_ns),
            "COINBASE" => CoinbaseHistoricalSource::new(self.market_data_config.clone())?
                .load_packets(&self.market_data_root, instrument, start_ns, end_ns),
            other => bail!("unsupported historical market data exchange {other}"),
        }
    }
}

struct KuruHistoricalSource {
    markets: Vec<KuruMarketConfig>,
}

impl KuruHistoricalSource {
    fn new(market_data_config: Option<PathBuf>) -> Result<Self> {
        let config = KuruMarketDataConfigFile::load(market_data_config)?;
        if config.markets.is_empty() {
            bail!("market data config must contain at least one market");
        }
        Ok(Self {
            markets: config
                .markets
                .into_iter()
                .map(|market| {
                    Ok(KuruMarketConfig {
                        symbol: market.symbol,
                        address: normalize_address(&market.address)?,
                    })
                })
                .collect::<Result<Vec<_>>>()?,
        })
    }

    fn load_packets(
        &self,
        market_data_root: &Path,
        instrument: &InstrumentId,
        start_ns: Timestamp,
        end_ns: Timestamp,
    ) -> Result<Vec<MarketDataPacket>> {
        let market = self.market_for_instrument(instrument)?;
        let start_ns_i64 = i64::try_from(start_ns).context("start_ts exceeds i64")?;
        let end_ns_i64 = i64::try_from(end_ns).context("end_ts exceeds i64")?;
        let seed_start_ns = start_ns_i64.saturating_sub(THREE_HOURS_NS);
        // Preserve Avro replay order: use one seed snapshot, then consume
        // incremental records in their file order without timestamp sorting.
        let seed_snapshot = self.latest_snapshot(
            market_data_root,
            &market.address,
            seed_start_ns,
            start_ns_i64,
        )?;
        let incremental_start_ns = seed_snapshot
            .as_ref()
            .map(|snapshot| snapshot.timestamp_ns)
            .unwrap_or(seed_start_ns);

        let mut book = KuruBookState::default();
        let mut packets = Vec::new();
        if let Some(raw_event) = seed_snapshot {
            packets.extend(book.apply_to_packets(
                raw_event.kind,
                raw_event.timestamp_ns,
                raw_event.blockchain_attrs,
                instrument.clone(),
            )?);
        }

        let mut raw_events = Vec::new();
        self.read_incrementals(
            market_data_root,
            &market.address,
            incremental_start_ns,
            end_ns_i64,
            &mut raw_events,
        )?;
        for raw_event in raw_events {
            let timestamp_ns = raw_event.timestamp_ns;
            packets.extend(book.apply_to_packets(
                raw_event.kind,
                timestamp_ns,
                raw_event.blockchain_attrs,
                instrument.clone(),
            )?);
        }
        Ok(packets)
    }

    fn latest_snapshot(
        &self,
        market_data_root: &Path,
        market_address: &str,
        start_ns: i64,
        target_ns: i64,
    ) -> Result<Option<KuruRawBookEvent>> {
        let mut window_start_ns = floor_to_window_start(start_ns);
        let target_window_start_ns = floor_to_window_start(target_ns);
        let mut latest = None;
        while window_start_ns <= target_window_start_ns {
            let path = market_data_file_path(
                market_data_root,
                "snapshot",
                market_address,
                window_start_ns,
            );
            if path.exists() {
                read_latest_snapshot_file(&path, start_ns, target_ns, &mut latest)?;
            }
            window_start_ns += THREE_HOURS_NS;
        }
        Ok(latest)
    }

    fn read_incrementals(
        &self,
        market_data_root: &Path,
        market_address: &str,
        start_ns: i64,
        end_ns: i64,
        events: &mut Vec<KuruRawBookEvent>,
    ) -> Result<()> {
        let mut window_start_ns = floor_to_window_start(start_ns);
        while window_start_ns < end_ns {
            let path = market_data_file_path(
                market_data_root,
                "incremental",
                market_address,
                window_start_ns,
            );
            if path.exists() {
                read_incremental_file(&path, start_ns, end_ns, events)?;
            }
            window_start_ns += THREE_HOURS_NS;
        }
        Ok(())
    }

    fn market_for_instrument(&self, instrument: &InstrumentId) -> Result<&KuruMarketConfig> {
        self.markets
            .iter()
            .find(|market| market.instrument() == instrument.as_str())
            .ok_or_else(|| anyhow!("no Kuru market configured for instrument {instrument}"))
    }
}

#[derive(Default, Deserialize)]
struct KuruMarketDataConfigFile {
    #[serde(default)]
    markets: Vec<KuruMarketDataConfigMarket>,
}

impl KuruMarketDataConfigFile {
    fn load(path: Option<PathBuf>) -> Result<Self> {
        let path = path
            .or_else(|| {
                env_var_any(&["MARKET_DATA_CONFIG", "KURU_MARKET_DATA_CONFIG"]).map(PathBuf::from)
            })
            .context(
                "MARKET_DATA_CONFIG is required to map instruments to historical market files",
            )?;
        let raw = fs::read_to_string(&path)
            .with_context(|| format!("failed to read config {}", path.display()))?;
        serde_json::from_str(&raw)
            .with_context(|| format!("failed to parse config {}", path.display()))
    }
}

#[derive(Deserialize)]
struct KuruMarketDataConfigMarket {
    symbol: String,
    address: String,
}

struct KuruMarketConfig {
    symbol: String,
    address: String,
}

impl KuruMarketConfig {
    fn instrument(&self) -> String {
        format!("KURU.{}", self.symbol.replace('/', "").to_ascii_uppercase())
    }
}

struct HyperliquidHistoricalSource {
    markets: Vec<HyperliquidMarketConfig>,
}

impl HyperliquidHistoricalSource {
    fn new(market_data_config: Option<PathBuf>) -> Result<Self> {
        let config = HyperliquidMarketDataConfigFile::load(market_data_config)?;
        Ok(Self {
            markets: config
                .markets
                .into_iter()
                .filter_map(|market| {
                    let coin = market.coin?;
                    let symbol = market.symbol.unwrap_or_else(|| coin.clone());
                    Some(HyperliquidMarketConfig {
                        coin: normalize_hyperliquid_coin(&coin),
                        symbol: normalize_hyperliquid_symbol(&symbol),
                    })
                })
                .collect(),
        })
    }

    fn load_packets(
        &self,
        market_data_root: &Path,
        instrument: &InstrumentId,
        start_ns: Timestamp,
        end_ns: Timestamp,
    ) -> Result<Vec<MarketDataPacket>> {
        let market = self.market_for_instrument(instrument)?;
        let start_ns_i64 = i64::try_from(start_ns).context("start_ts exceeds i64")?;
        let end_ns_i64 = i64::try_from(end_ns).context("end_ts exceeds i64")?;
        let replay_start_ns = start_ns_i64.saturating_sub(THREE_HOURS_NS);
        let mut raw_events = Vec::new();
        self.read_events(
            market_data_root,
            &market.coin,
            replay_start_ns,
            end_ns_i64,
            &mut raw_events,
        )?;

        let mut book = HyperliquidBookState::default();
        let mut packets = Vec::new();
        for raw_event in raw_events {
            let timestamp_ns = raw_event.timestamp_ns;
            packets.extend(book.apply_to_packets(raw_event, instrument.clone())?);
            if timestamp_ns >= end_ns_i64 {
                break;
            }
        }
        Ok(packets)
    }

    fn read_events(
        &self,
        market_data_root: &Path,
        coin: &str,
        start_ns: i64,
        end_ns: i64,
        events: &mut Vec<HyperliquidRawEvent>,
    ) -> Result<()> {
        let mut window_start_ns = floor_to_window_start(start_ns);
        while window_start_ns < end_ns {
            let path = hyperliquid_market_data_file_path(market_data_root, coin, window_start_ns);
            if path.exists() {
                read_hyperliquid_event_file(&path, start_ns, end_ns, events)?;
            }
            window_start_ns += THREE_HOURS_NS;
        }
        Ok(())
    }

    fn market_for_instrument(&self, instrument: &InstrumentId) -> Result<HyperliquidMarketConfig> {
        if let Some(market) = self
            .markets
            .iter()
            .find(|market| market.instrument() == instrument.as_str())
        {
            return Ok(market.clone());
        }

        let (_, symbol) = instrument
            .as_str()
            .split_once('.')
            .ok_or_else(|| anyhow!("instrument must have exchange prefix: {instrument}"))?;
        Ok(HyperliquidMarketConfig {
            coin: normalize_hyperliquid_coin(symbol),
            symbol: normalize_hyperliquid_symbol(symbol),
        })
    }
}

#[derive(Default, Deserialize)]
struct HyperliquidMarketDataConfigFile {
    #[serde(default)]
    markets: Vec<HyperliquidMarketDataConfigMarket>,
}

impl HyperliquidMarketDataConfigFile {
    fn load(path: Option<PathBuf>) -> Result<Self> {
        let path = path.or_else(|| {
            env_var_any(&["HYPERLIQUID_MARKET_DATA_CONFIG", "MARKET_DATA_CONFIG"])
                .map(PathBuf::from)
        });
        let Some(path) = path else {
            return Ok(Self {
                markets: vec![HyperliquidMarketDataConfigMarket {
                    coin: Some("MON".to_owned()),
                    symbol: Some("MON".to_owned()),
                }],
            });
        };
        let raw = fs::read_to_string(&path)
            .with_context(|| format!("failed to read config {}", path.display()))?;
        serde_json::from_str(&raw)
            .with_context(|| format!("failed to parse config {}", path.display()))
    }
}

#[derive(Deserialize)]
struct HyperliquidMarketDataConfigMarket {
    #[serde(default)]
    coin: Option<String>,
    #[serde(default)]
    symbol: Option<String>,
}

#[derive(Clone, Debug)]
struct HyperliquidMarketConfig {
    coin: String,
    symbol: String,
}

impl HyperliquidMarketConfig {
    fn instrument(&self) -> String {
        format!("HYPERLIQUID.{}", self.symbol)
    }
}

#[derive(Clone, Debug)]
struct HyperliquidRawEvent {
    timestamp_ns: i64,
    kind: HyperliquidRawEventKind,
}

#[derive(Clone, Debug)]
enum HyperliquidRawEventKind {
    L2Book {
        bids: Vec<HyperliquidLevel>,
        asks: Vec<HyperliquidLevel>,
    },
    Bbo {
        bid: Option<HyperliquidLevel>,
        ask: Option<HyperliquidLevel>,
    },
    Trade {
        side: Side,
        price: f64,
        size: f64,
    },
}

#[derive(Clone, Debug, PartialEq)]
struct HyperliquidLevel {
    price: f64,
    size: f64,
}

#[derive(Default)]
struct HyperliquidBookState {
    bids: Vec<HyperliquidLevel>,
    asks: Vec<HyperliquidLevel>,
}

impl HyperliquidBookState {
    fn apply_to_packets(
        &mut self,
        event: HyperliquidRawEvent,
        instrument: InstrumentId,
    ) -> Result<Vec<MarketDataPacket>> {
        let timestamp =
            Timestamp::try_from(event.timestamp_ns).context("market-data timestamp is negative")?;
        match event.kind {
            HyperliquidRawEventKind::L2Book { bids, asks } => {
                self.bids = bids;
                self.asks = asks;
                self.sort();
                Ok(vec![MarketDataPacket::book_snapshot(BookSnapshot::new(
                    timestamp,
                    instrument,
                    self.feed_levels(Side::Buy),
                    self.feed_levels(Side::Sell),
                ))])
            }
            HyperliquidRawEventKind::Bbo { bid, ask } => {
                let bid_changed = self.apply_bbo_level(Side::Buy, bid);
                let ask_changed = self.apply_bbo_level(Side::Sell, ask);
                if bid_changed || ask_changed {
                    Ok(vec![MarketDataPacket::book_snapshot(BookSnapshot::new(
                        timestamp,
                        instrument,
                        self.feed_levels(Side::Buy),
                        self.feed_levels(Side::Sell),
                    ))])
                } else {
                    Ok(Vec::new())
                }
            }
            HyperliquidRawEventKind::Trade { side, price, size } => {
                Ok(vec![MarketDataPacket::trade_update(
                    instrument,
                    TradeUpdate::new(timestamp, side, price, size),
                )])
            }
        }
    }

    fn apply_bbo_level(&mut self, side: Side, level: Option<HyperliquidLevel>) -> bool {
        let Some(level) = level else {
            return !self.clear_side(side).is_empty();
        };

        let removed_count = self.remove_levels_better_than(side, level.price).len();
        let before = self.set_level(side, level.clone());
        removed_count > 0 || before != level.size
    }

    fn clear_side(&mut self, side: Side) -> Vec<HyperliquidLevel> {
        match side {
            Side::Buy => std::mem::take(&mut self.bids),
            Side::Sell => std::mem::take(&mut self.asks),
        }
    }

    fn remove_levels_better_than(&mut self, side: Side, price: f64) -> Vec<HyperliquidLevel> {
        let levels = match side {
            Side::Buy => &mut self.bids,
            Side::Sell => &mut self.asks,
        };
        let removed = levels
            .iter()
            .filter(|level| better_price(side, level.price, price))
            .cloned()
            .collect::<Vec<_>>();
        levels.retain(|level| !better_price(side, level.price, price));
        removed
    }

    fn set_level(&mut self, side: Side, level: HyperliquidLevel) -> f64 {
        let levels = match side {
            Side::Buy => &mut self.bids,
            Side::Sell => &mut self.asks,
        };
        let before = levels
            .iter()
            .find(|existing| existing.price == level.price)
            .map(|existing| existing.size)
            .unwrap_or(0.0);
        if level.size <= 0.0 {
            levels.retain(|existing| existing.price != level.price);
        } else if let Some(existing) = levels
            .iter_mut()
            .find(|existing| existing.price == level.price)
        {
            existing.size = level.size;
        } else {
            levels.push(level);
        }
        self.sort();
        before
    }

    fn feed_levels(&self, side: Side) -> Vec<FeedBookLevel> {
        let levels = match side {
            Side::Buy => &self.bids,
            Side::Sell => &self.asks,
        };
        levels
            .iter()
            .map(|level| FeedBookLevel::aggregate(level.price, level.size))
            .collect()
    }

    fn sort(&mut self) {
        self.bids.sort_by(|left, right| {
            right
                .price
                .partial_cmp(&left.price)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        self.asks.sort_by(|left, right| {
            left.price
                .partial_cmp(&right.price)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    }
}

struct CoinbaseHistoricalSource {
    markets: Vec<CoinbaseMarketConfig>,
}

impl CoinbaseHistoricalSource {
    fn new(market_data_config: Option<PathBuf>) -> Result<Self> {
        let config = CoinbaseMarketDataConfigFile::load(market_data_config)?;
        Ok(Self {
            markets: config
                .markets
                .into_iter()
                .filter_map(|market| {
                    let product_id = market.product_id.clone().or_else(|| {
                        market
                            .symbol
                            .as_deref()
                            .map(coinbase_product_id_from_symbol)
                    })?;
                    let symbol = market
                        .symbol
                        .unwrap_or_else(|| normalize_coinbase_symbol(&product_id));
                    Some(CoinbaseMarketConfig {
                        product_id: normalize_coinbase_product_id(&product_id),
                        symbol: normalize_coinbase_symbol(&symbol),
                    })
                })
                .collect(),
        })
    }

    fn load_packets(
        &self,
        market_data_root: &Path,
        instrument: &InstrumentId,
        start_ns: Timestamp,
        end_ns: Timestamp,
    ) -> Result<Vec<MarketDataPacket>> {
        let market = self.market_for_instrument(instrument)?;
        let start_ns_i64 = i64::try_from(start_ns).context("start_ts exceeds i64")?;
        let end_ns_i64 = i64::try_from(end_ns).context("end_ts exceeds i64")?;
        let replay_start_ns = start_ns_i64.saturating_sub(THREE_HOURS_NS);
        let mut raw_events = Vec::new();
        self.read_events(
            market_data_root,
            &market.product_id,
            replay_start_ns,
            end_ns_i64,
            &mut raw_events,
        )?;

        let mut book = CoinbaseBookState::default();
        let mut packets = Vec::new();
        for raw_event in raw_events {
            let timestamp_ns = raw_event.timestamp_ns;
            packets.extend(book.apply_to_packets(raw_event, instrument.clone())?);
            if timestamp_ns >= end_ns_i64 {
                break;
            }
        }
        Ok(packets)
    }

    fn read_events(
        &self,
        market_data_root: &Path,
        product_id: &str,
        start_ns: i64,
        end_ns: i64,
        events: &mut Vec<CoinbaseRawEvent>,
    ) -> Result<()> {
        let mut window_start_ns = floor_to_window_start(start_ns);
        while window_start_ns < end_ns {
            let path =
                coinbase_market_data_file_path(market_data_root, product_id, window_start_ns);
            if path.exists() {
                read_coinbase_event_file(&path, start_ns, end_ns, events)?;
            }
            window_start_ns += THREE_HOURS_NS;
        }
        Ok(())
    }

    fn market_for_instrument(&self, instrument: &InstrumentId) -> Result<CoinbaseMarketConfig> {
        if let Some(market) = self
            .markets
            .iter()
            .find(|market| market.instrument() == instrument.as_str())
        {
            return Ok(market.clone());
        }

        let (_, symbol) = instrument
            .as_str()
            .split_once('.')
            .ok_or_else(|| anyhow!("instrument must have exchange prefix: {instrument}"))?;
        Ok(CoinbaseMarketConfig {
            product_id: coinbase_product_id_from_symbol(symbol),
            symbol: normalize_coinbase_symbol(symbol),
        })
    }
}

#[derive(Default, Deserialize)]
struct CoinbaseMarketDataConfigFile {
    #[serde(default)]
    markets: Vec<CoinbaseMarketDataConfigMarket>,
}

impl CoinbaseMarketDataConfigFile {
    fn load(path: Option<PathBuf>) -> Result<Self> {
        let path = path.or_else(|| {
            env_var_any(&["COINBASE_MARKET_DATA_CONFIG", "MARKET_DATA_CONFIG"]).map(PathBuf::from)
        });
        let Some(path) = path else {
            return Ok(Self {
                markets: vec![CoinbaseMarketDataConfigMarket {
                    product_id: Some("MON-USD".to_owned()),
                    symbol: Some("MONUSD".to_owned()),
                }],
            });
        };
        let raw = fs::read_to_string(&path)
            .with_context(|| format!("failed to read config {}", path.display()))?;
        serde_json::from_str(&raw)
            .with_context(|| format!("failed to parse config {}", path.display()))
    }
}

#[derive(Deserialize)]
struct CoinbaseMarketDataConfigMarket {
    #[serde(default, alias = "productId")]
    product_id: Option<String>,
    #[serde(default)]
    symbol: Option<String>,
}

#[derive(Clone, Debug)]
struct CoinbaseMarketConfig {
    product_id: String,
    symbol: String,
}

impl CoinbaseMarketConfig {
    fn instrument(&self) -> String {
        format!("COINBASE.{}", self.symbol)
    }
}

#[derive(Clone, Debug)]
struct CoinbaseRawEvent {
    timestamp_ns: i64,
    kind: CoinbaseRawEventKind,
}

#[derive(Clone, Debug)]
enum CoinbaseRawEventKind {
    Snapshot {
        bids: Vec<CoinbaseLevel>,
        asks: Vec<CoinbaseLevel>,
    },
    L2Update {
        changes: Vec<CoinbaseLevelChange>,
    },
    Trade {
        side: Side,
        price: f64,
        size: f64,
    },
}

#[derive(Clone, Debug, PartialEq)]
struct CoinbaseLevel {
    price: f64,
    size: f64,
}

#[derive(Clone, Debug)]
struct CoinbaseLevelChange {
    side: Side,
    price: f64,
    size: f64,
}

#[derive(Default)]
struct CoinbaseBookState {
    bids: Vec<CoinbaseLevel>,
    asks: Vec<CoinbaseLevel>,
}

impl CoinbaseBookState {
    fn apply_to_packets(
        &mut self,
        event: CoinbaseRawEvent,
        instrument: InstrumentId,
    ) -> Result<Vec<MarketDataPacket>> {
        let timestamp =
            Timestamp::try_from(event.timestamp_ns).context("market-data timestamp is negative")?;
        match event.kind {
            CoinbaseRawEventKind::Snapshot { bids, asks } => {
                self.bids = bids;
                self.asks = asks;
                self.sort();
                Ok(vec![MarketDataPacket::book_snapshot(BookSnapshot::new(
                    timestamp,
                    instrument,
                    self.feed_levels(Side::Buy),
                    self.feed_levels(Side::Sell),
                ))])
            }
            CoinbaseRawEventKind::L2Update { changes } => {
                let has_update = !changes.is_empty();
                for change in changes {
                    self.set_level(
                        change.side,
                        CoinbaseLevel {
                            price: change.price,
                            size: change.size,
                        },
                    );
                }
                if has_update {
                    Ok(vec![MarketDataPacket::book_snapshot(BookSnapshot::new(
                        timestamp,
                        instrument,
                        self.feed_levels(Side::Buy),
                        self.feed_levels(Side::Sell),
                    ))])
                } else {
                    Ok(Vec::new())
                }
            }
            CoinbaseRawEventKind::Trade { side, price, size } => {
                Ok(vec![MarketDataPacket::trade_update(
                    instrument,
                    TradeUpdate::new(timestamp, side, price, size),
                )])
            }
        }
    }

    fn set_level(&mut self, side: Side, level: CoinbaseLevel) {
        let levels = match side {
            Side::Buy => &mut self.bids,
            Side::Sell => &mut self.asks,
        };
        if level.size <= 0.0 {
            levels.retain(|existing| existing.price != level.price);
        } else if let Some(existing) = levels
            .iter_mut()
            .find(|existing| existing.price == level.price)
        {
            existing.size = level.size;
        } else {
            levels.push(level);
        }
        self.sort();
    }

    fn feed_levels(&self, side: Side) -> Vec<FeedBookLevel> {
        let levels = match side {
            Side::Buy => &self.bids,
            Side::Sell => &self.asks,
        };
        levels
            .iter()
            .map(|level| {
                FeedBookLevel::new(
                    level.price,
                    vec![BookOrder::new(
                        format!("coinbase-level:{:.12}", level.price),
                        level.size,
                    )],
                )
            })
            .collect()
    }

    fn sort(&mut self) {
        self.bids.sort_by(|left, right| {
            right
                .price
                .partial_cmp(&left.price)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        self.asks.sort_by(|left, right| {
            left.price
                .partial_cmp(&right.price)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    }
}

#[derive(Clone, Debug)]
struct KuruRawBookEvent {
    timestamp_ns: i64,
    blockchain_attrs: Option<BlockchainAttrs>,
    kind: KuruBookEventKind,
}

#[derive(Clone, Debug)]
enum KuruBookEventKind {
    Snapshot { orders: Vec<KuruRestingOrder> },
    Incremental { action: KuruIncrementalAction },
}

#[derive(Clone, Debug)]
enum KuruIncrementalAction {
    OrderCreated(KuruRestingOrder),
    OrderCanceled {
        order_id: i64,
    },
    Trade {
        resting_order: KuruRestingOrder,
        filled_size: f64,
    },
}

#[derive(Clone, Debug)]
struct KuruRestingOrder {
    order_id: i64,
    side: Side,
    price: f64,
    size: f64,
}

#[derive(Default)]
struct KuruBookState {
    orders: BTreeMap<i64, KuruRestingOrder>,
}

impl KuruBookState {
    fn apply_to_packets(
        &mut self,
        event: KuruBookEventKind,
        timestamp_ns: i64,
        blockchain_attrs: Option<BlockchainAttrs>,
        instrument: InstrumentId,
    ) -> Result<Vec<MarketDataPacket>> {
        let timestamp =
            Timestamp::try_from(timestamp_ns).context("market-data timestamp is negative")?;
        match event {
            KuruBookEventKind::Snapshot { orders } => {
                self.orders = orders
                    .into_iter()
                    .map(|order| (order.order_id, order))
                    .collect();
                Ok(vec![MarketDataPacket::book_snapshot(BookSnapshot::new(
                    timestamp,
                    instrument,
                    self.feed_levels(Side::Buy),
                    self.feed_levels(Side::Sell),
                ))])
            }
            KuruBookEventKind::Incremental { action } => {
                self.apply_incremental_action(action, timestamp, blockchain_attrs, instrument)
            }
        }
    }

    fn apply_incremental_action(
        &mut self,
        action: KuruIncrementalAction,
        timestamp: Timestamp,
        blockchain_attrs: Option<BlockchainAttrs>,
        instrument: InstrumentId,
    ) -> Result<Vec<MarketDataPacket>> {
        match action {
            KuruIncrementalAction::OrderCreated(order) => {
                let side = order.side;
                let price = order.price;
                let order_id = order.order_id;
                let order_size = order.size;
                let qty_before = self.quantity_at(side, price);
                let replaced = self.orders.insert(order_id, order);
                let qty_after = self.quantity_at(side, price);
                let previous_location = previous_order_location(replaced.as_ref(), side, price);
                Ok(vec![MarketDataPacket::book_update(
                    instrument,
                    book_update_with_attrs(
                        timestamp,
                        side,
                        price,
                        qty_before,
                        qty_after,
                        Some(order_id),
                        Some(order_size),
                        previous_location,
                        blockchain_attrs,
                    ),
                )])
            }
            KuruIncrementalAction::OrderCanceled { order_id } => {
                let Some(order) = self.orders.remove(&order_id) else {
                    return Ok(Vec::new());
                };
                let qty_after = self.quantity_at(order.side, order.price);
                Ok(vec![MarketDataPacket::book_update(
                    instrument,
                    book_update_with_attrs(
                        timestamp,
                        order.side,
                        order.price,
                        qty_after + order.size,
                        qty_after,
                        Some(order.order_id),
                        Some(0.0),
                        None,
                        blockchain_attrs,
                    ),
                )])
            }
            KuruIncrementalAction::Trade {
                resting_order,
                filled_size,
            } => {
                let side = resting_order.side;
                let price = resting_order.price;
                let order_id = resting_order.order_id;
                let order_size = resting_order.size;
                let qty_before = self.quantity_at(side, price);
                let replaced = if resting_order.size > 0.0 {
                    self.orders.insert(resting_order.order_id, resting_order)
                } else {
                    self.orders.remove(&resting_order.order_id)
                };
                let qty_after = self.quantity_at(side, price);
                let previous_location = previous_order_location(replaced.as_ref(), side, price);
                let mut packets = Vec::new();
                packets.push(MarketDataPacket::book_update(
                    instrument.clone(),
                    book_update_with_attrs(
                        timestamp,
                        side,
                        price,
                        qty_before,
                        qty_after,
                        Some(order_id),
                        Some(order_size),
                        previous_location,
                        blockchain_attrs,
                    ),
                ));
                packets.push(MarketDataPacket::trade_update(
                    instrument,
                    TradeUpdate::new(timestamp, side, price, filled_size),
                ));
                Ok(packets)
            }
        }
    }

    fn quantity_at(&self, side: Side, price: f64) -> f64 {
        self.orders
            .values()
            .filter(|order| order.side == side && order.price == price)
            .map(|order| order.size)
            .sum()
    }

    fn feed_levels(&self, side: Side) -> Vec<FeedBookLevel> {
        let mut levels: Vec<FeedBookLevel> = Vec::new();
        for order in self.orders.values().filter(|order| order.side == side) {
            if let Some(level) = levels.iter_mut().find(|level| level.price == order.price) {
                level
                    .orders
                    .push(BookOrder::new(order.order_id.to_string(), order.size));
            } else {
                levels.push(FeedBookLevel::new(
                    order.price,
                    vec![BookOrder::new(order.order_id.to_string(), order.size)],
                ));
            }
        }

        match side {
            Side::Buy => levels.sort_by(|left, right| {
                right
                    .price
                    .partial_cmp(&left.price)
                    .unwrap_or(std::cmp::Ordering::Equal)
            }),
            Side::Sell => levels.sort_by(|left, right| {
                left.price
                    .partial_cmp(&right.price)
                    .unwrap_or(std::cmp::Ordering::Equal)
            }),
        }
        levels
    }
}

fn previous_order_location(
    previous: Option<&KuruRestingOrder>,
    next_side: Side,
    next_price: f64,
) -> Option<(Side, f64)> {
    previous.and_then(|order| {
        (order.side != next_side || order.price != next_price).then_some((order.side, order.price))
    })
}

fn book_update_with_attrs(
    timestamp: Timestamp,
    side: Side,
    price: f64,
    qty_before: f64,
    qty_after: f64,
    order_id: Option<i64>,
    order_qty_after: Option<f64>,
    previous_order_location: Option<(Side, f64)>,
    blockchain_attrs: Option<BlockchainAttrs>,
) -> BookUpdate {
    let mut update = BookUpdate::new(timestamp, side, price, qty_before, qty_after);
    if let (Some(order_id), Some(order_qty_after)) = (order_id, order_qty_after) {
        update = update.with_order_quantity(order_id.to_string(), order_qty_after);
    }
    if let Some((previous_side, previous_price)) = previous_order_location {
        update = update.with_previous_order_location(previous_side, previous_price);
    }
    if let Some(attrs) = blockchain_attrs {
        update.with_blockchain_attrs(attrs)
    } else {
        update
    }
}

fn read_latest_snapshot_file(
    path: &Path,
    start_ns: i64,
    target_ns: i64,
    latest: &mut Option<KuruRawBookEvent>,
) -> Result<()> {
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let reader = Reader::new(file).with_context(|| format!("failed to read {}", path.display()))?;
    for value in reader {
        let value = value.with_context(|| format!("failed to decode {}", path.display()))?;
        let fields = record_fields(&value)?;
        let timestamp_ns = long_field(fields, "snapshotTimestampNs")?;
        if timestamp_ns < start_ns {
            continue;
        }
        if timestamp_ns > target_ns {
            break;
        }
        let mut orders = Vec::new();
        orders.extend(snapshot_orders(array_field(fields, "bids")?, Side::Buy)?);
        orders.extend(snapshot_orders(array_field(fields, "asks")?, Side::Sell)?);
        *latest = Some(KuruRawBookEvent {
            timestamp_ns,
            blockchain_attrs: None,
            kind: KuruBookEventKind::Snapshot { orders },
        });
    }
    Ok(())
}

fn snapshot_orders(values: &[AvroValue], side: Side) -> Result<Vec<KuruRestingOrder>> {
    let mut orders = Vec::new();
    for value in values {
        let fields = record_fields(value)?;
        orders.push(KuruRestingOrder {
            order_id: long_field(fields, "orderId")?,
            side,
            price: decimal_to_f64(fields, "price", 6)?,
            size: decimal_to_f64(fields, "size", 6)?,
        });
    }
    Ok(orders)
}

fn read_incremental_file(
    path: &Path,
    start_ns: i64,
    end_ns: i64,
    events: &mut Vec<KuruRawBookEvent>,
) -> Result<()> {
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let reader = Reader::new(file).with_context(|| format!("failed to read {}", path.display()))?;
    for value in reader {
        let value = value.with_context(|| format!("failed to decode {}", path.display()))?;
        let fields = record_fields(&value)?;
        let timestamp_ns = long_field(fields, "timestampNs")?;
        if timestamp_ns < start_ns || timestamp_ns >= end_ns {
            continue;
        }
        events.push(KuruRawBookEvent {
            timestamp_ns,
            blockchain_attrs: Some(blockchain_attrs(fields)?),
            kind: KuruBookEventKind::Incremental {
                action: incremental_action(fields)?,
            },
        });
    }
    Ok(())
}

fn incremental_action(fields: &[(String, AvroValue)]) -> Result<KuruIncrementalAction> {
    let (payload_index, payload_fields) = union_record_field(fields, "payload")?;
    match payload_index {
        0 => Ok(KuruIncrementalAction::OrderCreated(KuruRestingOrder {
            order_id: long_field(payload_fields, "orderId")?,
            side: side_field(payload_fields, "side")?,
            price: decimal_to_f64(payload_fields, "price", 6)?,
            size: decimal_to_f64(payload_fields, "size", 6)?,
        })),
        1 => Ok(KuruIncrementalAction::OrderCanceled {
            order_id: long_field(payload_fields, "orderId")?,
        }),
        2 => Ok(KuruIncrementalAction::Trade {
            resting_order: KuruRestingOrder {
                order_id: long_field(payload_fields, "orderId")?,
                side: side_field(payload_fields, "side")?,
                price: decimal_to_f64(payload_fields, "price", 6)?,
                size: decimal_to_f64(payload_fields, "remainingSize", 6)?,
            },
            filled_size: decimal_to_f64(payload_fields, "filledSize", 6)?,
        }),
        other => bail!("unsupported Kuru incremental payload union index {other}"),
    }
}

fn read_hyperliquid_event_file(
    path: &Path,
    start_ns: i64,
    end_ns: i64,
    events: &mut Vec<HyperliquidRawEvent>,
) -> Result<()> {
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let reader = Reader::new(file).with_context(|| format!("failed to read {}", path.display()))?;
    for value in reader {
        let value = value.with_context(|| format!("failed to decode {}", path.display()))?;
        let fields = record_fields(&value)?;
        let timestamp_ns = long_field(fields, "timestampNs")?;
        if timestamp_ns < start_ns || timestamp_ns >= end_ns {
            continue;
        }
        events.push(HyperliquidRawEvent {
            timestamp_ns,
            kind: hyperliquid_event_kind(fields)?,
        });
    }
    Ok(())
}

fn hyperliquid_event_kind(fields: &[(String, AvroValue)]) -> Result<HyperliquidRawEventKind> {
    let (payload_index, payload_fields) = union_record_field(fields, "payload")?;
    match payload_index {
        0 => Ok(HyperliquidRawEventKind::L2Book {
            bids: hyperliquid_levels(array_field(payload_fields, "bids")?)?,
            asks: hyperliquid_levels(array_field(payload_fields, "asks")?)?,
        }),
        1 => Ok(HyperliquidRawEventKind::Bbo {
            bid: optional_hyperliquid_level(payload_fields, "bid")?,
            ask: optional_hyperliquid_level(payload_fields, "ask")?,
        }),
        2 => Ok(HyperliquidRawEventKind::Trade {
            side: side_field(payload_fields, "side")?,
            price: double_field(payload_fields, "price")?,
            size: double_field(payload_fields, "size")?,
        }),
        other => bail!("unsupported Hyperliquid payload union index {other}"),
    }
}

fn hyperliquid_levels(values: &[AvroValue]) -> Result<Vec<HyperliquidLevel>> {
    values
        .iter()
        .map(|value| hyperliquid_level(record_fields(value)?))
        .collect()
}

fn optional_hyperliquid_level(
    fields: &[(String, AvroValue)],
    name: &str,
) -> Result<Option<HyperliquidLevel>> {
    match field(fields, name)? {
        AvroValue::Union(0, value) if matches!(value.as_ref(), AvroValue::Null) => Ok(None),
        AvroValue::Union(1, value) => Ok(Some(hyperliquid_level(record_fields(value)?)?)),
        other => bail!("field {name} expected optional Hyperliquid level, got {other:?}"),
    }
}

fn hyperliquid_level(fields: &[(String, AvroValue)]) -> Result<HyperliquidLevel> {
    Ok(HyperliquidLevel {
        price: double_field(fields, "price")?,
        size: double_field(fields, "size")?,
    })
}

fn read_coinbase_event_file(
    path: &Path,
    start_ns: i64,
    end_ns: i64,
    events: &mut Vec<CoinbaseRawEvent>,
) -> Result<()> {
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let reader = Reader::new(file).with_context(|| format!("failed to read {}", path.display()))?;
    for value in reader {
        let value = value.with_context(|| format!("failed to decode {}", path.display()))?;
        let fields = record_fields(&value)?;
        let timestamp_ns = long_field(fields, "timestampNs")?;
        if timestamp_ns < start_ns || timestamp_ns >= end_ns {
            continue;
        }
        events.push(CoinbaseRawEvent {
            timestamp_ns,
            kind: coinbase_event_kind(fields)?,
        });
    }
    Ok(())
}

fn coinbase_event_kind(fields: &[(String, AvroValue)]) -> Result<CoinbaseRawEventKind> {
    let (payload_index, payload_fields) = union_record_field(fields, "payload")?;
    match payload_index {
        0 => Ok(CoinbaseRawEventKind::Snapshot {
            bids: coinbase_levels(array_field(payload_fields, "bids")?)?,
            asks: coinbase_levels(array_field(payload_fields, "asks")?)?,
        }),
        1 => Ok(CoinbaseRawEventKind::L2Update {
            changes: coinbase_level_changes(array_field(payload_fields, "changes")?)?,
        }),
        2 => Ok(CoinbaseRawEventKind::Trade {
            side: side_field(payload_fields, "side")?,
            price: double_field(payload_fields, "price")?,
            size: double_field(payload_fields, "size")?,
        }),
        other => bail!("unsupported Coinbase payload union index {other}"),
    }
}

fn coinbase_levels(values: &[AvroValue]) -> Result<Vec<CoinbaseLevel>> {
    values
        .iter()
        .map(|value| coinbase_level(record_fields(value)?))
        .collect()
}

fn coinbase_level(fields: &[(String, AvroValue)]) -> Result<CoinbaseLevel> {
    Ok(CoinbaseLevel {
        price: double_field(fields, "price")?,
        size: double_field(fields, "size")?,
    })
}

fn coinbase_level_changes(values: &[AvroValue]) -> Result<Vec<CoinbaseLevelChange>> {
    values
        .iter()
        .map(|value| coinbase_level_change(record_fields(value)?))
        .collect()
}

fn coinbase_level_change(fields: &[(String, AvroValue)]) -> Result<CoinbaseLevelChange> {
    Ok(CoinbaseLevelChange {
        side: side_field(fields, "side")?,
        price: double_field(fields, "price")?,
        size: double_field(fields, "size")?,
    })
}

fn blockchain_attrs(fields: &[(String, AvroValue)]) -> Result<BlockchainAttrs> {
    let block_number = u64::try_from(long_field(fields, "blockNumber")?)
        .context("blockNumber must be non-negative")?;
    let transaction_index = optional_long_field(fields, "transactionIndex")?
        .map(|value| u64::try_from(value).context("transactionIndex must be non-negative"))
        .transpose()?;
    let log_index =
        u64::try_from(long_field(fields, "logIndex")?).context("logIndex must be non-negative")?;
    Ok(BlockchainAttrs::new_optional(
        block_number,
        transaction_index,
        log_index,
    ))
}

fn record_fields(value: &AvroValue) -> Result<&[(String, AvroValue)]> {
    match value {
        AvroValue::Record(fields) => Ok(fields),
        other => bail!("expected record, got {other:?}"),
    }
}

fn field<'a>(fields: &'a [(String, AvroValue)], name: &str) -> Result<&'a AvroValue> {
    fields
        .iter()
        .find_map(|(field_name, value)| (field_name == name).then_some(value))
        .ok_or_else(|| anyhow!("missing field {name}"))
}

fn long_field(fields: &[(String, AvroValue)], name: &str) -> Result<i64> {
    match field(fields, name)? {
        AvroValue::Long(value) => Ok(*value),
        other => bail!("field {name} expected long, got {other:?}"),
    }
}

fn double_field(fields: &[(String, AvroValue)], name: &str) -> Result<f64> {
    match field(fields, name)? {
        AvroValue::Double(value) => Ok(*value),
        other => bail!("field {name} expected double, got {other:?}"),
    }
}

fn optional_long_field(fields: &[(String, AvroValue)], name: &str) -> Result<Option<i64>> {
    match fields
        .iter()
        .find_map(|(field_name, value)| (field_name == name).then_some(value))
    {
        Some(AvroValue::Long(value)) => Ok(Some(*value)),
        Some(other) => bail!("field {name} expected long, got {other:?}"),
        None => Ok(None),
    }
}

fn array_field<'a>(fields: &'a [(String, AvroValue)], name: &str) -> Result<&'a [AvroValue]> {
    match field(fields, name)? {
        AvroValue::Array(values) => Ok(values),
        other => bail!("field {name} expected array, got {other:?}"),
    }
}

fn union_record_field<'a>(
    fields: &'a [(String, AvroValue)],
    name: &str,
) -> Result<(u32, &'a [(String, AvroValue)])> {
    match field(fields, name)? {
        AvroValue::Union(index, value) => Ok((*index, record_fields(value)?)),
        other => bail!("field {name} expected union record, got {other:?}"),
    }
}

fn side_field(fields: &[(String, AvroValue)], name: &str) -> Result<Side> {
    match field(fields, name)? {
        AvroValue::Enum(_, value) if value == "Buy" => Ok(Side::Buy),
        AvroValue::Enum(_, value) if value == "Sell" => Ok(Side::Sell),
        other => bail!("field {name} expected Buy/Sell enum, got {other:?}"),
    }
}

fn decimal_field(fields: &[(String, AvroValue)], name: &str) -> Result<BigInt> {
    match field(fields, name)? {
        AvroValue::Decimal(value) => Ok(BigInt::from(value.clone())),
        other => bail!("field {name} expected decimal, got {other:?}"),
    }
}

fn decimal_to_f64(fields: &[(String, AvroValue)], name: &str, scale: i32) -> Result<f64> {
    scaled_decimal_to_f64(&decimal_field(fields, name)?, scale)
}

fn signal_column(signal: &algo_mm_config::SignalConfig) -> String {
    if signal.signal_type.as_deref() == Some("BookField") {
        let side = signal.params.get("side").and_then(JsonValue::as_str);
        let field = signal.params.get("field").and_then(JsonValue::as_str);
        let level = signal.params.get("level").and_then(JsonValue::as_u64);
        if let (Some(side), Some(field), Some(level)) = (side, field, level) {
            return format!("best_{side}_{field}_{level}");
        }
    }
    if signal.signal_type.as_deref() == Some("BlockchainAttr") {
        if let Some(attr) = signal.params.get("attr").and_then(JsonValue::as_str) {
            return match attr {
                "BlockNumber" => "block_number".to_owned(),
                "TransactionIndex" => "transaction_index".to_owned(),
                "LogIndex" => "log_index".to_owned(),
                _ => signal
                    .id
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| "signal".to_owned()),
            };
        }
    }
    if signal.signal_type.as_deref() == Some("TradeAttrImpulse") {
        if let Some(attr) = signal.params.get("attr").and_then(JsonValue::as_str) {
            return match attr {
                "side" => "trade_side".to_owned(),
                "price" => "trade_price".to_owned(),
                "quantity" => "trade_quantity".to_owned(),
                "signed_quantity" => "trade_signed_quantity".to_owned(),
                _ => signal
                    .id
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| "signal".to_owned()),
            };
        }
    }

    signal
        .id
        .as_ref()
        .map(ToString::to_string)
        .unwrap_or_else(|| "signal".to_owned())
}

fn format_signal_value(value: &SignalValue) -> String {
    match value {
        SignalValue::Number(value) => format!("{value:.6}"),
    }
}

fn required_timestamp_ns(value: Option<&JsonValue>, field: &str) -> Result<Timestamp> {
    let value = value.ok_or_else(|| anyhow!("{field} is required"))?;
    match value {
        JsonValue::Number(number) => {
            if let Some(value) = number.as_u64() {
                Ok(value)
            } else if let Some(value) = number.as_i64() {
                Timestamp::try_from(value).with_context(|| format!("{field} must be non-negative"))
            } else {
                bail!("{field} must be an integer nanosecond timestamp")
            }
        }
        JsonValue::String(value) => parse_timestamp_ns(value),
        _ => bail!("{field} must be an integer nanosecond timestamp or RFC3339 string"),
    }
}

fn parse_timestamp_ns(value: &str) -> Result<Timestamp> {
    let mut normalized = value.replace(" GMT", "Z");
    if normalized.ends_with('Z') {
        normalized.truncate(normalized.len() - 1);
        normalized.push_str("+00:00");
    }
    let parsed = DateTime::parse_from_rfc3339(&normalized)
        .with_context(|| format!("invalid timestamp {value}"))?;
    let timestamp_ns = parsed
        .timestamp_nanos_opt()
        .ok_or_else(|| anyhow!("timestamp out of range: {value}"))?;
    Timestamp::try_from(timestamp_ns)
        .with_context(|| format!("timestamp must be non-negative: {value}"))
}

fn scaled_decimal_to_f64(value: &BigInt, scale: i32) -> Result<f64> {
    let value = value
        .to_f64()
        .ok_or_else(|| anyhow!("decimal value does not fit in f64"))?;
    Ok(value / 10_f64.powi(scale))
}

fn market_data_file_path(
    market_data_root: &Path,
    dataset: &str,
    market_address: &str,
    window_start_ns: i64,
) -> PathBuf {
    let dt = Utc.timestamp_nanos(window_start_ns);
    market_data_root
        .join("kuru")
        .join(dataset)
        .join(market_address)
        .join(format!("{:04}", dt.year()))
        .join(format!("{:02}", dt.month()))
        .join(format!("{:02}", dt.day()))
        .join(format!("{window_start_ns}.avro"))
}

fn hyperliquid_market_data_file_path(
    market_data_root: &Path,
    coin: &str,
    window_start_ns: i64,
) -> PathBuf {
    let dt = Utc.timestamp_nanos(window_start_ns);
    market_data_root
        .join("hyperliquid")
        .join("events")
        .join(coin)
        .join(format!("{:04}", dt.year()))
        .join(format!("{:02}", dt.month()))
        .join(format!("{:02}", dt.day()))
        .join(format!("{window_start_ns}.avro"))
}

fn coinbase_market_data_file_path(
    market_data_root: &Path,
    product_id: &str,
    window_start_ns: i64,
) -> PathBuf {
    let dt = Utc.timestamp_nanos(window_start_ns);
    market_data_root
        .join("coinbase")
        .join("events")
        .join(product_id)
        .join(format!("{:04}", dt.year()))
        .join(format!("{:02}", dt.month()))
        .join(format!("{:02}", dt.day()))
        .join(format!("{window_start_ns}.avro"))
}

fn floor_to_window_start(timestamp_ns: i64) -> i64 {
    timestamp_ns.div_euclid(THREE_HOURS_NS) * THREE_HOURS_NS
}

fn normalize_hyperliquid_coin(value: &str) -> String {
    value.trim().to_ascii_uppercase()
}

fn normalize_hyperliquid_symbol(value: &str) -> String {
    value.replace('/', "").to_ascii_uppercase()
}

fn normalize_coinbase_product_id(value: &str) -> String {
    value.trim().replace('/', "-").to_ascii_uppercase()
}

fn normalize_coinbase_symbol(value: &str) -> String {
    value.replace(['/', '-', '_'], "").to_ascii_uppercase()
}

fn coinbase_product_id_from_symbol(value: &str) -> String {
    let normalized = value.trim().replace('/', "-").to_ascii_uppercase();
    if normalized.contains('-') {
        return normalized;
    }

    for quote in ["USDC", "USDT", "USD", "BTC", "ETH", "EUR", "GBP"] {
        if let Some(base) = normalized.strip_suffix(quote) {
            if !base.is_empty() {
                return format!("{base}-{quote}");
            }
        }
    }
    normalized
}

fn better_price(side: Side, candidate: f64, current: f64) -> bool {
    match side {
        Side::Buy => candidate > current,
        Side::Sell => candidate < current,
    }
}

fn normalize_address(value: &str) -> Result<String> {
    let raw = value.trim_start_matches("0x");
    let bytes = hex::decode(raw).with_context(|| format!("invalid hex address {value}"))?;
    if bytes.len() != 20 {
        bail!("expected 20 byte address, got {} for {value}", bytes.len());
    }
    Ok(format!("0x{}", hex::encode(bytes)))
}

fn env_var_any(keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| env::var(key).ok())
}
