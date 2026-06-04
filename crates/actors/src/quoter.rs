use algo_mm_core::{ActorId, Side};

use crate::helpers::{
    clipped_quantity, maintains_edge, round_down_to_tick, round_up_to_tick, side_allowed,
    skewed_edges,
};
use crate::{Actor, ActorContext, ActorParams, OrderIntent, StrategyMode};

#[derive(Clone, Debug, PartialEq)]
pub struct Quoter {
    params: ActorParams,
    prop_maintain: f64,
}

impl Quoter {
    pub fn new(params: ActorParams, prop_maintain: f64) -> Self {
        Self {
            params,
            prop_maintain,
        }
    }
}

impl Actor for Quoter {
    fn id(&self) -> &ActorId {
        &self.params.id
    }

    fn on_signal_update(&self, ctx: &ActorContext) -> Vec<OrderIntent> {
        if ctx.mode == StrategyMode::Stopped {
            return self.cancel_all();
        }

        let Some(fair_value) = ctx.fair_value_number() else {
            return self.cancel_all();
        };

        let mut intents = Vec::new();
        let edges = skewed_edges(&self.params, ctx.strategy_position);

        if side_allowed(Side::Buy, ctx.mode, ctx.strategy_position) {
            let price = round_down_to_tick(
                fair_value * (1.0 - edges.buy_edge_bps / 10_000.0),
                ctx.tick_size,
            );
            let quantity = clipped_quantity(
                Side::Buy,
                self.params.quantity,
                ctx.mode,
                ctx.strategy_position,
            );
            self.sync_limit_side(
                ctx,
                Side::Buy,
                price,
                quantity,
                edges.buy_edge_bps,
                &mut intents,
            );
        } else {
            self.cancel_side(ctx, Side::Buy, &mut intents);
        }

        if side_allowed(Side::Sell, ctx.mode, ctx.strategy_position) {
            let price = round_up_to_tick(
                fair_value * (1.0 + edges.sell_edge_bps / 10_000.0),
                ctx.tick_size,
            );
            let quantity = clipped_quantity(
                Side::Sell,
                self.params.quantity,
                ctx.mode,
                ctx.strategy_position,
            );
            self.sync_limit_side(
                ctx,
                Side::Sell,
                price,
                quantity,
                edges.sell_edge_bps,
                &mut intents,
            );
        } else {
            self.cancel_side(ctx, Side::Sell, &mut intents);
        }

        intents
    }

    fn on_signal_valid_update(&self, ctx: &ActorContext) -> Vec<OrderIntent> {
        if ctx.fair_value.is_valid {
            Vec::new()
        } else {
            self.cancel_all()
        }
    }
}

impl Quoter {
    fn cancel_all(&self) -> Vec<OrderIntent> {
        vec![OrderIntent::CancelAllForActor {
            actor_id: self.params.id.clone(),
            instrument: self.params.instrument.clone(),
        }]
    }

    fn sync_limit_side(
        &self,
        ctx: &ActorContext,
        side: Side,
        desired_price: f64,
        desired_quantity: f64,
        submit_edge_bps: f64,
        intents: &mut Vec<OrderIntent>,
    ) {
        if desired_quantity <= 0.0 {
            self.cancel_side(ctx, side, intents);
            return;
        }

        let resting = ctx.resting_orders.iter().find(|order| order.side == side);
        let Some(resting) = resting else {
            intents.push(OrderIntent::SubmitLimit {
                actor_id: self.params.id.clone(),
                instrument: self.params.instrument.clone(),
                side,
                price: desired_price,
                quantity: desired_quantity,
            });
            return;
        };

        let Some(fair_value) = ctx.fair_value_number() else {
            self.cancel_side(ctx, side, intents);
            return;
        };

        let cancel_edge_bps = submit_edge_bps * (1.0 - self.prop_maintain);
        if !maintains_edge(side, resting.price, fair_value, cancel_edge_bps)
            || resting.quantity > desired_quantity
        {
            intents.push(OrderIntent::Cancel {
                actor_id: self.params.id.clone(),
                instrument: self.params.instrument.clone(),
                side,
            });
        }
    }

    fn cancel_side(&self, ctx: &ActorContext, side: Side, intents: &mut Vec<OrderIntent>) {
        if ctx.resting_orders.iter().any(|order| order.side == side) {
            intents.push(OrderIntent::Cancel {
                actor_id: self.params.id.clone(),
                instrument: self.params.instrument.clone(),
                side,
            });
        }
    }
}
