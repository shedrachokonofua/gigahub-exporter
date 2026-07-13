//! Optical and PON statistics collector.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use prometheus_client::collector::Collector as PrometheusCollector;
use prometheus_client::encoding::{DescriptorEncoder, EncodeLabelSet, EncodeMetric};
use prometheus_client::metrics::MetricType;
use prometheus_client::metrics::counter::ConstCounter;
use serde::Deserialize;

use super::serde_helpers::u64_flex;
use super::{Collector, CollectorCtx, CollectorError};
use crate::error::ErrorClass;
use crate::outputs::prometheus::CachedSnapshot;

/// The device xpath read by this collector.
pub const XPATH: &str = "Device/Optical";

const GEM_PORT_LIMIT: usize = 16;
const TCONT_LIMIT: usize = 4;

static GEM_PORT_CAP_WARNED: AtomicBool = AtomicBool::new(false);
static TCONT_CAP_WARNED: AtomicBool = AtomicBool::new(false);

/// A decoded optical interface snapshot.
#[derive(Clone, Debug)]
pub struct OpticalSnapshot {
    /// Whether an interface was operational when this snapshot was collected.
    pub up: bool,
    /// Device interface name (kept for future observations, never a label).
    pub name: String,
    /// Device interface alias (kept for future observations, never a label).
    pub alias: String,
    /// Receive optical power in dBm.
    pub rx_dbm: f64,
    /// Transmit optical power in dBm.
    pub tx_dbm: f64,
    /// Optical module temperature in Celsius.
    pub temp_c: f64,
    /// Optical module voltage in volts.
    pub voltage_v: f64,
    /// Optical module bias current in milliamps.
    pub bias_ma: f64,
    /// Alarm state, normalized to the bounded enum set.
    pub alarm: &'static str,
    /// Interface statistics.
    pub stats: OpticalStats,
    /// GEM port statistics, sorted by id and capped at sixteen entries.
    pub gem_ports: Vec<GemPort>,
    /// T-CONT statistics, sorted by allocation id and capped at four entries.
    pub tcont: Vec<Tcont>,
    /// Rogue ONU status, when reported by the device.
    pub rogue: Option<RogueOnu>,
    /// CATV status, when reported by the device.
    pub catv: Option<Catv>,
    /// Supported optical modules, when reported by the device.
    pub sfps: Option<Vec<Sfp>>,
    /// Device-reported statistics reset value (units are device-defined).
    pub last_stats_reset: i64,
}

impl OpticalSnapshot {
    fn down() -> Self {
        Self {
            up: false,
            name: String::new(),
            alias: String::new(),
            rx_dbm: 0.0,
            tx_dbm: 0.0,
            temp_c: 0.0,
            voltage_v: 0.0,
            bias_ma: 0.0,
            alarm: "other",
            stats: OpticalStats::default(),
            gem_ports: Vec::new(),
            tcont: Vec::new(),
            rogue: None,
            catv: None,
            sfps: None,
            last_stats_reset: 0,
        }
    }
}

/// Counters reported for the optical interface.
#[derive(Clone, Debug, Default)]
pub struct OpticalStats {
    pub bytes_sent: u64,
    pub bytes_received: u64,
    pub packets_sent: u64,
    pub packets_received: u64,
    pub errors_sent: u64,
    pub errors_received: u64,
    pub discard_checksum_received: u64,
    pub discard_sequence_number_received: u64,
    pub unicast_sent: u64,
    pub unicast_received: u64,
    pub multicast_sent: u64,
    pub multicast_received: u64,
    pub broadcast_sent: u64,
    pub broadcast_received: u64,
    pub last_change: i64,
}

/// GEM port counters.
#[derive(Clone, Debug)]
pub struct GemPort {
    pub id: u32,
    pub index: u32,
    pub tcont_index: i32,
    pub flow_type: String,
    pub direction: String,
    pub bytes_sent: u64,
    pub bytes_received: u64,
    pub packets_sent: u64,
    pub packets_received: u64,
    pub discarded_packets_sent: u64,
    pub discarded_packets_received: u64,
}

