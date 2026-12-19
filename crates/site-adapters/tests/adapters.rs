#![cfg(unix)]

use nova_media_engine::*;
use nova_site_adapters::{InstagramAdapter, RateGate, TikTokAdapter};
use nova_ytdlp_bridge::{BridgeConfig, CookieFile, YtDlp};
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use url::Url;

fn fake_ytdlp(dir: &std::path::Path) -> Arc<YtDlp> {
    let path = dir.join("yt-dlp");
    // Echoes the URL it was called with into the title so tests can see what was passed.
    std::fs::write(
        &path,
        r#"#!/bin/sh
for a in "$@"; do last="$a"; done
case "$last" in
  *blocked*) echo "ERROR: [Instagram] x: Login required" >&2; exit 1;;
esac
case " $* " in *" --yes-playlist "*) mode=playlist;; *) mode=single;; esac
cat <<JSON
{"id":"x","title":"$mode $last","formats":[
 {"format_id":"v","url":"https://cdn.test/v.mp4","ext":"mp4","height":720,"width":1280,"vcodec":"avc1","acodec":"mp4a","protocol":"https"}]}
JSON
"#,
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    Arc::new(YtDlp::new(BridgeConfig::new(path)).unwrap())
}

fn ctx(y: Arc<YtDlp>, cookies: Option<Arc<CookieFile>>) -> AdapterContext {
    AdapterContext { ytdlp: Some(y), cookies, cancel: CancellationToken::new() }
}

fn fast() -> RateGate {
    RateGate::new(Duration::from_millis(1))
}

#[tokio::test]
async fn instagram_reel_is_extracted_without_tracking_parameters() {
    let d = tempfile::tempdir().unwrap();
    let a = InstagramAdapter::with_gate(fast());
    let url = Url::parse("https://www.instagram.com/reel/ABC/?igsh=tracker&utm_source=x").unwrap();
    let info = a.inspect(&url, &ctx(fake_ytdlp(d.path()), None)).await.unwrap();
    assert_eq!(info.adapter_id, "instagram");
    assert!(info.title.starts_with("single "), "reels are single items: {}", info.title);
    assert!(!info.title.contains("igsh") && !info.title.contains("utm"), "{}", info.title);
    assert_eq!(info.items[0].options[0].label, "720p HD");
}

#[tokio::test]
async fn instagram_posts_expand_carousels() {
    let d = tempfile::tempdir().unwrap();
    let a = InstagramAdapter::with_gate(fast());
    let info = a
        .inspect(&Url::parse("https://www.instagram.com/p/XYZ/").unwrap(), &ctx(fake_ytdlp(d.path()), None))
        .await
        .unwrap();
    assert!(info.title.starts_with("playlist "));
}

#[tokio::test]
async fn stories_require_an_authorised_session_before_any_request() {
    let d = tempfile::tempdir().unwrap();
    let a = InstagramAdapter::with_gate(fast());
    let url = Url::parse("https://www.instagram.com/stories/someone/123/").unwrap();
    let err = a.inspect(&url, &ctx(fake_ytdlp(d.path()), None)).await.unwrap_err();
    assert!(matches!(err, MediaError::LoginRequired));
    let jar = Arc::new(CookieFile::create("# Netscape HTTP Cookie File\n").unwrap());
    assert!(a.inspect(&url, &ctx(fake_ytdlp(d.path()), Some(jar))).await.is_ok());
}

#[tokio::test]
async fn private_content_surfaces_as_login_required_not_a_crash() {
    let d = tempfile::tempdir().unwrap();
    let a = InstagramAdapter::with_gate(fast());
    let url = Url::parse("https://www.instagram.com/reel/blocked/").unwrap();
    let err = a.inspect(&url, &ctx(fake_ytdlp(d.path()), None)).await.unwrap_err();
    assert!(matches!(err, MediaError::LoginRequired), "{err:?}");
}

#[tokio::test]
async fn non_content_urls_are_unsupported() {
    let d = tempfile::tempdir().unwrap();
    let y = fake_ytdlp(d.path());
    let ig = InstagramAdapter::with_gate(fast());
    assert!(matches!(
        ig.inspect(&Url::parse("https://www.instagram.com/someone/").unwrap(), &ctx(y.clone(), None)).await,
        Err(MediaError::UnsupportedSource)
    ));
    let tt = TikTokAdapter::with_gate(fast());
    assert!(matches!(
        tt.inspect(&Url::parse("https://www.tiktok.com/@someone").unwrap(), &ctx(y, None)).await,
        Err(MediaError::UnsupportedSource)
    ));
}

#[tokio::test]
async fn tiktok_video_is_extracted() {
    let d = tempfile::tempdir().unwrap();
    let a = TikTokAdapter::with_gate(fast());
    let url = Url::parse("https://www.tiktok.com/@user/video/7300000000000000000?_t=abc").unwrap();
    let info = a.inspect(&url, &ctx(fake_ytdlp(d.path()), None)).await.unwrap();
    assert_eq!(info.adapter_id, "tiktok");
    assert!(!info.title.contains("_t=abc"));
}

#[tokio::test]
async fn rate_gate_spaces_requests_and_honours_cancellation() {
    let gate = RateGate::new(Duration::from_millis(150));
    let cancel = CancellationToken::new();
    let t = Instant::now();
    assert!(gate.wait(&cancel).await);
    assert!(gate.wait(&cancel).await);
    assert!(t.elapsed() >= Duration::from_millis(140), "second call must wait");
    let c2 = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(20)).await;
        c2.cancel();
    });
    assert!(!gate.wait(&cancel).await);
}

#[tokio::test]
async fn engine_routes_to_dedicated_adapters_and_exposes_health() {
    nova_download_core::init_tls();
    let d = tempfile::tempdir().unwrap();
    let dl = Arc::new(nova_download_core::Downloader::new(Default::default()).unwrap());
    let mut engine = MediaEngine::new(dl, Arc::new(Tools::new(FfmpegConfig::default())), Some(fake_ytdlp(d.path())));
    engine.register_adapter(Arc::new(InstagramAdapter::with_gate(fast())));
    engine.register_adapter(Arc::new(TikTokAdapter::with_gate(fast())));
    let info = engine
        .inspect("https://www.instagram.com/reel/ABC/", &InspectOptions::default(), &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(info.adapter_id, "instagram");
    let ids: Vec<_> = engine.registry().list().into_iter().map(|(id, _, _)| id).collect();
    assert_eq!(ids.last(), Some(&"generic-ytdlp"), "generic fallback must stay last: {ids:?}");
    // Kill-switch: Instagram off, everything else keeps working.
    engine.registry().set_enabled("instagram", false);
    let err = engine
        .inspect("https://www.instagram.com/reel/ABC/", &InspectOptions::default(), &CancellationToken::new())
        .await
        .unwrap_err();
    assert!(matches!(err, MediaError::UnsupportedSource));
    assert!(
        engine
            .inspect("https://www.tiktok.com/@u/video/1", &InspectOptions::default(), &CancellationToken::new())
            .await
            .is_ok()
    );
}
