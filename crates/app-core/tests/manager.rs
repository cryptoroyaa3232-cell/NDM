use nova_app_core::analyze::{Analysis, analyze};
use nova_app_core::manager::{DuplicateReason, Env, EventSink, Job, Manager, Status, Task};
use nova_app_core::settings::Settings;
use nova_app_core::tools::{ToolPaths, build_engine};
use nova_download_core::{CancellationToken, Downloader, DownloaderConfig};
use nova_testkit::{DirServer, have_ffmpeg, make_fixtures};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Sink {
    events: Mutex<Vec<Task>>,
    removed: Mutex<Vec<String>>,
}

impl EventSink for Sink {
    fn updated(&self, t: &Task) {
        self.events.lock().unwrap().push(t.clone());
    }
    fn removed(&self, id: &str) {
        self.removed.lock().unwrap().push(id.to_string());
    }
}

struct Fixture {
    manager: Manager,
    sink: Arc<Sink>,
    env: Env,
    downloads: PathBuf,
    store: PathBuf,
    _dir: tempfile::TempDir,
}

fn env(settings: Settings) -> Env {
    nova_download_core::init_tls();
    let downloader =
        Arc::new(Downloader::new(DownloaderConfig { allow_private_hosts: true, ..Default::default() }).unwrap());
    let paths = ToolPaths { ffmpeg: "ffmpeg".into(), ffprobe: "ffprobe".into(), ytdlp: None, deno: None };
    let engine = Arc::new(build_engine(Arc::clone(&downloader), &paths));
    Env { downloader, engine: Arc::new(RwLock::new(engine)), settings: Arc::new(RwLock::new(settings)) }
}

fn fixture(max_concurrent: u8) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let downloads = dir.path().join("dl");
    let store = dir.path().join("tasks.json");
    let settings = Settings { max_concurrent, download_dir: Some(downloads.clone()), ..Default::default() };
    let env = env(settings);
    let sink = Arc::new(Sink::default());
    let manager = Manager::new(env.clone(), sink.clone(), store.clone(), downloads.clone());
    Fixture { manager, sink, env, downloads, store, _dir: dir }
}