/// T-CONT counters.
#[derive(Clone, Debug)]
pub struct Tcont {
    pub alloc_id: u32,
    pub gem_packets_sent: u64,
    pub index: u32,
}

/// Rogue ONU status.
#[derive(Clone, Debug)]
pub struct RogueOnu {
    pub detection_enabled: bool,
    pub status: String,
    pub count: u64,
    pub occurrences: Vec<serde_json::Value>,
}

/// CATV status.
#[derive(Clone, Debug)]
pub struct Catv {
    pub status: String,
    pub rf_rx_optical_power: i64,
    pub rf_voltage: i64,
    pub alarm: String,
}

/// Supported optical module.
#[derive(Clone, Debug)]
pub struct Sfp {
    pub vendor: String,
    pub kind: String,
}

/// Optical collector and its last-known-good snapshot.
#[derive(Clone)]
pub struct OpticalCollector {
    /// Last successful optical snapshot. The cache is lock-free on scrapes.
    pub snapshot: Arc<CachedSnapshot<OpticalSnapshot>>,
    interval: Duration,
    timeout: Duration,
}

impl fmt::Debug for OpticalCollector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpticalCollector")
            .field("interval", &self.interval)
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

impl OpticalCollector {
    /// Creates an optical collector. Registration is performed by
    /// `build_collectors`, which registers a clone as a Prometheus collector.
    #[must_use]
    pub fn new(interval: Duration, timeout: Duration) -> Self {
        Self {
            snapshot: Arc::new(CachedSnapshot::new()),
            interval,
            timeout,
        }
    }

    /// One-shot fetch + parse for the `check` preflight, returning the parsed
    /// snapshot for calibration checks. Does not store or touch cycle metrics.
    pub async fn probe(&self, ctx: &CollectorCtx) -> Result<OpticalSnapshot, CollectorError> {
        let value = ctx
            .client
            .get_value(XPATH)
            .await
            .map_err(CollectorError::from_device)?;
        Self::parse(value)
    }

    fn parse(value: serde_json::Value) -> Result<OpticalSnapshot, CollectorError> {
        let root: RawOptical = serde_json::from_value(value)
            .map_err(|error| CollectorError::new(ErrorClass::Parse, format!("{XPATH}: {error}")))?;

        let Some(interface) = root
            .interfaces
            .iter()
            .find(|interface| interface.status == "UP")
        else {
            return Ok(OpticalSnapshot::down());
        };

        let rx = required(interface.optical_signal_level, "OpticalSignalLevel")?;
        let tx = required(interface.transmit_optical_level, "TransmitOpticalLevel")?;
        let temp = required(interface.temperature, "Temperature")?;
        let voltage = required(interface.voltage, "Voltage")?;
        let bias = required(interface.bias_current, "BIASCurrent")?;
        let stats = interface
            .stats
            .clone()
            .ok_or_else(|| parse_error("Stats"))?;

        let mut gem_ports = interface
            .pon_stats
            .as_ref()
            .map(|pon| pon.gem_ports.iter().map(GemPort::from).collect::<Vec<_>>())
            .unwrap_or_default();
        gem_ports.sort_by_key(|port| port.id);
        if gem_ports.len() > GEM_PORT_LIMIT {
            if !GEM_PORT_CAP_WARNED.swap(true, Ordering::Relaxed) {
                tracing::warn!(
                    cap = GEM_PORT_LIMIT,
                    "optical GEM port cardinality cap reached"
                );
            }
            gem_ports.truncate(GEM_PORT_LIMIT);
        }

        let mut tcont = interface
            .pon_stats
            .as_ref()
            .map(|pon| pon.tconts.iter().map(Tcont::from).collect::<Vec<_>>())
            .unwrap_or_default();
        tcont.sort_by_key(|entry| entry.alloc_id);
        if tcont.len() > TCONT_LIMIT {
            if !TCONT_CAP_WARNED.swap(true, Ordering::Relaxed) {
                tracing::warn!(cap = TCONT_LIMIT, "optical T-CONT cardinality cap reached");
            }
            tcont.truncate(TCONT_LIMIT);
        }

        Ok(OpticalSnapshot {
            up: true,
            name: interface.name.clone().unwrap_or_default(),
            alias: interface.alias.clone().unwrap_or_default(),
            rx_dbm: milli(rx),
            tx_dbm: milli(tx),
            temp_c: milli(temp),
            voltage_v: micro(voltage),
            bias_ma: milli(bias),
            alarm: map_alarm(interface.alarm.as_deref().unwrap_or("")),
            stats: OpticalStats {
                last_change: interface.last_change,
                ..OpticalStats::from(&stats)
            },
            gem_ports,
            tcont,
            rogue: interface.rogue_onu.as_ref().map(RogueOnu::from),
            catv: interface.catv.as_ref().map(Catv::from),
            sfps: interface
                .supported_sfps
                .as_ref()
                .map(|sfps| sfps.iter().map(Sfp::from).collect()),
            last_stats_reset: interface.last_stats_reset,
        })
    }
}

