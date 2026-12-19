use nova_app_core::api::Core;
use nova_app_core::manager::{Env, EventSink, Manager, Task};
use nova_app_core::settings::Settings;
use nova_app_core::tools::{ToolPaths, build_engine};
use nova_download_core::{Downloader, DownloaderConfig};
use nova_testkit::DirServer;
use serde_json::{Value, json};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

struct Quiet;
impl EventSink for Quiet {
    fn updated(&self, _: &Task) {}
    fn removed(&self, _: &str) {}
}

fn core(dir: &std::path::Path) -> Core {
    nova_download_core::init_tls();
    let downloader =
        Arc::new(Downloader::new(DownloaderConfig { allow_private_hosts: true, ..Default::default() }).unwrap());
    let paths = ToolPaths { ffmpeg: "ffmpeg".into(), ffprobe: "ffprobe".into(), ytdlp: None, deno: None };
    let engine = Arc::new(build_engine(Arc::clone(&downloader), &paths));
    let settings = Settings { download_dir: Some(dir.join("dl")), ..Default::default() };
    let env = Env { downloader, engine: Arc::new(RwLock::new(engine)), settings: Arc::new(RwLock::new(settings)) };
    let manager = Manager::new(env.clone(), Arc::new(Quiet), dir.join("tasks.json"), dir.join("dl"));
    Core::new(env, manager, dir.join("settings.json"), dir.join("dl"))
}

