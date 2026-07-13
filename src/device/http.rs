//! Reqwest-based device client with session manager and semaphore.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::Semaphore;
use tracing::debug;

use crate::clock::Clock;
use crate::config::Credentials;
use crate::device::DeviceClient;
use crate::device::DeviceError;
use crate::device::session::{SessionManager, SessionMetrics};

/// HTTP device client that owns the authenticated session and enforces
/// concurrency limits via a semaphore.
pub struct HttpDeviceClient {
    session: SessionManager,
    semaphore: Semaphore,
    request_timeout: Duration,
}

impl HttpDeviceClient {
    pub fn new(
        address: &str,
        creds: Credentials,
        metrics: SessionMetrics,
        clock: Arc<dyn Clock>,
        request_timeout: Duration,
        max_concurrent: usize,
    ) -> Result<Self, DeviceError> {
        let client = reqwest::Client::builder()
            .timeout(request_timeout)
            .pool_max_idle_per_host(1)
            .build()
            .map_err(|e| DeviceError::Http(format!("reqwest builder: {e}")))?;

        let session = SessionManager::new(client, address, creds, metrics, clock, request_timeout);

        Ok(Self {
            session,
            semaphore: Semaphore::new(max_concurrent),
            request_timeout,
        })
    }
}

#[async_trait]
impl DeviceClient for HttpDeviceClient {
    async fn get_value(&self, xpath: &'static str) -> Result<Value, DeviceError> {
        // Wrap semaphore acquire + session call in one timeout so saturated
        // callers don't wait forever before the request deadline starts.
        let result = tokio::time::timeout(self.request_timeout, async {
            let _permit = self
                .semaphore
                .acquire()
                .await
                .map_err(|_| DeviceError::Http("semaphore closed".to_string()))?;
            self.session.get_value(xpath).await
        })
        .await
        .map_err(|_| DeviceError::Timeout)?;
        match &result {
            Ok(_) => debug!(xpath, "getValue ok"),
            Err(e) => debug!(xpath, error = ?e, "getValue failed"),
        }

        result
    }
}
