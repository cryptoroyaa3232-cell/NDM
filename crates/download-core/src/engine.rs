use crate::error::DownloadError;
use crate::filename::suggest_filename;
use crate::limiter::RateLimiter;
use crate::proxy_auth::{ProxyAuth, ProxyAuthProvider};
use crate::routes::{MultipathOptions, Route, RouteTable, SessionStats};
use crate::state::{self, Saved, SourceIdentity, state_path, temp_path};
use crate::url_policy::{self, GuardedResolver, Lookup, ProxyDnsPolicy, SystemLookup};
use crate::writer::{self, Block, WriterSetup};
use bytes::Bytes;
use futures_util::StreamExt;
use nova_integrity::{ByteRange, FinalizeOptions, RangeSet, finalize};
use reqwest::header::{self, HeaderMap, HeaderName, HeaderValue};
use reqwest::{Client, Response, StatusCode, redirect};
use std::collections::VecDeque;
use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use url::Url;

#[derive(Debug, Clone, Copy)]
pub struct Progress {
    pub downloaded: u64,
    pub total: Option<u64>,
}

pub type ProgressFn = Arc<dyn Fn(Progress) + Send + Sync>;

#[derive(Clone)]
pub struct DownloaderConfig {
    pub user_agent: String,
    /// Allow loopback/private destinations. Off by default (SSRF defence).
    pub allow_private_hosts: bool,
    pub connect_timeout: Duration,
    /// Max time without receiving bytes.
    pub read_timeout: Duration,
    /// Explicit proxy (`http://`, `https://`, `socks5://`, `socks5h://`); `None` uses the system proxy.
    pub proxy: Option<String>,
    /// What to do with a proxy that resolves destination names itself (`http://`, `https://`, `socks5h://`).
    /// Refuses domain destinations by default: NDM cannot prove where such a proxy will connect.
    pub proxy_dns: ProxyDnsPolicy,
}

impl Default for DownloaderConfig {
    fn default() -> Self {
        Self {
            user_agent: format!("Nova/{}", env!("CARGO_PKG_VERSION")),
            allow_private_hosts: false,
            connect_timeout: Duration::from_secs(15),
            read_timeout: Duration::from_secs(30),
            proxy: None,
            proxy_dns: ProxyDnsPolicy::FailClosed,
        }
    }
}

/// Most simultaneous connections for one file.
pub const MAX_CONNECTIONS: usize = 32;

/// Explicit sizes are honoured (minimum 64 KiB); `0` means automatic:
/// about four chunks per connection, between 512 KiB and 16 MiB.
pub(crate) fn chunk_size_for(requested: u64, missing_total: u64, connections: usize) -> u64 {
    if requested > 0 {
        return requested.max(64 * 1024);
    }
    (missing_total / (connections as u64 * 4).max(1)).clamp(512 * 1024, 16 * 1024 * 1024)
}

#[derive(Clone)]
pub struct DownloadOptions {
    pub connections: usize,
    /// Bytes per range request. `0` picks a size automatically so every
    /// connection gets several chunks and none is left idle at the end.
    pub chunk_size: u64,
    pub headers: Vec<(String, String)>,
    /// Hash from a trustworthy source only; a hash served by the same
    /// unauthenticated origin does not prove authenticity.
    pub expected_sha256: Option<String>,
    pub overwrite: bool,
    pub max_retries: u32,
    pub retry_base_delay: Duration,
    pub progress: Option<ProgressFn>,
    /// When a connection runs out of work it takes over the back half of the
    /// slowest running chunk instead of going idle (IDM-style dynamic
    /// segmentation). Keeps every connection busy until the very last byte.
    pub dynamic_split: bool,
    /// Use several network routes for this file. `None` (the default) downloads as always.
    pub multipath: Option<MultipathOptions>,
}

impl Default for DownloadOptions {
    fn default() -> Self {
        Self {
            connections: 4,
            chunk_size: 0,
            headers: Vec::new(),
            expected_sha256: None,
            overwrite: false,
            max_retries: 5,
            retry_base_delay: Duration::from_millis(500),
            progress: None,
            dynamic_split: true,
            multipath: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Probe {
    pub final_url: Url,
    pub total: Option<u64>,
    pub accepts_ranges: bool,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub content_type: Option<String>,
    pub suggested_filename: String,
}

/// A page held in memory by [`Downloader::fetch_page`].
#[derive(Debug, Clone)]
pub struct FetchedPage {
    pub final_url: Url,
    pub content_type: Option<String>,
    /// The server called it HTML (or did not say). When `false` the body was not read and is empty: the address
    /// serves a file, not a page.
    pub is_html: bool,
    pub body: Bytes,
}

#[derive(Debug, Clone)]
pub struct DownloadOutcome {
    pub path: PathBuf,
    pub bytes: u64,
    pub resumed: bool,
    pub connections_used: usize,
}

/// Settings that can change while the app runs; every change rebuilds the HTTP client.
#[derive(Clone)]
struct NetCfg {
    proxy: Option<String>,
    user_agent: String,
    connect_timeout: Duration,
    read_timeout: Duration,
}

pub struct Downloader {
    client: RwLock<Client>,
    cfg: DownloaderConfig,
    net: Mutex<NetCfg>,
    limiter: Arc<RateLimiter>,
    lookup: Arc<dyn Lookup>,
    proxy_auth: RwLock<Option<Arc<dyn ProxyAuthProvider>>>,
}

fn header_str(h: &HeaderMap, name: header::HeaderName) -> Option<String> {
    h.get(name).and_then(|v| v.to_str().ok()).map(str::to_owned)
}

/// Parses `bytes a-b/total` (or `bytes */total`).
/// `(first..=last, total)`; either part may be unknown (`*`).
type ContentRange = (Option<(u64, u64)>, Option<u64>);

fn parse_content_range(v: &str) -> Option<ContentRange> {
    let rest = v.trim().strip_prefix("bytes ")?;
    let (range, total) = rest.split_once('/')?;
    let total = if total == "*" { None } else { total.parse().ok() };
    if range == "*" {
        return Some((None, total));
    }
    let (a, b) = range.split_once('-')?;
    Some((Some((a.parse().ok()?, b.parse().ok()?)), total))
}

/// One TCP connection per range request is what makes segmented downloads
/// fast, so HTTP/1.1 is forced: over HTTP/2 every range of one host would be
/// multiplexed onto a single connection and share its speed limit.
fn build_client(
    cfg: &DownloaderConfig,
    net: &NetCfg,
    lookup: &Arc<dyn Lookup>,
    auth: Option<&ProxyAuth>,
) -> Result<Client, DownloadError> {
    let (proxy, user_agent) = (net.proxy.as_deref(), net.user_agent.as_str());
    let allow_private = cfg.allow_private_hosts;
    let proxy_dns = cfg.proxy_dns;
    let remote_dns = proxy.is_some_and(url_policy::proxy_resolves_remotely);
    // Every redirect hop goes through `check_redirect`; the resolver below checks the DNS of each hop again when
    // the connection is made.
    let policy = redirect::Policy::custom(move |attempt| {
        match url_policy::check_redirect(attempt.previous(), attempt.url(), allow_private, remote_dns, proxy_dns) {
            Ok(()) => attempt.follow(),
            Err(e) => attempt.error(e),
        }
    });
    let mut builder = Client::builder()
        .user_agent(user_agent)
        .connect_timeout(net.connect_timeout)
        .read_timeout(net.read_timeout)
        .http1_only()
        .tcp_nodelay(true)
        .tcp_keepalive(Duration::from_secs(30))
        .pool_max_idle_per_host(64)
        .redirect(policy);
    let mut proxy_host = None;
    if let Some(p) = proxy {
        let url = Url::parse(p).map_err(|e| DownloadError::InvalidUrl(format!("bad proxy address: {e}")))?;
        if !matches!(url.scheme(), "http" | "https" | "socks5" | "socks5h") || url.host_str().is_none() {
            return Err(DownloadError::InvalidUrl("proxy must be http://, https://, socks5:// or socks5h://".into()));
        }
        proxy_host = url.host_str().map(str::to_owned);
        let mut proxy =
            reqwest::Proxy::all(p).map_err(|e| DownloadError::InvalidUrl(format!("bad proxy address: {e}")))?;
        if let Some(a) = auth {
            proxy = proxy.basic_auth(&a.username, &a.password);
        }
        builder = builder.proxy(proxy);
    }
    if !allow_private {
        // The resolver that makes the connection is the one that checks the answer: no second, unchecked lookup.
        builder = builder.dns_resolver(Arc::new(GuardedResolver::new(lookup.clone(), proxy_host.as_deref())));
    }
    #[cfg(feature = "bundled-roots")]
    {
        builder = builder.use_preconfigured_tls(bundled_tls_config()?);
    }
    Ok(builder.build()?)
}

#[cfg(feature = "bundled-roots")]
fn bundled_tls_config() -> Result<rustls::ClientConfig, DownloadError> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    // ring has no post-quantum key exchange; see `init_tls`.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    Ok(rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| DownloadError::Protocol(format!("TLS set-up failed: {e}")))?
        .with_root_certificates(roots)
        .with_no_client_auth())
}

impl Downloader {
    pub fn new(cfg: DownloaderConfig) -> Result<Self, DownloadError> {
        Self::with_lookup(cfg, Arc::new(SystemLookup))
    }

