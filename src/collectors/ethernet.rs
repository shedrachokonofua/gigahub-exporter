//! Ethernet interface collector.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use prometheus_client::collector::Collector as PrometheusCollector;
use prometheus_client::encoding::{DescriptorEncoder, EncodeLabelSet, EncodeMetric};
use prometheus_client::metrics::MetricType;
use prometheus_client::metrics::counter::ConstCounter;
use prometheus_client::metrics::gauge::ConstGauge;
use serde::Deserialize;

use crate::collectors::serde_helpers::u64_flex;
use crate::collectors::{Collector as CollectorTrait, CollectorCtx, CollectorError};
use crate::error::ErrorClass;
use crate::outputs::prometheus::CachedSnapshot;

const XPATH: &str = "Device/Ethernet";
const STATUS_STATES: [&str; 4] = ["up", "down", "dormant", "other"];
const DUPLEX_STATES: [&str; 4] = ["full", "half", "auto", "other"];
const CABLE_STATES: [&str; 2] = ["ok", "other"];
const DIRECTIONS: [&str; 2] = ["sent", "received"];

/// A parsed Ethernet subtree.
#[derive(Clone, Debug)]
pub struct EthernetSnapshot {
    /// Device Ethernet interfaces in the order reported by the gateway.
    pub interfaces: Vec<EthernetInterface>,
}

/// A single Ethernet interface.
#[derive(Clone, Debug)]
pub struct EthernetInterface {
    /// Device-reported interface name.
    pub name: String,
    /// Device-reported administrative/operational status.
    pub status: String,
    /// Whether the interface is enabled.
    pub enabled: bool,
    /// Current bit rate in Mbps, as reported by the device.
    pub bit_rate_mbps: i64,
    /// Device-reported duplex mode.
    pub duplex: String,
    /// Device-reported cable status.
    pub cable_status: String,
    /// Interface MAC address retained for future observations, never a label.
    pub mac: String,
    /// Device-reported interface role retained for future observations.
    pub role: String,
    /// Optional interface statistics.
    pub stats: Option<EthernetStats>,
}

/// Counters reported for an Ethernet interface.
#[derive(Clone, Debug)]
pub struct EthernetStats {
    pub bytes_sent: u64,
    pub bytes_received: u64,
    pub packets_sent: u64,
    pub packets_received: u64,
    pub errors_sent: u64,
    pub errors_received: u64,
    pub discards_sent: u64,
    pub discards_received: u64,
}

#[derive(Debug, Deserialize)]
struct EthernetResponse {
    #[serde(rename = "Interfaces")]
    interfaces: Vec<EthernetInterfaceResponse>,
}

#[derive(Debug, Deserialize)]
struct EthernetInterfaceResponse {
    #[serde(rename = "Name")]
    name: String,
    #[serde(rename = "Alias", default)]
    alias: String,
    #[serde(rename = "IfcName", default)]
    ifc_name: String,
    #[serde(rename = "Status")]
    status: String,
    #[serde(rename = "Enable")]
    enabled: bool,
    #[serde(rename = "CurrentBitRate")]
    bit_rate_mbps: i64,
    #[serde(rename = "DuplexMode")]
    duplex: String,
    #[serde(rename = "Diagnostics")]
    diagnostics: EthernetDiagnostics,
    #[serde(rename = "MACAddress")]
    mac: String,
    #[serde(rename = "Role")]
    role: String,
    #[serde(rename = "Stats")]
    stats: Option<EthernetStatsResponse>,
}

#[derive(Debug, Deserialize)]
struct EthernetDiagnostics {
    #[serde(rename = "CableStatus")]
    cable_status: String,
}

#[derive(Debug, Deserialize)]
struct EthernetStatsResponse {
    #[serde(rename = "BytesSent", deserialize_with = "u64_flex")]
    bytes_sent: u64,
    #[serde(rename = "BytesReceived", deserialize_with = "u64_flex")]
    bytes_received: u64,
    #[serde(rename = "PacketsSent", deserialize_with = "u64_flex")]
    packets_sent: u64,
    #[serde(rename = "PacketsReceived", deserialize_with = "u64_flex")]
    packets_received: u64,
    #[serde(rename = "ErrorsSent", deserialize_with = "u64_flex")]
    errors_sent: u64,
    #[serde(rename = "ErrorsReceived", deserialize_with = "u64_flex")]
    errors_received: u64,
    #[serde(rename = "DiscardPacketsSent", deserialize_with = "u64_flex")]
    discards_sent: u64,
    #[serde(rename = "DiscardPacketsReceived", deserialize_with = "u64_flex")]
    discards_received: u64,
}

