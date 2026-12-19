//! `nova-host`: started by the browser for each message, answers once and exits.

use nova_native_host::{data_dir, handle, read_message, write_message};
use serde_json::json;
use std::io;
use std::process::{Command, ExitCode, Stdio};

/// Starts Nova detached from the browser so it keeps running after this process exits.
fn wake(app: &std::path::Path) {
    let mut cmd = Command::new(app);
    cmd.arg("--handoff").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP, then also try to leave the browser's job object.
        const DETACHED: u32 = 0x0000_0008 | 0x0000_0200;
        const BREAKAWAY: u32 = 0x0100_0000;
        if cmd.creation_flags(DETACHED | BREAKAWAY).spawn().is_ok() {
            return;
        }
        let _ = cmd.creation_flags(DETACHED).spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = cmd.spawn();
    }
}

fn main() -> ExitCode {
    let reply = match (read_message(&mut io::stdin().lock()), data_dir()) {
        (Ok(body), Some(dir)) => {
            let (reply, needs_wake) = handle(&body, &dir);
            if needs_wake && let Some(app) = nova_native_host::wake_target(&dir) {
                wake(&app);
            }
            reply
        }
        (Err(e), _) => json!({ "ok": false, "error": format!("bad message frame: {e}") }),
        (_, None) => json!({ "ok": false, "error": "cannot locate the Nova data folder" }),
    };
    if write_message(&mut io::stdout().lock(), &reply).is_err() {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