    /// Like [`Downloader::new`] with a custom name lookup. Meant for tests that need to control DNS answers; the
    /// answers are subject to the same checks as the system resolver's.
    pub fn with_lookup(cfg: DownloaderConfig, lookup: Arc<dyn Lookup>) -> Result<Self, DownloadError> {
        let net = NetCfg {
            proxy: cfg.proxy.clone(),
            user_agent: cfg.user_agent.clone(),
            connect_timeout: cfg.connect_timeout,
            read_timeout: cfg.read_timeout,
        };
        let client = build_client(&cfg, &net, &lookup, None)?;
        Ok(Self {
            client: RwLock::new(client),
            cfg,
            net: Mutex::new(net),
            limiter: Arc::new(RateLimiter::default()),
            lookup,
            proxy_auth: RwLock::new(None),
        })
    }

    /// The app's HTTP client (proxy, timeouts and TLS roots included), for requests that are not downloads, such
    /// as calls to an AI service. It is replaced when the network settings change, so fetch it for each use.
    pub fn http_client(&self) -> reqwest::Client {
        self.client.read().map(|c| c.clone()).unwrap_or_else(|p| p.into_inner().clone())
    }

    /// A client for the fixed, first-party AI API endpoint.
    ///
    /// Unlike downloads, this request never targets a user-provided URL. It therefore
    /// uses the platform resolver (including its normal IPv4/IPv6 fallback) and disables
    /// redirects, while retaining the user's configured proxy, credentials and TLS roots.
    /// Do not use this client for arbitrary URLs.
    pub fn ai_http_client(&self) -> Result<Client, DownloadError> {
        let net = self.net.lock().map_err(|_| DownloadError::Protocol("network settings poisoned".into()))?;
        let provider = self
            .proxy_auth
            .read()
            .map_err(|_| DownloadError::Protocol("proxy credential source poisoned".into()))?
            .clone();
        let auth = match (&net.proxy, provider) {
            (Some(_), Some(provider)) => provider
                .credentials()
                .map_err(|_| DownloadError::Protocol("proxy credentials are not available".into()))?,
            _ => None,
        };

        // Do not install the download engine's guarded DNS resolver here: the Gemini base
        // URL is fixed in nova-ai, and redirects are disabled below.
        let mut builder = Client::builder()
            .user_agent(&net.user_agent)
            .connect_timeout(net.connect_timeout)
            // AI responses may take longer than a download chunk; this must not inherit the
            // user's download idle-timeout setting. The per-request 120s deadline is the cap.
            .read_timeout(Duration::from_secs(125))
            .redirect(redirect::Policy::none());

        if let Some(p) = net.proxy.as_deref() {
            let mut proxy =
                reqwest::Proxy::all(p).map_err(|e| DownloadError::InvalidUrl(format!("bad proxy address: {e}")))?;
            if let Some(a) = auth.as_ref() {
                proxy = proxy.basic_auth(&a.username, &a.password);
            }
            builder = builder.proxy(proxy);
        }

        #[cfg(feature = "bundled-roots")]
        {
            builder = builder.use_preconfigured_tls(bundled_tls_config()?);
        }
        Ok(builder.build()?)
    }

    fn apply_net(&self, change: impl FnOnce(&mut NetCfg)) -> Result<(), DownloadError> {
        let mut net = self.net.lock().map_err(|_| DownloadError::Protocol("network settings poisoned".into()))?;
        let mut next = net.clone();
        change(&mut next);
        // Build first: a bad value must leave the working client untouched.
        // Credentials are fetched for this build only; the engine keeps no copy of them.
        let auth = match (&next.proxy, self.proxy_auth.read().ok().and_then(|p| p.clone())) {
            (Some(_), Some(provider)) => provider
                .credentials()
                .map_err(|_| DownloadError::Protocol("proxy credentials are not available".into()))?,
            _ => None,
        };
        let client = build_client(&self.cfg, &next, &self.lookup, auth.as_ref())?;
        *net = next;
        if let Ok(mut slot) = self.client.write() {
            *slot = client;
        }
        Ok(())
    }

