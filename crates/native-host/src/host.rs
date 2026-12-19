use crate::config::BrowserConfig;
use crate::paths::{ALIVE_FILE, CONFIG_FILE, HOST_FILE, INBOX_DIR};
use crate::request::{Handoff, HandoffKind, Incoming};
use crate::spool;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The app touches its `alive` file every few seconds; a fresh one means it is running.
pub fn app_running(dir: &Path) -> bool {
    std::fs::metadata(dir.join(ALIVE_FILE))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < Duration::from_secs(8))
}

/// The executable to start when the app is not running (path written by the app itself).
pub fn wake_target(dir: &Path) -> Option<PathBuf> {
    let v: Value = serde_json::from_slice(&std::fs::read(dir.join(HOST_FILE)).ok()?).ok()?;
    let p = PathBuf::from(v.get("app")?.as_str()?);
    p.is_absolute().then_some(p).filter(|p| p.is_file())
}

fn config(dir: &Path) -> BrowserConfig {
    std::fs::read(dir.join(CONFIG_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice::<BrowserConfig>(&b).ok())
        .unwrap_or_default()
        .sanitized()
}

/// Handles one browser message. Returns the reply and whether the app should be started.
pub fn handle(body: &[u8], dir: &Path) -> (Value, bool) {
    let running = app_running(dir);
    let fail = |e: &dyn std::fmt::Display| (json!({ "ok": false, "error": e.to_string() }), false);
    let incoming = match Incoming::parse(body) {
        Ok(i) => i,
        Err(e) => return fail(&e),
    };
    let (kind, raw) = match incoming {
        Incoming::Ping => {
            return (
                json!({
                    "ok": true,
                    "protocol": crate::PROTOCOL,
                    "host_version": env!("CARGO_PKG_VERSION"),
                    "app_running": running,
                    "config": config(dir),
                }),
                false,
            );
        }
        Incoming::Download(raw) => (HandoffKind::File, raw),
        Incoming::Media(raw) => (HandoffKind::Media, raw),
    };
    let handoff = match Handoff::from_raw(kind, raw) {
        Ok(h) => h,
        Err(e) => return fail(&e),
    };
    match spool::enqueue(&dir.join(INBOX_DIR), &handoff) {
        Ok(_) => (json!({ "ok": true, "queued": true, "app_running": running }), !running),
        Err(e) => fail(&e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(body: &str, dir: &Path) -> Value {
        handle(body.as_bytes(), dir).0
    }

    #[test]
    fn ping_returns_the_apps_rules_or_safe_defaults() {
        let d = tempfile::tempdir().unwrap();
        let r = reply(r#"{"type":"ping"}"#, d.path());
        assert_eq!(r["ok"], true);
        assert_eq!(r["config"]["capture"], true);
        std::fs::write(d.path().join(CONFIG_FILE), br#"{"capture":false,"extensions":[".ZIP"],"min_size_kb":512}"#)
            .unwrap();
        let r = reply(r#"{"type":"ping"}"#, d.path());
        assert_eq!((r["config"]["capture"].clone(), r["config"]["min_size_kb"].clone()), (json!(false), json!(512)));
        assert_eq!(r["config"]["extensions"], json!(["zip"]));
    }

    #[test]
    fn a_download_lands_in_the_inbox_and_asks_for_a_wake_up_when_the_app_is_closed() {
        let d = tempfile::tempdir().unwrap();
        let (r, wake) = handle(br#"{"type":"download","url":"https://example.com/a.zip","cookie":"sid=1"}"#, d.path());
        assert_eq!((r["ok"].clone(), r["queued"].clone()), (json!(true), json!(true)));
        assert!(wake, "app is not running");
        let got = spool::drain(&d.path().join(INBOX_DIR), 10);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].cookie.as_deref(), Some("sid=1"));
    }

    #[test]
    fn a_running_app_is_not_started_again() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(ALIVE_FILE), b"1").unwrap();
        let (_, wake) = handle(br#"{"type":"download","url":"https://example.com/a.zip"}"#, d.path());
        assert!(!wake);
    }

    #[test]
    fn bad_requests_are_refused_and_nothing_is_queued() {
        let d = tempfile::tempdir().unwrap();
        for body in [
            r#"{"type":"download","url":"file:///C:/Windows/system32/config/SAM"}"#,
            r#"{"type":"download","url":"javascript:alert(1)"}"#,
            r#"{"type":"run","cmd":"calc.exe"}"#,
            "garbage",
        ] {
            assert_eq!(reply(body, d.path())["ok"], false, "{body}");
        }
        assert!(spool::drain(&d.path().join(INBOX_DIR), 10).is_empty());
    }

    #[test]
    fn wake_target_needs_an_existing_absolute_path() {
        let d = tempfile::tempdir().unwrap();
        assert!(wake_target(d.path()).is_none());
        let exe = d.path().join("nova.exe");
        std::fs::write(&exe, b"x").unwrap();
        std::fs::write(d.path().join(HOST_FILE), json!({ "app": exe }).to_string()).unwrap();
        assert_eq!(wake_target(d.path()), Some(exe));
        std::fs::write(d.path().join(HOST_FILE), br#"{"app":"relative/nova.exe"}"#).unwrap();
        assert!(wake_target(d.path()).is_none());
    }
}
