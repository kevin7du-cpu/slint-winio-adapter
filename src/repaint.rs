//! Back off unavailable native surfaces without losing the pending Slint frame.
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Retry {
    attempts: u32,
    after: Option<Instant>,
}
impl Retry {
    pub fn ready(&self, now: Instant) -> bool {
        self.after.is_none_or(|deadline| now >= deadline)
    }
    pub fn delay(&self, now: Instant) -> Option<Duration> {
        self.after
            .map(|deadline| deadline.saturating_duration_since(now))
    }
    pub fn record(&mut self, presented: bool, now: Instant) {
        if presented {
            *self = Self::default();
        } else {
            let millis = (16_u64 << self.attempts.min(6)).min(1000);
            self.attempts = self.attempts.saturating_add(1);
            self.after = Some(now + Duration::from_millis(millis));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unavailable_surface_backs_off_and_success_clears_retry() {
        let now = Instant::now();
        let mut retry = Retry::default();
        for expected in [16, 32, 64, 128, 256, 512, 1000, 1000] {
            retry.record(false, now);
            let delay = Duration::from_millis(expected);
            assert_eq!(retry.delay(now), Some(delay));
            assert!(!retry.ready(now));
            assert!(retry.ready(now + delay));
        }
        retry.record(true, now);
        assert!(retry.ready(now));
        assert_eq!(retry.delay(now), None);
        retry.record(false, now);
        assert_eq!(retry.delay(now), Some(Duration::from_millis(16)));
    }
}
