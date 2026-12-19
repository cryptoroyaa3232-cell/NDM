use std::time::Duration;
use tokio::sync::Mutex;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

/// Spaces out requests to one service so a batch never hammers it (and never
/// gets the user's account rate-limited).
pub struct RateGate {
    min_interval: Duration,
    last: Mutex<Option<Instant>>,
}

impl RateGate {
    pub fn new(min_interval: Duration) -> Self {
        Self { min_interval, last: Mutex::new(None) }
    }

    /// Waits until a request may start. Returns false if cancelled first.
    pub async fn wait(&self, cancel: &CancellationToken) -> bool {
        let mut last = self.last.lock().await;
        if let Some(prev) = *last {
            let ready = prev + self.min_interval;
            if ready > Instant::now() {
                tokio::select! {
                    _ = cancel.cancelled() => return false,
                    _ = tokio::time::sleep_until(ready) => {}
                }
            }
        }
        *last = Some(Instant::now());
        true
    }
}

impl Default for RateGate {
    fn default() -> Self {
        Self::new(Duration::from_millis(1500))
    }
}
