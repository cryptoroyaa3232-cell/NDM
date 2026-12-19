#![cfg(unix)]

use nova_ytdlp_bridge::{BridgeConfig, BridgeError, CookieFile, ExtractRequest, FailureClass, YtDlp};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// A stand-in for yt-dlp: behaviour is chosen by the last argument (the URL).
fn fake_ytdlp(dir: &std::path::Path) -> PathBuf {
    let path = dir.join("yt-dlp");
    let script = r#"#!/bin/sh
for a in "$@"; do last="$a"; done
[ "$1" = "--version" ] && { echo "2099.01.01"; exit 0; }
case " $* " in *" -- "*) ;; *) echo "missing -- separator" >&2; exit 9;; esac
case "$last" in
  *login*) echo "ERROR: [Instagram] abc: Login required" >&2; exit 1;;
  *pathprobe*) first="${PATH%%:*}"; echo "{\"id\":\"p\",\"title\":\"$first\"}"; exit 0;;
  *sleep*) sleep 30;;
  *garbage*) echo "not json"; exit 0;;
  *huge*) head -c 3000000 /dev/zero | tr '\0' 'a'; exit 0;;
  *cookies*) for a in "$@"; do [ "$prev" = "--cookies" ] && cookie="$a"; prev="$a"; done
             [ -f "$cookie" ] && echo '{"id":"c","title":"with-cookies"}' || echo '{"id":"c","title":"no-cookies"}'; exit 0;;
  *) cat <<'JSON'
{"id":"v1","title":"Demo","extractor_key":"Instagram","duration":12.5,
 "formats":[
  {"format_id":"a","url":"https://cdn.test/a.m4a","ext":"m4a","vcodec":"none","acodec":"mp4a","tbr":128},
  {"format_id":"v720","url":"https://cdn.test/v720.mp4","ext":"mp4","height":720,"width":1280,"fps":30,"vcodec":"avc1","acodec":"none","filesize":1000},
  {"format_id":"mux360","url":"https://cdn.test/m360.mp4","ext":"mp4","height":360,"width":640,"vcodec":"avc1","acodec":"mp4a"}
 ]}
JSON
  ;;
esac
"#;
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn bridge(dir: &std::path::Path, tweak: impl FnOnce(&mut BridgeConfig)) -> YtDlp {
    let mut cfg = BridgeConfig::new(fake_ytdlp(dir));
    tweak(&mut cfg);
    YtDlp::new(cfg).unwrap()
}

fn req(url: &str) -> ExtractRequest<'_> {
    ExtractRequest { url, ..Default::default() }
}

#[tokio::test]
async fn extracts_formats_and_classifies_streams() {
    let d = tempfile::tempdir().unwrap();
    let y = bridge(d.path(), |_| {});
    let m = y.extract(&req("https://example.com/reel/1"), &CancellationToken::new()).await.unwrap();
    assert_eq!(m.title.as_deref(), Some("Demo"));
    assert_eq!(m.formats.len(), 3);
    assert!(m.formats[0].has_audio() && !m.formats[0].has_video());
    assert!(m.formats[1].has_video() && !m.formats[1].has_audio());
    assert!(m.formats[2].has_video() && m.formats[2].has_audio());
    assert_eq!(m.formats[1].size_hint(), Some(1000));
}

#[tokio::test]
async fn reports_login_required_with_a_class() {
    let d = tempfile::tempdir().unwrap();
    let y = bridge(d.path(), |_| {});
    let err = y.extract(&req("https://example.com/login"), &CancellationToken::new()).await.unwrap_err();
    assert!(matches!(err, BridgeError::Failed { class: FailureClass::LoginRequired, .. }), "{err:?}");
}

