use nova_integrity::FinalizeError;
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error("invalid URL: {0}")]
    InvalidUrl(String),
    #[error("destination host is not allowed: {0}")]
    BlockedHost(String),
    #[error(
        "destination '{0}' cannot be verified: the proxy resolves names itself, so NDM cannot prove the address is \
         public (see ProxyDnsPolicy)"
    )]
    ProxyUnverifiable(String),
    #[error("destination already exists: {0}")]
    DestinationExists(PathBuf),
    #[error("server answered HTTP {status}")]
    HttpStatus { status: u16 },
    #[error("network error: {0}")]
    Network(reqwest::Error),
    #[error("the source changed during the download: {0}")]
    SourceChanged(String),
    #[error("unexpected server response: {0}")]
    Protocol(String),
    #[error("connection ended early: received {received} of {expected} bytes")]
    Truncated { expected: u64, received: u64 },
    #[error("download cancelled")]
    Cancelled,
    #[error("response larger than the allowed {0} bytes")]
    TooLarge(u64),
    #[error("integrity check failed: {0}")]
    Integrity(#[from] FinalizeError),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    #[error("the file writer stopped unexpectedly")]
    WriterClosed,
}

impl DownloadError {
    /// Whether retrying the same request can plausibly succeed.
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Network(e) => !(e.is_builder() || e.is_redirect()),
            Self::HttpStatus { status } => matches!(*status, 408 | 425 | 429 | 500..=599),
            Self::Truncated { .. } => true,
            _ => false,
        }
    }
}

impl From<reqwest::Error> for DownloadError {
    /// Policy refusals travel inside reqwest errors (from the resolver and the redirect policy); hand them back
    /// as what they are so callers and the UI can tell "blocked" from "network down".
    fn from(e: reqwest::Error) -> Self {
        let mut source = std::error::Error::source(&e);
        while let Some(s) = source {
            if let Some(d) = s.downcast_ref::<DownloadError>() {
                match d {
                    Self::BlockedHost(h) => return Self::BlockedHost(h.clone()),
                    Self::InvalidUrl(m) => return Self::InvalidUrl(m.clone()),
                    Self::ProxyUnverifiable(h) => return Self::ProxyUnverifiable(h.clone()),
                    _ => {}
                }
            }
            source = s.source();
        }
        Self::Network(e)
    }
}
