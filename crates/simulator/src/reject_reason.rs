use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RejectReason {
    DuplicateSimulatedOrder,
    PostOnlyWouldCrossRestingLiquidity,
    UnknownSimulatedOrder,
}

impl RejectReason {
    pub fn id(self) -> &'static str {
        match self {
            Self::DuplicateSimulatedOrder => "duplicate_simulated_order",
            Self::PostOnlyWouldCrossRestingLiquidity => "post_only_would_cross_resting_liquidity",
            Self::UnknownSimulatedOrder => "unknown_simulated_order",
        }
    }
}

impl fmt::Display for RejectReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.id())
    }
}
