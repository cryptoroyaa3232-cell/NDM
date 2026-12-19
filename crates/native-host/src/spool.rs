use crate::request::Handoff;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A full inbox means the app is not reading it; refuse instead of filling the disk.
pub const MAX_INBOX_FILES: usize = 200;
const MAX_FILE: u64 = 64 * 1024;
static COUNTER: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis())
}

fn ensure_dir(dir: &Path) -> io::Result<()> {
    if dir.exists() {
        return Ok(());
    }
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Writes the request next to a temporary name and renames it, so the app
/// never sees a half-written file.
pub fn enqueue(dir: &Path, h: &Handoff) -> io::Result<PathBuf> {
    ensure_dir(dir)?;
    let pending = fs::read_dir(dir)?.flatten().filter(|e| e.path().extension().is_some_and(|x| x == "json")).count();
    if pending >= MAX_INBOX_FILES {
        return Err(io::Error::other("the inbox is full; is Nova running?"));
    }
    let name = format!("{:016}-{}-{}", now_ms(), std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed));
    let tmp = dir.join(format!("{name}.tmp"));
    let done = dir.join(format!("{name}.json"));
    let bytes = serde_json::to_vec(h).map_err(io::Error::other)?;
    {
        let mut f = fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        f.write_all(&bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, &done)?;
    Ok(done)
}

/// Reads and deletes up to `max` queued requests, oldest first. Files that are
/// too large or fail validation are deleted without being used.
pub fn drain(dir: &Path, max: usize) -> Vec<Handoff> {
    let Ok(rd) = fs::read_dir(dir) else { return Vec::new() };
    let mut files: Vec<PathBuf> = Vec::new();
    for e in rd.flatten() {
        let p = e.path();
        match p.extension().and_then(|x| x.to_str()) {
            Some("json") => files.push(p),
            // A crashed host can leave a temporary file behind.
            Some("tmp") => {
                let old = e
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|age| age > Duration::from_secs(600));
                if old {
                    let _ = fs::remove_file(&p);
                }
            }
            _ => {}
        }
    }
    files.sort();
    let mut out = Vec::new();
    for p in files.into_iter().take(max) {
        let small = fs::metadata(&p).is_ok_and(|m| m.len() <= MAX_FILE);
        let parsed =
            small.then(|| fs::read(&p).ok()).flatten().and_then(|b| serde_json::from_slice::<Handoff>(&b).ok());
        let _ = fs::remove_file(&p);
        if let Some(h) = parsed.and_then(|h| h.sanitized().ok()) {
            out.push(h);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::request::{HandoffKind, Raw};

    fn req(url: &str) -> Handoff {
        Handoff::from_raw(HandoffKind::File, Raw { url: url.into(), ..Default::default() }).unwrap()
    }

    #[test]
    fn queued_requests_come_out_oldest_first_and_only_once() {
        let d = tempfile::tempdir().unwrap();
        let inbox = d.path().join("inbox");
        enqueue(&inbox, &req("https://example.com/1")).unwrap();
        std::thread::sleep(Duration::from_millis(3));
        enqueue(&inbox, &req("https://example.com/2")).unwrap();
        let got = drain(&inbox, 10);
        assert_eq!(
            got.iter().map(|h| h.url.as_str()).collect::<Vec<_>>(),
            ["https://example.com/1", "https://example.com/2"]
        );
        assert!(drain(&inbox, 10).is_empty());
    }

    #[test]
    fn hand_made_garbage_is_deleted_not_used() {
        let d = tempfile::tempdir().unwrap();
        let inbox = d.path().join("inbox");
        enqueue(&inbox, &req("https://example.com/ok")).unwrap();
        fs::write(inbox.join("0000-bad.json"), b"{ not json").unwrap();
        fs::write(inbox.join("0001-evil.json"), br#"{"v":1,"kind":"file","url":"file:///etc/passwd"}"#).unwrap();
        fs::write(inbox.join("0002-huge.json"), vec![b' '; 70_000]).unwrap();
        let got = drain(&inbox, 10);
        assert_eq!(got.len(), 1);
        assert_eq!(fs::read_dir(&inbox).unwrap().count(), 0, "nothing may be left behind");
    }

    #[test]
    fn a_full_inbox_refuses_new_requests() {
        let d = tempfile::tempdir().unwrap();
        let inbox = d.path().join("inbox");
        fs::create_dir_all(&inbox).unwrap();
        for i in 0..MAX_INBOX_FILES {
            fs::write(inbox.join(format!("{i:04}.json")), b"{}").unwrap();
        }
        assert!(enqueue(&inbox, &req("https://example.com/x")).is_err());
    }

    #[test]
    fn max_limits_how_many_are_taken_at_once() {
        let d = tempfile::tempdir().unwrap();
        let inbox = d.path().join("inbox");
        for i in 0..5 {
            enqueue(&inbox, &req(&format!("https://example.com/{i}"))).unwrap();
        }
        assert_eq!(drain(&inbox, 2).len(), 2);
        assert_eq!(drain(&inbox, 10).len(), 3);
    }
}
