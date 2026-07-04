use crate::OrderStatus;
use algo_mm_core::ClientOrderId;
use std::fmt;

#[derive(Clone, Debug, PartialEq)]
pub enum OrderManagerError {
    InvalidOrder {
        field: &'static str,
        message: String,
    },
    UnknownOrder(ClientOrderId),
    InvalidTransition {
        client_order_id: ClientOrderId,
        status: OrderStatus,
        event: &'static str,
    },
}

impl fmt::Display for OrderManagerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidOrder { field, message } => {
                write!(f, "invalid order field {field}: {message}")
            }
            Self::UnknownOrder(client_order_id) => {
                write!(f, "unknown order {client_order_id}")
            }
            Self::InvalidTransition {
                client_order_id,
                status,
                event,
            } => {
                write!(
                    f,
                    "cannot apply {event} to order {client_order_id} in status {status:?}"
                )
            }
        }
    }
}

impl std::error::Error for OrderManagerError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecutionError {
    message: String,
}

impl ExecutionError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for ExecutionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.message.fmt(f)
    }
}

impl std::error::Error for ExecutionError {}
