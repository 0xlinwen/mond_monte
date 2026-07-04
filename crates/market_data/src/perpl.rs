use crate::avro_files::{
    finalize_avro_file, find_avro_file_by_start, live_segment_end_for, live_segment_start_for,
};
use crate::clickhouse::ClickHouseClient;
use crate::config_refresh::{recv_refresh, spawn_config_watcher};
use crate::diagnostics::{DiagnosticSummary, SummarizedDiagnostics};
use crate::evm_rpc::{
    EvmRpcClient, RpcBlockInfo as BlockInfo, RpcLog, hex_seconds_to_ns, parse_hex_u64,
    parse_new_head_message,
};
use crate::live_publish::{
    BestEffortNatsPublisher, LiveBookLevel, LiveEnvelopeMeta, LiveMarketDataUpdate, LiveSide,
    new_publisher_session_id,
};
use anyhow::{Context, Result, anyhow, bail};
use apache_avro::{Codec, Decimal, Schema, Writer, types::Value};
use chrono::{Datelike, TimeZone, Utc};
use dotenvy::dotenv;
use futures_util::StreamExt;
use num_bigint::{BigInt, BigUint, Sign};
use num_traits::{One, ToPrimitive, Zero};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    env,
    fs::{self, File, OpenOptions},
    io::BufWriter,
    path::{Path, PathBuf},
};
use tokio::time::{self, Duration};

const PERPL_DATA_DIR_NAME: &str = "perpl";
const DEFAULT_INSTANCE_ADDRESS: &str = "0x34b6552d57a35a1d042ccae1951bd1c370112a6f";
const MINUTE_NS: i64 = 60 * 1_000_000_000;
const THREE_HOURS_NS: i64 = 3 * 60 * 60 * 1_000_000_000;
const DIAGNOSTIC_FLUSH_INTERVAL_SECS: u64 = 60;

// Perpl Exchange ABI:
// https://raw.githubusercontent.com/PerplFoundation/dex-sdk/refs/heads/main/abi/dex/Exchange.json
const ORDER_REQUEST_TOPIC0: &str =
    "0x02d2bf39d2355aaa5486487e934403fd3ba3f88c73ab71938cee11931fddeb7b";
const ORDER_PLACED_TOPIC0: &str =
    "0x5d5d31f82cb7d7cf1b09787031cd282c6accc62145d50de980d298bb340a9aba";
const ORDER_CHANGED_TOPIC0: &str =
    "0xbf5d27a683d1ce858f6095fde2cc9837ba595c533e97576c5ff3de4376ccbf3c";
const ORDER_CANCELLED_TOPIC0: &str =
    "0xe9805f82cb3729e97b234bb6bb4f90ea971e2c274201ff71818ebde153e1b0a6";
const MAKER_ORDER_FILLED_TOPIC0: &str =
    "0xf5f5aef063f495816b6982c44c70c97c8fbec2fa24b73487e6542ce021431214";
const TAKER_ORDER_FILLED_TOPIC0: &str =
    "0x5be6b2e974d9a72428e5cb9cf915a5f991d1c862db8cafc9a121bb99b091cb74";
const ORDER_CANCELLED_BY_ADMIN_TOPIC0: &str =
    "0x3669d8cc87cc659246c535cf34b73f019e2da2a48e04d14093701e877fb6eac6";
const ORDER_CANCELLED_BY_LIQUIDATOR_TOPIC0: &str =
    "0xb52688454dfd5028443d05c10bc78a9ca263b7c7645d2e8bfef428d0e8b3b047";
const ORDER_BATCH_COMPLETED_TOPIC0: &str =
    "0xc2813e86d911b51775079b03b9fcab443ec450bc1634cf75dd578874a0af7add";
const CLEARING_EXPIRED_ORDER_TOPIC0: &str =
    "0xb95e250f9f017dcb1bb1806916771df0c04a269e5f46d5db7519382a0f7bb477";
const CLEARING_INVALID_CLOSE_ORDER_TOPIC0: &str =
    "0xae6369c6e529c86dd87431d10e0db70657c834daa75356e1efd7c0ac79f934b7";
const CLEARING_SELF_MATCHING_ORDER_TOPIC0: &str =
    "0x52d5291dc7b477ebda965d0693c67e6ccec5b3667b530305685465384756d3fd";
const CLEARING_FROZEN_ACCOUNT_ORDER_TOPIC0: &str =
    "0x86ad99b48b2565c9720e33335db58e8c7468d6af03a5e6238b20d4a562f5b8b4";
const CLEARING_REMAINING_LOCK_TOPIC0: &str =
    "0x6d6191eb9e6651b10a6b278ab4d021e3c8b8810a0290234d29d74556915d5dcf";
const MAKER_ORDER_SETTLEMENT_FAILED_TOPIC0: &str =
    "0x1c304023b27262393dcde9fe67af613bc45ee4f8c452b031dc393d074031157b";
const ORDER_POST_FAILED_TOPIC0: &str =
    "0x18a118a5bb122057e420b1bcf7903a57ebc749be0d1981d112c6e257e7bd5e88";
const UNABLE_TO_CANCEL_ORDER_TOPIC0: &str =
    "0xa2f88eaf96334c482f1071c105643f009253e044dc7767b94cd01f787c7d92ad";
const ORDER_EVENT_TOPIC0S: &[&str] = &[
    ORDER_REQUEST_TOPIC0,
    ORDER_PLACED_TOPIC0,
    ORDER_CHANGED_TOPIC0,
    ORDER_CANCELLED_TOPIC0,
    MAKER_ORDER_FILLED_TOPIC0,
    TAKER_ORDER_FILLED_TOPIC0,
    ORDER_CANCELLED_BY_ADMIN_TOPIC0,
    ORDER_CANCELLED_BY_LIQUIDATOR_TOPIC0,
    CLEARING_EXPIRED_ORDER_TOPIC0,
    CLEARING_INVALID_CLOSE_ORDER_TOPIC0,
    CLEARING_SELF_MATCHING_ORDER_TOPIC0,
    CLEARING_FROZEN_ACCOUNT_ORDER_TOPIC0,
    CLEARING_REMAINING_LOCK_TOPIC0,
    MAKER_ORDER_SETTLEMENT_FAILED_TOPIC0,
    ORDER_POST_FAILED_TOPIC0,
    UNABLE_TO_CANCEL_ORDER_TOPIC0,
];
const POSITION_CLOSED_TOPIC0: &str =
    "0x599b5f439ed4daf1f28ae8638e5439d3982e8001fb26dd8f70021b38672eb26f";

type Address20 = [u8; 20];
type Hash32 = [u8; 32];

pub async fn run_from_env() -> Result<()> {
    dotenv().ok();

    let event_schema = Box::leak(Box::new(
        Schema::parse_str(include_str!("../schemas/perpl_order_event.avsc"))
            .context("failed to parse Perpl order event schema")?,
    ));
    let snapshot_schema = Box::leak(Box::new(
        Schema::parse_str(include_str!("../schemas/perpl_snapshot.avsc"))
            .context("failed to parse Perpl snapshot schema")?,
    ));
    let config = Config::from_env()?;
    let mut app = App::new(config, event_schema, snapshot_schema).await?;
    app.run().await
}

struct App {
    config: Config,
    event_schema: &'static Schema,
    snapshot_schema: &'static Schema,
    rpc: RpcClient,
    clickhouse: Option<ClickHouseClient>,
    markets: HashMap<u64, MarketRuntime>,
    checkpoint: CheckpointFile,
    next_block: u64,
    latest_head: u64,
    block_cache: HashMap<u64, BlockInfo>,
    current_transaction: Option<Hash32>,
    order_context: Option<PendingOrderContext>,
    unconfigured_market_diagnostics: SummarizedDiagnostics<u64>,
    publisher: BestEffortNatsPublisher,
    publisher_session_id: String,
}

impl App {
    async fn new(
        config: Config,
        event_schema: &'static Schema,
        snapshot_schema: &'static Schema,
    ) -> Result<Self> {
        fs::create_dir_all(&config.data_dir)
            .with_context(|| format!("failed to create {}", config.data_dir.display()))?;

        let rpc = RpcClient::new(
            config.http_rpc_url.clone(),
            config.ws_rpc_url.clone(),
            config.rpc_timeout_secs,
        )?;
        let clickhouse = match (config.end_block, config.clickhouse_url.as_deref()) {
            (Some(_), Some(url)) => Some(ClickHouseClient::new(url, config.rpc_timeout_secs)?),
            _ => None,
        };
        if clickhouse.is_some() {
            eprintln!("using ClickHouse as the Perpl historical log source");
        }
        let publisher = BestEffortNatsPublisher::from_env("perpl-market-data-writer");
        let publisher_session_id = new_publisher_session_id("perpl");
        let latest_head = if let (Some(end_block), Some(_)) = (config.end_block, &clickhouse) {
            end_block
        } else {
            rpc.block_number().await?
        };
        let confirmed_head = if let (Some(end_block), Some(_)) = (config.end_block, &clickhouse) {
            end_block
        } else {
            latest_head.saturating_sub(config.confirmations)
        };
        let checkpoint = CheckpointFile::load(&config.checkpoint_path)?;
        let next_block = checkpoint.next_block.unwrap_or_else(|| {
            config
                .start_block
                .unwrap_or(confirmed_head.saturating_add(1))
        });

        let mut markets = HashMap::new();
        for market_cfg in &config.markets {
            let cp_market = checkpoint.market(market_cfg.id);
            let orders = cp_market
                .map(|market| {
                    market
                        .orders
                        .iter()
                        .map(|order| {
                            let active = order.to_active_order()?;
                            Ok((active.key(), active))
                        })
                        .collect::<Result<HashMap<_, _>>>()
                })
                .transpose()?
                .unwrap_or_default();
            let codec = config.avro_codec.codec();
            let event_writer = RotatingAvroWriter::new(
                DatasetKind::OrderEvent,
                event_schema,
                codec,
                config.data_dir.clone(),
                market_cfg,
                config.instance_address,
                config.segment_duration,
                cp_market.and_then(|market| market.event_file.clone()),
            );
            let snapshot_writer = RotatingAvroWriter::new(
                DatasetKind::OrderBookSnapshot,
                snapshot_schema,
                codec,
                config.data_dir.clone(),
                market_cfg,
                config.instance_address,
                config.segment_duration,
                cp_market.and_then(|market| market.snapshot_file.clone()),
            );
            markets.insert(
                market_cfg.id,
                MarketRuntime {
                    config: market_cfg.clone(),
                    publisher: publisher.clone(),
                    publisher_session_id: publisher_session_id.clone(),
                    live_sequence_number: 0,
                    orders,
                    next_queue_sequence: cp_market
                        .and_then(|market| market.next_queue_sequence)
                        .unwrap_or(1),
                    last_snapshot_minute_ns: cp_market.and_then(|m| m.last_snapshot_minute_ns),
                    last_position: cp_market
                        .and_then(|market| market.last_position.clone())
                        .map(|position| position.to_position())
                        .transpose()?,
                    event_writer,
                    snapshot_writer,
                },
            );
        }

        let mut app = Self {
            config,
            event_schema,
            snapshot_schema,
            rpc,
            clickhouse,
            markets,
            checkpoint,
            next_block,
            latest_head,
            block_cache: HashMap::new(),
            current_transaction: None,
            order_context: None,
            unconfigured_market_diagnostics: SummarizedDiagnostics::new(Duration::from_secs(
                DIAGNOSTIC_FLUSH_INTERVAL_SECS,
            )),
            publisher,
            publisher_session_id,
        };
        app.seed_snapshot_cursors(confirmed_head).await?;
        Ok(app)
    }

    async fn run(&mut self) -> Result<()> {
        self.catch_up_to_confirmed().await?;
        self.flush_and_checkpoint().await?;

        if self.config.end_block.is_some() {
            self.finalize_and_checkpoint().await?;
            return Ok(());
        }

        loop {
            match self.live_loop().await {
                Ok(()) => {
                    self.finalize_and_checkpoint().await?;
                    return Ok(());
                }
                Err(error) => {
                    eprintln!("Perpl websocket loop failed: {error:#}");
                    time::sleep(Duration::from_secs(3)).await;
                }
            }
        }
    }

    async fn live_loop(&mut self) -> Result<()> {
        let (mut ws, subscription_id) = self.rpc.subscribe_new_heads().await?;
        eprintln!("subscribed to Perpl new heads: {subscription_id}");

        let mut tick = time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
        let mut config_refresh = spawn_config_watcher(
            &["PERPL_MARKET_DATA_CONFIG", "MARKET_DATA_CONFIG"],
            || async { Config::from_env() },
        )?;
        loop {
            tokio::select! {
                _ = tick.tick() => {
                    let now_ns = Utc::now()
                        .timestamp_nanos_opt()
                        .context("system clock returned no nanos")?;
                    // Snapshot boundaries are advanced by confirmed block processing.
                    // Advancing them from wall-clock time can write snapshots ahead of
                    // the confirmed event stream when confirmations lag the clock.
                    self.close_expired_writers(now_ns)?;
                    self.flush_and_checkpoint().await?;
                }
                refresh = recv_refresh(&mut config_refresh) => {
                    if let Some(new_config) = refresh {
                        self.refresh_config(new_config)?;
                    } else {
                        config_refresh = None;
                    }
                }
                message = ws.next() => {
                    let message = message.ok_or_else(|| anyhow!("websocket closed"))??;
                    if let Some(head_number) = parse_new_head_message(message, &subscription_id)? {
                        if head_number > self.latest_head {
                            self.latest_head = head_number;
                        }
                        self.catch_up_to_confirmed().await?;
                        self.flush_and_checkpoint().await?;
                    }
                }
            }
        }
    }

    fn refresh_config(&mut self, new_config: Config) -> Result<()> {
        if new_config.instance_address != self.config.instance_address {
            eprintln!(
                "Perpl instance address changed; restart required to apply connection settings"
            );
            return Ok(());
        }

        let new_markets = new_config
            .markets
            .iter()
            .filter(|market| !self.markets.contains_key(&market.id))
            .cloned()
            .collect::<Vec<_>>();
        for market in new_markets {
            self.add_market(market.clone())?;
            eprintln!("hot-added Perpl market {} id {}", market.symbol, market.id);
        }
        self.config.markets = new_config.markets;
        Ok(())
    }

