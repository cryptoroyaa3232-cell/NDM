//! Site adapters: each interprets one service's media structure and returns
//! standard [`MediaInfo`]. Adapters never download, mux or validate; the engine
//! does. A broken adapter can be disabled without touching anything else.

use crate::error::MediaError;
use crate::types::MediaInfo;
use async_trait::async_trait;
use nova_ytdlp_bridge::{CookieFile, YtDlp};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;
use url::Url;

#[derive(Clone)]
pub struct AdapterContext {
    pub ytdlp: Option<Arc<YtDlp>>,
    /// Present only when the user explicitly consented to authenticated access.
    pub cookies: Option<Arc<CookieFile>>,
    pub cancel: CancellationToken,
}

#[async_trait]
pub trait SiteAdapter: Send + Sync {
    fn id(&self) -> &'static str;
    fn version(&self) -> &'static str;
    fn can_handle(&self, url: &Url) -> bool;
    async fn inspect(&self, url: &Url, ctx: &AdapterContext) -> Result<MediaInfo, MediaError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdapterStatus {
    Active,
    /// Repeated extractor failures; still tried, but flagged in the UI.
    Degraded(String),
    Disabled,
}

struct Entry {
    adapter: Arc<dyn SiteAdapter>,
    enabled: AtomicBool,
    failures: AtomicU32,
    last_error: Mutex<Option<String>>,
}

const DEGRADED_AFTER: u32 = 3;

#[derive(Default)]
pub struct AdapterRegistry {
    entries: Vec<Entry>,
}

impl AdapterRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns a registry where `first`'s adapters are consulted before ours.
    pub fn into_prepended(mut self, mut first: AdapterRegistry) -> AdapterRegistry {
        first.entries.append(&mut self.entries);
        first
    }

    pub fn register(&mut self, adapter: Arc<dyn SiteAdapter>) {
        self.entries.push(Entry {
            adapter,
            enabled: AtomicBool::new(true),
            failures: AtomicU32::new(0),
            last_error: Mutex::new(None),
        });
    }

    fn entry(&self, id: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.adapter.id() == id)
    }

    /// Kill-switch for one adapter. Returns false for unknown ids.
    pub fn set_enabled(&self, id: &str, enabled: bool) -> bool {
        self.entry(id).map(|e| e.enabled.store(enabled, Ordering::Relaxed)).is_some()
    }

    pub fn status(&self, id: &str) -> Option<AdapterStatus> {
        let e = self.entry(id)?;
        Some(if !e.enabled.load(Ordering::Relaxed) {
            AdapterStatus::Disabled
        } else if e.failures.load(Ordering::Relaxed) >= DEGRADED_AFTER {
            AdapterStatus::Degraded(e.last_error.lock().ok().and_then(|g| g.clone()).unwrap_or_default())
        } else {
            AdapterStatus::Active
        })
    }

    pub fn list(&self) -> Vec<(&'static str, &'static str, AdapterStatus)> {
        self.entries
            .iter()
            .filter_map(|e| Some((e.adapter.id(), e.adapter.version(), self.status(e.adapter.id())?)))
            .collect()
    }

    pub fn find(&self, url: &Url) -> Option<Arc<dyn SiteAdapter>> {
        self.entries.iter().find(|e| e.adapter.can_handle(url)).map(|e| Arc::clone(&e.adapter))
    }

    /// Routes `url` to its adapter. `Ok(None)` means no adapter claims it.
    pub async fn inspect(&self, url: &Url, ctx: &AdapterContext) -> Result<Option<MediaInfo>, MediaError> {
        let Some(entry) = self.entries.iter().find(|e| e.adapter.can_handle(url)) else { return Ok(None) };
        if !entry.enabled.load(Ordering::Relaxed) {
            return Err(MediaError::UnsupportedSource);
        }
        match entry.adapter.inspect(url, ctx).await {
            Ok(info) => {
                entry.failures.store(0, Ordering::Relaxed);
                Ok(Some(info))
            }
            Err(e @ MediaError::ExtractorBroken(_)) => {
                entry.failures.fetch_add(1, Ordering::Relaxed);
                if let Ok(mut g) = entry.last_error.lock() {
                    *g = Some(e.to_string());
                }
                Err(e)
            }
            // Login, private, rate-limit etc. describe the content, not the adapter's health.
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Flaky(bool);

    #[async_trait]
    impl SiteAdapter for Flaky {
        fn id(&self) -> &'static str {
            "flaky"
        }
        fn version(&self) -> &'static str {
            "1"
        }
        fn can_handle(&self, url: &Url) -> bool {
            url.host_str() == Some("flaky.test")
        }
        async fn inspect(&self, _: &Url, _: &AdapterContext) -> Result<MediaInfo, MediaError> {
            if self.0 {
                Err(MediaError::ExtractorBroken("layout changed".into()))
            } else {
                Err(MediaError::LoginRequired)
            }
        }
    }

    fn ctx() -> AdapterContext {
        AdapterContext { ytdlp: None, cookies: None, cancel: CancellationToken::new() }
    }

    #[tokio::test]
    async fn repeated_extractor_failures_degrade_the_adapter() {
        let mut r = AdapterRegistry::new();
        r.register(Arc::new(Flaky(true)));
        let u = Url::parse("https://flaky.test/x").unwrap();
        for _ in 0..3 {
            assert!(r.inspect(&u, &ctx()).await.is_err());
        }
        assert!(matches!(r.status("flaky"), Some(AdapterStatus::Degraded(_))));
    }

    #[tokio::test]
    async fn content_errors_do_not_count_against_adapter_health() {
        let mut r = AdapterRegistry::new();
        r.register(Arc::new(Flaky(false)));
        let u = Url::parse("https://flaky.test/x").unwrap();
        for _ in 0..5 {
            assert!(matches!(r.inspect(&u, &ctx()).await, Err(MediaError::LoginRequired)));
        }
        assert_eq!(r.status("flaky"), Some(AdapterStatus::Active));
    }

    #[tokio::test]
    async fn kill_switch_disables_without_affecting_others() {
        let mut r = AdapterRegistry::new();
        r.register(Arc::new(Flaky(false)));
        assert!(r.set_enabled("flaky", false));
        let u = Url::parse("https://flaky.test/x").unwrap();
        assert!(matches!(r.inspect(&u, &ctx()).await, Err(MediaError::UnsupportedSource)));
        assert_eq!(r.status("flaky"), Some(AdapterStatus::Disabled));
        let other = Url::parse("https://other.test/x").unwrap();
        assert!(r.inspect(&other, &ctx()).await.unwrap().is_none());
        assert!(!r.set_enabled("nope", true));
    }
}