#[tokio::test(flavor = "multi_thread")]
async fn the_ui_commands_download_a_file_end_to_end() {
    let src = tempfile::tempdir().unwrap();
    let data: Vec<u8> = (0..700_000).map(|i| (i % 253) as u8).collect();
    std::fs::write(src.path().join("a.bin"), &data).unwrap();
    let srv = DirServer::start_slow(src.path().to_path_buf(), 0);
    let work = tempfile::tempdir().unwrap();
    let c = core(work.path());

    let id: String = serde_json::from_value(
        c.invoke("add_file", json!({ "url": srv.url("a.bin"), "name": "a.bin" })).await.unwrap(),
    )
    .unwrap();
    let t0 = Instant::now();
    loop {
        let list = c.invoke("list_tasks", Value::Null).await.unwrap();
        let t = list.as_array().unwrap().iter().find(|t| t["id"] == id).unwrap().clone();
        if t["status"] == "done" {
            assert_eq!(std::fs::read(t["dest"].as_str().unwrap()).unwrap(), data);
            break;
        }
        assert!(t0.elapsed() < Duration::from_secs(30), "timed out: {t}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    c.invoke("remove_task", json!({ "id": id, "delete_file": false })).await.unwrap();
    assert!(c.invoke("list_tasks", Value::Null).await.unwrap().as_array().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_round_trip_and_bad_calls_are_errors_not_panics() {
    let work = tempfile::tempdir().unwrap();
    let c = core(work.path());
    let v = c.invoke("get_settings", Value::Null).await.unwrap();
    assert!(v["effective_download_dir"].as_str().unwrap().ends_with("dl"));
    let mut s = v.clone();
    s["max_concurrent"] = json!(2);
    s["speed_limit_kbps"] = json!(512);
    let saved = c.invoke("save_settings", json!({ "settings": s })).await.unwrap();
    assert_eq!(saved["max_concurrent"], 2);
    assert_eq!(c.invoke("get_settings", Value::Null).await.unwrap()["speed_limit_kbps"], 512);
    assert!(work.path().join("settings.json").exists());

    assert_eq!(c.invoke("nope", Value::Null).await.unwrap_err().code, "unsupported");
    assert_eq!(c.invoke("add_file", json!({ "url": 5 })).await.unwrap_err().code, "bad_arguments");
    let e = c.invoke("add_file", json!({ "url": "ftp://x/y", "name": "y" })).await.unwrap_err();
    assert!(!e.code.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn password_protected_servers_ask_for_credentials_then_download() {
    let src = tempfile::tempdir().unwrap();
    let data: Vec<u8> = (0..500_000).map(|i| (i % 249) as u8).collect();
    std::fs::write(src.path().join("secret.bin"), &data).unwrap();
    let srv = nova_testkit::DirServer::start_with_auth(src.path().to_path_buf(), "ali", "p@ss w:rd");
    let work = tempfile::tempdir().unwrap();
    let c = core(work.path());

    // No credentials: the UI is told to ask for them.
    let e = c.invoke("analyze_link", json!({ "url": srv.url("secret.bin") })).await.unwrap_err();
    assert_eq!(e.code, "auth_required");

    // With credentials in the link (the UI percent-encodes them) it analyzes and downloads.
    let url = srv.url("secret.bin").replacen("http://", "http://ali:p%40ss%20w%3Ard@", 1);
    let a = c.invoke("analyze_link", json!({ "url": url })).await.unwrap();
    assert_eq!(a["kind"], "file", "{a}");
    let id: String =
        serde_json::from_value(c.invoke("add_file", json!({ "url": url, "name": "secret.bin" })).await.unwrap())
            .unwrap();
    let t0 = Instant::now();
    loop {
        let list = c.invoke("list_tasks", Value::Null).await.unwrap();
        let t = list.as_array().unwrap().iter().find(|t| t["id"] == id).unwrap().clone();
        if t["status"] == "done" {
            assert_eq!(std::fs::read(t["dest"].as_str().unwrap()).unwrap(), data);
            break;
        }
        assert!(t["status"] != "failed", "{t}");
        assert!(t0.elapsed() < Duration::from_secs(30), "timed out: {t}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn grab_a_site_then_queue_its_files_through_the_ui_commands() {
    let site = tempfile::tempdir().unwrap();
    std::fs::write(site.path().join("index.html"), r#"<a href="more.html">m</a><a href="files/a.bin">a</a>"#).unwrap();
    std::fs::write(site.path().join("more.html"), r#"<a href="files/b.bin">b</a><a href="files/a.bin">again</a>"#)
        .unwrap();
    std::fs::create_dir_all(site.path().join("files")).unwrap();
    std::fs::write(site.path().join("files/a.bin"), vec![7u8; 50_000]).unwrap();
    std::fs::write(site.path().join("files/b.bin"), vec![9u8; 60_000]).unwrap();
    let srv = DirServer::start_slow(site.path().to_path_buf(), 0);
    let work = tempfile::tempdir().unwrap();
    let c = core(work.path());

    let id: String = serde_json::from_value(
        c.invoke(
            "grab_start",
            json!({ "options": { "start_url": srv.url("index.html"), "delay_ms": 0, "extensions": ["bin"] } }),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    let t0 = Instant::now();
    let status = loop {
        let st = c.invoke("grab_status", json!({ "id": id })).await.unwrap();
        if st["state"] != "running" {
            break st;
        }
        assert!(t0.elapsed() < Duration::from_secs(20), "the walk finishes");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(status["state"], "done");
    assert_eq!(status["summary"]["files"], 2);
    assert_eq!(status["summary"]["pages_visited"], 2);

    let files = c.invoke("grab_files", json!({ "id": id })).await.unwrap();
    let names: Vec<&str> = files.as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["a.bin", "b.bin"]);

    let ids = c.invoke("grab_queue", json!({ "id": id, "indexes": [1, 0, 99], "subfolder": true })).await.unwrap();
    assert_eq!(ids.as_array().unwrap().len(), 2, "an index that does not exist is ignored");
    let t0 = Instant::now();
    loop {
        let list = c.invoke("list_tasks", Value::Null).await.unwrap();
        let done = list.as_array().unwrap().iter().filter(|t| t["status"] == "done").count();
        if done == 2 {
            break;
        }
        assert!(t0.elapsed() < Duration::from_secs(20), "both downloads finish");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let host_dir = work.path().join("dl").join("127.0.0.1");
    assert_eq!(
        std::fs::read(host_dir.join("a.bin")).unwrap(),
        vec![7u8; 50_000],
        "saved in a folder named after the site"
    );
    assert_eq!(std::fs::read(host_dir.join("b.bin")).unwrap(), vec![9u8; 60_000]);

    c.invoke("grab_forget", json!({ "id": id })).await.unwrap();
    assert_eq!(c.invoke("grab_status", json!({ "id": id })).await.unwrap(), Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn feature_report_and_unsupported_pieces_are_answered_cleanly() {
    let work = tempfile::tempdir().unwrap();
    let c = core(work.path());
    let f = c.invoke("app_features", Value::Null).await.unwrap();
    assert_eq!(f["grabber"], true);
    assert_eq!(f["torrent"], nova_app_core::torrent::AVAILABLE);
    assert_eq!(f["global_hotkeys"], false, "the phone has no global hotkeys");
    assert_eq!(c.invoke("hotkeys_status", Value::Null).await.unwrap()["supported"], false);

    let bad = c.invoke("grab_start", json!({ "options": { "start_url": "ftp://x/" } })).await.unwrap_err();
    assert_eq!(bad.code, "invalid_url");

    let magnet = "magnet:?xt=urn:btih:cab507494d02ebb1178b38f2e9d7be299c86b862&dn=x";
    if !nova_app_core::torrent::AVAILABLE {
        assert_eq!(c.invoke("add_torrent", json!({ "source": magnet })).await.unwrap_err().code, "torrent_unavailable");
        assert_eq!(c.invoke("analyze_link", json!({ "url": magnet })).await.unwrap_err().code, "torrent_unavailable");
    }
}
