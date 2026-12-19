//! Runs the real `nova-host` binary the way a browser does.

use std::io::{Read, Write};
use std::process::{Command, Stdio};

fn run(data: &std::path::Path, payload: &[u8]) -> serde_json::Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_nova-host"))
        .env("NOVA_DATA_DIR", data)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(&(payload.len() as u32).to_le_bytes()).unwrap();
    stdin.write_all(payload).unwrap();
    drop(stdin);
    let mut out = Vec::new();
    child.stdout.take().unwrap().read_to_end(&mut out).unwrap();
    assert!(child.wait().unwrap().success());
    let len = u32::from_le_bytes(out[..4].try_into().unwrap()) as usize;
    assert_eq!(out.len(), 4 + len, "exactly one frame");
    serde_json::from_slice(&out[4..]).unwrap()
}

#[test]
fn ping_and_download_over_real_stdio() {
    let d = tempfile::tempdir().unwrap();
    assert_eq!(run(d.path(), br#"{"type":"ping"}"#)["ok"], true);
    let r =
        run(d.path(), br#"{"type":"download","url":"https://example.com/f.iso","referrer":"https://example.com/"}"#);
    assert_eq!(r["queued"], true);
    let files: Vec<_> = std::fs::read_dir(d.path().join("inbox")).unwrap().flatten().collect();
    assert_eq!(files.len(), 1);
    assert_eq!(run(d.path(), br#"{"type":"download","url":"file:///etc/passwd"}"#)["ok"], false);
}

#[test]
fn garbage_on_stdin_gets_an_error_reply_not_a_crash() {
    let d = tempfile::tempdir().unwrap();
    let r = run(d.path(), b"\xff\xfe not json at all");
    assert_eq!(r["ok"], false);
}
