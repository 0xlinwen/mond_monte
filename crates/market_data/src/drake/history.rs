use super::*;

impl App {
    pub(super) async fn block_info(&mut self, block_number: u64) -> Result<BlockInfo> {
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

    pub(super) async fn seed_snapshot_cursors(&mut self, confirmed_head: u64) -> Result<()> {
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
            if market.last_snapshot_minute_ns.is_none() {
                market.last_snapshot_minute_ns = Some(floor_to_minute(seed_ts) - MINUTE_NS);
            }
        }
        Ok(())
    }

    pub(super) async fn logs_for_range(
        &self,
        from_block: u64,
        to_block: u64,
    ) -> Result<Vec<RpcLog>> {
        let mut logs = self
            .logs_for_address(
                self.config.trading_address,
                DRAKE_TRADING_TOPIC0S,
                "trading",
                from_block,
                to_block,
            )
            .await?;
        let mut seen_order_books = HashSet::new();
        for market in self.markets.values() {
            if !seen_order_books.insert(address_hex(&market.config.order_book_address)) {
                continue;
            }
            let mut orderbook_logs = self
                .logs_for_address(
                    market.config.order_book_address,
                    DRAKE_ORDER_BOOK_TOPIC0S,
                    &market.config.symbol,
                    from_block,
                    to_block,
                )
                .await?;
            logs.append(&mut orderbook_logs);
        }
        Ok(logs)
    }

    async fn logs_for_address(
        &self,
        address: Address20,
        topics0: &[&str],
        label: &str,
        from_block: u64,
        to_block: u64,
    ) -> Result<Vec<RpcLog>> {
        if let Some(clickhouse) = &self.clickhouse {
            return clickhouse
                .logs_by_address(&address_hex(&address), topics0, from_block, to_block)
                .await
                .with_context(|| {
                    format!(
                        "failed to fetch Drake ClickHouse logs for {label} in blocks {from_block}..{to_block}"
                    )
                });
        }
        self.rpc
            .logs_by_address(address, topics0, from_block, to_block)
            .await
            .with_context(|| {
                format!(
                    "failed to fetch Drake RPC logs for {label} in blocks {from_block}..{to_block}"
                )
            })
    }

    pub(super) fn uses_clickhouse_history(&self) -> bool {
        self.clickhouse.is_some() && self.config.end_block.is_some()
    }

    pub(super) fn should_write_timestamp(&self, timestamp_ns: i64) -> bool {
        should_write_timestamp(
            timestamp_ns,
            self.config.write_start_ns,
            self.config.write_end_ns,
        )
    }
}
