use super::*;

impl App {
    pub(super) async fn seed_historical_order_books(&mut self, confirmed_head: u64) -> Result<()> {
        if self.config.end_block.is_none() || self.config.snapshot_depth == 0 {
            return Ok(());
        }
        if self
            .markets
            .values()
            .all(|market| !market.orders.is_empty())
        {
            return Ok(());
        }

        let snapshot_block = self.next_block.saturating_sub(1).min(confirmed_head);
        let snapshot_timestamp_ns = self.block_info(snapshot_block).await?.timestamp_ns;
        let targets = self
            .markets
            .iter()
            .filter(|(_, market)| market.orders.is_empty())
            .map(|(market_id, market)| {
                (
                    *market_id,
                    market.config.symbol.clone(),
                    market.config.order_book_address,
                )
            })
            .collect::<Vec<_>>();

        for (market_id, symbol, order_book_address) in targets {
            let mut orders = Vec::new();
            for side in [KnownSide::Buy, KnownSide::Sell] {
                let mut side_orders = self
                    .rpc
                    .top_n_orders(
                        order_book_address,
                        side,
                        self.config.snapshot_depth,
                        snapshot_block,
                    )
                    .await
                    .with_context(|| {
                        format!(
                            "failed to seed Drake {symbol} {side:?} book at block {snapshot_block}"
                        )
                    })?;
                orders.append(&mut side_orders);
            }

            let count = self
                .markets
                .get_mut(&market_id)
                .ok_or_else(|| anyhow!("missing Drake market {market_id}"))?
                .seed_orders(orders, snapshot_block, snapshot_timestamp_ns);
            eprintln!(
                "seeded Drake {symbol} order book at block {snapshot_block} with {count} orders from top {} levels",
                self.config.snapshot_depth
            );
        }

        Ok(())
    }
}
