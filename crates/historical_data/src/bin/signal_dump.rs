#[path = "signal_dump/coinbase.rs"]
mod coinbase;
#[path = "signal_dump/hyperliquid.rs"]
mod hyperliquid;
#[path = "signal_dump/kuru.rs"]
mod kuru;
#[path = "signal_dump/samplers.rs"]
mod samplers;

use algo_mm_config::DataCaptureConfig;
use algo_mm_core::{InstrumentId, Side, SignalId, Timestamp};
use algo_mm_feed::BlockchainAttrs;
use algo_mm_strategy::{MarketDataEngine, MarketDataEngineCycle, MarketDataPacket};
use algo_mm_valuation::{SignalRegistry, SignalValue};
use anyhow::{Context, Result, anyhow, bail};
use apache_avro::types::Value as AvroValue;
use chrono::DateTime;
use coinbase::CoinbaseHistoricalSource;
use hyperliquid::HyperliquidHistoricalSource;
use kuru::KuruHistoricalSource;
use num_bigint::BigInt;
use num_traits::ToPrimitive;
use samplers::SamplerNode;
use serde_json::Value as JsonValue;
use std::{
    env, fs,
    io::{self, Read},
    path::PathBuf,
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

fn floor_to_window_start(timestamp_ns: i64) -> i64 {
    timestamp_ns.div_euclid(THREE_HOURS_NS) * THREE_HOURS_NS
}

fn env_var_any(keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| env::var(key).ok())
}
