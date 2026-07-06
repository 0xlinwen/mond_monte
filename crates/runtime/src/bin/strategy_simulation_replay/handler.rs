#[cfg(feature = "profiling")]
use crate::profile::{SimulationHandlerProfile, profile_start, record_profile_counter};
use crate::records::{
    SimulationResponseRecord, SimulationStateRecord, record_latest_metrics_and_state,
    record_response,
};
use algo_mm_core::Timestamp;
use algo_mm_engine::{ClockTick, EventLoopHandler, MarketDataPacket};
use algo_mm_execution::{OrderEvent, OrderRequest};
use algo_mm_post_trade::InMemoryPostTradeSink;
use algo_mm_simulator::OrderBookExchangeSimulator;
use algo_mm_strategy::{
    StrategyEngineCycle, StrategyEngineOrderEventCycle, StrategyMetrics, StrategyRunner,
};
use anyhow::{Result, anyhow};

pub(crate) struct SimulationReplayHandler {
    pub(crate) runner: StrategyRunner<OrderBookExchangeSimulator, InMemoryPostTradeSink>,
    pub(crate) start_ns: Timestamp,
    pub(crate) submitted_orders: usize,
    pub(crate) cancel_requests: usize,
    pub(crate) cancelled_orders: usize,
    pub(crate) filled_orders: usize,
    pub(crate) packets_in_window: usize,
    pub(crate) last_metrics: Option<StrategyMetrics>,
    pub(crate) responses: Vec<SimulationResponseRecord>,
    pub(crate) state_records: Vec<SimulationStateRecord>,
    #[cfg(feature = "profiling")]
    pub(crate) profile: SimulationHandlerProfile,
}

impl SimulationReplayHandler {
    pub(crate) fn new(
        runner: StrategyRunner<OrderBookExchangeSimulator, InMemoryPostTradeSink>,
        start_ns: Timestamp,
        profile_enabled: bool,
    ) -> Self {
        #[cfg(not(feature = "profiling"))]
        let _ = profile_enabled;
        #[cfg(feature = "profiling")]
        let mut profile = SimulationHandlerProfile::default();
        #[cfg(feature = "profiling")]
        profile.set_enabled(profile_enabled);
        Self {
            runner,
            start_ns,
            submitted_orders: 0,
            cancel_requests: 0,
            cancelled_orders: 0,
            filled_orders: 0,
            packets_in_window: 0,
            last_metrics: None,
            responses: Vec::new(),
            state_records: Vec::new(),
            #[cfg(feature = "profiling")]
            profile,
        }
    }

    fn record_strategy_cycle(&mut self, timestamp: Timestamp, cycle: &StrategyEngineCycle) {
        #[cfg(feature = "profiling")]
        let record_start = profile_start(self.profile.enabled());
        record_latest_metrics_and_state(
            timestamp,
            cycle.metrics,
            &self.runner.engine.strategy.state,
            &mut self.last_metrics,
            &mut self.state_records,
        );
        count_order_requests(
            &cycle.order_requests,
            &mut self.submitted_orders,
            &mut self.cancel_requests,
        );
        #[cfg(feature = "profiling")]
        record_profile_counter(&mut self.profile.record_strategy_cycle, record_start);
    }

    pub(crate) fn poll_venue_and_record(
        &mut self,
        context: &str,
        fallback_timestamp: Timestamp,
    ) -> Result<()> {
        #[cfg(feature = "profiling")]
        let poll_start = profile_start(self.profile.enabled());
        let cycles = self
            .runner
            .poll_venue()
            .map_err(|error| anyhow!("failed to poll simulator {context}: {error:?}"))?;
        #[cfg(feature = "profiling")]
        record_profile_counter(&mut self.profile.venue_poll, poll_start);
        for cycle in cycles {
            self.record_order_event_cycle(&cycle, fallback_timestamp);
        }
        Ok(())
    }

    fn record_order_event_cycle(
        &mut self,
        cycle: &StrategyEngineOrderEventCycle,
        fallback_timestamp: Timestamp,
    ) {
        #[cfg(feature = "profiling")]
        let record_start = profile_start(self.profile.enabled());
        #[cfg(feature = "profiling")]
        {
            self.profile.order_event_cycles += 1;
        }
        count_order_requests(
            &cycle.order_requests,
            &mut self.submitted_orders,
            &mut self.cancel_requests,
        );
        count_order_event(
            cycle.applied_order_event.as_ref(),
            &mut self.cancelled_orders,
            &mut self.filled_orders,
        );
        record_response(
            cycle.applied_order_event.as_ref(),
            cycle.fill_record.as_ref(),
            self.runner.engine.prod_strategy_id,
            &mut self.responses,
        );
        let event_timestamp = cycle
            .applied_order_event
            .as_ref()
            .map(OrderEvent::timestamp)
            .unwrap_or(fallback_timestamp);
        record_latest_metrics_and_state(
            event_timestamp,
            cycle.metrics,
            &self.runner.engine.strategy.state,
            &mut self.last_metrics,
            &mut self.state_records,
        );
        #[cfg(feature = "profiling")]
        record_profile_counter(&mut self.profile.record_order_event_cycle, record_start);
    }
}

