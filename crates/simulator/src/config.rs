use algo_mm_core::Timestamp;
use std::{error::Error, fmt};

const NS_PER_MS: Timestamp = 1_000_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OrderBookExchangeSimulatorConfig {
    pub submit_latency_to_md_ms: u64,
    pub cancel_latency_to_md_ms: u64,
    pub modify_latency_to_md_ms: u64,
    pub fill_delta_vs_md_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrderBookExchangeSimulatorConfigError {
    field: &'static str,
    latency_ms: u64,
    required_ms: u64,
    fill_delta_vs_md_ms: i64,
}

impl fmt::Display for OrderBookExchangeSimulatorConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} must be at least {} when fill_delta_vs_md_ms is {}; got {}",
            self.field, self.required_ms, self.fill_delta_vs_md_ms, self.latency_ms
        )
    }
}

impl Error for OrderBookExchangeSimulatorConfigError {}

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

    pub fn validate(self) -> Result<(), OrderBookExchangeSimulatorConfigError> {
        let Some(required_ms) = self.negative_fill_delta_ms() else {
            return Ok(());
        };
        self.validate_latency(
            "submit_latency_to_md_ms",
            self.submit_latency_to_md_ms,
            required_ms,
        )?;
        self.validate_latency(
            "cancel_latency_to_md_ms",
            self.cancel_latency_to_md_ms,
            required_ms,
        )?;
        self.validate_latency(
            "modify_latency_to_md_ms",
            self.modify_latency_to_md_ms,
            required_ms,
        )?;
        Ok(())
    }

    pub(crate) fn assert_valid(self) {
        self.validate()
            .expect("invalid order book exchange simulator config");
    }

    pub(crate) fn fill_lookahead_ns(self) -> Timestamp {
        self.negative_fill_delta_ms()
            .unwrap_or(0)
            .saturating_mul(NS_PER_MS)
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

    fn validate_latency(
        self,
        field: &'static str,
        latency_ms: u64,
        required_ms: u64,
    ) -> Result<(), OrderBookExchangeSimulatorConfigError> {
        if latency_ms >= required_ms {
            return Ok(());
        }
        Err(OrderBookExchangeSimulatorConfigError {
            field,
            latency_ms,
            required_ms,
            fill_delta_vs_md_ms: self.fill_delta_vs_md_ms,
        })
    }

    fn negative_fill_delta_ms(self) -> Option<u64> {
        (self.fill_delta_vs_md_ms < 0).then(|| self.fill_delta_vs_md_ms.unsigned_abs())
    }
}
