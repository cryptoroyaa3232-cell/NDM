use crate::classify::{FailureClass, classify_failure};
use crate::cookies::CookieFile;
use crate::model::ExtractedMedia;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;
use url::Url;

#[derive(Debug, thiserror::Error)]
pub enum BridgeError {
    #[error("yt-dlp binary not found at {0}")]
    BinaryMissing(PathBuf),
    #[error("yt-dlp binary does not match the pinned SHA-256 (expected {expected}, found {actual})")]
    BinaryHashMismatch { expected: String, actual: String },
    #[error("unsupported URL for extraction: {0}")]
    InvalidUrl(String),
    #[error("could not start yt-dlp: {0}")]
    Spawn(std::io::Error),
    #[error("yt-dlp timed out after {0:?}")]
    Timeout(Duration),
    #[error("extraction cancelled")]
    Cancelled,
    #[error("yt-dlp failed ({class:?}): {message}")]
    Failed { class: FailureClass, message: String },
    #[error("yt-dlp produced more than {0} bytes of output")]
    OutputTooLarge(usize),
    #[error("yt-dlp returned invalid JSON: {0}")]
    InvalidJson(String),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone)]
pub struct BridgeConfig {
    pub binary: PathBuf,
    /// When set, the binary must hash to this value (pinned release).
    pub expected_sha256: Option<String>,
    pub timeout: Duration,
    pub max_output_bytes: usize,
    pub socket_timeout_secs: u32,
    /// Folders put in front of `PATH` for the yt-dlp process only, so it can
    /// find helper tools we installed ourselves (for example a Deno runtime,
    /// which YouTube extraction needs).
    pub extra_path: Vec<PathBuf>,
}

impl BridgeConfig {
    pub fn new(binary: impl Into<PathBuf>) -> Self {
        Self {
            binary: binary.into(),
            expected_sha256: None,
            timeout: Duration::from_secs(90),
            max_output_bytes: 32 * 1024 * 1024,
            socket_timeout_secs: 20,
            extra_path: Vec::new(),
        }
    }
}

#[derive(Debug, Default)]
pub struct ExtractRequest<'a> {
    pub url: &'a str,
    /// Expand playlists/carousels instead of returning only the first item.
    pub playlist: bool,
    /// Cookies are only passed with explicit user consent.
    pub cookies: Option<&'a CookieFile>,
}

pub struct YtDlp {
    cfg: BridgeConfig,
}

const ENV_ALLOWLIST: [&str; 9] =
    ["PATH", "HOME", "USERPROFILE", "TEMP", "TMP", "TMPDIR", "SYSTEMROOT", "LANG", "HTTPS_PROXY"];

impl YtDlp {
    /// Verifies the binary exists (and matches the pinned hash if configured).
    pub fn new(cfg: BridgeConfig) -> Result<Self, BridgeError> {
        if !cfg.binary.exists() {
            return Err(BridgeError::BinaryMissing(cfg.binary));
        }
        if let Some(expected) = &cfg.expected_sha256 {
            let actual = nova_integrity::sha256_file(&cfg.binary)?;
            if !actual.eq_ignore_ascii_case(expected) {
                return Err(BridgeError::BinaryHashMismatch { expected: expected.clone(), actual });
            }
        }
        Ok(Self { cfg })
    }

    pub fn binary(&self) -> &Path {
        &self.cfg.binary
    }

    pub async fn version(&self, cancel: &CancellationToken) -> Result<String, BridgeError> {
        let out = self.run(&["--version".to_string()], cancel).await?;
        Ok(String::from_utf8_lossy(&out).trim().to_string())
    }

