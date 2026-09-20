use super::decode::trade_topic;
use super::{BlockRecord, CrystalConfig, decode_snapshot, decode_trade};
use crate::avro_files::{discover_avro_files, ensure_avro_files_cover_end};
use crate::evm_rpc::parse_hex_u64;
use crate::replay::collect_packets;
use algo_mm_core::{InstrumentId, Timestamp};
use algo_mm_engine::{MarketDataPacket, MarketDataUpdate};
use anyhow::{Context, Result, ensure};
use apache_avro::{Reader, types::Value};
use std::{
    fs::File,
    path::{Path, PathBuf},
};

#[cfg(feature = "profiling")]
use crate::replay::HistoricalReplayProfile;

pub(crate) struct CrystalHistoricalSource {
    config: CrystalConfig,
}

impl CrystalHistoricalSource {
    pub(crate) fn new(path: Option<PathBuf>) -> Result<Self> {
        let path = path
            .or_else(|| std::env::var_os("CRYSTAL_MARKET_DATA_CONFIG").map(PathBuf::from))
            .context("Crystal replay requires market_data_config or CRYSTAL_MARKET_DATA_CONFIG")?;
        Ok(Self {
            config: CrystalConfig::load(&path)?,
        })
    }

    pub(crate) fn load_packets(
        &self,
        root: &Path,
        instrument: &InstrumentId,
        start_ns: Timestamp,
        end_ns: Timestamp,
        require_end_coverage: bool,
        #[cfg(feature = "profiling")] profile: Option<&mut HistoricalReplayProfile>,
    ) -> Result<Vec<MarketDataPacket>> {
        let market = self
            .config
            .markets
            .iter()
            .find(|m| m.instrument() == instrument.as_str())
            .context("Crystal instrument is not configured")?;
        let start = i64::try_from(start_ns)?;
        let end = i64::try_from(end_ns)?;
        let files = discover_avro_files(&root.join("crystal").join(&market.symbol), start, end)?;
        ensure!(
            !files.is_empty(),
            "no Crystal archive files for {instrument}"
        );
        if require_end_coverage {
            ensure_avro_files_cover_end(&files, end, instrument.as_str())?;
        }
        let mut records = Vec::new();
        let mut previous: Option<(u64, i64)> = None;
        for path in files {
            for value in Reader::new(File::open(path)?)? {
                let Value::Record(fields) = value? else {
                    anyhow::bail!("invalid Crystal Avro record")
                };
                let timestamp = fields
                    .iter()
                    .find_map(|(name, v)| match (name.as_str(), v) {
                        ("timestamp_ns", Value::Long(value)) => Some(*value),
                        _ => None,
                    })
                    .context("Crystal timestamp missing")?;
                let payload = fields
                    .iter()
                    .find_map(|(name, v)| match (name.as_str(), v) {
                        ("payload", Value::String(value)) => Some(value),
                        _ => None,
                    })
                    .context("Crystal payload missing")?;
                let record: BlockRecord = serde_json::from_str(payload)?;
                ensure!(
                    timestamp == record.timestamp_ns && timestamp >= 0,
                    "Crystal timestamp mismatch"
                );
                ensure!(
                    record
                        .router_address
                        .eq_ignore_ascii_case(&self.config.router_address)
                        && record.market.address.eq_ignore_ascii_case(&market.address)
                        && record.market.symbol == market.symbol
                        && record.market.base_decimals == market.base_decimals
                        && record.market.quote_decimals == market.quote_decimals
                        && record.market.scale_factor == market.scale_factor
                        && record.market.distance == market.distance
                        && record.market.max_levels == market.max_levels,
                    "Crystal archive configuration mismatch"
                );
                if let Some((block, time)) = previous {
                    ensure!(
                        block.checked_add(1) == Some(record.block_number) && timestamp >= time,
                        "Crystal archive has a block gap, overlap, or time regression"
                    );
                }
                previous = Some((record.block_number, timestamp));
                if timestamp >= start {
                    records.push(record);
                }
            }
        }
        ensure!(
            !records.is_empty(),
            "no Crystal records in requested interval"
        );
        if require_end_coverage {
            ensure!(
                previous.is_some_and(|(_, t)| t >= end),
                "Crystal records do not cover requested end"
            );
        }
        collect_packets(
            records,
            |r| r.timestamp_ns,
            end,
            |record| {
                let timestamp = u64::try_from(record.timestamp_ns)?;
                let mut updates = Vec::new();
                let mut last_log = None;
                for log in record.trades {
                    ensure!(
                        log["removed"].as_bool() != Some(true),
                        "removed Crystal log in archive"
                    );
                    ensure!(
                        log["address"]
                            .as_str()
                            .is_some_and(|v| v.eq_ignore_ascii_case(&record.router_address))
                            && log["blockHash"].as_str() == Some(&record.block_hash)
                            && log["topics"][0]
                                .as_str()
                                .is_some_and(|v| v.eq_ignore_ascii_case(&trade_topic()))
                            && log["topics"][1]
                                .as_str()
                                .is_some_and(|v| v.eq_ignore_ascii_case(&format!(
                                    "0x{:0>64}",
                                    &record.market.address[2..]
                                ))),
                        "Crystal trade identity mismatch"
                    );
                    ensure!(
                        parse_hex_u64(
                            log["blockNumber"]
                                .as_str()
                                .context("missing block number")?
                        )? == record.block_number,
                        "Crystal trade block mismatch"
                    );
                    let index =
                        parse_hex_u64(log["logIndex"].as_str().context("missing log index")?)?;
                    ensure!(
                        last_log.is_none_or(|prev| index > prev),
                        "Crystal trades duplicate or out of order"
                    );
                    last_log = Some(index);
                    updates.push(MarketDataUpdate::trade_update(
                        instrument.clone(),
                        decode_trade(
                            market,
                            timestamp,
                            log["data"].as_str().context("missing trade data")?,
                        )?,
                    ));
                }
                // Do not expose block-end book state before that block's trades.
                updates.push(MarketDataUpdate::book_snapshot(decode_snapshot(
                    market,
                    timestamp,
                    &record.snapshot,
                )?));
                Ok(updates)
            },
            #[cfg(feature = "profiling")]
            profile,
        )
    }
}
