//! Prometheus metrics registry, SelfMetrics, CachedSnapshot, render.

use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::Instant;

use arc_swap::ArcSwapOption;
use prometheus_client::encoding::DescriptorEncoder;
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

#[derive(Clone, Hash, PartialEq, Eq, EncodeLabelSet, Debug)]
pub struct ObservationLabels {
    pub collector: &'static str,
    pub kind: &'static str,
    pub result: &'static str,
}

#[derive(Clone, Hash, PartialEq, Eq, EncodeLabelSet, Debug)]
pub struct ObservationWriteLabels {
    pub kind: &'static str,
    pub result: &'static str,
}

#[derive(Clone, Hash, PartialEq, Eq, EncodeLabelSet, Debug)]
pub struct RotationLabels {
    pub result: &'static str,
}

/// All self-observability metrics owned by the exporter.
#[derive(Clone)]
pub struct SelfMetrics {
    pub build_info: Family<BuildInfoLabels, Gauge>,
    pub up: Gauge,
    pub session_authenticated: Gauge,
    pub session_last_auth_timestamp: Gauge,
    pub session_consecutive_auth_failures: Gauge,
    pub session_age_timestamp: Arc<ArcSwapOption<jiff::Timestamp>>,
    pub collector_runs: Family<CollectorRunLabels, Counter>,
    pub collector_duration: Family<CollectorLabels, Histogram>,
    pub collector_last_success: Family<CollectorLabels, Gauge>,
    pub collector_consecutive_failures: Family<CollectorLabels, Gauge>,
    pub collector_timeout: Family<CollectorLabels, Counter>,
    pub request_duration: Histogram,
    pub request_errors: Family<ErrorClassLabels, Counter>,
    pub observations: Family<ObservationLabels, Counter>,
    pub observation_file_bytes: Gauge,
    pub observation_records_written: Family<ObservationWriteLabels, Counter>,
    pub observation_last_write: Gauge,
    pub observation_rotations: Family<RotationLabels, Counter>,
    pub observation_sealed_files: Gauge,
    pub observation_sealed_bytes: Gauge,
    pub observation_oldest_sealed_age: Gauge,
    pub observation_emergency_deletions: Counter,
    pub observation_data_loss_records: Counter,
    pub observation_staging_quarantined: Counter,
    pub observation_write_failures: Counter,
    pub observation_last_seal: Gauge,
    pub observation_staging_files: Gauge,
}

