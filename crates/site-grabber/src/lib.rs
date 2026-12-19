//! Site grabber ("spider"): walks a site from a start page and lists the files it links to.
//!
//! It only *finds* files; downloading them is the queue's job. The walk is breadth first, bounded in depth, pages
//! and files, polite (a pause between requests, `robots.txt` honoured by default) and stays where the user told it
//! to: one folder, one host, one site with its sub-domains, or anywhere.

mod classify;
mod html;
mod robots;

pub use classify::{extension, kind_of};
pub use html::{Link, extract_links};
pub use robots::Robots;

use futures_util::StreamExt;
use nova_download_core::Downloader;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use url::Url;

/// Pages bigger than this are not read (a link list never needs more).
const MAX_PAGE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_ROBOTS_BYTES: u64 = 512 * 1024;
const AGENT: &str = "nova";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// Only pages inside the folder of the start page.
    Folder,
    /// Any page of the start page's host.
    #[default]
    Host,
    /// The host and its sub-domains (`example.com` also covers `files.example.com`).
    Domain,
    /// Follow links to any site. Combine with a small depth.
    Any,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GrabOptions {
    pub start_url: String,
    /// Link hops from the start page; `0` reads only the start page.
    pub max_depth: u8,
    pub max_pages: u32,
    pub max_files: u32,
    pub scope: Scope,
    /// Only these extensions are listed (lower case, no dot). Empty lists every file except web-page furniture
    /// (style sheets, scripts, fonts…).
    pub extensions: Vec<String>,
    /// List files that live on other hosts than the page that links to them (images on a CDN, say).
    pub files_any_host: bool,
    pub respect_robots: bool,
    /// Pause before every page request, in milliseconds.
    pub delay_ms: u64,
    /// Pages fetched at the same time.
    pub concurrency: u8,
    /// Extra request headers (cookies for a site the user is signed in to, for example).
    pub headers: Vec<(String, String)>,
}

impl Default for GrabOptions {
    fn default() -> Self {
        Self {
            start_url: String::new(),
            max_depth: 2,
            max_pages: 200,
            max_files: 5_000,
            scope: Scope::Host,
            extensions: Vec::new(),
            files_any_host: true,
            respect_robots: true,
            delay_ms: 250,
            concurrency: 3,
            headers: Vec::new(),
        }
    }
}

impl GrabOptions {
    /// Forces every number into a range that cannot hammer a server or exhaust memory.
    pub fn sanitized(mut self) -> Self {
        self.start_url = self.start_url.trim().to_string();
        self.max_depth = self.max_depth.min(8);
        self.max_pages = self.max_pages.clamp(1, 5_000);
        self.max_files = self.max_files.clamp(1, 50_000);
        self.delay_ms = self.delay_ms.min(10_000);
        self.concurrency = self.concurrency.clamp(1, 8);
        self.extensions = self
            .extensions
            .iter()
            .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
            .filter(|e| !e.is_empty() && e.len() <= 10 && e.chars().all(|c| c.is_ascii_alphanumeric()))
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        self.extensions.sort();
        self
    }
}

#[derive(Debug, thiserror::Error)]
pub enum GrabError {
    #[error("invalid start address")]
    InvalidUrl,
    #[error("only http and https addresses can be walked")]
    UnsupportedScheme,
}

/// One file the walk found.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FoundFile {
    pub url: String,
    pub name: String,
    /// Lower-case extension, empty when the address has none.
    pub ext: String,
    /// `image`, `video`, `audio`, `archive`, `document`, `program` or `other`.
    pub kind: String,
    /// The page the link was found on (sent as the Referer when the file is downloaded).
    pub page: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    Finished,
    MaxPages,
    MaxFiles,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GrabOutcome {
    pub files: Vec<FoundFile>,
    pub pages_visited: u32,
    /// Pages that could not be read (errors, timeouts).
    pub errors: u32,
    /// Pages left alone because `robots.txt` asks crawlers to stay away.
    pub blocked_by_robots: u32,
    pub stop: StopReason,
}

