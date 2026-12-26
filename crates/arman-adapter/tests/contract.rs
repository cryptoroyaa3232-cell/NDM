//! The adapter's side of the contract, against `fake-arman-core`. `real_core.rs` checks the same contract on the
//! real program.

use nova_arman_adapter::{Arman, ArmanError, ArmanOptions, Link, Phase, ProxyEndpoint};
use nova_download_core::{Downloader, DownloaderConfig, ProxyDnsPolicy};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const FAKE: &str = env!("CARGO_BIN_EXE_fake-arman-core");

fn options(data: &Path) -> ArmanOptions {
    let mut options = ArmanOptions::new(FAKE, data);
    options.core_sha256 = hex::encode(Sha256::digest(std::fs::read(FAKE).unwrap()));
    options.startup_timeout = Duration::from_secs(20);
    options
}

fn mode(data: &Path, words: &str) {
    std::fs::write(data.join("fake-mode"), words).unwrap();
}

fn lines(data: &Path, file: &str) -> Vec<String> {
    std::fs::read_to_string(data.join(file)).unwrap_or_default().lines().map(str::to_owned).collect()
}

fn config(data: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(data.join("config.json")).unwrap()).unwrap()
}

async fn eventually(what: &str, mut ok: impl FnMut() -> bool) {
    for _ in 0..200 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("never happened: {what}");
}

/// A web server that counts who reaches it.
fn web_server(dir: &Path) -> Arc<AtomicUsize> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    std::fs::write(dir.join("fake-upstream"), listener.local_addr().unwrap().to_string()).unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&hits);
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            counter.fetch_add(1, Ordering::SeqCst);
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request);
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
            );
        }
    });
    hits
}

fn downloader(endpoint: ProxyEndpoint, policy: ProxyDnsPolicy) -> Downloader {
    nova_download_core::init_tls();
    let downloader = Downloader::new(DownloaderConfig {
        proxy: Some(endpoint.url().to_owned()),
        proxy_dns: policy,
        connect_timeout: Duration::from_secs(5),
        read_timeout: Duration::from_secs(5),
        ..DownloaderConfig::default()
    })
    .unwrap();
    downloader.set_proxy_auth_provider(Arc::new(endpoint)).unwrap();
    downloader
}

const PAGE: &str = "http://files.example.com/a.html";

#[tokio::test]
async fn start_writes_the_rules_and_leaves_the_proxy_off() {
    let data = tempfile::tempdir().unwrap();
    let mut arman = Arman::start(options(data.path())).await.unwrap();

    let status = arman.status().await.unwrap();
    assert_eq!((status.phase, status.link, status.version.as_str()), (Phase::Off, Link::Down, "1.0.24"));
    let c = config(data.path());
    assert_eq!(c["system_proxy"]["mode"], "clear");
    assert_eq!(c["routing"]["enabled"], false);
    for key in ["/proxy/listen", "/dashboard/listen"] {
        let address: std::net::SocketAddr = c.pointer(key).unwrap().as_str().unwrap().parse().unwrap();
        assert!(address.ip().is_loopback(), "{key} {address}");
        assert!(![10810, 10820].contains(&address.port()), "{key} {address}");
    }
    assert_eq!(c["proxy"]["password"].as_str().unwrap().len(), 64);
    assert!(c["dashboard"]["password_hash"].as_str().unwrap().starts_with('!'), "no password may open the dashboard");
    arman.stop().await.unwrap();
}

#[tokio::test]
async fn every_start_has_new_logins_and_keeps_the_users_choices() {
    let data = tempfile::tempdir().unwrap();
    std::fs::write(
        data.path().join("config.json"),
        json!({ "proxy": { "country": "DE" }, "accounts": { "order": [{ "id": "a", "enabled": true }] } }).to_string(),
    )
    .unwrap();
    Arman::start(options(data.path())).await.unwrap().stop().await.unwrap();
    let stopped = config(data.path());
    assert_eq!(stopped["proxy"]["password"], "", "the run's login does not stay on disk");
    assert_eq!(stopped["dashboard"]["password_hash"], "");
    assert!(!data.path().join("local-api.token").exists());

    let first = Arman::start(options(data.path())).await.unwrap();
    let a = config(data.path());
    first.stop().await.unwrap();
    let second = Arman::start(options(data.path())).await.unwrap();
    let b = config(data.path());
    second.stop().await.unwrap();
    assert_ne!(a["proxy"]["password"], b["proxy"]["password"]);
    assert_ne!(a["proxy"]["username"], b["proxy"]["username"]);
    assert_ne!(a["dashboard"]["password_hash"], b["dashboard"]["password_hash"]);
    assert_eq!(b["proxy"]["country"], "DE");
    assert_eq!(b["accounts"]["order"][0]["id"], "a");
}

