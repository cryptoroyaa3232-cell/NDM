//! Android media downloads end to end, through the bridge exactly as the phone's UI drives it: analyze a link,
//! pick one of the offered options, `add_media`, follow the events, and check the finished file.
//! Real FFmpeg and a local server with real HLS and DASH streams; no internet.

use nova_android::bridge::{Bridge, Notifier, android_tools};
use nova_app_core::tools::ToolPaths;
use nova_download_core::DownloaderConfig;
use nova_testkit::{DirServer, ffmpeg_in, have_ffmpeg, make_fixtures};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Mock {
    results: Mutex<Vec<(String, bool, String)>>,
    events: Mutex<Vec<(String, String)>>,
}

impl Notifier for Mock {
    fn result(&self, call_id: &str, ok: bool, json: &str) {
        self.results.lock().unwrap().push((call_id.into(), ok, json.into()));
    }
    fn event(&self, name: &str, json: &str) {
        self.events.lock().unwrap().push((name.into(), json.into()));
    }
}

struct Phone {
    bridge: Bridge,
    mock: Arc<Mock>,
    next: AtomicU32,
    downloads: PathBuf,
    _work: tempfile::TempDir,
}

impl Phone {
    fn new(tools: Option<ToolPaths>) -> Self {
        let work = tempfile::tempdir().unwrap();
        let downloads = work.path().join("dl");
        let mock = Arc::new(Mock::default());
        // Local test servers need private addresses; the app itself never allows them.
        let config = DownloaderConfig { allow_private_hosts: true, ..Default::default() };
        let bridge = Bridge::start_with_tools(
            work.path().join("data"),
            downloads.clone(),
            mock.clone(),
            config,
            tools.unwrap_or_else(|| android_tools(None)),
        )
        .expect("backend starts");
        Self { bridge, mock, next: AtomicU32::new(1), downloads, _work: work }
    }

