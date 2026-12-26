//! The core as a child process: `arman-vpn-core -app -data-dir <dir>`.
//!
//! The pipe on its standard input is its lifeline: the core exits when the pipe closes, so it does not outlive the
//! app even when the app crashes.

use crate::error::ArmanError;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::task::JoinHandle;

const APP_ERROR: &str = "app-error: ";
const EXIT_ALREADY_RUNNING: i32 = 3;
const EXIT_PORT_IN_USE: i32 = 4;
/// How long a core is given to leave by itself before it is killed.
const STOP_GRACE: Duration = Duration::from_secs(10);

pub(crate) fn verify_checksum(path: &Path, expected: &str) -> Result<(), ArmanError> {
    let unreadable = |source| ArmanError::CoreUnreadable { path: path.to_owned(), source };
    let mut file = std::fs::File::open(path).map_err(unreadable)?;
    let mut hasher = Sha256::new();
    let mut block = vec![0u8; 64 * 1024];
    loop {
        let read = std::io::Read::read(&mut file, &mut block).map_err(unreadable)?;
        if read == 0 {
            break;
        }
        hasher.update(&block[..read]);
    }
    let actual = hex::encode(hasher.finalize());
    if actual.eq_ignore_ascii_case(expected) { Ok(()) } else { Err(ArmanError::ChecksumMismatch { actual }) }
}

pub(crate) struct CoreProcess {
    child: Child,
    stdin: Option<ChildStdin>,
    reason: Arc<Mutex<Option<String>>>,
    stderr: Option<JoinHandle<()>>,
}

impl CoreProcess {
    pub(crate) fn spawn(core: &Path, data_dir: &Path) -> Result<Self, ArmanError> {
        let mut command = Command::new(core);
        command
            .arg("-app")
            .arg("-data-dir")
            .arg(data_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        // CREATE_NO_WINDOW: the core is a console program; without this Windows flashes a console for it.
        #[cfg(windows)]
        command.creation_flags(0x0800_0000);
        let mut child = command.spawn().map_err(|e| ArmanError::StartFailed(e.to_string()))?;
        let stdin = child.stdin.take();
        let reason = Arc::new(Mutex::new(None));
        // The pipe is drained for the core's whole life, so that it can never block on a full one.
        let stderr = child.stderr.take().map(|pipe| {
            let reason = Arc::clone(&reason);
            tokio::spawn(async move {
                let mut lines = BufReader::new(pipe).split(b'\n');
                while let Ok(Some(line)) = lines.next_segment().await {
                    let line = String::from_utf8_lossy(&line);
                    if let Some(rest) = line.trim_end().strip_prefix(APP_ERROR)
                        && let Ok(mut slot) = reason.lock()
                        && slot.is_none()
                    {
                        *slot = Some(rest.chars().take(300).collect());
                    }
                }
            })
        });
        Ok(Self { child, stdin, reason, stderr })
    }

    pub(crate) fn exited(&mut self) -> std::io::Result<Option<ExitStatus>> {
        self.child.try_wait()
    }

    /// Why a core that ended during start-up did so.
    pub(crate) async fn start_error(&mut self, status: ExitStatus) -> ArmanError {
        if let Some(reader) = self.stderr.take() {
            let _ = tokio::time::timeout(Duration::from_secs(1), reader).await;
        }
        match status.code() {
            Some(EXIT_ALREADY_RUNNING) => ArmanError::AlreadyRunning,
            Some(EXIT_PORT_IN_USE) => ArmanError::PortInUse,
            _ => {
                let reason = self.reason.lock().ok().and_then(|r| r.clone());
                ArmanError::StartFailed(reason.unwrap_or_else(|| status.to_string()))
            }
        }
    }

    /// Closes the lifeline and waits; kills a core that does not leave.
    pub(crate) async fn shut_down(&mut self) -> std::io::Result<()> {
        drop(self.stdin.take());
        match tokio::time::timeout(STOP_GRACE, self.child.wait()).await {
            Ok(status) => status.map(|_| ()),
            Err(_) => self.child.kill().await,
        }
    }

    pub(crate) async fn kill(&mut self) -> std::io::Result<()> {
        self.child.kill().await
    }
}