#[async_trait]
impl Collector for OpticalCollector {
    fn name(&self) -> &'static str {
        "optical"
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
        let snapshot = Self::parse(value)?;
        self.snapshot.store_at(ctx.clock.monotonic(), snapshot);
        Ok(())
    }
}
impl PrometheusCollector for OpticalCollector {
    fn encode(&self, mut encoder: DescriptorEncoder<'_>) -> Result<(), std::fmt::Error> {
        let Some(cached) = self.snapshot.load_full() else {
            return Ok(());
        };
        let snapshot = &cached.1;

        encode_gauge(
            &mut encoder,
            "gigahub_optical_up",
            "Optical interface state",
            if snapshot.up { 1.0 } else { 0.0 },
        )?;
        if !snapshot.up {
            return Ok(());
        }

        encode_gauge(
            &mut encoder,
            "gigahub_optical_rx_power_dbm",
            "Optical receive power",
            snapshot.rx_dbm,
        )?;
        encode_gauge(
            &mut encoder,
            "gigahub_optical_tx_power_dbm",
            "Optical transmit power",
            snapshot.tx_dbm,
        )?;
        encode_gauge(
            &mut encoder,
            "gigahub_optical_temperature_celsius",
            "Optical module temperature",
            snapshot.temp_c,
        )?;
        encode_gauge(
            &mut encoder,
            "gigahub_optical_voltage_volts",
            "Optical module voltage",
            snapshot.voltage_v,
        )?;
        encode_gauge(
            &mut encoder,
            "gigahub_optical_bias_current_milliamps",
            "Optical module bias current",
            snapshot.bias_ma,
        )?;

        {
            let mut metric = descriptor(
                &mut encoder,
                "gigahub_optical_alarm_state",
                "Optical alarm state",
                MetricType::Gauge,
            )?;
            for state in ["none", "other"] {
                let labels = StateLabels { state };
                let mut family = metric.encode_family(&labels)?;
                family.encode_gauge(&(if snapshot.alarm == state { 1.0 } else { 0.0 }))?;
            }
        }

        encode_counter_directions(
            &mut encoder,
            "gigahub_optical_bytes",
            "Optical bytes",
            snapshot.stats.bytes_sent,
            snapshot.stats.bytes_received,
        )?;
        encode_counter_directions(
            &mut encoder,
            "gigahub_optical_packets",
            "Optical packets",
            snapshot.stats.packets_sent,
            snapshot.stats.packets_received,
        )?;
        encode_counter_directions(
            &mut encoder,
            "gigahub_optical_errors",
            "Optical errors",
            snapshot.stats.errors_sent,
            snapshot.stats.errors_received,
        )?;

        {
            let mut metric = descriptor(
                &mut encoder,
                "gigahub_optical_discards",
                "Optical received discards",
                MetricType::Counter,
            )?;
            for (reason, value) in [
                ("checksum", snapshot.stats.discard_checksum_received),
                (
                    "sequence_number",
                    snapshot.stats.discard_sequence_number_received,
                ),
            ] {
                let labels = ReasonLabels { reason };
                let family = metric.encode_family(&labels)?;
                ConstCounter::new(value).encode(family)?;
            }
        }

        {
            let mut metric = descriptor(
                &mut encoder,
                "gigahub_optical_cast_packets",
                "Optical cast packets",
                MetricType::Counter,
            )?;
            for (cast, sent, received) in [
                (
                    "unicast",
                    snapshot.stats.unicast_sent,
                    snapshot.stats.unicast_received,
                ),
                (
                    "multicast",
                    snapshot.stats.multicast_sent,
                    snapshot.stats.multicast_received,
                ),
                (
                    "broadcast",
                    snapshot.stats.broadcast_sent,
                    snapshot.stats.broadcast_received,
                ),
            ] {
                for (direction, value) in [("sent", sent), ("received", received)] {
                    let labels = CastDirectionLabels { cast, direction };
                    let family = metric.encode_family(&labels)?;
                    ConstCounter::new(value).encode(family)?;
                }
            }
        }

        encode_gauge(
            &mut encoder,
            "gigahub_optical_last_change_seconds",
            "Optical last interface change",
            snapshot.stats.last_change as f64,
        )?;
        encode_gauge(
            &mut encoder,
            "gigahub_optical_last_stats_reset",
            "Optical statistics reset value",
            snapshot.last_stats_reset as f64,
        )?;

        if !snapshot.gem_ports.is_empty() {
            {
                let mut metric = descriptor(
                    &mut encoder,
                    "gigahub_gem_bytes",
                    "GEM port bytes",
                    MetricType::Counter,
                )?;
                for gem in &snapshot.gem_ports {
                    let gem_port = gem.id.to_string();
                    for (direction, value) in
                        [("sent", gem.bytes_sent), ("received", gem.bytes_received)]
                    {
                        let labels = GemDirectionLabels {
                            gem_port: gem_port.clone(),
                            direction,
                        };
                        let family = metric.encode_family(&labels)?;
                        ConstCounter::new(value).encode(family)?;
                    }
                }
            }

            {
                let mut metric = descriptor(
                    &mut encoder,
                    "gigahub_gem_packets",
                    "GEM port packets",
                    MetricType::Counter,
                )?;
                for gem in &snapshot.gem_ports {
                    let gem_port = gem.id.to_string();
                    for (direction, value) in [
                        ("sent", gem.packets_sent),
                        ("received", gem.packets_received),
                    ] {
                        let labels = GemDirectionLabels {
                            gem_port: gem_port.clone(),
                            direction,
                        };
                        let family = metric.encode_family(&labels)?;
                        ConstCounter::new(value).encode(family)?;
                    }
                }
            }

            {
                let mut metric = descriptor(
                    &mut encoder,
                    "gigahub_gem_discarded_packets",
                    "Discarded GEM port packets",
                    MetricType::Counter,
                )?;
                for gem in &snapshot.gem_ports {
                    let gem_port = gem.id.to_string();
                    for (direction, value) in [
                        ("sent", gem.discarded_packets_sent),
                        ("received", gem.discarded_packets_received),
                    ] {
                        let labels = GemDirectionLabels {
                            gem_port: gem_port.clone(),
                            direction,
                        };
                        let family = metric.encode_family(&labels)?;
                        ConstCounter::new(value).encode(family)?;
                    }
                }
            }

            if !snapshot.tcont.is_empty() {
                let mut metric = descriptor(
                    &mut encoder,
                    "gigahub_tcont_gem_packets_sent",
                    "T-CONT GEM packets sent",
                    MetricType::Counter,
                )?;
                for tcont in &snapshot.tcont {
                    let labels = TcontLabels {
                        tcont: tcont.alloc_id.to_string(),
                    };
                    let family = metric.encode_family(&labels)?;
                    ConstCounter::new(tcont.gem_packets_sent).encode(family)?;
                }
            }
        } else if !snapshot.tcont.is_empty() {
            let mut metric = descriptor(
                &mut encoder,
                "gigahub_tcont_gem_packets_sent",
                "T-CONT GEM packets sent",
                MetricType::Counter,
            )?;
            for tcont in &snapshot.tcont {
                let labels = TcontLabels {
                    tcont: tcont.alloc_id.to_string(),
                };
                let family = metric.encode_family(&labels)?;
                ConstCounter::new(tcont.gem_packets_sent).encode(family)?;
            }
        }

        if let Some(rogue) = &snapshot.rogue {
            encode_gauge(
                &mut encoder,
                "gigahub_rogue_onu_ok",
                "Rogue ONU status",
                if rogue.status.eq_ignore_ascii_case("NO_ROGUE") {
                    1.0
                } else {
                    0.0
                },
            )?;
            encode_gauge(
                &mut encoder,
                "gigahub_rogue_onu_count",
                "Rogue ONU count",
                rogue.count as f64,
            )?;
        }

        if let Some(catv) = &snapshot.catv {
            encode_gauge(
                &mut encoder,
                "gigahub_catv_on",
                "CATV state",
                if catv.status.eq_ignore_ascii_case("OFF") {
                    0.0
                } else {
                    1.0
                },
            )?;
            let mut metric = descriptor(
                &mut encoder,
                "gigahub_catv_alarm_state",
                "CATV alarm state",
                MetricType::Gauge,
            )?;
            let alarm = map_alarm(&catv.alarm);
            for state in ["none", "other"] {
                let labels = StateLabels { state };
                let mut family = metric.encode_family(&labels)?;
                family.encode_gauge(&(if alarm == state { 1.0 } else { 0.0 }))?;
            }
        }

        // Note: collapsing this to `if let Some(sfps) = &snapshot.sfps && !sfps.is_empty() {` to resolve clippy
        #[allow(clippy::collapsible_if)]
        if let Some(sfps) = &snapshot.sfps {
            if !sfps.is_empty() {
                let mut metric = descriptor(
                    &mut encoder,
                    "gigahub_optical_sfp_info",
                    "Supported optical module",
                    MetricType::Gauge,
                )?;
                for sfp in sfps {
                    let labels = SfpLabels {
                        vendor: sfp.vendor.clone(),
                        r#type: sfp.kind.clone(),
                    };
                    let mut family = metric.encode_family(&labels)?;
                    family.encode_gauge(&1.0)?;
                }
            }
        }

        Ok(())
    }
}