#[tokio::test]
async fn downloads_go_through_the_endpoint_and_never_around_it() {
    let data = tempfile::tempdir().unwrap();
    let hits = web_server(data.path());
    let mut arman = Arman::start(options(data.path())).await.unwrap();
    assert!(matches!(arman.endpoint().await, Err(ArmanError::NotReady { .. })), "off means no endpoint");
    arman.power_on().await.unwrap();
    let endpoint = arman.endpoint().await.unwrap();
    assert!(endpoint.url().starts_with("socks5h://127.0.0.1:"));
    let password = endpoint.auth().password.clone();
    assert!(!format!("{endpoint:?}").contains(&password), "Debug output must not show the password");

    let page = downloader(endpoint.clone(), ProxyDnsPolicy::TrustProxy).fetch_page(PAGE, &[], 100).await.unwrap();
    assert_eq!(&page.body[..], b"hello");
    assert_eq!(lines(data.path(), "fake-socks"), ["name files.example.com"], "the name is resolved by the proxy");

    // The default policy cannot verify a proxy that resolves names, so using this endpoint is an explicit choice.
    let refused = downloader(endpoint.clone(), ProxyDnsPolicy::FailClosed).fetch_page(PAGE, &[], 100).await;
    assert!(refused.is_err());

    let after_off = downloader(endpoint, ProxyDnsPolicy::TrustProxy);
    arman.power_off().await.unwrap();
    let before = hits.load(Ordering::SeqCst);
    assert!(after_off.fetch_page(PAGE, &[], 100).await.is_err(), "no proxy, no connection");
    assert_eq!(hits.load(Ordering::SeqCst), before);
    arman.stop().await.unwrap();
}

#[tokio::test]
async fn status_tells_listening_from_connected() {
    let data = tempfile::tempdir().unwrap();
    let mut arman = Arman::start(options(data.path())).await.unwrap();
    arman.power_on().await.unwrap();
    for (words, link) in
        [("", Link::Connected), ("idle", Link::Idle), ("unreachable", Link::Failing("no_network".into()))]
    {
        mode(data.path(), words);
        let status = arman.status().await.unwrap();
        assert_eq!((status.phase, status.link), (Phase::Running, link), "{words}");
    }
    arman.stop().await.unwrap();
}

#[tokio::test]
async fn without_an_account_there_is_no_endpoint() {
    let data = tempfile::tempdir().unwrap();
    mode(data.path(), "no-accounts");
    let mut arman = Arman::start(options(data.path())).await.unwrap();
    arman.power_on().await.unwrap();
    match arman.endpoint().await {
        Err(ArmanError::NotReady { phase, code }) => {
            assert_eq!((phase.as_str(), code.as_deref()), ("waiting", Some("no_accounts")));
        }
        other => panic!("{other:?}"),
    }
    arman.stop().await.unwrap();
}