    /// Connect and idle-read timeouts, clamped to 5 s – 10 min. Applies to new requests.
    pub fn set_timeouts(&self, connect_secs: u64, read_secs: u64) -> Result<(), DownloadError> {
        let connect = Duration::from_secs(connect_secs.clamp(5, 600));
        let read = Duration::from_secs(read_secs.clamp(5, 600));
        self.apply_net(|n| {
            n.connect_timeout = connect;
            n.read_timeout = read;
        })
    }

    /// Switches proxy and User-Agent while downloads run: new requests use the
    /// new client, requests already in flight finish on the old one.
    /// An empty proxy means "use the system proxy"; an empty agent means the default.
    pub fn set_network(&self, proxy: Option<&str>, user_agent: Option<&str>) -> Result<(), DownloadError> {
        let proxy = proxy.map(str::trim).filter(|p| !p.is_empty()).map(str::to_owned);
        let agent = user_agent
            .map(str::trim)
            .filter(|a| !a.is_empty())
            .map_or_else(|| self.cfg.user_agent.clone(), str::to_owned);
        self.apply_net(|n| {
            n.proxy = proxy;
            n.user_agent = agent;
        })
    }

    /// Sets where proxy credentials come from and rebuilds the client with them. Call it again (or call
    /// [`Downloader::set_network`]) after the stored credentials change.
    pub fn set_proxy_auth_provider(&self, provider: Arc<dyn ProxyAuthProvider>) -> Result<(), DownloadError> {
        let previous = self
            .proxy_auth
            .write()
            .map(|mut slot| slot.replace(provider))
            .map_err(|_| DownloadError::Protocol("proxy credential source poisoned".into()))?;
        self.apply_net(|_| {}).inspect_err(|_| {
            // A failed rebuild leaves the working client and the previous source in place.
            if let Ok(mut slot) = self.proxy_auth.write() {
                *slot = previous.clone();
            }
        })
    }

