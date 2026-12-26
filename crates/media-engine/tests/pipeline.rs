use nova_download_core::{CancellationToken, Downloader, DownloaderConfig};
use nova_media_engine::*;
use nova_testkit::{DirServer, ffmpeg, ffmpeg_in, have_ffmpeg, make_fixtures};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

fn engine() -> MediaEngine {
    nova_download_core::init_tls();
    let dl = Arc::new(Downloader::new(DownloaderConfig { allow_private_hosts: true, ..Default::default() }).unwrap());
    let tools = Arc::new(Tools::new(FfmpegConfig::default()));
    MediaEngine::new(dl, tools, None)
}

macro_rules! need_ffmpeg {
    () => {
        if !have_ffmpeg() {
            eprintln!("skipped: ffmpeg/ffprobe not installed");
            return;
        }
    };
}

async fn run_option(e: &MediaEngine, opt: &MediaOption, dest: &std::path::Path) -> Result<MediaJobOutcome, MediaError> {
    e.job(JobSettings::default()).run(&opt.plan, dest, None, &CancellationToken::new()).await
}

#[tokio::test(flavor = "multi_thread")]
async fn direct_file_is_downloaded_validated_and_published() {
    need_ffmpeg!();
    let src = tempfile::tempdir().unwrap();
    make_fixtures(src.path());
    let server = DirServer::start(src.path().to_path_buf());
    let e = engine();
    let info =
        e.inspect(&server.url("muxed.mp4"), &InspectOptions::default(), &CancellationToken::new()).await.unwrap();
    let opt = select_option(&info.items[0].options, QualityChoice::Best).unwrap();
    let out = tempfile::tempdir().unwrap();
    let dest = out.path().join("clip.mp4");
    let res = run_option(&e, opt, &dest).await.unwrap();
    let r = res.report.unwrap();
    assert!(dest.exists() && r.video_codec.is_some() && r.audio_codec.is_some() && r.decoded_fully);
    assert!((r.duration - 3.0).abs() < 0.5);
    assert!(!out.path().join("clip.mp4.nova-work").exists(), "work dir must be cleaned up");
}

