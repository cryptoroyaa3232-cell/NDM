//! Registers the native-messaging host with the browsers (per user, no admin rights).
//!
//! A browser finds the host through a manifest file whose path is stored in the
//! registry (Windows). The manifests name the only extensions that may use it.

use nova_native_host::{
    CHROME_EXTENSION_IDS, FIREFOX_EXTENSION_ID, HOST_NAME, chromium_manifest, firefox_manifest,
};
#[cfg(windows)]
use nova_native_host::{read_message, write_message};
use serde::Serialize;
use serde_json::Value;
#[cfg(windows)]
use serde_json::json;
use std::io;
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::process::{Command, Stdio};
#[cfg(windows)]
use std::sync::mpsc;
#[cfg(windows)]
use std::time::Duration;

pub const HOST_EXE: &str = if cfg!(windows) { "nova-host.exe" } else { "nova-host" };

#[cfg(windows)]
const CHROME_KEY: &str = r"Software\Google\Chrome\NativeMessagingHosts";
#[cfg(windows)]
const EDGE_KEY: &str = r"Software\Microsoft\Edge\NativeMessagingHosts";
#[cfg(windows)]
const BRAVE_KEY: &str = r"Software\BraveSoftware\Brave-Browser\NativeMessagingHosts";
#[cfg(windows)]
const FIREFOX_KEY: &str = r"Software\Mozilla\NativeMessagingHosts";

#[derive(Debug, Clone, Default, Serialize)]
pub struct BrowserStatus {
    /// Registering needs the Windows registry.
    pub supported: bool,
    pub host_exe: Option<PathBuf>,
    pub chrome: bool,
    pub edge: bool,
    pub brave: bool,
    pub firefox: bool,
}

/// `nova-host` ships next to the app's other resources.
pub fn find_host(resource_dir: Option<&Path>) -> Option<PathBuf> {
    find_resource(resource_dir, HOST_EXE)
}

/// A file shipped with the installer (`<install dir>` or its `resources` folder).
pub fn find_resource(resource_dir: Option<&Path>, name: &str) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(r) = resource_dir {
        dirs.push(r.to_path_buf());
        dirs.push(r.join("resources"));
    }
    if let Some(d) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
        dirs.push(d.clone());
        dirs.push(d.join("resources"));
    }
    dirs.into_iter().map(|d| d.join(name)).find(|p| p.is_file())
}

fn manifest_paths(data_dir: &Path) -> (PathBuf, PathBuf) {
    let dir = data_dir.join("native");
    (dir.join(format!("{HOST_NAME}.chromium.json")), dir.join(format!("{HOST_NAME}.firefox.json")))
}

/// Writes both manifests with the absolute path of `host`. Returns `(chromium, firefox)`.
pub fn write_manifests(data_dir: &Path, host: &Path) -> io::Result<(PathBuf, PathBuf)> {
    let (chromium, firefox) = manifest_paths(data_dir);
    if let Some(dir) = chromium.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let write = |path: &Path, value: serde_json::Value| -> io::Result<()> {
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&value).map_err(io::Error::other)?)?;
        std::fs::rename(tmp, path)
    };
    write(&chromium, chromium_manifest(host))?;
    write(&firefox, firefox_manifest(host))?;
    Ok((chromium, firefox))
}

/// A stale registry key or an old manifest must not make the UI report a healthy connection.
fn manifest_matches(path: &Path, host: &Path, firefox: bool) -> bool {
    let Ok(bytes) = std::fs::read(path) else { return false };
    let Ok(value) = serde_json::from_slice::<Value>(&bytes) else { return false };

    let common = value.get("name").and_then(Value::as_str) == Some(HOST_NAME)
        && value.get("type").and_then(Value::as_str) == Some("stdio")
        && value
            .get("path")
            .and_then(Value::as_str)
            .is_some_and(|p| Path::new(p) == host);

    if !common {
        return false;
    }

    if firefox {
        value.get("allowed_extensions").and_then(Value::as_array).is_some_and(|ids| {
            ids.len() == 1 && ids[0].as_str() == Some(FIREFOX_EXTENSION_ID)
        })
    } else {
        let expected = CHROME_EXTENSION_IDS
            .iter()
            .map(|id| format!("chrome-extension://{id}/"))
            .collect::<Vec<_>>();
        value.get("allowed_origins").and_then(Value::as_array).is_some_and(|origins| {
            origins.iter().map(Value::as_str).collect::<Option<Vec<_>>>().is_some_and(|actual| {
                actual == expected.iter().map(String::as_str).collect::<Vec<_>>()
            })
        })
    }
}

/// Writes the manifests and points every supported browser at them.
pub fn register(data_dir: &Path, host: &Path) -> io::Result<()> {
    if !host.is_file() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "native-messaging host executable does not exist"));
    }

    let (chromium, firefox) = write_manifests(data_dir, host)?;
    #[cfg(windows)]
    {
        for key in [CHROME_KEY, EDGE_KEY, BRAVE_KEY] {
            set_key(key, &chromium)?;
        }
        set_key(FIREFOX_KEY, &firefox)?;
    }
    #[cfg(not(windows))]
    let _ = (chromium, firefox);
    Ok(())
}