async fn wait_for(f: &Fixture, id: &str, want: impl Fn(&Task) -> bool) -> Task {
    let t0 = Instant::now();
    loop {
        if let Some(t) = f.manager.task(id)
            && want(&t)
        {
            return t;
        }
        assert!(t0.elapsed() < Duration::from_secs(30), "timed out; task = {:?}", f.manager.task(id));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn serve(files: &[(&str, Vec<u8>)], delay_ms: u64) -> (tempfile::TempDir, DirServer) {
    let d = tempfile::tempdir().unwrap();
    for (n, b) in files {
        std::fs::write(d.path().join(n), b).unwrap();
    }
    let s = DirServer::start_slow(d.path().to_path_buf(), delay_ms);
    (d, s)
}

fn big(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i * 7 % 251) as u8).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn file_task_completes_and_reports_progress() {
    let data = big(1_500_000);
    let (_d, srv) = serve(&[("a.bin", data.clone())], 0);
    let f = fixture(3);
    let id = f.manager.add_file(srv.url("a.bin"), "a.bin".into()).unwrap();
    let t = wait_for(&f, &id, |t| t.status == Status::Done).await;
    assert_eq!(std::fs::read(&t.dest).unwrap(), data);
    assert_eq!(t.progress, 1.0);
    let seen: Vec<_> = f.sink.events.lock().unwrap().iter().map(|t| t.status).collect();
    assert_eq!(seen.first(), Some(&Status::Queued));
    assert!(seen.contains(&Status::Downloading) && seen.last() == Some(&Status::Done), "{seen:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn same_name_downloads_never_overwrite_each_other() {
    let (_d, srv) = serve(&[("a.bin", big(50_000))], 0);
    let f = fixture(3);
    let a = f.manager.add_file(srv.url("a.bin"), "a.bin".into()).unwrap();
    let b = f.manager.add_file(srv.url("a.bin"), "a.bin".into()).unwrap();
    let (ta, tb) =
        (wait_for(&f, &a, |t| t.status == Status::Done).await, wait_for(&f, &b, |t| t.status == Status::Done).await);
    assert_ne!(ta.dest, tb.dest);
    assert!(tb.dest.file_name().unwrap().to_str().unwrap().contains("(1)"));
}

#[tokio::test(flavor = "multi_thread")]
async fn pause_keeps_partial_data_and_resume_finishes_the_file() {
    let data = big(3_000_000);
    // Keep the transfer slower than the progress/event throttles so Pause is requested mid-download.
    let (_d, srv) = serve(&[("big.bin", data.clone())], 50);
    let f = fixture(3);
    let id = f.manager.add_file(srv.url("big.bin"), "big.bin".into()).unwrap();
    wait_for(&f, &id, |t| {
        t.status == Status::Downloading && t.progress > 0.05 && t.progress < 0.95
    })
    .await;
    f.manager.pause(&id);
    let paused = wait_for(&f, &id, |t| t.status == Status::Paused).await;
    assert!(
        paused.progress < 1.0 && !paused.dest.exists(),
        "pause must stop before publication (progress={}, destination_exists={})",
        paused.progress,
        paused.dest.exists()
    );
    assert!(paused.dest.with_file_name("big.bin.nova-state").exists(), "partial state must be kept for resume");
    f.manager.resume(&id);
    let done = wait_for(&f, &id, |t| t.status == Status::Done).await;
    assert_eq!(std::fs::read(&done.dest).unwrap(), data);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_discards_partials() {
    let (_d, srv) = serve(&[("big.bin", big(3_000_000))], 3);
    let f = fixture(3);
    let id = f.manager.add_file(srv.url("big.bin"), "big.bin".into()).unwrap();
    wait_for(&f, &id, |t| t.status == Status::Downloading && t.progress > 0.05).await;
    f.manager.cancel(&id);
    let t = wait_for(&f, &id, |t| t.status == Status::Cancelled).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!t.dest.exists());
    assert!(!t.dest.with_file_name("big.bin.nova-part").exists());
    assert!(!t.dest.with_file_name("big.bin.nova-state").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn failures_are_reported_with_a_code_and_can_be_retried() {
    let (_d, srv) = serve(&[], 0);
    let f = fixture(3);
    let id = f.manager.add_file(srv.url("missing.bin"), "missing.bin".into()).unwrap();
    let t = wait_for(&f, &id, |t| t.status == Status::Failed).await;
    let e = t.error.unwrap();
    assert_eq!(e.code, "unavailable");
    assert!(!e.message_fa.is_empty());
    f.manager.resume(&id);
    wait_for(&f, &id, |t| t.status == Status::Failed || t.status == Status::Queued || t.status == Status::Downloading)
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrency_limit_is_respected() {
    let (_d, srv) = serve(&[("a.bin", big(600_000)), ("b.bin", big(600_000)), ("c.bin", big(600_000))], 5);
    let f = fixture(1);
    let ids: Vec<_> =
        ["a.bin", "b.bin", "c.bin"].iter().map(|n| f.manager.add_file(srv.url(n), (*n).into()).unwrap()).collect();
    for id in &ids {
        wait_for(&f, id, |t| t.status == Status::Done).await;
    }
    // Replay the event log: never more than one task downloading at once.
    let mut state = std::collections::HashMap::new();
    let mut max = 0;
    for t in f.sink.events.lock().unwrap().iter() {
        state.insert(t.id.clone(), t.status);
        max = max.max(state.values().filter(|s| **s == Status::Downloading).count());
    }
    assert_eq!(max, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn remove_deletes_entry_and_optionally_the_file() {
    let (_d, srv) = serve(&[("a.bin", big(10_000))], 0);
    let f = fixture(3);
    let id = f.manager.add_file(srv.url("a.bin"), "a.bin".into()).unwrap();
    let t = wait_for(&f, &id, |t| t.status == Status::Done).await;
    f.manager.remove(&id, true);
    assert!(f.manager.task(&id).is_none() && !t.dest.exists());
    assert_eq!(f.sink.removed.lock().unwrap().as_slice(), [id]);
}

#[tokio::test(flavor = "multi_thread")]
async fn tasks_survive_restart_and_interrupted_ones_come_back_paused() {
    let (_d, srv) = serve(&[("a.bin", big(10_000)), ("big.bin", big(3_000_000))], 3);
    let f = fixture(3);
    let done = f.manager.add_file(srv.url("a.bin"), "a.bin".into()).unwrap();
    wait_for(&f, &done, |t| t.status == Status::Done).await;
    let running = f.manager.add_file(srv.url("big.bin"), "big.bin".into()).unwrap();
    wait_for(&f, &running, |t| t.progress > 0.02).await;
    // "Crash": build a second manager from the same store while the first is mid-download.
    let second = Manager::new(f.env.clone(), Arc::new(Sink::default()), f.store.clone(), f.downloads.clone());
    let restored = second.list();
    assert_eq!(restored.iter().find(|t| t.id == done).unwrap().status, Status::Done);
    assert_eq!(restored.iter().find(|t| t.id == running).unwrap().status, Status::Paused);
    // Only the interrupted task comes back, and only once.
    assert_eq!(second.resume_interrupted(), 1);
    assert_eq!(second.resume_interrupted(), 0);
    assert_ne!(second.list().iter().find(|t| t.id == running).unwrap().status, Status::Paused);
    second.cancel(&running);
    f.manager.cancel(&running);
}

#[tokio::test(flavor = "multi_thread")]
async fn files_go_to_their_category_folder() {
    let (_d, srv) = serve(&[("movie.mp4", big(5_000)), ("notes.pdf", big(5_000))], 3);
    let f = fixture(3);
    let videos = tempfile::tempdir().unwrap();
    f.env.settings.write().unwrap().category_dirs.insert("video".into(), videos.path().to_path_buf());
    let v = f.manager.add_file(srv.url("movie.mp4"), "movie.mp4".into()).unwrap();
    let d = f.manager.add_file(srv.url("notes.pdf"), "notes.pdf".into()).unwrap();
    wait_for(&f, &v, |t| t.status == Status::Done).await;
    wait_for(&f, &d, |t| t.status == Status::Done).await;
    assert_eq!(f.manager.task(&v).unwrap().dest, videos.path().join("movie.mp4"));
    assert_eq!(f.manager.task(&d).unwrap().dest, f.downloads.join("notes.pdf"));
}

#[tokio::test(flavor = "multi_thread")]
async fn rejects_non_http_links() {
    let f = fixture(3);
    assert_eq!(f.manager.add_file("file:///etc/passwd".into(), "x".into()).unwrap_err().code, "invalid_url");
    assert_eq!(f.manager.add_file("not a url".into(), "x".into()).unwrap_err().code, "invalid_url");
}

#[tokio::test(flavor = "multi_thread")]
async fn analyze_tells_files_from_media() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("setup.zip"), vec![1u8; 20_000]).unwrap();
    std::fs::write(
        d.path().join("master.m3u8"),
        "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=900000,RESOLUTION=320x240\nindex.m3u8\n",
    )
    .unwrap();
    let srv = DirServer::start(d.path().to_path_buf());
    let f = fixture(3);
    let c = CancellationToken::new();
    match analyze(&f.env, &srv.url("setup.zip"), &c).await.unwrap() {
        Analysis::File { name, size, resumable, .. } => {
            assert_eq!((name.as_str(), size, resumable), ("setup.zip", Some(20_000), true))
        }
        other => panic!("expected a file, got {other:?}"),
    }
    match analyze(&f.env, &srv.url("master.m3u8"), &c).await.unwrap() {
        Analysis::Media { info } => assert_eq!(info.items[0].options[0].label, "240p"),
        other => panic!("expected media, got {other:?}"),
    }
    assert_eq!(analyze(&f.env, "ftp://x/y", &c).await.unwrap_err().code, "invalid_url");
}

#[tokio::test(flavor = "multi_thread")]
async fn media_task_is_validated_before_it_is_done() {
    if !have_ffmpeg() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    make_fixtures(d.path());
    let srv = DirServer::start(d.path().to_path_buf());
    let f = fixture(3);
    let Analysis::Media { info } = analyze(&f.env, &srv.url("muxed.mp4"), &CancellationToken::new()).await.unwrap()
    else {
        panic!("media expected")
    };
    let plan = info.items[0].options[0].plan.clone();
    let id = f.manager.add_media(info.source_url.clone(), "My clip".into(), plan).unwrap();
    let t = wait_for(&f, &id, |t| matches!(t.status, Status::Done | Status::Failed)).await;
    assert_eq!(t.status, Status::Done, "{:?}", t.error);
    assert!(matches!(t.job, Job::Media { .. }));
    assert!(Path::new(&t.dest).exists() && t.dest.to_str().unwrap().ends_with("My clip.mp4"));
    let statuses: Vec<_> = f.sink.events.lock().unwrap().iter().map(|t| t.status).collect();
    assert!(statuses.contains(&Status::Validating), "{statuses:?}");
}

/// Tauri runs synchronous commands (`add_file`, `resume_task`, ...) on the main thread, which is NOT
/// inside the Tokio runtime. Adding a download from there must not panic.
#[test]
fn adding_a_download_from_a_thread_without_a_runtime_does_not_crash() {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let data = big(300_000);
    let (_d, srv) = serve(&[("a.bin", data.clone())], 0);
    let dir = tempfile::tempdir().unwrap();
    let downloads = dir.path().join("dl");
    let settings = Settings { max_concurrent: 2, download_dir: Some(downloads.clone()), ..Default::default() };
    let sink = Arc::new(Sink::default());
    let manager = Manager::with_handle(
        env(settings),
        sink.clone(),
        dir.path().join("tasks.json"),
        downloads,
        rt.handle().clone(),
    );
    // This thread has no runtime context, exactly like Tauri's main thread.
    assert!(tokio::runtime::Handle::try_current().is_err());
    let id = manager.add_file(srv.url("a.bin"), "a.bin".into()).unwrap();
    let t0 = Instant::now();
    loop {
        if let Some(t) = manager.task(&id)
            && t.status == Status::Done
        {
            assert_eq!(std::fs::read(&t.dest).unwrap(), data);
            break;
        }
        assert!(t0.elapsed() < Duration::from_secs(30), "timed out: {:?}", manager.task(&id));
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn finished_downloads_are_handed_to_the_after_download_command() {
    let data = big(200_000);
    let (_d, srv) = serve(&[("a.bin", data.clone())], 0);
    let dir = tempfile::tempdir().unwrap();
    let downloads = dir.path().join("dl");
    let seen = dir.path().join("handed-over.bin");
    let settings = Settings {
        download_dir: Some(downloads.clone()),
        after_download_command: format!("cp \"%FILE%\" \"{}\"", seen.display()),
        ..Default::default()
    };
    let manager = Manager::new(env(settings), Arc::new(Sink::default()), dir.path().join("tasks.json"), downloads);
    manager.add_file(srv.url("a.bin"), "a.bin".into()).unwrap();
    let t0 = Instant::now();
    while !seen.exists() {
        assert!(t0.elapsed() < Duration::from_secs(20), "the command never ran");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(std::fs::read(&seen).unwrap(), data);
}

/// Without FFmpeg a direct video link must still download (as a plain file), not fail.
#[tokio::test(flavor = "multi_thread")]
async fn direct_video_downloads_even_when_no_tools_are_installed() {
    nova_download_core::init_tls();
    let downloader =
        Arc::new(Downloader::new(DownloaderConfig { allow_private_hosts: true, ..Default::default() }).unwrap());
    let paths =
        ToolPaths { ffmpeg: "no-such-ffmpeg".into(), ffprobe: "no-such-ffprobe".into(), ytdlp: None, deno: None };
    let engine = Arc::new(build_engine(Arc::clone(&downloader), &paths));
    let dir = tempfile::tempdir().unwrap();
    let downloads = dir.path().join("dl");
    let settings = Settings { max_concurrent: 2, download_dir: Some(downloads.clone()), ..Default::default() };
    let env = Env { downloader, engine: Arc::new(RwLock::new(engine)), settings: Arc::new(RwLock::new(settings)) };
    let sink = Arc::new(Sink::default());
    let manager = Manager::new(env.clone(), sink, dir.path().join("tasks.json"), downloads);
    let data = big(200_000);
    let (_d, srv) = serve(&[("clip.mp4", data.clone()), ("song.mp3", data.clone())], 0);
    for name in ["clip.mp4", "song.mp3"] {
        let a = analyze(&env, &srv.url(name), &CancellationToken::new()).await.unwrap();
        let Analysis::File { url, name: n, .. } = a else { panic!("a plain file is expected for {name}, got {a:?}") };
        let id = manager.add_file(url, n).unwrap();
        let t0 = Instant::now();
        let t = loop {
            if let Some(t) = manager.task(&id)
                && matches!(t.status, Status::Done | Status::Failed)
            {
                break t;
            }
            assert!(t0.elapsed() < Duration::from_secs(20), "timed out");
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        assert_eq!(t.status, Status::Done, "{name}: {:?}", t.error);
        assert_eq!(std::fs::read(&t.dest).unwrap(), data);
    }
}

/// A download can be saved to a folder chosen just for it (not the category or general folder).
#[tokio::test(flavor = "multi_thread")]
async fn a_download_can_be_saved_to_its_own_folder() {
    let data = big(120_000);
    let (_d, srv) = serve(&[("a.bin", data.clone())], 0);
    let f = fixture(3);
    let own = f._dir.path().join("chosen").join("deep");
    let id = f.manager.add_file_to(srv.url("a.bin"), "a.bin".into(), own.clone()).unwrap();
    let t = wait_for(&f, &id, |t| t.status == Status::Done).await;
    assert_eq!(t.dest.parent().unwrap(), own.as_path());
    assert_eq!(std::fs::read(&t.dest).unwrap(), data);
    assert!(
        f.manager.add_file_to(srv.url("a.bin"), "a.bin".into(), "relative/dir".into()).is_err(),
        "a relative folder is refused"
    );
}

/// Resumes a task the moment it is announced as paused: the narrowest "stop, continue" a user, the notification
/// panel or the network guard can produce.
#[derive(Default)]
struct ResumeAtOnce {
    manager: Mutex<Option<Manager>>,
}

impl EventSink for ResumeAtOnce {
    fn updated(&self, t: &Task) {
        if t.status == Status::Paused
            // Once only.
            && let Some(manager) = self.manager.lock().unwrap().take()
        {
            manager.resume(&t.id);
        }
    }
    fn removed(&self, _: &str) {}
}

#[tokio::test(flavor = "multi_thread")]
async fn a_resume_right_after_pause_is_not_lost() {
    let data = big(3_000_000);
    let (_d, srv) = serve(&[("big.bin", data.clone())], 3);
    let mut f = fixture(3);
    let sink = Arc::new(ResumeAtOnce::default());
    f.manager = Manager::new(f.env.clone(), sink.clone(), f.store.clone(), f.downloads.clone());
    *sink.manager.lock().unwrap() = Some(f.manager.clone());

    let id = f.manager.add_file(srv.url("big.bin"), "big.bin".into()).unwrap();
    wait_for(&f, &id, |t| t.status == Status::Downloading && t.progress > 0.05).await;
    f.manager.pause(&id);
    let done = wait_for(&f, &id, |t| t.status == Status::Done).await;
    assert_eq!(std::fs::read(&done.dest).unwrap(), data);
    assert!(sink.manager.lock().unwrap().is_none(), "the pause was never announced");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_already_there_is_recognised() {
    let data = big(40_000);
    let (_d, srv) = serve(&[("a.bin", data.clone())], 0);
    let f = fixture(3);
    let url = srv.url("a.bin");
    let size = Some(data.len() as u64);
    let found = |url: &str, name: Option<&str>, size: Option<u64>| -> Vec<(DuplicateReason, Option<String>)> {
        f.manager.find_duplicates(url, name, size, None).into_iter().map(|d| (d.reason, d.task_id)).collect()
    };
    assert!(found(&url, Some("a.bin"), size).is_empty(), "nothing is there yet");

    let id = f.manager.add_file(url.clone(), "a.bin".into()).unwrap();
    let done = wait_for(&f, &id, |t| t.status == Status::Done).await;

    let same = vec![(DuplicateReason::SameLink, Some(id.clone()))];
    assert_eq!(found(&url, None, None), same);
    assert_eq!(found(&format!("{url}#part"), None, None), same, "a fragment is not another file");
    // A link that changes every time (a signed URL): the name and size still tell.
    let other = "https://cdn.example.com/get?token=2";
    assert_eq!(found(other, Some("A.BIN"), size), vec![(DuplicateReason::SameFile, Some(id.clone()))]);
    assert!(found(other, Some("a.bin"), Some(1)).is_empty(), "same name, other size: another file");
    assert!(found(other, Some("b.bin"), size).is_empty());

    // The file without its task, as after "remove from list".
    f.manager.remove(&id, false);
    let on_disk = f.manager.find_duplicates(other, Some("a.bin"), size, None);
    assert_eq!((on_disk[0].reason, &on_disk[0].path, on_disk[0].status), (DuplicateReason::OnDisk, &done.dest, None));
    assert_eq!(found(other, Some("a.bin"), None).len(), 1, "size unknown: the name is enough to ask");
    // In a folder chosen for this download only, only that folder counts.
    let elsewhere = tempfile::tempdir().unwrap();
    assert!(f.manager.find_duplicates(other, Some("a.bin"), size, Some(elsewhere.path())).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_gone_or_given_up_is_not_a_duplicate() {
    let data = big(40_000);
    let (_d, srv) = serve(&[("a.bin", data.clone()), ("slow.bin", big(3_000_000))], 3);
    let f = fixture(3);
    let done = f.manager.add_file(srv.url("a.bin"), "a.bin".into()).unwrap();
    let task = wait_for(&f, &done, |t| t.status == Status::Done).await;
    std::fs::remove_file(&task.dest).unwrap();
    let gone = f.manager.find_duplicates(&srv.url("a.bin"), Some("a.bin"), None, None);
    assert!(!gone[0].file_exists && gone[0].file_is_gone(), "the task is reported, the file is said to be missing");

    let stopped = f.manager.add_file(srv.url("slow.bin"), "slow.bin".into()).unwrap();
    wait_for(&f, &stopped, |t| t.status == Status::Downloading).await;
    f.manager.pause(&stopped);
    wait_for(&f, &stopped, |t| t.status == Status::Paused).await;
    let paused = f.manager.find_duplicates(&srv.url("slow.bin"), None, None, None);
    assert_eq!(paused[0].status, Some(Status::Paused), "so the app can offer to continue it instead");
    f.manager.cancel(&stopped);
    wait_for(&f, &stopped, |t| t.status == Status::Cancelled).await;
    assert!(f.manager.find_duplicates(&srv.url("slow.bin"), None, None, None).is_empty());
}