/// Live counters; the UI polls them while the walk runs.
#[derive(Default)]
pub struct GrabProgress {
    pages_visited: AtomicU32,
    pages_queued: AtomicU32,
    files_found: AtomicU32,
    errors: AtomicU32,
    current: Mutex<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProgressSnapshot {
    pub pages_visited: u32,
    pub pages_queued: u32,
    pub files_found: u32,
    pub errors: u32,
    pub current: String,
}

impl GrabProgress {
    pub fn snapshot(&self) -> ProgressSnapshot {
        ProgressSnapshot {
            pages_visited: self.pages_visited.load(Ordering::Relaxed),
            pages_queued: self.pages_queued.load(Ordering::Relaxed),
            files_found: self.files_found.load(Ordering::Relaxed),
            errors: self.errors.load(Ordering::Relaxed),
            current: self.current.lock().map(|c| c.clone()).unwrap_or_default(),
        }
    }
    fn set_current(&self, url: &Url) {
        if let Ok(mut c) = self.current.lock() {
            *c = url.to_string();
        }
    }
}

fn scope_allows(start: &Url, url: &Url, scope: Scope) -> bool {
    let same_host =
        |a: &Url, b: &Url| a.host_str() == b.host_str() && a.port_or_known_default() == b.port_or_known_default();
    match scope {
        Scope::Any => true,
        Scope::Host => same_host(start, url),
        Scope::Folder => {
            let dir = &start.path()[..start.path().rfind('/').map_or(0, |i| i + 1)];
            same_host(start, url) && url.path().starts_with(dir)
        }
        Scope::Domain => {
            let (Some(a), Some(b)) = (start.host_str(), url.host_str()) else { return false };
            let root = a.strip_prefix("www.").unwrap_or(a);
            b == root || b == a || b.ends_with(&format!(".{root}"))
        }
    }
}

fn file_wanted(ext: &str, resource: bool, filter: &[String]) -> bool {
    if filter.is_empty() {
        // Embedded media without a recognisable extension (`/image?id=3`) are still files.
        return (resource && ext.is_empty()) || (!ext.is_empty() && !classify::is_noise(ext));
    }
    filter.iter().any(|e| e == ext)
}

fn path_and_query(url: &Url) -> String {
    match url.query() {
        Some(q) => format!("{}?{q}", url.path()),
        None => url.path().to_string(),
    }
}

struct Fetched {
    url: Url,
    depth: u8,
    referer: String,
    result: Page,
}

enum Page {
    Html {
        final_url: Url,
        body: String,
    },
    /// The address serves a file, not a page.
    File {
        final_url: Url,
    },
    Blocked,
    Failed,
    Cancelled,
}

#[derive(Default)]
struct RobotsCache {
    by_host: tokio::sync::Mutex<HashMap<String, Arc<Robots>>>,
}

impl RobotsCache {
    async fn for_url(&self, dl: &Downloader, url: &Url, headers: &[(String, String)]) -> Arc<Robots> {
        let Some(host) = url.host_str() else { return Arc::new(Robots::allow_all()) };
        let key = format!("{}://{}:{}", url.scheme(), host, url.port_or_known_default().unwrap_or(0));
        let mut map = self.by_host.lock().await;
        if let Some(r) = map.get(&key) {
            return Arc::clone(r);
        }
        let robots_url = url.join("/robots.txt").map(|u| u.to_string()).unwrap_or_default();
        let parsed = match dl.fetch_bytes(&robots_url, headers, MAX_ROBOTS_BYTES).await {
            Ok(b) => Robots::parse(&String::from_utf8_lossy(&b), AGENT),
            // No robots.txt (or an unreadable one) is not a prohibition.
            Err(_) => Robots::allow_all(),
        };
        let parsed = Arc::new(parsed);
        map.insert(key, Arc::clone(&parsed));
        parsed
    }
}

/// Walks the site and returns what it found. Cancelling returns what was found so far.
pub async fn grab(
    dl: &Downloader,
    options: &GrabOptions,
    cancel: &CancellationToken,
    progress: &GrabProgress,
) -> Result<GrabOutcome, GrabError> {
    let opts = options.clone().sanitized();
    let start = Url::parse(&opts.start_url).map_err(|_| GrabError::InvalidUrl)?;
    if !matches!(start.scheme(), "http" | "https") || start.host_str().is_none() {
        return Err(GrabError::UnsupportedScheme);
    }
    let robots = RobotsCache::default();
    let mut seen_pages: HashSet<String> = HashSet::new();
    let mut seen_files: HashSet<String> = HashSet::new();
    let mut files: Vec<FoundFile> = Vec::new();
    let mut frontier: Vec<(Url, u8, String)> = vec![(start.clone(), 0, String::new())];
    seen_pages.insert(start.to_string());
    progress.pages_queued.store(1, Ordering::Relaxed);
    let (mut visited, mut errors, mut blocked) = (0u32, 0u32, 0u32);
    let mut stop = StopReason::Finished;

    'levels: while !frontier.is_empty() {
        let room = (opts.max_pages - visited) as usize;
        if room == 0 {
            stop = StopReason::MaxPages;
            break;
        }
        let mut batch = std::mem::take(&mut frontier);
        if batch.len() > room {
            batch.truncate(room);
            stop = StopReason::MaxPages;
        }
        let robots = &robots;
        let opts_ref = &opts;
        let mut results = futures_util::stream::iter(batch)
            .map(|(url, depth, referer)| async move {
                let result = fetch_one(dl, opts_ref, robots, cancel, progress, &url).await;
                Fetched { url, depth, referer, result }
            })
            .buffer_unordered(opts.concurrency as usize);
        while let Some(done) = results.next().await {
            if cancel.is_cancelled() {
                stop = StopReason::Cancelled;
                break 'levels;
            }
            let Fetched { url, depth, referer, result } = done;
            let (page_url, body) = match result {
                Page::Html { final_url, body } => (final_url, body),
                Page::File { final_url } => {
                    visited += 1;
                    progress.pages_visited.store(visited, Ordering::Relaxed);
                    let ext = classify::extension(&final_url);
                    if file_wanted(&ext, true, &opts.extensions) && seen_files.insert(final_url.to_string()) {
                        let page = if referer.is_empty() { url.to_string() } else { referer };
                        push_file(&mut files, &final_url, &ext, &page);
                        progress.files_found.store(files.len() as u32, Ordering::Relaxed);
                    }
                    continue;
                }
                Page::Blocked => {
                    blocked += 1;
                    continue;
                }
                Page::Failed => {
                    errors += 1;
                    visited += 1;
                    progress.errors.store(errors, Ordering::Relaxed);
                    progress.pages_visited.store(visited, Ordering::Relaxed);
                    continue;
                }
                Page::Cancelled => {
                    stop = StopReason::Cancelled;
                    break 'levels;
                }
            };
            visited += 1;
            progress.pages_visited.store(visited, Ordering::Relaxed);
            for link in extract_links(&body, &page_url) {
                let ext = classify::extension(&link.url);
                let is_file = link.resource || !classify::is_page_like(&link.url);
                if is_file {
                    if !file_wanted(&ext, link.resource, &opts.extensions) {
                        continue;
                    }
                    if !opts.files_any_host && !scope_allows(&start, &link.url, Scope::Host) {
                        continue;
                    }
                    if seen_files.insert(link.url.to_string()) {
                        if files.len() as u32 >= opts.max_files {
                            stop = StopReason::MaxFiles;
                            break 'levels;
                        }
                        push_file(&mut files, &link.url, &ext, page_url.as_str());
                        progress.files_found.store(files.len() as u32, Ordering::Relaxed);
                    }
                } else if depth < opts.max_depth
                    && scope_allows(&start, &link.url, opts.scope)
                    && seen_pages.insert(link.url.to_string())
                {
                    progress.pages_queued.fetch_add(1, Ordering::Relaxed);
                    frontier.push((link.url, depth + 1, page_url.to_string()));
                }
            }
        }
    }
    if cancel.is_cancelled() {
        stop = StopReason::Cancelled;
    }
    progress.files_found.store(files.len() as u32, Ordering::Relaxed);
    Ok(GrabOutcome { files, pages_visited: visited, errors, blocked_by_robots: blocked, stop })
}

