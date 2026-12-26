//! Proxy credentials: where the password may and may not be (spec section 4.7).
//! A small fake HTTP proxy checks what is really sent; no internet is used.

use nova_app_core::api::Core;
use nova_app_core::manager::{Env, EventSink, Manager, Task};
use nova_app_core::proxy_secret::{MemoryProxyVault, Migration, ProxyCredentials, ProxyVault};
use nova_app_core::settings::Settings;
use nova_app_core::tools::{ToolPaths, build_engine};
use nova_download_core::{DownloadError, DownloadOptions, Downloader, DownloaderConfig, ProxyAuth};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::{Arc, Mutex, RwLock};

const SECRET: &str = "s3cret-Pa55!";
const USER: &str = "alice";
/// A public literal address: the proxy rule lets it through, and the fake proxy answers instead of it.
const TARGET: &str = "http://93.184.216.34/f.bin";

// ---- fake proxy ----

struct FakeProxy {
    port: u16,
    seen: Arc<Mutex<Vec<Option<String>>>>,
}

impl FakeProxy {
    /// Answers 200 when `Proxy-Authorization` is Basic `user:pass`, otherwise 407.
    fn start(user: &str, pass: &str) -> Self {
        let expected = format!("Basic {}", b64(&format!("{user}:{pass}")));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { break };
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let text = String::from_utf8_lossy(&buf[..n]).to_string();
                let auth = text
                    .lines()
                    .find_map(|l| {
                        l.strip_prefix("proxy-authorization: ").or_else(|| l.strip_prefix("Proxy-Authorization: "))
                    })
                    .map(|v| v.trim().to_string());
                let ok = auth.as_deref() == Some(expected.as_str());
                log.lock().unwrap().push(auth);
                let resp = if ok {
                    "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\nhello"
                } else {
                    "HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"p\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                };
                let _ = s.write_all(resp.as_bytes());
            }
        });
        Self { port, seen }
    }
    fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
    fn last_auth(&self) -> Option<String> {
        self.seen.lock().unwrap().last().cloned().flatten()
    }
}