#[tokio::test(flavor = "multi_thread")]
async fn separate_audio_and_video_streams_are_muxed_without_reencoding() {
    need_ffmpeg!();
    let src = tempfile::tempdir().unwrap();
    make_fixtures(src.path());
    let server = DirServer::start(src.path().to_path_buf());
    let plan = DownloadPlan {
        title: "t".into(),
        streams: vec![
            PlannedStream {
                role: StreamRole::Video,
                source: StreamSource::Progressive { url: server.url("video.mp4") },
                headers: vec![],
                ext: "mp4".into(),
                expect_video: true,
                expect_audio: false,
                est_size: None,
            },
            PlannedStream {
                role: StreamRole::Audio,
                source: StreamSource::Progressive { url: server.url("audio.m4a") },
                headers: vec![],
                ext: "m4a".into(),
                expect_video: false,
                expect_audio: true,
                est_size: None,
            },
        ],
        output_ext: "mp4".into(),
        expected_duration: Some(3.0),
        mux: MuxPolicy::default(),
    };
    let e = engine();
    let out = tempfile::tempdir().unwrap();
    let dest = out.path().join("m.mp4");
    let stages = Arc::new(std::sync::Mutex::new(Vec::new()));
    let s2 = Arc::clone(&stages);
    let cb: JobEventFn = Arc::new(move |ev| {
        if let JobEvent::Stage(s) = ev {
            s2.lock().unwrap().push(s);
        }
    });
    let res = e.job(JobSettings::default()).run(&plan, &dest, Some(cb), &CancellationToken::new()).await.unwrap();
    let r = res.report.unwrap();
    assert_eq!(r.video_codec.as_deref(), Some("h264"), "video must be stream-copied, not re-encoded");
    assert_eq!(r.audio_codec.as_deref(), Some("aac"));
    let stages = stages.lock().unwrap().clone();
    assert!(stages.contains(&Stage::Muxing) && stages.last() == Some(&Stage::Done));
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_expected_audio_blocks_publication() {
    need_ffmpeg!();
    let src = tempfile::tempdir().unwrap();
    make_fixtures(src.path());
    let server = DirServer::start(src.path().to_path_buf());
    // The plan promises audio, but the only stream has none.
    let plan = DownloadPlan {
        title: "t".into(),
        streams: vec![PlannedStream {
            role: StreamRole::Muxed,
            source: StreamSource::Progressive { url: server.url("video.mp4") },
            headers: vec![],
            ext: "mp4".into(),
            expect_video: true,
            expect_audio: true,
            est_size: None,
        }],
        output_ext: "mp4".into(),
        expected_duration: None,
        mux: MuxPolicy::default(),
    };
    let e = engine();
    let out = tempfile::tempdir().unwrap();
    let dest = out.path().join("x.mp4");
    let err = e.job(JobSettings::default()).run(&plan, &dest, None, &CancellationToken::new()).await.unwrap_err();
    assert!(matches!(err, MediaError::ValidationFailed(_)), "{err:?}");
    assert!(!dest.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn corrupt_file_is_never_delivered() {
    need_ffmpeg!();
    let src = tempfile::tempdir().unwrap();
    std::fs::write(src.path().join("broken.mp4"), vec![0x42u8; 50_000]).unwrap();
    let server = DirServer::start(src.path().to_path_buf());
    let e = engine();
    let info =
        e.inspect(&server.url("broken.mp4"), &InspectOptions::default(), &CancellationToken::new()).await.unwrap();
    let out = tempfile::tempdir().unwrap();
    let dest = out.path().join("b.mp4");
    let err = run_option(&e, &info.items[0].options[0], &dest).await.unwrap_err();
    assert!(matches!(err, MediaError::ValidationFailed(_)), "{err:?}");
    assert!(!dest.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn hls_stream_is_detected_downloaded_and_remuxed() {
    need_ffmpeg!();
    let src = tempfile::tempdir().unwrap();
    make_fixtures(src.path());
    let d = src.path();
    let p = |n: &str| d.join(n).to_string_lossy().into_owned();
    ffmpeg(&[
        "-i",
        &p("muxed.mp4"),
        "-c:v",
        "libx264",
        "-c:a",
        "aac",
        "-f",
        "hls",
        "-hls_time",
        "1",
        "-hls_playlist_type",
        "vod",
        "-hls_segment_filename",
        &p("seg%d.ts"),
        &p("index.m3u8"),
    ]);
    std::fs::write(
        d.join("master.m3u8"),
        "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=900000,RESOLUTION=320x240\nindex.m3u8\n",
    )
    .unwrap();
    let server = DirServer::start(d.to_path_buf());
    let e = engine();
    let info =
        e.inspect(&server.url("master.m3u8"), &InspectOptions::default(), &CancellationToken::new()).await.unwrap();
    assert_eq!(info.items[0].options[0].label, "240p");
    let out = tempfile::tempdir().unwrap();
    let dest = out.path().join("h.mp4");
    let seen = Arc::new(AtomicBool::new(false));
    let s2 = Arc::clone(&seen);
    let cb: JobEventFn = Arc::new(move |ev| {
        if matches!(ev, JobEvent::Segments { .. }) {
            s2.store(true, Ordering::Relaxed);
        }
    });
    let res = e
        .job(JobSettings::default())
        .run(&info.items[0].options[0].plan, &dest, Some(cb), &CancellationToken::new())
        .await
        .unwrap();
    let r = res.report.unwrap();
    assert!(seen.load(Ordering::Relaxed));
    assert!(r.video_codec.is_some() && r.audio_codec.is_some());
    assert!((r.duration - 3.0).abs() < 1.0, "duration {}", r.duration);
}

#[tokio::test(flavor = "multi_thread")]
async fn dash_stream_is_detected_downloaded_and_muxed() {
    need_ffmpeg!();
    let src = tempfile::tempdir().unwrap();
    make_fixtures(src.path());
    let d = src.path();
    // Run inside the fixture folder with relative names. The DASH muxer writes its segments "next to the manifest" by
    // looking for `/` in the output path; an absolute Windows path (`C:\\...`) has none, so the segments used to land
    // in the working directory and the server answered 404 (MediaError::Unavailable) for them.
    ffmpeg_in(
        d,
        &[
            "-i",
            "muxed.mp4",
            "-map",
            "0:v",
            "-map",
            "0:a",
            "-c:v",
            "libx264",
            "-c:a",
            "aac",
            "-f",
            "dash",
            "-seg_duration",
            "1",
            "-use_timeline",
            "1",
            "-use_template",
            "1",
            "manifest.mpd",
        ],
    );
    // If this fails, the fixture (not the engine) is wrong.
    let segments =
        std::fs::read_dir(d).unwrap().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "m4s")).count();
    assert!(d.join("manifest.mpd").is_file() && segments >= 2, "DASH fixture incomplete: {segments} segments in {d:?}");
    let server = DirServer::start(d.to_path_buf());
    let e = engine();
    let info =
        e.inspect(&server.url("manifest.mpd"), &InspectOptions::default(), &CancellationToken::new()).await.unwrap();
    let video = select_option(&info.items[0].options, QualityChoice::Best).unwrap();
    assert!(video.needs_mux, "DASH keeps audio and video separate");
    let out = tempfile::tempdir().unwrap();
    let dest = out.path().join("d.mp4");
    let res = run_option(&e, video, &dest).await.unwrap();
    let r = res.report.unwrap();
    assert!(r.video_codec.is_some() && r.audio_codec.is_some());
    assert!((r.duration - 3.0).abs() < 1.0, "duration {}", r.duration);
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_audio_segment_stream_reports_audio_error() {
    need_ffmpeg!();
    let src = tempfile::tempdir().unwrap();
    make_fixtures(src.path());
    let server = DirServer::start(src.path().to_path_buf());
    let plan = DownloadPlan {
        title: "t".into(),
        streams: vec![
            PlannedStream {
                role: StreamRole::Video,
                source: StreamSource::Progressive { url: server.url("video.mp4") },
                headers: vec![],
                ext: "mp4".into(),
                expect_video: true,
                expect_audio: false,
                est_size: None,
            },
            PlannedStream {
                role: StreamRole::Audio,
                source: StreamSource::Progressive { url: server.url("nope.m4a") },
                headers: vec![],
                ext: "m4a".into(),
                expect_video: false,
                expect_audio: true,
                est_size: None,
            },
        ],
        output_ext: "mp4".into(),
        expected_duration: None,
        mux: MuxPolicy::default(),
    };
    let e = engine();
    let out = tempfile::tempdir().unwrap();
    let dest = out.path().join("a.mp4");
    let err = e.job(JobSettings::default()).run(&plan, &dest, None, &CancellationToken::new()).await.unwrap_err();
    assert!(matches!(err, MediaError::AudioStreamMissing), "{err:?}");
    assert!(!dest.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelled_job_publishes_nothing() {
    need_ffmpeg!();
    let src = tempfile::tempdir().unwrap();
    make_fixtures(src.path());
    let server = DirServer::start(src.path().to_path_buf());
    let e = engine();
    let info =
        e.inspect(&server.url("muxed.mp4"), &InspectOptions::default(), &CancellationToken::new()).await.unwrap();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let out = tempfile::tempdir().unwrap();
    let dest = out.path().join("c.mp4");
    let err =
        e.job(JobSettings::default()).run(&info.items[0].options[0].plan, &dest, None, &cancel).await.unwrap_err();
    assert!(matches!(err, MediaError::Cancelled | MediaError::Download(_)), "{err:?}");
    assert!(!dest.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn quality_selection_never_invents_missing_qualities() {
    need_ffmpeg!();
    let src = tempfile::tempdir().unwrap();
    make_fixtures(src.path());
    std::fs::write(src.path().join("master.m3u8"), "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=900000,RESOLUTION=320x240\nindex.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=300000,RESOLUTION=160x120\nlow.m3u8\n").unwrap();
    let server = DirServer::start(src.path().to_path_buf());
    let e = engine();
    let info =
        e.inspect(&server.url("master.m3u8"), &InspectOptions::default(), &CancellationToken::new()).await.unwrap();
    let opts = &info.items[0].options;
    assert_eq!(opts.iter().map(|o| o.label.as_str()).collect::<Vec<_>>(), ["240p", "120p"]);
    assert!(select_option(opts, QualityChoice::ExactHeight(1080)).is_err());
    assert_eq!(select_option(opts, QualityChoice::MaxHeight(200)).unwrap().height, Some(120));
}

#[tokio::test(flavor = "multi_thread")]
async fn unsupported_pages_fail_with_a_clear_code() {
    nova_download_core::init_tls();
    let src = tempfile::tempdir().unwrap();
    std::fs::write(src.path().join("page.html"), "<html></html>").unwrap();
    let server = DirServer::start(src.path().to_path_buf());
    let e = engine(); // no yt-dlp configured
    let err =
        e.inspect(&server.url("page.html"), &InspectOptions::default(), &CancellationToken::new()).await.unwrap_err();
    assert!(matches!(err, MediaError::Tool(_) | MediaError::UnsupportedSource), "{err:?}");
}

/// Stop, then continue: a stream that was already complete must show up as downloaded, or the progress bar starts
/// from zero although nothing is fetched again.
#[tokio::test(flavor = "multi_thread")]
async fn a_continued_job_reports_the_streams_it_already_has() {
    let src = tempfile::tempdir().unwrap();
    let server = DirServer::start(src.path().to_path_buf());
    let video = |source| PlannedStream {
        role: StreamRole::Video,
        source,
        headers: vec![],
        ext: "mp4".into(),
        expect_video: true,
        expect_audio: false,
        est_size: None,
    };
    // The audio is missing on the server, so the job ends right after the video stream was looked at.
    let audio = PlannedStream {
        role: StreamRole::Audio,
        source: StreamSource::Progressive { url: server.url("gone.m4a") },
        ext: "m4a".into(),
        expect_video: false,
        expect_audio: true,
        ..video(StreamSource::Progressive { url: String::new() })
    };
    let segments = vec![server.url("1.ts"), server.url("2.ts")];
    for (source, saved) in [
        (StreamSource::Progressive { url: server.url("video.mp4") }, "s0.mp4"),
        (StreamSource::Segments { init: None, segments }, "s0.ts"),
    ] {
        let progressive = matches!(source, StreamSource::Progressive { .. });
        let plan = DownloadPlan {
            title: "t".into(),
            streams: vec![video(source), audio.clone()],
            output_ext: "mp4".into(),
            expected_duration: None,
            mux: MuxPolicy::default(),
        };
        let out = tempfile::tempdir().unwrap();
        let dest = out.path().join("x.mp4");
        let work = out.path().join("x.mp4.nova-work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join(saved), vec![0u8; 1000]).unwrap();

        let events = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = Arc::clone(&events);
        let on_event: JobEventFn = Arc::new(move |e| seen.lock().unwrap().push(e));
        let err = engine()
            .job(JobSettings::default())
            .run(&plan, &dest, Some(on_event), &CancellationToken::new())
            .await
            .unwrap_err();
        assert!(matches!(err, MediaError::AudioStreamMissing), "{err:?}");

        let events = events.lock().unwrap();
        let reported = events.iter().any(|e| match e {
            JobEvent::Stream { index: 0, downloaded: 1000, total: Some(1000) } => progressive,
            JobEvent::Segments { index: 0, done: 2, total: 2 } => !progressive,
            _ => false,
        });
        assert!(reported, "the finished stream was not reported: {events:?}");
    }
}
