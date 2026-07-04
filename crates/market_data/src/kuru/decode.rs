use super::*;

pub(super) fn decode_order_created_payload(data_words: &[Vec<u8>]) -> Result<EventPayload> {
    ensure_words(data_words, 5, "OrderCreated")?;
    Ok(EventPayload::OrderCreated {
        source_event_type: SourceEventType::OrderCreated,
        order_id: uint_word_to_u64(&data_words[0])?,
        owner: word_to_address(&data_words[1])?,
        side: bool_word_to_side(&data_words[4])?,
        price_raw: word_to_u64(&data_words[3])?,
        size_raw: word_to_biguint(&data_words[2])?,
        flipped_id: 0,
        flipped_price_raw: 0,
    })
}

pub(super) fn decode_flip_order_created_payload(
    data_words: &[Vec<u8>],
    topic0: &str,
) -> Result<EventPayload> {
    let (label, source_event_type) = if topic0 == FLIP_ORDER_CREATED_TOPIC0 {
        ("FlipOrderCreated", SourceEventType::FlipOrderCreated)
    } else {
        ("FlippedOrderCreated", SourceEventType::FlippedOrderCreated)
    };
    ensure_words(data_words, 7, label)?;

    // Both flip creation events carry flippedId and flippedPrice, but the
    // active book order is represented by orderId, owner, size, price, isBuy.
    Ok(EventPayload::OrderCreated {
        source_event_type,
        order_id: uint_word_to_u64(&data_words[0])?,
        owner: word_to_address(&data_words[2])?,
        side: bool_word_to_side(&data_words[6])?,
        price_raw: word_to_u64(&data_words[4])?,
        size_raw: word_to_biguint(&data_words[3])?,
        flipped_id: uint_word_to_u64(&data_words[1])?,
        flipped_price_raw: word_to_u64(&data_words[5])?,
    })
}
