//! The spider against a real local web server (the testkit origin serves a folder).

use nova_download_core::{CancellationToken, Downloader, DownloaderConfig};
use nova_site_grabber::{GrabOptions, GrabProgress, Scope, StopReason, grab};
use nova_testkit::DirServer;
use std::fs;
use std::path::Path;

fn downloader() -> Downloader {
    nova_download_core::init_tls();
    Downloader::new(DownloaderConfig { allow_private_hosts: true, ..Default::default() }).unwrap()
}

fn write(root: &Path, name: &str, body: &str) {
    let p = root.join(name);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, body).unwrap();
}

/// index → a.html, b.html, photo; a.html → deep.html → deeper.html; /private/ is closed by robots.txt.
fn site() -> (tempfile::TempDir, DirServer) {
    let dir = tempfile::tempdir().unwrap();
    let r = dir.path();
    write(r, "robots.txt", "User-agent: *\nDisallow: /private/\n");
    write(
        r,
        "index.html",
        r#"<html><body>
        <a href="a.html">a</a> <a href="b.html">b</a> <a href="private/secret.html">s</a>
        <a href="files/setup.zip">zip</a> <a href="mailto:x@y.z">mail</a>
        <img src="img/1.jpg"> <link rel="stylesheet" href="style.css"> <script src="app.js"></script>
        <a href="http://other.invalid/remote.pdf">remote</a></body></html>"#,
    );
    write(r, "a.html", r#"<a href="deep.html">d</a><a href="docs/manual.pdf">m</a><a href="index.html">home</a>"#);
    write(r, "b.html", r#"<a href="docs/manual.pdf">m again</a><a href="b.html">self</a>"#);
    write(r, "deep.html", r#"<a href="deeper.html">dd</a><a href="deep.zip">z</a>"#);
    write(r, "deeper.html", r#"<a href="deeper.zip">z</a>"#);
    write(r, "private/secret.html", r#"<a href="secret.zip">z</a>"#);
    write(r, "download.php", "binary-ish");
    for f in ["files/setup.zip", "img/1.jpg", "docs/manual.pdf", "style.css", "app.js", "deep.zip", "deeper.zip"] {
        write(r, f, "x");
    }
    let server = DirServer::start(dir.path().to_path_buf());
    (dir, server)
}

fn opts(server: &DirServer) -> GrabOptions {
    GrabOptions { start_url: server.url("index.html"), delay_ms: 0, ..Default::default() }
}

fn names(o: &nova_site_grabber::GrabOutcome) -> Vec<String> {
    let mut v: Vec<String> = o.files.iter().map(|f| f.name.clone()).collect();
    v.sort();
    v
}

#[tokio::test]
async fn lists_files_within_depth_and_skips_page_furniture() {
    let (_d, server) = site();
    let out = grab(&downloader(), &opts(&server), &CancellationToken::new(), &GrabProgress::default()).await.unwrap();
    // depth 2: index (0) → a.html, b.html (1) → deep.html (2); deeper.html is a third hop away.
    assert_eq!(names(&out), ["1.jpg", "deep.zip", "manual.pdf", "remote.pdf", "setup.zip"]);
    assert_eq!(out.stop, StopReason::Finished);
    assert_eq!(out.pages_visited, 4, "index, a, b, deep");
    assert!(out.files.iter().all(|f| !f.page.is_empty()), "every file remembers the page it was found on");
    let jpg = out.files.iter().find(|f| f.name == "1.jpg").unwrap();
    assert_eq!((jpg.kind.as_str(), jpg.ext.as_str()), ("image", "jpg"));
    assert!(jpg.page.ends_with("/index.html"));
}

#[tokio::test]
async fn robots_txt_is_honoured_unless_switched_off() {
    let (_d, server) = site();
    let polite =
        grab(&downloader(), &opts(&server), &CancellationToken::new(), &GrabProgress::default()).await.unwrap();
    assert!(!names(&polite).contains(&"secret.zip".to_string()));
    assert_eq!(polite.blocked_by_robots, 1);

    let rude = GrabOptions { respect_robots: false, ..opts(&server) };
    let out = grab(&downloader(), &rude, &CancellationToken::new(), &GrabProgress::default()).await.unwrap();
    assert!(names(&out).contains(&"secret.zip".to_string()));
    assert_eq!(out.blocked_by_robots, 0);
}

#[tokio::test]
async fn depth_zero_reads_only_the_start_page_and_extension_filter_applies() {
    let (_d, server) = site();
    let o = GrabOptions { max_depth: 0, extensions: vec!["zip".into(), "PDF".into()], ..opts(&server) };
    let out = grab(&downloader(), &o, &CancellationToken::new(), &GrabProgress::default()).await.unwrap();
    assert_eq!(names(&out), ["remote.pdf", "setup.zip"]);
    assert_eq!(out.pages_visited, 1);
}

#[tokio::test]
async fn page_and_file_limits_stop_the_walk() {
    let (_d, server) = site();
    let pages = GrabOptions { max_pages: 2, ..opts(&server) };
    let out = grab(&downloader(), &pages, &CancellationToken::new(), &GrabProgress::default()).await.unwrap();
    assert_eq!(out.stop, StopReason::MaxPages);
    assert!(out.pages_visited <= 2);

    let files = GrabOptions { max_files: 2, ..opts(&server) };
    let out = grab(&downloader(), &files, &CancellationToken::new(), &GrabProgress::default()).await.unwrap();
    assert_eq!(out.stop, StopReason::MaxFiles);
    assert_eq!(out.files.len(), 2);
}

#[tokio::test]
async fn folder_scope_and_host_restriction_for_files() {
    let (_d, server) = site();
    // From a.html, only pages below / stay in scope for Folder (same dir as index: everything), but a start in
    // docs/ would not reach the root pages. Here the start page lives in the root, so use files_any_host instead.
    let local_only = GrabOptions { files_any_host: false, scope: Scope::Folder, ..opts(&server) };
    let out = grab(&downloader(), &local_only, &CancellationToken::new(), &GrabProgress::default()).await.unwrap();
    assert!(!names(&out).contains(&"remote.pdf".to_string()));
    assert!(names(&out).contains(&"setup.zip".to_string()));
}

#[tokio::test]
async fn an_address_that_serves_a_file_is_listed_as_a_file() {
    let (_d, server) = site();
    // The test origin answers .php with a non-HTML content type, like a download script would.
    let o = GrabOptions { start_url: server.url("download.php"), max_depth: 0, ..opts(&server) };
    let out = grab(&downloader(), &o, &CancellationToken::new(), &GrabProgress::default()).await.unwrap();
    assert_eq!(names(&out), ["download.php"]);
}

#[tokio::test]
async fn cancelling_returns_what_was_found_and_bad_start_urls_are_errors() {
    let (_d, server) = site();
    let token = CancellationToken::new();
    token.cancel();
    let out = grab(&downloader(), &opts(&server), &token, &GrabProgress::default()).await.unwrap();
    assert_eq!(out.stop, StopReason::Cancelled);

    let bad = GrabOptions { start_url: "ftp://example.com/".into(), ..Default::default() };
    assert!(grab(&downloader(), &bad, &CancellationToken::new(), &GrabProgress::default()).await.is_err());
    let bad = GrabOptions { start_url: "not a url".into(), ..Default::default() };
    assert!(grab(&downloader(), &bad, &CancellationToken::new(), &GrabProgress::default()).await.is_err());
}

#[tokio::test]
async fn progress_counters_follow_the_walk() {
    let (_d, server) = site();
    let progress = GrabProgress::default();
    let out = grab(&downloader(), &opts(&server), &CancellationToken::new(), &progress).await.unwrap();
    let snap = progress.snapshot();
    assert_eq!(snap.pages_visited, out.pages_visited);
    assert_eq!(snap.files_found as usize, out.files.len());
    assert!(snap.pages_queued >= snap.pages_visited);
}
