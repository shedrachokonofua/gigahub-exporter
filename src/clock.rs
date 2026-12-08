//! Injected clock for testable time.

use jiff::Timestamp;
use parking_lot::Mutex;
use std::time::{Duration, Instant};

pub(crate) fn format_millis(timestamp: Timestamp) -> String {
    jiff::fmt::temporal::DateTimePrinter::new()
        .precision(Some(3))
        .timestamp_to_string(&timestamp)
}
pub(crate) fn epoch_seconds(timestamp: Timestamp) -> i64 {
    timestamp.as_second() - i64::from(timestamp.subsec_nanosecond() < 0)
}

pub(crate) fn epoch_millis(timestamp: Timestamp) -> i64 {
    timestamp.as_millisecond() - i64::from(timestamp.subsec_nanosecond() % 1_000_000 < 0)
}

/// Abstract clock so all business logic takes time from injection, not the
/// wall clock directly.
pub trait Clock: Send + Sync + 'static {
    fn now(&self) -> Timestamp;
    fn monotonic(&self) -> Instant;
}

/// Production clock — delegates to the system.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Timestamp {
        Timestamp::now()
    }

    fn monotonic(&self) -> Instant {
        Instant::now()
    }
}

/// Fake clock for tests — both views advance together.
pub struct FakeClock {
    inner: Mutex<FakeClockInner>,
}

struct FakeClockInner {
    now: Timestamp,
    monotonic: Instant,
}

impl FakeClock {
    /// Creates a fake clock starting at the Unix epoch.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(FakeClockInner {
                now: Timestamp::UNIX_EPOCH,
                monotonic: Instant::now(),
            }),
        }
    }

    /// Advances both the wall-clock and monotonic views by `d`.
    pub fn advance(&self, d: Duration) {
        let mut inner = self.inner.lock();
        inner.now += d;
        inner.monotonic += d;
    }
}

impl Default for FakeClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Timestamp {
        self.inner.lock().now
    }

    fn monotonic(&self) -> Instant {
        self.inner.lock().monotonic
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn fake_clock_advances_both_views() {
        let clock = FakeClock::new();
        let t0 = clock.now();
        let m0 = clock.monotonic();

        clock.advance(Duration::from_secs(42));

        let t1 = clock.now();
        let m1 = clock.monotonic();
        assert_eq!((t1 - t0).as_secs(), 42);
        assert!(m1 > m0);
    }

    #[test]
    fn pre_epoch_timestamps_round_down() {
        let timestamp = Timestamp::new(0, -1).unwrap();
        assert_eq!(epoch_seconds(timestamp), -1);
        assert_eq!(epoch_millis(timestamp), -1);
        assert_eq!(format_millis(timestamp), "1969-12-31T23:59:59.999Z");
    }
}