fn descriptor<'a>(
    encoder: &'a mut DescriptorEncoder<'_>,
    name: &'a str,
    help: &'a str,
    metric_type: MetricType,
) -> Result<prometheus_client::encoding::MetricEncoder<'a>, std::fmt::Error> {
    encoder.encode_descriptor(name, help, None, metric_type)
}

fn encode_gauge(
    encoder: &mut DescriptorEncoder<'_>,
    name: &str,
    help: &str,
    value: f64,
) -> Result<(), std::fmt::Error> {
    let mut metric = encoder.encode_descriptor(name, help, None, MetricType::Gauge)?;
    metric.encode_gauge(&value)
}

fn encode_counter_directions(
    encoder: &mut DescriptorEncoder<'_>,
    name: &str,
    help: &str,
    sent: u64,
    received: u64,
) -> Result<(), std::fmt::Error> {
    let mut metric = encoder.encode_descriptor(name, help, None, MetricType::Counter)?;
    for (direction, value) in [("sent", sent), ("received", received)] {
        let labels = DirectionLabels { direction };
        let family = metric.encode_family(&labels)?;
        ConstCounter::new(value).encode(family)?;
    }
    Ok(())
}

#[derive(Clone, Debug, EncodeLabelSet)]
struct StateLabels {
    state: &'static str,
}

