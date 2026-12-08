//! Reqwest-based device client with session manager and semaphore.

use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::Semaphore;
use tracing::debug;

use crate::clock::Clock;
use crate::config::Credentials;
use crate::device::DeviceClient;
use crate::device::DeviceError;
use crate::device::session::{SessionManager, SessionMetrics};
use crate::outputs::prometheus::{ErrorClassLabels, SelfMetrics};

/// HTTP device client that owns the authenticated session and enforces
/// concurrency limits via a semaphore.
pub struct HttpDeviceClient {
    session: SessionManager,
    semaphore: Semaphore,
    request_timeout: Duration,
    metrics: Arc<SelfMetrics>,
}

impl HttpDeviceClient {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        scheme: &str,
        address: &str,
        tls_accept_invalid_certs: bool,
        creds: Credentials,
        session_metrics: SessionMetrics,
        metrics: Arc<SelfMetrics>,
        clock: Arc<dyn Clock>,
        request_timeout: Duration,
        max_concurrent: usize,
    ) -> Result<Self, DeviceError> {
        let mut builder = reqwest::Client::builder()
            .timeout(request_timeout)
            .pool_max_idle_per_host(1)
            .tls_certs_only([]);
        if tls_accept_invalid_certs {
            // The GigaHub's self-signed cert (CN=self-signedkey) can never
            // pass verification; config validation guarantees this flag is
            // only set together with scheme = "https" (REQ 3.8).
            builder = builder.tls_danger_accept_invalid_certs(true);
        }
        let client = builder
            .build()
            .map_err(|e| DeviceError::Http(format!("reqwest builder: {e}")))?;

        let session = SessionManager::new(
            client,
            scheme,
            address,
            creds,
            session_metrics,
            clock,
            request_timeout,
        );

        Ok(Self {
            session,
            semaphore: Semaphore::new(max_concurrent),
            request_timeout,
            metrics,
        })
    }

    /// Performs one login round-trip against the device without issuing a
    /// `getValue`. Used by the `check` preflight so authentication is verified
    /// as its own step, distinct from the per-collector XPath reads.
    pub async fn authenticate(&self) -> Result<(), DeviceError> {
        match tokio::time::timeout(self.request_timeout, async {
            let _permit = self
                .semaphore
                .acquire()
                .await
                .map_err(|_| DeviceError::Http("semaphore closed".to_string()))?;
            self.session.ensure_session().await
        })
        .await
        {
            Ok(result) => result,
            Err(_) => Err(DeviceError::Timeout),
        }
    }
}

#[async_trait]
impl DeviceClient for HttpDeviceClient {
    async fn get_value(&self, xpath: &'static str) -> Result<Value, DeviceError> {
        let started = Instant::now();

        // Wrap semaphore acquire + session call in one timeout so saturated
        // callers don't wait forever before the request deadline starts.
        let result = match tokio::time::timeout(self.request_timeout, async {
            let _permit = self
                .semaphore
                .acquire()
                .await
                .map_err(|_| DeviceError::Http("semaphore closed".to_string()))?;
            self.session.get_value(xpath).await
        })
        .await
        {
            Ok(result) => result,
            Err(_) => Err(DeviceError::Timeout),
        };
        let elapsed = started.elapsed();
        self.metrics.request_duration.observe(elapsed.as_secs_f64());

        match &result {
            Ok(_) => {
                self.metrics.up.set(1);
                debug!(xpath, "getValue ok");
            }
            Err(error) => {
                self.metrics.up.set(0);
                self.metrics
                    .request_errors
                    .get_or_create(&ErrorClassLabels {
                        error_class: error.class().as_str(),
                    })
                    .inc();
                debug!(xpath, error = ?error, "getValue failed");
            }
        }

        result
    }
}
