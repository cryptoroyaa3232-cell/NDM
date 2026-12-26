//! Proxy credentials as the engine sees them: asked for when a client is built, never stored in the settings.

/// Username and password for a proxy. The values never appear in `Debug` output.
#[derive(Clone)]
pub struct ProxyAuth {
    pub username: String,
    pub password: String,
}

impl std::fmt::Debug for ProxyAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ProxyAuth(<redacted>)")
    }
}

/// Where proxy credentials come from (the operating system's credential store in the apps).
///
/// [`crate::Downloader`] calls this only while it builds a client, uses the answer for that client and drops its
/// own copy. An `Err` carries no secret and makes the build fail instead of silently going without credentials.
pub trait ProxyAuthProvider: Send + Sync {
    fn credentials(&self) -> Result<Option<ProxyAuth>, String>;
}
