//! Nova download core: segmented, resumable HTTP(S) downloads whose result is
//! only published after the integrity layer has verified it.

mod engine;
mod error;
mod filename;
mod limiter;
mod proxy_auth;
mod routes;
mod state;
mod url_policy;
mod writer;

pub use engine::{
    DownloadOptions, DownloadOutcome, Downloader, DownloaderConfig, FetchedPage, MAX_CONNECTIONS, Probe, Progress,
    ProgressFn,
};
pub use error::DownloadError;
pub use filename::{sanitize_filename, suggest_filename};
pub use limiter::RateLimiter;
pub use proxy_auth::{ProxyAuth, ProxyAuthProvider};
pub use routes::{Cell, MultipathOptions, Route, RouteStat, RouteTable, SessionStats, Snapshot};
pub use tokio_util::sync::CancellationToken;
pub use url_policy::{Lookup, ProxyDnsPolicy, is_forbidden_ip};

/// Installs the TLS crypto provider. Safe to call repeatedly; call once at
/// process start before creating a [`Downloader`].
pub fn init_tls() {
    // ring is used because it builds on Windows and Android without extra
    // toolchains; it lacks post-quantum key exchange (tracked in the spec).
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
}
