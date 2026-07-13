//! Authenticated session manager with re-auth and backoff.

use std::sync::Arc;
use std::time::Duration;

use arc_swap::ArcSwapOption;
use chrono::{DateTime, Utc};
use fastrand;
use parking_lot::Mutex;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::Client;
use serde_json::Value;
use tokio::sync::Mutex as AsyncMutex;
use tracing::{error, info, warn};

use crate::clock::Clock;
use crate::config::Credentials;
use crate::device::DeviceError;
use crate::device::protocol::{self, LoginReply};

/// Shared metrics handles for the session manager to update.
#[derive(Clone)]
pub struct SessionMetrics {
    pub authenticated: Arc<prometheus_client::metrics::gauge::Gauge>,
    pub last_auth_timestamp: Arc<prometheus_client::metrics::gauge::Gauge>,
    pub consecutive_auth_failures: Arc<prometheus_client::metrics::gauge::Gauge>,
    pub auth_timestamp: Arc<ArcSwapOption<DateTime<Utc>>>,
}

struct SessionState {
    session_id: i64,
    credential_hash: String,
    request_id: u64,
    generation: u64,
}

struct Inner {
    state: Option<SessionState>,
    consecutive_auth_failures: u32,
    next_auth_allowed: std::time::Instant,
    generation: u64,
}

pub struct SessionManager {
    inner: Mutex<Inner>,
    /// Single-flight lock: only one caller performs login at a time.
    login_lock: AsyncMutex<()>,
    client: Client,
    base_url: String,
    creds: Credentials,
    metrics: SessionMetrics,
    clock: Arc<dyn Clock>,
    request_timeout: Duration,
}

