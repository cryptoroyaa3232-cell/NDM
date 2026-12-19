use nova_android::{Core, Request, Task};
use nova_testkit::DirServer;
use std::sync::Arc;

fn json(s: &str) -> serde_json::Value {
    serde_json::from_str(s).unwrap()
}

#[test]
fn probe_then_download_reports_progress_and_writes_the_verified_file() {
    let src = tempfile::tempdir().unwrap();
    let body: Vec<u8> = (0..1_500_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(src.path().join("movie.bin"), &body).unwrap();
    let server = DirServer::start(src.path().to_path_buf());
    let core = Core::new(true).unwrap();
    let url = server.url("movie.bin");

    let p = json(&core.probe(&Request { url: &url, ..Default::default() }));
    assert_eq!(p["ok"], true, "{p}");
    assert_eq!(p["name"], "movie.bin");
    assert_eq!(p["size"], 1_500_000);
    assert_eq!(p["resumable"], true);

    let out = tempfile::tempdir().unwrap();
    let dest = out.path().join("movie.bin");
    let task = Arc::new(Task::new());
    let r =
        json(&core.download(
            &task,
            &Request { url: &url, dest: dest.to_str().unwrap(), connections: 4, ..Default::default() },
        ));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(std::fs::read(&dest).unwrap(), body);
    assert_eq!(task.progress(), (1_500_000, 1_500_000));
}

#[test]
fn errors_come_back_as_codes_the_app_can_show() {
    let core = Core::new(false).unwrap();
    // Loopback is refused unless explicitly allowed.
    let r = json(&core.probe(&Request { url: "http://127.0.0.1:9/x", ..Default::default() }));
    assert_eq!((r["ok"].clone(), r["code"].clone()), (false.into(), "blocked".into()), "{r}");
    let r = json(&core.probe(&Request { url: "not a url", ..Default::default() }));
    assert_eq!(r["ok"], false);
}

#[test]
fn a_cancelled_download_says_so_and_leaves_no_final_file() {
    let src = tempfile::tempdir().unwrap();
    std::fs::write(src.path().join("a.bin"), vec![1u8; 400_000]).unwrap();
    let server = DirServer::start(src.path().to_path_buf());
    let core = Core::new(true).unwrap();
    let out = tempfile::tempdir().unwrap();
    let dest = out.path().join("a.bin");
    let task = Arc::new(Task::new());
    task.cancel();
    let r = json(&core.download(
        &task,
        &Request { url: &server.url("a.bin"), dest: dest.to_str().unwrap(), connections: 2, ..Default::default() },
    ));
    assert_eq!((r["ok"].clone(), r["code"].clone()), (false.into(), "cancelled".into()), "{r}");
    assert!(!dest.exists());
}

#[test]
fn a_destination_in_a_missing_folder_is_an_io_error_not_a_crash() {
    let src = tempfile::tempdir().unwrap();
    std::fs::write(src.path().join("a.bin"), vec![1u8; 1000]).unwrap();
    let server = DirServer::start(src.path().to_path_buf());
    let core = Core::new(true).unwrap();
    let task = Arc::new(Task::new());
    let r = json(&core.download(
        &task,
        &Request {
            url: &server.url("a.bin"),
            dest: "/definitely/not/here/a.bin",
            connections: 1,
            ..Default::default()
        },
    ));
    assert_eq!(r["ok"], false, "{r}");
}
