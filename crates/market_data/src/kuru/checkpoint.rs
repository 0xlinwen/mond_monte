use super::*;

#[derive(Default, Serialize, Deserialize)]
pub(super) struct CheckpointFile {
    pub(super) next_block: Option<u64>,
    pub(super) last_position: Option<PersistedPosition>,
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

    pub(super) fn market(&self, address: &Address20) -> Option<&PersistedMarketState> {
        let address_hex = address_hex(address);
        self.markets
            .iter()
            .find(|market| market.address_hex.eq_ignore_ascii_case(&address_hex))
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct PersistedMarketState {
    pub(super) symbol: String,
    pub(super) address_hex: String,
    pub(super) last_snapshot_minute_ns: Option<i64>,
    pub(super) last_position: Option<PersistedPosition>,
    pub(super) orders: Vec<PersistedOrder>,
    pub(super) incremental_file: Option<PersistedOpenFile>,
    pub(super) snapshot_file: Option<PersistedOpenFile>,
}

#[derive(Serialize, Deserialize, Clone)]
pub(super) struct PersistedOpenFile {
    pub(super) window_start_ns: i64,
    pub(super) marker_hex: String,
}

#[derive(Serialize, Deserialize)]
pub(super) struct PersistedOrder {
    pub(super) order_id: u64,
    pub(super) owner_hex: String,
    pub(super) side: String,
    pub(super) price_raw: u64,
    pub(super) size_raw_decimal: String,
    pub(super) last_block_number: u64,
    pub(super) last_transaction_hash_hex: String,
    pub(super) last_log_index: u64,
    pub(super) last_timestamp_ns: i64,
}

impl PersistedOrder {
    pub(super) fn from_active_order(order: ActiveOrder) -> Self {
        Self {
            order_id: order.order_id,
            owner_hex: address_hex(&order.owner),
            side: match order.side {
                Side::Buy => "Buy".to_string(),
                Side::Sell => "Sell".to_string(),
            },
            price_raw: order.price_raw,
            size_raw_decimal: order.size_raw.to_str_radix(10),
            last_block_number: order.last_block_number,
            last_transaction_hash_hex: hash_hex(&order.last_transaction_hash),
            last_log_index: order.last_log_index,
            last_timestamp_ns: order.last_timestamp_ns,
        }
    }

    pub(super) fn to_active_order(&self) -> Result<ActiveOrder> {
        Ok(ActiveOrder {
            order_id: self.order_id,
            owner: parse_address(&self.owner_hex)?,
            side: match self.side.as_str() {
                "Buy" => Side::Buy,
                "Sell" => Side::Sell,
                other => bail!("invalid persisted side {other}"),
            },
            price_raw: self.price_raw,
            size_raw: parse_decimal_biguint(&self.size_raw_decimal)?,
            last_block_number: self.last_block_number,
            last_transaction_hash: parse_hash32(&self.last_transaction_hash_hex)?,
            last_log_index: self.last_log_index,
            last_timestamp_ns: self.last_timestamp_ns,
        })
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