    fn add_market(&mut self, market_cfg: MarketConfig) -> Result<()> {
        let cp_market = self.checkpoint.market(market_cfg.id);
        let orders = cp_market
            .map(|market| {
                market
                    .orders
                    .iter()
                    .map(|order| {
                        let active = order.to_active_order()?;
                        Ok((active.key(), active))
                    })
                    .collect::<Result<HashMap<_, _>>>()
            })
            .transpose()?
            .unwrap_or_default();
        let codec = self.config.avro_codec.codec();
        let event_writer = RotatingAvroWriter::new(
            DatasetKind::OrderEvent,
            self.event_schema,
            codec,
            self.config.data_dir.clone(),
            &market_cfg,
            self.config.instance_address,
            self.config.segment_duration,
            cp_market.and_then(|market| market.event_file.clone()),
        );
        let snapshot_writer = RotatingAvroWriter::new(
            DatasetKind::OrderBookSnapshot,
            self.snapshot_schema,
            codec,
            self.config.data_dir.clone(),
            &market_cfg,
            self.config.instance_address,
            self.config.segment_duration,
            cp_market.and_then(|market| market.snapshot_file.clone()),
        );
        self.markets.insert(
            market_cfg.id,
            MarketRuntime {
                config: market_cfg,
                publisher: self.publisher.clone(),
                publisher_session_id: self.publisher_session_id.clone(),
                live_sequence_number: 0,
                orders,
                next_queue_sequence: cp_market
                    .and_then(|market| market.next_queue_sequence)
                    .unwrap_or(1),
                last_snapshot_minute_ns: cp_market.and_then(|m| m.last_snapshot_minute_ns),
                last_position: cp_market
                    .and_then(|market| market.last_position.clone())
                    .map(|position| position.to_position())
                    .transpose()?,
                event_writer,
                snapshot_writer,
            },
        );
        Ok(())
    }

    async fn catch_up_to_confirmed(&mut self) -> Result<()> {
        if !self.uses_clickhouse_history() {
            let latest_head = self.rpc.block_number().await?;
            if latest_head > self.latest_head {
                self.latest_head = latest_head;
            }
        }

        let confirmed_head = if self.uses_clickhouse_history() {
            self.config.end_block.unwrap_or(self.latest_head)
        } else {
            self.latest_head.saturating_sub(self.config.confirmations)
        };
        let upper_bound = self
            .config
            .end_block
            .map(|end_block| confirmed_head.min(end_block))
            .unwrap_or(confirmed_head);
        if self.next_block > upper_bound {
            return Ok(());
        }

        while self.next_block <= upper_bound {
            let from_block = self.next_block;
            let to_block = upper_bound
                .min(from_block.saturating_add(self.config.rpc_log_block_span.saturating_sub(1)));
            self.process_range(from_block, to_block).await?;
            self.next_block = to_block.saturating_add(1);
            self.flush_and_checkpoint().await?;
        }
        Ok(())
    }

    async fn process_range(&mut self, from_block: u64, to_block: u64) -> Result<()> {
        let raw_logs = self.logs_for_range(from_block, to_block).await?;
        let mut events = Vec::new();
        for raw_log in raw_logs {
            if raw_log.removed.unwrap_or(false) {
                continue;
            }
            if let Some(event) = self.decode_log(raw_log).await? {
                events.push(event);
            }
        }
        events.sort_by_key(|event| (event.block_number, event.transaction_index, event.log_index));

        let range_end_timestamp_ns = self.block_info(to_block).await?.timestamp_ns;
        for event in events {
            let snapshot_target_ns = floor_to_minute(event.timestamp_ns.saturating_sub(1));
            self.prune_expired_orders_before(event.block_number, Some(event.timestamp_ns))?;
            self.emit_snapshots_through(snapshot_target_ns)?;
            self.apply_event(event)?;
        }
        self.prune_expired_orders_before(to_block.saturating_add(1), Some(range_end_timestamp_ns))?;
        self.emit_snapshots_through(floor_to_minute(range_end_timestamp_ns))?;
        Ok(())
    }

    async fn decode_log(&mut self, raw: RpcLog) -> Result<Option<DecodedEvent>> {
        let block_number = parse_hex_u64(&raw.block_number)?;
        let transaction_index = parse_hex_u64(&raw.transaction_index)?;
        let log_index = parse_hex_u64(&raw.log_index)?;
        let transaction_hash = parse_hash32(&raw.transaction_hash)?;
        let block_hash = raw.block_hash.as_deref().map(parse_hash32).transpose()?;
        let timestamp_ns = if let Some(block_timestamp) = raw.block_timestamp.as_deref() {
            hex_seconds_to_ns(block_timestamp)?
        } else {
            self.block_info(block_number).await?.timestamp_ns
        };
        let topic0 = raw
            .topics
            .first()
            .map(|topic| topic.to_ascii_lowercase())
            .ok_or_else(|| anyhow!("Perpl log missing topic0"))?;
        let words = abi_words(&raw.data)?;
        let Some(payload) = decode_payload(&topic0, &words)? else {
            return Ok(None);
        };
        Ok(Some(DecodedEvent {
            block_number,
            transaction_index,
            log_index,
            timestamp_ns,
            transaction_hash,
            block_hash,
            payload,
        }))
    }

    fn apply_event(&mut self, event: DecodedEvent) -> Result<()> {
        if self.current_transaction != Some(event.transaction_hash) {
            self.current_transaction = Some(event.transaction_hash);
            self.order_context = None;
        }

        self.prune_expired_orders_before(event.block_number, Some(event.timestamp_ns))?;
        let normalized = self.normalize_event(&event)?;

        let Some(normalized) = normalized else {
            self.update_order_context(&event);
            return Ok(());
        };
        let should_write = self.should_write_timestamp(event.timestamp_ns);
        let market = self
            .markets
            .get_mut(&normalized.market_id)
            .ok_or_else(|| anyhow!("missing Perpl market {}", normalized.market_id))?;
        let live_updates = if should_write {
            Some(market.live_order_updates(&event, &normalized.payload))
        } else {
            None
        };
        market.last_position = Some(PersistedPosition::from_event(&event));

        match &normalized.payload {
            NormalizedPayload::OrderPlaced(order) => {
                market.insert_order(order, &event);
            }
            NormalizedPayload::OrderChanged(order) => {
                market.change_order(order, &event);
            }
            NormalizedPayload::OrderCancelled {
                account_id,
                order_id,
                ..
            }
            | NormalizedPayload::AuthorityCancelled {
                account_id,
                order_id,
                ..
            } => {
                market.remove_order(*account_id, *order_id);
            }
            NormalizedPayload::ClearingOrder {
                reason,
                account_id,
                order_id,
                ..
            } if *reason != ClearingReason::RemainingLockBeyondBalance => {
                market.remove_order(*account_id, *order_id);
            }
            NormalizedPayload::MakerOrderFilled(fill) => {
                market.fill_maker_order(fill, &event);
            }
            NormalizedPayload::MakerOrderSettlementFailed {
                account_id,
                order_id,
                ..
            } => {
                market.remove_order(*account_id, *order_id);
            }
            NormalizedPayload::OrderRequest(_)
            | NormalizedPayload::TakerOrderFilled(_)
            | NormalizedPayload::ClearingOrder { .. }
            | NormalizedPayload::OrderPostFailed { .. }
            | NormalizedPayload::UnableToCancelOrder { .. }
            | NormalizedPayload::OrderBatchCompleted(_)
            | NormalizedPayload::PositionClosed(_) => {}
        }

        if should_write {
            let avro_value = build_order_event_avro(&event, market, &normalized.payload)?;
            market
                .event_writer
                .append(event.timestamp_ns, avro_value)
                .with_context(|| {
                    format!(
                        "failed to append Perpl order event for {}",
                        market.config.symbol
                    )
                })?;
            if let Some(live_updates) = live_updates {
                match live_updates {
                    Ok(updates) if !updates.is_empty() => {
                        market.publish_live_updates(event.timestamp_ns, updates);
                    }
                    Ok(_) => {}
                    Err(error) => eprintln!(
                        "failed to build Perpl live market-data update for {}: {error:#}",
                        market.config.symbol
                    ),
                }
            }
        }
        self.update_order_context(&event);
        Ok(())
    }

    fn update_order_context(&mut self, event: &DecodedEvent) {
        match &event.payload {
            RawPayload::OrderRequest(request) => {
                self.order_context = Some(PendingOrderContext::new(request.clone()));
            }
            RawPayload::OrderBatchCompleted(_) => {
                self.order_context = None;
            }
            RawPayload::PositionClosed(_) => {
                if let Some(context) = self.order_context.as_mut() {
                    context.position_closed_at_log_index = Some(event.log_index);
                }
            }
            RawPayload::ClearingOrder(clearing)
                if matches!(clearing.reason, ClearingReason::RemainingLockBeyondBalance) =>
            {
                if let Some(context) = self.order_context.as_mut() {
                    context.clearing_remaining_order = true;
                }
            }
            _ => {}
        }
    }

    fn normalize_event(&mut self, event: &DecodedEvent) -> Result<Option<NormalizedEvent>> {
        let context = self.order_context.clone();
        let context_request = context.as_ref().map(|context| context.request.clone());
        let payload = match &event.payload {
            RawPayload::OrderRequest(request) => NormalizedPayload::OrderRequest(request.clone()),
            RawPayload::OrderPlaced(placed) => {
                let Some(request) = context_request.clone() else {
                    eprintln!(
                        "Perpl OrderPlaced at {}:{} missing preceding OrderRequest",
                        event.block_number, event.log_index
                    );
                    return Ok(None);
                };
                let Some(side) = request.order_type.side() else {
                    return Ok(None);
                };
                NormalizedPayload::OrderPlaced(NormalizedOrder {
                    order_id: placed.order_id,
                    account_id: request.account_id,
                    order_type: request.order_type,
                    side,
                    price_raw: request.price_pns.clone(),
                    lot_raw: placed.lot_lns.clone(),
                    expiry_block: request.expiry_block,
                    locked_balance_cns: Some(placed.locked_balance_cns.clone()),
                    amount_cns: Some(placed.amount_cns.clone()),
                    balance_cns: Some(placed.balance_cns.clone()),
                })
            }
            RawPayload::OrderChanged(changed) => {
                let Some(request) = context_request.clone() else {
                    eprintln!(
                        "Perpl OrderChanged for unknown order {} at {}:{}",
                        changed.order_id, event.block_number, event.log_index
                    );
                    return Ok(None);
                };
                let Some((order_type, side)) =
                    self.order_change_book_attrs(&request, changed.order_id)
                else {
                    return Ok(None);
                };
                NormalizedPayload::OrderChanged(NormalizedOrder {
                    order_id: changed.order_id,
                    account_id: request.account_id,
                    order_type,
                    side,
                    price_raw: changed.price_pns.clone(),
                    lot_raw: changed.lot_lns.clone(),
                    expiry_block: changed.expiry_block,
                    locked_balance_cns: Some(changed.locked_balance_cns.clone()),
                    amount_cns: None,
                    balance_cns: Some(changed.balance_cns.clone()),
                })
            }
            RawPayload::OrderCancelled(cancelled) => {
                let Some(request) = context_request.clone() else {
                    eprintln!(
                        "Perpl OrderCancelled at {}:{} missing preceding OrderRequest",
                        event.block_number, event.log_index
                    );
                    return Ok(None);
                };
                NormalizedPayload::OrderCancelled {
                    order_id: request.order_id,
                    account_id: request.account_id,
                    locked_balance_cns: cancelled.locked_balance_cns.clone(),
                    amount_cns: cancelled.amount_cns.clone(),
                    balance_cns: cancelled.balance_cns.clone(),
                }
            }
            RawPayload::AuthorityCancelled(cancelled) => NormalizedPayload::AuthorityCancelled {
                authority: cancelled.authority,
                account_id: cancelled.account_id,
                order_id: cancelled.order_id,
                locked_balance_cns: cancelled.locked_balance_cns.clone(),
            },
            RawPayload::MakerOrderFilled(fill) => {
                let remaining = self
                    .markets
                    .get(&fill.perp_id)
                    .and_then(|market| {
                        market
                            .orders
                            .get(&OrderKey::new(fill.account_id, fill.order_id))
                    })
                    .map(|order| {
                        if context.as_ref().is_some_and(|context| {
                            context.maker_fill_forces_removal(event.log_index, order.order_type)
                        }) {
                            BigUint::zero()
                        } else if order.lot_raw > fill.lot_lns {
                            &order.lot_raw - &fill.lot_lns
                        } else {
                            BigUint::zero()
                        }
                    });
                NormalizedPayload::MakerOrderFilled(NormalizedMakerFill {
                    account_id: fill.account_id,
                    order_id: fill.order_id,
                    price_raw: fill.price_pns.clone(),
                    filled_lot_raw: fill.lot_lns.clone(),
                    fee_cns: fill.fee_cns.clone(),
                    locked_balance_cns: fill.locked_balance_cns.clone(),
                    amount_cns: fill.amount_cns.clone(),
                    balance_cns: fill.balance_cns.clone(),
                    remaining_lot_raw: remaining,
                })
            }
            RawPayload::TakerOrderFilled(fill) => NormalizedPayload::TakerOrderFilled(fill.clone()),
            RawPayload::ClearingOrder(clearing) => NormalizedPayload::ClearingOrder {
                reason: clearing.reason,
                account_id: clearing.account_id,
                order_id: clearing.order_id,
                price_raw: clearing.price_pns.clone(),
                remaining_lot_raw: clearing.remaining_lot_lns.clone(),
                locked_balance_cns: clearing.locked_balance_cns.clone(),
                excessive_locked_balance_cns: clearing.excessive_locked_balance_cns.clone(),
                recycler_account_id: clearing.recycler_account_id,
                recycler_amount_cns: clearing.recycler_amount_cns.clone(),
                recycler_balance_cns: clearing.recycler_balance_cns.clone(),
            },
            RawPayload::OrderPostFailed(failed) => {
                let Some(request) = context_request.clone() else {
                    return Ok(None);
                };
                NormalizedPayload::OrderPostFailed {
                    reason: failed.reason,
                    account_id: request.account_id,
                    order_id: request.order_id,
                }
            }
            RawPayload::UnableToCancelOrder(unable) => {
                let account_id = context_request
                    .as_ref()
                    .map(|request| request.account_id)
                    .unwrap_or(0);
                NormalizedPayload::UnableToCancelOrder {
                    account_id,
                    order_id: unable.order_id,
                }
            }
            RawPayload::MakerOrderSettlementFailed(failed) => {
                NormalizedPayload::MakerOrderSettlementFailed {
                    account_id: failed.account_id,
                    order_id: failed.order_id,
                    order_type: failed.order_type,
                    price_raw: failed.price_pns.clone(),
                    lot_raw: failed.lot_lns.clone(),
                    reason: failed.reason,
                }
            }
            RawPayload::OrderBatchCompleted(completed) => {
                NormalizedPayload::OrderBatchCompleted(completed.clone())
            }
            RawPayload::PositionClosed(position) => {
                NormalizedPayload::PositionClosed(position.clone())
            }
        };

        let market_id = match &event.payload {
            RawPayload::OrderRequest(request) => request.perp_id,
            RawPayload::AuthorityCancelled(cancelled) => cancelled.perp_id,
            RawPayload::MakerOrderFilled(fill) => fill.perp_id,
            RawPayload::ClearingOrder(clearing) => clearing.perp_id,
            RawPayload::UnableToCancelOrder(unable) => unable.perp_id,
            RawPayload::MakerOrderSettlementFailed(failed) => failed.perp_id,
            RawPayload::OrderPlaced(_)
            | RawPayload::OrderChanged(_)
            | RawPayload::OrderCancelled(_)
            | RawPayload::OrderPostFailed(_)
            | RawPayload::TakerOrderFilled(_)
            | RawPayload::OrderBatchCompleted(_)
            | RawPayload::PositionClosed(_) => normalized_payload_market(&payload)
                .or_else(|| context_request.clone().map(|request| request.perp_id))
                .unwrap_or(0),
        };
        if !self.markets.contains_key(&market_id) {
            self.record_unconfigured_market(market_id, event);
            return Ok(None);
        }
        Ok(Some(NormalizedEvent { market_id, payload }))
    }

