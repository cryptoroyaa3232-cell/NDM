//! The download API without any JNI types, so it can be tested on a normal computer.
//! Every function returns a small JSON string; Kotlin parses it with `org.json`.

use nova_download_core::{CancellationToken, DownloadError, DownloadOptions, Downloader, DownloaderConfig, Progress};
use serde_json::json;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};

pub struct Core {
    runtime: tokio::runtime::Runtime,
    downloader: Downloader,
}

/// One running download: a cancel switch and the progress the UI polls.
pub struct Task {
    cancel: CancellationToken,
    done: AtomicU64,
    /// -1 while the size is unknown.
    total: AtomicI64,
}

#[derive(Default)]
pub struct Request<'a> {
    pub url: &'a str,
    pub dest: &'a str,
    pub connections: u32,
    pub referer: Option<&'a str>,
    pub user_agent: Option<&'a str>,
    pub cookie: Option<&'a str>,
}

impl Task {
    pub fn new() -> Self {
        Self { cancel: CancellationToken::new(), done: AtomicU64::new(0), total: AtomicI64::new(-1) }
    }

    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// `(downloaded bytes, total bytes or -1)`.
    pub fn progress(&self) -> (i64, i64) {
        (self.done.load(Ordering::Relaxed).min(i64::MAX as u64) as i64, self.total.load(Ordering::Relaxed))
    }
}

impl Default for Task {
    fn default() -> Self {
        Self::new()
    }
}

fn code_of(e: &DownloadError) -> &'static str {
    match e {
        DownloadError::Cancelled => "cancelled",
        DownloadError::BlockedHost(_) | DownloadError::InvalidUrl(_) | DownloadError::ProxyUnverifiable(_) => "blocked",
        DownloadError::Integrity(_) | DownloadError::SourceChanged(_) => "integrity",
        DownloadError::Io(_) | DownloadError::DestinationExists(_) => "io",
        DownloadError::Network(_) | DownloadError::HttpStatus { .. } | DownloadError::Truncated { .. } => "network",
        _ => "other",
    }
}

fn failure(e: &DownloadError) -> String {
    json!({ "ok": false, "code": code_of(e), "message": e.to_string() }).to_string()
}

fn headers_of(r: &Request) -> Vec<(String, String)> {
    let mut v = Vec::new();
    for (name, value) in [("Referer", r.referer), ("User-Agent", r.user_agent), ("Cookie", r.cookie)] {
        if let Some(value) = value.filter(|v| !v.is_empty()) {
            v.push((name.to_string(), value.to_string()));
        }
    }
    v
}

impl Core {
    pub fn new(allow_private_hosts: bool) -> Result<Self, String> {
        nova_download_core::init_tls();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let downloader = Downloader::new(DownloaderConfig { allow_private_hosts, ..Default::default() })
            .map_err(|e| e.to_string())?;
        Ok(Self { runtime, downloader })
    }

    pub fn set_timeouts(&self, connect_secs: u64, read_secs: u64) -> Result<(), String> {
        self.downloader.set_timeouts(connect_secs, read_secs).map_err(|e| e.to_string())
    }

    pub fn set_rate_limit(&self, bytes_per_sec: u64) {
        self.downloader.set_rate_limit(bytes_per_sec);
    }

    /// File name, size and resume support of a link: `{ok, name, size, resumable}` (size is -1 if unknown).
    pub fn probe(&self, req: &Request) -> String {
        let opts = DownloadOptions { headers: headers_of(req), ..Default::default() };
        match self.runtime.block_on(self.downloader.probe(req.url, &opts)) {
            Ok(p) => json!({
                "ok": true,
                "name": p.suggested_filename,
                "size": p.total.map_or(-1, |t| t.min(i64::MAX as u64) as i64),
                "resumable": p.accepts_ranges,
            })
            .to_string(),
            Err(e) => failure(&e),
        }
    }

    /// Blocks until the file is complete and verified. Call it from a worker thread.
    pub fn download(&self, task: &Arc<Task>, req: &Request) -> String {
        let progress_task = Arc::clone(task);
        let opts = DownloadOptions {
            connections: req.connections.clamp(1, 16) as usize,
            headers: headers_of(req),
            progress: Some(Arc::new(move |p: Progress| {
                progress_task.done.store(p.downloaded, Ordering::Relaxed);
                progress_task.total.store(p.total.map_or(-1, |t| t.min(i64::MAX as u64) as i64), Ordering::Relaxed);
            })),
            ..Default::default()
        };
        match self.runtime.block_on(self.downloader.download(req.url, Path::new(req.dest), &opts, &task.cancel)) {
            Ok(_) => {
                // The last progress callback may be throttled away: report the true end.
                let (done, total) = task.progress();
                if total >= 0 && done < total {
                    task.done.store(total as u64, Ordering::Relaxed);
                }
                json!({ "ok": true }).to_string()
            }
            Err(e) => failure(&e),
        }
    }
}

/// `{ok:false, code:"panic"}` for a panic that was caught at the boundary.
pub fn panic_reply() -> String {
    json!({ "ok": false, "code": "panic", "message": "internal error" }).to_string()
}