#[derive(Clone, Debug, EncodeLabelSet)]
struct DirectionLabels {
    direction: &'static str,
}

#[derive(Clone, Debug, EncodeLabelSet)]
struct ReasonLabels {
    reason: &'static str,
}

#[derive(Clone, Debug, EncodeLabelSet)]
struct CastDirectionLabels {
    cast: &'static str,
    direction: &'static str,
}

#[derive(Clone, Debug, EncodeLabelSet)]
struct GemDirectionLabels {
    gem_port: String,
    direction: &'static str,
}

#[derive(Clone, Debug, EncodeLabelSet)]
struct TcontLabels {
    tcont: String,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct SfpLabels {
    vendor: String,
    r#type: String,
}

fn parse_error(field: &'static str) -> CollectorError {
    CollectorError::new(ErrorClass::Parse, format!("{XPATH}: missing {field}"))
}

fn required(value: Option<i64>, field: &'static str) -> Result<i64, CollectorError> {
    value.ok_or_else(|| parse_error(field))
}

fn milli(raw: i64) -> f64 {
    raw as f64 / 1_000.0
}

fn micro(raw: i64) -> f64 {
    raw as f64 / 1_000_000.0
}

fn map_alarm(raw: &str) -> &'static str {
    if raw.eq_ignore_ascii_case("NONE") {
        "none"
    } else {
        "other"
    }
}

