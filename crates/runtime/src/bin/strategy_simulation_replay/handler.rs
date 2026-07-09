#[cfg(feature = "profiling")]
use crate::profile::{SimulationHandlerProfile, profile_start, record_profile_counter};
use crate::records::{
    SimulationResponseRecord, SimulationStateRecord, record_latest_metrics_and_state,
    record_response,
};
use algo_mm_core::{BookEvent, InstrumentId, SignalId, Timestamp};
use algo_mm_engine::{
    ClockTick, EventLoopHandler, MarketDataEngine, MarketDataEngineCycle, MarketDataPacket,
};
use algo_mm_execution::{OrderEvent, OrderRequest};
use algo_mm_post_trade::{ActionTriggerType, InMemoryPostTradeSink};
use algo_mm_simulator::MultiInstrumentOrderBookExchangeSimulator;
use algo_mm_strategy::{
    StrategyEngineCycle, StrategyEngineOrderEventCycle, StrategyMetrics, StrategyRunner,
};
use algo_mm_valuation::{SignalNotification, SignalSnapshot};
use anyhow::{Result, anyhow};
use std::collections::BTreeMap;

pub(crate) struct SimulationReplayHandler {
    pub(crate) runner:
        StrategyRunner<MultiInstrumentOrderBookExchangeSimulator, InMemoryPostTradeSink>,
    pub(crate) start_ns: Timestamp,
    pub(crate) submitted_orders: usize,
    pub(crate) cancel_requests: usize,
    pub(crate) cancelled_orders: usize,
    pub(crate) filled_orders: usize,
    pub(crate) packets_in_window: usize,
    pub(crate) last_metrics: Option<StrategyMetrics>,
    pub(crate) last_pnl_valuations: Option<BTreeMap<InstrumentId, f64>>,
    pub(crate) responses: Vec<SimulationResponseRecord>,
    pub(crate) state_records: Vec<SimulationStateRecord>,
    #[cfg(feature = "profiling")]
    pub(crate) profile: SimulationHandlerProfile,
}

impl SimulationReplayHandler {
    pub(crate) fn new(
        runner: StrategyRunner<MultiInstrumentOrderBookExchangeSimulator, InMemoryPostTradeSink>,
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
            last_pnl_valuations: None,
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
        self.record_latest_pnl_valuations_from_engine();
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
        self.record_latest_pnl_valuations_from_engine();
        #[cfg(feature = "profiling")]
        record_profile_counter(&mut self.profile.record_order_event_cycle, record_start);
    }

