//! Host presence collector.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use prometheus_client::collector::Collector as PrometheusCollector;
use prometheus_client::encoding::{DescriptorEncoder, EncodeLabelSet};
use prometheus_client::metrics::MetricType;
use serde::Deserialize;

use crate::collectors::{Collector as CollectorTrait, CollectorCtx, CollectorError};
use crate::error::ErrorClass;
use crate::outputs::prometheus::CachedSnapshot;

/// XPath containing the gateway's host table.
pub const XPATH: &str = "Device/Hosts";

/// A host as reported by the gateway.
///
/// Identity fields are retained in the snapshot for a future observation
/// pipeline, but none of them are used as Prometheus labels. Unknown fields in
/// a device response are ignored by serde so firmware can add host attributes
/// without breaking collection.
#[derive(Clone, Debug, Deserialize)]
pub struct Host {
    /// Device-reported host name.
    #[serde(rename = "HostName")]
    pub hostname: String,
    /// Device-reported IPv4/IPv6 address.
    #[serde(rename = "IPAddress")]
    pub ip: String,
    /// Device-reported physical (MAC) address.
    #[serde(rename = "PhysAddress")]
    pub mac: String,
    /// Raw address source (for example, `DHCP` or `STATIC`).
    #[serde(rename = "AddressSource")]
    pub address_source: String,
    /// Whether the gateway currently considers the host active.
    #[serde(rename = "Active")]
    pub active: bool,
    /// Remaining lease time, in the units reported by the gateway.
    #[serde(rename = "LeaseTimeRemaining")]
    pub lease_time_remaining: i64,
    /// Raw interface type (for example, `Ethernet` or `802.11`).
    #[serde(rename = "InterfaceType")]
    pub interface_type: String,
    /// Device-reported layer-3 interface identifier.
    #[serde(rename = "Layer3Interface")]
    pub layer3_interface: String,
}

/// Cached host snapshot and its collection schedule.
#[derive(Clone)]
pub struct HostsCollector {
    interval: Duration,
    timeout: Duration,
    /// Last successful host snapshot, served lock-free to Prometheus scrapes.
    pub snapshot: Arc<CachedSnapshot<Vec<Host>>>,
}

impl fmt::Debug for HostsCollector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostsCollector")
            .field("interval", &self.interval)
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

impl HostsCollector {
    /// Create a hosts collector with an empty (absent) snapshot.
    pub fn new(interval: Duration, timeout: Duration) -> Self {
        Self {
            interval,
            timeout,
            snapshot: Arc::new(CachedSnapshot::new()),
        }
    }

    /// Return the lock-free snapshot cell used by this collector.
    pub fn snapshot(&self) -> Arc<CachedSnapshot<Vec<Host>>> {
        self.snapshot.clone()
    }

    /// One-shot fetch + parse for the `check` preflight. Does not store a
    /// snapshot and does not touch collector-cycle metrics.
    pub async fn probe(&self, ctx: &CollectorCtx) -> Result<(), CollectorError> {
        let value = ctx
            .client
            .get_value(XPATH)
            .await
            .map_err(CollectorError::from_device)?;
        parse_hosts(value).map(|_| ())
    }
}

/// Wire shape for `Device/Hosts`: the host table lives under a `Hosts` key
/// alongside device metadata (`MaxHosts`, sweep state) that this collector
/// ignores.
#[derive(Debug, Deserialize)]
struct HostsResponse {
    #[serde(rename = "Hosts", default)]
    hosts: Vec<Host>,
}

/// Parse the `Device/Hosts` value subtree into the host list.
fn parse_hosts(value: serde_json::Value) -> Result<Vec<Host>, CollectorError> {
    serde_json::from_value::<HostsResponse>(value)
        .map(|response| response.hosts)
        .map_err(|error| CollectorError::new(ErrorClass::Parse, format!("{XPATH}: {error}")))
}

#[async_trait]
impl CollectorTrait for HostsCollector {
    fn name(&self) -> &'static str {
        "hosts"
    }

    fn interval(&self) -> Duration {
        self.interval
    }

    fn timeout(&self) -> Duration {
        self.timeout
    }

    async fn run_cycle(&self, ctx: &CollectorCtx) -> Result<(), CollectorError> {
        let value = ctx
            .client
            .get_value(XPATH)
            .await
            .map_err(CollectorError::from_device)?;
        let hosts = parse_hosts(value)?;
        // A successful empty list is meaningful: it replaces a prior list and
        // consequently renders all host gauges as zero.
        self.snapshot.store_at(ctx.clock.monotonic(), hosts);
        Ok(())
    }
}

#[derive(Clone, Debug, EncodeLabelSet)]
struct SourceLabels {
    source: &'static str,
}

#[derive(Clone, Debug, EncodeLabelSet)]
struct InterfaceTypeLabels {
    interface_type: &'static str,
}

fn source_index(raw: &str) -> usize {
    if raw.eq_ignore_ascii_case("DHCP") {
        0
    } else if raw.eq_ignore_ascii_case("STATIC") {
        1
    } else {
        2
    }
}

fn interface_type_index(raw: &str) -> usize {
    if raw.eq_ignore_ascii_case("Ethernet") {
        0
    } else if raw.eq_ignore_ascii_case("802.11") || raw.eq_ignore_ascii_case("WiFi") {
        1
    } else {
        2
    }
}

impl PrometheusCollector for HostsCollector {
    fn encode(&self, mut encoder: DescriptorEncoder<'_>) -> Result<(), std::fmt::Error> {
        let Some(snapshot) = self.snapshot.load_full() else {
            // Domain metrics are absent until the first successful cycle.
            return Ok(());
        };
        let hosts = &snapshot.1;

        let total = hosts.len() as i64;
        let active = hosts.iter().filter(|host| host.active).count() as i64;
        let mut source_counts = [0_i64; 3];
        let mut interface_type_counts = [0_i64; 3];
        for host in hosts {
            source_counts[source_index(&host.address_source)] += 1;
            interface_type_counts[interface_type_index(&host.interface_type)] += 1;
        }

        let mut total_metric = encoder.encode_descriptor(
            "gigahub_hosts_total",
            "Number of hosts reported by the gateway",
            None,
            MetricType::Gauge,
        )?;
        total_metric.encode_gauge(&total)?;

        let mut active_metric = encoder.encode_descriptor(
            "gigahub_hosts_active",
            "Number of active hosts reported by the gateway",
            None,
            MetricType::Gauge,
        )?;
        active_metric.encode_gauge(&active)?;

        let mut source_metric = encoder.encode_descriptor(
            "gigahub_hosts_by_source",
            "Number of hosts by address source",
            None,
            MetricType::Gauge,
        )?;
        for (source, count) in [
            ("dhcp", source_counts[0]),
            ("static", source_counts[1]),
            ("other", source_counts[2]),
        ] {
            let labels = SourceLabels { source };
            let mut metric = source_metric.encode_family(&labels)?;
            metric.encode_gauge(&count)?;
        }

        let mut interface_metric = encoder.encode_descriptor(
            "gigahub_hosts_by_interface_type",
            "Number of hosts by interface type",
            None,
            MetricType::Gauge,
        )?;
        for (interface_type, count) in [
            ("ethernet", interface_type_counts[0]),
            ("wifi", interface_type_counts[1]),
            ("other", interface_type_counts[2]),
        ] {
            let labels = InterfaceTypeLabels { interface_type };
            let mut metric = interface_metric.encode_family(&labels)?;
            metric.encode_gauge(&count)?;
        }

        Ok(())
    }
}
