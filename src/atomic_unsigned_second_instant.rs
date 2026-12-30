use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::time::{Duration, Instant};

static BASE_TIME: LazyLock<Instant> = LazyLock::new(Instant::now);

/// An atomic representation of a point in time, based on an offset from a shared base time.
#[derive(Debug)]
pub struct AtomicUnsignedSecondInstant {
    offset_secs: AtomicU64,
}

impl AtomicUnsignedSecondInstant {
    pub fn at_instant(instant: Instant) -> Self {
        Self {
            offset_secs: AtomicU64::new(instant.duration_since(*BASE_TIME).as_secs()),
        }
    }

    pub fn now() -> Self {
        Self::at_instant(Instant::now())
    }

    pub fn set_to_instant(&self, instant: Instant) {
        let offset_secs = instant.duration_since(*BASE_TIME).as_secs();
        self.offset_secs.store(offset_secs, Ordering::Release);
    }

    pub fn set_to_now(&self) {
        self.set_to_instant(Instant::now())
    }

    pub fn as_instant(&self) -> Instant {
        let offset_secs = self.offset_secs.load(Ordering::Acquire);
        *BASE_TIME + Duration::from_secs(offset_secs)
    }

    pub fn duration_since(&self, other: Instant) -> Duration {
        self.as_instant().duration_since(other)
    }

    pub fn duration_until(&self, other: Instant) -> Duration {
        other.duration_since(self.as_instant())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;
    use tokio::time::Duration;

    #[tokio::test]
    async fn test_at_instant() {
        let now = Instant::now();
        let atomic = AtomicUnsignedSecondInstant::at_instant(now);
        let result = atomic.as_instant();
        let diff = if result >= now {
            result.duration_since(now)
        } else {
            now.duration_since(result)
        };

        assert_that!(diff, lt(Duration::from_secs(1)));
    }

    #[tokio::test]
    async fn test_now() {
        let atomic = AtomicUnsignedSecondInstant::now();
        let now = atomic.as_instant();
        let diff = if Instant::now() >= now {
            Instant::now().duration_since(now)
        } else {
            now.duration_since(Instant::now())
        };

        assert_that!(diff, lt(Duration::from_secs(1)));
    }

    #[tokio::test]
    async fn test_set_to_instant() {
        let atomic = AtomicUnsignedSecondInstant::now();
        let new_instant = Instant::now() + Duration::from_secs(10);
        atomic.set_to_instant(new_instant);
        let result = atomic.as_instant();
        let diff = if result >= new_instant {
            result.duration_since(new_instant)
        } else {
            new_instant.duration_since(result)
        };

        assert_that!(diff, lt(Duration::from_secs(1)));
    }

    #[tokio::test]
    async fn test_set_to_now() {
        let future_instant = Instant::now() + Duration::from_secs(10);
        let atomic = AtomicUnsignedSecondInstant::at_instant(future_instant);
        atomic.set_to_now();
        let now = atomic.as_instant();
        let now_instant = Instant::now();
        let diff = if now_instant >= now {
            now_instant.duration_since(now)
        } else {
            now.duration_since(now_instant)
        };

        assert_that!(diff, lt(Duration::from_secs(1)));
    }

    #[tokio::test]
    async fn test_durations() {
        let start = Instant::now();
        let atomic = AtomicUnsignedSecondInstant::at_instant(start);

        let end = start + Duration::from_secs(10);

        if atomic.as_instant() >= start {
            assert_that!(atomic.duration_since(start), lt(Duration::from_secs(1)));
        } else {
            assert_that!(
                start.duration_since(atomic.as_instant()),
                lt(Duration::from_secs(1))
            );
        }

        let duration_until = atomic.duration_until(end);
        assert_that!(duration_until, ge(Duration::from_secs(9)));
        assert_that!(duration_until, le(Duration::from_secs(11)));
    }
}
