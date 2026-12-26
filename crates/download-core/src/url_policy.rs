use crate::error::DownloadError;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use url::{Host, Url};

fn forbidden_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || o[0] == 0 // "this network" 0.0.0.0/8
        || (o[0] == 100 && (64..128).contains(&o[1])) // CGNAT 100.64.0.0/10 (also Alibaba metadata 100.100.100.200)
        || (o[0] == 192 && o[1] == 0 && o[2] == 0) // IETF protocol assignments 192.0.0.0/24 (OCI metadata 192.0.0.192)
        || (o[0] == 192 && o[1] == 0 && o[2] == 2) // documentation 192.0.2.0/24
        || (o[0] == 198 && (o[1] == 18 || o[1] == 19)) // benchmarking 198.18.0.0/15
        || (o[0] == 198 && o[1] == 51 && o[2] == 100) // documentation 198.51.100.0/24
        || (o[0] == 203 && o[1] == 0 && o[2] == 113) // documentation 203.0.113.0/24
        || o[0] >= 240 // reserved 240.0.0.0/4
        || o == [168, 63, 129, 16] // Azure wire server / metadata helper
}

fn forbidden_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return forbidden_v4(v4);
    }
    let seg = ip.segments();
    // IPv4-compatible (deprecated) ::a.b.c.d, other than :: and ::1 which are handled below.
    if seg[..6] == [0; 6] {
        return true;
    }
    // NAT64 well-known prefix 64:ff9b::/96 embeds an IPv4 address in the last 32 bits.
    if seg[0] == 0x0064 && seg[1] == 0xff9b && seg[2..6] == [0; 4] {
        return forbidden_v4(Ipv4Addr::new((seg[6] >> 8) as u8, seg[6] as u8, (seg[7] >> 8) as u8, seg[7] as u8));
    }
    // 6to4 2002::/16 embeds an IPv4 address in bits 16..48.
    if seg[0] == 0x2002 {
        return forbidden_v4(Ipv4Addr::new((seg[1] >> 8) as u8, seg[1] as u8, (seg[2] >> 8) as u8, seg[2] as u8));
    }
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (seg[0] & 0xfe00) == 0xfc00 // unique local fc00::/7 (AWS IPv6 metadata fd00:ec2::254)
        || (seg[0] & 0xffc0) == 0xfe80 // link local fe80::/10
        || (seg[0] & 0xffc0) == 0xfec0 // site local fec0::/10 (deprecated)
        || (seg[0] == 0x2001 && seg[1] == 0) // Teredo 2001::/32 (tunnels to arbitrary IPv4)
        || (seg[0] == 0x2001 && seg[1] == 0x0db8) // documentation 2001:db8::/32
        || (seg[0] == 0x0100 && seg[1..4] == [0; 3]) // discard-only 100::/64
}

/// True for loopback, private, link-local, CGNAT, multicast and similar
/// addresses that a public download must never reach (SSRF defence).
pub fn is_forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => forbidden_v4(v4),
        IpAddr::V6(v6) => forbidden_v6(v6),
    }
}

/// Synchronous checks usable inside the redirect policy: scheme, IP literals
/// and obviously local names. Domain names are NOT proven public here; that
/// is the job of [`GuardedResolver`], which runs at connection time.
pub(crate) fn check_static(url: &Url, allow_private: bool) -> Result<(), DownloadError> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(DownloadError::InvalidUrl(format!("unsupported scheme '{}'", url.scheme())));
    }
    if allow_private {
        return Ok(());
    }
    match url.host() {
        None => Err(DownloadError::InvalidUrl("missing host".into())),
        Some(Host::Ipv4(ip)) if forbidden_v4(ip) => Err(DownloadError::BlockedHost(ip.to_string())),
        Some(Host::Ipv6(ip)) if forbidden_v6(ip) => Err(DownloadError::BlockedHost(ip.to_string())),
        Some(Host::Domain(d)) => {
            let d = d.trim_end_matches('.').to_ascii_lowercase();
            if d == "localhost" || d.ends_with(".localhost") || d.ends_with(".local") || d.ends_with(".internal") {
                Err(DownloadError::BlockedHost(d))
            } else {
                Ok(())
            }
        }
        _ => Ok(()),
    }
}

