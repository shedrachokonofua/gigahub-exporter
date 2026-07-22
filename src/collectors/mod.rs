//! Collector trait, context, and shared helpers.

pub mod device_info;
pub mod ethernet;
pub mod gpon;
pub mod hosts;
pub mod optical;
pub mod selfview;
pub mod serde_helpers;

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;

use crate::clock::Clock;
use crate::device::DeviceClient;
use crate::error::ErrorClass;
use crate::outputs::observations::DeliveryHandle;
use crate::outputs::prometheus::SelfMetrics;

/// Context shared by all collectors during a cycle.
pub struct CollectorCtx {
    pub client: Arc<dyn DeviceClient>,
    pub clock: Arc<dyn Clock>,
    pub metrics: Arc<SelfMetrics>,
    pub observations: Option<DeliveryHandle>,
    pub instance: Arc<str>,
}

impl Clone for CollectorCtx {
    fn clone(&self) -> Self {
        Self {
            client: self.client.clone(),
            clock: self.clock.clone(),
            metrics: self.metrics.clone(),
            observations: self.observations.clone(),
            instance: self.instance.clone(),
        }
    }
}

/// A collector that fetches device data on its own schedule.
#[async_trait]
pub trait Collector: Send + Sync + 'static {
    fn name(&self) -> &'static str;
    fn interval(&self) -> Duration;
    fn timeout(&self) -> Duration;
    async fn run_cycle(&self, ctx: &CollectorCtx) -> Result<(), CollectorError>;
}

/// Error from a collector cycle.
#[derive(Debug)]
pub struct CollectorError {
    class: ErrorClass,
    message: String,
}

impl CollectorError {
    pub fn new(class: ErrorClass, message: String) -> Self {
        Self { class, message }
    }

    pub fn from_device(e: crate::device::DeviceError) -> Self {
        Self {
            class: e.class(),
            message: e.to_string(),
        }
    }

    pub fn class(&self) -> ErrorClass {
        self.class
    }
}

impl std::fmt::Display for CollectorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.class.as_str(), self.message)
    }
}

impl std::error::Error for CollectorError {}

/// Construct each enabled collector from configuration, register its Prometheus custom
/// collector to the registry, and return them for scheduling.
pub fn build_collectors(
    config: &crate::config::Config,
    registry: &mut prometheus_client::registry::Registry,
    session_age_timestamp: Arc<arc_swap::ArcSwapOption<chrono::DateTime<chrono::Utc>>>,
    clock: Arc<dyn crate::clock::Clock>,
) -> Vec<Arc<dyn Collector>> {
    let mut collectors: Vec<Arc<dyn Collector>> = Vec::new();
    let mut age_providers: Vec<(
        &'static str,
        Arc<dyn crate::outputs::prometheus::AgeProvider>,
    )> = Vec::new();

    let cols = &config.collectors;

    if cols.device_info.enabled {
        let c = device_info::DeviceInfoCollector::new(
            cols.device_info.interval,
            cols.device_info.timeout,
        );
        registry.register_collector(Box::new(c.clone()));
        age_providers.push(("device_info", c.snapshot.clone()));
        collectors.push(Arc::new(c));
    }

    if cols.optical.enabled {
        let c = optical::OpticalCollector::new(cols.optical.interval, cols.optical.timeout);
        registry.register_collector(Box::new(c.clone()));
        age_providers.push(("optical", c.snapshot.clone()));
        collectors.push(Arc::new(c));
    }

    if cols.gpon.enabled {
        let c = gpon::GponCollector::new(cols.gpon.interval, cols.gpon.timeout);
        registry.register_collector(Box::new(c.clone()));
        age_providers.push(("gpon", c.snapshot.clone()));
        collectors.push(Arc::new(c));
    }

    if cols.ethernet.enabled {
        let c = ethernet::EthernetCollector::new(
            cols.ethernet.interval,
            cols.ethernet.timeout,
            cols.ethernet.handoff_interface.clone(),
        );
        registry.register_collector(Box::new(c.clone()));
        age_providers.push(("ethernet", c.snapshot.clone()));
        collectors.push(Arc::new(c));
    }

    if cols.hosts.enabled {
        let c = hosts::HostsCollector::new(cols.hosts.interval, cols.hosts.timeout);
        registry.register_collector(Box::new(c.clone()));
        age_providers.push(("hosts", c.snapshot.clone()));
        collectors.push(Arc::new(c));
    }

    if cols.selfview.enabled {
        let c = selfview::SelfViewCollector::new(cols.selfview.interval, cols.selfview.timeout);
        registry.register_collector(Box::new(c.clone()));
        age_providers.push(("selfview", c.snapshot.clone()));
        collectors.push(Arc::new(c));
    }

    // Register a single aggregate CacheAgeCollector
    let cache_age_col = crate::outputs::prometheus::CacheAgeCollector::new(
        session_age_timestamp,
        age_providers,
        clock,
    );
    registry.register_collector(Box::new(cache_age_col));

    collectors
}
