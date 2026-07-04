use crate::{book::print_feed_book, formatting::FIELD_NAME_WIDTH, time::format_timestamp_pair};
use algo_mm_core::Timestamp;
use algo_mm_feed::Feed;

const TRANSACTION_HASH_WIDTH: usize = 66;
const PACKET_SEPARATOR_WIDTH: usize = 2 + FIELD_NAME_WIDTH + 1 + TRANSACTION_HASH_WIDTH;

pub(crate) fn print_packet_boundary(
    packet_index: usize,
    timestamp: Timestamp,
    update_count: usize,
) {
    println!();
    println!(
        "{}",
        packet_boundary_to_string(packet_index, timestamp, update_count)
    );
}

pub(crate) fn packet_boundary_to_string(
    packet_index: usize,
    timestamp: Timestamp,
    update_count: usize,
) -> String {
    let fields = [
        ("timestamp", format_timestamp_pair(timestamp)),
        ("updates", update_count.to_string()),
    ];
    let mut lines = vec![packet_separator(packet_index)];
    lines.extend(fields.into_iter().map(|(name, value)| {
        let label = format!("{name}:");
        format!("  {label:<FIELD_NAME_WIDTH$} {value}")
    }));
    lines.join("\n")
}

fn packet_separator(packet_index: usize) -> String {
    let label = format!(" packet {packet_index} ");
    if label.len() >= PACKET_SEPARATOR_WIDTH {
        return label;
    }
    let dash_count = PACKET_SEPARATOR_WIDTH - label.len();
    let left_dash_count = dash_count / 2;
    let right_dash_count = dash_count - left_dash_count;
    format!(
        "{}{}{}",
        "-".repeat(left_dash_count),
        label,
        "-".repeat(right_dash_count)
    )
}

pub(crate) fn print_replay_update(update_index: usize, update_text: &str, feed: &Feed) {
    println!();
    println!("update {update_index}");
    println!("{update_text}");
    print_feed_book(feed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_boundary_to_string_formats_packet_metadata() {
        let text = packet_boundary_to_string(0, 1_782_068_416_994_000_000, 15);
        let packet_line = text.lines().next().unwrap();
        let transaction_hash_line = format!(
            "  {:<FIELD_NAME_WIDTH$} {}",
            "transaction_hash:",
            "0x2e75255beb05ed2bbbf1b4cdc03d7b7bbb66c35553c7cca6ecb9341e8919a0f9"
        );

        assert!(packet_line.contains("packet 0"));
        assert_eq!(packet_line.len(), transaction_hash_line.len());
        assert!(text.contains("timestamp:"));
        assert!(text.contains("1782068416994000000 [2026-06-21T19:00:16.994000000Z]"));
        assert!(!text.contains("timestamp_ns:"));
        assert!(!text.contains("timestamp_utc:"));
        assert!(text.contains("updates:"));
        assert!(text.contains("15"));
    }
}
