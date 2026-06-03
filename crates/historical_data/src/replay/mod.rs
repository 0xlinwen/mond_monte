//! Historical market data replay loaders.
//!
//! This module turns persisted exchange Avro files into `MarketDataPacket`s.
//! Signal dump and historical strategy simulations should use this shared path
//! so exchange parsing and book reconstruction stay consistent.

mod coinbase;
mod hyperliquid;
mod kuru;

use algo_mm_core::{InstrumentId, Side, Timestamp};
use algo_mm_feed::BlockchainAttrs;
use algo_mm_strategy::MarketDataPacket;
use anyhow::{Context, Result, anyhow, bail};
use apache_avro::types::Value as AvroValue;
use coinbase::CoinbaseHistoricalSource;
use hyperliquid::HyperliquidHistoricalSource;
use kuru::KuruHistoricalSource;
use num_bigint::BigInt;
use num_traits::ToPrimitive;
use std::{env, path::PathBuf};

const THREE_HOURS_NS: i64 = 3 * 60 * 60 * 1_000_000_000;

pub struct HistoricalMarketDataSource {
    market_data_root: PathBuf,
    market_data_config: Option<PathBuf>,
}

impl HistoricalMarketDataSource {
    pub fn new(
        market_data_root: Option<PathBuf>,
        market_data_config: Option<PathBuf>,
    ) -> Result<Self> {
        let market_data_root = market_data_root
            .or_else(|| env_var_any(&["MARKET_DATA_ROOT", "DATA_DIR"]).map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("data"));
        Ok(Self {
            market_data_root,
            market_data_config,
        })
    }

    pub fn load_packets(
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