impl EventLoopHandler for SimulationReplayHandler {
    type Error = anyhow::Error;

    fn on_clock_tick(&mut self, tick: ClockTick) -> Result<()> {
        if !tick.time_clock {
            return Ok(());
        }
        #[cfg(feature = "profiling")]
        let tick_start = profile_start(self.profile.enabled());
        #[cfg(feature = "profiling")]
        let advance_start = profile_start(self.profile.enabled());
        self.runner.venue.advance_to(tick.timestamp_ns);
        #[cfg(feature = "profiling")]
        record_profile_counter(&mut self.profile.venue_advance, advance_start);
        self.poll_venue_and_record("before time clock", tick.timestamp_ns)?;

        #[cfg(feature = "profiling")]
        let strategy_start = profile_start(self.profile.enabled());
        let cycle = self
            .runner
            .on_time_clock_with_start_time(tick.timestamp_ns, self.start_ns)
            .map_err(|error| anyhow!("failed to process time clock: {error:?}"))?;
        #[cfg(feature = "profiling")]
        record_profile_counter(&mut self.profile.strategy_time_clock, strategy_start);
        self.record_strategy_cycle(tick.timestamp_ns, &cycle);

        #[cfg(feature = "profiling")]
        let advance_start = profile_start(self.profile.enabled());
        self.runner.venue.advance_to(tick.timestamp_ns);
        #[cfg(feature = "profiling")]
        record_profile_counter(&mut self.profile.venue_advance, advance_start);
        self.poll_venue_and_record("after time clock", tick.timestamp_ns)?;
        #[cfg(feature = "profiling")]
        record_profile_counter(&mut self.profile.time_clock_ticks, tick_start);
        Ok(())
    }

    fn on_market_data_packet(&mut self, packet: MarketDataPacket) -> Result<()> {
        #[cfg(feature = "profiling")]
        let packet_start = profile_start(self.profile.enabled());
        let timestamp = packet.timestamp();
        if timestamp >= self.start_ns {
            self.packets_in_window += 1;
        }
        #[cfg(feature = "profiling")]
        let venue_start = profile_start(self.profile.enabled());
        self.runner.venue.on_market_data_packet(&packet);
        #[cfg(feature = "profiling")]
        record_profile_counter(&mut self.profile.venue_on_market_data, venue_start);
        self.poll_venue_and_record("before packet", timestamp)?;

        #[cfg(feature = "profiling")]
        let strategy_start = profile_start(self.profile.enabled());
        let cycle = self
            .runner
            .on_market_data_packet_with_start_time(packet, self.start_ns)
            .map_err(|error| anyhow!("failed to process strategy packet: {error:?}"))?;
        #[cfg(feature = "profiling")]
        record_profile_counter(&mut self.profile.strategy_market_data, strategy_start);
        self.record_strategy_cycle(timestamp, &cycle);

        #[cfg(feature = "profiling")]
        let advance_start = profile_start(self.profile.enabled());
        self.runner.venue.advance_to(timestamp);
        #[cfg(feature = "profiling")]
        record_profile_counter(&mut self.profile.venue_advance, advance_start);
        self.poll_venue_and_record("after packet", timestamp)?;
        #[cfg(feature = "profiling")]
        record_profile_counter(&mut self.profile.market_data_packets, packet_start);
        Ok(())
    }
}

fn count_order_requests(
    requests: &[OrderRequest],
    submitted_orders: &mut usize,
    cancel_requests: &mut usize,
) {
    for request in requests {
        match request {
            OrderRequest::Submit(_) => *submitted_orders += 1,
            OrderRequest::Modify(_) => {}
            OrderRequest::Cancel(_) => *cancel_requests += 1,
        }
    }
}

fn count_order_event(
    event: Option<&OrderEvent>,
    cancelled_orders: &mut usize,
    filled_orders: &mut usize,
) {
    match event {
        Some(OrderEvent::CancelAccepted { .. }) => *cancelled_orders += 1,
        Some(OrderEvent::Filled { .. }) => *filled_orders += 1,
        _ => {}
    }
}
