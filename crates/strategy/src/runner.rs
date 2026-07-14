use crate::{MarketDataPacket, StrategyEngine, StrategyEngineCycle, StrategyEngineOrderEventCycle};
use algo_mm_core::{BookEvent, InstrumentId, SignalId, Timestamp};
use algo_mm_execution::{
    ExecutionError, ExecutionVenue, OrderEvent, OrderManagerError, OrderRequest,
};
use algo_mm_feed::{BookUpdate, TradeUpdate};
use algo_mm_post_trade::{ActionRecord, ActionTriggerType, PostTradeSink};
use algo_mm_valuation::{SignalNotification, SignalSnapshot};
use std::collections::BTreeMap;

pub struct StrategyRunner<V, S> {
    pub engine: StrategyEngine,
    pub venue: V,
    pub post_trade_sink: S,
}

#[derive(Debug)]
pub enum StrategyRunnerError<SinkError> {
    Strategy(OrderManagerError),
    Venue(ExecutionError),
    PostTrade(SinkError),
}

impl<SinkError> From<OrderManagerError> for StrategyRunnerError<SinkError> {
    fn from(error: OrderManagerError) -> Self {
        Self::Strategy(error)
    }
}

impl<SinkError> From<ExecutionError> for StrategyRunnerError<SinkError> {
    fn from(error: ExecutionError) -> Self {
        Self::Venue(error)
    }
}