impl From<EthernetResponse> for EthernetSnapshot {
    fn from(response: EthernetResponse) -> Self {
        Self {
            interfaces: response
                .interfaces
                .into_iter()
                .map(EthernetInterface::from)
                .collect(),
        }
    }
}

impl From<EthernetInterfaceResponse> for EthernetInterface {
    fn from(response: EthernetInterfaceResponse) -> Self {
        Self {
            // Prefer the Unix-style IfcName (eth0..eth4) as the stable interface
            // identifier and label; fall back to Alias (PHYn), then the full
            // XPath Name. The configured handoff_interface matches this value.
            name: if !response.ifc_name.is_empty() {
                response.ifc_name
            } else if !response.alias.is_empty() {
                response.alias
            } else {
                response.name
            },
            status: response.status,
            enabled: response.enabled,
            bit_rate_mbps: response.bit_rate_mbps,
            duplex: response.duplex,
            cable_status: response.diagnostics.cable_status,
            mac: response.mac,
            role: response.role,
            stats: response.stats.map(EthernetStats::from),
        }
    }
}

impl From<EthernetStatsResponse> for EthernetStats {
    fn from(response: EthernetStatsResponse) -> Self {
        Self {
            bytes_sent: response.bytes_sent,
            bytes_received: response.bytes_received,
            packets_sent: response.packets_sent,
            packets_received: response.packets_received,
            errors_sent: response.errors_sent,
            errors_received: response.errors_received,
            discards_sent: response.discards_sent,
            discards_received: response.discards_received,
        }
    }
}

/// Ethernet collector and lock-free last-known-good snapshot.
pub struct EthernetCollector {
    interval: Duration,
    timeout: Duration,
    handoff_interface: String,
    pub snapshot: Arc<CachedSnapshot<EthernetSnapshot>>,
    handoff_warning_emitted: Arc<AtomicBool>,
}

impl Clone for EthernetCollector {
    fn clone(&self) -> Self {
        Self {
            interval: self.interval,
            timeout: self.timeout,
            handoff_interface: self.handoff_interface.clone(),
            snapshot: Arc::clone(&self.snapshot),
            handoff_warning_emitted: Arc::clone(&self.handoff_warning_emitted),
        }
    }
}

impl fmt::Debug for EthernetCollector {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EthernetCollector")
            .field("interval", &self.interval)
            .field("timeout", &self.timeout)
            .field("handoff_interface", &self.handoff_interface)
            .finish_non_exhaustive()
    }
}