    fn record_unconfigured_market(&mut self, market_id: u64, event: &DecodedEvent) {
        let result = self.unconfigured_market_diagnostics.record(
            market_id,
            event.block_number,
            event.log_index,
        );
        if let Some(summary) = result.summary {
            Self::log_unconfigured_market_summary(&summary);
        }
        if result.first_seen_key {
            eprintln!(
                "Perpl skipping unconfigured market {market_id} first seen at {}:{}; subsequent events summarized",
                event.block_number, event.log_index
            );
        }
    }

    fn flush_diagnostics_due(&mut self) {
        if let Some(summary) = self.unconfigured_market_diagnostics.flush_due() {
            Self::log_unconfigured_market_summary(&summary);
        }
    }

    fn flush_diagnostics(&mut self) {
        if let Some(summary) = self.unconfigured_market_diagnostics.flush() {
            Self::log_unconfigured_market_summary(&summary);
        }
    }

    fn log_unconfigured_market_summary(summary: &DiagnosticSummary<u64>) {
        let markets = summary
            .keys
            .iter()
            .map(|key| format!("market {}={}", key.key, key.count))
            .collect::<Vec<_>>()
            .join(", ");
        eprintln!(
            "Perpl skipped {} events for unconfigured markets over {}s: {}; blocks {}:{}..{}:{}",
            summary.total_count,
            summary.elapsed.as_secs(),
            markets,
            summary.first_block,
            summary.first_log_index,
            summary.last_block,
            summary.last_log_index
        );
    }

    fn order_change_book_attrs(
        &self,
        request: &OrderRequest,
        order_id: u64,
    ) -> Option<(OrderType, BookSide)> {
        order_change_book_attrs(&self.markets, request, order_id)
    }

    fn emit_snapshots_through(&mut self, target_minute_ns: i64) -> Result<()> {
        let write_start_ns = self.config.write_start_ns;
        let write_end_ns = self.config.write_end_ns;
        for market in self.markets.values_mut() {
            while market.next_snapshot_boundary(target_minute_ns) {
                let snapshot_time = market
                    .last_snapshot_minute_ns
                    .expect("snapshot boundary set");
                if should_write_timestamp(snapshot_time, write_start_ns, write_end_ns) {
                    let snapshot_value = build_snapshot_avro(snapshot_time, market)?;
                    market
                        .snapshot_writer
                        .append(snapshot_time, snapshot_value)
                        .with_context(|| {
                            format!(
                                "failed to append Perpl orderbook snapshot for {}",
                                market.config.symbol
                            )
                        })?;
                    market.publish_live_snapshot(snapshot_time);
                }
            }
        }
        Ok(())
    }