fn push_file(files: &mut Vec<FoundFile>, url: &Url, ext: &str, page: &str) {
    files.push(FoundFile {
        url: url.to_string(),
        name: classify::file_name(url),
        ext: ext.to_string(),
        kind: classify::kind_of(ext).to_string(),
        page: page.to_string(),
    });
}

async fn fetch_one(
    dl: &Downloader,
    opts: &GrabOptions,
    robots: &RobotsCache,
    cancel: &CancellationToken,
    progress: &GrabProgress,
    url: &Url,
) -> Page {
    if cancel.is_cancelled() {
        return Page::Cancelled;
    }
    let mut delay = Duration::from_millis(opts.delay_ms);
    if opts.respect_robots {
        let r = robots.for_url(dl, url, &opts.headers).await;
        if !r.allowed(&path_and_query(url)) {
            return Page::Blocked;
        }
        if let Some(secs) = r.crawl_delay_secs {
            delay = delay.max(Duration::from_secs_f32(secs.min(30.0)));
        }
    }
    tokio::select! {
        () = cancel.cancelled() => return Page::Cancelled,
        () = tokio::time::sleep(delay) => {}
    }
    progress.set_current(url);
    let fetched = tokio::select! {
        () = cancel.cancelled() => return Page::Cancelled,
        r = dl.fetch_page(url.as_str(), &opts.headers, MAX_PAGE_BYTES) => r,
    };
    match fetched {
        Ok(p) if p.is_html => {
            Page::Html { final_url: p.final_url, body: String::from_utf8_lossy(&p.body).into_owned() }
        }
        Ok(p) => Page::File { final_url: p.final_url },
        Err(_) => Page::Failed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn scopes() {
        let start = u("https://www.example.com/docs/guide/index.html");
        assert!(scope_allows(&start, &u("https://www.example.com/docs/guide/a.html"), Scope::Folder));
        assert!(!scope_allows(&start, &u("https://www.example.com/docs/other.html"), Scope::Folder));
        assert!(scope_allows(&start, &u("https://www.example.com/blog/"), Scope::Host));
        assert!(!scope_allows(&start, &u("https://files.example.com/"), Scope::Host));
        assert!(scope_allows(&start, &u("https://files.example.com/"), Scope::Domain));
        assert!(scope_allows(&start, &u("http://example.com/"), Scope::Domain));
        assert!(!scope_allows(&start, &u("https://notexample.com/"), Scope::Domain));
        assert!(!scope_allows(&start, &u("https://evil.example.com.attacker.net/"), Scope::Domain));
        assert!(scope_allows(&start, &u("https://anything.org/"), Scope::Any));
    }

    #[test]
    fn extension_filter_and_noise() {
        assert!(file_wanted("zip", false, &[]));
        assert!(!file_wanted("css", false, &[]));
        assert!(!file_wanted("", false, &[]));
        assert!(file_wanted("", true, &[]));
        assert!(file_wanted("css", false, &["css".into()]));
        assert!(!file_wanted("zip", false, &["pdf".into()]));
    }

    #[test]
    fn options_are_clamped_and_extensions_normalised() {
        let o = GrabOptions {
            max_depth: 99,
            max_pages: 0,
            max_files: 0,
            delay_ms: 999_999,
            concurrency: 0,
            extensions: vec![".PDF".into(), "pdf".into(), " Zip ".into(), "bad ext!".into(), "".into()],
            ..Default::default()
        }
        .sanitized();
        assert_eq!((o.max_depth, o.max_pages, o.max_files, o.delay_ms, o.concurrency), (8, 1, 1, 10_000, 1));
        assert_eq!(o.extensions, vec!["pdf".to_string(), "zip".to_string()]);
    }
}
