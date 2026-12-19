use crate::error::DownloadError;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use url::{Host, Url};

fn forbidden_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || (o[0] == 100 && (64..128).contains(&o[1])) // CGNAT
        || o[0] == 0
}

fn forbidden_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return forbidden_v4(v4);
    }
    let seg = ip.segments();
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (seg[0] & 0xfe00) == 0xfc00 // unique local
        || (seg[0] & 0xffc0) == 0xfe80 // link local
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
/// and obviously local names.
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

/// Full check for the first request: static rules plus DNS resolution.
/// DNS can change between this check and the connection, so redirect hops are
/// re-checked statically and hosts remain untrusted input.
pub(crate) async fn check_resolved(url: &Url, allow_private: bool) -> Result<(), DownloadError> {
    check_static(url, allow_private)?;
    if allow_private {
        return Ok(());
    }
    if let Some(Host::Domain(d)) = url.host() {
        let port = url.port_or_known_default().unwrap_or(80);
        let addrs = tokio::net::lookup_host((d, port))
            .await
            .map_err(|e| DownloadError::InvalidUrl(format!("cannot resolve {d}: {e}")))?;
        for a in addrs {
            if is_forbidden_ip(a.ip()) {
                return Err(DownloadError::BlockedHost(format!("{d} resolves to {}", a.ip())));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocked(u: &str) -> bool {
        check_static(&Url::parse(u).unwrap(), false).is_err()
    }

    #[test]
    fn blocks_local_and_private_literals() {
        for u in [
            "http://127.0.0.1/a",
            "http://10.1.2.3/a",
            "http://192.168.0.1/a",
            "http://169.254.169.254/latest/meta-data",
            "http://100.64.0.1/a",
            "http://[::1]/a",
            "http://[fd00::1]/a",
            "http://[::ffff:127.0.0.1]/a",
            "http://localhost/a",
            "http://printer.local/a",
            "ftp://example.com/a",
        ] {
            assert!(blocked(u), "{u} should be blocked");
        }
    }

    #[test]
    fn allows_public_addresses() {
        assert!(!blocked("https://example.com/a"));
        assert!(!blocked("http://93.184.216.34/a"));
    }
}
