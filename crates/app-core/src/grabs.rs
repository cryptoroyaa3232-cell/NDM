//! Running site grabs, for the UI to start, poll, cancel and turn into downloads.
//!
//! A grab runs in the background on the app's runtime; the UI asks for its status every half second and, when it is
//! done, for the list of files. Both the desktop app and Android use this same registry.

use crate::error::AppError;
use nova_download_core::{CancellationToken, Downloader};
use nova_site_grabber::{FoundFile, GrabOptions, GrabOutcome, GrabProgress, ProgressSnapshot, StopReason, grab};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Finished grabs kept around for the UI to read; older ones are dropped.
const KEEP: usize = 8;

struct Entry {
    started: u64,
    /// Host of the start page: the sub-folder its files are saved into.
    site: String,
    progress: Arc<GrabProgress>,
    token: CancellationToken,
    outcome: Mutex<Option<Result<GrabOutcome, AppError>>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GrabStatus {
    pub id: String,
    /// `running`, `done`, `cancelled` or `failed`.
    pub state: &'static str,
    pub progress: ProgressSnapshot,
    pub error: Option<AppError>,
    /// Filled once the walk has ended.
    pub summary: Option<GrabSummary>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GrabSummary {
    pub files: usize,
    pub pages_visited: u32,
    pub errors: u32,
    pub blocked_by_robots: u32,
    pub stop: StopReason,
}

pub struct Grabs {
    handle: tokio::runtime::Handle,
    items: Mutex<HashMap<String, Arc<Entry>>>,
    counter: AtomicU64,
}

impl Grabs {
    pub fn new(handle: tokio::runtime::Handle) -> Self {
        Self { handle, items: Mutex::new(HashMap::new()), counter: AtomicU64::new(1) }
    }

    fn entry(&self, id: &str) -> Option<Arc<Entry>> {
        self.items.lock().ok().and_then(|m| m.get(id).cloned())
    }

    /// Starts a walk and returns its id.
    pub fn start(&self, downloader: Arc<Downloader>, options: GrabOptions) -> Result<String, AppError> {
        let mut options = options.sanitized();
        // Only the app decides what is sent along with a request; the UI cannot add headers.
        options.headers.clear();
        let parsed = url::Url::parse(&options.start_url).map_err(|_| AppError::other("invalid_url", "invalid URL"))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(AppError::other("invalid_url", "only http and https links can be walked"));
        }
        let n = self.counter.fetch_add(1, Ordering::Relaxed);
        let id = format!("g{n}");
        let entry = Arc::new(Entry {
            started: n,
            site: parsed.host_str().unwrap_or_default().to_string(),
            progress: Arc::new(GrabProgress::default()),
            token: CancellationToken::new(),
            outcome: Mutex::new(None),
        });
        {
            let mut items = self.items.lock().map_err(|_| AppError::other("internal", "state poisoned"))?;
            if items.len() >= KEEP {
                // Drop the oldest finished grab; running ones are never dropped.
                let oldest = items
                    .iter()
                    .filter(|(_, e)| e.outcome.lock().is_ok_and(|o| o.is_some()))
                    .min_by_key(|(_, e)| e.started)
                    .map(|(k, _)| k.clone());
                if let Some(k) = oldest {
                    items.remove(&k);
                }
            }
            items.insert(id.clone(), Arc::clone(&entry));
        }
        self.handle.spawn(async move {
            let result = grab(&downloader, &options, &entry.token, &entry.progress)
                .await
                .map_err(|e| AppError::other("grab_failed", e.to_string()));
            if let Ok(mut slot) = entry.outcome.lock() {
                *slot = Some(result);
            }
        });
        Ok(id)
    }

    pub fn status(&self, id: &str) -> Option<GrabStatus> {
        let e = self.entry(id)?;
        let outcome = e.outcome.lock().ok()?;
        let (state, error, summary) = match outcome.as_ref() {
            None => ("running", None, None),
            Some(Err(err)) => ("failed", Some(err.clone()), None),
            Some(Ok(o)) => (
                if o.stop == StopReason::Cancelled { "cancelled" } else { "done" },
                None,
                Some(GrabSummary {
                    files: o.files.len(),
                    pages_visited: o.pages_visited,
                    errors: o.errors,
                    blocked_by_robots: o.blocked_by_robots,
                    stop: o.stop,
                }),
            ),
        };
        Some(GrabStatus { id: id.to_string(), state, progress: e.progress.snapshot(), error, summary })
    }

    /// The files of a finished (or cancelled) walk.
    pub fn files(&self, id: &str) -> Option<Vec<FoundFile>> {
        let e = self.entry(id)?;
        let outcome = e.outcome.lock().ok()?;
        outcome.as_ref().and_then(|r| r.as_ref().ok()).map(|o| o.files.clone())
    }

    /// Host of the walk's start page.
    pub fn site(&self, id: &str) -> Option<String> {
        self.entry(id).map(|e| e.site.clone())
    }

    pub fn cancel(&self, id: &str) {
        if let Some(e) = self.entry(id) {
            e.token.cancel();
        }
    }

    pub fn forget(&self, id: &str) {
        self.cancel(id);
        if let Ok(mut m) = self.items.lock() {
            m.remove(id);
        }
    }
}