#[derive(Debug, Deserialize)]
struct RawOptical {
    #[serde(rename = "Interfaces")]
    interfaces: Vec<RawOpticalInterface>,
}

#[derive(Debug, Deserialize)]
struct RawOpticalInterface {
    #[serde(rename = "Name")]
    name: Option<String>,
    #[serde(rename = "Alias")]
    alias: Option<String>,
    #[serde(rename = "Status")]
    status: String,
    #[serde(rename = "LastChange", default)]
    last_change: i64,
    #[serde(rename = "OpticalSignalLevel")]
    optical_signal_level: Option<i64>,
    #[serde(rename = "TransmitOpticalLevel")]
    transmit_optical_level: Option<i64>,
    #[serde(rename = "Temperature")]
    temperature: Option<i64>,
    #[serde(rename = "Voltage")]
    voltage: Option<i64>,
    #[serde(rename = "BIASCurrent")]
    bias_current: Option<i64>,
    #[serde(rename = "Alarm")]
    alarm: Option<String>,
    #[serde(rename = "Stats")]
    stats: Option<RawOpticalStats>,
    #[serde(rename = "PonStats")]
    pon_stats: Option<RawPonStats>,
    #[serde(rename = "RogueOnu")]
    rogue_onu: Option<RawRogueOnu>,
    #[serde(rename = "CATV")]
    catv: Option<RawCatv>,
    #[serde(rename = "SupportedSFPs")]
    supported_sfps: Option<Vec<RawSfp>>,
    #[serde(rename = "LastStatsReset", default)]
    last_stats_reset: i64,
}

#[derive(Clone, Debug, Deserialize)]
struct RawOpticalStats {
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
    #[serde(rename = "DiscardChecksumReceived", deserialize_with = "u64_flex")]
    discard_checksum_received: u64,
    #[serde(
        rename = "DiscardSequenceNumberReceived",
        deserialize_with = "u64_flex"
    )]
    discard_sequence_number_received: u64,
    #[serde(rename = "UnicastPacketsSent", deserialize_with = "u64_flex")]
    unicast_sent: u64,
    #[serde(rename = "UnicastPacketsReceived", deserialize_with = "u64_flex")]
    unicast_received: u64,
    #[serde(rename = "MulticastPacketsSent", deserialize_with = "u64_flex")]
    multicast_sent: u64,
    #[serde(rename = "MulticastPacketsReceived", deserialize_with = "u64_flex")]
    multicast_received: u64,
    #[serde(rename = "BroadcastPacketsSent", deserialize_with = "u64_flex")]
    broadcast_sent: u64,
    #[serde(rename = "BroadcastPacketsReceived", deserialize_with = "u64_flex")]
    broadcast_received: u64,
}

#[derive(Debug, Deserialize)]
struct RawPonStats {
    #[serde(rename = "GemPorts", default)]
    gem_ports: Vec<RawGemPort>,
    #[serde(rename = "Tconts", default)]
    tconts: Vec<RawTcont>,
}

#[derive(Debug, Deserialize)]
struct RawGemPort {
    #[serde(rename = "Id")]
    id: u32,
    #[serde(rename = "Index")]
    index: u32,
    #[serde(rename = "TcontIndex")]
    tcont_index: i32,
    #[serde(rename = "FlowType")]
    flow_type: String,
    #[serde(rename = "Direction")]
    direction: String,
    #[serde(rename = "BytesSent", deserialize_with = "u64_flex")]
    bytes_sent: u64,
    #[serde(rename = "BytesReceived", deserialize_with = "u64_flex")]
    bytes_received: u64,
    #[serde(rename = "PacketsSent", deserialize_with = "u64_flex")]
    packets_sent: u64,
    #[serde(rename = "PacketsReceived", deserialize_with = "u64_flex")]
    packets_received: u64,
    #[serde(rename = "DiscardedPacketsSent", deserialize_with = "u64_flex")]
    discarded_packets_sent: u64,
    #[serde(rename = "DiscardedPacketsReceived", deserialize_with = "u64_flex")]
    discarded_packets_received: u64,
}

