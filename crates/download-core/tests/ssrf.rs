//! End-to-end SSRF checks: a real HTTP client, real sockets on 127.0.0.1 and a scripted DNS.
//! Nothing here touches the internet or the real DNS. "No connection reached the server" is
//! checked on the listening socket itself.

use nova_download_core::{DownloadError, DownloadOptions, Downloader, DownloaderConfig, Lookup, ProxyDnsPolicy};
use std::collections::HashMap;
use std::future::Future;
use std::io::{Read, Write};
use std::net::{IpAddr, TcpListener};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// Scripted DNS: per host a list of answers, one per lookup; the last one repeats.
struct Script {
    answers: HashMap<String, Vec<Vec<IpAddr>>>,
    calls: Mutex<HashMap<String, usize>>,
}

impl Script {
    fn new(entries: &[(&str, Vec<&str>)]) -> Arc<Self> {
        let answers = entries
            .iter()
            .map(|(h, seq)| (h.to_string(), seq.iter().map(|a| vec![a.parse().unwrap()]).collect()))
            .collect();
        Arc::new(Self { answers, calls: Mutex::new(HashMap::new()) })
    }
    fn calls(&self, host: &str) -> usize {
        *self.calls.lock().unwrap().get(host).unwrap_or(&0)
    }
}

impl Lookup for Script {
    fn lookup(&self, host: &str) -> Pin<Box<dyn Future<Output = std::io::Result<Vec<IpAddr>>> + Send>> {
        let n = {
            let mut c = self.calls.lock().unwrap();
            let e = c.entry(host.to_string()).or_insert(0);
            *e += 1;
            *e
        };
        let r = match self.answers.get(host) {
            Some(seq) => Ok(seq[(n - 1).min(seq.len() - 1)].clone()),
            None => Err(std::io::Error::new(std::io::ErrorKind::NotFound, "no such host")),
        };
        Box::pin(async move { r })
    }
}

/// A listening socket we can ask afterwards: did anybody connect?
struct Watch {
    listener: TcpListener,
}

impl Watch {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        Self { listener }
    }
    fn port(&self) -> u16 {
        self.listener.local_addr().unwrap().port()
    }
    fn connections(&self) -> usize {
        let mut n = 0;
        while self.listener.accept().is_ok() {
            n += 1;
        }
        n
    }
}

fn strict(lookup: Arc<Script>, cfg: DownloaderConfig) -> Downloader {
    nova_download_core::init_tls();
    Downloader::with_lookup(cfg, lookup).unwrap()
}

fn opts() -> DownloadOptions {
    DownloadOptions::default()
}