#[tokio::test]
async fn hung_process_times_out_and_is_killed() {
    let d = tempfile::tempdir().unwrap();
    let y = bridge(d.path(), |c| c.timeout = Duration::from_millis(300));
    let started = std::time::Instant::now();
    let err = y.extract(&req("https://example.com/sleep"), &CancellationToken::new()).await.unwrap_err();
    assert!(matches!(err, BridgeError::Timeout(_)), "{err:?}");
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn cancellation_stops_extraction() {
    let d = tempfile::tempdir().unwrap();
    let y = bridge(d.path(), |_| {});
    let cancel = CancellationToken::new();
    let c2 = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        c2.cancel();
    });
    let err = y.extract(&req("https://example.com/sleep"), &cancel).await.unwrap_err();
    assert!(matches!(err, BridgeError::Cancelled), "{err:?}");
}

#[tokio::test]
async fn invalid_json_is_an_error_not_a_crash() {
    let d = tempfile::tempdir().unwrap();
    let y = bridge(d.path(), |_| {});
    let err = y.extract(&req("https://example.com/garbage"), &CancellationToken::new()).await.unwrap_err();
    assert!(matches!(err, BridgeError::InvalidJson(_)), "{err:?}");
}

#[tokio::test]
async fn oversized_output_is_rejected() {
    let d = tempfile::tempdir().unwrap();
    let y = bridge(d.path(), |c| c.max_output_bytes = 1024);
    let err = y.extract(&req("https://example.com/huge"), &CancellationToken::new()).await.unwrap_err();
    assert!(matches!(err, BridgeError::OutputTooLarge(_)), "{err:?}");
}

#[tokio::test]
async fn hostile_urls_are_rejected_before_spawning() {
    let d = tempfile::tempdir().unwrap();
    let y = bridge(d.path(), |_| {});
    for u in ["--exec=rm -rf /", "file:///etc/passwd", "javascript:alert(1)"] {
        let err = y.extract(&req(u), &CancellationToken::new()).await.unwrap_err();
        assert!(matches!(err, BridgeError::InvalidUrl(_)), "{u}: {err:?}");
    }
}

#[tokio::test]
async fn cookies_are_passed_only_when_provided() {
    let d = tempfile::tempdir().unwrap();
    let y = bridge(d.path(), |_| {});
    let none = y.extract(&req("https://example.com/cookies"), &CancellationToken::new()).await.unwrap();
    assert_eq!(none.title.as_deref(), Some("no-cookies"));
    let jar = CookieFile::create("# Netscape HTTP Cookie File\n").unwrap();
    let some = y
        .extract(
            &ExtractRequest { url: "https://example.com/cookies", cookies: Some(&jar), playlist: false },
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(some.title.as_deref(), Some("with-cookies"));
}

#[test]
fn pinned_hash_must_match() {
    let d = tempfile::tempdir().unwrap();
    let mut cfg = BridgeConfig::new(fake_ytdlp(d.path()));
    cfg.expected_sha256 = Some("00".repeat(32));
    assert!(matches!(YtDlp::new(cfg), Err(BridgeError::BinaryHashMismatch { .. })));
}

#[test]
fn missing_binary_is_reported() {
    let cfg = BridgeConfig::new("/nonexistent/yt-dlp");
    assert!(matches!(YtDlp::new(cfg), Err(BridgeError::BinaryMissing(_))));
}

#[tokio::test]
async fn version_is_readable() {
    let d = tempfile::tempdir().unwrap();
    let y = bridge(d.path(), |_| {});
    assert_eq!(y.version(&CancellationToken::new()).await.unwrap(), "2099.01.01");
}

#[tokio::test]
async fn extra_path_entries_reach_the_child_process_first() {
    let dir = tempfile::tempdir().unwrap();
    let helper = dir.path().join("helpers");
    std::fs::create_dir_all(&helper).unwrap();
    let h = helper.clone();
    let y = bridge(dir.path(), move |c| c.extra_path = vec![h]);
    let r = y
        .extract(&ExtractRequest { url: "https://x.test/pathprobe", ..Default::default() }, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(r.title.as_deref(), Some(helper.to_str().unwrap()));
}