#[derive(Debug, Deserialize)]
struct RawTcont {
    #[serde(rename = "AllocId")]
    alloc_id: u32,
    #[serde(rename = "GemPacketsSent", deserialize_with = "u64_flex")]
    gem_packets_sent: u64,
    #[serde(rename = "Index")]
    index: u32,
}

#[derive(Debug, Deserialize)]
struct RawRogueOnu {
    #[serde(rename = "RogueOnuDetectionEnable", default)]
    detection_enabled: bool,
    #[serde(rename = "RogueOnuStatus")]
    status: String,
    #[serde(rename = "RogueOnuCount", default)]
    count: u64,
    #[serde(rename = "RogueOnuOccurrences", default)]
    occurrences: Vec<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct RawCatv {
    #[serde(rename = "Status")]
    status: String,
    #[serde(rename = "RfRxOpticalPower", default)]
    rf_rx_optical_power: i64,
    #[serde(rename = "RfVoltage", default)]
    rf_voltage: i64,
    #[serde(rename = "Alarm", default)]
    alarm: String,
}

#[derive(Debug, Deserialize)]
struct RawSfp {
    #[serde(rename = "VendorName")]
    vendor: String,
    #[serde(rename = "Type")]
    kind: String,
}

impl From<&RawOpticalStats> for OpticalStats {
    fn from(value: &RawOpticalStats) -> Self {
        Self {
            bytes_sent: value.bytes_sent,
            bytes_received: value.bytes_received,
            packets_sent: value.packets_sent,
            packets_received: value.packets_received,
            errors_sent: value.errors_sent,
            errors_received: value.errors_received,
            discard_checksum_received: value.discard_checksum_received,
            discard_sequence_number_received: value.discard_sequence_number_received,
            unicast_sent: value.unicast_sent,
            unicast_received: value.unicast_received,
            multicast_sent: value.multicast_sent,
            multicast_received: value.multicast_received,
            broadcast_sent: value.broadcast_sent,
            broadcast_received: value.broadcast_received,
            // Sourced from the interface-level LastChange by the caller.
            last_change: 0,
        }
    }
}

impl From<&RawGemPort> for GemPort {
    fn from(value: &RawGemPort) -> Self {
        Self {
            id: value.id,
            index: value.index,
            tcont_index: value.tcont_index,
            flow_type: value.flow_type.clone(),
            direction: value.direction.clone(),
            bytes_sent: value.bytes_sent,
            bytes_received: value.bytes_received,
            packets_sent: value.packets_sent,
            packets_received: value.packets_received,
            discarded_packets_sent: value.discarded_packets_sent,
            discarded_packets_received: value.discarded_packets_received,
        }
    }
}

impl From<&RawTcont> for Tcont {
    fn from(value: &RawTcont) -> Self {
        Self {
            alloc_id: value.alloc_id,
            gem_packets_sent: value.gem_packets_sent,
            index: value.index,
        }
    }
}

impl From<&RawRogueOnu> for RogueOnu {
    fn from(value: &RawRogueOnu) -> Self {
        Self {
            detection_enabled: value.detection_enabled,
            status: value.status.clone(),
            count: value.count,
            occurrences: value.occurrences.clone(),
        }
    }
}

impl From<&RawCatv> for Catv {
    fn from(value: &RawCatv) -> Self {
        Self {
            status: value.status.clone(),
            rf_rx_optical_power: value.rf_rx_optical_power,
            rf_voltage: value.rf_voltage,
            alarm: value.alarm.clone(),
        }
    }
}

impl From<&RawSfp> for Sfp {
    fn from(value: &RawSfp) -> Self {
        Self {
            vendor: value.vendor.clone(),
            kind: value.kind.clone(),
        }
    }
}
