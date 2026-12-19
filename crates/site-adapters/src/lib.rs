//! Instagram and TikTok adapters.
//!
//! Both are thin: they recognise their service's URLs, refuse what cannot be
//! served legitimately (for example stories without a user-authorised
//! session), pace requests, and delegate extraction to the yt-dlp bridge. All
//! downloading, muxing and validation stays in the shared media engine.

mod instagram;
mod rate;
mod tiktok;

pub use instagram::InstagramAdapter;
pub use rate::RateGate;
pub use tiktok::TikTokAdapter;

use std::sync::Arc;

/// Convenience: every adapter this crate provides, with default pacing.
pub fn default_adapters() -> Vec<Arc<dyn nova_media_engine::SiteAdapter>> {
    vec![Arc::new(InstagramAdapter::default()), Arc::new(TikTokAdapter::default())]
}

/// True when `host` is `domain` or a subdomain of it (`evilinstagram.com`
/// must not match `instagram.com`).
pub(crate) fn host_is(host: &str, domain: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    host == domain || host.ends_with(&format!(".{domain}"))
}
