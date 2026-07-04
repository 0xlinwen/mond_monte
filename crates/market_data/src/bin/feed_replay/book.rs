use crate::formatting::{format_quantity, format_total};
use algo_mm_feed::{Feed, FeedBookLevel};

const BOOK_DEPTH: usize = 10;
const LEVEL_INDEX_WIDTH: usize = 2;

pub(crate) fn print_feed_book(feed: &Feed) {
    println!("book instrument={} top_{}:", feed.instrument(), BOOK_DEPTH);
    let asks = feed
        .sell_book()
        .levels()
        .iter()
        .take(BOOK_DEPTH)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>();
    let bids = feed
        .buy_book()
        .levels()
        .iter()
        .take(BOOK_DEPTH)
        .collect::<Vec<_>>();
    print_feed_side("asks", asks, false);
    print_feed_side("bids", bids, true);
}

fn print_feed_side(label: &str, displayed_levels: Vec<&FeedBookLevel>, innermost_first: bool) {
    println!("  {label}:");
    for (display_idx, level) in displayed_levels.iter().enumerate() {
        let level_idx = level_index(display_idx, displayed_levels.len(), innermost_first);
        println!("{}", feed_book_level_to_string(level_idx, level));
    }
}

pub(crate) fn feed_book_level_to_string(level_idx: usize, level: &FeedBookLevel) -> String {
    let line = format!(
        "    {:>index_width$} price={} total={}",
        level_idx,
        format_quantity(level.price),
        format_total(level.quantity()),
        index_width = LEVEL_INDEX_WIDTH
    );
    if is_level_granularity(level) {
        line
    } else {
        format!("{line} orders=[{}]", order_details(level))
    }
}

fn is_level_granularity(level: &FeedBookLevel) -> bool {
    level.orders.iter().all(|order| match &order.order_id {
        Some(order_id) => is_synthetic_level_order_id(order_id.as_str()),
        None => true,
    })
}

fn is_synthetic_level_order_id(order_id: &str) -> bool {
    matches!(
        order_id.split_once(':').map(|(prefix, _)| prefix),
        Some("binance-level" | "bybit-level" | "coinbase-level" | "lighter-level" | "okx-level")
    )
}

fn order_details(level: &FeedBookLevel) -> String {
    level
        .orders
        .iter()
        .map(|order| match &order.order_id {
            Some(order_id) => format!("{}:{}", order_id, format_quantity(order.quantity)),
            None => format!("aggregate:{}", format_quantity(order.quantity)),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn level_index(display_idx: usize, displayed_len: usize, innermost_first: bool) -> usize {
    if innermost_first {
        display_idx
    } else {
        displayed_len.saturating_sub(display_idx + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use algo_mm_feed::BookOrder;

    #[test]
    fn feed_book_level_to_string_omits_synthetic_level_orders() {
        let aggregate = FeedBookLevel::aggregate(10.0, 2.0);
        let synthetic = FeedBookLevel::new(
            10.0,
            vec![BookOrder::new("binance-level:10.000000000000", 2.0)],
        );
        let lighter_synthetic = FeedBookLevel::new(
            10.0,
            vec![BookOrder::new("lighter-level:10.000000000000", 2.0)],
        );

        assert!(!feed_book_level_to_string(0, &aggregate).contains("orders=["));
        assert!(!feed_book_level_to_string(0, &synthetic).contains("orders=["));
        assert!(!feed_book_level_to_string(0, &lighter_synthetic).contains("orders=["));
    }

    #[test]
    fn feed_book_level_to_string_includes_real_order_ids() {
        let level = FeedBookLevel::new(10.0, vec![BookOrder::new("61722943", 2.0)]);

        let text = feed_book_level_to_string(0, &level);

        assert!(text.contains("orders=[61722943:2.000000]"));
    }
}