/// How a proxy that resolves destination names on its own side is treated.
///
/// DNS behaviour per route (see `docs/SECURITY.md`):
///
/// | Route | Who resolves the destination | Can NDM prove the destination is public? |
/// |---|---|---|
/// | Direct | NDM, through [`GuardedResolver`] | Yes, at connection time, on every hop |
/// | `socks5://` | NDM (reqwest resolves locally, then sends the IP) | Yes, same resolver |
/// | `http://`, `https://` | The proxy (`CONNECT host:port`) | No |
/// | `socks5h://` | The proxy | No |
///
/// A proxy that resolves names itself is a way to reach the proxy's own
/// network (SSRF through the proxy), and local DNS says nothing about what it
/// will connect to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProxyDnsPolicy {
    /// Domain destinations through a proxy that resolves them remotely are
    /// refused with [`DownloadError::ProxyUnverifiable`]. IP-literal
    /// destinations are still checked and allowed. This is the default.
    #[default]
    FailClosed,
    /// The user explicitly trusts the proxy to refuse internal destinations.
    /// Local DNS is still checked as a best effort, but the connection is NOT
    /// pinned to what was checked.
    TrustProxy,
}

/// True when this proxy address makes the proxy resolve destination names.
pub(crate) fn proxy_resolves_remotely(proxy: &str) -> bool {
    Url::parse(proxy).is_ok_and(|u| matches!(u.scheme(), "http" | "https" | "socks5h" | "socks4a"))
}

/// Proxy destination rule: with a remote-resolving proxy a domain destination
/// cannot be proven public, so it is refused unless the user opted in.
pub(crate) fn check_proxy_destination(
    url: &Url,
    proxy_resolves_remotely: bool,
    policy: ProxyDnsPolicy,
    allow_private: bool,
) -> Result<(), DownloadError> {
    if allow_private || !proxy_resolves_remotely || policy == ProxyDnsPolicy::TrustProxy {
        return Ok(());
    }
    match url.host() {
        Some(Host::Domain(d)) => Err(DownloadError::ProxyUnverifiable(d.to_string())),
        _ => Ok(()),
    }
}

/// One decision per redirect hop: scheme, no HTTPS -> HTTP downgrade, limit,
/// static address rules and the proxy rule. DNS for the new host is checked
/// again by the resolver when the connection to it is made.
pub(crate) fn check_redirect(
    previous: &[Url],
    next: &Url,
    allow_private: bool,
    proxy_resolves_remotely: bool,
    policy: ProxyDnsPolicy,
) -> Result<(), DownloadError> {
    if previous.len() >= MAX_REDIRECTS {
        return Err(DownloadError::InvalidUrl("too many redirects".into()));
    }
    check_static(next, allow_private)?;
    if previous.last().is_some_and(|p| p.scheme() == "https") && next.scheme() == "http" {
        return Err(DownloadError::InvalidUrl("redirect from https to http refused".into()));
    }
    check_proxy_destination(next, proxy_resolves_remotely, policy, allow_private)
}

/// Most redirect hops followed for one request.
pub(crate) const MAX_REDIRECTS: usize = 10;

/// Name lookup, separated so tests can control DNS answers.
pub trait Lookup: Send + Sync {
    fn lookup(&self, host: &str) -> Pin<Box<dyn Future<Output = std::io::Result<Vec<IpAddr>>> + Send>>;
}

/// The operating system's resolver.
pub(crate) struct SystemLookup;

impl Lookup for SystemLookup {
    fn lookup(&self, host: &str) -> Pin<Box<dyn Future<Output = std::io::Result<Vec<IpAddr>>> + Send>> {
        let host = host.to_owned();
        Box::pin(async move { Ok(tokio::net::lookup_host((host.as_str(), 0)).await?.map(|a| a.ip()).collect()) })
    }
}

