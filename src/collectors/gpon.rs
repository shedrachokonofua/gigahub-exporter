//! GPON registration collector.
//!
//! The G988 response contains operational state and OLT/ONU identity. Identity
//! is retained in the snapshot for future observations and is never a metric
//! label.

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

/// XPath containing GPON registration and OLT information.
pub const XPATH: &str = "Device/Optical/G988";

/// Parsed GPON registration information.
#[derive(Debug, Clone)]
pub struct GponSnapshot {
    pub state_raw: String,
    pub state: &'static str,
    pub onu_mode: &'static str,
    pub olt_vendor: String,
    pub olt_equipment_id: String,
    pub olt_version: String,
    pub onu_version: String,
    pub onu_vendor_id: String,
}

/// GPON collector and lock-free snapshot cache.
#[derive(Clone)]
pub struct GponCollector {
    pub snapshot: Arc<CachedSnapshot<GponSnapshot>>,
    interval: Duration,
    timeout: Duration,
}

impl fmt::Debug for GponCollector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GponCollector")
            .field("interval", &self.interval)
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

impl GponCollector {
    /// Creates a GPON collector with an initially absent snapshot.
    pub fn new(interval: Duration, timeout: Duration) -> Self {
        Self {
            snapshot: Arc::new(CachedSnapshot::new()),
            interval,
            timeout,
        }
    }

    /// Parses one `Device/Optical/G988` value into a domain snapshot.
    pub fn parse(value: serde_json::Value) -> Result<GponSnapshot, CollectorError> {
        parse_snapshot(value)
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

/// Raw serde shape for the G988 subtree.
///
/// `RegId` is intentionally not represented. Unknown fields, including RegId,
/// are ignored by serde and cannot reach logs, debug output, or metrics.
#[derive(Debug, Deserialize)]
struct RawGpon {
    #[serde(rename = "GponState")]
    state: String,
    #[serde(rename = "OnuMode")]
    onu_mode: String,
    #[serde(rename = "EquipmentManagement")]
    equipment_management: RawEquipmentManagement,
    #[serde(rename = "General")]
    general: RawGeneral,
}

#[derive(Debug, Deserialize)]
struct RawEquipmentManagement {
    #[serde(rename = "OnuG")]
    onu_g: RawOnuG,
}

#[derive(Debug, Deserialize)]
struct RawOnuG {
    #[serde(rename = "Version")]
    version: String,
    #[serde(rename = "VendorId")]
    vendor_id: String,
}

#[derive(Debug, Deserialize)]
struct RawGeneral {
    #[serde(rename = "OltG")]
    olt_g: RawOltG,
}

#[derive(Debug, Deserialize)]
struct RawOltG {
    #[serde(rename = "OltVendorId")]
    olt_vendor_id: String,
    #[serde(rename = "EquipmentId")]
    equipment_id: String,
    #[serde(rename = "Version")]
    version: String,
}

fn parse_snapshot(value: serde_json::Value) -> Result<GponSnapshot, CollectorError> {
    let raw: RawGpon = serde_json::from_value(value)
        .map_err(|error| CollectorError::new(ErrorClass::Parse, format!("{XPATH}: {error}")))?;

    let state_raw = raw.state;
    let state = map_state(&state_raw);
    let onu_mode = map_onu_mode(&raw.onu_mode);
    let olt_vendor = decode_olt_vendor(&raw.general.olt_g.olt_vendor_id);

    Ok(GponSnapshot {
        state_raw,
        state,
        onu_mode,
        olt_vendor,
        olt_equipment_id: raw.general.olt_g.equipment_id,
        olt_version: raw.general.olt_g.version,
        onu_version: raw.equipment_management.onu_g.version,
        onu_vendor_id: raw.equipment_management.onu_g.vendor_id,
    })
}

fn map_state(raw: &str) -> &'static str {
    if raw.eq_ignore_ascii_case("OPERATIONAL") {
        "operational"
    } else {
        "other"
    }
}

fn map_onu_mode(raw: &str) -> &'static str {
    if raw.eq_ignore_ascii_case("RG_VEIP") {
        "rg_veip"
    } else {
        "other"
    }
}

/// Decodes a hexadecimal OLT vendor identifier to ASCII where possible.
/// Invalid hexadecimal or non-ASCII values are retained verbatim.
pub fn decode_olt_vendor(raw: &str) -> String {
    let Ok(bytes) = hex::decode(raw) else {
        return raw.to_owned();
    };
    if !bytes.iter().all(u8::is_ascii) {
        return raw.to_owned();
    }
    match String::from_utf8(bytes) {
        Ok(decoded) if !decoded.is_empty() => decoded,
        Ok(_) | Err(_) => raw.to_owned(),
    }
}

#[async_trait]
impl CollectorTrait for GponCollector {
    fn name(&self) -> &'static str {
        "gpon"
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

        let identity_changed = match self.snapshot.load_full() {
            None => true,
            Some(previous) => {
                let previous = &previous.1;
                previous.olt_vendor != snapshot.olt_vendor
                    || previous.olt_equipment_id != snapshot.olt_equipment_id
                    || previous.olt_version != snapshot.olt_version
                    || previous.onu_version != snapshot.onu_version
                    || previous.onu_vendor_id != snapshot.onu_vendor_id
            }
        };
        if identity_changed {
            tracing::info!(
                event = "gpon_identity_changed",
                olt_vendor = %snapshot.olt_vendor,
                olt_equipment_id = %snapshot.olt_equipment_id,
                olt_version = %snapshot.olt_version,
                onu_version = %snapshot.onu_version,
                onu_vendor_id = %snapshot.onu_vendor_id,
            );
        }

        self.snapshot.store_at(ctx.clock.monotonic(), snapshot);
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, EncodeLabelSet, Hash, PartialEq, Eq)]
struct GponStateLabels {
    state: &'static str,
    onu_mode: &'static str,
}

impl PrometheusCollector for GponCollector {
    fn encode(&self, mut encoder: DescriptorEncoder<'_>) -> Result<(), fmt::Error> {
        let Some(snapshot) = self.snapshot.load_full() else {
            return Ok(());
        };
        let snapshot = &snapshot.1;

        let mut operational = encoder.encode_descriptor(
            "gigahub_gpon_operational",
            "Whether GPON is operational (1=yes, 0=no).",
            None,
            MetricType::Gauge,
        )?;
        let operational_value = i64::from(snapshot.state == "operational");
        operational.encode_gauge(&operational_value)?;

        let mut state_info = encoder.encode_descriptor(
            "gigahub_gpon_state_info",
            "Current GPON operational state and ONU mode.",
            None,
            MetricType::Gauge,
        )?;
        for state in ["operational", "other"] {
            for onu_mode in ["rg_veip", "other"] {
                let labels = GponStateLabels { state, onu_mode };
                let mut family = state_info.encode_family(&labels)?;
                let state_value =
                    i64::from(snapshot.state == state && snapshot.onu_mode == onu_mode);
                family.encode_gauge(&state_value)?;
            }
        }
        Ok(())
    }
}