#[cfg(windows)]
fn set_key(parent: &str, manifest: &Path) -> io::Result<()> {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(format!(r"{parent}\{HOST_NAME}"))?;
    let value = manifest.to_string_lossy().into_owned();
    key.set_value("", &value)
}

#[cfg(windows)]
fn key_points_to(parent: &str, manifest: &Path) -> bool {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(format!(r"{parent}\{HOST_NAME}"))
        .and_then(|k| k.get_value::<String, _>(""))
        .is_ok_and(|v| Path::new(&v) == manifest)
}

/// Runs the exact executable registered with the browsers and requires a valid
/// native-messaging ping reply. A file that exists but cannot start is not a connection.
#[cfg(windows)]
fn host_responds(host: &Path) -> bool {
    let Ok(mut child) = Command::new(host)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let (Some(mut stdin), Some(mut stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return false;
    };
    let (tx, rx) = mpsc::channel();

    let _ = std::thread::spawn(move || {
        let result = write_message(&mut stdin, &json!({ "type": "ping" }))
            .and_then(|()| {
                drop(stdin);
                read_message(&mut stdout)
            });
        let _ = tx.send(result);
    });

    let healthy = rx
        .recv_timeout(Duration::from_secs(2))
        .ok()
        .and_then(Result::ok)
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .is_some_and(|reply| reply["ok"] == true && reply["protocol"] == 1 && reply["config"].is_object());

    // Do not leave a broken or replaced host process running after the probe.
    let _ = child.kill();
    let _ = child.wait();
    healthy
}

#[cfg(windows)]
pub fn status(data_dir: &Path, host: Option<&Path>) -> BrowserStatus {
    let (chromium, firefox) = manifest_paths(data_dir);
    let host_file = host.filter(|p| p.is_file());
    let host_ready = host_file.is_some_and(host_responds);
    let chromium_ready = host_ready && host_file.is_some_and(|p| manifest_matches(&chromium, p, false));
    let firefox_ready = host_ready && host_file.is_some_and(|p| manifest_matches(&firefox, p, true));
    BrowserStatus {
        supported: true,
        host_exe: host_file.map(Path::to_path_buf),
        chrome: chromium_ready && key_points_to(CHROME_KEY, &chromium),
        edge: chromium_ready && key_points_to(EDGE_KEY, &chromium),
        brave: chromium_ready && key_points_to(BRAVE_KEY, &chromium),
        firefox: firefox_ready && key_points_to(FIREFOX_KEY, &firefox),
    }
}

#[cfg(not(windows))]
pub fn status(_data_dir: &Path, host: Option<&Path>) -> BrowserStatus {
    BrowserStatus { host_exe: host.map(Path::to_path_buf), ..Default::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifests_are_written_with_the_host_path_and_no_temp_files() {
        let d = tempfile::tempdir().unwrap();
        let host = d.path().join(HOST_EXE);
        std::fs::write(&host, b"test-host").unwrap();
        let (c, f) = write_manifests(d.path(), &host).unwrap();
        let cv: serde_json::Value = serde_json::from_slice(&std::fs::read(&c).unwrap()).unwrap();
        let fv: serde_json::Value = serde_json::from_slice(&std::fs::read(&f).unwrap()).unwrap();
        assert_eq!(cv["path"], host.to_string_lossy().as_ref());
        assert_eq!(fv["path"], host.to_string_lossy().as_ref());
        assert!(cv["allowed_origins"].is_array() && fv["allowed_extensions"].is_array());
        assert_eq!(std::fs::read_dir(c.parent().unwrap()).unwrap().count(), 2);
        // Writing twice (every app start) must be harmless.
        write_manifests(d.path(), &host).unwrap();
        assert!(manifest_matches(&c, &host, false));
        assert!(manifest_matches(&f, &host, true));
    }

    #[test]
    fn manifest_health_check_rejects_stale_paths_and_wrong_extension_ids() {
        let d = tempfile::tempdir().unwrap();
        let host = d.path().join(HOST_EXE);
        std::fs::write(&host, b"test-host").unwrap();
        let (c, f) = write_manifests(d.path(), &host).unwrap();
        let missing = d.path().join("missing-host.exe");
        assert!(!manifest_matches(&c, &missing, false));
        assert!(!manifest_matches(&f, &missing, true));

        std::fs::write(&f, br#"{"name":"app.nova.host","type":"stdio","path":"bad","allowed_extensions":["evil@example"]}"#)
            .unwrap();
        assert!(!manifest_matches(&f, &host, true));
    }

    #[test]
    fn registration_refuses_a_missing_host_executable() {
        let d = tempfile::tempdir().unwrap();
        let missing = d.path().join(HOST_EXE);
        assert!(register(d.path(), &missing).is_err());
    }

    #[test]
    fn status_without_registration_reports_nothing_registered() {
        let d = tempfile::tempdir().unwrap();
        let s = status(d.path(), None);
        assert!(!s.chrome && !s.edge && !s.firefox && !s.brave && s.host_exe.is_none());
    }
}
