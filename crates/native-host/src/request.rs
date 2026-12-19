use serde::{Deserialize, Serialize};
use std::fmt;
use url::Url;

const MAX_URL: usize = 8192;
const MAX_FILENAME: usize = 255;
const MAX_USER_AGENT: usize = 512;
const MAX_COOKIE: usize = 16 * 1024;
const MAX_SHORT: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffKind {
    /// A plain file the browser would have downloaded.
    File,
    /// A page or stream address for Nova's media engine (YouTube, HLS, DASH…).
    Media,
}

/// Why a request was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reject {
    Malformed,
    BadUrl,
    Scheme,
}

impl fmt::Display for Reject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Malformed => "the message is not valid JSON of a known type",
            Self::BadUrl => "the address is missing, too long or not a valid URL",
            Self::Scheme => "only http and https addresses are accepted",
        })
    }
}

impl std::error::Error for Reject {}

/// What the extension may send. Anything else is refused.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Incoming {
    Ping,
    Download(Raw),
    Media(Raw),
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Raw {
    pub url: String,
    pub filename: Option<String>,
    pub referrer: Option<String>,
    pub user_agent: Option<String>,
    pub cookie: Option<String>,
    pub size: Option<u64>,
    pub mime: Option<String>,
    pub browser: Option<String>,
}

impl Incoming {
    pub fn parse(bytes: &[u8]) -> Result<Self, Reject> {
        serde_json::from_slice(bytes).map_err(|_| Reject::Malformed)
    }
}

/// A validated download request waiting in the app's inbox.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Handoff {
    pub v: u32,
    pub kind: HandoffKind,
    pub url: String,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub referrer: Option<String>,
    #[serde(default)]
    pub user_agent: Option<String>,
    /// A `Cookie` header value. Kept in the inbox file only until the app reads it.
    #[serde(default)]
    pub cookie: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub mime: Option<String>,
    #[serde(default)]
    pub browser: Option<String>,
}

/// Trimmed text without control characters (they would end up in HTTP headers).
fn text(v: &Option<String>, max: usize) -> Option<String> {
    let t = v.as_deref()?.trim();
    (!t.is_empty() && t.len() <= max && !t.chars().any(char::is_control)).then(|| t.to_string())
}

fn http_url(v: &str) -> Result<Url, Reject> {
    let v = v.trim();
    if v.is_empty() || v.len() > MAX_URL || v.chars().any(char::is_control) {
        return Err(Reject::BadUrl);
    }
    let u = Url::parse(v).map_err(|_| Reject::BadUrl)?;
    if !matches!(u.scheme(), "http" | "https") {
        return Err(Reject::Scheme);
    }
    if u.host_str().is_none_or(str::is_empty) {
        return Err(Reject::BadUrl);
    }
    Ok(u)
}

impl Handoff {
    pub fn from_raw(kind: HandoffKind, raw: Raw) -> Result<Self, Reject> {
        Self {
            v: crate::PROTOCOL,
            kind,
            url: raw.url,
            filename: raw.filename,
            referrer: raw.referrer,
            user_agent: raw.user_agent,
            cookie: raw.cookie,
            size: raw.size,
            mime: raw.mime,
            browser: raw.browser,
        }
        .sanitized()
    }

    /// Applies every limit again. The app calls this on files it reads from the
    /// inbox, so a hand-made file gets the same treatment as a browser request.
    pub fn sanitized(self) -> Result<Self, Reject> {
        if self.v != crate::PROTOCOL {
            return Err(Reject::Malformed);
        }
        let url = http_url(&self.url)?;
        // Optional parts are dropped when invalid; only the address is essential.
        let referrer = self.referrer.as_deref().and_then(|r| http_url(r).ok()).map(|u| u.to_string());
        Ok(Self {
            v: self.v,
            kind: self.kind,
            url: url.to_string(),
            filename: text(&self.filename, MAX_FILENAME),
            referrer,
            user_agent: text(&self.user_agent, MAX_USER_AGENT),
            cookie: text(&self.cookie, MAX_COOKIE),
            size: self.size,
            mime: text(&self.mime, MAX_SHORT),
            browser: text(&self.browser, MAX_SHORT),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(url: &str) -> Raw {
        Raw { url: url.into(), ..Default::default() }
    }

    #[test]
    fn only_http_and_https_pass() {
        assert!(Handoff::from_raw(HandoffKind::File, raw("https://example.com/a.zip")).is_ok());
        assert!(Handoff::from_raw(HandoffKind::File, raw("http://example.com/a.zip")).is_ok());
        for bad in ["file:///etc/passwd", "javascript:alert(1)", "data:text/plain,hi", "ftp://x/y", "blob:https://a/b"]
        {
            assert_eq!(Handoff::from_raw(HandoffKind::File, raw(bad)).unwrap_err(), Reject::Scheme, "{bad}");
        }
        for bad in ["", "not a url", "https://", "https://exa\nmple.com/"] {
            assert_eq!(Handoff::from_raw(HandoffKind::File, raw(bad)).unwrap_err(), Reject::BadUrl, "{bad:?}");
        }
        let long = format!("https://example.com/{}", "a".repeat(9000));
        assert_eq!(Handoff::from_raw(HandoffKind::File, raw(&long)).unwrap_err(), Reject::BadUrl);
    }

    #[test]
    fn header_injection_is_dropped() {
        let h = Handoff::from_raw(
            HandoffKind::File,
            Raw {
                url: "https://example.com/a.zip".into(),
                cookie: Some("sid=1\r\nX-Evil: yes".into()),
                user_agent: Some("UA\nInjected: 1".into()),
                referrer: Some("javascript:alert(1)".into()),
                filename: Some("a\u{0}.zip".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(h.cookie.is_none() && h.user_agent.is_none() && h.referrer.is_none() && h.filename.is_none());
    }

    #[test]
    fn good_optional_fields_are_kept_and_trimmed() {
        let h = Handoff::from_raw(
            HandoffKind::Media,
            Raw {
                url: " https://example.com/v ".into(),
                cookie: Some(" sid=1; t=2 ".into()),
                referrer: Some("https://example.com/page".into()),
                filename: Some("movie.mp4".into()),
                size: Some(42),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(h.cookie.as_deref(), Some("sid=1; t=2"));
        assert_eq!(h.referrer.as_deref(), Some("https://example.com/page"));
        assert_eq!((h.kind, h.size), (HandoffKind::Media, Some(42)));
    }

    #[test]
    fn unknown_types_and_garbage_are_malformed() {
        assert!(matches!(Incoming::parse(br#"{"type":"ping"}"#), Ok(Incoming::Ping)));
        assert!(matches!(Incoming::parse(br#"{"type":"download","url":"https://a.b/c"}"#), Ok(Incoming::Download(_))));
        for bad in [&br#"{"type":"exec","cmd":"calc"}"#[..], b"[]", b"not json", br#"{"url":"https://a.b"}"#] {
            assert_eq!(Incoming::parse(bad).unwrap_err(), Reject::Malformed);
        }
    }

    #[test]
    fn a_file_with_the_wrong_protocol_version_is_refused() {
        let mut h = Handoff::from_raw(HandoffKind::File, raw("https://example.com/a")).unwrap();
        h.v = 99;
        assert_eq!(h.sanitized().unwrap_err(), Reject::Malformed);
    }
}
