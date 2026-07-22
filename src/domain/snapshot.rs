//! Snapshot metadata types for collector runs.

use crate::error::ErrorClass;
use chrono::{DateTime, Utc};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use ulid::Ulid;

/// Build a time-sortable snapshot id without pulling a second RNG stack into
/// the exporter. The GigaHub collector already depends on `fastrand` for cycle
/// jitter; 80 random bits preserve ULID collision resistance within a millisecond.
pub fn new_snapshot_id(timestamp: DateTime<Utc>) -> Ulid {
    let randomness = (u128::from(fastrand::u64(..)) << 16) | u128::from(fastrand::u16(..));
    Ulid::from_parts(timestamp.timestamp_millis().max(0) as u64, randomness)
}

/// Metadata identifying a single collector run cycle.
#[derive(Debug, Clone)]
pub struct SnapshotMeta {
    pub snapshot_id: Ulid,
    pub collector: &'static str,
    pub source_type: &'static str,
    pub source_instance: Arc<str>,
    pub started_at: DateTime<Utc>,
    pub submitted: Arc<AtomicBool>,
    pub status: SnapshotStatus,
    pub error_class: Option<ErrorClass>,
}

impl SnapshotMeta {
    /// Creates a new failed `SnapshotMeta` with the given `ErrorClass`.
    pub fn failed(&self, error_class: ErrorClass) -> Self {
        Self {
            snapshot_id: self.snapshot_id,
            collector: self.collector,
            source_type: self.source_type,
            source_instance: self.source_instance.clone(),
            started_at: self.started_at,
            submitted: self.submitted.clone(),
            status: SnapshotStatus::Failed,
            error_class: Some(error_class),
        }
    }

    /// Returns a copy of this `SnapshotMeta` marked partial.
    pub fn partial(&self) -> Self {
        Self {
            status: SnapshotStatus::Partial,
            ..self.clone()
        }
    }
}

/// The completion status of a snapshot run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotStatus {
    Complete,
    Failed,
    Partial,
}
