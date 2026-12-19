//! Link checks that do not depend on any AI: the AI's opinion is never the only safety check.

use serde::Serialize;
use url::{Host, Url};

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Signal {
    /// Stable code for the app to translate, such as `ip_host`.
    pub code: &'static str,
    /// `info`, `warn` or `high`.
    pub level: &'static str,
}

const RUN: &[&str] = &["exe", "msi", "bat", "cmd", "scr", "ps1", "vbs", "js", "jar", "apk", "lnk", "com", "pif", "hta", "dll"];
const DOC: &[&str] = &["pdf", "doc", "docx", "xls", "xlsx", "jpg", "jpeg", "png", "mp4", "mp3", "txt", "zip", "rar"];
const SHORTENERS: &[&str] = &["bit.ly", "tinyurl.com", "t.co", "goo.gl", "is.gd", "cutt.ly", "rb.gy", "shorturl.at", "ow.ly", "tiny.cc"];

pub fn signals(raw: &str) -> Vec<Signal> {
    let mut out = Vec::new();
    let Ok(u) = Url::parse(raw) else { return vec![Signal { code: "bad_url", level: "high" }] };
    if u.scheme() == "http" {
        out.push(Signal { code: "no_https", level: "warn" });
    }
    if !u.username().is_empty() || u.password().is_some() {
        out.push(Signal { code: "credentials_in_url", level: "warn" });
    }
    match u.host() {
        Some(Host::Ipv4(_)) | Some(Host::Ipv6(_)) => out.push(Signal { code: "ip_host", level: "warn" }),
        Some(Host::Domain(d)) => {
            let d = d.to_ascii_lowercase();
            if d.split('.').any(|l| l.starts_with("xn--")) {
                out.push(Signal { code: "punycode_host", level: "warn" });
            }
            if d.split('.').count() > 5 {
                out.push(Signal { code: "many_subdomains", level: "info" });
            }
            if SHORTENERS.contains(&d.as_str()) {
                out.push(Signal { code: "url_shortener", level: "info" });
            }
        }
        None => {}
    }
    if u.port().is_some_and(|p| ![80, 443, 8080, 8443].contains(&p)) {
        out.push(Signal { code: "odd_port", level: "info" });
    }
    let file = u.path_segments().and_then(|mut s| s.next_back()).unwrap_or("").to_ascii_lowercase();
    let parts: Vec<&str> = file.split('.').collect();
    if let Some(last) = parts.last().filter(|_| parts.len() > 1) {
        if RUN.contains(last) {
            out.push(Signal { code: "runs_code", level: "warn" });
            // "invoice.pdf.exe": a document name hiding a program
            if parts.len() > 2 && DOC.contains(&parts[parts.len() - 2]) {
                out.push(Signal { code: "double_extension", level: "high" });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn codes(u: &str) -> Vec<&'static str> {
        signals(u).into_iter().map(|s| s.code).collect()
    }

    #[test]
    fn plain_https_file_has_no_signals() {
        assert!(codes("https://example.com/files/book.pdf").is_empty());
    }

    #[test]
    fn suspicious_links_are_flagged_without_any_ai() {
        assert!(codes("http://example.com/a.zip").contains(&"no_https"));
        assert!(codes("https://192.168.1.5/setup.exe").contains(&"ip_host"));
        assert!(codes("https://example.com/invoice.pdf.exe").contains(&"double_extension"));
        assert!(codes("https://bit.ly/abc").contains(&"url_shortener"));
        assert!(codes("https://xn--pple-43d.com/x").contains(&"punycode_host"));
        assert!(codes("not a url").contains(&"bad_url"));
        assert!(codes("https://u:p@example.com/a.zip").contains(&"credentials_in_url"));
    }
}