impl SelfMetrics {
    pub fn new(registry: &mut Registry) -> Self {
        let build_info: Family<BuildInfoLabels, Gauge> = Family::default();
        build_info
            .get_or_create(&BuildInfoLabels {
                version: env!("GIGAHUB_EXPORTER_BUILD_VERSION"),
                revision: env!("GIGAHUB_EXPORTER_GIT_REV"),
            })
            .set(1);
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

        let observations = Family::default();
        registry.register(
            "gigahub_exporter_observations",
            "Observation records by collector, kind, and result",
            observations.clone(),
        );

        let observation_file_bytes = Gauge::default();
        registry.register(
            "gigahub_exporter_observation_file_bytes",
            "Byte size of the most recently sealed observation file",
            observation_file_bytes.clone(),
        );

        let observation_records_written = Family::default();
        registry.register(
            "gigahub_exporter_observation_records_written",
            "Observation records written by kind and result",
            observation_records_written.clone(),
        );

        let observation_last_write = Gauge::default();
        registry.register(
            "gigahub_exporter_observation_last_write_timestamp_seconds",
            "Epoch timestamp of the last observation record write",
            observation_last_write.clone(),
        );

        let observation_rotations = Family::default();
        registry.register(
            "gigahub_exporter_observation_rotations",
            "Observation file sealing operations by result",
            observation_rotations.clone(),
        );

        let observation_sealed_files = Gauge::default();
        registry.register(
            "gigahub_exporter_observation_sealed_files",
            "Sealed observation files awaiting collection",
            observation_sealed_files.clone(),
        );

        let observation_sealed_bytes = Gauge::default();
        registry.register(
            "gigahub_exporter_observation_sealed_bytes",
            "Bytes in sealed observation files awaiting collection",
            observation_sealed_bytes.clone(),
        );

        let observation_oldest_sealed_age = Gauge::default();
        registry.register(
            "gigahub_exporter_observation_oldest_sealed_age_seconds",
            "Age of the oldest sealed observation file",
            observation_oldest_sealed_age.clone(),
        );

        let observation_emergency_deletions = Counter::default();
        registry.register(
            "gigahub_exporter_observation_emergency_deletions",
            "Emergency observation file deletions",
            observation_emergency_deletions.clone(),
        );

        let observation_data_loss_records = Counter::default();
        registry.register(
            "gigahub_exporter_observation_data_loss_records",
            "Observation records lost to emergency deletion",
            observation_data_loss_records.clone(),
        );

        let observation_staging_quarantined = Counter::default();
        registry.register(
            "gigahub_exporter_observation_staging_quarantined",
            "Leftover staging files quarantined on startup",
            observation_staging_quarantined.clone(),
        );

        let observation_write_failures = Counter::default();
        registry.register(
            "gigahub_exporter_observation_write_failures",
            "Observation write failures",
            observation_write_failures.clone(),
        );

        let observation_last_seal = Gauge::default();
        registry.register(
            "gigahub_exporter_observation_last_seal_timestamp_seconds",
            "Epoch timestamp of the last sealed observation file",
            observation_last_seal.clone(),
        );

        let observation_staging_files = Gauge::default();
        registry.register(
            "gigahub_exporter_observation_staging_files",
            "Active observation staging files",
            observation_staging_files.clone(),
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
            observations,
            observation_file_bytes,
            observation_records_written,
            observation_last_write,
            observation_rotations,
            observation_sealed_files,
            observation_sealed_bytes,
            observation_oldest_sealed_age,
            observation_emergency_deletions,
            observation_data_loss_records,
            observation_staging_quarantined,
            observation_write_failures,
            observation_last_seal,
            observation_staging_files,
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

/// Trait to erase type T of CachedSnapshot<T> for measuring cache ages generically.
pub trait AgeProvider: Send + Sync {
    fn age(&self, now: Instant) -> Option<std::time::Duration>;
}

/// A cached snapshot with a timestamp, served lock-free via ArcSwap.
pub struct CachedSnapshot<T> {
    inner: ArcSwapOption<(Instant, T)>,
}

impl<T: Send + Sync + 'static> AgeProvider for CachedSnapshot<T> {
    fn age(&self, now: Instant) -> Option<std::time::Duration> {
        self.age_at(now)
    }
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

    pub fn store_at(&self, instant: Instant, value: T) {
        self.inner.store(Some(Arc::new((instant, value))));
    }

    pub fn load_full(&self) -> Option<Arc<(Instant, T)>> {
        self.inner.load_full()
    }

    pub fn age(&self) -> Option<std::time::Duration> {
        self.age_at(Instant::now())
    }

    pub fn age_at(&self, now: Instant) -> Option<std::time::Duration> {
        self.inner
            .load_full()
            .map(|snap| now.duration_since(snap.0))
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

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
pub struct CacheAgeLabels {
    pub collector: &'static str,
}

pub struct CacheAgeCollector {
    session_age_timestamp: Arc<ArcSwapOption<jiff::Timestamp>>,
    collectors: Vec<(&'static str, Arc<dyn AgeProvider>)>,
    clock: Arc<dyn crate::clock::Clock>,
}

impl CacheAgeCollector {
    pub fn new(
        session_age_timestamp: Arc<ArcSwapOption<jiff::Timestamp>>,
        collectors: Vec<(&'static str, Arc<dyn AgeProvider>)>,
        clock: Arc<dyn crate::clock::Clock>,
    ) -> Self {
        Self {
            session_age_timestamp,
            collectors,
            clock,
        }
    }
}

impl std::fmt::Debug for CacheAgeCollector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CacheAgeCollector")
            .field("collectors", &self.collectors.len())
            .finish()
    }
}

impl prometheus_client::collector::Collector for CacheAgeCollector {
    fn encode(&self, mut encoder: DescriptorEncoder<'_>) -> Result<(), std::fmt::Error> {
        if let Some(auth_time) = self.session_age_timestamp.load_full() {
            let elapsed = self.clock.now().duration_since(*auth_time).as_secs();
            if elapsed >= 0 {
                let mut metric = encoder.encode_descriptor(
                    "gigahub_exporter_session_age_seconds",
                    "Time in seconds since session was authenticated",
                    None,
                    prometheus_client::metrics::MetricType::Gauge,
                )?;
                metric.encode_gauge(&(elapsed as f64))?;
            }
        }

        if !self.collectors.is_empty() {
            let mut metric = encoder.encode_descriptor(
                "gigahub_exporter_collector_cache_age_seconds",
                "Time in seconds since collector cache was successfully updated",
                None,
                prometheus_client::metrics::MetricType::Gauge,
            )?;
            let mono = self.clock.monotonic();
            for (name, provider) in &self.collectors {
                if let Some(age) = provider.age(mono) {
                    let labels = CacheAgeLabels { collector: name };
                    let mut family = metric.encode_family(&labels)?;
                    family.encode_gauge(&age.as_secs_f64())?;
                }
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::clock::{Clock, FakeClock};
    use std::time::Duration;

    #[test]
    fn cache_age_and_session_age_render_with_injected_clock() {
        let clock = Arc::new(FakeClock::new());
        let snap: Arc<CachedSnapshot<u32>> = Arc::new(CachedSnapshot::new());
        let session_age = Arc::new(ArcSwapOption::empty());

        // Empty cache + no session => neither sample appears.
        let mut registry = Registry::default();
        registry.register_collector(Box::new(CacheAgeCollector::new(
            session_age.clone(),
            vec![("device_info", snap.clone())],
            clock.clone() as Arc<dyn Clock>,
        )));
        let mut encoded = String::new();
        encode(&mut encoded, &registry).unwrap();
        assert!(!encoded.contains("gigahub_exporter_collector_cache_age_seconds{"));
        assert!(!encoded.contains("gigahub_exporter_session_age_seconds "));

        // Authenticate and cache a snapshot, then advance 10s.
        session_age.store(Some(Arc::new(clock.now())));
        snap.store_at(clock.monotonic(), 7);
        clock.advance(Duration::from_secs(10));

        let mut registry = Registry::default();
        registry.register_collector(Box::new(CacheAgeCollector::new(
            session_age,
            vec![("device_info", snap)],
            clock as Arc<dyn Clock>,
        )));
        let mut encoded = String::new();
        encode(&mut encoded, &registry).unwrap();
        assert!(encoded.contains("gigahub_exporter_session_age_seconds 10.0"));
        assert!(encoded.contains(
            "gigahub_exporter_collector_cache_age_seconds{collector=\"device_info\"} 10.0"
        ));
    }
}
