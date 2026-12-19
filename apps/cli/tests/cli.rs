use nova_testkit::{DirServer, have_ffmpeg, make_fixtures};
use std::process::{Command, Output};

fn nova(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_nova")).args(args).output().unwrap()
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn get_downloads_a_file_into_a_directory() {
    let src = tempfile::tempdir().unwrap();
    std::fs::write(src.path().join("data.bin"), vec![7u8; 300_000]).unwrap();
    let server = DirServer::start(src.path().to_path_buf());
    let out = tempfile::tempdir().unwrap();
    let r = nova(&["get", &server.url("data.bin"), "-o", out.path().to_str().unwrap(), "--allow-private"]);
    assert!(r.status.success(), "{}", text(&r.stderr));
    assert_eq!(std::fs::read(out.path().join("data.bin")).unwrap().len(), 300_000);
    assert!(!out.path().join("data.bin.nova-part").exists());
}

#[test]
fn get_refuses_private_destinations_by_default() {
    let src = tempfile::tempdir().unwrap();
    std::fs::write(src.path().join("a.bin"), b"x").unwrap();
    let server = DirServer::start(src.path().to_path_buf());
    let out = tempfile::tempdir().unwrap();
    let r = nova(&["get", &server.url("a.bin"), "-o", out.path().to_str().unwrap()]);
    assert!(!r.status.success());
    assert!(!out.path().join("a.bin").exists());
}

#[test]
fn get_rejects_wrong_sha256_and_publishes_nothing() {
    let src = tempfile::tempdir().unwrap();
    std::fs::write(src.path().join("a.bin"), b"hello").unwrap();
    let server = DirServer::start(src.path().to_path_buf());
    let out = tempfile::tempdir().unwrap();
    let r = nova(&[
        "get",
        &server.url("a.bin"),
        "-o",
        out.path().to_str().unwrap(),
        "--allow-private",
        "--sha256",
        &"00".repeat(32),
    ]);
    assert!(!r.status.success());
    assert!(!out.path().join("a.bin").exists());
}

#[test]
fn media_get_validates_and_reports() {
    if !have_ffmpeg() {
        return;
    }
    let src = tempfile::tempdir().unwrap();
    make_fixtures(src.path());
    let server = DirServer::start(src.path().to_path_buf());
    let out = tempfile::tempdir().unwrap();
    let dest = out.path().join("clip.mp4");
    let r = nova(&["media", "get", &server.url("muxed.mp4"), "-o", dest.to_str().unwrap(), "--allow-private"]);
    assert!(r.status.success(), "{}", text(&r.stderr));
    assert!(text(&r.stdout).contains("validated"), "{}", text(&r.stdout));
    assert!(dest.exists());
}

#[test]
fn media_inspect_lists_only_real_qualities_and_unknown_height_fails() {
    if !have_ffmpeg() {
        return;
    }
    let src = tempfile::tempdir().unwrap();
    std::fs::write(
        src.path().join("master.m3u8"),
        "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=900000,RESOLUTION=320x240\nindex.m3u8\n",
    )
    .unwrap();
    let server = DirServer::start(src.path().to_path_buf());
    let url = server.url("master.m3u8");
    let r = nova(&["media", "inspect", &url, "--allow-private"]);
    assert!(r.status.success(), "{}", text(&r.stderr));
    let o = text(&r.stdout);
    assert!(o.contains("240p") && !o.contains("1080p"), "{o}");

    let out = tempfile::tempdir().unwrap();
    let r = nova(&[
        "media",
        "get",
        &url,
        "--height",
        "1080",
        "-o",
        out.path().join("x.mp4").to_str().unwrap(),
        "--allow-private",
    ]);
    assert_eq!(r.status.code(), Some(1));
    assert!(text(&r.stderr).contains("quality_unavailable"), "{}", text(&r.stderr));
}

#[test]
fn media_inspect_json_is_machine_readable() {
    let src = tempfile::tempdir().unwrap();
    std::fs::write(
        src.path().join("master.m3u8"),
        "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=900000,RESOLUTION=320x240\nindex.m3u8\n",
    )
    .unwrap();
    let server = DirServer::start(src.path().to_path_buf());
    let r = nova(&["media", "inspect", &server.url("master.m3u8"), "--allow-private", "--json"]);
    assert!(r.status.success(), "{}", text(&r.stderr));
    let v: serde_json::Value = serde_json::from_slice(&r.stdout).unwrap();
    assert_eq!(v["items"][0]["options"][0]["height"], 240);
}

#[test]
fn doctor_runs_without_ytdlp() {
    let r = nova(&["media", "doctor"]);
    assert!(r.status.success());
    let o = text(&r.stdout);
    assert!(o.contains("yt-dlp:") && o.contains("instagram") && o.contains("tiktok"), "{o}");
}