fn b64(s: &str) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let b = s.as_bytes();
    let mut out = String::new();
    for c in b.chunks(3) {
        let n =
            (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

// ---- helpers ----

/// A store that can be made to fail.
#[derive(Default)]
struct FlakyVault {
    inner: MemoryProxyVault,
    fail_save: Mutex<bool>,
}

impl FlakyVault {
    fn failing() -> Arc<Self> {
        let v = Arc::new(Self::default());
        *v.fail_save.lock().unwrap() = true;
        v
    }
}

impl ProxyVault for FlakyVault {
    fn load(&self) -> Result<Option<ProxyAuth>, String> {
        self.inner.load()
    }
    fn save(&self, c: &ProxyAuth) -> Result<(), String> {
        if *self.fail_save.lock().unwrap() {
            return Err("store offline".into());
        }
        self.inner.save(c)
    }
    fn delete(&self) -> Result<(), String> {
        self.inner.delete()
    }
}

fn strict_downloader() -> Arc<Downloader> {
    nova_download_core::init_tls();
    Arc::new(Downloader::new(DownloaderConfig::default()).unwrap())
}

fn with_proxy(url: &str) -> Settings {
    Settings { proxy: url.into(), ..Default::default() }
}

fn auth(u: &str, p: &str) -> ProxyAuth {
    ProxyAuth { username: u.into(), password: p.into() }
}

fn creds_of(vault: &Arc<dyn ProxyVault>) -> Option<(String, String)> {
    vault.load().unwrap().map(|c| (c.username, c.password))
}

async fn probe(d: &Downloader) -> Result<(), DownloadError> {
    d.probe(TARGET, &DownloadOptions::default()).await.map(|_| ())
}

struct Quiet;
impl EventSink for Quiet {
    fn updated(&self, _: &Task) {}
    fn removed(&self, _: &str) {}
}

fn core(dir: &Path, proxy: Arc<ProxyCredentials>) -> Core {
    nova_download_core::init_tls();
    let downloader = Arc::new(Downloader::new(DownloaderConfig::default()).unwrap());
    let paths = ToolPaths { ffmpeg: "ffmpeg".into(), ffprobe: "ffprobe".into(), ytdlp: None, deno: None };
    let engine = Arc::new(build_engine(Arc::clone(&downloader), &paths));
    let env =
        Env { downloader, engine: Arc::new(RwLock::new(engine)), settings: Arc::new(RwLock::new(Settings::default())) };
    let manager = Manager::new(env.clone(), Arc::new(Quiet), dir.join("tasks.json"), dir.join("dl"));
    Core::new(env, manager, dir.join("settings.json"), dir.join("dl")).with_proxy_credentials(proxy)
}

// ---- tests ----

#[tokio::test(flavor = "multi_thread")]
async fn the_password_is_in_no_file_and_no_answer() {
    let fake = FakeProxy::start(USER, SECRET);
    let work = tempfile::tempdir().unwrap();
    let vault: Arc<dyn ProxyVault> = Arc::new(MemoryProxyVault::default());
    let c = core(work.path(), ProxyCredentials::new(Arc::clone(&vault)));

    let typed = format!("http://{USER}:{SECRET}@127.0.0.1:{}", fake.port);
    let view = c.invoke("save_settings", json!({ "settings": { "proxy": typed } })).await.unwrap();
    let got = c.invoke("get_settings", Value::Null).await.unwrap();

    for (name, v) in [("save_settings", &view), ("get_settings", &got)] {
        let text = v.to_string();
        assert!(!text.contains(SECRET) && !text.contains(USER), "{name} leaked: {text}");
        assert_eq!(v["proxy"], fake.url(), "{name}: the address stays, without credentials");
        assert_eq!(v["proxy_credentials"], "saved", "{name}");
    }
    // Nothing on disk holds it: not settings.json, not a leftover temp file, not tasks.json.
    for entry in std::fs::read_dir(work.path()).unwrap().flatten() {
        if entry.path().is_file() {
            let text = std::fs::read_to_string(entry.path()).unwrap_or_default();
            assert!(!text.contains(SECRET) && !text.contains(USER), "{:?} holds the secret", entry.path());
        }
    }
    assert_eq!(creds_of(&vault), Some((USER.into(), SECRET.into())));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_stored_password_works_after_a_restart_and_a_wrong_one_is_a_controlled_error() {
    let fake = FakeProxy::start(USER, SECRET);
    let work = tempfile::tempdir().unwrap();
    let path = work.path().join("settings.json");
    let vault: Arc<dyn ProxyVault> = Arc::new(MemoryProxyVault::default());

    // Session 1: save.
    {
        let creds = ProxyCredentials::new(Arc::clone(&vault));
        let d = strict_downloader();
        creds.attach(&d).unwrap();
        let typed = with_proxy(&format!("http://{USER}:{SECRET}@127.0.0.1:{}", fake.port));
        creds.commit(&d, &Settings::default(), typed, &path).unwrap();
        probe(&d).await.unwrap();
    }
    // Session 2: a new process knows only the file and the store.
    let creds = ProxyCredentials::new(Arc::clone(&vault));
    let d = strict_downloader();
    creds.attach(&d).unwrap();
    let settings = Settings::load(&path);
    assert_eq!(settings.proxy, fake.url());
    d.set_network(Some(&settings.proxy), Some(&settings.user_agent)).unwrap();
    probe(&d).await.unwrap();
    assert_eq!(fake.last_auth().unwrap(), format!("Basic {}", b64(&format!("{USER}:{SECRET}"))));

    // Wrong password: the proxy says 407, which is an ordinary error, not a panic or a hang.
    vault.save(&auth(USER, "wrong")).unwrap();
    d.set_network(Some(&settings.proxy), Some(&settings.user_agent)).unwrap();
    let err = probe(&d).await.unwrap_err();
    assert!(matches!(err, DownloadError::HttpStatus { status: 407 }), "{err:?}");
    assert!(!err.to_string().contains("wrong") && !err.to_string().contains(SECRET), "{err}");
}

#[tokio::test(flavor = "multi_thread")]
async fn clearing_or_changing_the_proxy_deletes_the_credentials_and_keeping_it_keeps_them() {
    let work = tempfile::tempdir().unwrap();
    let path = work.path().join("settings.json");
    let vault: Arc<dyn ProxyVault> = Arc::new(MemoryProxyVault::default());
    let creds = ProxyCredentials::new(Arc::clone(&vault));
    let d = strict_downloader();
    creds.attach(&d).unwrap();

    let saved = creds
        .commit(&d, &Settings::default(), with_proxy(&format!("http://{USER}:{SECRET}@127.0.0.1:8080")), &path)
        .unwrap();
    assert_eq!(creds.status(&saved), "saved");

    // The UI sends the address back on every save (a theme change, say): the password stays.
    let same = Settings { theme: "dark".into(), ..with_proxy("http://127.0.0.1:8080") };
    let saved = creds.commit(&d, &saved, same, &path).unwrap();
    assert_eq!(creds_of(&vault), Some((USER.into(), SECRET.into())));

    // A different server must not receive them.
    let moved = creds.commit(&d, &saved, with_proxy("http://127.0.0.1:9090"), &path).unwrap();
    assert_eq!(creds_of(&vault), None);
    assert_eq!(creds.status(&moved), "none");

    // Clearing the proxy removes them too.
    let saved = creds.commit(&d, &moved, with_proxy(&format!("http://{USER}:{SECRET}@127.0.0.1:9090")), &path).unwrap();
    assert!(creds_of(&vault).is_some());
    let cleared = creds.commit(&d, &saved, with_proxy(""), &path).unwrap();
    assert_eq!(creds_of(&vault), None);
    assert_eq!(cleared.proxy, "");
    assert!(!std::fs::read_to_string(&path).unwrap().contains(SECRET));

    // "Remove the password" without touching the address.
    let saved =
        creds.commit(&d, &cleared, with_proxy(&format!("http://{USER}:{SECRET}@127.0.0.1:9090")), &path).unwrap();
    creds.clear(&d, &saved).unwrap();
    assert_eq!(creds_of(&vault), None);
    assert_eq!(creds.status(&saved), "none");
}

#[test]
fn an_old_settings_file_with_the_password_in_the_address_is_migrated() {
    let work = tempfile::tempdir().unwrap();
    let path = work.path().join("settings.json");
    std::fs::write(
        &path,
        format!(
            r#"{{"language":"en","connections":9,"future_option":42,"proxy":"socks5h://{USER}:{SECRET}@127.0.0.1:1080"}}"#
        ),
    )
    .unwrap();
    let vault: Arc<dyn ProxyVault> = Arc::new(MemoryProxyVault::default());
    let creds = ProxyCredentials::new(Arc::clone(&vault));

    assert_eq!(creds.migrate_file(&path), Migration::Migrated);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains(SECRET) && !text.contains(USER), "{text}");
    assert!(text.contains("future_option"), "other keys are kept as they were");
    let s = Settings::load(&path);
    assert_eq!((s.language.as_str(), s.connections, s.proxy.as_str()), ("en", 9, "socks5h://127.0.0.1:1080"));
    assert_eq!(creds_of(&vault), Some((USER.into(), SECRET.into())));
    assert_eq!(creds.status(&s), "saved");
    // Running it again finds nothing to do.
    assert_eq!(creds.migrate_file(&path), Migration::NotNeeded);
}

#[test]
fn a_failing_store_never_leaves_the_password_in_the_file() {
    // Migration: the store is down. The password is dropped from the file anyway and the user is asked again.
    let work = tempfile::tempdir().unwrap();
    let path = work.path().join("settings.json");
    std::fs::write(&path, format!(r#"{{"theme":"dark","proxy":"http://{USER}:{SECRET}@127.0.0.1:3128"}}"#)).unwrap();
    let creds = ProxyCredentials::new(FlakyVault::failing());
    assert_eq!(creds.migrate_file(&path), Migration::NeedsReentry);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains(SECRET), "{text}");
    let s = Settings::load(&path);
    assert_eq!((s.theme.as_str(), s.proxy.as_str()), ("dark", "http://127.0.0.1:3128"));
    assert_eq!(creds.status(&s), "needs_reentry");

    // Saving: the whole save is refused and nothing is written.
    let path2 = work.path().join("new/settings.json");
    let d = strict_downloader();
    let creds = ProxyCredentials::new(FlakyVault::failing());
    creds.attach(&d).unwrap();
    let err = creds
        .commit(&d, &Settings::default(), with_proxy(&format!("http://{USER}:{SECRET}@127.0.0.1:3128")), &path2)
        .unwrap_err();
    assert_eq!(err.code, "credential_store_failed");
    assert!(!format!("{err:?}").contains(SECRET) && !err.message.contains(SECRET));
    assert!(!path2.exists(), "no settings file was written");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_save_puts_the_old_credentials_back() {
    let work = tempfile::tempdir().unwrap();
    let good = work.path().join("settings.json");
    let vault: Arc<dyn ProxyVault> = Arc::new(MemoryProxyVault::default());
    let creds = ProxyCredentials::new(Arc::clone(&vault));
    let d = strict_downloader();
    creds.attach(&d).unwrap();
    let saved = creds.commit(&d, &Settings::default(), with_proxy("http://old:oldpw@127.0.0.1:8080"), &good).unwrap();

    // The settings file cannot be written (its path is a directory): the new password must not stay.
    let blocked = work.path().join("blocked.json");
    std::fs::create_dir_all(&blocked).unwrap();
    let r = creds.commit(&d, &saved, with_proxy("http://new:newpw@127.0.0.1:8080"), &blocked);
    assert!(r.is_err());
    assert_eq!(creds_of(&vault), Some(("old".into(), "oldpw".into())), "the previous credentials are restored");

    // A proxy address the engine rejects (it parses, but is not a proxy scheme the engine accepts after
    // sanitising) is dropped by the sanitiser; the stored password for the old address is deleted with it.
    let r = creds.commit(&d, &saved, with_proxy("ftp://nope:pw@127.0.0.1:8080"), &good).unwrap();
    assert_eq!(r.proxy, "");
    assert_eq!(creds_of(&vault), None);
}

#[test]
fn simultaneous_saves_and_deletes_leave_a_consistent_state() {
    let work = tempfile::tempdir().unwrap();
    let path = Arc::new(work.path().join("settings.json"));
    let vault: Arc<dyn ProxyVault> = Arc::new(MemoryProxyVault::default());
    let creds = ProxyCredentials::new(Arc::clone(&vault));
    let d = strict_downloader();
    creds.attach(&d).unwrap();

    let mut handles = Vec::new();
    for i in 0..8 {
        let (creds, d, path) = (creds.clone(), d.clone(), path.clone());
        handles.push(std::thread::spawn(move || {
            for j in 0..10 {
                let incoming = if (i + j) % 3 == 0 {
                    with_proxy("")
                } else {
                    with_proxy(&format!("http://u{i}:p{i}x{j}@127.0.0.1:8080"))
                };
                // `old` is whatever is on disk now: the order of the commits decides, and they are serialised.
                let old = Settings::load(&path);
                let _ = creds.commit(&d, &old, incoming, &path);
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
    let on_disk = Settings::load(&path);
    // Either both are gone or both are there, and the file never holds a password.
    assert_eq!(vault.exists().unwrap(), !on_disk.proxy.is_empty(), "store and settings must agree");
    let text = std::fs::read_to_string(&*path).unwrap();
    assert!(!text.contains("p0x") && !text.contains(":p"), "{text}");
}

#[test]
fn debug_and_error_output_never_carry_the_password() {
    let s = Settings { proxy: format!("http://{USER}:{SECRET}@127.0.0.1:1"), ..Default::default() }.sanitized();
    let text = format!("{s:?} {}", serde_json::to_string(&s).unwrap());
    assert!(!text.contains(SECRET) && !text.contains(USER), "{text}");
    let c = auth(USER, SECRET);
    assert!(!format!("{c:?}").contains(SECRET));
    // Errors from the engine about a bad proxy address do not echo it.
    let d = strict_downloader();
    let e = d.set_network(Some(&format!("ftp://{USER}:{SECRET}@h")), None).unwrap_err();
    assert!(!e.to_string().contains(SECRET), "{e}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_android_restore_command_puts_the_keystore_copy_back_for_this_session() {
    let fake = FakeProxy::start(USER, SECRET);
    let work = tempfile::tempdir().unwrap();
    let vault: Arc<dyn ProxyVault> = Arc::new(MemoryProxyVault::default());
    let c = core(work.path(), ProxyCredentials::new(Arc::clone(&vault)));
    // The address was saved earlier (no password in it); the vault is empty after the process restarted.
    c.invoke("save_settings", json!({ "settings": { "proxy": fake.url() } })).await.unwrap();
    assert_eq!(c.invoke("get_settings", Value::Null).await.unwrap()["proxy_credentials"], "none");

    // Saved for another proxy address: ignored.
    let v = c
        .invoke(
            "proxy_credentials_restore",
            json!({ "username": USER, "password": SECRET, "endpoint": "http://127.0.0.1:1" }),
        )
        .await
        .unwrap();
    assert_eq!(v["proxy_credentials"], "none");
    assert_eq!(creds_of(&vault), None);

    let v = c
        .invoke("proxy_credentials_restore", json!({ "username": USER, "password": SECRET, "endpoint": fake.url() }))
        .await
        .unwrap();
    assert_eq!(v["proxy_credentials"], "saved");
    assert!(!v.to_string().contains(SECRET));
    assert_eq!(creds_of(&vault), Some((USER.into(), SECRET.into())));

    let v = c.invoke("clear_proxy_credentials", Value::Null).await.unwrap();
    assert_eq!(v["proxy_credentials"], "none");
    assert_eq!(creds_of(&vault), None);
}
