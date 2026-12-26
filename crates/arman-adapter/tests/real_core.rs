//! The contract on the real, pinned ArmanVPN core. Ignored by default because it needs the binary:
//!
//! ```text
//! NDM_ARMAN_CORE=/path/to/arman-vpn-core cargo test -p nova-arman-adapter --test real_core -- --ignored
//! ```
//!
//! No Mozilla account is used. The tests give the core a placeholder account and a DNS server that answers nothing,
//! so it opens its real SOCKS listener and reaches no one. What needs a real account (traffic through Mozilla) is
//! not covered here or anywhere else.

use nova_arman_adapter::{Arman, ArmanError, ArmanOptions, CORE_VERSION, Link, Phase};
use nova_download_core::{Downloader, DownloaderConfig, ProxyDnsPolicy};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

const ACCOUNT: &str = "0123456789abcdef01234567";

/// Panics rather than skips: asking for these tests without the binary is a failure.
fn options(data: &Path) -> ArmanOptions {
    let core = std::env::var_os("NDM_ARMAN_CORE").expect("set NDM_ARMAN_CORE to the pinned core binary");
    ArmanOptions::new(core, data)
}

fn offline_with_a_placeholder_account(data: &Path) {
    let account = data.join("accounts").join(ACCOUNT);
    std::fs::create_dir_all(&account).unwrap();
    std::fs::write(
        account.join("account.json"),
        json!({ "id": ACCOUNT, "added_at": "2026-01-01T00:00:00Z", "status": "ready" }).to_string(),
    )
    .unwrap();
    std::fs::write(account.join("credentials.json"), json!({ "access_token": "x", "refresh_token": "x" }).to_string())
        .unwrap();
    std::fs::write(
        data.join("config.json"),
        json!({ "dns": { "servers": ["127.0.0.1:1"], "fallback_to_system": false } }).to_string(),
    )
    .unwrap();
}

fn http() -> reqwest::Client {
    nova_download_core::init_tls();
    reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).build().unwrap()
}

fn config(data: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(data.join("config.json")).unwrap()).unwrap()
}

/// SOCKS5 by hand: `Ok(reply code)` of a CONNECT, or which step refused.
fn socks_connect(address: &str, login: Option<(&str, &str)>) -> Result<u8, &'static str> {
    let io = |_| "io";
    let mut s = TcpStream::connect(address).map_err(io)?;
    s.set_read_timeout(Some(Duration::from_secs(60))).map_err(io)?;
    s.write_all(&[5, 1, if login.is_some() { 2 } else { 0 }]).map_err(io)?;
    let mut two = [0u8; 2];
    s.read_exact(&mut two).map_err(io)?;
    if two[1] == 0xff {
        return Err("method refused");
    }
    if let Some((user, password)) = login {
        let mut message = vec![1, user.len() as u8];
        message.extend_from_slice(user.as_bytes());
        message.push(password.len() as u8);
        message.extend_from_slice(password.as_bytes());
        s.write_all(&message).map_err(io)?;
        s.read_exact(&mut two).map_err(io)?;
        if two[1] != 0 {
            return Err("login refused");
        }
    }
    let host = b"files.example.com";
    let mut request = vec![5, 1, 0, 3, host.len() as u8];
    request.extend_from_slice(host);
    request.extend_from_slice(&80u16.to_be_bytes());
    s.write_all(&request).map_err(io)?;
    let mut reply = [0u8; 2];
    s.read_exact(&mut reply).map_err(io)?;
    Ok(reply[1])
}