    async fn flush_and_checkpoint(&mut self) -> Result<()> {
        self.prune_expired_orders_before(self.next_block, None)?;
        self.checkpoint.next_block = Some(self.next_block);
        self.checkpoint.markets = self
            .markets
            .values_mut()
            .map(|market| {
                market.event_writer.flush()?;
                market.snapshot_writer.flush()?;
                Ok(PersistedMarketState {
                    market_id: market.config.id,
                    symbol: market.config.symbol.clone(),
                    last_snapshot_minute_ns: market.last_snapshot_minute_ns,
                    next_queue_sequence: Some(market.next_queue_sequence),
                    last_position: market.last_position.clone(),
                    orders: market
                        .orders
                        .values()
                        .cloned()
                        .map(PersistedOrder::from_active_order)
                        .collect(),
                    event_file: market.event_writer.current_file_state(),
                    snapshot_file: market.snapshot_writer.current_file_state(),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        self.checkpoint.save(&self.config.checkpoint_path)?;
        self.flush_diagnostics_due();
        Ok(())
    }

    async fn finalize_and_checkpoint(&mut self) -> Result<()> {
        for market in self.markets.values_mut() {
            market.event_writer.close()?;
            market.snapshot_writer.close()?;
        }
        self.flush_and_checkpoint().await?;
        self.flush_diagnostics();
        Ok(())
    }

    fn close_expired_writers(&mut self, now_ns: i64) -> Result<()> {
        for market in self.markets.values_mut() {
            market.event_writer.close_expired(now_ns)?;
            market.snapshot_writer.close_expired(now_ns)?;
        }
        Ok(())
    }

    fn prune_expired_orders_before(
        &mut self,
        block_number: u64,
        live_timestamp_ns: Option<i64>,
    ) -> Result<()> {
        let should_publish = live_timestamp_ns.is_some_and(|timestamp_ns| {
            should_write_timestamp(
                timestamp_ns,
                self.config.write_start_ns,
                self.config.write_end_ns,
            )
        });
        for market in self.markets.values_mut() {
            let live_updates = market.prune_expired_orders_before(block_number)?;
            if should_publish && !live_updates.is_empty() {
                market.publish_live_updates(
                    live_timestamp_ns.expect("should_publish requires a timestamp"),
                    live_updates,
                );
            }
        }
        Ok(())
    }

    async fn block_info(&mut self, block_number: u64) -> Result<BlockInfo> {
        if let Some(info) = self.block_cache.get(&block_number) {
            return Ok(info.clone());
        }
        let info = if let Some(clickhouse) = &self.clickhouse {
            clickhouse.block_info(block_number).await
        } else {
            self.rpc.block_info(block_number).await
        }?;
        self.block_cache.insert(block_number, info.clone());
        Ok(info)
    }

    async fn seed_snapshot_cursors(&mut self, confirmed_head: u64) -> Result<()> {
        if self
            .markets
            .values()
            .all(|market| market.last_snapshot_minute_ns.is_some())
        {
            return Ok(());
        }
        let seed_ts = if self.next_block <= confirmed_head {
            self.block_info(self.next_block).await?.timestamp_ns
        } else {
            Utc::now()
                .timestamp_nanos_opt()
                .context("system clock returned no nanos")?
        };
        for market in self.markets.values_mut() {
            if market.last_snapshot_minute_ns.is_some() {
                continue;
            }
            market.last_snapshot_minute_ns = Some(floor_to_minute(seed_ts) - MINUTE_NS);
        }
        Ok(())
    }

    async fn logs_for_range(&self, from_block: u64, to_block: u64) -> Result<Vec<RpcLog>> {
        if let Some(clickhouse) = &self.clickhouse {
            return clickhouse
                .logs_by_address(
                    &address_hex(&self.config.instance_address),
                    ORDER_EVENT_TOPIC0S,
                    from_block,
                    to_block,
                )
                .await
                .with_context(|| {
                    format!(
                        "failed to fetch Perpl ClickHouse logs in blocks {from_block}..{to_block}"
                    )
                });
        }
        self.rpc
            .logs(self.config.instance_address, from_block, to_block)
            .await
            .with_context(|| {
                format!("failed to fetch Perpl RPC logs in blocks {from_block}..{to_block}")
            })
    }

    fn uses_clickhouse_history(&self) -> bool {
        self.clickhouse.is_some() && self.config.end_block.is_some()
    }

    fn should_write_timestamp(&self, timestamp_ns: i64) -> bool {
        should_write_timestamp(
            timestamp_ns,
            self.config.write_start_ns,
            self.config.write_end_ns,
        )
    }
}

fn order_change_book_attrs(
    markets: &HashMap<u64, MarketRuntime>,
    request: &OrderRequest,
    order_id: u64,
) -> Option<(OrderType, BookSide)> {
    if let Some(side) = request.order_type.side() {
        return Some((request.order_type, side));
    }
    if request.order_type != OrderType::Change {
        return None;
    }
    markets
        .get(&request.perp_id)?
        .orders
        .get(&OrderKey::new(request.account_id, order_id))
        .map(|order| (order.order_type, order.side))
}

struct MarketRuntime {
    config: MarketConfig,
    publisher: BestEffortNatsPublisher,
    publisher_session_id: String,
    live_sequence_number: i64,
    orders: HashMap<OrderKey, ActiveOrder>,
    next_queue_sequence: u64,
    last_snapshot_minute_ns: Option<i64>,
    last_position: Option<PersistedPosition>,
    event_writer: RotatingAvroWriter,
    snapshot_writer: RotatingAvroWriter,
}

impl MarketRuntime {
    fn next_snapshot_boundary(&mut self, target_minute_ns: i64) -> bool {
        let next = self
            .last_snapshot_minute_ns
            .unwrap_or(target_minute_ns - MINUTE_NS)
            + MINUTE_NS;
        if next <= target_minute_ns {
            self.last_snapshot_minute_ns = Some(next);
            return true;
        }
        false
    }

    fn publish_live_snapshot(&mut self, snapshot_time_ns: i64) {
        match self.live_snapshot_update() {
            Ok(update) => self.publish_live_updates(snapshot_time_ns, vec![update]),
            Err(error) => eprintln!(
                "failed to build Perpl live market-data snapshot for {}: {error:#}",
                self.config.symbol
            ),
        }
    }

    fn publish_live_updates(&mut self, timestamp_ns: i64, updates: Vec<LiveMarketDataUpdate>) {
        let sequence_number = self.live_sequence_number;
        self.live_sequence_number += 1;
        let meta = LiveEnvelopeMeta::new(
            "PERPL",
            self.config.symbol.clone(),
            sequence_number,
            &self.publisher_session_id,
            timestamp_ns,
            timestamp_ns,
        )
        .with_market_type("perp");
        self.publisher.publish_envelope(meta, updates);
    }

    fn live_order_updates(
        &self,
        event: &DecodedEvent,
        payload: &NormalizedPayload,
    ) -> Result<Vec<LiveMarketDataUpdate>> {
        match payload {
            NormalizedPayload::OrderPlaced(order) | NormalizedPayload::OrderChanged(order) => {
                Ok(vec![self.live_order_delta(order)?])
            }
            NormalizedPayload::OrderCancelled {
                account_id,
                order_id,
                ..
            }
            | NormalizedPayload::AuthorityCancelled {
                account_id,
                order_id,
                ..
            } => {
                let previous_order = self.orders.get(&OrderKey::new(*account_id, *order_id));
                let Some(side) = previous_order.map(|order| order.side) else {
                    return Ok(Vec::new());
                };
                let Some(price) = previous_order
                    .map(|order| {
                        scaled_biguint_to_f64(&order.price_raw, self.config.price_decimals)
                    })
                    .transpose()?
                else {
                    return Ok(Vec::new());
                };
                Ok(vec![LiveMarketDataUpdate::OrderBookDelta {
                    side: side.live_side(),
                    price,
                    qty_before: None,
                    qty_after: 0.0,
                    order_id: perpl_order_id(*account_id, *order_id),
                    order_qty_after: 0.0,
                    previous_order_side: None,
                    previous_order_price: None,
                }])
            }
            NormalizedPayload::ClearingOrder {
                account_id,
                order_id,
                price_raw,
                ..
            } => {
                let previous_order = self.orders.get(&OrderKey::new(*account_id, *order_id));
                let Some(side) = previous_order.map(|order| order.side) else {
                    return Ok(Vec::new());
                };
                let price = previous_order
                    .map(|order| {
                        scaled_biguint_to_f64(&order.price_raw, self.config.price_decimals)
                    })
                    .transpose()?
                    .or_else(|| {
                        price_raw
                            .as_ref()
                            .map(|raw| scaled_biguint_to_f64(raw, self.config.price_decimals))
                            .transpose()
                            .ok()
                            .flatten()
                    });
                let Some(price) = price else {
                    return Ok(Vec::new());
                };
                Ok(vec![LiveMarketDataUpdate::OrderBookDelta {
                    side: side.live_side(),
                    price,
                    qty_before: None,
                    qty_after: 0.0,
                    order_id: perpl_order_id(*account_id, *order_id),
                    order_qty_after: 0.0,
                    previous_order_side: None,
                    previous_order_price: None,
                }])
            }
            NormalizedPayload::MakerOrderSettlementFailed {
                account_id,
                order_id,
                order_type,
                price_raw,
                ..
            } => {
                let previous_order = self.orders.get(&OrderKey::new(*account_id, *order_id));
                let Some(side) = previous_order
                    .map(|order| order.side)
                    .or_else(|| OrderType::parse(*order_type).side())
                else {
                    return Ok(Vec::new());
                };
                let price = previous_order
                    .map(|order| {
                        scaled_biguint_to_f64(&order.price_raw, self.config.price_decimals)
                    })
                    .transpose()?
                    .unwrap_or(scaled_biguint_to_f64(
                        price_raw,
                        self.config.price_decimals,
                    )?);
                Ok(vec![LiveMarketDataUpdate::OrderBookDelta {
                    side: side.live_side(),
                    price,
                    qty_before: None,
                    qty_after: 0.0,
                    order_id: perpl_order_id(*account_id, *order_id),
                    order_qty_after: 0.0,
                    previous_order_side: None,
                    previous_order_price: None,
                }])
            }
            NormalizedPayload::MakerOrderFilled(fill) => {
                let key = OrderKey::new(fill.account_id, fill.order_id);
                let Some(order_before) = self.orders.get(&key) else {
                    return Ok(Vec::new());
                };
                let remaining_lot_raw = fill.remaining_lot_raw.clone().unwrap_or_else(|| {
                    if fill.filled_lot_raw >= order_before.lot_raw {
                        BigUint::zero()
                    } else {
                        &order_before.lot_raw - &fill.filled_lot_raw
                    }
                });
                let side = order_before.side;
                let price =
                    scaled_biguint_to_f64(&order_before.price_raw, self.config.price_decimals)?;
                let filled_lot =
                    scaled_biguint_to_f64(&fill.filled_lot_raw, self.config.size_decimals)?;
                let remaining_lot =
                    scaled_biguint_to_f64(&remaining_lot_raw, self.config.size_decimals)?;
                Ok(vec![
                    LiveMarketDataUpdate::OrderBookDelta {
                        side: side.live_side(),
                        price,
                        qty_before: None,
                        qty_after: remaining_lot,
                        order_id: perpl_order_id(fill.account_id, fill.order_id),
                        order_qty_after: remaining_lot,
                        previous_order_side: None,
                        previous_order_price: None,
                    },
                    LiveMarketDataUpdate::Trade {
                        side: side.taker_live_side(),
                        price,
                        quantity: filled_lot,
                        trade_id: Some(format!(
                            "{}:{}",
                            hash_hex(&event.transaction_hash),
                            event.log_index
                        )),
                    },
                ])
            }
            NormalizedPayload::OrderRequest(_)
            | NormalizedPayload::TakerOrderFilled(_)
            | NormalizedPayload::OrderPostFailed { .. }
            | NormalizedPayload::UnableToCancelOrder { .. }
            | NormalizedPayload::OrderBatchCompleted(_)
            | NormalizedPayload::PositionClosed(_) => Ok(Vec::new()),
        }
    }

    fn live_order_delta(&self, order: &NormalizedOrder) -> Result<LiveMarketDataUpdate> {
        let order_qty_after = scaled_biguint_to_f64(&order.lot_raw, self.config.size_decimals)?;
        let previous_order = self.orders.get(&order.key()).filter(|previous| {
            previous.side != order.side || previous.price_raw != order.price_raw
        });
        let previous_order_side = previous_order.map(|order| order.side.live_side());
        let previous_order_price = previous_order
            .map(|order| scaled_biguint_to_f64(&order.price_raw, self.config.price_decimals))
            .transpose()?;
        Ok(LiveMarketDataUpdate::OrderBookDelta {
            side: order.side.live_side(),
            price: scaled_biguint_to_f64(&order.price_raw, self.config.price_decimals)?,
            qty_before: None,
            qty_after: order_qty_after,
            order_id: perpl_order_id(order.account_id, order.order_id),
            order_qty_after,
            previous_order_side,
            previous_order_price,
        })
    }

    fn live_snapshot_update(&self) -> Result<LiveMarketDataUpdate> {
        let mut bid_levels: BTreeMap<BigUint, BigUint> = BTreeMap::new();
        let mut ask_levels: BTreeMap<BigUint, BigUint> = BTreeMap::new();
        for order in self.orders.values() {
            let levels = match order.side {
                BookSide::Buy => &mut bid_levels,
                BookSide::Sell => &mut ask_levels,
            };
            let entry = levels
                .entry(order.price_raw.clone())
                .or_insert_with(BigUint::zero);
            *entry += &order.lot_raw;
        }
        let bids = bid_levels
            .iter()
            .rev()
            .map(|(price_raw, lot_raw)| {
                Ok(LiveBookLevel::new(
                    scaled_biguint_to_f64(price_raw, self.config.price_decimals)?,
                    scaled_biguint_to_f64(lot_raw, self.config.size_decimals)?,
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        let asks = ask_levels
            .iter()
            .map(|(price_raw, lot_raw)| {
                Ok(LiveBookLevel::new(
                    scaled_biguint_to_f64(price_raw, self.config.price_decimals)?,
                    scaled_biguint_to_f64(lot_raw, self.config.size_decimals)?,
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(LiveMarketDataUpdate::BookSnapshot { bids, asks })
    }

    fn insert_order(&mut self, order: &NormalizedOrder, event: &DecodedEvent) {
        let queue_sequence = self.allocate_queue_sequence();
        self.orders.insert(
            order.key(),
            ActiveOrder {
                order_id: order.order_id,
                account_id: order.account_id,
                order_type: order.order_type,
                side: order.side,
                price_raw: order.price_raw.clone(),
                lot_raw: order.lot_raw.clone(),
                expiry_block: order.expiry_block,
                queue_sequence,
                last_block_number: event.block_number,
                last_transaction_hash: event.transaction_hash,
                last_log_index: event.log_index,
                last_timestamp_ns: event.timestamp_ns,
            },
        );
    }

    fn change_order(&mut self, order: &NormalizedOrder, event: &DecodedEvent) {
        let key = order.key();
        let queue_sequence = match self.orders.get(&key) {
            Some(active) if active.price_raw == order.price_raw => active.queue_sequence,
            _ => self.allocate_queue_sequence(),
        };
        let active = self.orders.entry(key).or_insert_with(|| ActiveOrder {
            order_id: order.order_id,
            account_id: order.account_id,
            order_type: order.order_type,
            side: order.side,
            price_raw: order.price_raw.clone(),
            lot_raw: BigUint::zero(),
            expiry_block: order.expiry_block,
            queue_sequence,
            last_block_number: event.block_number,
            last_transaction_hash: event.transaction_hash,
            last_log_index: event.log_index,
            last_timestamp_ns: event.timestamp_ns,
        });
        active.queue_sequence = queue_sequence;
        active.account_id = order.account_id;
        active.order_type = order.order_type;
        active.side = order.side;
        active.price_raw = order.price_raw.clone();
        active.lot_raw = order.lot_raw.clone();
        active.expiry_block = order.expiry_block;
        active.last_block_number = event.block_number;
        active.last_transaction_hash = event.transaction_hash;
        active.last_log_index = event.log_index;
        active.last_timestamp_ns = event.timestamp_ns;
        if active.lot_raw.is_zero() {
            self.orders.remove(&key);
        }
    }

    fn fill_maker_order(&mut self, fill: &NormalizedMakerFill, event: &DecodedEvent) {
        let mut remove_order = false;
        let key = OrderKey::new(fill.account_id, fill.order_id);
        if let Some(order) = self.orders.get_mut(&key) {
            if let Some(remaining_lot) = &fill.remaining_lot_raw {
                if remaining_lot.is_zero() {
                    remove_order = true;
                } else {
                    order.lot_raw = remaining_lot.clone();
                    order.last_block_number = event.block_number;
                    order.last_transaction_hash = event.transaction_hash;
                    order.last_log_index = event.log_index;
                    order.last_timestamp_ns = event.timestamp_ns;
                }
            } else if fill.filled_lot_raw >= order.lot_raw {
                remove_order = true;
            } else {
                order.lot_raw -= &fill.filled_lot_raw;
                order.last_block_number = event.block_number;
                order.last_transaction_hash = event.transaction_hash;
                order.last_log_index = event.log_index;
                order.last_timestamp_ns = event.timestamp_ns;
            }
        }
        if remove_order {
            self.orders.remove(&key);
        }
    }

    fn remove_order(&mut self, account_id: u64, order_id: u64) {
        self.orders.remove(&OrderKey::new(account_id, order_id));
    }

    fn prune_expired_orders_before(
        &mut self,
        block_number: u64,
    ) -> Result<Vec<LiveMarketDataUpdate>> {
        let expired_updates = self
            .orders
            .values()
            .filter(|order| order.expires_before(block_number))
            .map(|order| self.live_order_removal(order))
            .collect::<Result<Vec<_>>>()?;
        self.orders
            .retain(|_, order| !order.expires_before(block_number));
        Ok(expired_updates)
    }

    fn live_order_removal(&self, order: &ActiveOrder) -> Result<LiveMarketDataUpdate> {
        Ok(LiveMarketDataUpdate::OrderBookDelta {
            side: order.side.live_side(),
            price: scaled_biguint_to_f64(&order.price_raw, self.config.price_decimals)?,
            qty_before: None,
            qty_after: 0.0,
            order_id: perpl_order_id(order.account_id, order.order_id),
            order_qty_after: 0.0,
            previous_order_side: None,
            previous_order_price: None,
        })
    }

    fn allocate_queue_sequence(&mut self) -> u64 {
        let sequence = self.next_queue_sequence;
        self.next_queue_sequence = self.next_queue_sequence.saturating_add(1);
        sequence
    }
}

#[derive(Clone)]
struct ActiveOrder {
    order_id: u64,
    account_id: u64,
    order_type: OrderType,
    side: BookSide,
    price_raw: BigUint,
    lot_raw: BigUint,
    expiry_block: Option<u64>,
    queue_sequence: u64,
    last_block_number: u64,
    last_transaction_hash: Hash32,
    last_log_index: u64,
    last_timestamp_ns: i64,
}

impl ActiveOrder {
    fn key(&self) -> OrderKey {
        OrderKey::new(self.account_id, self.order_id)
    }

    fn expires_before(&self, block_number: u64) -> bool {
        self.expiry_block
            .is_some_and(|expiry_block| expiry_block < block_number)
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct OrderKey {
    account_id: u64,
    order_id: u64,
}

impl OrderKey {
    fn new(account_id: u64, order_id: u64) -> Self {
        Self {
            account_id,
            order_id,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BookSide {
    Buy,
    Sell,
}

impl BookSide {
    fn avro_enum(self) -> Value {
        match self {
            BookSide::Buy => Value::Enum(1, "Buy".to_string()),
            BookSide::Sell => Value::Enum(2, "Sell".to_string()),
        }
    }

    fn live_side(self) -> LiveSide {
        match self {
            BookSide::Buy => LiveSide::Buy,
            BookSide::Sell => LiveSide::Sell,
        }
    }

    fn taker_live_side(self) -> LiveSide {
        match self {
            BookSide::Buy => LiveSide::Sell,
            BookSide::Sell => LiveSide::Buy,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum OrderType {
    OpenLong,
    OpenShort,
    CloseLong,
    CloseShort,
    Cancel,
    IncreasePositionCollateral,
    Change,
    Unknown(u64),
}

impl OrderType {
    fn parse(value: u64) -> Self {
        match value {
            0 => Self::OpenLong,
            1 => Self::OpenShort,
            2 => Self::CloseLong,
            3 => Self::CloseShort,
            4 => Self::Cancel,
            5 => Self::IncreasePositionCollateral,
            6 => Self::Change,
            other => Self::Unknown(other),
        }
    }

    fn side(self) -> Option<BookSide> {
        match self {
            Self::OpenLong | Self::CloseShort => Some(BookSide::Buy),
            Self::OpenShort | Self::CloseLong => Some(BookSide::Sell),
            Self::Cancel | Self::IncreasePositionCollateral | Self::Change | Self::Unknown(_) => {
                None
            }
        }
    }

    fn request_avro_enum(self) -> Value {
        match self {
            Self::OpenLong => Value::Enum(0, "OpenLong".to_string()),
            Self::OpenShort => Value::Enum(1, "OpenShort".to_string()),
            Self::CloseLong => Value::Enum(2, "CloseLong".to_string()),
            Self::CloseShort => Value::Enum(3, "CloseShort".to_string()),
            Self::Cancel => Value::Enum(4, "Cancel".to_string()),
            Self::IncreasePositionCollateral => {
                Value::Enum(5, "IncreasePositionCollateral".to_string())
            }
            Self::Change => Value::Enum(6, "Change".to_string()),
            Self::Unknown(_) => Value::Enum(7, "Unknown".to_string()),
        }
    }

    fn book_order_avro_enum(self) -> Value {
        match self {
            Self::OpenLong => Value::Enum(0, "OpenLong".to_string()),
            Self::OpenShort => Value::Enum(1, "OpenShort".to_string()),
            Self::CloseLong => Value::Enum(2, "CloseLong".to_string()),
            Self::CloseShort => Value::Enum(3, "CloseShort".to_string()),
            Self::Cancel => Value::Enum(4, "Cancel".to_string()),
            Self::IncreasePositionCollateral | Self::Change | Self::Unknown(_) => {
                Value::Enum(5, "Unknown".to_string())
            }
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::OpenLong => "OpenLong",
            Self::OpenShort => "OpenShort",
            Self::CloseLong => "CloseLong",
            Self::CloseShort => "CloseShort",
            Self::Cancel => "Cancel",
            Self::IncreasePositionCollateral => "IncreasePositionCollateral",
            Self::Change => "Change",
            Self::Unknown(_) => "Unknown",
        }
    }
}

#[derive(Clone)]
struct DecodedEvent {
    block_number: u64,
    transaction_index: u64,
    log_index: u64,
    timestamp_ns: i64,
    transaction_hash: Hash32,
    block_hash: Option<Hash32>,
    payload: RawPayload,
}

#[derive(Clone)]
enum RawPayload {
    OrderRequest(OrderRequest),
    OrderPlaced(OrderPlaced),
    OrderChanged(OrderChanged),
    OrderCancelled(OrderCancelled),
    AuthorityCancelled(AuthorityCancelled),
    MakerOrderFilled(MakerOrderFilled),
    TakerOrderFilled(TakerOrderFilled),
    ClearingOrder(ClearingOrder),
    OrderPostFailed(OrderPostFailed),
    UnableToCancelOrder(UnableToCancelOrder),
    MakerOrderSettlementFailed(MakerOrderSettlementFailed),
    OrderBatchCompleted(OrderBatchCompleted),
    PositionClosed(PositionClosed),
}

#[derive(Clone)]
struct PendingOrderContext {
    request: OrderRequest,
    clearing_remaining_order: bool,
    position_closed_at_log_index: Option<u64>,
}

impl PendingOrderContext {
    fn new(request: OrderRequest) -> Self {
        Self {
            request,
            clearing_remaining_order: false,
            position_closed_at_log_index: None,
        }
    }

    fn maker_fill_forces_removal(&self, log_index: u64, order_type: OrderType) -> bool {
        if self.clearing_remaining_order {
            return true;
        }
        if !matches!(order_type, OrderType::CloseLong | OrderType::CloseShort) {
            return false;
        }
        let Some(position_closed_at) = self.position_closed_at_log_index else {
            return false;
        };
        log_index.checked_sub(1) == Some(position_closed_at)
            || log_index.checked_sub(2) == Some(position_closed_at)
    }
}

#[derive(Clone)]
struct OrderRequest {
    perp_id: u64,
    account_id: u64,
    order_desc_id: u64,
    order_id: u64,
    order_type: OrderType,
    price_pns: BigUint,
    lot_lns: BigUint,
    expiry_block: Option<u64>,
    post_only: bool,
    fill_or_kill: bool,
    immediate_or_cancel: bool,
    max_matches: u64,
    leverage_hdths: u64,
    last_execution_block: Option<u64>,
    amount_cns: BigInt,
    max_neg_pnl_collat_bps: u64,
    gas_left: u64,
}

#[derive(Clone)]
struct OrderPlaced {
    order_id: u64,
    lot_lns: BigUint,
    locked_balance_cns: BigUint,
    amount_cns: BigInt,
    balance_cns: BigUint,
}

#[derive(Clone)]
struct OrderChanged {
    order_id: u64,
    price_pns: BigUint,
    lot_lns: BigUint,
    expiry_block: Option<u64>,
    locked_balance_cns: BigUint,
    balance_cns: BigUint,
}

#[derive(Clone)]
struct OrderCancelled {
    locked_balance_cns: BigUint,
    amount_cns: BigInt,
    balance_cns: BigUint,
}

#[derive(Clone, Copy)]
enum CancelAuthority {
    Admin,
    Liquidator,
}

#[derive(Clone)]
struct AuthorityCancelled {
    authority: CancelAuthority,
    perp_id: u64,
    account_id: u64,
    order_id: u64,
    locked_balance_cns: BigUint,
}

#[derive(Clone)]
struct MakerOrderFilled {
    perp_id: u64,
    account_id: u64,
    order_id: u64,
    price_pns: BigUint,
    lot_lns: BigUint,
    fee_cns: BigUint,
    locked_balance_cns: BigUint,
    amount_cns: BigInt,
    balance_cns: BigUint,
}

#[derive(Clone)]
struct TakerOrderFilled {
    entry_price_pns: BigUint,
    collateral_price_pns: BigUint,
    pnl_price_pns: BigUint,
    lot_lns: BigUint,
    fee_cns: BigUint,
    amount_cns: BigInt,
    balance_cns: BigUint,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ClearingReason {
    Expired,
    FrozenAccount,
    InvalidClose,
    RemainingLockBeyondBalance,
    SelfMatching,
}

#[derive(Clone)]
struct ClearingOrder {
    reason: ClearingReason,
    perp_id: u64,
    account_id: u64,
    order_id: u64,
    price_pns: Option<BigUint>,
    remaining_lot_lns: Option<BigUint>,
    locked_balance_cns: BigUint,
    excessive_locked_balance_cns: Option<BigUint>,
    recycler_account_id: Option<u64>,
    recycler_amount_cns: Option<BigInt>,
    recycler_balance_cns: Option<BigUint>,
}

#[derive(Clone)]
struct OrderPostFailed {
    reason: u64,
}

#[derive(Clone)]
struct UnableToCancelOrder {
    perp_id: u64,
    order_id: u64,
}

#[derive(Clone)]
struct MakerOrderSettlementFailed {
    perp_id: u64,
    account_id: u64,
    order_id: u64,
    order_type: u64,
    price_pns: BigUint,
    lot_lns: BigUint,
    reason: u64,
}

#[derive(Clone)]
struct OrderBatchCompleted {
    gas_left: u64,
}

#[derive(Clone)]
struct PositionClosed {
    perp_id: u64,
    account_id: u64,
    position_type: u64,
    price_pns: BigUint,
    delta_pnl_cns: BigInt,
    funding_cns: BigInt,
}

#[derive(Clone)]
struct NormalizedEvent {
    market_id: u64,
    payload: NormalizedPayload,
}

#[derive(Clone)]
enum NormalizedPayload {
    OrderRequest(OrderRequest),
    OrderPlaced(NormalizedOrder),
    OrderChanged(NormalizedOrder),
    OrderCancelled {
        order_id: u64,
        account_id: u64,
        locked_balance_cns: BigUint,
        amount_cns: BigInt,
        balance_cns: BigUint,
    },
    AuthorityCancelled {
        authority: CancelAuthority,
        account_id: u64,
        order_id: u64,
        locked_balance_cns: BigUint,
    },
    MakerOrderFilled(NormalizedMakerFill),
    TakerOrderFilled(TakerOrderFilled),
    ClearingOrder {
        reason: ClearingReason,
        account_id: u64,
        order_id: u64,
        price_raw: Option<BigUint>,
        remaining_lot_raw: Option<BigUint>,
        locked_balance_cns: BigUint,
        excessive_locked_balance_cns: Option<BigUint>,
        recycler_account_id: Option<u64>,
        recycler_amount_cns: Option<BigInt>,
        recycler_balance_cns: Option<BigUint>,
    },
    OrderPostFailed {
        reason: u64,
        order_id: u64,
        account_id: u64,
    },
    UnableToCancelOrder {
        order_id: u64,
        account_id: u64,
    },
    MakerOrderSettlementFailed {
        account_id: u64,
        order_id: u64,
        order_type: u64,
        price_raw: BigUint,
        lot_raw: BigUint,
        reason: u64,
    },
    OrderBatchCompleted(OrderBatchCompleted),
    PositionClosed(PositionClosed),
}

#[derive(Clone)]
struct NormalizedOrder {
    order_id: u64,
    account_id: u64,
    order_type: OrderType,
    side: BookSide,
    price_raw: BigUint,
    lot_raw: BigUint,
    expiry_block: Option<u64>,
    locked_balance_cns: Option<BigUint>,
    amount_cns: Option<BigInt>,
    balance_cns: Option<BigUint>,
}

impl NormalizedOrder {
    fn key(&self) -> OrderKey {
        OrderKey::new(self.account_id, self.order_id)
    }
}

#[derive(Clone)]
struct NormalizedMakerFill {
    account_id: u64,
    order_id: u64,
    price_raw: BigUint,
    filled_lot_raw: BigUint,
    fee_cns: BigUint,
    locked_balance_cns: BigUint,
    amount_cns: BigInt,
    balance_cns: BigUint,
    remaining_lot_raw: Option<BigUint>,
}

#[derive(Clone)]
struct Config {
    http_rpc_url: String,
    ws_rpc_url: String,
    clickhouse_url: Option<String>,
    data_dir: PathBuf,
    checkpoint_path: PathBuf,
    instance_address: Address20,
    confirmations: u64,
    start_block: Option<u64>,
    end_block: Option<u64>,
    write_start_ns: Option<i64>,
    write_end_ns: Option<i64>,
    rpc_timeout_secs: u64,
    rpc_log_block_span: u64,
    avro_codec: AvroCodecChoice,
    segment_duration: Option<Duration>,
    markets: Vec<MarketConfig>,
}

impl Config {
    fn from_env() -> Result<Self> {
        let config_file = PerplMarketDataConfigFile::load_from_env()?;
        let http_rpc_url = env_var_any(&["RPC_URL", "HTTP_RPC_URL"])
            .unwrap_or_else(|| "https://rpc.monad.xyz".to_string());
        let ws_rpc_url = env_var_any(&["RPC_WEBSOCKET_URL", "WS_RPC_URL", "ws_rpc_url"])
            .unwrap_or_else(|| "wss://rpc.monad.xyz".to_string());
        let clickhouse_url = env::var("CLICKHOUSE_URL").ok();
        let market_data_root = env_var_any(&["MARKET_DATA_ROOT", "DATA_DIR"])
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("data"));
        let data_dir = market_data_root.join(PERPL_DATA_DIR_NAME);
        let instance_address = env_var_any(&["PERPL_INSTANCE_ADDRESS", "INSTANCE_ADDRESS"])
            .or(config_file.instance_address.clone())
            .unwrap_or_else(|| DEFAULT_INSTANCE_ADDRESS.to_string());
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
        let avro_codec = env::var("AVRO_CODEC")
            .ok()
            .map(|v| AvroCodecChoice::parse(&v))
            .transpose()?
            .unwrap_or(AvroCodecChoice::Zstandard);
        let segment_duration = parse_segment_duration_env()?;
        let markets = parse_markets(config_file)?;
        let checkpoint_path = env::var("CHECKPOINT_PATH")
            .ok()
            .map(PathBuf::from)
            .map(|path| resolve_data_path(&data_dir, path))
            .unwrap_or_else(|| default_checkpoint_path(&data_dir));

        let config = Self {
            http_rpc_url,
            ws_rpc_url,
            clickhouse_url,
            data_dir,
            checkpoint_path,
            instance_address: parse_address(&instance_address)?,
            confirmations,
            start_block,
            end_block,
            write_start_ns,
            write_end_ns,
            rpc_timeout_secs,
            rpc_log_block_span,
            avro_codec,
            segment_duration,
            markets,
        };
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
        if self.markets.is_empty() {
            bail!("Perpl config must contain at least one market");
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
            bail!("START_BLOCK requires END_BLOCK; live Perpl capture resumes from checkpoint");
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
struct MarketConfig {
    id: u64,
    symbol: String,
    price_decimals: u32,
    size_decimals: u32,
}

#[derive(Clone, Deserialize)]
struct PerplMarketDataConfigFile {
    #[serde(default, alias = "instanceAddress")]
    instance_address: Option<String>,
    #[serde(default)]
    markets: Vec<PerplMarketDataConfigMarket>,
}

impl PerplMarketDataConfigFile {
    fn load_from_env() -> Result<Self> {
        let Some(path) =
            env_var_any(&["PERPL_MARKET_DATA_CONFIG", "MARKET_DATA_CONFIG"]).map(PathBuf::from)
        else {
            return Ok(Self {
                instance_address: Some(DEFAULT_INSTANCE_ADDRESS.to_string()),
                markets: default_markets(),
            });
        };
        let raw = fs::read_to_string(&path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        serde_json::from_str(&raw).with_context(|| format!("failed to parse {}", path.display()))
    }
}

#[derive(Clone, Deserialize)]
struct PerplMarketDataConfigMarket {
    #[serde(default, alias = "market_id", alias = "marketId")]
    id: Option<u64>,
    #[serde(default)]
    symbol: Option<String>,
    #[serde(default, alias = "priceDecimals")]
    price_decimals: Option<u32>,
    #[serde(default, alias = "sizeDecimals")]
    size_decimals: Option<u32>,
}

fn parse_markets(config: PerplMarketDataConfigFile) -> Result<Vec<MarketConfig>> {
    config
        .markets
        .into_iter()
        .map(|market| {
            let id = market.id.context("Perpl market missing id")?;
            let symbol = market
                .symbol
                .with_context(|| format!("Perpl market {id} missing symbol"))?;
            Ok(MarketConfig {
                id,
                symbol: normalize_symbol(&symbol),
                price_decimals: market
                    .price_decimals
                    .with_context(|| format!("Perpl market {id} missing price_decimals"))?,
                size_decimals: market
                    .size_decimals
                    .with_context(|| format!("Perpl market {id} missing size_decimals"))?,
            })
        })
        .collect()
}

fn default_markets() -> Vec<PerplMarketDataConfigMarket> {
    vec![
        PerplMarketDataConfigMarket {
            id: Some(1),
            symbol: Some("BTCAUSDP".to_string()),
            price_decimals: Some(1),
            size_decimals: Some(5),
        },
        PerplMarketDataConfigMarket {
            id: Some(10),
            symbol: Some("MONAUSDP".to_string()),
            price_decimals: Some(6),
            size_decimals: Some(0),
        },
        PerplMarketDataConfigMarket {
            id: Some(20),
            symbol: Some("ETHAUSDP".to_string()),
            price_decimals: Some(2),
            size_decimals: Some(3),
        },
        PerplMarketDataConfigMarket {
            id: Some(30),
            symbol: Some("SOLAUSDP".to_string()),
            price_decimals: Some(2),
            size_decimals: Some(3),
        },
    ]
}

#[derive(Clone, Copy)]
enum AvroCodecChoice {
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

    fn codec(self) -> Codec {
        match self {
            Self::Null => Codec::Null,
            Self::Deflate => Codec::Deflate,
            Self::Zstandard => Codec::Zstandard(Default::default()),
        }
    }
}

struct RpcClient {
    inner: EvmRpcClient,
}

impl RpcClient {
    fn new(http_url: String, ws_url: String, timeout_secs: u64) -> Result<Self> {
        Ok(Self {
            inner: EvmRpcClient::new(http_url, Some(ws_url), timeout_secs)?,
        })
    }

    async fn block_number(&self) -> Result<u64> {
        self.inner.block_number().await
    }

    async fn logs(
        &self,
        address: Address20,
        from_block: u64,
        to_block: u64,
    ) -> Result<Vec<RpcLog>> {
        self.inner
            .logs(
                &address_hex(&address),
                ORDER_EVENT_TOPIC0S,
                from_block,
                to_block,
            )
            .await
    }

    async fn block_info(&self, block_number: u64) -> Result<BlockInfo> {
        self.inner.block_info(block_number).await
    }

    async fn subscribe_new_heads(&self) -> Result<(crate::evm_rpc::NewHeadsWebSocket, String)> {
        self.inner.subscribe_new_heads().await
    }
}

#[derive(Clone, Copy)]
enum DatasetKind {
    OrderEvent,
    OrderBookSnapshot,
}

impl DatasetKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::OrderEvent => "order_events",
            Self::OrderBookSnapshot => "orderbook_snapshots",
        }
    }

    fn timestamp_fields(self) -> &'static [&'static str] {
        match self {
            Self::OrderEvent => &["timestampNs"],
            Self::OrderBookSnapshot => &["snapshotTimestampNs"],
        }
    }
}

struct RotatingAvroWriter {
    dataset_kind: DatasetKind,
    schema: &'static Schema,
    codec: Codec,
    data_dir: PathBuf,
    market: MarketConfig,
    instance_address: Address20,
    segment_duration_ns: Option<i64>,
    current: Option<OpenAvroFile>,
    last_appendable_file: Option<PersistedOpenFile>,
    known_markers: HashMap<i64, [u8; 16]>,
}

struct OpenAvroFile {
    window_start_ns: i64,
    marker: [u8; 16],
    path: PathBuf,
    writer: Writer<'static, BufWriter<File>>,
}

impl RotatingAvroWriter {
    fn new(
        dataset_kind: DatasetKind,
        schema: &'static Schema,
        codec: Codec,
        data_dir: PathBuf,
        market: &MarketConfig,
        instance_address: Address20,
        segment_duration: Option<Duration>,
        resume_state: Option<PersistedOpenFile>,
    ) -> Self {
        let mut known_markers = HashMap::new();
        if let Some(resume) = &resume_state {
            if let Ok(marker) = parse_hex_bytes::<16>(&resume.marker_hex) {
                known_markers.insert(resume.window_start_ns, marker);
            }
        }
        let segment_duration_ns =
            segment_duration.map(|duration| duration.as_nanos().min(i64::MAX as u128) as i64);
        Self {
            dataset_kind,
            schema,
            codec,
            data_dir,
            market: market.clone(),
            instance_address,
            segment_duration_ns,
            current: None,
            last_appendable_file: resume_state,
            known_markers,
        }
    }

    fn append(&mut self, timestamp_ns: i64, value: Value) -> Result<()> {
        let window_start_ns = self.segment_start_for(timestamp_ns);
        self.ensure_open(window_start_ns)?;
        self.current
            .as_mut()
            .expect("writer opened")
            .writer
            .append(value)
            .context("failed to append Perpl Avro value")?;
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        if let Some(current) = self.current.as_mut() {
            current
                .writer
                .flush()
                .context("failed to flush Perpl Avro writer")?;
        }
        Ok(())
    }

    fn close(&mut self) -> Result<()> {
        self.close_current()
    }

    fn close_expired(&mut self, now_ns: i64) -> Result<()> {
        if self
            .current
            .as_ref()
            .map(|current| now_ns >= self.segment_end_for(current.window_start_ns))
            .unwrap_or(false)
        {
            self.close_current()?;
        }
        Ok(())
    }

    fn current_file_state(&self) -> Option<PersistedOpenFile> {
        self.current
            .as_ref()
            .map(|current| PersistedOpenFile {
                window_start_ns: current.window_start_ns,
                marker_hex: hex::encode(current.marker),
            })
            .or_else(|| self.last_appendable_file.clone())
    }

    fn ensure_open(&mut self, window_start_ns: i64) -> Result<()> {
        if self
            .current
            .as_ref()
            .map(|current| current.window_start_ns == window_start_ns)
            .unwrap_or(false)
        {
            return Ok(());
        }
        self.close_current()?;
        self.current = Some(self.open_file(window_start_ns)?);
        Ok(())
    }

    fn close_current(&mut self) -> Result<()> {
        let Some(mut current) = self.current.take() else {
            return Ok(());
        };
        current
            .writer
            .flush()
            .context("failed to flush Perpl Avro writer")?;
        drop(current.writer);
        finalize_avro_file(
            &current.path,
            current.window_start_ns,
            self.dataset_kind.timestamp_fields(),
        )?;
        self.last_appendable_file = Some(PersistedOpenFile {
            window_start_ns: current.window_start_ns,
            marker_hex: hex::encode(current.marker),
        });
        Ok(())
    }

    fn open_file(&mut self, window_start_ns: i64) -> Result<OpenAvroFile> {
        let path = self.file_path(window_start_ns);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }
        if let Some(existing_path) = find_avro_file_by_start(&path, window_start_ns)? {
            if let Some(marker) = self.known_markers.get(&window_start_ns).copied() {
                if existing_path != path {
                    fs::rename(&existing_path, &path).with_context(|| {
                        format!(
                            "failed to rename {} -> {} for Avro append",
                            existing_path.display(),
                            path.display()
                        )
                    })?;
                }
                let file = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&path)
                    .with_context(|| format!("failed to open {}", path.display()))?;
                let writer = Writer::append_to_with_codec(
                    self.schema,
                    BufWriter::new(file),
                    self.codec,
                    marker,
                );
                return Ok(OpenAvroFile {
                    window_start_ns,
                    marker,
                    path,
                    writer,
                });
            }
            if existing_path == path {
                bail!(
                    "refusing to append to {} without a known Avro marker",
                    path.display()
                );
            }
        }
        let marker: [u8; 16] = rand::random();
        self.known_markers.insert(window_start_ns, marker);
        let file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
            .with_context(|| format!("failed to create {}", path.display()))?;
        let mut writer = Writer::builder()
            .schema(self.schema)
            .writer(BufWriter::new(file))
            .codec(self.codec)
            .marker(marker)
            .build();
        writer
            .add_user_metadata("dataset_kind".to_string(), self.dataset_kind.as_str())
            .context("failed to add Perpl Avro metadata dataset_kind")?;
        writer
            .add_user_metadata("exchange".to_string(), "perpl")
            .context("failed to add Perpl Avro metadata exchange")?;
        writer
            .add_user_metadata("market_id".to_string(), self.market.id.to_string())
            .context("failed to add Perpl Avro metadata market_id")?;
        writer
            .add_user_metadata("symbol".to_string(), self.market.symbol.clone())
            .context("failed to add Perpl Avro metadata symbol")?;
        writer
            .add_user_metadata(
                "instrument".to_string(),
                format!("PERPL.{}", self.market.symbol),
            )
            .context("failed to add Perpl Avro metadata instrument")?;
        writer
            .add_user_metadata(
                "instance_address".to_string(),
                address_hex(&self.instance_address),
            )
            .context("failed to add Perpl Avro metadata instance_address")?;
        writer
            .add_user_metadata("schema_version".to_string(), "v1")
            .context("failed to add Perpl Avro metadata schema_version")?;
        writer
            .add_user_metadata("window_start_ns".to_string(), window_start_ns.to_string())
            .context("failed to add Perpl Avro metadata window_start_ns")?;
        writer
            .add_user_metadata(
                "window_end_ns".to_string(),
                self.segment_end_for(window_start_ns).to_string(),
            )
            .context("failed to add Perpl Avro metadata window_end_ns")?;
        Ok(OpenAvroFile {
            window_start_ns,
            marker,
            path,
            writer,
        })
    }

    fn file_path(&self, window_start_ns: i64) -> PathBuf {
        market_window_dir(
            &self.data_dir.join(self.dataset_kind.as_str()),
            self.market.id,
            window_start_ns,
        )
        .join(format!("{window_start_ns}.avro"))
    }

    fn segment_start_for(&self, timestamp_ns: i64) -> i64 {
        if let Some(segment_duration_ns) = self.segment_duration_ns {
            live_segment_start_for(timestamp_ns, 0, Some(segment_duration_ns))
        } else {
            floor_to_window_start(timestamp_ns)
        }
    }

    fn segment_end_for(&self, window_start_ns: i64) -> i64 {
        if let Some(segment_duration_ns) = self.segment_duration_ns {
            live_segment_end_for(window_start_ns, Some(segment_duration_ns))
        } else {
            window_start_ns.saturating_add(THREE_HOURS_NS)
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct CheckpointFile {
    next_block: Option<u64>,
    markets: Vec<PersistedMarketState>,
}

impl CheckpointFile {
    fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        serde_json::from_str(&raw).with_context(|| format!("failed to decode {}", path.display()))
    }

    fn save(&self, path: &Path) -> Result<()> {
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

    fn market(&self, market_id: u64) -> Option<&PersistedMarketState> {
        self.markets
            .iter()
            .find(|market| market.market_id == market_id)
    }
}

#[derive(Serialize, Deserialize)]
struct PersistedMarketState {
    market_id: u64,
    symbol: String,
    last_snapshot_minute_ns: Option<i64>,
    next_queue_sequence: Option<u64>,
    last_position: Option<PersistedPosition>,
    orders: Vec<PersistedOrder>,
    event_file: Option<PersistedOpenFile>,
    snapshot_file: Option<PersistedOpenFile>,
}

#[derive(Serialize, Deserialize, Clone)]
struct PersistedOpenFile {
    window_start_ns: i64,
    marker_hex: String,
}

#[derive(Serialize, Deserialize, Clone)]
struct PersistedPosition {
    block_number: u64,
    transaction_index: u64,
    log_index: u64,
    transaction_hash_hex: String,
    block_hash_hex: Option<String>,
}

impl PersistedPosition {
    fn from_event(event: &DecodedEvent) -> Self {
        Self {
            block_number: event.block_number,
            transaction_index: event.transaction_index,
            log_index: event.log_index,
            transaction_hash_hex: hash_hex(&event.transaction_hash),
            block_hash_hex: event.block_hash.map(|hash| hash_hex(&hash)),
        }
    }

    fn to_position(&self) -> Result<Self> {
        parse_hash32(&self.transaction_hash_hex)?;
        if let Some(hash) = &self.block_hash_hex {
            parse_hash32(hash)?;
        }
        Ok(self.clone())
    }
}

#[derive(Serialize, Deserialize)]
struct PersistedOrder {
    order_id: u64,
    account_id: u64,
    order_type: String,
    side: String,
    price_raw_decimal: String,
    lot_raw_decimal: String,
    expiry_block: Option<u64>,
    queue_sequence: u64,
    last_block_number: u64,
    last_transaction_hash_hex: String,
    last_log_index: u64,
    last_timestamp_ns: i64,
}

impl PersistedOrder {
    fn from_active_order(order: ActiveOrder) -> Self {
        Self {
            order_id: order.order_id,
            account_id: order.account_id,
            order_type: order.order_type.label().to_string(),
            side: match order.side {
                BookSide::Buy => "Buy".to_string(),
                BookSide::Sell => "Sell".to_string(),
            },
            price_raw_decimal: order.price_raw.to_str_radix(10),
            lot_raw_decimal: order.lot_raw.to_str_radix(10),
            expiry_block: order.expiry_block,
            queue_sequence: order.queue_sequence,
            last_block_number: order.last_block_number,
            last_transaction_hash_hex: hash_hex(&order.last_transaction_hash),
            last_log_index: order.last_log_index,
            last_timestamp_ns: order.last_timestamp_ns,
        }
    }

    fn to_active_order(&self) -> Result<ActiveOrder> {
        Ok(ActiveOrder {
            order_id: self.order_id,
            account_id: self.account_id,
            order_type: match self.order_type.as_str() {
                "OpenLong" => OrderType::OpenLong,
                "OpenShort" => OrderType::OpenShort,
                "CloseLong" => OrderType::CloseLong,
                "CloseShort" => OrderType::CloseShort,
                "Cancel" => OrderType::Cancel,
                "Unknown" => OrderType::Unknown(u64::MAX),
                other => bail!("invalid persisted Perpl order type {other}"),
            },
            side: match self.side.as_str() {
                "Buy" => BookSide::Buy,
                "Sell" => BookSide::Sell,
                other => bail!("invalid persisted Perpl side {other}"),
            },
            price_raw: parse_decimal_biguint(&self.price_raw_decimal)?,
            lot_raw: parse_decimal_biguint(&self.lot_raw_decimal)?,
            expiry_block: self.expiry_block,
            queue_sequence: self.queue_sequence,
            last_block_number: self.last_block_number,
            last_transaction_hash: parse_hash32(&self.last_transaction_hash_hex)?,
            last_log_index: self.last_log_index,
            last_timestamp_ns: self.last_timestamp_ns,
        })
    }
}

fn decode_payload(topic0: &str, words: &[Vec<u8>]) -> Result<Option<RawPayload>> {
    match topic0 {
        ORDER_REQUEST_TOPIC0 => {
            ensure_words(words, 17, "OrderRequest")?;
            Ok(Some(RawPayload::OrderRequest(OrderRequest {
                perp_id: word_to_u64(&words[0])?,
                account_id: word_to_u64(&words[1])?,
                order_desc_id: word_to_u64(&words[2])?,
                order_id: word_to_u64(&words[3])?,
                order_type: OrderType::parse(word_to_u64(&words[4])?),
                price_pns: word_to_biguint(&words[5])?,
                lot_lns: word_to_biguint(&words[6])?,
                expiry_block: nonzero_word_to_u64(&words[7])?,
                post_only: word_to_bool(&words[8])?,
                fill_or_kill: word_to_bool(&words[9])?,
                immediate_or_cancel: word_to_bool(&words[10])?,
                max_matches: word_to_u64(&words[11])?,
                leverage_hdths: word_to_u64(&words[12])?,
                last_execution_block: nonzero_word_to_u64(&words[13])?,
                amount_cns: BigInt::from_biguint(Sign::Plus, word_to_biguint(&words[14])?),
                max_neg_pnl_collat_bps: word_to_u64(&words[15])?,
                gas_left: word_to_u64(&words[16])?,
            })))
        }
        ORDER_PLACED_TOPIC0 => {
            ensure_words(words, 5, "OrderPlaced")?;
            Ok(Some(RawPayload::OrderPlaced(OrderPlaced {
                order_id: word_to_u64(&words[0])?,
                lot_lns: word_to_biguint(&words[1])?,
                locked_balance_cns: word_to_biguint(&words[2])?,
                amount_cns: word_to_bigint(&words[3])?,
                balance_cns: word_to_biguint(&words[4])?,
            })))
        }
        ORDER_CHANGED_TOPIC0 => {
            ensure_words(words, 6, "OrderChanged")?;
            Ok(Some(RawPayload::OrderChanged(OrderChanged {
                order_id: word_to_u64(&words[0])?,
                price_pns: word_to_biguint(&words[1])?,
                lot_lns: word_to_biguint(&words[2])?,
                expiry_block: nonzero_word_to_u64(&words[3])?,
                locked_balance_cns: word_to_biguint(&words[4])?,
                balance_cns: word_to_biguint(&words[5])?,
            })))
        }
        ORDER_CANCELLED_TOPIC0 => {
            ensure_words(words, 3, "OrderCancelled")?;
            Ok(Some(RawPayload::OrderCancelled(OrderCancelled {
                locked_balance_cns: word_to_biguint(&words[0])?,
                amount_cns: word_to_bigint(&words[1])?,
                balance_cns: word_to_biguint(&words[2])?,
            })))
        }
        ORDER_CANCELLED_BY_ADMIN_TOPIC0 | ORDER_CANCELLED_BY_LIQUIDATOR_TOPIC0 => {
            ensure_words(words, 4, "OrderCancelledByAuthority")?;
            Ok(Some(RawPayload::AuthorityCancelled(AuthorityCancelled {
                authority: if topic0 == ORDER_CANCELLED_BY_ADMIN_TOPIC0 {
                    CancelAuthority::Admin
                } else {
                    CancelAuthority::Liquidator
                },
                perp_id: word_to_u64(&words[0])?,
                account_id: word_to_u64(&words[1])?,
                order_id: word_to_u64(&words[2])?,
                locked_balance_cns: word_to_biguint(&words[3])?,
            })))
        }
        ORDER_BATCH_COMPLETED_TOPIC0 => {
            ensure_words(words, 1, "OrderBatchCompleted")?;
            Ok(Some(RawPayload::OrderBatchCompleted(OrderBatchCompleted {
                gas_left: word_to_u64(&words[0])?,
            })))
        }
        MAKER_ORDER_FILLED_TOPIC0 => {
            ensure_words(words, 9, "MakerOrderFilled")?;
            Ok(Some(RawPayload::MakerOrderFilled(MakerOrderFilled {
                perp_id: word_to_u64(&words[0])?,
                account_id: word_to_u64(&words[1])?,
                order_id: word_to_u64(&words[2])?,
                price_pns: word_to_biguint(&words[3])?,
                lot_lns: word_to_biguint(&words[4])?,
                fee_cns: word_to_biguint(&words[5])?,
                locked_balance_cns: word_to_biguint(&words[6])?,
                amount_cns: word_to_bigint(&words[7])?,
                balance_cns: word_to_biguint(&words[8])?,
            })))
        }
        TAKER_ORDER_FILLED_TOPIC0 => {
            ensure_words(words, 7, "TakerOrderFilled")?;
            Ok(Some(RawPayload::TakerOrderFilled(TakerOrderFilled {
                entry_price_pns: word_to_biguint(&words[0])?,
                collateral_price_pns: word_to_biguint(&words[1])?,
                pnl_price_pns: word_to_biguint(&words[2])?,
                lot_lns: word_to_biguint(&words[3])?,
                fee_cns: word_to_biguint(&words[4])?,
                amount_cns: word_to_bigint(&words[5])?,
                balance_cns: word_to_biguint(&words[6])?,
            })))
        }
        CLEARING_EXPIRED_ORDER_TOPIC0
        | CLEARING_FROZEN_ACCOUNT_ORDER_TOPIC0
        | CLEARING_INVALID_CLOSE_ORDER_TOPIC0
        | CLEARING_SELF_MATCHING_ORDER_TOPIC0 => {
            ensure_words(words, 7, "ClearingOrder")?;
            Ok(Some(RawPayload::ClearingOrder(ClearingOrder {
                reason: clearing_reason(topic0)?,
                perp_id: word_to_u64(&words[0])?,
                account_id: word_to_u64(&words[1])?,
                order_id: word_to_u64(&words[2])?,
                price_pns: None,
                remaining_lot_lns: None,
                locked_balance_cns: word_to_biguint(&words[3])?,
                excessive_locked_balance_cns: None,
                recycler_account_id: None,
                recycler_amount_cns: None,
                recycler_balance_cns: None,
            })))
        }
        CLEARING_REMAINING_LOCK_TOPIC0 => {
            ensure_words(words, 10, "ClearingRemainingOrderLockBeyondBalance")?;
            Ok(Some(RawPayload::ClearingOrder(ClearingOrder {
                reason: ClearingReason::RemainingLockBeyondBalance,
                perp_id: word_to_u64(&words[0])?,
                account_id: word_to_u64(&words[1])?,
                order_id: word_to_u64(&words[2])?,
                price_pns: Some(word_to_biguint(&words[3])?),
                remaining_lot_lns: Some(word_to_biguint(&words[4])?),
                locked_balance_cns: word_to_biguint(&words[5])?,
                excessive_locked_balance_cns: Some(word_to_biguint(&words[6])?),
                recycler_account_id: Some(word_to_u64(&words[7])?),
                recycler_amount_cns: Some(word_to_bigint(&words[8])?),
                recycler_balance_cns: Some(word_to_biguint(&words[9])?),
            })))
        }
        ORDER_POST_FAILED_TOPIC0 => {
            ensure_words(words, 1, "OrderPostFailed")?;
            Ok(Some(RawPayload::OrderPostFailed(OrderPostFailed {
                reason: word_to_u64(&words[0])?,
            })))
        }
        UNABLE_TO_CANCEL_ORDER_TOPIC0 => {
            ensure_words(words, 2, "UnableToCancelOrder")?;
            Ok(Some(RawPayload::UnableToCancelOrder(UnableToCancelOrder {
                perp_id: word_to_u64(&words[0])?,
                order_id: word_to_u64(&words[1])?,
            })))
        }
        MAKER_ORDER_SETTLEMENT_FAILED_TOPIC0 => {
            ensure_words(words, 12, "MakerOrderSettlementFailed")?;
            Ok(Some(RawPayload::MakerOrderSettlementFailed(
                MakerOrderSettlementFailed {
                    perp_id: word_to_u64(&words[0])?,
                    account_id: word_to_u64(&words[1])?,
                    order_id: word_to_u64(&words[2])?,
                    order_type: word_to_u64(&words[3])?,
                    price_pns: word_to_biguint(&words[4])?,
                    lot_lns: word_to_biguint(&words[5])?,
                    reason: word_to_u64(&words[7])?,
                },
            )))
        }
        POSITION_CLOSED_TOPIC0 => {
            ensure_words(words, 6, "PositionClosed")?;
            Ok(Some(RawPayload::PositionClosed(PositionClosed {
                perp_id: word_to_u64(&words[0])?,
                account_id: word_to_u64(&words[1])?,
                position_type: word_to_u64(&words[2])?,
                price_pns: word_to_biguint(&words[3])?,
                delta_pnl_cns: word_to_bigint(&words[4])?,
                funding_cns: word_to_bigint(&words[5])?,
            })))
        }
        _ => Ok(None),
    }
}

fn build_order_event_avro(
    event: &DecodedEvent,
    market: &MarketRuntime,
    payload: &NormalizedPayload,
) -> Result<Value> {
    Ok(Value::Record(vec![
        ("eventType".to_string(), event_type_avro(payload)),
        (
            "blockNumber".to_string(),
            Value::Long(event.block_number as i64),
        ),
        (
            "transactionIndex".to_string(),
            Value::Long(event.transaction_index as i64),
        ),
        ("logIndex".to_string(), Value::Long(event.log_index as i64)),
        ("timestampNs".to_string(), Value::Long(event.timestamp_ns)),
        (
            "transactionHash".to_string(),
            Value::Fixed(32, event.transaction_hash.to_vec()),
        ),
        ("marketId".to_string(), Value::Long(market.config.id as i64)),
        (
            "symbol".to_string(),
            Value::String(market.config.symbol.clone()),
        ),
        (
            "payload".to_string(),
            payload_avro(payload, &market.config)?,
        ),
    ]))
}

fn event_type_avro(payload: &NormalizedPayload) -> Value {
    match payload {
        NormalizedPayload::OrderRequest(_) => Value::Enum(1, "OrderRequest".to_string()),
        NormalizedPayload::OrderPlaced(_) => Value::Enum(2, "OrderPlaced".to_string()),
        NormalizedPayload::OrderChanged(_) => Value::Enum(3, "OrderChanged".to_string()),
        NormalizedPayload::OrderCancelled { .. } => Value::Enum(4, "OrderCancelled".to_string()),
        NormalizedPayload::AuthorityCancelled { .. } => {
            Value::Enum(5, "OrderCancelledByAuthority".to_string())
        }
        NormalizedPayload::MakerOrderFilled(_) => Value::Enum(6, "MakerOrderFilled".to_string()),
        NormalizedPayload::TakerOrderFilled(_) => Value::Enum(7, "TakerOrderFilled".to_string()),
        NormalizedPayload::ClearingOrder { .. } => Value::Enum(8, "ClearingOrder".to_string()),
        NormalizedPayload::OrderPostFailed { .. } => Value::Enum(9, "OrderPostFailed".to_string()),
        NormalizedPayload::UnableToCancelOrder { .. } => {
            Value::Enum(10, "UnableToCancelOrder".to_string())
        }
        NormalizedPayload::MakerOrderSettlementFailed { .. } => {
            Value::Enum(11, "MakerOrderSettlementFailed".to_string())
        }
        NormalizedPayload::OrderBatchCompleted(_) => {
            Value::Enum(12, "OrderBatchCompleted".to_string())
        }
        NormalizedPayload::PositionClosed(_) => Value::Enum(13, "PositionClosed".to_string()),
    }
}

fn payload_avro(payload: &NormalizedPayload, market: &MarketConfig) -> Result<Value> {
    match payload {
        NormalizedPayload::OrderRequest(request) => {
            let mut fields = vec![
                (
                    "accountId".to_string(),
                    Value::Long(request.account_id as i64),
                ),
                (
                    "orderDescId".to_string(),
                    Value::Long(request.order_desc_id as i64),
                ),
                ("orderId".to_string(), Value::Long(request.order_id as i64)),
                (
                    "orderType".to_string(),
                    request.order_type.request_avro_enum(),
                ),
                (
                    "side".to_string(),
                    request
                        .order_type
                        .side()
                        .map(|side| Value::Union(1, Box::new(side.avro_enum())))
                        .unwrap_or_else(|| Value::Union(0, Box::new(Value::Null))),
                ),
            ];
            push_raw_scaled(
                &mut fields,
                "priceRaw",
                "price",
                &request.price_pns,
                market.price_decimals,
            );
            push_raw_scaled(
                &mut fields,
                "lotRaw",
                "lot",
                &request.lot_lns,
                market.size_decimals,
            );
            fields.extend(vec![
                optional_u64_field("expiryBlock", request.expiry_block),
                ("postOnly".to_string(), Value::Boolean(request.post_only)),
                (
                    "fillOrKill".to_string(),
                    Value::Boolean(request.fill_or_kill),
                ),
                (
                    "immediateOrCancel".to_string(),
                    Value::Boolean(request.immediate_or_cancel),
                ),
                (
                    "maxMatches".to_string(),
                    Value::Long(request.max_matches as i64),
                ),
                (
                    "leverageHdths".to_string(),
                    Value::Long(request.leverage_hdths as i64),
                ),
                optional_u64_field("lastExecutionBlock", request.last_execution_block),
                (
                    "amountCNSRaw".to_string(),
                    decimal_value_from_bigint(&request.amount_cns),
                ),
                (
                    "maxNegPnlCollatBPS".to_string(),
                    Value::Long(request.max_neg_pnl_collat_bps as i64),
                ),
                ("gasLeft".to_string(), Value::Long(request.gas_left as i64)),
            ]);
            Ok(Value::Union(0, Box::new(Value::Record(fields))))
        }
        NormalizedPayload::OrderPlaced(order) => Ok(Value::Union(
            1,
            Box::new(Value::Record(order_payload_fields(order, market, true))),
        )),
        NormalizedPayload::OrderChanged(order) => Ok(Value::Union(
            2,
            Box::new(Value::Record(order_payload_fields(order, market, false))),
        )),
        NormalizedPayload::OrderCancelled {
            order_id,
            account_id,
            locked_balance_cns,
            amount_cns,
            balance_cns,
        } => Ok(Value::Union(
            3,
            Box::new(Value::Record(vec![
                ("orderId".to_string(), Value::Long(*order_id as i64)),
                ("accountId".to_string(), Value::Long(*account_id as i64)),
                (
                    "lockedBalanceCNSRaw".to_string(),
                    decimal_value_from_biguint(locked_balance_cns),
                ),
                (
                    "amountCNSRaw".to_string(),
                    decimal_value_from_bigint(amount_cns),
                ),
                (
                    "balanceCNSRaw".to_string(),
                    decimal_value_from_biguint(balance_cns),
                ),
            ])),
        )),
        NormalizedPayload::AuthorityCancelled {
            authority,
            account_id,
            order_id,
            locked_balance_cns,
        } => Ok(Value::Union(
            4,
            Box::new(Value::Record(vec![
                (
                    "authority".to_string(),
                    match authority {
                        CancelAuthority::Admin => Value::Enum(0, "Admin".to_string()),
                        CancelAuthority::Liquidator => Value::Enum(1, "Liquidator".to_string()),
                    },
                ),
                ("accountId".to_string(), Value::Long(*account_id as i64)),
                ("orderId".to_string(), Value::Long(*order_id as i64)),
                (
                    "lockedBalanceCNSRaw".to_string(),
                    decimal_value_from_biguint(locked_balance_cns),
                ),
            ])),
        )),
        NormalizedPayload::MakerOrderFilled(fill) => {
            let mut fields = vec![
                ("accountId".to_string(), Value::Long(fill.account_id as i64)),
                ("orderId".to_string(), Value::Long(fill.order_id as i64)),
            ];
            push_raw_scaled(
                &mut fields,
                "priceRaw",
                "price",
                &fill.price_raw,
                market.price_decimals,
            );
            push_raw_scaled(
                &mut fields,
                "filledLotRaw",
                "filledLot",
                &fill.filled_lot_raw,
                market.size_decimals,
            );
            fields.extend(vec![
                (
                    "feeCNSRaw".to_string(),
                    decimal_value_from_biguint(&fill.fee_cns),
                ),
                (
                    "lockedBalanceCNSRaw".to_string(),
                    decimal_value_from_biguint(&fill.locked_balance_cns),
                ),
                (
                    "amountCNSRaw".to_string(),
                    decimal_value_from_bigint(&fill.amount_cns),
                ),
                (
                    "balanceCNSRaw".to_string(),
                    decimal_value_from_biguint(&fill.balance_cns),
                ),
                (
                    "remainingLotRaw".to_string(),
                    optional_biguint_decimal(&fill.remaining_lot_raw),
                ),
            ]);
            Ok(Value::Union(5, Box::new(Value::Record(fields))))
        }
        NormalizedPayload::TakerOrderFilled(fill) => Ok(Value::Union(
            6,
            Box::new(Value::Record(vec![
                (
                    "entryPriceRaw".to_string(),
                    decimal_value_from_biguint(&fill.entry_price_pns),
                ),
                (
                    "collateralPriceRaw".to_string(),
                    decimal_value_from_biguint(&fill.collateral_price_pns),
                ),
                (
                    "pnlPriceRaw".to_string(),
                    decimal_value_from_biguint(&fill.pnl_price_pns),
                ),
                (
                    "filledLotRaw".to_string(),
                    decimal_value_from_biguint(&fill.lot_lns),
                ),
                (
                    "filledLot".to_string(),
                    scaled_decimal_value(&fill.lot_lns, market.size_decimals),
                ),
                (
                    "feeCNSRaw".to_string(),
                    decimal_value_from_biguint(&fill.fee_cns),
                ),
                (
                    "amountCNSRaw".to_string(),
                    decimal_value_from_bigint(&fill.amount_cns),
                ),
                (
                    "balanceCNSRaw".to_string(),
                    decimal_value_from_biguint(&fill.balance_cns),
                ),
            ])),
        )),
        NormalizedPayload::ClearingOrder {
            reason,
            account_id,
            order_id,
            price_raw,
            remaining_lot_raw,
            locked_balance_cns,
            excessive_locked_balance_cns,
            recycler_account_id,
            recycler_amount_cns,
            recycler_balance_cns,
        } => Ok(Value::Union(
            7,
            Box::new(Value::Record(vec![
                (
                    "reason".to_string(),
                    Value::String(reason.label().to_string()),
                ),
                ("accountId".to_string(), Value::Long(*account_id as i64)),
                ("orderId".to_string(), Value::Long(*order_id as i64)),
                ("priceRaw".to_string(), optional_biguint_decimal(price_raw)),
                (
                    "remainingLotRaw".to_string(),
                    optional_biguint_decimal(remaining_lot_raw),
                ),
                (
                    "lockedBalanceCNSRaw".to_string(),
                    decimal_value_from_biguint(locked_balance_cns),
                ),
                (
                    "excessiveLockedBalanceCNSRaw".to_string(),
                    optional_biguint_decimal(excessive_locked_balance_cns),
                ),
                optional_u64_field("recyclerAccountId", *recycler_account_id),
                (
                    "recyclerAmountCNSRaw".to_string(),
                    optional_bigint_decimal(recycler_amount_cns),
                ),
                (
                    "recyclerBalanceCNSRaw".to_string(),
                    optional_biguint_decimal(recycler_balance_cns),
                ),
            ])),
        )),
        NormalizedPayload::OrderPostFailed {
            reason,
            order_id,
            account_id,
        } => Ok(Value::Union(
            8,
            Box::new(Value::Record(vec![
                ("reason".to_string(), Value::Long(*reason as i64)),
                ("orderId".to_string(), Value::Long(*order_id as i64)),
                ("accountId".to_string(), Value::Long(*account_id as i64)),
            ])),
        )),
        NormalizedPayload::UnableToCancelOrder {
            order_id,
            account_id,
        } => Ok(Value::Union(
            9,
            Box::new(Value::Record(vec![
                ("orderId".to_string(), Value::Long(*order_id as i64)),
                ("accountId".to_string(), Value::Long(*account_id as i64)),
            ])),
        )),
        NormalizedPayload::MakerOrderSettlementFailed {
            account_id,
            order_id,
            order_type,
            price_raw,
            lot_raw,
            reason,
        } => Ok(Value::Union(
            10,
            Box::new(Value::Record(vec![
                ("accountId".to_string(), Value::Long(*account_id as i64)),
                ("orderId".to_string(), Value::Long(*order_id as i64)),
                ("orderType".to_string(), Value::Long(*order_type as i64)),
                (
                    "priceRaw".to_string(),
                    decimal_value_from_biguint(price_raw),
                ),
                ("lotRaw".to_string(), decimal_value_from_biguint(lot_raw)),
                ("reason".to_string(), Value::Long(*reason as i64)),
            ])),
        )),
        NormalizedPayload::OrderBatchCompleted(completed) => Ok(Value::Union(
            11,
            Box::new(Value::Record(vec![(
                "gasLeft".to_string(),
                Value::Long(completed.gas_left as i64),
            )])),
        )),
        NormalizedPayload::PositionClosed(position) => Ok(Value::Union(
            12,
            Box::new(Value::Record(vec![
                ("perpId".to_string(), Value::Long(position.perp_id as i64)),
                (
                    "accountId".to_string(),
                    Value::Long(position.account_id as i64),
                ),
                (
                    "positionType".to_string(),
                    Value::Long(position.position_type as i64),
                ),
                (
                    "priceRaw".to_string(),
                    decimal_value_from_biguint(&position.price_pns),
                ),
                (
                    "deltaPnlCNSRaw".to_string(),
                    decimal_value_from_bigint(&position.delta_pnl_cns),
                ),
                (
                    "fundingCNSRaw".to_string(),
                    decimal_value_from_bigint(&position.funding_cns),
                ),
            ])),
        )),
    }
}

fn order_payload_fields(
    order: &NormalizedOrder,
    market: &MarketConfig,
    include_amount: bool,
) -> Vec<(String, Value)> {
    let mut fields = vec![
        ("orderId".to_string(), Value::Long(order.order_id as i64)),
        (
            "accountId".to_string(),
            Value::Long(order.account_id as i64),
        ),
        ("side".to_string(), order.side.avro_enum()),
    ];
    push_raw_scaled(
        &mut fields,
        "priceRaw",
        "price",
        &order.price_raw,
        market.price_decimals,
    );
    push_raw_scaled(
        &mut fields,
        "lotRaw",
        "lot",
        &order.lot_raw,
        market.size_decimals,
    );
    if include_amount {
        fields.push((
            "lockedBalanceCNSRaw".to_string(),
            decimal_value_from_biguint(
                order
                    .locked_balance_cns
                    .as_ref()
                    .unwrap_or(&BigUint::zero()),
            ),
        ));
        fields.push((
            "amountCNSRaw".to_string(),
            decimal_value_from_bigint(order.amount_cns.as_ref().unwrap_or(&BigInt::zero())),
        ));
        fields.push((
            "balanceCNSRaw".to_string(),
            decimal_value_from_biguint(order.balance_cns.as_ref().unwrap_or(&BigUint::zero())),
        ));
    } else {
        fields.push(optional_u64_field("expiryBlock", order.expiry_block));
        fields.push((
            "lockedBalanceCNSRaw".to_string(),
            decimal_value_from_biguint(
                order
                    .locked_balance_cns
                    .as_ref()
                    .unwrap_or(&BigUint::zero()),
            ),
        ));
        fields.push((
            "balanceCNSRaw".to_string(),
            decimal_value_from_biguint(order.balance_cns.as_ref().unwrap_or(&BigUint::zero())),
        ));
    }
    fields
}

fn build_snapshot_avro(snapshot_timestamp_ns: i64, market: &MarketRuntime) -> Result<Value> {
    let mut bids: Vec<&ActiveOrder> = market
        .orders
        .values()
        .filter(|order| order.side == BookSide::Buy)
        .collect();
    bids.sort_by(|left, right| {
        right
            .price_raw
            .cmp(&left.price_raw)
            .then_with(|| left.queue_sequence.cmp(&right.queue_sequence))
    });
    let mut asks: Vec<&ActiveOrder> = market
        .orders
        .values()
        .filter(|order| order.side == BookSide::Sell)
        .collect();
    asks.sort_by(|left, right| {
        left.price_raw
            .cmp(&right.price_raw)
            .then_with(|| left.queue_sequence.cmp(&right.queue_sequence))
    });
    Ok(Value::Record(vec![
        (
            "snapshotTimestampNs".to_string(),
            Value::Long(snapshot_timestamp_ns),
        ),
        ("marketId".to_string(), Value::Long(market.config.id as i64)),
        (
            "symbol".to_string(),
            Value::String(market.config.symbol.clone()),
        ),
        (
            "lastBlockNumber".to_string(),
            market
                .last_position
                .as_ref()
                .map(|position| {
                    Value::Union(1, Box::new(Value::Long(position.block_number as i64)))
                })
                .unwrap_or_else(|| Value::Union(0, Box::new(Value::Null))),
        ),
        (
            "lastTransactionHash".to_string(),
            match &market.last_position {
                Some(position) => Value::Union(
                    1,
                    Box::new(Value::Fixed(
                        32,
                        parse_hash32(&position.transaction_hash_hex)?.to_vec(),
                    )),
                ),
                None => Value::Union(0, Box::new(Value::Null)),
            },
        ),
        (
            "lastLogIndex".to_string(),
            market
                .last_position
                .as_ref()
                .map(|position| Value::Union(1, Box::new(Value::Long(position.log_index as i64))))
                .unwrap_or_else(|| Value::Union(0, Box::new(Value::Null))),
        ),
        (
            "bids".to_string(),
            Value::Array(
                bids.into_iter()
                    .map(|order| snapshot_order_value(order, &market.config))
                    .collect::<Result<Vec<_>>>()?,
            ),
        ),
        (
            "asks".to_string(),
            Value::Array(
                asks.into_iter()
                    .map(|order| snapshot_order_value(order, &market.config))
                    .collect::<Result<Vec<_>>>()?,
            ),
        ),
    ]))
}

fn snapshot_order_value(order: &ActiveOrder, market: &MarketConfig) -> Result<Value> {
    let mut fields = vec![
        ("orderId".to_string(), Value::Long(order.order_id as i64)),
        (
            "accountId".to_string(),
            Value::Long(order.account_id as i64),
        ),
        (
            "orderType".to_string(),
            order.order_type.book_order_avro_enum(),
        ),
    ];
    push_raw_scaled(
        &mut fields,
        "priceRaw",
        "price",
        &order.price_raw,
        market.price_decimals,
    );
    push_raw_scaled(
        &mut fields,
        "lotRaw",
        "lot",
        &order.lot_raw,
        market.size_decimals,
    );
    fields.extend(vec![
        optional_u64_field("expiryBlock", order.expiry_block),
        (
            "queueSequence".to_string(),
            Value::Long(order.queue_sequence as i64),
        ),
        (
            "lastBlockNumber".to_string(),
            Value::Long(order.last_block_number as i64),
        ),
        (
            "lastLogIndex".to_string(),
            Value::Long(order.last_log_index as i64),
        ),
    ]);
    Ok(Value::Record(fields))
}

fn push_raw_scaled(
    fields: &mut Vec<(String, Value)>,
    raw_name: &str,
    scaled_name: &str,
    raw: &BigUint,
    decimals: u32,
) {
    fields.push((raw_name.to_string(), decimal_value_from_biguint(raw)));
    fields.push((scaled_name.to_string(), scaled_decimal_value(raw, decimals)));
}

fn scaled_decimal_value(raw: &BigUint, decimals: u32) -> Value {
    let scale = pow10_biguint(decimals);
    decimal_value_from_biguint(&round_to_scale_6(raw, &scale))
}

fn scaled_biguint_to_f64(raw: &BigUint, decimals: u32) -> Result<f64> {
    let scale = pow10_biguint(decimals);
    if scale.is_zero() {
        bail!("decimal scale must be positive");
    }
    let numerator = raw
        .to_f64()
        .ok_or_else(|| anyhow!("decimal numerator does not fit in f64"))?;
    let denominator = scale
        .to_f64()
        .ok_or_else(|| anyhow!("decimal scale does not fit in f64"))?;
    Ok(numerator / denominator)
}

fn perpl_order_id(account_id: u64, order_id: u64) -> String {
    format!("{account_id}:{order_id}")
}

fn decimal_value_from_biguint(value: &BigUint) -> Value {
    decimal_value_from_bigint(&BigInt::from_biguint(Sign::Plus, value.clone()))
}

fn decimal_value_from_bigint(value: &BigInt) -> Value {
    Value::Decimal(Decimal::from(value.to_signed_bytes_be()))
}

fn optional_biguint_decimal(value: &Option<BigUint>) -> Value {
    value
        .as_ref()
        .map(|value| Value::Union(1, Box::new(decimal_value_from_biguint(value))))
        .unwrap_or_else(|| Value::Union(0, Box::new(Value::Null)))
}

fn optional_bigint_decimal(value: &Option<BigInt>) -> Value {
    value
        .as_ref()
        .map(|value| Value::Union(1, Box::new(decimal_value_from_bigint(value))))
        .unwrap_or_else(|| Value::Union(0, Box::new(Value::Null)))
}

fn optional_u64_field(name: &str, value: Option<u64>) -> (String, Value) {
    (
        name.to_string(),
        value
            .map(|value| Value::Union(1, Box::new(Value::Long(value as i64))))
            .unwrap_or_else(|| Value::Union(0, Box::new(Value::Null))),
    )
}

fn round_to_scale_6(raw: &BigUint, scale: &BigUint) -> BigUint {
    let precision = BigUint::from(1_000_000u64);
    if scale.is_zero() {
        return raw * precision;
    }
    let half = scale >> 1usize;
    ((raw * &precision) + half) / scale
}

fn normalized_payload_market(payload: &NormalizedPayload) -> Option<u64> {
    match payload {
        NormalizedPayload::OrderRequest(request) => Some(request.perp_id),
        _ => None,
    }
}

fn clearing_reason(topic0: &str) -> Result<ClearingReason> {
    match topic0 {
        CLEARING_EXPIRED_ORDER_TOPIC0 => Ok(ClearingReason::Expired),
        CLEARING_FROZEN_ACCOUNT_ORDER_TOPIC0 => Ok(ClearingReason::FrozenAccount),
        CLEARING_INVALID_CLOSE_ORDER_TOPIC0 => Ok(ClearingReason::InvalidClose),
        CLEARING_SELF_MATCHING_ORDER_TOPIC0 => Ok(ClearingReason::SelfMatching),
        other => bail!("unsupported clearing topic {other}"),
    }
}

impl ClearingReason {
    fn label(self) -> &'static str {
        match self {
            Self::Expired => "Expired",
            Self::FrozenAccount => "FrozenAccount",
            Self::InvalidClose => "InvalidClose",
            Self::RemainingLockBeyondBalance => "RemainingLockBeyondBalance",
            Self::SelfMatching => "SelfMatching",
        }
    }
}

fn env_var_any(keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| env::var(key).ok())
}

fn parse_segment_duration_env() -> Result<Option<Duration>> {
    env::var("SEGMENT_SECONDS")
        .or_else(|_| env::var("SEGMENT_INTERVAL_SECONDS"))
        .ok()
        .map(|value| {
            let secs: u64 = value.parse().context("invalid SEGMENT_SECONDS")?;
            if secs == 0 {
                bail!("SEGMENT_SECONDS must be greater than zero");
            }
            Ok::<Duration, anyhow::Error>(Duration::from_secs(secs))
        })
        .transpose()
}

fn resolve_data_path(data_dir: &Path, path: PathBuf) -> PathBuf {
    if path.is_absolute() {
        path
    } else {
        data_dir.join(path)
    }
}

fn default_checkpoint_path(data_dir: &Path) -> PathBuf {
    data_dir.join("checkpoints").join("perpl.checkpoint.json")
}

fn should_write_timestamp(
    timestamp_ns: i64,
    write_start_ns: Option<i64>,
    write_end_ns: Option<i64>,
) -> bool {
    if let Some(write_start_ns) = write_start_ns {
        if timestamp_ns < write_start_ns {
            return false;
        }
    }
    if let Some(write_end_ns) = write_end_ns {
        if timestamp_ns >= write_end_ns {
            return false;
        }
    }
    true
}

fn floor_to_minute(timestamp_ns: i64) -> i64 {
    timestamp_ns.div_euclid(MINUTE_NS) * MINUTE_NS
}

fn floor_to_window_start(timestamp_ns: i64) -> i64 {
    timestamp_ns.div_euclid(THREE_HOURS_NS) * THREE_HOURS_NS
}

fn market_window_dir(base_dir: &Path, market_id: u64, timestamp_ns: i64) -> PathBuf {
    let dt = Utc.timestamp_nanos(timestamp_ns);
    base_dir
        .join(market_id.to_string())
        .join(format!("{:04}", dt.year()))
        .join(format!("{:02}", dt.month()))
        .join(format!("{:02}", dt.day()))
}

fn parse_address(value: &str) -> Result<Address20> {
    parse_hex_bytes::<20>(value)
}

fn parse_hash32(value: &str) -> Result<Hash32> {
    parse_hex_bytes::<32>(value)
}

fn parse_hex_bytes<const N: usize>(value: &str) -> Result<[u8; N]> {
    let bytes = hex::decode(value.trim_start_matches("0x"))
        .with_context(|| format!("invalid hex {value}"))?;
    if bytes.len() != N {
        bail!("expected {N} bytes, got {} for {value}", bytes.len());
    }
    let mut out = [0u8; N];
    out.copy_from_slice(&bytes);
    Ok(out)
}

fn address_hex(address: &Address20) -> String {
    format!("0x{}", hex::encode(address))
}

fn hash_hex(hash: &Hash32) -> String {
    format!("0x{}", hex::encode(hash))
}

fn abi_words(data: &str) -> Result<Vec<Vec<u8>>> {
    let bytes = hex::decode(data.trim_start_matches("0x"))
        .with_context(|| format!("invalid ABI hex {data}"))?;
    if bytes.len() % 32 != 0 {
        bail!("ABI payload length {} is not a multiple of 32", bytes.len());
    }
    Ok(bytes.chunks(32).map(|chunk| chunk.to_vec()).collect())
}

fn ensure_words(words: &[Vec<u8>], expected: usize, label: &str) -> Result<()> {
    if words.len() < expected {
        bail!(
            "{label} expected at least {expected} ABI words, got {}",
            words.len()
        );
    }
    Ok(())
}

fn word_to_biguint(word: &[u8]) -> Result<BigUint> {
    if word.len() != 32 {
        bail!("expected 32-byte word, got {}", word.len());
    }
    Ok(BigUint::from_bytes_be(word))
}

fn word_to_bigint(word: &[u8]) -> Result<BigInt> {
    if word.len() != 32 {
        bail!("expected 32-byte word, got {}", word.len());
    }
    let unsigned = BigUint::from_bytes_be(word);
    if word.first().map(|byte| byte & 0x80 != 0).unwrap_or(false) {
        Ok(BigInt::from_biguint(Sign::Plus, unsigned) - (BigInt::one() << 256usize))
    } else {
        Ok(BigInt::from_biguint(Sign::Plus, unsigned))
    }
}

fn word_to_u64(word: &[u8]) -> Result<u64> {
    word_to_biguint(word)?
        .to_u64()
        .ok_or_else(|| anyhow!("value does not fit in u64"))
}

fn nonzero_word_to_u64(word: &[u8]) -> Result<Option<u64>> {
    let value = word_to_u64(word)?;
    Ok((value != 0).then_some(value))
}

fn word_to_bool(word: &[u8]) -> Result<bool> {
    match word_to_u64(word)? {
        0 => Ok(false),
        1 => Ok(true),
        other => bail!("invalid bool word value {other}"),
    }
}

fn pow10_biguint(exponent: u32) -> BigUint {
    BigUint::from(10u32).pow(exponent)
}

fn parse_decimal_biguint(value: &str) -> Result<BigUint> {
    BigUint::parse_bytes(value.as_bytes(), 10)
        .ok_or_else(|| anyhow!("invalid decimal integer {value}"))
}

fn normalize_symbol(symbol: &str) -> String {
    symbol.replace(['-', '/', '_'], "").to_ascii_uppercase()
}

#[cfg(test)]
#[path = "perpl/tests.rs"]
mod tests;
