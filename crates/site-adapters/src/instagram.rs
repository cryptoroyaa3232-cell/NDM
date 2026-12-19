use crate::{RateGate, host_is};
use async_trait::async_trait;
use nova_media_engine::{AdapterContext, MediaError, MediaInfo, SiteAdapter, inspect_with_ytdlp};
use url::Url;

#[derive(Default)]
pub struct InstagramAdapter {
    gate: RateGate,
}

impl InstagramAdapter {
    pub fn with_gate(gate: RateGate) -> Self {
        Self { gate }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Kind {
    /// Single post or carousel (`/p/`).
    Post,
    Reel,
    /// IGTV (`/tv/`).
    Tv,
    /// Needs an authorised session by definition.
    Story,
}

fn classify(url: &Url) -> Option<Kind> {
    let mut seg = url.path_segments()?;
    let first = seg.next()?;
    let second = seg.next();
    // `/<user>/reel/<id>/` and `/<user>/p/<id>/` forms
    let (kind, id) = match (first, second) {
        ("p", id) => (Kind::Post, id),
        ("reel" | "reels", id) => (Kind::Reel, id),
        ("tv", id) => (Kind::Tv, id),
        ("stories", id) => (Kind::Story, id),
        (_, Some("p")) => (Kind::Post, seg.next()),
        (_, Some("reel")) => (Kind::Reel, seg.next()),
        _ => return None,
    };
    id.filter(|i| !i.is_empty()).map(|_| kind)
}

#[async_trait]
impl SiteAdapter for InstagramAdapter {
    fn id(&self) -> &'static str {
        "instagram"
    }
    fn version(&self) -> &'static str {
        "1.0.0"
    }
    fn can_handle(&self, url: &Url) -> bool {
        url.host_str().is_some_and(|h| host_is(h, "instagram.com") || host_is(h, "instagr.am"))
    }

    async fn inspect(&self, url: &Url, ctx: &AdapterContext) -> Result<MediaInfo, MediaError> {
        let kind = classify(url).ok_or(MediaError::UnsupportedSource)?;
        if kind == Kind::Story && ctx.cookies.is_none() {
            return Err(MediaError::LoginRequired);
        }
        // Tracking parameters (`igsh`, `utm_*`) add nothing and identify the sharer.
        let mut clean = url.clone();
        clean.set_query(None);
        clean.set_fragment(None);
        if !self.gate.wait(&ctx.cancel).await {
            return Err(MediaError::Cancelled);
        }
        inspect_with_ytdlp(self.id(), &clean, ctx, kind == Kind::Post).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn recognises_content_urls() {
        assert_eq!(classify(&u("https://www.instagram.com/reel/ABC123/")), Some(Kind::Reel));
        assert_eq!(classify(&u("https://www.instagram.com/p/XYZ/?igsh=1")), Some(Kind::Post));
        assert_eq!(classify(&u("https://www.instagram.com/someone/reel/ABC/")), Some(Kind::Reel));
        assert_eq!(classify(&u("https://www.instagram.com/stories/someone/123/")), Some(Kind::Story));
        assert_eq!(classify(&u("https://www.instagram.com/someone/")), None);
        assert_eq!(classify(&u("https://www.instagram.com/p/")), None);
    }

    #[test]
    fn host_matching_rejects_lookalikes() {
        let a = InstagramAdapter::default();
        assert!(a.can_handle(&u("https://instagram.com/reel/a/")));
        assert!(a.can_handle(&u("https://m.instagram.com/reel/a/")));
        assert!(!a.can_handle(&u("https://evilinstagram.com/reel/a/")));
        assert!(!a.can_handle(&u("https://instagram.com.evil.test/reel/a/")));
    }
}
