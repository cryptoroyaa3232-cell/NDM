use nova_android::bridge::{Bridge, Notifier};
use nova_download_core::DownloaderConfig;
use nova_testkit::DirServer;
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

fn wait_result(m: &Mock, id: &str) -> (bool, serde_json::Value) {
    let t0 = Instant::now();
    loop {
        if let Some((_, ok, j)) = m.results.lock().unwrap().iter().find(|r| r.0 == id) {
            return (*ok, serde_json::from_str(j).unwrap());
        }
        assert!(t0.elapsed() < Duration::from_secs(20), "no answer for {id}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn the_webview_can_add_a_download_from_a_plain_thread_and_gets_events() {
    let src = tempfile::tempdir().unwrap();
    let data: Vec<u8> = (0..400_000).map(|i| (i % 251) as u8).collect();
    std::fs::write(src.path().join("f.bin"), &data).unwrap();
    let srv = DirServer::start_slow(src.path().to_path_buf(), 0);
    let work = tempfile::tempdir().unwrap();
    let dl = work.path().join("dl");
    let mock = Arc::new(Mock::default());
    let bridge = Bridge::start_with(
        work.path().join("data"),
        dl.clone(),
        mock.clone(),
        DownloaderConfig { allow_private_hosts: true, ..Default::default() },
    )
    .expect("backend starts");

    // The JVM calls in from its own threads, which are not inside the runtime.
    bridge.invoke("1".into(), "add_file".into(), &format!(r#"{{"url":"{}","name":"f.bin"}}"#, srv.url("f.bin")));
    let (ok, id) = wait_result(&mock, "1");
    assert!(ok, "{id}");

    let t0 = Instant::now();
    loop {
        let done = mock.events.lock().unwrap().iter().any(|(n, j)| n == "task-updated" && j.contains("\"done\""));
        if done {
            break;
        }
        assert!(t0.elapsed() < Duration::from_secs(20), "never finished: {:?}", mock.events.lock().unwrap().last());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        std::fs::read(dl.join("other").join("f.bin")).or_else(|_| std::fs::read(dl.join("f.bin"))).unwrap(),
        data
    );

    bridge.invoke("2".into(), "no_such_command".into(), "");
    let (ok, err) = wait_result(&mock, "2");
    assert!(!ok);
    assert_eq!(err["code"], "unsupported");

    bridge.invoke("3".into(), "get_settings".into(), "");
    let (ok, s) = wait_result(&mock, "3");
    assert!(ok);
    assert!(s["effective_download_dir"].as_str().unwrap().ends_with("dl"));
}

/// Nova AI through the phone bridge: local checks need no key, and without a key nothing is sent.
#[test]
fn ai_commands_reach_the_core_and_never_need_a_key_for_local_checks() {
    let work = tempfile::tempdir().unwrap();
    let mock = Arc::new(Mock::default());
    let bridge =
        Bridge::start_with(work.path().join("data"), work.path().join("dl"), mock.clone(), DownloaderConfig::default())
            .expect("backend starts");

    bridge.invoke("11".into(), "ai_link_signals".into(), r#"{"url":"https://10.0.0.5/invoice.pdf.exe"}"#);
    let (ok, v) = wait_result(&mock, "11");
    assert!(ok && v["ok"] == true, "{v}");
    let codes: Vec<&str> = v["data"].as_array().unwrap().iter().filter_map(|s| s["code"].as_str()).collect();
    assert!(codes.contains(&"ip_host") && codes.contains(&"double_extension"), "{codes:?}");

    bridge.invoke("12".into(), "ai_verify".into(), "{}");
    let (ok, v) = wait_result(&mock, "12");
    assert!(ok, "a missing key is an answer, not a crash: {v}");
    assert_eq!(v["data"]["status"], "invalid_key");

    bridge.invoke(
        "13".into(),
        "ai_chat".into(),
        r#"{"api_key":"","model":"m","history":[{"role":"user","text":"hi"}]}"#,
    );
    let (_, v) = wait_result(&mock, "13");
    assert_eq!(v["ok"], false);
    assert_eq!(v["status"], "invalid_key");
}

/// Spec 5.7 at the bridge itself: a call that is not allowed never reaches the engine, and the bridge keeps working.
#[test]
fn the_bridge_refuses_what_the_native_allowlist_does_not_allow() {
    let work = tempfile::tempdir().unwrap();
    let mock = Arc::new(Mock::default());
    let bridge =
        Bridge::start_with(work.path().join("data"), work.path().join("dl"), mock.clone(), DownloaderConfig::default())
            .expect("backend starts");
    let refused = |id: &str, cmd: &str, args: &str| -> String {
        bridge.invoke(id.into(), cmd.into(), args);
        let (ok, e) = wait_result(&mock, id);
        assert!(!ok, "{cmd} {args:.60} should have been refused");
        e["code"].as_str().unwrap().to_string()
    };

    assert_eq!(refused("21", "no_such_command", "{}"), "unsupported");
    // Called straight on the native side (no Kotlin, no JavaScript in front): the same answer.
    assert_eq!(refused("22", "proxy_credentials_restore", r#"{"username":"u","password":"p"}"#), "forbidden");
    assert_eq!(refused("23", "pause_task", "{"), "bad_json");
    assert_eq!(refused("24", "list_tasks", "[1]"), "bad_arguments");
    assert_eq!(refused("not-a-number", "list_tasks", ""), "bad_call");
    assert_eq!(refused("k:list_tasks:x", "list_tasks", ""), "bad_call");
    // A folder or a path chosen by the page.
    assert_eq!(
        refused("25", "add_file", r#"{"url":"https://e.com/a","name":"a","dir":"/data/data"}"#),
        "bad_arguments"
    );
    assert_eq!(refused("26", "add_file", r#"{"url":"https://e.com/a","name":"../../x"}"#), "bad_arguments");
    assert_eq!(
        refused("27", "save_settings", r#"{"settings":{"download_dir":"/data/data/app.nova.android"}}"#),
        "bad_arguments"
    );
    assert_eq!(
        refused("28", "save_settings", r#"{"settings":{"after_download_command":"sh -c id"}}"#),
        "bad_arguments"
    );
    // A very large argument is refused without harm.
    let huge = format!(r#"{{"id":"{}"}}"#, "a".repeat(2 * 1024 * 1024));
    assert_eq!(refused("29", "pause_task", &huge), "args_too_large");
    let deep = format!("{}1{}", "[".repeat(200_000), "]".repeat(200_000));
    assert_eq!(refused("30", "ai_chat", &deep), "args_too_large");

    // Nothing was added or changed, and the bridge still answers.
    bridge.invoke("31".into(), "list_tasks".into(), "");
    let (ok, tasks) = wait_result(&mock, "31");
    assert!(ok && tasks.as_array().unwrap().is_empty(), "{tasks}");
    bridge.invoke("32".into(), "get_settings".into(), "");
    let (ok, s) = wait_result(&mock, "32");
    assert!(ok && s["download_dir"].is_null(), "{s}");

    // Kotlin's own call is allowed.
    bridge.invoke(
        "k:proxy_credentials_restore:1".into(),
        "proxy_credentials_restore".into(),
        r#"{"username":"u","password":"p"}"#,
    );
    let (ok, _) = wait_result(&mock, "k:proxy_credentials_restore:1");
    assert!(ok);
}

/// What the settings screen really does: it reads the settings, changes one and sends all of them back.
/// Untouched engine defaults (`chunk_kb = 0`, "automatic") must be accepted, or nothing on the phone can be saved.
#[test]
fn the_page_can_save_the_settings_it_was_given() {
    let work = tempfile::tempdir().unwrap();
    let mock = Arc::new(Mock::default());
    let bridge =
        Bridge::start_with(work.path().join("data"), work.path().join("dl"), mock.clone(), DownloaderConfig::default())
            .expect("backend starts");

    bridge.invoke("1".into(), "get_settings".into(), "");
    let (_, mut s) = wait_result(&mock, "1");
    let map = s.as_object_mut().unwrap();
    map.remove("effective_download_dir");
    map.insert("download_dir".into(), serde_json::Value::Null);
    map.insert("category_dirs".into(), serde_json::json!({}));
    map.insert("connections".into(), serde_json::json!(32));
    map.insert("max_concurrent".into(), serde_json::json!(5));
    map.insert("ui".into(), serde_json::json!({ "android_schedules": [] }));

    bridge.invoke("2".into(), "save_settings".into(), &serde_json::json!({ "settings": s }).to_string());
    let (ok, saved) = wait_result(&mock, "2");
    assert!(ok, "{saved}");
    assert_eq!((saved["connections"].as_u64(), saved["max_concurrent"].as_u64()), (Some(32), Some(5)));
    assert_eq!(saved["chunk_kb"].as_u64(), Some(0));
}