    fn client(&self) -> Client {
        match self.client.read() {
            Ok(c) => c.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    /// Caps the combined speed of all downloads of this downloader, in bytes
    /// per second. `0` removes the cap. Takes effect on running downloads.
    pub fn set_rate_limit(&self, bytes_per_sec: u64) {
        self.limiter.set_limit(bytes_per_sec);
    }

    pub fn rate_limit(&self) -> u64 {
        self.limiter.limit()
    }

    fn headers(extra: &[(String, String)]) -> Result<HeaderMap, DownloadError> {
        let mut map = HeaderMap::new();
        map.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("identity"));
        for (k, v) in extra {
            let name = HeaderName::from_bytes(k.as_bytes())
                .map_err(|e| DownloadError::InvalidUrl(format!("bad header {k}: {e}")))?;
            let value = HeaderValue::from_str(v)
                .map_err(|e| DownloadError::InvalidUrl(format!("bad header value for {k}: {e}")))?;
            map.insert(name, value);
        }
        Ok(map)
    }

    async fn checked_url(&self, url: &str) -> Result<Url, DownloadError> {
        let url = Url::parse(url).map_err(|e| DownloadError::InvalidUrl(e.to_string()))?;
        let proxy = self.net.lock().map(|n| n.proxy.clone()).unwrap_or_else(|p| p.into_inner().proxy.clone());
        let remote_dns = proxy.as_deref().is_some_and(url_policy::proxy_resolves_remotely);
        let proxy_host =
            proxy.as_deref().and_then(|p| Url::parse(p).ok()).and_then(|u| u.host_str().map(str::to_owned));
        url_policy::check_resolved(
            &url,
            self.cfg.allow_private_hosts,
            &self.lookup,
            remote_dns,
            self.cfg.proxy_dns,
            proxy_host.as_deref(),
        )
        .await?;
        Ok(url)
    }

    /// Inspects the source with a one-byte range request.
    pub async fn probe(&self, url: &str, opts: &DownloadOptions) -> Result<Probe, DownloadError> {
        let (url, opts) = split_credentials(self.checked_url(url).await?, opts);
        self.probe_url(self.client(), url, &opts).await
    }

    /// A client whose connections all go out through `route`'s gateway.
    fn route_client(&self, route: &Route) -> Result<Client, DownloadError> {
        let Some(proxy) = route.proxy.clone() else { return Ok(self.client()) };
        let net = self.net.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        let mut cfg = self.cfg.clone();
        // The gateway is part of the app: it resolves names on its own network and refuses private addresses.
        cfg.proxy_dns = ProxyDnsPolicy::TrustProxy;
        build_client(&cfg, &NetCfg { proxy: Some(proxy), ..net }, &self.lookup, None)
    }

    async fn probe_url(&self, client: Client, url: Url, opts: &DownloadOptions) -> Result<Probe, DownloadError> {
        let resp =
            client.get(url).headers(Self::headers(&opts.headers)?).header(header::RANGE, "bytes=0-0").send().await?;
        let status = resp.status();
        let h = resp.headers().clone();
        let final_url = resp.url().clone();
        let (total, accepts_ranges) = match status {
            StatusCode::PARTIAL_CONTENT => {
                let total =
                    header_str(&h, header::CONTENT_RANGE).and_then(|v| parse_content_range(&v)).and_then(|(_, t)| t);
                (total, total.is_some())
            }
            StatusCode::OK => (resp.content_length(), false),
            StatusCode::RANGE_NOT_SATISFIABLE => {
                let total =
                    header_str(&h, header::CONTENT_RANGE).and_then(|v| parse_content_range(&v)).and_then(|(_, t)| t);
                (total.or(Some(0)), false)
            }
            s => return Err(DownloadError::HttpStatus { status: s.as_u16() }),
        };
        drop(resp);
        Ok(Probe {
            suggested_filename: suggest_filename(header_str(&h, header::CONTENT_DISPOSITION).as_deref(), &final_url),
            final_url,
            total,
            accepts_ranges,
            etag: header_str(&h, header::ETAG),
            last_modified: header_str(&h, header::LAST_MODIFIED),
            content_type: header_str(&h, header::CONTENT_TYPE),
        })
    }

    /// Fetches a small resource (manifest, playlist) into memory.
    pub async fn fetch_bytes(
        &self,
        url: &str,
        headers: &[(String, String)],
        max_len: u64,
    ) -> Result<Bytes, DownloadError> {
        let url = self.checked_url(url).await?;
        let resp = self.client().get(url).headers(Self::headers(headers)?).send().await?;
        if !resp.status().is_success() {
            return Err(DownloadError::HttpStatus { status: resp.status().as_u16() });
        }
        if resp.content_length().is_some_and(|l| l > max_len) {
            return Err(DownloadError::TooLarge(max_len));
        }
        let mut stream = resp.bytes_stream();
        let mut buf = Vec::new();
        while let Some(chunk) = stream.next().await {
            buf.extend_from_slice(&chunk?);
            if buf.len() as u64 > max_len {
                return Err(DownloadError::TooLarge(max_len));
            }
        }
        Ok(Bytes::from(buf))
    }

    /// Fetches a page into memory and reports where the request ended up (after redirects) and what the server
    /// said it was. The site grabber needs both: relative links resolve against the final address.
    pub async fn fetch_page(
        &self,
        url: &str,
        headers: &[(String, String)],
        max_len: u64,
    ) -> Result<FetchedPage, DownloadError> {
        let url = self.checked_url(url).await?;
        let resp = self.client().get(url).headers(Self::headers(headers)?).send().await?;
        if !resp.status().is_success() {
            return Err(DownloadError::HttpStatus { status: resp.status().as_u16() });
        }
        let final_url = resp.url().clone();
        let content_type = header_str(resp.headers(), header::CONTENT_TYPE);
        let is_html = content_type.as_deref().is_none_or(|ct| {
            let ct = ct.to_ascii_lowercase();
            ct.starts_with("text/html") || ct.starts_with("application/xhtml")
        });
        if !is_html {
            return Ok(FetchedPage { final_url, content_type, is_html, body: Bytes::new() });
        }
        if resp.content_length().is_some_and(|l| l > max_len) {
            return Err(DownloadError::TooLarge(max_len));
        }
        let mut stream = resp.bytes_stream();
        let mut buf = Vec::new();
        while let Some(chunk) = stream.next().await {
            buf.extend_from_slice(&chunk?);
            if buf.len() as u64 > max_len {
                return Err(DownloadError::TooLarge(max_len));
            }
        }
        Ok(FetchedPage { final_url, content_type, is_html, body: Bytes::from(buf) })
    }

    /// Downloads `url` to `dest`. The file appears at `dest` only after it was
    /// verified; interrupted work stays resumable next to it.
    pub async fn download(
        &self,
        url: &str,
        dest: &Path,
        opts: &DownloadOptions,
        cancel: &CancellationToken,
    ) -> Result<DownloadOutcome, DownloadError> {
        let (url, opts) = split_credentials(self.checked_url(url).await?, opts);
        let opts = &opts;
        if dest.exists() && !opts.overwrite {
            return Err(DownloadError::DestinationExists(dest.to_path_buf()));
        }
        // A proxy the user set up is the only allowed way out: routes would go around it.
        let mut opts = opts.clone();
        if self.net.lock().map(|n| n.proxy.is_some()).unwrap_or(true) {
            opts.multipath = None;
        }
        let opts = &opts;
        // With several routes, nothing is sent outside them: not even the first question.
        let (client, probe) = match &opts.multipath {
            None => (self.client(), self.probe_url(self.client(), url.clone(), opts).await?),
            Some(m) => self.probe_routes(&url, opts, m, cancel).await?,
        };
        // Cookies and credentials were meant for the address the caller gave;
        // a redirect to another site (a CDN) must not receive them.
        let scoped = DownloadOptions { headers: scope_headers(&opts.headers, &url, &probe.final_url), ..opts.clone() };
        match (probe.total, probe.accepts_ranges) {
            (Some(total), true) if total > 0 => {
                self.download_ranged(&client, &probe, total, dest, &scoped, cancel).await
            }
            // A partial file can only be continued with ranges. A server that sends the whole file now (an expired
            // link's error page, a busy mirror) must not cost what is already on disk.
            _ if has_partial(dest) => Err(DownloadError::SourceChanged(
                "the server does not offer to continue this file now; the downloaded part is kept".into(),
            )),
            _ => self.download_stream(&client, &probe, dest, &scoped, cancel).await,
        }
    }

    /// Asks through each route in turn; while there is none (offline, or the VPN dropped) waits for one.
    async fn probe_routes(
        &self,
        url: &Url,
        opts: &DownloadOptions,
        mp: &MultipathOptions,
        cancel: &CancellationToken,
    ) -> Result<(Client, Probe), DownloadError> {
        let started = std::time::Instant::now();
        loop {
            let mut last = None;
            for route in mp.table.routes() {
                let client = self.route_client(&route)?;
                let asked = tokio::select! {
                    _ = cancel.cancelled() => return Err(DownloadError::Cancelled),
                    r = self.probe_url(client.clone(), url.clone(), opts) => r,
                };
                match asked {
                    Ok(p) => return Ok((client, p)),
                    Err(e) => last = Some(e),
                }
            }
            if let Some(e) = last {
                return Err(e);
            }
            if started.elapsed() > mp.no_route_timeout {
                return Err(DownloadError::Protocol("no network connection is available for this download".into()));
            }
            tokio::select! {
                _ = cancel.cancelled() => return Err(DownloadError::Cancelled),
                _ = tokio::time::sleep(Duration::from_millis(100)) => {}
            }
        }
    }

    async fn download_ranged(
        &self,
        client: &Client,
        probe: &Probe,
        total: u64,
        dest: &Path,
        opts: &DownloadOptions,
        cancel: &CancellationToken,
    ) -> Result<DownloadOutcome, DownloadError> {
        let source = SourceIdentity { total, etag: probe.etag.clone(), last_modified: probe.last_modified.clone() };
        let temp = temp_path(dest);
        let state_file = state_path(dest);

        let mut resumed = false;
        let mut ranges = RangeSet::new(total);
        // What the requests below are held to. It differs from `source` only when resuming on the strength of the
        // bytes: a validator that already differed once is not one to send in `If-Range`.
        let mut guard = source.clone();
        let saved = state::load(&state_file)
            .filter(|_| std::fs::metadata(&temp).is_ok_and(|m| m.len() == total))
            .and_then(|st| {
                let ranges = state::drop_damaged(&temp, total, st.ranges, &st.blocks).ok()?;
                Some((RangeSet::from_persisted(total, ranges).ok()?, st.source))
            });
        let keep = match &saved {
            Some((set, old)) => match source.compare(old) {
                Saved::Same => true,
                Saved::Changed => false,
                // An error here leaves the partial file as it is: not being able to check is not a reason to lose it.
                Saved::Unsure => self.bytes_unchanged(client, probe, total, &temp, set.ranges(), opts, cancel).await?,
            },
            None => false,
        };
        match saved {
            Some((set, old)) if keep => {
                if guard.etag != old.etag && source.compare(&old) == Saved::Unsure {
                    guard.etag = None;
                }
                if guard.last_modified != old.last_modified {
                    guard.last_modified = None;
                }
                resumed = !set.ranges().is_empty();
                ranges = set;
            }
            _ => state::remove_all(dest),
        }

        let file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&temp)?;
        if !resumed {
            file.set_len(total)?;
        }

        let missing = ranges.missing();
        let connections = opts.connections.clamp(1, MAX_CONNECTIONS);
        let missing_total: u64 = missing.iter().map(|r| r.end - r.start).sum();
        let chunk = chunk_size_for(opts.chunk_size, missing_total, connections);
        let done: Vec<(u64, u64)> = ranges.ranges().iter().map(|r| (r.start, r.end)).collect();
        let queue: VecDeque<ByteRange> = split_chunks(&missing, chunk);
        let queue = Arc::new(Mutex::new(queue));
        let registry: Arc<Mutex<Vec<Arc<Slot>>>> = Arc::default();
        let dynamic = opts.dynamic_split;

        let (tx, rx) = mpsc::channel::<Block>(32);
        let setup = WriterSetup {
            file,
            ranges,
            state_path: state_file.clone(),
            url: probe.final_url.to_string(),
            source: source.clone(),
            progress: opts.progress.clone(),
            hash_blocks: opts.multipath.is_some(),
        };
        let writer = tokio::task::spawn_blocking(move || writer::run(rx, setup));

        let stop = cancel.child_token();
        let ctx = ChunkCtx {
            client: self.client(),
            url: probe.final_url.clone(),
            headers: Self::headers(&opts.headers)?,
            source: guard.clone(),
            max_retries: opts.max_retries,
            base_delay: opts.retry_base_delay,
            tx: tx.clone(),
            stop: stop.clone(),
            lane: stop.clone(),
            meter: None,
            limiter: Some(Arc::clone(&self.limiter)),
        };
        let mut first_err: Option<DownloadError> = None;
        let mut workers = JoinSet::new();
        let single = if opts.multipath.is_some() { 0 } else { connections };
        if let Some(mp) = &opts.multipath {
            mp.stats.begin(total, &done);
            let job = multipath::Job {
                probe,
                ctx: ctx.clone(),
                total,
                missing: missing.clone(),
                headers: &opts.headers,
                connections,
                chunk_size: opts.chunk_size,
                dynamic,
                max_retries: opts.max_retries,
                base_delay: opts.retry_base_delay,
            };
            first_err = self.run_routes(job, mp).await.err();
        }
        for _ in 0..single {
            let ctx = ctx.clone();
            let queue = Arc::clone(&queue);
            let registry = Arc::clone(&registry);
            workers.spawn(async move {
                loop {
                    if ctx.stop.is_cancelled() {
                        return Err(DownloadError::Cancelled);
                    }
                    let queued = queue.lock().ok().and_then(|mut q| q.pop_front());
                    let range = match queued {
                        Some(r) => r,
                        // Nothing left in the queue: help the slowest running chunk.
                        None if dynamic => match steal(&registry) {
                            Some(r) => r,
                            None => return Ok(()),
                        },
                        None => return Ok(()),
                    };
                    let slot = Arc::new(Slot::new(range));
                    if let Ok(mut r) = registry.lock() {
                        r.push(Arc::clone(&slot));
                    }
                    let res = ctx.fetch_chunk(&slot).await;
                    if let Ok(mut r) = registry.lock() {
                        r.retain(|s| !Arc::ptr_eq(s, &slot));
                    }
                    res?;
                }
            });
        }
        drop(ctx);
        drop(tx);

        while let Some(joined) = workers.join_next().await {
            let res = joined.unwrap_or_else(|e| Err(DownloadError::Protocol(format!("worker panicked: {e}"))));
            if let Err(e) = res {
                stop.cancel();
                if first_err.is_none() || matches!(first_err, Some(DownloadError::Cancelled)) {
                    first_err = Some(e);
                }
            }
        }
        // The writer persists state when its channel closes, even after errors.
        let ranges = writer.await.map_err(|e| DownloadError::Protocol(format!("writer panicked: {e}")))??;

        if let Some(e) = first_err {
            // A source change makes the saved partial data worthless.
            if matches!(e, DownloadError::SourceChanged(_)) {
                state::remove_all(dest);
            }
            return Err(if cancel.is_cancelled() && !matches!(e, DownloadError::SourceChanged(_)) {
                DownloadError::Cancelled
            } else {
                e
            });
        }
        if cancel.is_cancelled() {
            return Err(DownloadError::Cancelled);
        }
        if !ranges.is_complete() {
            return Err(DownloadError::Truncated { expected: total, received: ranges.completed_bytes() });
        }

        let fin = FinalizeOptions {
            expected_len: Some(total),
            expected_sha256: opts.expected_sha256.clone(),
            overwrite: opts.overwrite,
        };
        let (temp2, dest2) = (temp.clone(), dest.to_path_buf());
        tokio::task::spawn_blocking(move || finalize(&temp2, &dest2, &fin))
            .await
            .map_err(|e| DownloadError::Protocol(format!("finalize panicked: {e}")))??;
        let _ = std::fs::remove_file(&state_file);
        if let Some(mp) = &opts.multipath {
            let path = dest.to_path_buf();
            if let Ok(Ok(sha)) = tokio::task::spawn_blocking(move || nova_integrity::sha256_file(&path)).await {
                mp.stats.set_sha256(sha);
            }
        }
        Ok(DownloadOutcome { path: dest.to_path_buf(), bytes: total, resumed, connections_used: connections })
    }

