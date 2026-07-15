use super::*;

#[derive(Default, Serialize, Deserialize)]
pub(super) struct CheckpointFile {
    pub(super) next_block: Option<u64>,
    pub(super) markets: Vec<PersistedMarketState>,
}

impl CheckpointFile {
    pub(super) fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        serde_json::from_str(&raw).with_context(|| format!("failed to decode {}", path.display()))
    }

    pub(super) fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }
        let tmp = path.with_extension("json.tmp");
        let payload = serde_json::to_vec_pretty(self).context("failed to encode checkpoint")?;
        fs::write(&tmp, payload).with_context(|| format!("failed to write {}", tmp.display()))?;
        fs::rename(&tmp, path)
            .with_context(|| format!("failed to rename {} -> {}", tmp.display(), path.display()))
    }

    pub(super) fn market(&self, market_id: u64) -> Option<&PersistedMarketState> {
        self.markets
            .iter()
            .find(|market| market.market_id == market_id)
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct PersistedMarketState {
    pub(super) market_id: u64,
    pub(super) symbol: String,
    pub(super) order_book_address_hex: String,
    pub(super) price_scale: PersistedScale,
    pub(super) size_scale: PersistedScale,
    pub(super) last_snapshot_minute_ns: Option<i64>,
    pub(super) next_queue_sequence: Option<u64>,
    pub(super) last_position: Option<PersistedPosition>,
    pub(super) orders: Vec<PersistedOrder>,
    pub(super) event_file: Option<PersistedOpenFile>,
    pub(super) snapshot_file: Option<PersistedOpenFile>,
}

#[derive(Serialize, Deserialize, Clone)]
pub(super) struct PersistedOpenFile {
    pub(super) window_start_ns: i64,
    pub(super) marker_hex: String,
}

#[derive(Serialize, Deserialize)]
pub(super) struct PersistedScale {
    pub(super) numerator_decimal: String,
    pub(super) denominator_decimal: String,
}

impl PersistedScale {
    pub(super) fn from_scale(scale: &Scale) -> Self {
        Self {
            numerator_decimal: scale.numerator.to_str_radix(10),
            denominator_decimal: scale.denominator.to_str_radix(10),
        }
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub(super) struct PersistedPosition {
    pub(super) block_number: u64,
    pub(super) transaction_index: u64,
    pub(super) log_index: u64,
    pub(super) transaction_hash_hex: String,
    pub(super) block_hash_hex: Option<String>,
}

impl PersistedPosition {
    pub(super) fn from_event(event: &DecodedEvent) -> Self {
        Self {
            block_number: event.block_number,
            transaction_index: event.transaction_index,
            log_index: event.log_index,
            transaction_hash_hex: hash_hex(&event.transaction_hash),
            block_hash_hex: event.block_hash.map(|hash| hash_hex(&hash)),
        }
    }

    pub(super) fn to_position(&self) -> Result<Self> {
        parse_hash32(&self.transaction_hash_hex)?;
        if let Some(hash) = &self.block_hash_hex {
            parse_hash32(hash)?;
        }
        Ok(self.clone())
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct PersistedOrder {
    order_id: u64,
    portfolio_hex: String,
    side: String,
    price_raw_decimal: String,
    size_raw_decimal: String,
    reduce_only: bool,
    queue_sequence: u64,
    last_block_number: u64,
    last_transaction_hash_hex: String,
    last_log_index: u64,
    last_timestamp_ns: i64,
}

impl PersistedOrder {
    pub(super) fn from_active_order(order: ActiveOrder) -> Self {
        Self {
            order_id: order.order_id,
            portfolio_hex: address_hex(&order.portfolio),
            side: order.side.label(),
            price_raw_decimal: order.price_raw.to_str_radix(10),
            size_raw_decimal: order.size_raw.to_str_radix(10),
            reduce_only: order.reduce_only,
            queue_sequence: order.queue_sequence,
            last_block_number: order.last_block_number,
            last_transaction_hash_hex: hash_hex(&order.last_transaction_hash),
            last_log_index: order.last_log_index,
            last_timestamp_ns: order.last_timestamp_ns,
        }
    }

    pub(super) fn to_active_order(&self) -> Result<ActiveOrder> {
        Ok(ActiveOrder {
            order_id: self.order_id,
            portfolio: parse_address(&self.portfolio_hex)?,
            side: parse_side_label(&self.side)?,
            price_raw: parse_decimal_biguint(&self.price_raw_decimal)?,
            size_raw: parse_decimal_biguint(&self.size_raw_decimal)?,
            reduce_only: self.reduce_only,
            queue_sequence: self.queue_sequence,
            last_block_number: self.last_block_number,
            last_transaction_hash: parse_hash32(&self.last_transaction_hash_hex)?,
            last_log_index: self.last_log_index,
            last_timestamp_ns: self.last_timestamp_ns,
        })
    }
}

fn parse_side_label(value: &str) -> Result<Side> {
    match value {
        "Buy" => Ok(Side::Buy),
        "Sell" => Ok(Side::Sell),
        other if other.starts_with("Unknown(") && other.ends_with(')') => {
            let raw = other
                .trim_start_matches("Unknown(")
                .trim_end_matches(')')
                .parse()
                .with_context(|| format!("invalid persisted Drake side {other}"))?;
            Ok(Side::Unknown(raw))
        }
        other => bail!("invalid persisted Drake side {other}"),
    }
}

fn parse_decimal_biguint(value: &str) -> Result<BigUint> {
    BigUint::parse_bytes(value.as_bytes(), 10)
        .ok_or_else(|| anyhow!("invalid decimal BigUint {value}"))
}