    fn record_latest_pnl_valuations_from_engine(&mut self) {
        if let Some(valuations) = self.runner.engine.pnl_valuation_values() {
            self.last_pnl_valuations = Some(valuations);
        }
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

pub(crate) struct SimulationStrategyCase {
    pub(crate) name: String,
    pub(crate) runner:
        StrategyRunner<MultiInstrumentOrderBookExchangeSimulator, InMemoryPostTradeSink>,
    pub(crate) submitted_orders: usize,
    pub(crate) cancel_requests: usize,
    pub(crate) cancelled_orders: usize,
    pub(crate) filled_orders: usize,
    pub(crate) last_metrics: Option<StrategyMetrics>,
    pub(crate) last_pnl_valuations: Option<BTreeMap<InstrumentId, f64>>,
    pub(crate) responses: Vec<SimulationResponseRecord>,
    pub(crate) state_records: Vec<SimulationStateRecord>,
}

impl SimulationStrategyCase {
    pub(crate) fn new(
        name: String,
        runner: StrategyRunner<MultiInstrumentOrderBookExchangeSimulator, InMemoryPostTradeSink>,
    ) -> Self {
        Self {
            name,
            runner,
            submitted_orders: 0,
            cancel_requests: 0,
            cancelled_orders: 0,
            filled_orders: 0,
            last_metrics: None,
            last_pnl_valuations: None,
            responses: Vec::new(),
            state_records: Vec::new(),
        }
    }

    fn record_strategy_cycle(
        &mut self,
        timestamp: Timestamp,
        cycle: &StrategyEngineCycle,
        fair_values: &BTreeMap<SignalId, SignalSnapshot>,
    ) {
        record_latest_metrics_and_state(
            timestamp,
            cycle.metrics,
            &self.runner.engine.strategy.state,
            &mut self.last_metrics,
            &mut self.state_records,
        );
        self.record_latest_pnl_valuations_from(fair_values);
        count_order_requests(
            &cycle.order_requests,
            &mut self.submitted_orders,
            &mut self.cancel_requests,
        );
    }

    pub(crate) fn poll_venue_and_record_with_context(
        &mut self,
        context: &str,
        fallback_timestamp: Timestamp,
        fair_values: &BTreeMap<SignalId, SignalSnapshot>,
        books: &BTreeMap<InstrumentId, BookEvent>,
    ) -> Result<()> {
        let cycles = self
            .runner
            .poll_venue_with_context(fair_values, books)
            .map_err(|error| {
                anyhow!(
                    "failed to poll simulator {context} for strategy case {}: {error:?}",
                    self.name
                )
            })?;
        for cycle in cycles {
            self.record_order_event_cycle(&cycle, fallback_timestamp, fair_values);
        }
        Ok(())
    }

    fn record_order_event_cycle(
        &mut self,
        cycle: &StrategyEngineOrderEventCycle,
        fallback_timestamp: Timestamp,
        fair_values: &BTreeMap<SignalId, SignalSnapshot>,
    ) {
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
        self.record_latest_pnl_valuations_from(fair_values);
    }

    fn record_latest_pnl_valuations_from(
        &mut self,
        fair_values: &BTreeMap<SignalId, SignalSnapshot>,
    ) {
        if let Some(valuations) = self.runner.engine.pnl_valuation_values_from(fair_values) {
            self.last_pnl_valuations = Some(valuations);
        }
    }
}

pub(crate) struct MultiSimulationReplayHandler {
    pub(crate) market_data: MarketDataEngine,
    pub(crate) cases: Vec<SimulationStrategyCase>,
    pub(crate) start_ns: Timestamp,
    pub(crate) packets_in_window: usize,
    #[cfg(feature = "profiling")]
    pub(crate) profile: SimulationHandlerProfile,
}

impl MultiSimulationReplayHandler {
    pub(crate) fn new(
        market_data: MarketDataEngine,
        cases: Vec<SimulationStrategyCase>,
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
            market_data,
            cases,
            start_ns,
            packets_in_window: 0,
            #[cfg(feature = "profiling")]
            profile,
        }
    }

    fn snapshots(&self) -> BTreeMap<SignalId, SignalSnapshot> {
        self.market_data.signal_snapshots()
    }

    fn books(&self) -> BTreeMap<InstrumentId, BookEvent> {
        self.market_data.aggregate_books()
    }

    fn poll_all_venues(
        &mut self,
        context: &str,
        fallback_timestamp: Timestamp,
        fair_values: &BTreeMap<SignalId, SignalSnapshot>,
        books: &BTreeMap<InstrumentId, BookEvent>,
    ) -> Result<()> {
        for case in &mut self.cases {
            case.poll_venue_and_record_with_context(
                context,
                fallback_timestamp,
                fair_values,
                books,
            )?;
        }
        Ok(())
    }
}

impl EventLoopHandler for MultiSimulationReplayHandler {
    type Error = anyhow::Error;

