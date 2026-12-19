use nova_integrity::FinalizeError;
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error("invalid URL: {0}")]
    InvalidUrl(String),
    #[error("destination host is not allowed: {0}")]
    BlockedHost(String),
    #[error("destination already exists: {0}")]
    DestinationExists(PathBuf),
    #[error("server answered HTTP {status}")]
    HttpStatus { status: u16 },
    #[error("network error: {0}")]
    Network(#[from] reqwest::Error),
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
