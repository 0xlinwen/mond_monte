use super::*;

impl App {
    pub(super) fn record_unconfigured_market(&mut self, market_id: u64, event: &DecodedEvent) {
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
                "Drake skipping unconfigured market {market_id} first seen at {}:{}; subsequent events summarized",
                event.block_number, event.log_index
            );
        }
    }

    pub(super) fn record_unknown_order(&mut self, order_id: u64, event: &DecodedEvent) {
        let result =
            self.unknown_order_diagnostics
                .record(order_id, event.block_number, event.log_index);
        if let Some(summary) = result.summary {
            Self::log_unknown_order_summary(&summary);
        }
        if result.first_seen_key {
            eprintln!(
                "Drake skipping event for unknown order {order_id} first seen at {}:{}; subsequent events summarized",
                event.block_number, event.log_index
            );
        }
    }

    pub(super) fn flush_diagnostics_due(&mut self) {
        if let Some(summary) = self.unconfigured_market_diagnostics.flush_due() {
            Self::log_unconfigured_market_summary(&summary);
        }
        if let Some(summary) = self.unknown_order_diagnostics.flush_due() {
            Self::log_unknown_order_summary(&summary);
        }
    }

    pub(super) fn flush_diagnostics(&mut self) {
        if let Some(summary) = self.unconfigured_market_diagnostics.flush() {
            Self::log_unconfigured_market_summary(&summary);
        }
        if let Some(summary) = self.unknown_order_diagnostics.flush() {
            Self::log_unknown_order_summary(&summary);
        }
    }

    fn log_unconfigured_market_summary(summary: &DiagnosticSummary<u64>) {
        log_diagnostic_summary("unconfigured markets", "market", summary);
    }

    fn log_unknown_order_summary(summary: &DiagnosticSummary<u64>) {
        log_diagnostic_summary("unknown orders", "order", summary);
    }
}

fn log_diagnostic_summary(label: &str, key_label: &str, summary: &DiagnosticSummary<u64>) {
    let keys = summary
        .keys
        .iter()
        .map(|key| format!("{key_label} {}={}", key.key, key.count))
        .collect::<Vec<_>>()
        .join(", ");
    eprintln!(
        "Drake skipped {} events for {label} over {}s: {}; blocks {}:{}..{}:{}",
        summary.total_count,
        summary.elapsed.as_secs(),
        keys,
        summary.first_block,
        summary.first_log_index,
        summary.last_block,
        summary.last_log_index
    );
}
