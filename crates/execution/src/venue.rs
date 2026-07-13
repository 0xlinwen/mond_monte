use crate::{
    CancelOrderRequest, ExecutionError, GenericCancel, GenericModify, GenericOrder,
    ModifyOrderRequest, OrderEvent, OrderRequest, SubmitOrderRequest,
};
use algo_mm_core::Timestamp;
use std::collections::VecDeque;

pub trait ExecutionVenue {
    fn submit(&mut self, request: SubmitOrderRequest) -> Result<(), ExecutionError>;
    fn modify(&mut self, request: ModifyOrderRequest) -> Result<(), ExecutionError>;
    fn cancel(&mut self, request: CancelOrderRequest) -> Result<(), ExecutionError>;
    fn poll(&mut self) -> Vec<OrderEvent>;
    fn check_health(&mut self) -> Result<(), ExecutionError> {
        Ok(())
    }

    fn send(&mut self, request: OrderRequest) -> Result<(), ExecutionError> {
        match request {
            OrderRequest::Submit(request) => self.submit(request),
            OrderRequest::Modify(request) => self.modify(request),
            OrderRequest::Cancel(request) => self.cancel(request),
        }
    }
}

pub trait Gateway {
    type ExchangeOrder;
    type ExchangeModify;
    type ExchangeCancel;

    fn submit_order(
        &mut self,
        timestamp: Timestamp,
        order: GenericOrder,
    ) -> Result<Self::ExchangeOrder, ExecutionError>;
    fn modify_order(
        &mut self,
        timestamp: Timestamp,
        modify: GenericModify,
    ) -> Result<Self::ExchangeModify, ExecutionError>;
    fn cancel_order(
        &mut self,
        timestamp: Timestamp,
        cancel: GenericCancel,
    ) -> Result<Self::ExchangeCancel, ExecutionError>;
    fn poll_order_events(&mut self) -> Vec<OrderEvent>;
}

#[derive(Default)]
pub struct RecordingExecutionVenue {
    requests: Vec<OrderRequest>,
    events: VecDeque<OrderEvent>,
}

impl RecordingExecutionVenue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn requests(&self) -> &[OrderRequest] {
        &self.requests
    }

    pub fn push_event(&mut self, event: OrderEvent) {
        self.events.push_back(event);
    }
}

impl ExecutionVenue for RecordingExecutionVenue {
    fn submit(&mut self, request: SubmitOrderRequest) -> Result<(), ExecutionError> {
        self.requests.push(OrderRequest::Submit(request));
        Ok(())
    }

    fn cancel(&mut self, request: CancelOrderRequest) -> Result<(), ExecutionError> {
        self.requests.push(OrderRequest::Cancel(request));
        Ok(())
    }

    fn modify(&mut self, request: ModifyOrderRequest) -> Result<(), ExecutionError> {
        self.requests.push(OrderRequest::Modify(request));
        Ok(())
    }

    fn poll(&mut self) -> Vec<OrderEvent> {
        self.events.drain(..).collect()
    }
}
