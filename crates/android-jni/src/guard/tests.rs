use super::*;
use serde_json::json;

fn ok(id: &str, cmd: &str, args: Value) {
    if let Err(e) = check(id, cmd, &args.to_string(), &Features::default()) {
        panic!("{cmd} {args} should pass, got {e:?}");
    }
}

fn refused(id: &str, cmd: &str, args: &str) -> String {
    match check(id, cmd, args, &Features::default()) {
        Ok(_) => panic!("{cmd} {args:.80} should be refused"),
        Err(e) => e.code,
    }
}

fn big(n: usize) -> String {
    "a".repeat(n)
}

#[test]
fn every_page_command_accepts_its_normal_arguments() {
    ok("1", "list_tasks", Value::Null);
    ok("1", "list_tasks", json!({}));
    ok("2", "add_file", json!({ "url": "https://example.com/a.zip", "name": "a.zip" }));
    ok("2", "add_file", json!({ "url": "http://example.com/a?b=c&d=e", "name": "a b.zip", "dir": null }));
    for c in ["pause_task", "resume_task", "cancel_task"] {
        ok("3", c, json!({ "id": "19e5a3f00001" }));
    }
    ok("4", "remove_task", json!({ "id": "abc-1_2", "delete_file": true }));
    ok("4", "remove_task", json!({ "id": "abc" }));
    ok("5", "resume_interrupted", Value::Null);
    ok("5", "get_settings", Value::Null);
    ok("5", "clear_proxy_credentials", Value::Null);
    ok("5", "cancel_analyze", Value::Null);
    ok("6", "analyze_link", json!({ "url": "https://example.com/v" }));
    ok("6", "find_duplicates", json!({ "url": "https://example.com/a.zip" }));
    ok(
        "6",
        "find_duplicates",
        json!({ "url": "https://example.com/a.zip", "name": "a.zip", "size": 5_368_709_120u64 }),
    );
    ok(
        "7",
        "grab_start",
        json!({ "options": { "start_url": "https://example.com", "max_depth": 2, "extensions": ["jpg", "png"] } }),
    );
    for c in ["grab_status", "grab_files", "grab_cancel", "grab_forget"] {
        ok("8", c, json!({ "id": "g1" }));
    }
    ok("9", "grab_queue", json!({ "id": "g1", "indexes": [0, 1, 2], "subfolder": true }));
    ok("10", "ai_verify", json!({ "api_key": "k".repeat(30), "request_id": "r1" }));
    ok("10", "ai_chat", json!({ "model": "m", "history": [{ "role": "user", "text": "hi" }], "context": { "a": 1 } }));
    ok("10", "ai_link_signals", json!({ "url": "https://10.0.0.5/x.exe" }));
    ok("10", "ai_cancel", json!({ "request_id": "r1" }));
    assert_eq!("bad_arguments", refused("10", "ai_cancel", "{}"));
}

#[test]
fn the_settings_the_page_gets_back_are_accepted() {
    // What `get_settings` returns, sent back whole by the UI.
    let s = json!({ "settings": {
        "language": "fa", "theme": "dark", "download_dir": null, "connections": 8, "max_concurrent": 3,
        "deep_check": true, "allow_reencode": false, "cookies_file": null, "speed_limit_kbps": 0,
        "auto_install_tools": false, "ui": { "x": [1, 2] }, "max_retries": 5, "user_agent": "", "proxy": "http://127.0.0.1:8080",
        "category_dirs": {}, "close_to_tray": true, "mark_of_web": true, "connect_timeout_secs": 15, "read_timeout_secs": 30,
        "chunk_kb": 256, "dynamic_split": true, "browser": {}, "after_download_command": "", "global_hotkeys": {},
        "effective_download_dir": "/data/x", "proxy_credentials": "saved"
    }});
    ok("1", "save_settings", s);
    // A proxy address typed with its password is allowed: the core moves the password out of it.
    ok("1", "save_settings", json!({ "settings": { "proxy": "http://u:p@host:8080" } }));
}

