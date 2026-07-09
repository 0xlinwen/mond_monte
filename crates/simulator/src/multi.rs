use crate::{
    OrderBookExchangeSimulator, OrderBookExchangeSimulatorConfig, SimulatedFillLogRecord,
    SimulatedOrderLogRecord,
};
use algo_mm_core::{InstrumentId, Timestamp};
use algo_mm_engine::MarketDataPacket;
use algo_mm_execution::{
    CancelOrderRequest, ExecutionError, ExecutionVenue, ModifyOrderRequest, OrderEvent,
    SubmitOrderRequest,
};
use std::collections::BTreeMap;

pub struct MultiInstrumentOrderBookExchangeSimulator {
    simulators: BTreeMap<InstrumentId, OrderBookExchangeSimulator>,
}

impl MultiInstrumentOrderBookExchangeSimulator {
    pub fn new(
        configs: impl IntoIterator<Item = (InstrumentId, OrderBookExchangeSimulatorConfig)>,
    ) -> Result<Self, ExecutionError> {
        let mut simulators = BTreeMap::new();
        for (instrument, config) in configs {
            if simulators
                .insert(
                    instrument.clone(),
                    OrderBookExchangeSimulator::new(instrument.clone(), config),
                )
                .is_some()
            {
                return Err(ExecutionError::new(format!(
                    "duplicate simulator instrument {instrument}"
                )));
            }
        }
        if simulators.is_empty() {
            return Err(ExecutionError::new(
                "multi-instrument simulator requires at least one instrument",
            ));
        }
        Ok(Self { simulators })
    }

    pub fn advance_to(&mut self, timestamp: Timestamp) {
        for simulator in self.simulators.values_mut() {
            simulator.advance_to(timestamp);
        }
    }

    pub fn on_market_data_packet(&mut self, packet: &MarketDataPacket) {
        for update in packet.updates() {
            for simulator in self.simulators.values_mut() {
                simulator.on_market_data_update(update);
            }
        }
    }

    pub fn order_log(&self) -> Vec<&SimulatedOrderLogRecord> {
        self.simulators
            .values()
            .flat_map(OrderBookExchangeSimulator::order_log)
            .collect()
    }

    pub fn fill_log(&self) -> Vec<&SimulatedFillLogRecord> {
        self.simulators
            .values()
            .flat_map(OrderBookExchangeSimulator::fill_log)
            .collect()
    }

    fn simulator_for_mut(
        &mut self,
        instrument: &InstrumentId,
    ) -> Result<&mut OrderBookExchangeSimulator, ExecutionError> {
        self.simulators.get_mut(instrument).ok_or_else(|| {
            ExecutionError::new(format!(
                "no simulator configured for instrument {instrument}"
            ))
        })
    }
}

impl ExecutionVenue for MultiInstrumentOrderBookExchangeSimulator {
    fn submit(&mut self, request: SubmitOrderRequest) -> Result<(), ExecutionError> {
        self.simulator_for_mut(&request.instrument)?.submit(request)
    }

    fn modify(&mut self, request: ModifyOrderRequest) -> Result<(), ExecutionError> {
        self.simulator_for_mut(&request.instrument)?.modify(request)
    }

    fn cancel(&mut self, request: CancelOrderRequest) -> Result<(), ExecutionError> {
        self.simulator_for_mut(&request.instrument)?.cancel(request)
    }

    fn poll(&mut self) -> Vec<OrderEvent> {
        let mut events = self
            .simulators
            .values_mut()
            .flat_map(|simulator| simulator.poll())
            .collect::<Vec<_>>();
        events.sort_by_key(OrderEvent::timestamp);
        events
    }
}
