use algo_mm_core::{BookLevel, Side};

use crate::{ActorParams, StrategyMode};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct EdgePair {
    pub(crate) buy_edge_bps: f64,
    pub(crate) sell_edge_bps: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PositionSkew {
    pub(crate) prop_of_max_position: f64,
    pub(crate) abs_prop_of_max_position: f64,
    pub(crate) prop_skew_buy: f64,
    pub(crate) prop_skew_sell: f64,
}

pub(crate) fn position_skew(params: &ActorParams, position: f64) -> PositionSkew {
    skew_from_parts(
        params.max_position,
        params.prop_skew_entry,
        params.prop_skew_exit,
        position,
    )
}

fn skew_from_parts(
    max_position: f64,
    prop_skew_entry: f64,
    prop_skew_exit: f64,
    position: f64,
) -> PositionSkew {
    let prop = if max_position <= 0.0 {
        0.0
    } else {
        (position / max_position).clamp(-1.0, 1.0)
    };
    let abs_prop = prop.abs();

    let (prop_skew_buy, prop_skew_sell) = if position > 0.0 {
        (prop_skew_entry, -prop_skew_exit)
    } else if position < 0.0 {
        (-prop_skew_exit, prop_skew_entry)
    } else {
        (prop_skew_entry, prop_skew_entry)
    };

    PositionSkew {
        prop_of_max_position: prop,
        abs_prop_of_max_position: abs_prop,
        prop_skew_buy,
        prop_skew_sell,
    }
}

pub(crate) fn skewed_edges(
    params: &ActorParams,
    position: f64,
    global_position: Option<f64>,
) -> EdgePair {
    let skew = position_skew(params, position);
    let global_skew = params.global_skew.map(|global_skew| {
        skew_from_parts(
            global_skew.max_global_position,
            global_skew.prop_skew_global_entry,
            global_skew.prop_skew_global_exit,
            global_position.unwrap_or(0.0),
        )
    });

    EdgePair {
        buy_edge_bps: params.baseline_edge_bps
            * (1.0
                + skew.abs_prop_of_max_position * skew.prop_skew_buy
                + global_skew
                    .map(|skew| skew.abs_prop_of_max_position * skew.prop_skew_buy)
                    .unwrap_or(0.0)),
        sell_edge_bps: params.baseline_edge_bps
            * (1.0
                + skew.abs_prop_of_max_position * skew.prop_skew_sell
                + global_skew
                    .map(|skew| skew.abs_prop_of_max_position * skew.prop_skew_sell)
                    .unwrap_or(0.0)),
    }
}

pub(crate) fn side_allowed(
    side: Side,
    params: &ActorParams,
    mode: StrategyMode,
    position: f64,
    global_position: Option<f64>,
) -> bool {
    match mode {
        StrategyMode::Normal => {
            side_within_position_limit(side, params.max_position, position)
                && side_within_global_position_limit(side, params, global_position)
        }
        StrategyMode::NormalPaused | StrategyMode::ReducePositionPaused | StrategyMode::Stopped => {
            false
        }
        StrategyMode::ReducePosition => match side {
            Side::Buy => position < 0.0,
            Side::Sell => position > 0.0,
        },
    }
}

fn side_within_global_position_limit(
    side: Side,
    params: &ActorParams,
    global_position: Option<f64>,
) -> bool {
    let Some(global_skew) = params.global_skew else {
        return true;
    };

    side_within_position_limit(
        side,
        global_skew.max_global_position,
        global_position.unwrap_or(0.0),
    )
}

fn side_within_position_limit(side: Side, max_position: f64, position: f64) -> bool {
    match side {
        Side::Buy => position < max_position,
        Side::Sell => position > -max_position,
    }
}

pub(crate) fn clipped_quantity(
    side: Side,
    quantity: f64,
    mode: StrategyMode,
    position: f64,
) -> f64 {
    if mode != StrategyMode::ReducePosition {
        return quantity;
    }

    match side {
        Side::Buy if position < 0.0 => quantity.min(position.abs()),
        Side::Sell if position > 0.0 => quantity.min(position),
        _ => 0.0,
    }
}

pub(crate) fn maintains_edge(side: Side, price: f64, fair_value: f64, min_edge_bps: f64) -> bool {
    match side {
        Side::Buy => ((fair_value / price) - 1.0) * 10_000.0 >= min_edge_bps,
        Side::Sell => ((price / fair_value) - 1.0) * 10_000.0 >= min_edge_bps,
    }
}

pub(crate) fn executable_buy(
    asks: &[BookLevel],
    limit_price: f64,
    max_quantity: f64,
) -> Option<(f64, f64)> {
    let ask = asks.first()?;
    if ask.price <= limit_price {
        Some((limit_price, max_quantity.min(ask.quantity)))
    } else {
        None
    }
}

pub(crate) fn executable_sell(
    bids: &[BookLevel],
    limit_price: f64,
    max_quantity: f64,
) -> Option<(f64, f64)> {
    let bid = bids.first()?;
    if bid.price >= limit_price {
        Some((limit_price, max_quantity.min(bid.quantity)))
    } else {
        None
    }
}

pub(crate) fn round_down_to_tick(price: f64, tick_size: f64) -> f64 {
    if tick_size <= 0.0 {
        return price;
    }
    (price / tick_size).floor() * tick_size
}

pub(crate) fn round_up_to_tick(price: f64, tick_size: f64) -> f64 {
    if tick_size <= 0.0 {
        return price;
    }
    (price / tick_size).ceil() * tick_size
}