impl EthernetCollector {
    /// Construct an Ethernet collector.
    pub fn new(interval: Duration, timeout: Duration, handoff_interface: String) -> Self {
        Self {
            interval,
            timeout,
            handoff_interface,
            snapshot: Arc::new(CachedSnapshot::new()),
            handoff_warning_emitted: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Access the cached snapshot for tests and other in-process consumers.
    pub fn snapshot(&self) -> &CachedSnapshot<EthernetSnapshot> {
        &self.snapshot
    }

    /// One-shot fetch + parse for the `check` preflight. Validates the response
    /// shape without storing a snapshot, emitting warnings, or touching
    /// collector-cycle metrics.
    pub async fn probe(&self, ctx: &CollectorCtx) -> Result<(), CollectorError> {
        let value = ctx
            .client
            .get_value(XPATH)
            .await
            .map_err(CollectorError::from_device)?;
        let response: EthernetResponse = serde_json::from_value(value).map_err(|_| {
            CollectorError::new(
                ErrorClass::Parse,
                format!("{XPATH}: malformed response shape"),
            )
        })?;
        if response.interfaces.is_empty() {
            return Err(CollectorError::new(
                ErrorClass::Parse,
                format!("{XPATH}: Interfaces must not be empty"),
            ));
        }
        Ok(())
    }
}

#[async_trait]
impl CollectorTrait for EthernetCollector {
    fn name(&self) -> &'static str {
        "ethernet"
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
        let response: EthernetResponse = serde_json::from_value(value).map_err(|_| {
            CollectorError::new(
                ErrorClass::Parse,
                format!("{XPATH}: malformed response shape"),
            )
        })?;

        if response.interfaces.is_empty() {
            return Err(CollectorError::new(
                ErrorClass::Parse,
                format!("{XPATH}: Interfaces must not be empty"),
            ));
        }

        let snapshot = EthernetSnapshot::from(response);
        if !snapshot
            .interfaces
            .iter()
            .any(|interface| interface.name == self.handoff_interface)
            && !self.handoff_warning_emitted.swap(true, Ordering::AcqRel)
        {
            tracing::warn!(
                collector = "ethernet",
                handoff_interface = %self.handoff_interface,
                "configured Ethernet handoff interface was not present"
            );
        }
        self.snapshot.store_at(ctx.clock.monotonic(), snapshot);
        Ok(())
    }
}

#[derive(Debug, Clone, EncodeLabelSet)]
struct InterfaceLabels {
    interface: String,
}

#[derive(Debug, Clone, EncodeLabelSet)]
struct InterfaceStateLabels {
    interface: String,
    state: &'static str,
}

#[derive(Debug, Clone, EncodeLabelSet)]
struct InterfaceDuplexLabels {
    interface: String,
    duplex: &'static str,
}

#[derive(Debug, Clone, EncodeLabelSet)]
struct InterfaceCableLabels {
    interface: String,
    status: &'static str,
}

#[derive(Debug, Clone, EncodeLabelSet)]
struct InterfaceDirectionLabels {
    interface: String,
    direction: &'static str,
}

impl PrometheusCollector for EthernetCollector {
    fn encode(&self, mut encoder: DescriptorEncoder<'_>) -> Result<(), fmt::Error> {
        let Some(snapshot) = self.snapshot.load_full() else {
            return Ok(());
        };

        let interfaces = &snapshot.1.interfaces;

        let mut status = Vec::with_capacity(interfaces.len() * STATUS_STATES.len());
        let mut enabled = Vec::with_capacity(interfaces.len());
        let mut speed = Vec::with_capacity(interfaces.len());
        let mut duplex = Vec::with_capacity(interfaces.len() * DUPLEX_STATES.len());
        let mut cable = Vec::with_capacity(interfaces.len() * CABLE_STATES.len());
        let mut handoff = Vec::with_capacity(interfaces.len());

        for interface in interfaces {
            let interface_label = interface.name.clone();
            let status_state = status_state(&interface.status);
            for state in STATUS_STATES {
                status.push((
                    InterfaceStateLabels {
                        interface: interface_label.clone(),
                        state,
                    },
                    i64::from(state == status_state),
                ));
            }

            enabled.push((
                InterfaceLabels {
                    interface: interface_label.clone(),
                },
                i64::from(interface.enabled),
            ));
            speed.push((
                InterfaceLabels {
                    interface: interface_label.clone(),
                },
                interface.bit_rate_mbps,
            ));

            let duplex_state = duplex_state(&interface.duplex);
            for mode in DUPLEX_STATES {
                duplex.push((
                    InterfaceDuplexLabels {
                        interface: interface_label.clone(),
                        duplex: mode,
                    },
                    i64::from(mode == duplex_state),
                ));
            }

            let cable_state = cable_state(&interface.cable_status);
            for state in CABLE_STATES {
                cable.push((
                    InterfaceCableLabels {
                        interface: interface_label.clone(),
                        status: state,
                    },
                    i64::from(state == cable_state),
                ));
            }

            handoff.push((
                InterfaceLabels {
                    interface: interface_label,
                },
                i64::from(interface.name == self.handoff_interface),
            ));
        }

        encode_gauge_family(
            &mut encoder,
            "gigahub_ethernet_status",
            "Ethernet interface operational status",
            status,
        )?;
        encode_gauge_family(
            &mut encoder,
            "gigahub_ethernet_enabled",
            "Whether the Ethernet interface is enabled",
            enabled,
        )?;
        encode_gauge_family(
            &mut encoder,
            "gigahub_ethernet_speed_mbps",
            "Current Ethernet interface bit rate in Mbps",
            speed,
        )?;
        encode_gauge_family(
            &mut encoder,
            "gigahub_ethernet_duplex_state",
            "Ethernet interface duplex state",
            duplex,
        )?;
        encode_gauge_family(
            &mut encoder,
            "gigahub_ethernet_cable_status",
            "Ethernet interface cable status",
            cable,
        )?;
        encode_gauge_family(
            &mut encoder,
            "gigahub_ethernet_handoff",
            "Whether the Ethernet interface is the configured handoff",
            handoff,
        )?;

        let mut bytes = Vec::with_capacity(interfaces.len() * DIRECTIONS.len());
        let mut packets = Vec::with_capacity(interfaces.len() * DIRECTIONS.len());
        let mut errors = Vec::with_capacity(interfaces.len() * DIRECTIONS.len());
        let mut discards = Vec::with_capacity(interfaces.len() * DIRECTIONS.len());

        for interface in interfaces {
            let Some(stats) = interface.stats.as_ref() else {
                continue;
            };
            for direction in DIRECTIONS {
                let sent = direction == "sent";
                let labels = InterfaceDirectionLabels {
                    interface: interface.name.clone(),
                    direction,
                };
                bytes.push((
                    labels.clone(),
                    if sent {
                        stats.bytes_sent
                    } else {
                        stats.bytes_received
                    },
                ));
                packets.push((
                    labels.clone(),
                    if sent {
                        stats.packets_sent
                    } else {
                        stats.packets_received
                    },
                ));
                errors.push((
                    labels.clone(),
                    if sent {
                        stats.errors_sent
                    } else {
                        stats.errors_received
                    },
                ));
                discards.push((
                    labels,
                    if sent {
                        stats.discards_sent
                    } else {
                        stats.discards_received
                    },
                ));
            }
        }

        encode_counter_family(
            &mut encoder,
            "gigahub_ethernet_bytes",
            "Ethernet interface bytes",
            bytes,
        )?;
        encode_counter_family(
            &mut encoder,
            "gigahub_ethernet_packets",
            "Ethernet interface packets",
            packets,
        )?;
        encode_counter_family(
            &mut encoder,
            "gigahub_ethernet_errors",
            "Ethernet interface errors",
            errors,
        )?;
        encode_counter_family(
            &mut encoder,
            "gigahub_ethernet_discards",
            "Ethernet interface discards",
            discards,
        )?;

        Ok(())
    }
}

fn encode_gauge_family<L>(
    encoder: &mut DescriptorEncoder<'_>,
    name: &'static str,
    help: &'static str,
    values: Vec<(L, i64)>,
) -> Result<(), fmt::Error>
where
    L: EncodeLabelSet,
{
    if values.is_empty() {
        return Ok(());
    }
    let mut descriptor = encoder.encode_descriptor(name, help, None, MetricType::Gauge)?;
    for (labels, value) in values {
        let metric = ConstGauge::new(value);
        metric.encode(descriptor.encode_family(&labels)?)?;
    }
    Ok(())
}

fn encode_counter_family<L>(
    encoder: &mut DescriptorEncoder<'_>,
    name: &'static str,
    help: &'static str,
    values: Vec<(L, u64)>,
) -> Result<(), fmt::Error>
where
    L: EncodeLabelSet,
{
    if values.is_empty() {
        return Ok(());
    }
    let mut descriptor = encoder.encode_descriptor(name, help, None, MetricType::Counter)?;
    for (labels, value) in values {
        let metric = ConstCounter::new(value);
        metric.encode(descriptor.encode_family(&labels)?)?;
    }
    Ok(())
}

fn status_state(raw: &str) -> &'static str {
    if raw.eq_ignore_ascii_case("up") {
        "up"
    } else if raw.eq_ignore_ascii_case("down") {
        "down"
    } else if raw.eq_ignore_ascii_case("dormant") {
        "dormant"
    } else {
        "other"
    }
}

fn duplex_state(raw: &str) -> &'static str {
    if raw.eq_ignore_ascii_case("full") {
        "full"
    } else if raw.eq_ignore_ascii_case("half") {
        "half"
    } else if raw.eq_ignore_ascii_case("auto") {
        "auto"
    } else {
        "other"
    }
}

fn cable_state(raw: &str) -> &'static str {
    if raw.eq_ignore_ascii_case("ok") {
        "ok"
    } else {
        "other"
    }
}
