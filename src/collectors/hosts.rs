//! Host presence collector.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use async_trait::async_trait;
use prometheus_client::collector::Collector as PrometheusCollector;
use prometheus_client::encoding::{DescriptorEncoder, EncodeLabelSet};
use prometheus_client::metrics::MetricType;
use serde::Deserialize;
use tracing::warn;

use crate::collectors::{Collector as CollectorTrait, CollectorCtx, CollectorError};
use crate::domain::identity::derive_observation_id;
use crate::domain::observation::ObservationRecord;
use crate::domain::snapshot::{SnapshotMeta, SnapshotStatus};
use crate::error::ErrorClass;
use crate::outputs::prometheus::CachedSnapshot;

/// XPath containing the gateway's host table.
pub const XPATH: &str = "Device/Hosts";

/// A host as reported by the gateway.
///
/// Identity fields are emitted through the structured observation pipeline and
/// never used as Prometheus labels. Unknown fields in a device response are
/// ignored so firmware additions do not break collection.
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
        if let Some(observations) = &ctx.observations {
            let observed_at = ctx.clock.now();
            let snapshot_id = crate::domain::snapshot::new_snapshot_id(observed_at);
            let meta = SnapshotMeta {
                snapshot_id,
                collector: "hosts",
                source_type: "gigahub_host",
                source_instance: ctx.instance.clone(),
                started_at: observed_at,
                submitted: Arc::new(AtomicBool::new(false)),
                status: SnapshotStatus::Complete,
                error_class: None,
            };
            let records = hosts
                .iter()
                .enumerate()
                .map(|(index, host)| host_observation(&meta, host, index))
                .collect();
            if let Err(error) = observations
                .write_snapshot(meta, records, ctx.clock.now())
                .await
            {
                warn!(collector = "hosts", %error, "failed to write host observations");
            }
        }
        // A successful empty list is meaningful: it replaces a prior list and
        // consequently renders all host gauges as zero. Observation delivery
        // is additive and never blocks metric freshness.
        self.snapshot.store_at(ctx.clock.monotonic(), hosts);
        Ok(())
    }
}

fn host_observation(meta: &SnapshotMeta, host: &Host, index: usize) -> ObservationRecord {
    let mac = host.mac.trim().to_ascii_lowercase();
    let ip = host.ip.trim();
    let hostname = host.hostname.trim();
    let interface_type = interface_type_name(&host.interface_type);
    let identity_key = if !mac.is_empty() {
        mac.as_str()
    } else if !ip.is_empty() {
        ip
    } else {
        "unknown"
    };
    let content_key = format!(
        "{index}|{ip}|{hostname}|{}|{}|{}|{}|{}",
        host.active,
        host.lease_time_remaining,
        host.address_source,
        host.interface_type,
        host.layer3_interface
    );
    let mut attributes = serde_json::Map::new();
    attributes.insert(
        "address_source".to_string(),
        serde_json::json!(host.address_source),
    );
    attributes.insert(
        "lease_time_remaining".to_string(),
        serde_json::json!(host.lease_time_remaining),
    );
    attributes.insert(
        "interface_type".to_string(),
        serde_json::json!(interface_type),
    );
    attributes.insert(
        "interface_type_raw".to_string(),
        serde_json::json!(host.interface_type),
    );
    attributes.insert(
        "layer3_interface".to_string(),
        serde_json::json!(host.layer3_interface),
    );
    ObservationRecord {
        timestamp: meta.started_at,
        schema_version: 1,
        observation_id: derive_observation_id(
            &meta.source_instance,
            meta.source_type,
            "host_presence",
            &meta.snapshot_id.to_string(),
            identity_key,
            &content_key,
        ),
        snapshot_id: meta.snapshot_id.to_string(),
        source_instance: meta.source_instance.clone(),
        source_type: "gigahub_host",
        kind: "host_presence",
        event: None,
        ip_address: (!ip.is_empty()).then(|| ip.to_string()),
        mac_address: (!mac.is_empty()).then_some(mac),
        hostname: (!hostname.is_empty()).then(|| hostname.to_string()),
        interface: Some(interface_type.to_string()),
        network_segment: Some("gigahub".to_string()),
        pool: None,
        state: Some(if host.active { "active" } else { "inactive" }.to_string()),
        valid_from: meta.started_at,
        valid_until: None,
        confidence: "authoritative".to_string(),
        attributes,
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

fn interface_type_name(raw: &str) -> &'static str {
    match interface_type_index(raw) {
        0 => "ethernet",
        1 => "wifi",
        _ => "other",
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
        let mut active_interface_type_counts = [0_i64; 3];
        for host in hosts {
            source_counts[source_index(&host.address_source)] += 1;
            interface_type_counts[interface_type_index(&host.interface_type)] += 1;
            if host.active {
                active_interface_type_counts[interface_type_index(&host.interface_type)] += 1;
            }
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

        let mut active_interface_metric = encoder.encode_descriptor(
            "gigahub_hosts_active_by_interface_type",
            "Number of active hosts by interface type",
            None,
            MetricType::Gauge,
        )?;
        for (interface_type, count) in [
            ("ethernet", active_interface_type_counts[0]),
            ("wifi", active_interface_type_counts[1]),
            ("other", active_interface_type_counts[2]),
        ] {
            let labels = InterfaceTypeLabels { interface_type };
            let mut metric = active_interface_metric.encode_family(&labels)?;
            metric.encode_gauge(&count)?;
        }

        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn host_observation_preserves_identity_and_wifi_state() {
        let observed_at = chrono::DateTime::parse_from_rfc3339("2026-07-21T12:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let meta = SnapshotMeta {
            snapshot_id: crate::domain::snapshot::new_snapshot_id(observed_at),
            collector: "hosts",
            source_type: "gigahub_host",
            source_instance: Arc::from("gigahub"),
            started_at: observed_at,
            submitted: Arc::new(AtomicBool::new(false)),
            status: SnapshotStatus::Complete,
            error_class: None,
        };
        let host = Host {
            hostname: "iPhone".to_string(),
            ip: "192.168.2.50".to_string(),
            mac: "AA:BB:CC:DD:EE:FF".to_string(),
            address_source: "DHCP".to_string(),
            active: true,
            lease_time_remaining: 3600,
            interface_type: "802.11".to_string(),
            layer3_interface: "Device/IP/Interfaces/Interface[IP_BR_WIFI]".to_string(),
        };

        let record = host_observation(&meta, &host, 0);

        assert_eq!(record.source_type, "gigahub_host");
        assert_eq!(record.kind, "host_presence");
        assert_eq!(record.mac_address.as_deref(), Some("aa:bb:cc:dd:ee:ff"));
        assert_eq!(record.ip_address.as_deref(), Some("192.168.2.50"));
        assert_eq!(record.hostname.as_deref(), Some("iPhone"));
        assert_eq!(record.interface.as_deref(), Some("wifi"));
        assert_eq!(record.state.as_deref(), Some("active"));
        assert_eq!(record.attributes["lease_time_remaining"], 3600);
    }
}
