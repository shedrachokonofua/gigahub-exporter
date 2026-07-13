//! Prometheus metrics registry, SelfMetrics, CachedSnapshot, render.

use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::Instant;

use arc_swap::ArcSwapOption;
use prometheus_client::encoding::EncodeLabelSet;
use prometheus_client::encoding::text::encode;
use prometheus_client::metrics::counter::Counter;
use prometheus_client::metrics::family::Family;
use prometheus_client::metrics::gauge::Gauge;
use prometheus_client::metrics::histogram::Histogram;
use prometheus_client::registry::Registry;

use crate::device::session::SessionMetrics;

#[derive(Clone, Hash, PartialEq, Eq, EncodeLabelSet, Debug)]
pub struct BuildInfoLabels {
    pub version: &'static str,
    pub revision: &'static str,
}

#[derive(Clone, Hash, PartialEq, Eq, EncodeLabelSet, Debug)]
pub struct CollectorRunLabels {
    pub collector: &'static str,
    pub result: &'static str,
}

#[derive(Clone, Hash, PartialEq, Eq, EncodeLabelSet, Debug)]
pub struct CollectorLabels {
    pub collector: &'static str,
}

#[derive(Clone, Hash, PartialEq, Eq, EncodeLabelSet, Debug)]
pub struct ErrorClassLabels {
    pub error_class: &'static str,
}

/// All self-observability metrics owned by the exporter.
pub struct SelfMetrics {
    pub build_info: Family<BuildInfoLabels, Gauge>,
    pub up: Gauge,
    pub session_authenticated: Gauge,
    pub session_last_auth_timestamp: Gauge,
    pub session_consecutive_auth_failures: Gauge,
    pub session_age_timestamp: Arc<ArcSwapOption<chrono::DateTime<chrono::Utc>>>,
    pub collector_runs: Family<CollectorRunLabels, Counter>,
    pub collector_duration: Family<CollectorLabels, Histogram>,
    pub collector_last_success: Family<CollectorLabels, Gauge>,
    pub collector_consecutive_failures: Family<CollectorLabels, Gauge>,
    pub collector_timeout: Family<CollectorLabels, Counter>,
    pub request_duration: Histogram,
    pub request_errors: Family<ErrorClassLabels, Counter>,
}

impl SelfMetrics {
    pub fn new(registry: &mut Registry) -> Self {
        let build_info = Family::default();
        registry.register(
            "gigahub_exporter_build_info",
            "Build information",
            build_info.clone(),
        );

        let up = Gauge::default();
        registry.register("gigahub_exporter_up", "Exporter health", up.clone());

        let session_authenticated = Gauge::default();
        registry.register(
            "gigahub_exporter_session_authenticated",
            "Session authentication state",
            session_authenticated.clone(),
        );

        let session_last_auth_timestamp = Gauge::default();
        registry.register(
            "gigahub_exporter_session_last_auth_timestamp_seconds",
            "Last successful auth timestamp",
            session_last_auth_timestamp.clone(),
        );

        let session_consecutive_auth_failures = Gauge::default();
        registry.register(
            "gigahub_exporter_session_consecutive_auth_failures",
            "Consecutive auth failures",
            session_consecutive_auth_failures.clone(),
        );

        let session_age_timestamp = Arc::new(ArcSwapOption::empty());

        let collector_runs = Family::default();
        registry.register(
            "gigahub_exporter_collector_runs",
            "Collector cycle count by result",
            collector_runs.clone(),
        );

        let collector_duration =
            Family::<CollectorLabels, Histogram, fn() -> Histogram>::new_with_constructor(|| {
                Histogram::new([0.5, 1.0, 2.5, 5.0, 10.0, 20.0, 30.0, 60.0, 90.0, 120.0])
            });
        registry.register(
            "gigahub_exporter_collector_duration",
            "Collector cycle duration",
            collector_duration.clone(),
        );

        let collector_last_success = Family::default();
        registry.register(
            "gigahub_exporter_collector_last_success_timestamp_seconds",
            "Last successful collector cycle",
            collector_last_success.clone(),
        );

        let collector_consecutive_failures = Family::default();
        registry.register(
            "gigahub_exporter_collector_consecutive_failures",
            "Consecutive collector failures",
            collector_consecutive_failures.clone(),
        );

        let collector_timeout = Family::default();
        registry.register(
            "gigahub_exporter_collector_timeout",
            "Collector timeout count",
            collector_timeout.clone(),
        );

        let request_duration = Histogram::new([0.5, 1.0, 2.5, 5.0, 7.5, 10.0, 15.0, 20.0, 30.0]);
        registry.register(
            "gigahub_exporter_request_duration",
            "Device request duration",
            request_duration.clone(),
        );

        let request_errors = Family::default();
        registry.register(
            "gigahub_exporter_request_errors",
            "Device request errors by class",
            request_errors.clone(),
        );

        Self {
            build_info,
            up,
            session_authenticated,
            session_last_auth_timestamp,
            session_consecutive_auth_failures,
            session_age_timestamp,
            collector_runs,
            collector_duration,
            collector_last_success,
            collector_consecutive_failures,
            collector_timeout,
            request_duration,
            request_errors,
        }
    }

    /// Create SessionMetrics handles wired into these SelfMetrics.
    pub fn session_metrics(&self) -> SessionMetrics {
        SessionMetrics {
            authenticated: self.session_authenticated.clone(),
            last_auth_timestamp: self.session_last_auth_timestamp.clone(),
            consecutive_auth_failures: self.session_consecutive_auth_failures.clone(),
            auth_timestamp: self.session_age_timestamp.clone(),
        }
    }
}

/// A cached snapshot with a timestamp, served lock-free via ArcSwap.
pub struct CachedSnapshot<T> {
    inner: ArcSwapOption<(Instant, T)>,
}

impl<T> CachedSnapshot<T> {
    pub fn new() -> Self {
        Self {
            inner: ArcSwapOption::empty(),
        }
    }

    pub fn store(&self, value: T) {
        self.inner.store(Some(Arc::new((Instant::now(), value))));
    }

    pub fn load_full(&self) -> Option<Arc<(Instant, T)>> {
        self.inner.load_full()
    }

    pub fn age(&self) -> Option<std::time::Duration> {
        self.inner
            .load_full()
            .map(|snap| Instant::now().duration_since(snap.0))
    }
}

impl<T> Default for CachedSnapshot<T> {
    fn default() -> Self {
        Self::new()
    }
}

/// Render the registry into a Prometheus text-format string.
pub fn render(registry: &Registry, size_hint: &AtomicUsize) -> String {
    let mut buf = String::new();
    let _ = encode(&mut buf, registry);
    size_hint.store(buf.len(), std::sync::atomic::Ordering::Relaxed);
    buf
}

pub const CONTENT_TYPE: &str = "application/openmetrics-text; version=1.0.0; charset=utf-8";
