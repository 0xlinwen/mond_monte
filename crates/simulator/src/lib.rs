#![doc = include_str!("../README.md")]

mod config;
mod csv;
mod orders;
mod records;
mod simulator;
mod util;

pub use config::OrderBookExchangeSimulatorConfig;
pub use orders::{
    SimulatedCancelRequest, SimulatedExchangeOrder, SimulatedModifyRequest, SimulatedOrder,
};
pub use records::{SimulatedFillLogRecord, SimulatedOrderLogRecord};
pub use simulator::OrderBookExchangeSimulator;

#[cfg(test)]
mod tests;
