use super::*;

pub(super) struct RpcClient {
    inner: EvmRpcClient,
}

impl RpcClient {
    pub(super) fn new(http_url: String, ws_url: String, timeout_secs: u64) -> Result<Self> {
        Ok(Self {
            inner: EvmRpcClient::new(http_url, Some(ws_url), timeout_secs)?,
        })
    }

    pub(super) async fn block_number(&self) -> Result<u64> {
        self.inner.block_number().await
    }

    pub(super) async fn logs(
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

    pub(super) async fn block_info(&self, block_number: u64) -> Result<BlockInfo> {
        self.inner.block_info(block_number).await
    }

    pub(super) async fn subscribe_new_heads(
        &self,
    ) -> Result<(crate::evm_rpc::NewHeadsWebSocket, String)> {
        self.inner.subscribe_new_heads().await
    }
}
