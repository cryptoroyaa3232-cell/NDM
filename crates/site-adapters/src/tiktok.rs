use crate::{RateGate, host_is};
use async_trait::async_trait;
use nova_media_engine::{AdapterContext, MediaError, MediaInfo, SiteAdapter, inspect_with_ytdlp};
use url::Url;

#[derive(Default)]
pub struct TikTokAdapter {
    gate: RateGate,
}

impl TikTokAdapter {
    pub fn with_gate(gate: RateGate) -> Self {
        Self { gate }
    }
}

/// `/@user/video/<id>`, `/@user/photo/<id>`, `/t/<code>`, and the short-link
/// hosts `vm.`/`vt.` whose path is a code.
fn is_content(url: &Url) -> bool {
    let host = url.host_str().unwrap_or("");
    let segs: Vec<&str> = url.path_segments().map(|s| s.filter(|p| !p.is_empty()).collect()).unwrap_or_default();
    match segs.as_slice() {
        [user, "video" | "photo", id] => user.starts_with('@') && !id.is_empty(),
        ["t", code] => !code.is_empty(),
        [code] if host.starts_with("vm.") || host.starts_with("vt.") => !code.is_empty(),
        _ => false,
    }
}

#[async_trait]
impl SiteAdapter for TikTokAdapter {
    fn id(&self) -> &'static str {
        "tiktok"
    }
    fn version(&self) -> &'static str {
        "1.0.0"
    }
    fn can_handle(&self, url: &Url) -> bool {
        url.host_str().is_some_and(|h| host_is(h, "tiktok.com"))
    }

    async fn inspect(&self, url: &Url, ctx: &AdapterContext) -> Result<MediaInfo, MediaError> {
        if !is_content(url) {
            return Err(MediaError::UnsupportedSource);
        }
        let mut clean = url.clone();
        clean.set_query(None);
        clean.set_fragment(None);
        if !self.gate.wait(&ctx.cancel).await {
            return Err(MediaError::Cancelled);
        }
        inspect_with_ytdlp(self.id(), &clean, ctx, false).await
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
        assert!(is_content(&u("https://www.tiktok.com/@user/video/7300000000000000000?_t=x")));
        assert!(is_content(&u("https://www.tiktok.com/@user/photo/7300000000000000000")));
        assert!(is_content(&u("https://www.tiktok.com/t/ZTabc123/")));
        assert!(is_content(&u("https://vm.tiktok.com/ZSabc123/")));
        assert!(!is_content(&u("https://www.tiktok.com/@user")));
        assert!(!is_content(&u("https://www.tiktok.com/foryou")));
    }

    #[test]
    fn host_matching_rejects_lookalikes() {
        let a = TikTokAdapter::default();
        assert!(a.can_handle(&u("https://www.tiktok.com/@u/video/1")));
        assert!(!a.can_handle(&u("https://nottiktok.com/@u/video/1")));
    }
}
