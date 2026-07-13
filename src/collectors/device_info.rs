//! Device information collector.
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use prometheus_client::collector::Collector as PrometheusCollector;
use prometheus_client::encoding::{DescriptorEncoder, EncodeMetric};
use prometheus_client::metrics::MetricType;
use prometheus_client::metrics::counter::ConstCounter;
use prometheus_client::metrics::gauge::ConstGauge;
use serde::Deserialize;

use crate::collectors::{Collector, CollectorCtx, CollectorError};
use crate::error::ErrorClass;
use crate::outputs::prometheus::CachedSnapshot;

/// XPath containing the gateway's model, firmware, uptime, and memory data.
pub const XPATH: &str = "Device/DeviceInfo";

/// A successfully parsed device-information response.
///
/// Identity values are retained in the snapshot for future observation
/// delivery, but only the bounded fields described by the metrics contract are
/// exported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfoSnapshot {
    pub model_name: String,
    pub model_number: String,
    pub software_version: String,
    pub hardware_version: Option<String>,
    pub uptime_seconds: u64,
    pub reboot_count: u64,
    pub crash_count: u64,
    pub memory_total_kb: u64,
    pub memory_free_kb: u64,
}
impl<'de> Deserialize<'de> for DeviceInfoSnapshot {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        DeviceInfoWire::deserialize(deserializer).map(Self::from)
    }
}

#[derive(Debug, Deserialize)]
struct DeviceInfoWire {
    #[serde(rename = "ModelName")]
    model_name: String,
    #[serde(rename = "ModelNumber")]
    model_number: String,
    #[serde(rename = "SoftwareVersion")]
    software_version: String,
    #[serde(rename = "HardwareVersion")]
    hardware_version: Option<String>,
    #[serde(rename = "UpTime")]
    uptime_seconds: u64,
    #[serde(rename = "RebootCount")]
    reboot_count: u64,
    #[serde(rename = "CrashHistory")]
    crash_history: CrashHistoryWire,
    #[serde(rename = "MemoryStatus")]
    memory_status: MemoryStatusWire,
}

#[derive(Debug, Deserialize)]
struct CrashHistoryWire {
    #[serde(rename = "NumberOfCrash")]
    count: u64,
}

#[derive(Debug, Deserialize)]
struct MemoryStatusWire {
    #[serde(rename = "Total")]
    total_kb: u64,
    #[serde(rename = "Free")]
    free_kb: u64,
}

impl From<DeviceInfoWire> for DeviceInfoSnapshot {
    fn from(value: DeviceInfoWire) -> Self {
        Self {
            model_name: value.model_name,
            model_number: value.model_number,
            software_version: value.software_version,
            hardware_version: value.hardware_version,
            uptime_seconds: value.uptime_seconds,
            reboot_count: value.reboot_count,
            crash_count: value.crash_history.count,
            memory_total_kb: value.memory_status.total_kb,
            memory_free_kb: value.memory_status.free_kb,
        }
    }
}

/// Parse the `Device/DeviceInfo` value subtree.
///
/// The required `SoftwareVersion`, `CrashHistory`, and `MemoryStatus` fields
/// act as the schema-drift gate: malformed or incomplete values are reported
/// as a parse-class collector error without including response data.
pub fn parse_snapshot(value: serde_json::Value) -> Result<DeviceInfoSnapshot, CollectorError> {
    serde_json::from_value::<DeviceInfoWire>(value)
        .map(DeviceInfoSnapshot::from)
        .map_err(|error| CollectorError::new(ErrorClass::Parse, format!("{XPATH}: {error}")))
}

/// Device information collector and its last-known-good snapshot.
#[derive(Clone)]
pub struct DeviceInfoCollector {
    /// Last successfully parsed value, shared with the registered renderer.
    pub snapshot: Arc<CachedSnapshot<DeviceInfoSnapshot>>,
    interval: Duration,
    timeout: Duration,
}

impl fmt::Debug for DeviceInfoCollector {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DeviceInfoCollector")
            .field("interval", &self.interval)
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

impl DeviceInfoCollector {
    /// Creates a collector with the configured scheduler interval and timeout.
    pub fn new(interval: Duration, timeout: Duration) -> Self {
        Self {
            snapshot: Arc::new(CachedSnapshot::new()),
            interval,
            timeout,
        }
    }

    /// One-shot fetch + parse for the `check` preflight. Does not store a
    /// snapshot and does not touch collector-cycle metrics.
    pub async fn probe(&self, ctx: &CollectorCtx) -> Result<(), CollectorError> {
        let value = ctx
            .client
            .get_value(XPATH)
            .await
            .map_err(CollectorError::from_device)?;
        parse_snapshot(value).map(|_| ())
    }
}

#[async_trait]
impl Collector for DeviceInfoCollector {
    fn name(&self) -> &'static str {
        "device_info"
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
        let snapshot = parse_snapshot(value)?;
        self.snapshot.store_at(ctx.clock.monotonic(), snapshot);
        Ok(())
    }
}

impl PrometheusCollector for DeviceInfoCollector {
    fn encode(&self, mut encoder: DescriptorEncoder) -> Result<(), fmt::Error> {
        let Some(snapshot) = self.snapshot.load_full() else {
            return Ok(());
        };
        let snapshot = &snapshot.1;
        let hardware_version = snapshot.hardware_version.as_deref().unwrap_or("unknown");
        let labels = [
            ("model", snapshot.model_name.as_str()),
            ("model_number", snapshot.model_number.as_str()),
            ("firmware", snapshot.software_version.as_str()),
            ("hardware_version", hardware_version),
        ];

        encoder
            .encode_descriptor(
                "gigahub_device",
                "Device identity information",
                None,
                MetricType::Info,
            )?
            .encode_info(&labels)?;

        let uptime_metric = ConstGauge::new(snapshot.uptime_seconds);
        uptime_metric.encode(encoder.encode_descriptor(
            "gigahub_device_uptime_seconds",
            "Device uptime in seconds",
            None,
            MetricType::Gauge,
        )?)?;

        let reboot_metric = ConstCounter::new(snapshot.reboot_count);
        reboot_metric.encode(encoder.encode_descriptor(
            "gigahub_device_reboots",
            "Device-reported cumulative reboot count",
            None,
            MetricType::Counter,
        )?)?;

        let crash_metric = ConstCounter::new(snapshot.crash_count);
        crash_metric.encode(encoder.encode_descriptor(
            "gigahub_device_crashes",
            "Device-reported cumulative crash count",
            None,
            MetricType::Counter,
        )?)?;

        let mut memory_metric = encoder.encode_descriptor(
            "gigahub_device_memory_bytes",
            "Device memory in bytes",
            None,
            MetricType::Gauge,
        )?;
        for (state, value) in [
            ("total", snapshot.memory_total_kb.saturating_mul(1024)),
            ("free", snapshot.memory_free_kb.saturating_mul(1024)),
        ] {
            let labels = [("state", state)];
            memory_metric.encode_family(&labels)?.encode_gauge(&value)?;
        }

        Ok(())
    }
}
