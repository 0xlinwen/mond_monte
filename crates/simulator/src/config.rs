use algo_mm_core::Timestamp;

const NS_PER_MS: Timestamp = 1_000_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OrderBookExchangeSimulatorConfig {
    pub submit_latency_to_md_ms: u64,
    pub cancel_latency_to_md_ms: u64,
    pub modify_latency_to_md_ms: u64,
    pub fill_delta_vs_md_ms: i64,
}

impl OrderBookExchangeSimulatorConfig {
    pub fn new(submit_latency_to_md_ms: u64, cancel_latency_to_md_ms: u64) -> Self {
        Self {
            submit_latency_to_md_ms,
            cancel_latency_to_md_ms,
            modify_latency_to_md_ms: cancel_latency_to_md_ms,
            fill_delta_vs_md_ms: 0,
        }
    }

    pub fn with_fill_delta_vs_md_ms(mut self, fill_delta_vs_md_ms: i64) -> Self {
        self.fill_delta_vs_md_ms = fill_delta_vs_md_ms;
        self
    }

    pub fn with_modify_latency_to_md_ms(mut self, modify_latency_to_md_ms: u64) -> Self {
        self.modify_latency_to_md_ms = modify_latency_to_md_ms;
        self
    }

    pub(crate) fn submit_latency_ns(self) -> Timestamp {
        self.submit_latency_to_md_ms.saturating_mul(NS_PER_MS)
    }

    pub(crate) fn cancel_latency_ns(self) -> Timestamp {
        self.cancel_latency_to_md_ms.saturating_mul(NS_PER_MS)
    }

    pub(crate) fn modify_latency_ns(self) -> Timestamp {
        self.modify_latency_to_md_ms.saturating_mul(NS_PER_MS)
    }

    pub(crate) fn fill_visible_timestamp(self, timestamp: Timestamp) -> Timestamp {
        let delta_ns = self.fill_delta_vs_md_ms.saturating_mul(NS_PER_MS as i64);
        if delta_ns >= 0 {
            timestamp.saturating_add(delta_ns as u64)
        } else {
            timestamp.saturating_sub(delta_ns.unsigned_abs())
        }
    }
}