/// Resolver installed in the HTTP client. reqwest calls it for every new
/// connection, on every redirect hop, and the addresses it returns are the
/// ones connected to, so the check and the connection cannot disagree (no
/// DNS-rebinding window). TLS still verifies the certificate against, and
/// sends SNI for, the original host name.
///
/// If any returned address is forbidden the whole lookup fails (fail closed).
/// Connections already in the pool were validated when they were made and are
/// reused only for the same scheme, host and port; the app's own proxy host is
/// exempt because the user chose it.
pub(crate) struct GuardedResolver {
    lookup: Arc<dyn Lookup>,
    exempt: Vec<String>,
}

impl GuardedResolver {
    pub(crate) fn new(lookup: Arc<dyn Lookup>, exempt_host: Option<&str>) -> Self {
        Self { lookup, exempt: exempt_host.map(|h| h.trim_end_matches('.').to_ascii_lowercase()).into_iter().collect() }
    }

    pub(crate) async fn check(&self, host: &str) -> Result<Vec<IpAddr>, DownloadError> {
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        // An address literal needs no lookup (SOCKS5 passes the destination through the resolver too), but it
        // still has to be public.
        if let Ok(ip) = host.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>() {
            return if is_forbidden_ip(ip) { Err(DownloadError::BlockedHost(ip.to_string())) } else { Ok(vec![ip]) };
        }
        let ips = self
            .lookup
            .lookup(&host)
            .await
            .map_err(|e| DownloadError::InvalidUrl(format!("cannot resolve {host}: {e}")))?;
        if ips.is_empty() {
            return Err(DownloadError::InvalidUrl(format!("cannot resolve {host}: no addresses")));
        }
        if !self.exempt.contains(&host) {
            for ip in &ips {
                if is_forbidden_ip(*ip) {
                    return Err(DownloadError::BlockedHost(format!("{host} resolves to {ip}")));
                }
            }
        }
        Ok(ips)
    }
}

impl Resolve for GuardedResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        let me = Self { lookup: self.lookup.clone(), exempt: self.exempt.clone() };
        Box::pin(async move {
            let ips = me.check(&host).await.map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?;
            Ok(Box::new(ips.into_iter().map(|ip| SocketAddr::new(ip, 0))) as Addrs)
        })
    }
}

