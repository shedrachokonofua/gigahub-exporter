//! Device client trait, HTTP implementation, and session management.

pub mod fixtures;
pub mod http;
pub mod protocol;
pub mod session;

use async_trait::async_trait;
use serde_json::Value;

use crate::error::ErrorClass;

/// A single getValue read. Returns the JSON subtree under the reply callback's
/// `parameters.value` — collectors deserialize it into typed structs.
#[async_trait]
pub trait DeviceClient: Send + Sync + 'static {
    async fn get_value(&self, xpath: &'static str) -> Result<Value, DeviceError>;

    /// Whether the runtime's device gate should perform its raw TCP reachability
    /// probe against the configured address before authenticating. The HTTP
    /// client wants it; the fixture client (which has no real socket) does not.
    fn requires_tcp_probe(&self) -> bool {
        true
    }
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum DeviceError {
    #[error("device request timed out")]
    Timeout,
    #[error("http error: {0}")]
    Http(String),
    #[error("authentication failed")]
    Auth,
    #[error("session expired")]
    Session,
    #[error("parse error: {0}")]
    Parse(&'static str),
}

impl DeviceError {
    #[must_use]
    pub fn class(&self) -> ErrorClass {
        match self {
            DeviceError::Timeout => ErrorClass::Timeout,
            DeviceError::Http(_) => ErrorClass::Http,
            DeviceError::Auth => ErrorClass::Auth,
            DeviceError::Session => ErrorClass::Session,
            DeviceError::Parse(_) => ErrorClass::Parse,
        }
    }
}
