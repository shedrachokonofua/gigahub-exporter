//! Injected clock for testable time.

use chrono::{DateTime, Utc};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Abstract clock so all business logic takes time from injection, not the
/// wall clock directly.
pub trait Clock: Send + Sync + 'static {
    fn now(&self) -> DateTime<Utc>;
    fn monotonic(&self) -> Instant;
}

/// Production clock — delegates to the system.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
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
    now: DateTime<Utc>,
    monotonic: Instant,
}

impl FakeClock {
    /// Creates a fake clock starting at the Unix epoch.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(FakeClockInner {
                now: DateTime::UNIX_EPOCH,
                monotonic: Instant::now(),
            }),
        }
    }

    /// Advances both the wall-clock and monotonic views by `d`.
    pub fn advance(&self, d: Duration) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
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
    fn now(&self) -> DateTime<Utc> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).now
    }

    fn monotonic(&self) -> Instant {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .monotonic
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
        assert_eq!((t1 - t0).num_seconds(), 42);
        assert!(m1 > m0);
    }
}
