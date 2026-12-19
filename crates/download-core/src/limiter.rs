//! Shared bandwidth limiter (token bucket), adjustable while downloads run.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Caps the combined throughput of every download that shares it.
/// A limit of `0` means unlimited.
#[derive(Debug)]
pub struct RateLimiter {
    bytes_per_sec: AtomicU64,
    /// Time at which the bucket will have paid for everything granted so far.
    next_free: Mutex<Instant>,
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self::new(0)
    }
}

impl RateLimiter {
    pub fn new(bytes_per_sec: u64) -> Self {
        Self { bytes_per_sec: AtomicU64::new(bytes_per_sec), next_free: Mutex::new(Instant::now()) }
    }

    pub fn set_limit(&self, bytes_per_sec: u64) {
        self.bytes_per_sec.store(bytes_per_sec, Ordering::Relaxed);
        if bytes_per_sec == 0
            && let Ok(mut t) = self.next_free.lock()
        {
            *t = Instant::now();
        }
    }

    pub fn limit(&self) -> u64 {
        self.bytes_per_sec.load(Ordering::Relaxed)
    }

    /// How long the caller must wait before it may use `bytes` more bytes.
    fn reserve(&self, bytes: u64) -> Duration {
        let rate = self.limit();
        if rate == 0 || bytes == 0 {
            return Duration::ZERO;
        }
        let cost = Duration::from_secs_f64(bytes as f64 / rate as f64);
        let Ok(mut next) = self.next_free.lock() else { return Duration::ZERO };
        let now = Instant::now();
        // Allow a short burst so small reads do not each pay a timer wake-up.
        let start = (*next).max(now.checked_sub(Duration::from_millis(50)).unwrap_or(now));
        *next = start + cost;
        start.saturating_duration_since(now)
    }

    /// Waits until `bytes` may be consumed.
    pub async fn acquire(&self, bytes: u64) {
        let wait = self.reserve(bytes);
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unlimited_never_waits() {
        let l = RateLimiter::new(0);
        let t = Instant::now();
        for _ in 0..1000 {
            l.acquire(1_000_000).await;
        }
        assert!(t.elapsed() < Duration::from_millis(200));
    }

    #[tokio::test]
    async fn limit_slows_the_caller_down() {
        let l = RateLimiter::new(200_000); // 200 KB/s
        let t = Instant::now();
        for _ in 0..4 {
            l.acquire(50_000).await; // 200 KB total, so about one second
        }
        let e = t.elapsed();
        assert!(e >= Duration::from_millis(600), "too fast: {e:?}");
        assert!(e < Duration::from_millis(2500), "too slow: {e:?}");
    }

    #[tokio::test]
    async fn limit_can_be_lifted_while_running() {
        let l = RateLimiter::new(10_000);
        l.acquire(10_000).await;
        l.set_limit(0);
        let t = Instant::now();
        l.acquire(50_000_000).await;
        assert!(t.elapsed() < Duration::from_millis(300));
    }
}