#[tokio::test]
async fn a_setting_changed_later_turns_the_proxy_off() {
    for (word, rule) in [("set-system-proxy", "system_proxy"), ("routing-on", "direct_routing")] {
        let data = tempfile::tempdir().unwrap();
        let mut arman = Arman::start(options(data.path())).await.unwrap();
        arman.power_on().await.unwrap();
        arman.endpoint().await.unwrap();
        mode(data.path(), word);
        match arman.endpoint().await {
            Err(ArmanError::PolicyViolation(broken)) => assert_eq!(broken, [rule]),
            other => panic!("{word}: {other:?}"),
        }
        assert_eq!(arman.status().await.unwrap().phase, Phase::Off);
        assert!(matches!(arman.power_on().await, Err(ArmanError::PolicyViolation(_))), "and it stays off");
        let calls = lines(data.path(), "fake-calls");
        assert!(calls.iter().any(|c| c.starts_with(r#"POST /api/power {"on":false}"#)));
        assert!(!calls.iter().any(|c| c.contains("/api/system-proxy")));
        arman.stop().await.unwrap();
    }
}

#[tokio::test]
async fn an_api_that_answers_without_the_token_is_refused_and_stopped() {
    let data = tempfile::tempdir().unwrap();
    mode(data.path(), "open-api");
    match Arman::start(options(data.path())).await {
        Err(ArmanError::PolicyViolation(broken)) => assert_eq!(broken, ["api_open"]),
        other => panic!("{:?}", other.err()),
    }
    assert_eq!(lines(data.path(), "fake-exited"), ["0"], "the rejected core has ended");
}

#[tokio::test]
async fn start_failures_are_told_apart() {
    for (word, check) in [
        ("exit-running", (|e| matches!(e, ArmanError::AlreadyRunning)) as fn(&ArmanError) -> bool),
        ("port-taken", |e| matches!(e, ArmanError::PortInUse)),
        ("fail", |e| matches!(e, ArmanError::StartFailed(why) if why == "start_failed boom")),
    ] {
        let data = tempfile::tempdir().unwrap();
        mode(data.path(), word);
        let error = Arman::start(options(data.path())).await.err().unwrap();
        assert!(check(&error), "{word}: {error:?}");
        // Picked ports are retried; nothing else is.
        let expected = if word == "port-taken" { 3 } else { 1 };
        assert_eq!(lines(data.path(), "fake-exited").len(), expected, "{word}");
    }
}

#[tokio::test]
async fn a_core_that_never_gets_ready_is_killed() {
    let data = tempfile::tempdir().unwrap();
    mode(data.path(), "silent");
    let mut options = options(data.path());
    options.startup_timeout = Duration::from_millis(500);
    assert!(matches!(Arman::start(options).await, Err(ArmanError::StartTimeout)));
    let beats = lines(data.path(), "fake-heartbeat").len();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(lines(data.path(), "fake-heartbeat").len(), beats, "the process is gone");
}

#[tokio::test]
async fn a_changed_binary_is_never_run() {
    let data = tempfile::tempdir().unwrap();
    let mut options = options(data.path());
    options.core_sha256 = "0".repeat(64);
    assert!(matches!(Arman::start(options).await, Err(ArmanError::ChecksumMismatch { .. })));
    assert_eq!(std::fs::read_dir(data.path()).unwrap().count(), 0, "nothing was written or started");
    let missing = ArmanOptions::new(PathBuf::from("no-such-core"), data.path());
    assert!(matches!(Arman::start(missing).await, Err(ArmanError::CoreUnreadable { .. })));
}

#[tokio::test]
async fn the_standalone_apps_ports_are_refused() {
    let data = tempfile::tempdir().unwrap();
    for ports in [(10810, 41999), (41999, 10820)] {
        let mut options = options(data.path());
        options.ports = Some(ports);
        assert!(matches!(Arman::start(options).await, Err(ArmanError::ReservedPort)));
    }
}

#[tokio::test]
async fn a_second_start_does_not_disturb_the_running_core() {
    let data = tempfile::tempdir().unwrap();
    let mut first = Arman::start(options(data.path())).await.unwrap();
    let before = config(data.path());
    assert!(matches!(Arman::start(options(data.path())).await, Err(ArmanError::AlreadyRunning)));
    assert_eq!(config(data.path()), before);
    first.status().await.unwrap();
    first.stop().await.unwrap();
}

#[tokio::test]
async fn nothing_is_sent_to_a_core_that_has_ended() {
    let data = tempfile::tempdir().unwrap();
    let mut arman = Arman::start(options(data.path())).await.unwrap();
    let c = config(data.path());
    let token = std::fs::read_to_string(data.path().join("local-api.token")).unwrap();
    // End the core behind the adapter's back.
    let address = c["dashboard"]["listen"].as_str().unwrap();
    let mut stream = std::net::TcpStream::connect(address).unwrap();
    write!(
        stream,
        "POST /api/app/exit HTTP/1.1\r\nHost: {address}\r\nX-Local-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}"
    )
    .unwrap();
    eventually("the core exits", || !lines(data.path(), "fake-exited").is_empty()).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let calls = lines(data.path(), "fake-calls").len();
    assert!(matches!(arman.endpoint().await, Err(ArmanError::CoreExited)));
    assert!(matches!(arman.status().await, Err(ArmanError::CoreExited)));
    assert_eq!(lines(data.path(), "fake-calls").len(), calls);
    arman.stop().await.unwrap();
}

#[tokio::test]
async fn dropping_the_handle_ends_the_core() {
    let data = tempfile::tempdir().unwrap();
    let arman = Arman::start(options(data.path())).await.unwrap();
    assert!(lines(data.path(), "fake-exited").is_empty());
    drop(arman);
    eventually("the core sees its input close", || !lines(data.path(), "fake-exited").is_empty()).await;
}

#[tokio::test]
async fn the_sign_in_link_is_local_and_not_printable() {
    let data = tempfile::tempdir().unwrap();
    let mut arman = Arman::start(options(data.path())).await.unwrap();
    let link = arman.sign_in_url().await.unwrap();
    assert!(link.expose().starts_with("http://127.0.0.1:"));
    assert!(link.expose().ends_with("/app/login/0123abcdef"));
    assert_eq!(format!("{link:?}"), "SignInUrl(<redacted>)");
    arman.stop().await.unwrap();
}
