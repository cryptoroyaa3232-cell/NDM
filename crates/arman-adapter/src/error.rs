use std::path::PathBuf;

/// Why the ArmanVPN core could not be used. No variant carries a password or a token.
#[derive(Debug, thiserror::Error)]
pub enum ArmanError {
    #[error("the ArmanVPN core cannot be read at {path}: {source}")]
    CoreUnreadable { path: PathBuf, source: std::io::Error },
    #[error("the ArmanVPN core is not the pinned build (SHA-256 {actual}); it was not started")]
    ChecksumMismatch { actual: String },
    #[error("another ArmanVPN core already serves this data folder")]
    AlreadyRunning,
    #[error("the local port for the ArmanVPN API is taken by another program")]
    PortInUse,
    #[error("10810 and 10820 belong to the standalone ArmanVPN app and are not used by NDM")]
    ReservedPort,
    #[error("the ArmanVPN core did not start: {0}")]
    StartFailed(String),
    #[error("the ArmanVPN core did not become ready in time")]
    StartTimeout,
    #[error("the ArmanVPN core is no longer running")]
    CoreExited,
    #[error("the ArmanVPN proxy is not ready (phase {phase}{})", code.as_deref().map(|c| format!(", {c}")).unwrap_or_default())]
    NotReady { phase: String, code: Option<String> },
    /// A setting of the running core breaks NDM's rules. The proxy has been told to turn off.
    #[error("the ArmanVPN core is not configured as NDM requires: {}", .0.join(", "))]
    PolicyViolation(Vec<&'static str>),
    #[error("the ArmanVPN API failed: {0}")]
    Api(String),
    #[error("ArmanVPN adapter I/O error: {0}")]
    Io(#[from] std::io::Error),
}