    fn on_clock_tick(&mut self, tick: ClockTick) -> Result<()> {
        if !tick.time_clock {
            return Ok(());
        }

        let pre_fair_values = self.snapshots();
        let pre_books = self.books();
        for case in &mut self.cases {
            case.runner.venue.advance_to(tick.timestamp_ns);
        }
        self.poll_all_venues(
            "before time clock",
            tick.timestamp_ns,
            &pre_fair_values,
            &pre_books,
        )?;

        let signal_notifications = self.market_data.on_time_clock(tick.timestamp_ns);
        let fair_values = self.snapshots();
        let books = self.books();
        let mut cycles = Vec::with_capacity(self.cases.len());
        for case in &mut self.cases {
            let cycle = case
                .runner
                .on_shared_time_clock_cycle(
                    tick.timestamp_ns,
                    self.start_ns,
                    signal_notifications.clone(),
                    &fair_values,
                    &books,
                )
                .map_err(|error| {
                    anyhow!(
                        "failed to process time clock for strategy case {}: {error:?}",
                        case.name
                    )
                })?;
            cycles.push(cycle);
        }

        let tail_notifications = self.market_data.on_before_end_of_packet();
        let tail_fair_values = self.snapshots();
        let tail_books = self.books();
        for (case, cycle) in self.cases.iter_mut().zip(cycles.iter_mut()) {
            case.runner
                .on_shared_signal_tail(
                    tick.timestamp_ns,
                    self.start_ns,
                    cycle,
                    tail_notifications.clone(),
                    ActionTriggerType::TimeClock,
                    &tail_fair_values,
                    &tail_books,
                )
                .map_err(|error| {
                    anyhow!(
                        "failed to process time clock tail for strategy case {}: {error:?}",
                        case.name
                    )
                })?;
            case.record_strategy_cycle(tick.timestamp_ns, cycle, &tail_fair_values);
        }

        self.market_data.on_time_clock_cleanup();
        self.market_data.on_after_packet();
        let post_fair_values = self.snapshots();
        let post_books = self.books();
        for case in &mut self.cases {
            case.runner.venue.advance_to(tick.timestamp_ns);
        }
        self.poll_all_venues(
            "after time clock",
            tick.timestamp_ns,
            &post_fair_values,
            &post_books,
        )?;
        Ok(())
    }

    fn on_market_data_packet(&mut self, packet: MarketDataPacket) -> Result<()> {
        let timestamp = packet.timestamp();
        if timestamp >= self.start_ns {
            self.packets_in_window += 1;
        }

        let pre_fair_values = self.snapshots();
        let pre_books = self.books();
        for case in &mut self.cases {
            case.runner.venue.on_market_data_packet(&packet);
        }
        self.poll_all_venues("before packet", timestamp, &pre_fair_values, &pre_books)?;

        let signal_notifications = flatten_signal_notifications(self.market_data.on_packet(packet));
        let fair_values = self.snapshots();
        let books = self.books();
        let mut cycles = Vec::with_capacity(self.cases.len());
        for case in &mut self.cases {
            let cycle = case
                .runner
                .on_shared_market_data_cycle(
                    timestamp,
                    self.start_ns,
                    signal_notifications.clone(),
                    &fair_values,
                    &books,
                )
                .map_err(|error| {
                    anyhow!(
                        "failed to process strategy packet for strategy case {}: {error:?}",
                        case.name
                    )
                })?;
            cycles.push(cycle);
        }

        let tail_notifications = self.market_data.on_before_end_of_packet();
        let tail_fair_values = self.snapshots();
        let tail_books = self.books();
        for (case, cycle) in self.cases.iter_mut().zip(cycles.iter_mut()) {
            case.runner
                .on_shared_signal_tail(
                    timestamp,
                    self.start_ns,
                    cycle,
                    tail_notifications.clone(),
                    ActionTriggerType::EndOfPacket,
                    &tail_fair_values,
                    &tail_books,
                )
                .map_err(|error| {
                    anyhow!(
                        "failed to process packet tail for strategy case {}: {error:?}",
                        case.name
                    )
                })?;
            case.record_strategy_cycle(timestamp, cycle, &tail_fair_values);
        }

        self.market_data.on_after_packet();
        let post_fair_values = self.snapshots();
        let post_books = self.books();
        for case in &mut self.cases {
            case.runner.venue.advance_to(timestamp);
        }
        self.poll_all_venues("after packet", timestamp, &post_fair_values, &post_books)?;
        Ok(())
    }
}

fn flatten_signal_notifications(cycles: Vec<MarketDataEngineCycle>) -> Vec<SignalNotification> {
    let mut notifications = Vec::new();
    for cycle in cycles {
        notifications.extend(cycle.signal_notifications().iter().cloned());
    }
    notifications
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
