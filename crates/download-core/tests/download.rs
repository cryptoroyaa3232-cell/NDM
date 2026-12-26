mod common;

use common::{OriginBuilder, pattern};
use nova_download_core::{CancellationToken, DownloadError, DownloadOptions, Downloader, DownloaderConfig, Progress};
use nova_integrity::sha256_file;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

fn dl() -> Downloader {
    nova_download_core::init_tls();
    Downloader::new(DownloaderConfig { allow_private_hosts: true, ..Default::default() }).unwrap()
}

fn opts() -> DownloadOptions {
    DownloadOptions { chunk_size: 64 * 1024, retry_base_delay: Duration::from_millis(10), ..Default::default() }
}

fn sha_of(data: &[u8]) -> String {
    use std::io::Write;
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("x");
    std::fs::File::create(&p).unwrap().write_all(data).unwrap();
    sha256_file(&p).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn multi_connection_download_is_byte_exact() {
    let body = pattern(1_000_000, 1);
    let origin = OriginBuilder::new(body.clone()).start();
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.bin");
    let out = dl().download(&origin.url("/f.bin"), &dest, &opts(), &CancellationToken::new()).await.unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), body);
    assert_eq!(out.bytes, 1_000_000);
    assert!(out.connections_used > 1);
    assert!(!dir.path().join("f.bin.nova-part").exists());
    assert!(!dir.path().join("f.bin.nova-state").exists());
    assert!(origin.range_requests().len() > 2, "expected several ranged requests");
}

#[tokio::test(flavor = "multi_thread")]
async fn server_without_ranges_falls_back_to_single_stream() {
    let body = pattern(300_000, 2);
    let origin = OriginBuilder::new(body.clone()).no_ranges().start();
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.bin");
    let out = dl().download(&origin.url("/f.bin"), &dest, &opts(), &CancellationToken::new()).await.unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), body);
    assert_eq!(out.connections_used, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn mid_body_disconnects_are_retried_without_corruption() {
    let body = pattern(600_000, 3);
    let origin = OriginBuilder::new(body.clone()).fail_first(4, 10_000).start();
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.bin");
    dl().download(&origin.url("/f.bin"), &dest, &opts(), &CancellationToken::new()).await.unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), body);
}

