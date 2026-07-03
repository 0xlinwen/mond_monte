use algo_mm_actors::StrategyMode;
use algo_mm_core::Side;
use algo_mm_valuation::SignalSnapshot;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawdownParams {
    pub drawdown_reduce: f64,
    pub drawdown_shutdown: f64,
}

impl DrawdownParams {
    pub fn new(drawdown_reduce: f64, drawdown_shutdown: f64) -> Self {
        Self {
            drawdown_reduce,
            drawdown_shutdown,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StrategyMetrics {
    pub fair_value: f64,
    pub position: f64,
    pub pnl: f64,
    pub high_water_mark: f64,
    pub drawdown: f64,
    pub mode: StrategyMode,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StrategyState {
    pub position: f64,
    pub quote_pnl: f64,
    pub starting_position: f64,
    pub starting_position_fair_value: f64,
    pub launch_fair_value_initialized: bool,
    pub high_water_mark: f64,
    pub mode: StrategyMode,
    pub drawdown_params: DrawdownParams,
    pub max_short_position: Option<f64>,
}

impl StrategyState {
    pub fn new(
        starting_position: f64,
        initial_fair_value: f64,
        drawdown_params: DrawdownParams,
    ) -> Self {
        Self {
            position: starting_position,
            quote_pnl: 0.0,
            starting_position,
            starting_position_fair_value: initial_fair_value,
            launch_fair_value_initialized: true,
            high_water_mark: 0.0,
            mode: StrategyMode::Normal,
            drawdown_params,
            max_short_position: None,
        }
    }

    pub fn waiting_for_initial_fair_value(
        starting_position: f64,
        drawdown_params: DrawdownParams,
    ) -> Self {
        Self {
            position: starting_position,
            quote_pnl: 0.0,
            starting_position,
            starting_position_fair_value: 0.0,
            launch_fair_value_initialized: false,
            high_water_mark: 0.0,
            mode: StrategyMode::Normal,
            drawdown_params,
            max_short_position: None,
        }
    }

    pub fn with_max_short_position(mut self, max_short_position: f64) -> Self {
        self.max_short_position = Some(max_short_position);
        self
    }

    pub fn position(&self) -> f64 {
        self.position
    }

    pub fn pnl(&self, fair_value: f64) -> f64 {
        if !self.launch_fair_value_initialized {
            return 0.0;
        }
        self.quote_pnl + self.position * fair_value
            - self.starting_position * self.starting_position_fair_value
    }

    pub fn short_exposure(&self, working_sell_quantity: f64) -> f64 {
        (working_sell_quantity - self.position).max(0.0)
    }

    pub fn reset_high_water_mark(&mut self, fair_value: f64) {
        self.high_water_mark = self.pnl(fair_value);
    }

    pub fn mark_to_fair_value(&mut self, fair_value: &SignalSnapshot) -> Option<StrategyMetrics> {
        if !fair_value.is_valid {
            self.pause_for_invalid_fair_value();
            return None;
        }

        let Some(fair_value) = fair_value.value.as_f64() else {
            self.mode = StrategyMode::Stopped;
            return None;
        };
        self.resume_after_valid_fair_value();
        if !self.launch_fair_value_initialized {
            self.starting_position_fair_value = fair_value;
            self.launch_fair_value_initialized = true;
            self.high_water_mark = 0.0;
        }
        let pnl = self.pnl(fair_value);
        if pnl > self.high_water_mark {
            self.high_water_mark = pnl;
        }

        let drawdown = self.high_water_mark - pnl;
        if threshold_enabled(self.drawdown_params.drawdown_shutdown)
            && drawdown >= self.drawdown_params.drawdown_shutdown
        {
            self.mode = StrategyMode::Stopped;
        } else if self.mode != StrategyMode::Stopped
            && threshold_enabled(self.drawdown_params.drawdown_reduce)
            && drawdown >= self.drawdown_params.drawdown_reduce
        {
            self.mode = StrategyMode::ReducePosition;
        }

        Some(StrategyMetrics {
            fair_value,
            position: self.position(),
            pnl,
            high_water_mark: self.high_water_mark,
            drawdown,
            mode: self.mode,
        })
    }

    pub fn apply_fill(&mut self, fill: Fill) {
        match fill.side {
            Side::Buy => {
                self.position += fill.quantity;
                self.quote_pnl -= fill.price * fill.quantity + fill.fee_quote;
            }
            Side::Sell => {
                self.position -= fill.quantity;
                self.quote_pnl += fill.price * fill.quantity - fill.fee_quote;
            }
        }
    }

    pub fn reset_to_normal(&mut self) {
        self.mode = StrategyMode::Normal;
    }

    fn pause_for_invalid_fair_value(&mut self) {
        self.mode = match self.mode {
            StrategyMode::Normal => StrategyMode::NormalPaused,
            StrategyMode::ReducePosition => StrategyMode::ReducePositionPaused,
            mode => mode,
        };
    }

    fn resume_after_valid_fair_value(&mut self) {
        self.mode = match self.mode {
            StrategyMode::NormalPaused => StrategyMode::Normal,
            StrategyMode::ReducePositionPaused => StrategyMode::ReducePosition,
            mode => mode,
        };
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fill {
    pub side: Side,
    pub price: f64,
    pub quantity: f64,
    pub fee_quote: f64,
}

impl Fill {
    pub fn new(side: Side, price: f64, quantity: f64, fee_quote: f64) -> Self {
        Self {
            side,
            price,
            quantity,
            fee_quote,
        }
    }
}

fn threshold_enabled(value: f64) -> bool {
    value > 0.0
}