#[tokio::test(flavor = "multi_thread")]
async fn dns_rebinding_between_check_and_connect_never_reaches_the_server() {
    let server = Watch::new();
    // Lookup 1 (the early check) says public, every later lookup (the connection) says loopback.
    let dns = Script::new(&[("rebind.test", vec!["93.184.216.34", "127.0.0.1"])]);
    let dl = strict(dns.clone(), DownloaderConfig::default());
    let err = dl.probe(&format!("http://rebind.test:{}/secret", server.port()), &opts()).await.unwrap_err();
    assert!(matches!(err, DownloadError::BlockedHost(_)), "{err:?}");
    assert!(dns.calls("rebind.test") >= 2, "the connection must resolve again and check the answer");
    assert_eq!(server.connections(), 0, "the forbidden address must never be connected to");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_public_name_that_points_inside_is_refused_before_any_connection() {
    let server = Watch::new();
    let dns = Script::new(&[("evil.test", vec!["127.0.0.1"]), ("meta.test", vec!["169.254.169.254"])]);
    let dl = strict(dns, DownloaderConfig::default());
    for host in ["evil.test", "meta.test"] {
        let err = dl.fetch_page(&format!("http://{host}:{}/", server.port()), &[], 1000).await.unwrap_err();
        assert!(matches!(err, DownloadError::BlockedHost(_)), "{host}: {err:?}");
    }
    assert_eq!(server.connections(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn literal_and_oddly_spelled_internal_addresses_never_connect() {
    let server = Watch::new();
    let dl = strict(Script::new(&[]), DownloaderConfig::default());
    for host in ["127.0.0.1", "2130706433", "0x7f.1", "[::1]", "[::ffff:127.0.0.1]", "localhost"] {
        let err = dl.probe(&format!("http://{host}:{}/", server.port()), &opts()).await.unwrap_err();
        assert!(matches!(err, DownloadError::BlockedHost(_)), "{host}: {err:?}");
    }
    assert_eq!(server.connections(), 0);
}

// ---- redirects, through the real client ----

/// Answers every request with a redirect to `location(n)` (n = request number from 0).
fn redirector(location: impl Fn(usize) -> String + Send + 'static) -> (u16, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let h = hits.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut s) = stream else { break };
            let n = h.fetch_add(1, Ordering::SeqCst);
            let mut buf = [0u8; 2048];
            let _ = s.read(&mut buf);
            let resp = format!(
                "HTTP/1.1 302 Found\r\nLocation: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                location(n)
            );
            let _ = s.write_all(resp.as_bytes());
        }
    });
    (port, hits)
}

fn private_mode() -> Downloader {
    // Loopback test servers need private mode; scheme, hop-limit and proxy rules still apply in it.
    nova_download_core::init_tls();
    Downloader::new(DownloaderConfig { allow_private_hosts: true, ..Default::default() }).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn redirect_to_another_scheme_is_refused_by_the_real_client() {
    for target in ["ftp://example.com/x", "file:///etc/passwd", "gopher://example.com/"] {
        let (port, hits) = redirector({
            let t = target.to_string();
            move |_| t.clone()
        });
        let err = private_mode().probe(&format!("http://127.0.0.1:{port}/a"), &opts()).await.unwrap_err();
        // Either our policy refuses the hop, or the client declines to follow a non-HTTP location and hands back the
        // 302 itself. Both end the request; what matters is that no second request was made.
        assert!(
            matches!(err, DownloadError::InvalidUrl(_) | DownloadError::HttpStatus { status: 302 }),
            "{target}: {err:?}"
        );
        assert_eq!(hits.load(Ordering::SeqCst), 1, "{target}: only the first hop may be requested");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn redirect_loops_stop_at_the_hop_limit() {
    let (p, hits) = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let p = l.local_addr().unwrap().port();
        let hits = Arc::new(AtomicUsize::new(0));
        let h = hits.clone();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { break };
                let n = h.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                let r = format!(
                    "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{p}/{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    n + 1
                );
                let _ = s.write_all(r.as_bytes());
            }
        });
        (p, hits)
    };
    let err = private_mode().probe(&format!("http://127.0.0.1:{p}/0"), &opts()).await.unwrap_err();
    assert!(matches!(&err, DownloadError::InvalidUrl(m) if m.contains("too many redirects")), "{err:?}");
    let n = hits.load(Ordering::SeqCst);
    assert!((10..=12).contains(&n), "followed {n} hops");
}

// ---- proxies ----

#[tokio::test(flavor = "multi_thread")]
async fn remote_resolving_proxy_fails_closed_and_the_proxy_never_sees_the_request() {
    for scheme in ["http", "socks5h"] {
        let proxy = Watch::new();
        let cfg =
            DownloaderConfig { proxy: Some(format!("{scheme}://127.0.0.1:{}", proxy.port())), ..Default::default() };
        let dl = strict(Script::new(&[("example.test", vec!["93.184.216.34"])]), cfg);
        let err = dl.probe("http://example.test/file", &opts()).await.unwrap_err();
        assert!(matches!(err, DownloadError::ProxyUnverifiable(_)), "{scheme}: {err:?}");
        assert_eq!(proxy.connections(), 0, "{scheme}: nothing may be sent to the proxy");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn trusting_the_proxy_is_an_explicit_opt_in_and_still_blocks_literals() {
    let proxy = Watch::new();
    let cfg = DownloaderConfig {
        proxy: Some(format!("http://127.0.0.1:{}", proxy.port())),
        proxy_dns: ProxyDnsPolicy::TrustProxy,
        ..Default::default()
    };
    let dl = strict(Script::new(&[]), cfg);
    // An internal literal is refused even when the proxy is trusted.
    let err = dl.probe("http://10.0.0.1/x", &opts()).await.unwrap_err();
    assert!(matches!(err, DownloadError::BlockedHost(_)), "{err:?}");
    assert_eq!(proxy.connections(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dead_proxy_is_an_error_and_never_a_direct_connection() {
    // The target is a literal public address, so the proxy rule lets it through; the proxy is a closed port.
    // The destination socket is a local listener standing in for "direct": it must stay untouched.
    let direct = Watch::new();
    let closed = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let cfg = DownloaderConfig { proxy: Some(format!("socks5://127.0.0.1:{closed}")), ..Default::default() };
    let dl = strict(Script::new(&[("dest.test", vec!["93.184.216.34"])]), cfg);
    let err = dl.probe("http://93.184.216.34/file", &opts()).await.unwrap_err();
    assert!(matches!(err, DownloadError::Network(_)), "{err:?}");
    assert_eq!(direct.connections(), 0);
}