/// Full check before the first request: static rules, the proxy rule and a
/// DNS lookup (an early, readable error). It is NOT what protects the
/// connection: the resolver does that again at connect time.
pub(crate) async fn check_resolved(
    url: &Url,
    allow_private: bool,
    lookup: &Arc<dyn Lookup>,
    proxy_resolves_remotely: bool,
    policy: ProxyDnsPolicy,
    exempt_host: Option<&str>,
) -> Result<(), DownloadError> {
    check_static(url, allow_private)?;
    check_proxy_destination(url, proxy_resolves_remotely, policy, allow_private)?;
    if allow_private {
        return Ok(());
    }
    // A remote-resolving proxy never uses local DNS for the destination.
    if let Some(Host::Domain(d)) = url.host()
        && !proxy_resolves_remotely
    {
        GuardedResolver::new(lookup.clone(), exempt_host).check(d).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    fn blocked(u: &str) -> bool {
        check_static(&Url::parse(u).unwrap(), false).is_err()
    }

    #[test]
    fn blocks_local_and_private_literals() {
        for u in [
            "http://127.0.0.1/a",
            "http://10.1.2.3/a",
            "http://172.16.0.1/a",
            "http://172.31.255.255/a",
            "http://192.168.0.1/a",
            "http://169.254.169.254/latest/meta-data",
            "http://100.64.0.1/a",
            "http://100.100.100.200/a",
            "http://[::1]/a",
            "http://[fd00::1]/a",
            "http://[fd00:ec2::254]/a",
            "http://[fe80::1]/a",
            "http://[::ffff:127.0.0.1]/a",
            "http://localhost/a",
            "http://localhost./a",
            "http://printer.local/a",
            "http://metadata.google.internal/a",
            "ftp://example.com/a",
            "file:///etc/passwd",
        ] {
            assert!(blocked(u), "{u} should be blocked");
        }
    }

    #[test]
    fn blocks_reserved_and_documentation_ranges() {
        for u in [
            "http://192.0.0.192/a",
            "http://192.0.2.1/a",
            "http://198.18.0.1/a",
            "http://198.19.255.254/a",
            "http://198.51.100.1/a",
            "http://203.0.113.9/a",
            "http://240.0.0.1/a",
            "http://255.255.255.255/a",
            "http://168.63.129.16/a",
            "http://0.0.0.0/a",
            "http://[2001:db8::1]/a",
            "http://[fec0::1]/a",
            "http://[100::1]/a",
            "http://[2001:0:4136:e378:8000:63bf:3fff:fdd2]/a",
        ] {
            assert!(blocked(u), "{u} should be blocked");
        }
    }

    #[test]
    fn blocks_ipv6_forms_that_embed_ipv4() {
        for u in [
            "http://[::127.0.0.1]/a",        // IPv4-compatible
            "http://[::ffff:10.0.0.1]/a",    // IPv4-mapped
            "http://[::ffff:a9fe:a9fe]/a",   // mapped 169.254.169.254, hex form
            "http://[64:ff9b::7f00:1]/a",    // NAT64 of 127.0.0.1
            "http://[64:ff9b::a9fe:a9fe]/a", // NAT64 of 169.254.169.254
            "http://[2002:7f00:1::]/a",      // 6to4 of 127.0.0.1
            "http://[2002:c0a8:101::1]/a",   // 6to4 of 192.168.1.1
        ] {
            assert!(blocked(u), "{u} should be blocked");
        }
    }

    #[test]
    fn blocks_alternative_spellings_of_loopback() {
        // The URL parser turns decimal, hex, octal and short forms into the dotted address.
        for u in [
            "http://2130706433/a",
            "http://0x7f000001/a",
            "http://0x7f.0.0.1/a",
            "http://017700000001/a",
            "http://127.1/a",
            "http://0177.0.0.1/a",
            "http://127.0.0.1./a",
            "http://%31%32%37.0.0.1/a",
            "http://user:pw@127.0.0.1/a",
            "http://127.0.0.1:8080@127.0.0.1/a",
        ] {
            assert!(blocked(u), "{u} should be blocked");
        }
    }

    #[test]
    fn allows_public_addresses() {
        assert!(!blocked("https://example.com/a"));
        assert!(!blocked("http://93.184.216.34/a"));
        assert!(!blocked("http://8.8.8.8/a"));
        assert!(!blocked("http://1.1.1.1/a"));
        assert!(!blocked("https://[2606:4700:4700::1111]/a"));
        assert!(!blocked("https://[2a00:1450:4001::200e]/a"));
        assert!(!blocked("http://[64:ff9b::808:808]/a")); // NAT64 of 8.8.8.8 is public
    }

    // ---- resolver ----

    /// Scripted DNS: answers per host, in order; the last answer repeats.
    struct Script {
        answers: Mutex<HashMap<String, Vec<Vec<IpAddr>>>>,
        calls: Mutex<HashMap<String, usize>>,
    }

    impl Script {
        fn new(entries: &[(&str, Vec<Vec<&str>>)]) -> Arc<Self> {
            let answers = entries
                .iter()
                .map(|(h, seq)| {
                    (h.to_string(), seq.iter().map(|a| a.iter().map(|i| i.parse().unwrap()).collect()).collect())
                })
                .collect();
            Arc::new(Self { answers: Mutex::new(answers), calls: Mutex::new(HashMap::new()) })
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
            let r = match self.answers.lock().unwrap().get(host) {
                Some(seq) => Ok(seq[(n - 1).min(seq.len() - 1)].clone()),
                None => Err(std::io::Error::new(std::io::ErrorKind::NotFound, "no such host")),
            };
            Box::pin(async move { r })
        }
    }

    fn resolver(s: &Arc<Script>) -> GuardedResolver {
        GuardedResolver::new(s.clone(), None)
    }

    #[tokio::test]
    async fn resolver_allows_public_answers() {
        let s = Script::new(&[("good.test", vec![vec!["93.184.216.34", "2606:4700:4700::1111"]])]);
        assert_eq!(resolver(&s).check("good.test").await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn resolver_rejects_a_name_that_points_inside() {
        let s = Script::new(&[
            ("lan.test", vec![vec!["10.0.0.5"]]),
            ("lo.test", vec![vec!["127.0.0.1"]]),
            ("meta.test", vec![vec!["169.254.169.254"]]),
            ("v6.test", vec![vec!["::1"]]),
            ("mapped.test", vec![vec!["::ffff:192.168.1.1"]]),
        ]);
        for h in ["lan.test", "lo.test", "meta.test", "v6.test", "mapped.test"] {
            let e = resolver(&s).check(h).await.unwrap_err();
            assert!(matches!(e, DownloadError::BlockedHost(_)), "{h}: {e:?}");
        }
    }

    #[tokio::test]
    async fn one_forbidden_address_among_public_ones_rejects_the_whole_answer() {
        let s = Script::new(&[("mixed.test", vec![vec!["93.184.216.34", "127.0.0.1"]])]);
        assert!(matches!(resolver(&s).check("mixed.test").await, Err(DownloadError::BlockedHost(_))));
    }

    #[tokio::test]
    async fn unresolvable_and_empty_answers_fail_closed() {
        let s = Script::new(&[("empty.test", vec![vec![]])]);
        assert!(matches!(resolver(&s).check("empty.test").await, Err(DownloadError::InvalidUrl(_))));
        assert!(matches!(resolver(&s).check("nope.test").await, Err(DownloadError::InvalidUrl(_))));
    }

    #[tokio::test]
    async fn rebinding_between_check_and_connect_is_caught() {
        // First answer (the early check) is public, the second (the connect) is the metadata address.
        let s = Script::new(&[("rebind.test", vec![vec!["93.184.216.34"], vec!["169.254.169.254"]])]);
        let r = resolver(&s);
        assert!(r.check("rebind.test").await.is_ok());
        assert!(matches!(r.check("rebind.test").await, Err(DownloadError::BlockedHost(_))));
        assert_eq!(s.calls("rebind.test"), 2, "every connection must resolve again");
    }

    #[tokio::test]
    async fn address_literals_are_checked_without_a_lookup() {
        let s = Script::new(&[]);
        let r = resolver(&s);
        assert_eq!(r.check("93.184.216.34").await.unwrap(), vec!["93.184.216.34".parse::<IpAddr>().unwrap()]);
        assert!(r.check("[2606:4700:4700::1111]").await.is_ok());
        assert!(matches!(r.check("127.0.0.1").await, Err(DownloadError::BlockedHost(_))));
        assert!(matches!(r.check("::1").await, Err(DownloadError::BlockedHost(_))));
        assert_eq!(s.calls("127.0.0.1"), 0);
    }

    #[tokio::test]
    async fn the_users_own_proxy_host_is_exempt() {
        let s = Script::new(&[("proxy.lan", vec![vec!["192.168.1.10"]])]);
        let r = GuardedResolver::new(s.clone(), Some("proxy.lan"));
        assert!(r.check("proxy.lan").await.is_ok());
        assert!(matches!(resolver(&s).check("proxy.lan").await, Err(DownloadError::BlockedHost(_))));
    }

    #[tokio::test]
    async fn check_resolved_stops_before_any_request() {
        let s = Script::new(&[("lan.test", vec![vec!["10.0.0.5"]]), ("good.test", vec![vec!["93.184.216.34"]])]);
        let lookup: Arc<dyn Lookup> = s.clone();
        let f = |u: &str| {
            let lookup = lookup.clone();
            let u = Url::parse(u).unwrap();
            async move { check_resolved(&u, false, &lookup, false, ProxyDnsPolicy::FailClosed, None).await }
        };
        assert!(f("http://good.test/a").await.is_ok());
        assert!(matches!(f("http://lan.test/a").await, Err(DownloadError::BlockedHost(_))));
        assert!(matches!(f("http://127.0.0.1/a").await, Err(DownloadError::BlockedHost(_))));
    }

    // ---- redirects ----

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    fn hop(prev: &[&str], next: &str) -> Result<(), DownloadError> {
        let prev: Vec<Url> = prev.iter().map(|p| u(p)).collect();
        check_redirect(&prev, &u(next), false, false, ProxyDnsPolicy::FailClosed)
    }

    #[test]
    fn redirect_to_public_https_is_followed() {
        assert!(hop(&["https://a.example/x"], "https://cdn.example/y").is_ok());
        assert!(hop(&["http://a.example/x"], "https://a.example/x").is_ok(), "upgrade is fine");
    }

    #[test]
    fn redirect_to_internal_targets_is_refused() {
        for next in [
            "http://127.0.0.1/admin",
            "http://169.254.169.254/latest/meta-data",
            "http://10.0.0.1/",
            "http://[::1]/",
            "http://localhost:8080/",
            "http://metadata.google.internal/computeMetadata/v1/",
            "http://2130706433/",
        ] {
            assert!(hop(&["http://a.example/x"], next).is_err(), "{next}");
        }
    }

    #[test]
    fn redirect_to_another_scheme_is_refused() {
        for next in [
            "ftp://a.example/x",
            "file:///etc/passwd",
            "gopher://a.example/",
            "data:text/plain,hi",
            "javascript:alert(1)",
        ] {
            assert!(matches!(hop(&["https://a.example/x"], next), Err(DownloadError::InvalidUrl(_))), "{next}");
        }
    }

    #[test]
    fn https_to_http_downgrade_is_refused() {
        let e = hop(&["https://a.example/x"], "http://a.example/x").unwrap_err();
        assert!(e.to_string().contains("https to http"), "{e}");
    }

    #[test]
    fn every_hop_of_a_chain_is_checked_and_the_chain_is_limited() {
        // Hop 3 of 3 is the bad one; earlier hops were fine.
        let chain = ["https://a.example/1", "https://b.example/2", "https://c.example/3"];
        assert!(hop(&chain, "https://d.example/4").is_ok());
        assert!(hop(&chain, "https://127.0.0.1/4").is_err());
        let long: Vec<String> = (0..MAX_REDIRECTS).map(|i| format!("https://h{i}.example/")).collect();
        let long: Vec<&str> = long.iter().map(String::as_str).collect();
        let e = hop(&long, "https://ok.example/").unwrap_err();
        assert!(e.to_string().contains("too many redirects"), "{e}");
    }

    // ---- proxies ----

    #[test]
    fn proxy_dns_behaviour_per_scheme() {
        assert!(proxy_resolves_remotely("http://127.0.0.1:8080"));
        assert!(proxy_resolves_remotely("https://proxy.example:443"));
        assert!(proxy_resolves_remotely("socks5h://127.0.0.1:1080"));
        assert!(!proxy_resolves_remotely("socks5://127.0.0.1:1080"), "socks5 resolves locally");
    }

    #[test]
    fn remote_resolving_proxy_cannot_prove_a_domain_so_it_fails_closed() {
        let domain = u("https://example.com/file");
        let literal = u("https://93.184.216.34/file");
        let d = |url: &Url, remote, policy| check_proxy_destination(url, remote, policy, false);
        assert!(matches!(d(&domain, true, ProxyDnsPolicy::FailClosed), Err(DownloadError::ProxyUnverifiable(_))));
        assert!(d(&literal, true, ProxyDnsPolicy::FailClosed).is_ok(), "a literal address is checked statically");
        assert!(d(&domain, false, ProxyDnsPolicy::FailClosed).is_ok(), "local DNS is pinned by the resolver");
        assert!(d(&domain, true, ProxyDnsPolicy::TrustProxy).is_ok(), "explicit opt-in");
        assert!(check_proxy_destination(&domain, true, ProxyDnsPolicy::FailClosed, true).is_ok(), "private mode");
        // A redirect hop through such a proxy is judged the same way.
        let r = check_redirect(&[u("https://93.184.216.34/")], &domain, false, true, ProxyDnsPolicy::FailClosed);
        assert!(matches!(r, Err(DownloadError::ProxyUnverifiable(_))));
    }
}