    /// One page call: `Ok(data)` or `Err(error object)`.
    fn call(&self, cmd: &str, args: Value) -> Result<Value, Value> {
        let id = self.next.fetch_add(1, Ordering::SeqCst).to_string();
        self.bridge.invoke(id.clone(), cmd.into(), &args.to_string());
        let t0 = Instant::now();
        loop {
            if let Some((_, ok, j)) = self.mock.results.lock().unwrap().iter().find(|r| r.0 == id) {
                let v: Value = serde_json::from_str(j).unwrap();
                return if *ok { Ok(v) } else { Err(v) };
            }
            assert!(t0.elapsed() < Duration::from_secs(60), "no answer to {cmd}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The latest state of a task, from the events the UI receives.
    fn task(&self, id: &str) -> Option<Value> {
        self.mock
            .events
            .lock()
            .unwrap()
            .iter()
            .rev()
            .filter(|(n, _)| n == "task-updated")
            .filter_map(|(_, j)| serde_json::from_str::<Value>(j).ok())
            .find(|t| t["id"] == id)
    }

    fn wait_status(&self, id: &str, wanted: &[&str]) -> Value {
        let t0 = Instant::now();
        loop {
            if let Some(t) = self.task(id)
                && wanted.contains(&t["status"].as_str().unwrap_or(""))
            {
                return t;
            }
            assert!(t0.elapsed() < Duration::from_secs(90), "task {id} never became {wanted:?}: {:?}", self.task(id));
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// What the UI does with a link: analyze, take the first option, add it.
    fn choose_first_option(&self, url: &str) -> (Value, Value) {
        let a = self.call("analyze_link", json!({ "url": url })).unwrap();
        assert_eq!(a["kind"], "media", "{a}");
        let item = &a["info"]["items"][0];
        let option = item["options"][0].clone();
        let args = json!({ "items": [{ "source_url": url, "title": "clip", "plan": option["plan"] }] });
        (a, args)
    }
}

/// HLS and DASH versions of a 3-second clip with sound, served from one folder.
fn streams(delay_ms: u64) -> (tempfile::TempDir, DirServer) {
    let src = tempfile::tempdir().unwrap();
    let d: &Path = src.path();
    make_fixtures(d);
    ffmpeg_in(
        d,
        &["-i", "muxed.mp4", "-c", "copy", "-f", "hls", "-hls_time", "1", "-hls_playlist_type", "vod", "index.m3u8"],
    );
    ffmpeg_in(
        d,
        &[
            "-i",
            "muxed.mp4",
            "-map",
            "0:v",
            "-map",
            "0:a",
            "-c",
            "copy",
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
    let server = DirServer::start_slow(d.to_path_buf(), delay_ms);
    (src, server)
}

fn published(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut found = Vec::new();
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            found.extend(published(&p));
        } else if p.extension().is_some_and(|x| x == "mp4" || x == "m4a") {
            found.push(p);
        }
    }
    found
}

#[test]
fn hls_and_dash_links_download_through_the_bridge_into_checked_files() {
    if !have_ffmpeg() {
        eprintln!("skipped: ffmpeg not installed");
        return;
    }
    let (_src, server) = streams(0);
    let phone = Phone::new(None);

    let st = phone.call("tools_status", Value::Null).unwrap();
    assert_eq!(st["ffmpeg_found"], true, "{st}");
    assert_eq!(st["ytdlp_found"], false, "a phone has no yt-dlp");
    let adapters = st["adapters"].as_array().unwrap();
    assert!(adapters.iter().any(|a| a["id"] == "generic-ytdlp" && a["usable"] == false), "{st}");

    for (n, manifest) in ["index.m3u8", "manifest.mpd"].iter().enumerate() {
        let url = server.url(manifest);
        let (analysis, args) = phone.choose_first_option(&url);
        // The quality list is what the source says, with a label to show.
        let opt = &analysis["info"]["items"][0]["options"][0];
        assert!(opt["label"].as_str().is_some_and(|l| !l.is_empty()), "{opt}");

        let ids = phone.call("add_media", args).unwrap();
        let id = ids[0].as_str().unwrap().to_string();
        let done = phone.wait_status(&id, &["done", "failed"]);
        assert_eq!(done["status"], "done", "{manifest}: {done}");
        assert_eq!(done["job"]["type"], "media");
        let file = PathBuf::from(done["dest"].as_str().unwrap());
        assert!(file.is_file() && file.metadata().unwrap().len() > 1000, "{manifest}: {file:?}");
        assert!(published(&phone.downloads).len() > n, "{manifest}: the file is in the downloads folder");
        // It really is video with sound.
        let out = std::process::Command::new("ffprobe")
            .args(["-v", "error", "-show_entries", "stream=codec_type", "-of", "csv=p=0"])
            .arg(&file)
            .output()
            .unwrap();
        let kinds = String::from_utf8_lossy(&out.stdout);
        assert!(kinds.contains("video") && kinds.contains("audio"), "{manifest}: {kinds}");
    }
}

#[test]
fn a_plan_the_app_did_not_offer_is_refused() {
    if !have_ffmpeg() {
        eprintln!("skipped: ffmpeg not installed");
        return;
    }
    let (_src, server) = streams(0);
    let phone = Phone::new(None);
    let url = server.url("index.m3u8");
    let (_, mut args) = phone.choose_first_option(&url);

    // Same shape, different address: the page writing its own plan.
    args["items"][0]["plan"]["streams"][0]["source"] = json!({ "Progressive": { "url": server.url("muxed.mp4") } });
    let e = phone.call("add_media", args.clone()).unwrap_err();
    assert_eq!(e["code"], "plan_not_issued", "{e}");
    // And a plan offered to a different session of the app is not accepted either.
    let (_, fresh) = phone.choose_first_option(&url);
    let other = Phone::new(None);
    assert_eq!(other.call("add_media", fresh).unwrap_err()["code"], "plan_not_issued");
    assert!(phone.call("list_tasks", Value::Null).unwrap().as_array().unwrap().is_empty());
}

#[test]
fn a_media_download_can_be_paused_resumed_and_cancelled() {
    if !have_ffmpeg() {
        eprintln!("skipped: ffmpeg not installed");
        return;
    }
    // Every response is delayed, so there is time to act on a running download.
    let (_src, server) = streams(250);
    let phone = Phone::new(None);
    let url = server.url("index.m3u8");

    let (_, args) = phone.choose_first_option(&url);
    let id = phone.call("add_media", args).unwrap()[0].as_str().unwrap().to_string();
    phone.wait_status(&id, &["downloading"]);
    phone.call("pause_task", json!({ "id": id })).unwrap();
    phone.wait_status(&id, &["paused"]);
    assert!(published(&phone.downloads).is_empty(), "nothing is published while paused");
    phone.call("resume_task", json!({ "id": id })).unwrap();
    let done = phone.wait_status(&id, &["done", "failed"]);
    assert_eq!(done["status"], "done", "{done}");

    let (_, args) = phone.choose_first_option(&url);
    let second = phone.call("add_media", args).unwrap()[0].as_str().unwrap().to_string();
    phone.wait_status(&second, &["downloading"]);
    phone.call("cancel_task", json!({ "id": second })).unwrap();
    phone.wait_status(&second, &["cancelled"]);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(published(&phone.downloads).len(), 1, "a cancelled download publishes nothing");
}

#[test]
fn without_ffmpeg_the_phone_says_so_and_never_publishes_an_unchecked_file() {
    if !have_ffmpeg() {
        eprintln!("skipped: ffmpeg not installed");
        return;
    }
    let (_src, server) = streams(0);
    let missing = ToolPaths {
        ffmpeg: "/nonexistent/ffmpeg".into(),
        ffprobe: "/nonexistent/ffprobe".into(),
        ytdlp: None,
        deno: None,
    };
    let phone = Phone::new(Some(missing));

    let st = phone.call("tools_status", Value::Null).unwrap();
    assert_eq!(st["ffmpeg_found"], false, "{st}");
    assert!(st["adapters"].as_array().unwrap().iter().all(|a| a["usable"] == false), "{st}");

    // A direct file is still offered as a plain download, as before.
    let a = phone.call("analyze_link", json!({ "url": server.url("muxed.mp4") })).unwrap();
    assert_eq!(a["kind"], "file", "{a}");

    // A stream can be listed, but cannot be delivered: the task fails with a tool error and leaves nothing behind.
    let (_, args) = phone.choose_first_option(&server.url("index.m3u8"));
    let id = phone.call("add_media", args).unwrap()[0].as_str().unwrap().to_string();
    let t = phone.wait_status(&id, &["done", "failed"]);
    assert_eq!(t["status"], "failed", "{t}");
    assert_eq!(t["error"]["code"], "tool_error", "{t}");
    assert!(published(&phone.downloads).is_empty());
}

#[test]
fn the_ffmpeg_shipped_in_the_apk_is_used_when_present() {
    let d = tempfile::tempdir().unwrap();
    let none = android_tools(Some(d.path()));
    assert_eq!((none.ffmpeg.to_str(), none.ffprobe.to_str()), (Some("ffmpeg"), Some("ffprobe")));
    std::fs::write(d.path().join("libffmpeg.so"), b"x").unwrap();
    std::fs::write(d.path().join("libffprobe.so"), b"x").unwrap();
    let found = android_tools(Some(d.path()));
    assert_eq!(found.ffmpeg, d.path().join("libffmpeg.so"));
    assert_eq!(found.ffprobe, d.path().join("libffprobe.so"));
    assert!(found.ytdlp.is_none() && found.deno.is_none());
}