#[tokio::test(flavor = "multi_thread")]
async fn persistent_failure_never_publishes_a_file() {
    let body = pattern(200_000, 4);
    let origin = OriginBuilder::new(body).fail_first(1000, 0).start();
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.bin");
    let o = DownloadOptions { max_retries: 1, ..opts() };
    let err = dl().download(&origin.url("/f.bin"), &dest, &o, &CancellationToken::new()).await.unwrap_err();
    assert!(err.is_retryable() || matches!(err, DownloadError::Truncated { .. }), "{err:?}");
    assert!(!dest.exists(), "an incomplete download must never appear under the final name");
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_then_resume_only_fetches_missing_ranges() {
    let total = 3_000_000usize;
    let body = pattern(total, 5);
    let origin = OriginBuilder::new(body.clone()).delay_ms(5).start();
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.bin");
    let downloader = dl();

    let cancel = CancellationToken::new();
    let seen = Arc::new(AtomicU64::new(0));
    let (c2, s2) = (cancel.clone(), Arc::clone(&seen));
    let o = DownloadOptions {
        progress: Some(Arc::new(move |p: Progress| {
            s2.store(p.downloaded, Ordering::Relaxed);
            if p.downloaded > 800_000 {
                c2.cancel();
            }
        })),
        connections: 2,
        ..opts()
    };
    let err = downloader.download(&origin.url("/f.bin"), &dest, &o, &cancel).await.unwrap_err();
    assert!(matches!(err, DownloadError::Cancelled), "{err:?}");
    assert!(!dest.exists());
    assert!(dir.path().join("f.bin.nova-state").exists(), "state must survive cancellation");

    origin.clear_log();
    let out = downloader.download(&origin.url("/f.bin"), &dest, &opts(), &CancellationToken::new()).await.unwrap();
    assert!(out.resumed);
    assert_eq!(std::fs::read(&dest).unwrap(), body);
    let fetched = origin.requested_bytes(total as u64);
    assert!(fetched < total as u64, "resume re-downloaded everything: {fetched}");
}

#[tokio::test(flavor = "multi_thread")]
async fn changed_source_never_mixes_old_and_new_bytes() {
    let total = 2_000_000usize;
    let old = pattern(total, 6);
    let new = pattern(total, 7);
    let origin = OriginBuilder::new(old).delay_ms(5).start();
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.bin");
    let downloader = dl();

    let cancel = CancellationToken::new();
    let c2 = cancel.clone();
    let o = DownloadOptions {
        progress: Some(Arc::new(move |p: Progress| {
            if p.downloaded > 500_000 {
                c2.cancel();
            }
        })),
        connections: 2,
        ..opts()
    };
    let _ = downloader.download(&origin.url("/f.bin"), &dest, &o, &cancel).await;

    origin.replace_content(new.clone(), Some("\"v2\""));
    let out = downloader.download(&origin.url("/f.bin"), &dest, &opts(), &CancellationToken::new()).await.unwrap();
    assert!(!out.resumed, "stale partial data from v1 must be discarded");
    assert_eq!(std::fs::read(&dest).unwrap(), new);
}

/// Downloads until more than `at` bytes are on disk, then stops, as the Stop button does.
async fn stop_after(url: &str, dest: &std::path::Path, at: u64) {
    let cancel = CancellationToken::new();
    let c2 = cancel.clone();
    let o = DownloadOptions {
        progress: Some(Arc::new(move |p: Progress| {
            if p.downloaded > at {
                c2.cancel();
            }
        })),
        connections: 2,
        ..opts()
    };
    let err = dl().download(url, dest, &o, &cancel).await.unwrap_err();
    assert!(matches!(err, DownloadError::Cancelled), "{err:?}");
}

const DAY_1: &str = "Mon, 01 Jun 2026 10:00:00 GMT";
const DAY_2: &str = "Tue, 02 Jun 2026 10:00:00 GMT";
const SIZE: usize = 3_000_000;

/// A slow enough origin that "stop" lands in the middle of the file.
fn slow(body: &[u8]) -> OriginBuilder {
    OriginBuilder::new(body.to_vec()).delay_ms(5)
}

async fn assert_resumes(origin: &common::Origin, dest: &std::path::Path, body: &[u8]) {
    origin.clear_log();
    let out = dl().download(&origin.url("/f.bin"), dest, &opts(), &CancellationToken::new()).await.unwrap();
    assert!(out.resumed, "it started from the beginning again");
    assert_eq!(std::fs::read(dest).unwrap(), body);
    let fetched = origin.requested_bytes(body.len() as u64);
    assert!(fetched < body.len() as u64, "as much as the whole file was fetched again: {fetched}");
}

#[tokio::test(flavor = "multi_thread")]
async fn resume_without_a_validator_checks_the_bytes_and_continues() {
    let body = pattern(SIZE, 8);
    let origin = slow(&body).etag(None).start();
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.bin");
    stop_after(&origin.url("/f.bin"), &dest, 1_500_000).await;
    assert_resumes(&origin, &dest, &body).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn resume_without_a_validator_starts_over_when_the_bytes_differ() {
    let (old, new) = (pattern(SIZE, 8), pattern(SIZE, 9));
    let origin = slow(&old).etag(None).start();
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.bin");
    stop_after(&origin.url("/f.bin"), &dest, 1_500_000).await;
    origin.replace_content(new.clone(), None);
    let out = dl().download(&origin.url("/f.bin"), &dest, &opts(), &CancellationToken::new()).await.unwrap();
    assert!(!out.resumed, "same size, other content: nothing old may be kept");
    assert_eq!(std::fs::read(&dest).unwrap(), new);
}

#[tokio::test(flavor = "multi_thread")]
async fn resume_survives_a_mirror_with_another_date() {
    let body = pattern(SIZE, 11);
    let origin = slow(&body).etag(None).last_modified(DAY_1).start();
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.bin");
    stop_after(&origin.url("/f.bin"), &dest, 1_500_000).await;
    origin.set_last_modified(DAY_2);
    assert_resumes(&origin, &dest, &body).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_stops_offering_ranges_does_not_cost_the_downloaded_part() {
    let body = pattern(SIZE, 12);
    let origin = slow(&body).start();
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.bin");
    stop_after(&origin.url("/f.bin"), &dest, 1_500_000).await;

    origin.set_ranges(false);
    let err = dl().download(&origin.url("/f.bin"), &dest, &opts(), &CancellationToken::new()).await.unwrap_err();
    assert!(matches!(err, DownloadError::SourceChanged(_)), "{err:?}");
    assert!(!dest.exists());
    assert!(dir.path().join("f.bin.nova-part").exists(), "the downloaded part was thrown away");
    assert!(dir.path().join("f.bin.nova-state").exists());

    origin.set_ranges(true);
    assert_resumes(&origin, &dest, &body).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_that_cannot_be_made_keeps_the_downloaded_part() {
    let body = pattern(SIZE, 13);
    let origin = slow(&body).etag(None).start();
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.bin");
    stop_after(&origin.url("/f.bin"), &dest, 1_500_000).await;

    origin.fail_next(1000);
    let o = DownloadOptions { max_retries: 1, ..opts() };
    let err = dl().download(&origin.url("/f.bin"), &dest, &o, &CancellationToken::new()).await.unwrap_err();
    assert!(err.is_retryable(), "{err:?}");
    assert!(dir.path().join("f.bin.nova-state").exists(), "the downloaded part was thrown away");

    origin.fail_next(0);
    assert_resumes(&origin, &dest, &body).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn hash_mismatch_blocks_publication() {
    let body = pattern(100_000, 9);
    let origin = OriginBuilder::new(body).start();
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.bin");
    let o = DownloadOptions { expected_sha256: Some("ab".repeat(32)), ..opts() };
    let err = dl().download(&origin.url("/f.bin"), &dest, &o, &CancellationToken::new()).await.unwrap_err();
    assert!(matches!(err, DownloadError::Integrity(_)), "{err:?}");
    assert!(!dest.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn matching_hash_is_accepted() {
    let body = pattern(100_000, 10);
    let origin = OriginBuilder::new(body.clone()).start();
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.bin");
    let o = DownloadOptions { expected_sha256: Some(sha_of(&body)), ..opts() };
    dl().download(&origin.url("/f.bin"), &dest, &o, &CancellationToken::new()).await.unwrap();
    assert!(dest.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn existing_destination_is_not_overwritten() {
    let origin = OriginBuilder::new(pattern(1000, 1)).start();
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.bin");
    std::fs::write(&dest, b"mine").unwrap();
    let err = dl().download(&origin.url("/f.bin"), &dest, &opts(), &CancellationToken::new()).await.unwrap_err();
    assert!(matches!(err, DownloadError::DestinationExists(_)));
    assert_eq!(std::fs::read(&dest).unwrap(), b"mine");
}

#[tokio::test(flavor = "multi_thread")]
async fn private_hosts_are_blocked_by_default() {
    nova_download_core::init_tls();
    let origin = OriginBuilder::new(pattern(1000, 1)).start();
    let strict = Downloader::new(DownloaderConfig::default()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let err = strict
        .download(&origin.url("/f.bin"), &dir.path().join("f"), &opts(), &CancellationToken::new())
        .await
        .unwrap_err();
    assert!(matches!(err, DownloadError::BlockedHost(_)), "{err:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn probe_reports_size_ranges_and_name() {
    let origin = OriginBuilder::new(pattern(5000, 1)).start();
    let p = dl().probe(&origin.url("/dir/some%20file.mp4"), &opts()).await.unwrap();
    assert_eq!(p.total, Some(5000));
    assert!(p.accepts_ranges);
    assert_eq!(p.suggested_filename, "some file.mp4");
}

#[tokio::test(flavor = "multi_thread")]
async fn rate_limit_slows_a_real_download_and_can_be_lifted() {
    let body = pattern(600_000, 7);
    let origin = OriginBuilder::new(body.clone()).start();
    let dir = tempfile::tempdir().unwrap();
    let d = dl();

    d.set_rate_limit(300_000); // 300 KB/s: 600 KB must take about two seconds
    let t = std::time::Instant::now();
    d.download(&origin.url("/slow.bin"), &dir.path().join("slow.bin"), &opts(), &CancellationToken::new())
        .await
        .unwrap();
    let slow = t.elapsed();
    assert_eq!(std::fs::read(dir.path().join("slow.bin")).unwrap(), body);
    assert!(slow >= Duration::from_millis(1200), "limit not applied: {slow:?}");

    d.set_rate_limit(0);
    let t = std::time::Instant::now();
    d.download(&origin.url("/fast.bin"), &dir.path().join("fast.bin"), &opts(), &CancellationToken::new())
        .await
        .unwrap();
    assert!(t.elapsed() < slow / 2, "limit not lifted");
    assert_eq!(d.rate_limit(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn idle_connections_take_over_the_tail_of_a_single_big_chunk() {
    let body = pattern(3_000_000, 7);
    let origin = OriginBuilder::new(body.clone()).delay_ms(3).start();
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.bin");
    // One chunk covers the whole file: without work stealing only one connection would ever run.
    let o = DownloadOptions { connections: 4, chunk_size: 100 * 1024 * 1024, ..opts() };
    dl().download(&origin.url("/f.bin"), &dest, &o, &CancellationToken::new()).await.unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), body, "split ranges must meet without gaps or overlaps");
    assert!(
        origin.range_requests().len() > 3,
        "idle connections should have taken over parts: {:?}",
        origin.range_requests()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn dynamic_split_can_be_switched_off() {
    let body = pattern(1_500_000, 8);
    let origin = OriginBuilder::new(body.clone()).start();
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.bin");
    let o = DownloadOptions { connections: 4, chunk_size: 100 * 1024 * 1024, dynamic_split: false, ..opts() };
    dl().download(&origin.url("/f.bin"), &dest, &o, &CancellationToken::new()).await.unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), body);
    assert_eq!(origin.range_requests().len(), 2, "probe plus one chunk request: {:?}", origin.range_requests());
}

#[tokio::test(flavor = "multi_thread")]
async fn splitting_survives_dropped_connections() {
    let body = pattern(4_000_000, 9);
    let origin = OriginBuilder::new(body.clone()).fail_first(6, 40_000).delay_ms(1).start();
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.bin");
    let o = DownloadOptions { connections: 6, chunk_size: 100 * 1024 * 1024, ..opts() };
    dl().download(&origin.url("/f.bin"), &dest, &o, &CancellationToken::new()).await.unwrap();
    assert_eq!(sha_of(&std::fs::read(&dest).unwrap()), sha_of(&body));
}
