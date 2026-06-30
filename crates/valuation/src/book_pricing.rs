use algo_mm_core::{InstrumentId, Side};
use algo_mm_feed::{Feed, FeedBookLevel};

#[derive(Clone, Debug, Default)]
pub(crate) struct BookPricingCache {
    instrument: Option<InstrumentId>,
    bid: Option<BookSidePricing>,
    ask: Option<BookSidePricing>,
}

impl BookPricingCache {
    pub(crate) fn clear(&mut self) {
        self.instrument = None;
        self.bid = None;
        self.ask = None;
    }

    pub(crate) fn price_for_size(
        &mut self,
        feed: &Feed,
        side: Side,
        target_qty: f64,
        invalid_if_out_of_size: bool,
    ) -> Option<f64> {
        self.ensure_feed(feed);
        match side {
            Side::Buy => self
                .bid
                .get_or_insert_with(BookSidePricing::default)
                .price_for_size(feed.buy_book().levels(), target_qty, invalid_if_out_of_size),
            Side::Sell => self
                .ask
                .get_or_insert_with(BookSidePricing::default)
                .price_for_size(
                    feed.sell_book().levels(),
                    target_qty,
                    invalid_if_out_of_size,
                ),
        }
    }

    pub(crate) fn price_for_notional(
        &mut self,
        feed: &Feed,
        side: Side,
        target_notional: f64,
        invalid_if_out_of_size: bool,
    ) -> Option<f64> {
        self.ensure_feed(feed);
        match side {
            Side::Buy => self
                .bid
                .get_or_insert_with(BookSidePricing::default)
                .price_for_notional(
                    feed.buy_book().levels(),
                    target_notional,
                    invalid_if_out_of_size,
                ),
            Side::Sell => self
                .ask
                .get_or_insert_with(BookSidePricing::default)
                .price_for_notional(
                    feed.sell_book().levels(),
                    target_notional,
                    invalid_if_out_of_size,
                ),
        }
    }

    pub(crate) fn resting_quantity(
        &mut self,
        feed: &Feed,
        side: Side,
        levels: usize,
    ) -> Option<f64> {
        self.ensure_feed(feed);
        let feed_levels = match side {
            Side::Buy => feed.buy_book().levels(),
            Side::Sell => feed.sell_book().levels(),
        };
        resting_quantity(feed_levels, levels)
    }

    fn ensure_feed(&mut self, feed: &Feed) {
        if self.instrument.as_ref() != Some(feed.instrument()) {
            self.instrument = Some(feed.instrument().clone());
            self.bid = None;
            self.ask = None;
        }
    }
}

#[derive(Clone, Debug, Default)]
struct BookSidePricing {
    levels: Vec<BookPricingLevel>,
    next_level_index: usize,
}

impl BookSidePricing {
    fn price_for_size(
        &mut self,
        feed_levels: &[FeedBookLevel],
        target_qty: f64,
        invalid_if_out_of_size: bool,
    ) -> Option<f64> {
        self.extend_until(feed_levels, |level| level.cumulative_qty >= target_qty);
        let index = self
            .levels
            .partition_point(|level| level.cumulative_qty < target_qty);
        if let Some(level) = self.levels.get(index) {
            let prior = index
                .checked_sub(1)
                .and_then(|prior_index| self.levels.get(prior_index));
            let prior_qty = prior.map(|level| level.cumulative_qty).unwrap_or(0.0);
            let prior_notional = prior.map(|level| level.cumulative_notional).unwrap_or(0.0);
            let remaining = target_qty - prior_qty;
            return Some((prior_notional + remaining * level.price) / target_qty);
        }

        if invalid_if_out_of_size {
            None
        } else {
            self.levels.last().map(|level| {
                let remaining = target_qty - level.cumulative_qty;
                (level.cumulative_notional + remaining * level.price) / target_qty
            })
        }
    }

    fn price_for_notional(
        &mut self,
        feed_levels: &[FeedBookLevel],
        target_notional: f64,
        invalid_if_out_of_size: bool,
    ) -> Option<f64> {
        self.extend_until(feed_levels, |level| {
            level.cumulative_notional >= target_notional
        });
        let index = self
            .levels
            .partition_point(|level| level.cumulative_notional < target_notional);
        if let Some(level) = self.levels.get(index) {
            let prior = index
                .checked_sub(1)
                .and_then(|prior_index| self.levels.get(prior_index));
            let prior_qty = prior.map(|level| level.cumulative_qty).unwrap_or(0.0);
            let prior_notional = prior.map(|level| level.cumulative_notional).unwrap_or(0.0);
            let remaining_notional = target_notional - prior_notional;
            let filled_qty = prior_qty + remaining_notional / level.price;
            return Some(target_notional / filled_qty);
        }

        if invalid_if_out_of_size {
            None
        } else {
            self.levels.last().map(|level| {
                let remaining_notional = target_notional - level.cumulative_notional;
                target_notional / (level.cumulative_qty + remaining_notional / level.price)
            })
        }
    }

    fn extend_until(
        &mut self,
        feed_levels: &[FeedBookLevel],
        mut done: impl FnMut(&BookPricingLevel) -> bool,
    ) {
        while self.levels.last().map_or(true, |level| !done(level))
            && self.next_level_index < feed_levels.len()
        {
            let feed_level = &feed_levels[self.next_level_index];
            let prior = self.levels.last().copied().unwrap_or_default();
            let quantity = feed_level.quantity();
            self.levels.push(BookPricingLevel {
                price: feed_level.price,
                cumulative_qty: prior.cumulative_qty + quantity,
                cumulative_notional: prior.cumulative_notional + feed_level.price * quantity,
            });
            self.next_level_index += 1;
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct BookPricingLevel {
    price: f64,
    cumulative_qty: f64,
    cumulative_notional: f64,
}

fn resting_quantity(feed_levels: &[FeedBookLevel], levels: usize) -> Option<f64> {
    if levels == 0 || feed_levels.len() < levels {
        return None;
    }
    let quantity = feed_levels
        .iter()
        .take(levels)
        .map(FeedBookLevel::quantity)
        .sum::<f64>();
    (quantity > 0.0).then_some(quantity)
}