#[tokio::test]
#[ignore = "needs the real core: set NDM_ARMAN_CORE"]
async fn starts_off_and_is_locked() {
    let data = tempfile::tempdir().unwrap();
    let mut arman = Arman::start(options(data.path())).await.unwrap();
    let status = arman.status().await.unwrap();
    assert_eq!((status.phase, status.version.as_str(), status.accounts), (Phase::Off, CORE_VERSION, 0));

    // No password opens the dashboard: the stored value is not a hash of anything.
    let base = format!("http://{}", config(data.path())["dashboard"]["listen"].as_str().unwrap());
    let login = http()
        .post(format!("{base}/api/session"))
        .header("Content-Type", "application/json")
        .body(json!({ "username": "ndm", "password": "" }).to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(login.status().as_u16(), 401);
    assert_eq!(http().get(format!("{base}/api/settings")).send().await.unwrap().status().as_u16(), 401);

    // The one-time link does sign a browser in, once.
    let link = arman.sign_in_url().await.unwrap();
    let first = http().get(link.expose()).send().await.unwrap();
    assert_eq!(first.status().as_u16(), 303);
    assert!(first.headers().contains_key("set-cookie"));
    assert_eq!(http().get(link.expose()).send().await.unwrap().status().as_u16(), 410);

    arman.power_on().await.unwrap();
    for _ in 0..100 {
        if arman.status().await.unwrap().phase == Phase::Waiting {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    match arman.endpoint().await {
        Err(ArmanError::NotReady { code, .. }) => assert_eq!(code.as_deref(), Some("no_accounts")),
        other => panic!("{other:?}"),
    }
    arman.stop().await.unwrap();
    assert_eq!(config(data.path())["proxy"]["password"], "");
}

#[tokio::test]
#[ignore = "needs the real core: set NDM_ARMAN_CORE"]
async fn the_socks_listener_wants_the_login_and_fails_closed() {
    let data = tempfile::tempdir().unwrap();
    offline_with_a_placeholder_account(data.path());
    let mut arman = Arman::start(options(data.path())).await.unwrap();
    arman.power_on().await.unwrap();
    let mut endpoint = arman.endpoint().await;
    for _ in 0..100 {
        if endpoint.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        endpoint = arman.endpoint().await;
    }
    let endpoint = endpoint.unwrap();
    let address = endpoint.url().strip_prefix("socks5h://").unwrap().to_owned();
    let auth = endpoint.auth().clone();

    assert_eq!(socks_connect(&address, None), Err("method refused"));
    assert_eq!(socks_connect(&address, Some((&auth.username, "wrong"))), Err("login refused"));
    let reply = socks_connect(&address, Some((&auth.username, &auth.password))).unwrap();
    assert_ne!(reply, 0, "with Mozilla unreachable a CONNECT must fail, not go another way");

    let downloader = Downloader::new(DownloaderConfig {
        proxy: Some(endpoint.url().to_owned()),
        proxy_dns: ProxyDnsPolicy::TrustProxy,
        ..DownloaderConfig::default()
    })
    .unwrap();
    downloader.set_proxy_auth_provider(Arc::new(endpoint)).unwrap();
    assert!(downloader.fetch_page("http://files.example.com/a", &[], 100).await.is_err());

    let status = arman.status().await.unwrap();
    assert!(matches!(status.link, Link::Failing(_)), "running is not connected: {status:?}");
    arman.stop().await.unwrap();
    assert!(TcpStream::connect(&address).is_err(), "the listener ends with the core");
}

#[tokio::test]
#[ignore = "needs the real core: set NDM_ARMAN_CORE"]
async fn a_change_made_through_its_api_is_caught() {
    let data = tempfile::tempdir().unwrap();
    offline_with_a_placeholder_account(data.path());
    let mut arman = Arman::start(options(data.path())).await.unwrap();
    arman.power_on().await.unwrap();

    let base = format!("http://{}", config(data.path())["dashboard"]["listen"].as_str().unwrap());
    let token = std::fs::read_to_string(data.path().join("local-api.token")).unwrap();
    let body = http().get(format!("{base}/api/settings")).header("X-Local-Token", &token).send().await.unwrap();
    let mut settings: Value = serde_json::from_slice(&body.bytes().await.unwrap()).unwrap();
    settings["config"]["routing"]["enabled"] = json!(true);
    let saved = http()
        .put(format!("{base}/api/settings"))
        .header("X-Local-Token", &token)
        .header("Content-Type", "application/json")
        .body(json!({ "config": settings["config"] }).to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(saved.status().as_u16(), 200);

    match arman.endpoint().await {
        Err(ArmanError::PolicyViolation(broken)) => assert!(broken.contains(&"direct_routing"), "{broken:?}"),
        other => panic!("{other:?}"),
    }
    for _ in 0..100 {
        if arman.status().await.unwrap().phase == Phase::Off {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(arman.status().await.unwrap().phase, Phase::Off);
    arman.stop().await.unwrap();
}

#[tokio::test]
#[ignore = "needs the real core: set NDM_ARMAN_CORE"]
async fn a_taken_port_and_a_second_copy_are_reported() {
    let data = tempfile::tempdir().unwrap();
    let squatter = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut taken = options(data.path());
    taken.ports = Some((1, squatter.local_addr().unwrap().port()));
    assert!(matches!(Arman::start(taken).await, Err(ArmanError::PortInUse)));
    assert!(!data.path().join("local-api.token").exists(), "no token is published for a port it does not own");

    let first = Arman::start(options(data.path())).await.unwrap();
    assert!(matches!(Arman::start(options(data.path())).await, Err(ArmanError::AlreadyRunning)));
    first.stop().await.unwrap();
}