    /// Compares samples of the partial file with the server's copy, for servers whose validators cannot say whether
    /// the file is still the same one. `false` means it is not. This is a check of samples, not a proof; an expected
    /// SHA-256, when there is one, still decides at the end.
    #[allow(clippy::too_many_arguments)]
    async fn bytes_unchanged(
        &self,
        client: &Client,
        probe: &Probe,
        total: u64,
        temp: &Path,
        done: &[ByteRange],
        opts: &DownloadOptions,
        cancel: &CancellationToken,
    ) -> Result<bool, DownloadError> {
        let mut file = std::fs::File::open(temp)?;
        for sample in check_samples(done) {
            let mut failures = 0u32;
            let remote = loop {
                let attempt = tokio::select! {
                    _ = cancel.cancelled() => return Err(DownloadError::Cancelled),
                    r = self.fetch_sample(client, &probe.final_url, total, sample, &opts.headers) => r,
                };
                match attempt {
                    Ok(bytes) => break bytes,
                    Err(e) if e.is_retryable() && failures < opts.max_retries => {
                        failures += 1;
                        let delay = opts.retry_base_delay * 2u32.saturating_pow(failures - 1);
                        tokio::select! {
                            _ = cancel.cancelled() => return Err(DownloadError::Cancelled),
                            _ = tokio::time::sleep(delay.min(Duration::from_secs(30))) => {}
                        }
                    }
                    Err(e) => return Err(e),
                }
            };
            let mut local = vec![0; (sample.end - sample.start) as usize];
            file.seek(SeekFrom::Start(sample.start))?;
            file.read_exact(&mut local)?;
            if remote.as_deref() != Some(local.as_slice()) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Exactly the bytes of `range`; `None` when the server's file now has another size.
    async fn fetch_sample(
        &self,
        client: &Client,
        url: &Url,
        total: u64,
        range: ByteRange,
        headers: &[(String, String)],
    ) -> Result<Option<Vec<u8>>, DownloadError> {
        let resp = client
            .get(url.clone())
            .headers(Self::headers(headers)?)
            .header(header::RANGE, format!("bytes={}-{}", range.start, range.end - 1))
            .send()
            .await?;
        match resp.status() {
            StatusCode::PARTIAL_CONTENT => {}
            StatusCode::OK => return Err(DownloadError::SourceChanged("server ignored the range request".into())),
            s => return Err(DownloadError::HttpStatus { status: s.as_u16() }),
        }
        match header_str(resp.headers(), header::CONTENT_RANGE).and_then(|v| parse_content_range(&v)) {
            Some((_, Some(t))) if t != total => return Ok(None),
            Some((Some((a, b)), _)) if a == range.start && b + 1 == range.end => {}
            _ => return Err(DownloadError::Protocol("missing or invalid Content-Range".into())),
        }
        let want = (range.end - range.start) as usize;
        let mut bytes = Vec::with_capacity(want);
        let mut stream = resp.bytes_stream();
        while let Some(piece) = stream.next().await {
            let piece = piece?;
            if bytes.len() + piece.len() > want {
                return Err(DownloadError::Protocol("server sent more data than requested".into()));
            }
            self.limiter.acquire(piece.len() as u64).await;
            bytes.extend_from_slice(&piece);
        }
        if bytes.len() != want {
            return Err(DownloadError::Truncated { expected: want as u64, received: bytes.len() as u64 });
        }
        Ok(Some(bytes))
    }

    /// Fallback for servers without Range support: one connection, no resume.
    async fn download_stream(
        &self,
        client: &Client,
        probe: &Probe,
        dest: &Path,
        opts: &DownloadOptions,
        cancel: &CancellationToken,
    ) -> Result<DownloadOutcome, DownloadError> {
        state::remove_all(dest);
        let temp = temp_path(dest);
        let resp = client.get(probe.final_url.clone()).headers(Self::headers(&opts.headers)?).send().await?;
        if !resp.status().is_success() {
            return Err(DownloadError::HttpStatus { status: resp.status().as_u16() });
        }
        let expected = resp.content_length();
        let mut file = tokio::fs::File::create(&temp).await?;
        let mut stream = resp.bytes_stream();
        let mut received = 0u64;
        loop {
            tokio::select! {
                _ = cancel.cancelled() => {
                    drop(file);
                    let _ = std::fs::remove_file(&temp);
                    return Err(DownloadError::Cancelled);
                }
                item = stream.next() => match item {
                    None => break,
                    Some(chunk) => {
                        let chunk = chunk?;
                        self.limiter.acquire(chunk.len() as u64).await;
                        file.write_all(&chunk).await?;
                        received += chunk.len() as u64;
                        if let Some(cb) = &opts.progress {
                            cb(Progress { downloaded: received, total: expected });
                        }
                    }
                }
            }
        }
        file.flush().await?;
        drop(file);
        if let Some(exp) = expected
            && exp != received
        {
            return Err(DownloadError::Truncated { expected: exp, received });
        }
        let fin = FinalizeOptions {
            expected_len: Some(received),
            expected_sha256: opts.expected_sha256.clone(),
            overwrite: opts.overwrite,
        };
        let (temp2, dest2) = (temp.clone(), dest.to_path_buf());
        tokio::task::spawn_blocking(move || finalize(&temp2, &dest2, &fin))
            .await
            .map_err(|e| DownloadError::Protocol(format!("finalize panicked: {e}")))??;
        Ok(DownloadOutcome { path: dest.to_path_buf(), bytes: received, resumed: false, connections_used: 1 })
    }
}

/// True when a ranged download left something to continue.
fn has_partial(dest: &Path) -> bool {
    temp_path(dest).is_file() && state::load(&state_path(dest)).is_some_and(|s| !s.ranges.is_empty())
}

/// Size of one compared sample, and how many are spread over the partial file.
const CHECK_BYTES: u64 = 64 * 1024;
const CHECK_SAMPLES: u64 = 8;

/// Where to compare: all of a small partial file, else samples spread evenly over what is on disk, always with its
/// very first and very last bytes.
fn check_samples(done: &[ByteRange]) -> Vec<ByteRange> {
    let have: u64 = done.iter().map(|r| r.end - r.start).sum();
    if have <= CHECK_BYTES * CHECK_SAMPLES {
        return done.to_vec();
    }
    let mut samples: Vec<ByteRange> = (0..CHECK_SAMPLES - 1)
        .filter_map(|i| {
            // The position among the downloaded bytes, turned into a position in the file.
            let mut at = i * (have / (CHECK_SAMPLES - 1));
            done.iter().find_map(|r| {
                let len = r.end - r.start;
                if at < len {
                    let start = r.start + at;
                    Some(ByteRange::new(start, (start + CHECK_BYTES).min(r.end)))
                } else {
                    at -= len;
                    None
                }
            })
        })
        .collect();
    if let Some(last) = done.last() {
        samples.push(ByteRange::new(last.end.saturating_sub(CHECK_BYTES).max(last.start), last.end));
    }
    samples
}

fn split_chunks(missing: &[ByteRange], chunk: u64) -> VecDeque<ByteRange> {
    let mut out = VecDeque::new();
    for r in missing {
        let mut s = r.start;
        while s < r.end {
            let e = (s + chunk).min(r.end);
            out.push_back(ByteRange::new(s, e));
            s = e;
        }
    }
    out
}

/// Smallest piece worth a new connection: below this the request round trip
/// costs more than it saves.
const MIN_STEAL: u64 = 256 * 1024;

/// A chunk being downloaded. `next` is the first byte nobody has been given
/// yet; `end` can shrink when another connection takes over the tail.
struct Slot {
    span: Mutex<(u64, u64)>,
}

impl Slot {
    fn new(r: ByteRange) -> Self {
        Self { span: Mutex::new((r.start, r.end)) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, (u64, u64)> {
        self.span.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn span(&self) -> (u64, u64) {
        *self.lock()
    }

    fn next(&self) -> u64 {
        self.lock().0
    }

    fn remaining(&self) -> u64 {
        let (n, e) = self.span();
        e.saturating_sub(n)
    }

    /// Hands out up to `want` bytes from the front: `(offset, count)`.
    /// A count of zero means the rest of this chunk belongs to someone else.
    fn reserve(&self, want: u64) -> (u64, u64) {
        let mut g = self.lock();
        let n = want.min(g.1.saturating_sub(g.0));
        let offset = g.0;
        g.0 += n;
        (offset, n)
    }

    /// Gives away the back half when enough is left to be worth it.
    fn split(&self) -> Option<ByteRange> {
        let mut g = self.lock();
        let left = g.1.saturating_sub(g.0);
        if left < 2 * MIN_STEAL {
            return None;
        }
        let mid = g.0 + left / 2;
        let stolen = ByteRange::new(mid, g.1);
        g.1 = mid;
        Some(stolen)
    }
}

/// Takes over the back half of the chunk with the most work left.
fn steal(registry: &Mutex<Vec<Arc<Slot>>>) -> Option<ByteRange> {
    let mut slots: Vec<Arc<Slot>> = registry.lock().ok()?.clone();
    slots.sort_by_key(|s| std::cmp::Reverse(s.remaining()));
    slots.iter().find_map(|s| s.split())
}

/// `https://user:password@host/file` carries credentials in the address. A response URL no longer shows them, so
/// follow-up range requests would be refused; move them into an `Authorization: Basic` header instead. That header
/// is already treated as sensitive: it is only sent to the origin it was meant for.
pub(crate) fn split_credentials(mut url: Url, opts: &DownloadOptions) -> (Url, DownloadOptions) {
    let mut opts = opts.clone();
    if url.username().is_empty() && url.password().is_none() {
        return (url, opts);
    }
    let pair = format!("{}:{}", percent_decode(url.username()), percent_decode(url.password().unwrap_or("")));
    let _ = url.set_username("");
    let _ = url.set_password(None);
    if !opts.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("authorization")) {
        opts.headers.push(("Authorization".into(), format!("Basic {}", base64(pair.as_bytes()))));
    }
    (url, opts)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in data.chunks(3) {
        let n =
            (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                out.push(T[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn is_sensitive_header(name: &str) -> bool {
    ["cookie", "cookie2", "authorization", "proxy-authorization"].iter().any(|h| name.eq_ignore_ascii_case(h))
}

/// Keeps credentials only for requests to the origin they were meant for.
pub(crate) fn scope_headers(headers: &[(String, String)], original: &Url, target: &Url) -> Vec<(String, String)> {
    if original.origin() == target.origin() {
        return headers.to_vec();
    }
    headers.iter().filter(|(k, _)| !is_sensitive_header(k)).cloned().collect()
}

#[derive(Clone)]
struct ChunkCtx {
    client: Client,
    url: Url,
    headers: HeaderMap,
    source: SourceIdentity,
    max_retries: u32,
    base_delay: Duration,
    tx: mpsc::Sender<Block>,
    stop: CancellationToken,
    /// Stops this connection only: its route left, or reached its data limit. Child of `stop`.
    lane: CancellationToken,
    meter: Option<Meter>,
    limiter: Option<Arc<RateLimiter>>,
}

/// Counts what one route carries.
#[derive(Clone)]
struct Meter {
    table: Arc<RouteTable>,
    stats: Arc<SessionStats>,
    id: String,
    index: usize,
    budget: Option<u64>,
}

impl ChunkCtx {
    /// Downloads one chunk, retrying from the last byte handed to the writer.
    async fn fetch_chunk(&self, slot: &Slot) -> Result<(), DownloadError> {
        let mut failures = 0u32;
        loop {
            let before = slot.next();
            match self.attempt(slot).await {
                Ok(()) => return Ok(()),
                Err(e) if e.is_retryable() => {
                    if slot.next() > before {
                        failures = 0; // made progress, so the failure is not persistent
                    }
                    failures += 1;
                    if failures > self.max_retries {
                        return Err(e);
                    }
                    let delay = self.base_delay * 2u32.saturating_pow(failures - 1);
                    tracing::warn!(error = %e, attempt = failures, ?delay, "retrying chunk");
                    tokio::select! {
                        _ = self.stop.cancelled() => return Err(DownloadError::Cancelled),
                        _ = tokio::time::sleep(delay.min(Duration::from_secs(30))) => {}
                    }
                }
                Err(e) => return Err(e),
            }
        }
    }

    async fn attempt(&self, slot: &Slot) -> Result<(), DownloadError> {
        let (start, end) = slot.span();
        if start >= end {
            return Ok(());
        }
        let mut req = self
            .client
            .get(self.url.clone())
            .headers(self.headers.clone())
            .header(header::RANGE, format!("bytes={}-{}", start, end - 1));
        if let Some(v) = self.source.if_range() {
            req = req.header(header::IF_RANGE, v);
        }
        let resp = tokio::select! {
            _ = self.lane.cancelled() => return Err(DownloadError::Cancelled),
            r = req.send() => r?,
        };
        self.check_response(&resp, start, end)?;
        let mut stream = resp.bytes_stream();
        let mut received = 0u64;
        loop {
            let item = tokio::select! {
                biased;
                _ = self.lane.cancelled() => return Err(DownloadError::Cancelled),
                item = stream.next() => item,
            };
            let Some(item) = item else { break };
            let mut data = item?;
            let len = data.len() as u64;
            received += len;
            if received > end - start {
                return Err(DownloadError::Protocol("server sent more data than requested".into()));
            }
            if let Some(l) = &self.limiter {
                l.acquire(len).await;
            }
            // The back half of this chunk may have been taken over by another
            // connection meanwhile: only the reserved bytes are written here.
            let (offset, n) = slot.reserve(len);
            if let Some(m) = &self.meter {
                m.stats.record(m.index, len, offset, n);
                // The bytes in hand are still written; the route is just not asked for more.
                let used = m.table.add_used(&m.id, len);
                if m.budget.is_some_and(|b| used >= b) {
                    self.lane.cancel();
                }
            }
            if n == 0 {
                return Ok(());
            }
            data.truncate(n as usize);
            tokio::select! {
                _ = self.stop.cancelled() => return Err(DownloadError::Cancelled),
                sent = self.tx.send(Block { offset, data }) => {
                    sent.map_err(|_| DownloadError::WriterClosed)?;
                }
            }
        }
        if slot.remaining() != 0 {
            return Err(DownloadError::Truncated { expected: end - start, received });
        }
        Ok(())
    }

    fn check_response(&self, resp: &Response, start: u64, end: u64) -> Result<(), DownloadError> {
        match resp.status() {
            StatusCode::PARTIAL_CONTENT => {}
            // With If-Range, a full 200 means the validator no longer matches.
            StatusCode::OK => {
                return Err(DownloadError::SourceChanged(
                    "server ignored the range request or the file changed".into(),
                ));
            }
            s => return Err(DownloadError::HttpStatus { status: s.as_u16() }),
        }
        let cr = header_str(resp.headers(), header::CONTENT_RANGE)
            .and_then(|v| parse_content_range(&v))
            .ok_or_else(|| DownloadError::Protocol("missing or invalid Content-Range".into()))?;
        match cr {
            (Some((a, b)), total) if a == start && b + 1 == end && total.is_none_or(|t| t == self.source.total) => {}
            _ => return Err(DownloadError::SourceChanged("Content-Range does not match the request".into())),
        }
        if let (Some(old), Some(new)) = (self.source.strong_etag(), header_str(resp.headers(), header::ETAG))
            && old != new
        {
            return Err(DownloadError::SourceChanged("ETag changed".into()));
        }
        Ok(())
    }
}

/// Exactly `range` through `client`, with the time to the first answer and to the last byte.
async fn sample(
    client: &Client,
    url: &Url,
    headers: HeaderMap,
    total: u64,
    range: ByteRange,
) -> Result<(Vec<u8>, Duration, Duration), DownloadError> {
    let started = std::time::Instant::now();
    let resp = client
        .get(url.clone())
        .headers(headers)
        .header(header::RANGE, format!("bytes={}-{}", range.start, range.end - 1))
        .send()
        .await?;
    let latency = started.elapsed();
    match resp.status() {
        StatusCode::PARTIAL_CONTENT => {}
        StatusCode::OK => return Err(DownloadError::SourceChanged("server ignored the range request".into())),
        s => return Err(DownloadError::HttpStatus { status: s.as_u16() }),
    }
    match header_str(resp.headers(), header::CONTENT_RANGE).and_then(|v| parse_content_range(&v)) {
        Some((Some((a, b)), t)) if a == range.start && b + 1 == range.end && t.is_none_or(|t| t == total) => {}
        _ => return Err(DownloadError::SourceChanged("this route is served a different file".into())),
    }
    let want = (range.end - range.start) as usize;
    let mut bytes = Vec::with_capacity(want);
    let mut stream = resp.bytes_stream();
    while let Some(piece) = stream.next().await {
        bytes.extend_from_slice(&piece?);
        if bytes.len() > want {
            return Err(DownloadError::Protocol("server sent more data than requested".into()));
        }
    }
    if bytes.len() != want {
        return Err(DownloadError::Truncated { expected: want as u64, received: bytes.len() as u64 });
    }
    Ok((bytes, latency, started.elapsed()))
}

#[path = "multipath.rs"]
mod multipath;

#[cfg(test)]
mod chunk_tests {
    use super::{ByteRange, Slot, Url, chunk_size_for, scope_headers};

    #[cfg(feature = "bundled-roots")]
    #[test]
    fn a_client_with_bundled_roots_can_be_built() {
        super::bundled_tls_config().expect("bundled TLS configuration");
        super::Downloader::new(super::DownloaderConfig::default()).expect("client");
    }

    #[test]
    fn slot_hands_out_each_byte_once_and_can_be_split() {
        let s = Slot::new(ByteRange::new(0, 4 * 1024 * 1024));
        assert_eq!(s.reserve(1000), (0, 1000));
        let stolen = s.split().expect("plenty left");
        assert_eq!(stolen.end, 4 * 1024 * 1024);
        assert_eq!(s.span().1, stolen.start, "the two halves must meet exactly");
        // The owner can still read up to the new end and not a byte further.
        let left = s.remaining();
        assert_eq!(s.reserve(left + 50), (1000, left));
        assert_eq!(s.reserve(10), (stolen.start, 0));
    }

    #[test]
    fn samples_cover_both_ends_of_what_is_on_disk() {
        use super::{CHECK_BYTES, check_samples};
        let small = [ByteRange::new(0, 1000), ByteRange::new(5000, 6000)];
        assert_eq!(check_samples(&small), small);
        let big = [ByteRange::new(0, 10 << 20), ByteRange::new(50 << 20, (50 << 20) + 100)];
        let samples = check_samples(&big);
        assert_eq!(samples.len(), 8);
        assert_eq!(samples[0], ByteRange::new(0, CHECK_BYTES));
        assert_eq!(samples[7], ByteRange::new(50 << 20, (50 << 20) + 100));
        assert!(samples.iter().all(|s| s.end - s.start <= CHECK_BYTES));
        assert!(samples.iter().all(|s| big.iter().any(|r| r.start <= s.start && s.end <= r.end)));
    }

    #[test]
    fn small_remainders_are_not_split() {
        let s = Slot::new(ByteRange::new(0, 400 * 1024));
        assert!(s.split().is_none());
    }

    #[test]
    fn credentials_do_not_follow_a_redirect_to_another_site() {
        let hdr = vec![
            ("Cookie".to_string(), "sid=1".to_string()),
            ("Authorization".to_string(), "Bearer x".to_string()),
            ("Referer".to_string(), "https://a.example/".to_string()),
        ];
        let a = Url::parse("https://a.example/f.zip").unwrap();
        let same = Url::parse("https://a.example/other").unwrap();
        let cdn = Url::parse("https://cdn.example/f.zip").unwrap();
        let other_port = Url::parse("https://a.example:8443/f.zip").unwrap();
        assert_eq!(scope_headers(&hdr, &a, &same).len(), 3);
        let to_cdn = scope_headers(&hdr, &a, &cdn);
        assert_eq!(to_cdn.len(), 1);
        assert_eq!(to_cdn[0].0, "Referer");
        assert_eq!(scope_headers(&hdr, &a, &other_port).len(), 1);
    }

    #[test]
    fn explicit_sizes_are_kept_but_never_tiny() {
        assert_eq!(chunk_size_for(1024 * 1024, 10 << 30, 8), 1024 * 1024);
        assert_eq!(chunk_size_for(1000, 10 << 30, 8), 64 * 1024);
    }

    #[test]
    fn automatic_size_scales_with_the_file_and_is_bounded() {
        assert_eq!(chunk_size_for(0, 1 << 20, 8), 512 * 1024);
        assert_eq!(chunk_size_for(0, 64 << 20, 8), 2 * 1024 * 1024);
        assert_eq!(chunk_size_for(0, 50 << 30, 8), 16 * 1024 * 1024);
        assert!(chunk_size_for(0, 4 << 30, 32) >= 512 * 1024);
    }
}