    /// Extracts metadata and formats; never downloads media.
    pub async fn extract(
        &self,
        req: &ExtractRequest<'_>,
        cancel: &CancellationToken,
    ) -> Result<ExtractedMedia, BridgeError> {
        let url = Url::parse(req.url).map_err(|e| BridgeError::InvalidUrl(e.to_string()))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(BridgeError::InvalidUrl(format!("scheme '{}' is not allowed", url.scheme())));
        }
        let mut args: Vec<String> = [
            "--ignore-config",
            "--dump-single-json",
            "--skip-download",
            "--no-warnings",
            "--no-progress",
            "--no-cache-dir",
            "--retries",
            "2",
            "--socket-timeout",
        ]
        .map(String::from)
        .to_vec();
        args.push(self.cfg.socket_timeout_secs.to_string());
        args.push(if req.playlist { "--yes-playlist".into() } else { "--no-playlist".into() });
        if let Some(c) = req.cookies {
            args.push("--cookies".into());
            args.push(c.path().to_string_lossy().into_owned());
        }
        // `--` keeps a hostile URL from being parsed as an option.
        args.push("--".into());
        args.push(url.to_string());

        let stdout = self.run(&args, cancel).await?;
        serde_json::from_slice(&stdout).map_err(|e| BridgeError::InvalidJson(e.to_string()))
    }

    async fn run(&self, args: &[String], cancel: &CancellationToken) -> Result<Vec<u8>, BridgeError> {
        let mut cmd = Command::new(&self.cfg.binary);
        cmd.args(args)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for key in ENV_ALLOWLIST {
            if let Some(v) = std::env::var_os(key) {
                cmd.env(key, v);
            }
        }
        if !self.cfg.extra_path.is_empty() {
            let mut dirs: Vec<PathBuf> = self.cfg.extra_path.clone();
            if let Some(existing) = std::env::var_os("PATH") {
                dirs.extend(std::env::split_paths(&existing));
            }
            if let Ok(joined) = std::env::join_paths(dirs) {
                cmd.env("PATH", joined);
            }
        }
        let mut child = cmd.spawn().map_err(BridgeError::Spawn)?;
        let out = child.stdout.take().expect("stdout is piped");
        let err = child.stderr.take().expect("stderr is piped");
        let cap = self.cfg.max_output_bytes;

        let work = async {
            let (o, e) = tokio::join!(read_capped(out, cap), read_capped(err, 64 * 1024));
            let status = child.wait().await?;
            Ok::<_, std::io::Error>((o?, e?, status))
        };
        let result = tokio::select! {
            _ = cancel.cancelled() => return Err(BridgeError::Cancelled),
            r = tokio::time::timeout(self.cfg.timeout, work) => r,
        };
        // On cancel/timeout the future (and the child) are dropped; kill_on_drop ends the process.
        let (stdout, stderr, status) = match result {
            Err(_) => return Err(BridgeError::Timeout(self.cfg.timeout)),
            Ok(r) => r?,
        };
        if stdout.len() > cap {
            return Err(BridgeError::OutputTooLarge(cap));
        }
        if !status.success() {
            let text = String::from_utf8_lossy(&stderr).into_owned();
            let message =
                text.lines().rev().find(|l| l.contains("ERROR")).unwrap_or(text.trim()).chars().take(400).collect();
            return Err(BridgeError::Failed { class: classify_failure(&text), message });
        }
        Ok(stdout)
    }
}

/// Reads up to `cap + 1` bytes, then keeps draining so the child never blocks.
const READ_CHUNK_SIZE: usize = 16 * 1024;

async fn read_capped<R: AsyncRead + Unpin>(mut r: R, cap: usize) -> std::io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    // Keep this scratch buffer off the stack. The future is nested in the
    // desktop tools-status command and joined for stdout/stderr collection.
    let mut chunk = vec![0u8; READ_CHUNK_SIZE];
    loop {
        let n = r.read(&mut chunk).await?;
        if n == 0 {
            return Ok(buf);
        }
        if buf.len() <= cap {
            buf.extend_from_slice(&chunk[..n.min(cap + 1 - buf.len())]);
        }
    }
}


#[cfg(test)]
mod stack_tests {
    use super::read_capped;

    #[test]
    fn read_capped_future_does_not_embed_a_large_scratch_buffer() {
        let future = read_capped(tokio::io::empty(), 1);
        assert!(
            std::mem::size_of_val(&future) < 1024,
            "read_capped future unexpectedly grew to {} bytes",
            std::mem::size_of_val(&future)
        );
    }
}
