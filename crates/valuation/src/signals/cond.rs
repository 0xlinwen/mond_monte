//! `Cond` signal.
//!
//! Parameters:
//! - `condition`: signal id whose numeric value is compared to zero.
//! - `signal_if_true`: signal id to emit when `condition != 0.0`.
//! - `signal_if_false`: signal id to emit when `condition == 0.0`.
//!
//! Behavior:
//! - Depends on `condition`, `signal_if_true`, and `signal_if_false`.
//! - Recomputes whenever any dependency value or validity changes.
//! - Emits `signal_if_true` when `condition` is nonzero, otherwise emits
//!   `signal_if_false`.
//! - Is valid only when `condition` and the selected branch are valid.
//! - Recomputes during end-of-packet cleanup when any dependency changes during
//!   that phase.

use algo_mm_config::SignalConfig;
use algo_mm_core::SignalId;

use crate::{
    BuildError, MutableSignalState, Signal, SignalContext, SignalUpdate, SignalValue, required_id,
    required_signal_id_param,
};

#[derive(Clone, Debug)]
struct CondSignal {
    id: SignalId,
    condition: SignalId,
    signal_if_true: SignalId,
    signal_if_false: SignalId,
    dependencies: Vec<SignalId>,
    value: SignalValue,
    is_valid: bool,
}

impl Signal for CondSignal {
    fn id(&self) -> &SignalId {
        &self.id
    }

    fn dependencies(&self) -> &[SignalId] {
        &self.dependencies
    }

    fn on_signal_update(&mut self, ctx: &SignalContext) -> SignalUpdate {
        self.recompute(ctx)
    }

    fn on_signal_valid_update(&mut self, ctx: &SignalContext) -> SignalUpdate {
        self.recompute(ctx)
    }

    fn on_end_of_packet_signal_changed(&mut self, ctx: &SignalContext) -> SignalUpdate {
        self.recompute(ctx)
    }

    fn value(&self) -> SignalValue {
        self.value.clone()
    }

    fn is_valid(&self) -> bool {
        self.is_valid
    }
}

impl CondSignal {
    fn recompute(&mut self, ctx: &SignalContext) -> SignalUpdate {
        if !ctx.is_valid(&self.condition) {
            return self.set_number_and_validity(None);
        }
        let Some(condition) = ctx.number(&self.condition) else {
            return self.set_number_and_validity(None);
        };
        let selected = if condition != 0.0 {
            &self.signal_if_true
        } else {
            &self.signal_if_false
        };
        if !ctx.is_valid(selected) {
            return self.set_number_and_validity(None);
        }
        self.set_number_and_validity(ctx.number(selected))
    }
}

impl MutableSignalState for CondSignal {
    fn value_mut(&mut self) -> &mut SignalValue {
        &mut self.value
    }

    fn valid_mut(&mut self) -> &mut bool {
        &mut self.is_valid
    }
}

pub(crate) fn build_cond_signal(config: &SignalConfig) -> Result<Box<dyn Signal>, BuildError> {
    let condition = required_signal_id_param(config, "condition")?;
    let signal_if_true = required_signal_id_param(config, "signal_if_true")?;
    let signal_if_false = required_signal_id_param(config, "signal_if_false")?;
    let dependencies = vec![
        condition.clone(),
        signal_if_true.clone(),
        signal_if_false.clone(),
    ];

    Ok(Box::new(CondSignal {
        id: required_id(config)?,
        condition,
        signal_if_true,
        signal_if_false,
        dependencies,
        value: SignalValue::default(),
        is_valid: false,
    }))
}