impl<V, S> StrategyRunner<V, S>
where
    V: ExecutionVenue,
    S: PostTradeSink,
{
    pub fn new(engine: StrategyEngine, venue: V, post_trade_sink: S) -> Self {
        Self {
            engine,
            venue,
            post_trade_sink,
        }
    }

    pub fn on_book_update(
        &mut self,
        instrument: impl Into<InstrumentId>,
        update: BookUpdate,
    ) -> Result<StrategyEngineCycle, StrategyRunnerError<S::Error>> {
        let cycle = self.engine.on_book_update(instrument, update)?;
        self.handle_market_data_cycle_outputs(&cycle)?;
        Ok(cycle)
    }

    pub fn on_trade_update(
        &mut self,
        instrument: impl Into<InstrumentId>,
        update: TradeUpdate,
    ) -> Result<StrategyEngineCycle, StrategyRunnerError<S::Error>> {
        let cycle = self.engine.on_trade_update(instrument, update)?;
        self.handle_market_data_cycle_outputs(&cycle)?;
        Ok(cycle)
    }

    pub fn on_market_data_packet(
        &mut self,
        packet: MarketDataPacket,
    ) -> Result<StrategyEngineCycle, StrategyRunnerError<S::Error>> {
        let cycle = self.engine.on_market_data_packet(packet)?;
        self.handle_market_data_cycle_outputs(&cycle)?;
        Ok(cycle)
    }

    pub fn on_market_data_packet_with_start_time(
        &mut self,
        packet: MarketDataPacket,
        start_ns: Timestamp,
    ) -> Result<StrategyEngineCycle, StrategyRunnerError<S::Error>> {
        let cycle = self
            .engine
            .on_market_data_packet_with_start_time(packet, start_ns)?;
        self.handle_market_data_cycle_outputs(&cycle)?;
        Ok(cycle)
    }

    pub fn on_shared_market_data_cycle(
        &mut self,
        timestamp: Timestamp,
        start_ns: Timestamp,
        signal_notifications: &[SignalNotification],
        fair_values: &BTreeMap<SignalId, SignalSnapshot>,
        books: &BTreeMap<InstrumentId, BookEvent>,
    ) -> Result<StrategyEngineCycle, StrategyRunnerError<S::Error>> {
        let cycle = self.engine.on_shared_market_data_cycle(
            timestamp,
            start_ns,
            signal_notifications,
            fair_values,
            books,
        )?;
        self.handle_market_data_cycle_outputs(&cycle)?;
        Ok(cycle)
    }

    pub fn on_time_clock(
        &mut self,
        timestamp: Timestamp,
    ) -> Result<StrategyEngineCycle, StrategyRunnerError<S::Error>> {
        let cycle = self.engine.on_time_clock(timestamp)?;
        self.handle_market_data_cycle_outputs(&cycle)?;
        Ok(cycle)
    }

    pub fn on_manual_control(
        &mut self,
        timestamp: Timestamp,
    ) -> Result<StrategyEngineCycle, StrategyRunnerError<S::Error>> {
        let cycle = self.engine.on_manual_control(timestamp)?;
        self.handle_market_data_cycle_outputs(&cycle)?;
        Ok(cycle)
    }

    pub fn on_time_clock_with_start_time(
        &mut self,
        timestamp: Timestamp,
        start_ns: Timestamp,
    ) -> Result<StrategyEngineCycle, StrategyRunnerError<S::Error>> {
        let cycle = self
            .engine
            .on_time_clock_with_start_time(timestamp, start_ns)?;
        self.handle_market_data_cycle_outputs(&cycle)?;
        Ok(cycle)
    }

    pub fn on_shared_time_clock_cycle(
        &mut self,
        timestamp: Timestamp,
        start_ns: Timestamp,
        signal_notifications: &[SignalNotification],
        fair_values: &BTreeMap<SignalId, SignalSnapshot>,
        books: &BTreeMap<InstrumentId, BookEvent>,
    ) -> Result<StrategyEngineCycle, StrategyRunnerError<S::Error>> {
        let cycle = self.engine.on_shared_time_clock_cycle(
            timestamp,
            start_ns,
            signal_notifications,
            fair_values,
            books,
        )?;
        self.handle_market_data_cycle_outputs(&cycle)?;
        Ok(cycle)
    }

    pub fn on_shared_signal_tail(
        &mut self,
        timestamp: Timestamp,
        start_ns: Timestamp,
        cycle: &mut StrategyEngineCycle,
        signal_notifications: &[SignalNotification],
        trigger_type: ActionTriggerType,
        fair_values: &BTreeMap<SignalId, SignalSnapshot>,
        books: &BTreeMap<InstrumentId, BookEvent>,
    ) -> Result<(), StrategyRunnerError<S::Error>> {
        let prior_order_request_count = cycle.order_requests.len();
        let prior_action_record_count = cycle.action_records.len();
        self.engine.on_shared_signal_tail(
            timestamp,
            start_ns,
            cycle,
            signal_notifications,
            trigger_type,
            fair_values,
            books,
        )?;
        self.send_requests(&cycle.order_requests[prior_order_request_count..])?;
        self.write_action_records(&cycle.action_records[prior_action_record_count..])?;
        Ok(())
    }

    pub fn request_shutdown_cancels(
        &mut self,
        timestamp: Timestamp,
    ) -> Result<StrategyEngineCycle, StrategyRunnerError<S::Error>> {
        let cycle = self.engine.request_shutdown_cancels(timestamp)?;
        self.handle_market_data_cycle_outputs(&cycle)?;
        Ok(cycle)
    }

    pub fn on_order_event(
        &mut self,
        event: OrderEvent,
    ) -> Result<StrategyEngineOrderEventCycle, StrategyRunnerError<S::Error>> {
        let cycle = self.engine.on_order_event(event)?;
        self.handle_order_event_cycle_outputs(&cycle)?;
        Ok(cycle)
    }

    pub fn on_order_event_with_context(
        &mut self,
        event: OrderEvent,
        fair_values: &BTreeMap<SignalId, SignalSnapshot>,
        books: &BTreeMap<InstrumentId, BookEvent>,
    ) -> Result<StrategyEngineOrderEventCycle, StrategyRunnerError<S::Error>> {
        let cycle = self
            .engine
            .on_order_event_with_context(event, fair_values, books)?;
        self.handle_order_event_cycle_outputs(&cycle)?;
        Ok(cycle)
    }

    pub fn poll_venue(
        &mut self,
    ) -> Result<Vec<StrategyEngineOrderEventCycle>, StrategyRunnerError<S::Error>> {
        self.venue.check_health()?;
        let mut cycles = Vec::new();
        for event in self.venue.poll() {
            cycles.push(self.on_order_event(event)?);
        }
        self.venue.check_health()?;
        Ok(cycles)
    }

    pub fn poll_venue_with_context(
        &mut self,
        fair_values: &BTreeMap<SignalId, SignalSnapshot>,
        books: &BTreeMap<InstrumentId, BookEvent>,
    ) -> Result<Vec<StrategyEngineOrderEventCycle>, StrategyRunnerError<S::Error>> {
        self.venue.check_health()?;
        let mut cycles = Vec::new();
        for event in self.venue.poll() {
            cycles.push(self.on_order_event_with_context(event, fair_values, books)?);
        }
        self.venue.check_health()?;
        Ok(cycles)
    }

    fn handle_market_data_cycle_outputs(
        &mut self,
        cycle: &StrategyEngineCycle,
    ) -> Result<(), StrategyRunnerError<S::Error>> {
        self.send_requests(&cycle.order_requests)?;
        self.write_action_records(&cycle.action_records)?;
        Ok(())
    }

    fn handle_order_event_cycle_outputs(
        &mut self,
        cycle: &StrategyEngineOrderEventCycle,
    ) -> Result<(), StrategyRunnerError<S::Error>> {
        if let Some(fill_record) = &cycle.fill_record {
            self.post_trade_sink
                .write_fill(fill_record.clone())
                .map_err(StrategyRunnerError::PostTrade)?;
        }
        if let Some(event) = cycle.response_order_event.as_ref() {
            self.post_trade_sink
                .write_order_response_with_bbo(
                    event,
                    cycle.fill_record.as_ref(),
                    self.engine.prod_strategy_id,
                    cycle.response_bbo,
                )
                .map_err(StrategyRunnerError::PostTrade)?;
        }
        self.send_requests(&cycle.order_requests)?;
        self.write_action_records(&cycle.action_records)?;
        Ok(())
    }

    fn send_requests(
        &mut self,
        requests: &[OrderRequest],
    ) -> Result<(), StrategyRunnerError<S::Error>> {
        for request in requests {
            self.venue.send(request.clone())?;
        }
        Ok(())
    }

    fn write_action_records(
        &mut self,
        records: &[ActionRecord],
    ) -> Result<(), StrategyRunnerError<S::Error>> {
        for record in records {
            self.post_trade_sink
                .write_action(record.clone())
                .map_err(StrategyRunnerError::PostTrade)?;
        }
        Ok(())
    }
}