impl SessionManager {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        client: Client,
        address: &str,
        creds: Credentials,
        metrics: SessionMetrics,
        clock: Arc<dyn Clock>,
        request_timeout: Duration,
    ) -> Self {
        let base_url = format!("http://{address}{}", protocol::ENDPOINT_PATH);
        Self {
            inner: Mutex::new(Inner {
                state: None,
                consecutive_auth_failures: 0,
                next_auth_allowed: std::time::Instant::now(),
                generation: 0,
            }),
            login_lock: AsyncMutex::new(()),
            client,
            base_url,
            creds,
            metrics,
            clock,
            request_timeout,
        }
    }

    /// Ensure an authenticated session exists. On first call performs logIn.
    /// Concurrent callers await the same login via the single-flight lock.
    pub async fn ensure_session(&self) -> Result<(), DeviceError> {
        // Fast path: session exists
        {
            let inner = self.inner.lock();
            if inner.state.is_some() {
                return Ok(());
            }
        }

        // Single-flight: acquire login lock so concurrent callers wait
        let _guard = self.login_lock.lock().await;

        // Re-check after acquiring the lock — another caller may have logged in
        {
            let inner = self.inner.lock();
            if inner.state.is_some() {
                return Ok(());
            }
            // Check backoff
            if inner.consecutive_auth_failures > 0
                && std::time::Instant::now() < inner.next_auth_allowed
            {
                return Err(DeviceError::Auth);
            }
        }

        self.do_login().await
    }

    async fn do_login(&self) -> Result<(), DeviceError> {
        let cnonce: u32 = fastrand::u32(..);
        let pw_hash = protocol::password_hash(self.creds.password());
        let cred_hash = protocol::credential_hash(&self.creds.username, "", &pw_hash);
        let ak = protocol::auth_key(&cred_hash, 0, &cnonce.to_string());

        let body = protocol::build_login(&self.creds.username, cnonce, &ak);
        let encoded = format!("req={}", utf8_percent_encode(&body, NON_ALPHANUMERIC));

        let login_result: Result<LoginReply, DeviceError> = async {
            let body_bytes = tokio::time::timeout(self.request_timeout, async {
                let resp = self
                    .client
                    .post(&self.base_url)
                    .header(
                        "Content-Type",
                        "application/x-www-form-urlencoded; charset=UTF-8",
                    )
                    .body(encoded)
                    .send()
                    .await
                    .map_err(|e| {
                        if e.is_timeout() {
                            DeviceError::Timeout
                        } else {
                            DeviceError::Http(format!("{e}"))
                        }
                    })?;
                if !resp.status().is_success() {
                    return Err(DeviceError::Http(format!("status {}", resp.status())));
                }
                resp.bytes()
                    .await
                    .map_err(|e| DeviceError::Http(format!("read body: {e}")))
            })
            .await
            .map_err(|_| DeviceError::Timeout)??;
            protocol::parse_login_reply(&body_bytes)
        }
        .await;

        match login_result {
            Ok(reply) => {
                let real_cred_hash =
                    protocol::credential_hash(&self.creds.username, &reply.server_nonce, &pw_hash);
                let now = self.clock.now();
                let mut inner = self.inner.lock();
                inner.generation += 1;
                inner.state = Some(SessionState {
                    session_id: reply.session_id,
                    credential_hash: real_cred_hash,
                    request_id: 1,
                    generation: inner.generation,
                });
                inner.consecutive_auth_failures = 0;
                inner.next_auth_allowed = std::time::Instant::now();

                self.metrics.authenticated.set(1);
                self.metrics.last_auth_timestamp.set(now.timestamp());
                self.metrics.consecutive_auth_failures.set(0);
                self.metrics.auth_timestamp.store(Some(Arc::new(now)));

                info!(event = "auth_ok", "session authenticated");
                Ok(())
            }
            Err(e) => {
                self.record_auth_failure();
                Err(e)
            }
        }
    }

    /// Record a failed login attempt: increment failure count, compute backoff,
    /// update metrics.
    fn record_auth_failure(&self) {
        let mut inner = self.inner.lock();
        inner.consecutive_auth_failures += 1;
        let n = inner.consecutive_auth_failures;
        // Capped exponential: 1s, 2s, 4s, ... capped 60s, ±20% jitter
        let base = (1u64 << (n - 1).min(6)).min(60);
        let jitter = (base as f64 * 0.2 * (fastrand::f64() - 0.5)) as i64;
        let delay = Duration::from_secs((base as i64 + jitter).max(1) as u64);
        inner.next_auth_allowed = std::time::Instant::now() + delay;

        self.metrics.authenticated.set(0);
        self.metrics.consecutive_auth_failures.set(n as i64);

        error!(
            event = "auth_failure",
            consecutive_failures = n,
            "authentication failed"
        );
    }

    /// Perform a getValue call with transparent re-auth on session errors.
    /// If re-auth also fails, returns Session (not Auth) per the spec.
    pub async fn get_value(&self, xpath: &'static str) -> Result<Value, DeviceError> {
        self.ensure_session().await?;

        let (result, session_gen) = self.do_get_value(xpath).await;

        if matches!(result, Err(DeviceError::Session)) {
            // Only clear state if this generation is still current
            let was_cleared = {
                let mut inner = self.inner.lock();
                if inner
                    .state
                    .as_ref()
                    .is_some_and(|s| s.generation == session_gen)
                {
                    inner.state = None;
                    true
                } else {
                    false
                }
            };

            if was_cleared {
                self.metrics.authenticated.set(0);
                warn!(event = "session_expired", "re-authenticating");
            }

            // Always re-authenticate via ensure_session (uses single-flight lock).
            // If another caller already re-authenticated, this reuses their session.
            // If login is in progress, this waits for it.
            if self.ensure_session().await.is_err() {
                return Err(DeviceError::Session);
            }

            // Retry the getValue once; all retry errors → Session
            return match self.do_get_value(xpath).await {
                (Ok(v), _) => Ok(v),
                (Err(_), _) => Err(DeviceError::Session),
            };
        }

        result
    }

    async fn do_get_value(&self, xpath: &'static str) -> (Result<Value, DeviceError>, u64) {
        let (session_id, cred_hash, request_id, generation) = {
            let mut inner = self.inner.lock();
            let Some(state) = inner.state.as_mut() else {
                return (Err(DeviceError::Session), inner.generation);
            };
            let rid = state.request_id;
            state.request_id = rid + 1;
            (
                state.session_id,
                state.credential_hash.clone(),
                rid,
                state.generation,
            )
        };

        let cnonce: u32 = fastrand::u32(..);
        let ak = protocol::auth_key(&cred_hash, request_id, &cnonce.to_string());
        let body = protocol::build_get_value(session_id, request_id, xpath, cnonce, &ak);
        let encoded = format!("req={}", utf8_percent_encode(&body, NON_ALPHANUMERIC));

        let body_bytes = tokio::time::timeout(self.request_timeout, async {
            let resp = self
                .client
                .post(&self.base_url)
                .header(
                    "Content-Type",
                    "application/x-www-form-urlencoded; charset=UTF-8",
                )
                .body(encoded)
                .send()
                .await
                .map_err(|e| {
                    if e.is_timeout() {
                        DeviceError::Timeout
                    } else {
                        DeviceError::Http(format!("{e}"))
                    }
                })?;
            if !resp.status().is_success() {
                return Err(DeviceError::Http(format!("status {}", resp.status())));
            }
            resp.bytes()
                .await
                .map_err(|e| DeviceError::Http(format!("read body: {e}")))
        })
        .await;

        match body_bytes {
            Ok(Ok(bytes)) => match protocol::parse_get_value_reply(&bytes) {
                Ok(v) => (Ok(v), generation),
                Err(e) => (Err(e), generation),
            },
            Ok(Err(e)) => (Err(e), generation),
            Err(_) => (Err(DeviceError::Timeout), generation),
        }
    }
}