#[test]
fn the_phone_refuses_settings_that_name_a_path_or_a_command() {
    for bad in [
        json!({ "download_dir": "/data/data/app.nova.android/files" }),
        json!({ "cookies_file": "/data/data/app.nova.android/shared_prefs/x.xml" }),
        json!({ "category_dirs": { "video": "/sdcard" } }),
        json!({ "after_download_command": "sh -c id" }),
        json!({ "proxy": big(5000) }),
        json!({ "connections": 9999 }),
        json!({ "connections": "8" }),
        json!({ "deep_check": "yes" }),
        json!({ "surprise": 1 }),
    ] {
        assert_eq!(refused("1", "save_settings", &json!({ "settings": bad }).to_string()), "bad_arguments", "{bad}");
    }
    assert_eq!(refused("1", "save_settings", r#"{"settings":{},"extra":1}"#), "bad_arguments");
    assert_eq!(refused("1", "save_settings", r#"{"nope":{}}"#), "bad_arguments");
    assert_eq!(refused("1", "save_settings", "[]"), "bad_arguments");
}

#[test]
fn a_command_that_does_not_exist_is_refused_before_anything_else() {
    for cmd in [
        "no_such_command",
        "add_torrent",
        "get_autostart",
        "get_autostart",
        "proxy_credentials_restore2",
        "",
        "ADD_FILE",
        "add-file",
        "../x",
    ] {
        assert_eq!(refused("1", cmd, "{}"), "unsupported", "{cmd:?}");
    }
    assert_eq!(refused("1", &"a".repeat(500), "{}"), "unsupported");
}

#[test]
fn the_page_cannot_call_kotlin_only_commands_or_pretend_to_be_kotlin() {
    let args = r#"{"username":"u","password":"p"}"#;
    assert_eq!(refused("1", "proxy_credentials_restore", args), "forbidden");
    // Kotlin may.
    assert!(check("k:proxy_credentials_restore:7", "proxy_credentials_restore", args, &Features::default()).is_ok());
    // A page id that is not a plain number is not a page id, and not every `k:` id is a Kotlin id.
    for id in [
        "",
        "a1",
        "-1",
        "1 ",
        "1.5",
        "k:",
        "k::1",
        "k:x",
        "k:x:",
        "k:X:1",
        "k:x:1:2",
        "k:x:y",
        "kk:x:1",
        &"1".repeat(17),
        "١٢٣",
    ] {
        assert_eq!(refused(id, "list_tasks", ""), "bad_call", "{id:?}");
    }
}

#[test]
fn invalid_json_is_refused_and_not_turned_into_empty_arguments() {
    for j in ["{", "}", "[1,", "not json", "{'a':1}", "{\"id\":", "\u{0}", "nul"] {
        assert_eq!(refused("1", "pause_task", j), "bad_json", "{j:?}");
    }
    // An empty string means "no arguments" for commands that take none, and is "missing id" for others.
    assert!(check("1", "list_tasks", "", &Features::default()).is_ok());
    assert_eq!(refused("1", "pause_task", ""), "bad_arguments");
    assert_eq!(refused("1", "pause_task", "null"), "bad_arguments");
}

#[test]
fn ids_urls_and_names_must_be_what_they_claim_to_be() {
    for id in ["", "../x", "a/b", "a b", "a\u{0}b", &"a".repeat(65), "id;rm", "\u{1F600}"] {
        assert_eq!(refused("1", "pause_task", &json!({ "id": id }).to_string()), "bad_arguments", "{id:?}");
    }
    for u in [
        "ftp://x/y",
        "file:///etc/passwd",
        "javascript:alert(1)",
        "content://media/x",
        "data:text/plain,hi",
        "//x/y",
        "",
        "https://a\u{0}b",
        "https://a\nb",
        &format!("https://example.com/{}", big(9000)),
    ] {
        assert_eq!(
            refused("1", "analyze_link", &json!({ "url": u }).to_string()),
            "bad_arguments",
            "{:?}",
            u.chars().take(30).collect::<String>()
        );
    }
    for n in ["", ".", "..", "a/b", "a\\b", "../../etc/passwd", "a\u{0}b", "a\nb", &big(256)] {
        assert_eq!(
            refused("1", "add_file", &json!({ "url": "https://e.com/a", "name": n }).to_string()),
            "bad_arguments",
            "{:?}",
            n.chars().take(30).collect::<String>()
        );
    }
    // 255 characters is allowed; so is an ordinary Persian name.
    ok("1", "add_file", json!({ "url": "https://e.com/a", "name": big(255) }));
    ok("1", "add_file", json!({ "url": "https://e.com/a", "name": "فیلم نمونه ۱.mp4" }));
}

#[test]
fn a_download_folder_chosen_by_the_page_is_refused() {
    for d in ["/data/data/app.nova.android/files", "../..", "C:\\x", "x"] {
        assert_eq!(
            refused("1", "add_file", &json!({ "url": "https://e.com/a", "name": "a", "dir": d }).to_string()),
            "bad_arguments",
            "{d}"
        );
    }
}

#[test]
fn very_large_deep_or_busy_arguments_are_refused_without_crashing() {
    // Too many bytes: refused before parsing.
    let huge = format!(r#"{{"id":"{}"}}"#, big(MAX_ARGS_BYTES + 10));
    assert_eq!(refused("1", "pause_task", &huge), "args_too_large");
    assert_eq!(refused("1", "ai_chat", &format!(r#"{{"history":"{}"}}"#, big(MAX_ARGS_BYTES))), "args_too_large");
    // Too deep: nesting far beyond the limit, and beyond what a naive parser survives.
    let deep = format!("{}1{}", "[".repeat(100_000), "]".repeat(100_000));
    assert!(matches!(refused("1", "ai_chat", &deep).as_str(), "bad_json" | "args_too_large"));
    let nested = (0..MAX_DEPTH + 2).fold(json!(1), |acc, _| json!({ "a": acc }));
    assert_eq!(refused("1", "ai_chat", &nested.to_string()), "bad_arguments");
    let ok_depth = (0..MAX_DEPTH - 2).fold(json!(1), |acc, _| json!({ "a": acc }));
    ok("1", "ai_chat", ok_depth);
    // Too many values inside the byte limit.
    let many = format!("[{}]", vec!["0"; MAX_NODES + 5].join(","));
    assert!(many.len() < MAX_ARGS_BYTES);
    assert_eq!(refused("1", "ai_chat", &format!(r#"{{"history":{many}}}"#)), "args_too_large");
    // Long lists and strings in typed fields.
    assert_eq!(
        refused("1", "grab_queue", &json!({ "id": "g", "indexes": vec![0; 10_001] }).to_string()),
        "bad_arguments"
    );
    assert_eq!(refused("1", "ai_verify", &json!({ "api_key": big(600) }).to_string()), "bad_arguments");
    assert_eq!(
        refused(
            "1",
            "grab_start",
            &json!({ "options": { "start_url": "https://e.com", "extensions": vec!["x"; 101] } }).to_string()
        ),
        "bad_arguments"
    );
    assert_eq!(
        refused(
            "1",
            "grab_start",
            &json!({ "options": { "start_url": "https://e.com", "max_depth": 50 } }).to_string()
        ),
        "bad_arguments"
    );
    assert_eq!(
        refused("1", "grab_start", &json!({ "options": { "start_url": "file:///x" } }).to_string()),
        "bad_arguments"
    );
    assert_eq!(
        refused(
            "1",
            "grab_start",
            &json!({ "options": { "start_url": "https://e.com", "headers": [["a"]] } }).to_string()
        ),
        "bad_arguments"
    );
    assert_eq!(
        refused("1", "grab_start", &json!({ "options": { "start_url": "https://e.com", "unknown": 1 } }).to_string()),
        "bad_arguments"
    );
}

fn plan(ext: &str, sources: Vec<Value>, headers: Value) -> Value {
    let streams: Vec<Value> = sources
        .into_iter()
        .map(|s| json!({ "role": "Muxed", "source": s, "headers": headers, "ext": "mp4", "expect_video": true, "expect_audio": true, "est_size": null }))
        .collect();
    json!({ "title": "T", "streams": streams, "output_ext": ext, "expected_duration": 12.5, "mux": { "allow_reencode": false } })
}

fn hls() -> Value {
    json!({ "Hls": { "playlist_url": "https://cdn.example/master.m3u8" } })
}

fn media(plan: Value) -> String {
    json!({ "items": [{ "source_url": "https://e.com/v", "title": "T", "plan": plan }] }).to_string()
}

#[test]
fn add_media_exists_only_with_its_feature_and_then_only_with_its_schema() {
    let good = media(plan("mp4", vec![hls()], json!([])));
    assert_eq!(refused("1", "add_media", &good), "unsupported", "off unless the feature is on");
    let on = Features::product();
    assert!(check("1", "add_media", &good, &on).is_ok(), "the shipped build has it on");
    for src in [
        json!({ "Progressive": { "url": "https://cdn.example/a.mp4" } }),
        json!({ "Segments": { "init": "https://cdn.example/i.mp4", "segments": ["https://cdn.example/1.m4s", "https://cdn.example/2.m4s"] } }),
        json!({ "Segments": { "init": null, "segments": ["http://cdn.example/1.ts"] } }),
    ] {
        assert!(check("1", "add_media", &media(plan("mp4", vec![src], json!([]))), &on).is_ok());
    }
    // Audio and video as separate streams, each with its own headers.
    let two = plan(
        "mp4",
        vec![
            json!({ "Progressive": { "url": "https://cdn.example/v.mp4" } }),
            json!({ "Progressive": { "url": "https://cdn.example/a.m4a" } }),
        ],
        json!([["Referer", "https://e.com/"]]),
    );
    assert!(check("1", "add_media", &media(two), &on).is_ok());

    let mut bad: Vec<String> = vec![
        "{}".into(),
        json!({ "items": [] }).to_string(),
        json!({ "items": [{ "source_url": "ftp://e.com", "title": "T", "plan": plan("mp4", vec![hls()], json!([])) }] }).to_string(),
        json!({ "items": [{ "source_url": "https://e.com", "title": "T", "plan": { "kind": "x" } }] }).to_string(),
        json!({ "items": [{ "source_url": "https://e.com", "title": "T" }] }).to_string(),
        json!({ "items": [{ "source_url": "https://e.com", "title": "T", "plan": plan("mp4", vec![hls()], json!([])), "extra": 1 }] }).to_string(),
        json!({ "items": [{ "source_url": "https://e.com", "title": "T", "plan": plan("mp4", vec![hls()], json!([])) }], "x": 1 }).to_string(),
    ];
    for ext in ["apk", "sh", "exe", "../x", "", "MP4"] {
        bad.push(media(plan(ext, vec![hls()], json!([]))));
    }
    for src in [
        json!({ "File": { "url": "https://e.com/a" } }),
        json!({ "Progressive": { "url": "file:///etc/passwd" } }),
        json!({ "Progressive": { "url": "https://e.com/a", "extra": 1 } }),
        json!({ "Hls": { "playlist_url": "content://x" } }),
        json!({ "Segments": { "init": "ftp://x", "segments": ["https://e.com/1"] } }),
        json!({ "Segments": { "init": null, "segments": [] } }),
        json!({ "Segments": { "init": null, "segments": ["https://e.com/1", "javascript:alert(1)"] } }),
        json!({ "Hls": {}, "Progressive": {} }),
    ] {
        bad.push(media(plan("mp4", vec![src], json!([]))));
    }
    bad.push(media(plan("mp4", vec![hls(), hls(), hls()], json!([]))));
    bad.push(media(plan("mp4", vec![], json!([]))));
    bad.push(media(plan("mp4", vec![hls()], json!([["Bad Name", "x"]]))));
    bad.push(media(plan("mp4", vec![hls()], json!([["X", "a\r\nHost: evil"]]))));
    bad.push(media(plan("mp4", vec![hls()], json!((0..21).map(|_| json!(["A", "b"])).collect::<Vec<_>>()))));
    let mut extra = plan("mp4", vec![hls()], json!([]));
    extra["evil"] = json!(1);
    bad.push(media(extra));
    let mut dur = plan("mp4", vec![hls()], json!([]));
    dur["expected_duration"] = json!(-1);
    bad.push(media(dur));
    for b in bad {
        assert!(check("1", "add_media", &b, &on).is_err(), "{b:.140}");
    }
}

#[test]
fn a_long_stream_fits_but_the_limits_hold() {
    let on = Features::product();
    // A 10-hour DASH stream: about 18,000 segments, beyond the ordinary 256 KiB, accepted for add_media only.
    let segs: Vec<String> = (0..18_000).map(|i| format!("https://cdn.example.com/video/segment-{i}.m4s")).collect();
    let long = media(plan("mp4", vec![json!({ "Segments": { "init": null, "segments": segs } })], json!([])));
    assert!(long.len() > MAX_ARGS_BYTES && long.len() < MAX_MEDIA_ARGS_BYTES, "{}", long.len());
    assert!(check("1", "add_media", &long, &on).is_ok());
    assert_eq!(check("1", "ai_chat", &json!({ "history": long }).to_string(), &on).unwrap_err().code, "args_too_large");
    let too_many: Vec<String> = (0..50_001).map(|i| format!("https://c.e/{i}")).collect();
    let r = check(
        "1",
        "add_media",
        &media(plan("mp4", vec![json!({ "Segments": { "init": null, "segments": too_many } })], json!([]))),
        &on,
    );
    assert!(r.is_err());
    let huge = media(plan("mp4", vec![hls()], json!([])))
        .replace("https://e.com/v", &format!("https://e.com/{}", "a".repeat(MAX_MEDIA_ARGS_BYTES)));
    assert_eq!(check("1", "add_media", &huge, &on).unwrap_err().code, "args_too_large");
}

#[test]
fn argument_free_commands_take_no_arguments() {
    for c in
        ["list_tasks", "get_settings", "resume_interrupted", "clear_proxy_credentials", "cancel_analyze", "ai_cancel"]
    {
        assert_eq!(refused("1", c, r#"{"x":1}"#), "bad_arguments", "{c}");
        assert_eq!(refused("1", c, "[1]"), "bad_arguments", "{c}");
    }
}

#[test]
fn error_answers_never_echo_what_was_sent() {
    let secret = "s3cret-token-value";
    let e = check(
        "1",
        "save_settings",
        &json!({ "settings": { "proxy": format!("http://u:{secret}@h"), "connections": 9999 }}).to_string(),
        &Features::default(),
    )
    .unwrap_err();
    assert!(!format!("{e:?}").contains(secret));
    let e =
        check("1", "pause_task", &json!({ "id": secret.repeat(10) }).to_string(), &Features::default()).unwrap_err();
    assert!(!format!("{e:?}").contains(secret));
    let e = check(
        "1",
        "add_file",
        &json!({ "url": "https://e.com", "name": "a", &format!("k{secret}"): 1 }).to_string(),
        &Features::default(),
    )
    .unwrap_err();
    assert!(!format!("{e:?}").contains(secret), "an unexpected field name is not echoed");
}

// ---- the lists must agree ----

fn root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn quoted_names(text: &str, re: &str) -> std::collections::BTreeSet<String> {
    // `re` has one capture group; no regex crate: scan for the prefix and read up to the closing quote.
    let mut out = std::collections::BTreeSet::new();
    let mut rest = text;
    while let Some(i) = rest.find(re) {
        let after = &rest[i + re.len()..];
        if let Some(j) = after.find('"') {
            out.insert(after[..j].to_string());
        }
        rest = after;
    }
    out
}

#[test]
fn the_javascript_allowlist_is_exactly_the_page_commands() {
    let js = std::fs::read_to_string(root().join("apps/android/ui/android-shim.js")).unwrap();
    let start = js.find("const ALLOWED = new Set([").unwrap();
    let end = js[start..].find("]);").unwrap();
    let block = &js[start..start + end];
    let mut in_js = std::collections::BTreeSet::new();
    for line in block.lines().filter(|l| !l.trim_start().starts_with("//")) {
        for part in line.split('"').skip(1).step_by(2) {
            in_js.insert(part.to_string());
        }
    }
    let native: std::collections::BTreeSet<String> = page_commands().into_iter().map(String::from).collect();
    assert_eq!(in_js, native, "android-shim.js ALLOWED and the native table must list the same commands");
}

#[test]
fn the_settings_table_covers_every_setting_the_core_has() {
    use nova_app_core::settings::Settings;
    let json = serde_json::to_value(Settings::default()).unwrap();
    let mut have: Vec<String> = json.as_object().unwrap().keys().cloned().collect();
    have.extend(["effective_download_dir".to_string(), "proxy_credentials".to_string()]);
    let table: std::collections::BTreeSet<String> = settings_keys().into_iter().map(String::from).collect();
    let have: std::collections::BTreeSet<String> = have.into_iter().collect();
    assert_eq!(
        have, table,
        "a setting added to the core must be added to the guard (and decided: allowed or refused on the phone)"
    );
}

#[test]
fn the_kotlin_allowlist_matches_this_one() {
    let kt =
        std::fs::read_to_string(root().join("apps/android/app/src/main/java/app/nova/android/BridgeGuard.kt")).unwrap();
    let page = quoted_names(&kt, "page(\"");
    let kot = quoted_names(&kt, "kotlin(\"");
    let native_page: std::collections::BTreeSet<String> = page_commands().into_iter().map(String::from).collect();
    let native_kotlin: std::collections::BTreeSet<String> = kotlin_commands().into_iter().map(String::from).collect();
    assert_eq!(page, native_page, "BridgeGuard.kt page commands differ from guard.rs");
    assert_eq!(kot, native_kotlin, "BridgeGuard.kt Kotlin-only commands differ from guard.rs");
}
