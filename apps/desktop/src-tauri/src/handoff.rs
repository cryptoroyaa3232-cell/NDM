//! Requests from the browser extension: picks them up from the inbox that
//! `nova-host` fills, and either starts them or asks the user first.

use crate::app::{AppState, CmdResult, show_main};
use crate::browser_reg::{self, BrowserStatus};
use crate::error::AppError;
use crate::manager::FileExtras;
use nova_download_core::{DownloadError, DownloadOptions, sanitize_filename};
use nova_native_host::{ALIVE_FILE, BrowserConfig, CONFIG_FILE, HOST_FILE, Handoff, HandoffKind, INBOX_DIR, drain};
use serde_json::json;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager as _, State};

const POLL: Duration = Duration::from_millis(700);
/// Questions waiting for an answer; more than this means something is flooding the inbox.
const MAX_PENDING: usize = 50;

#[derive(Default)]
pub struct Handoffs {
    pending: Mutex<HashMap<String, Handoff>>,
    seq: AtomicU64,
}

/// Request headers a browser knew about the link.
pub fn headers_of(h: &Handoff) -> Vec<(String, String)> {
    let mut v = Vec::new();
    if let Some(r) = &h.referrer {
        v.push(("Referer".to_string(), r.clone()));
    }
    if let Some(ua) = &h.user_agent {
        v.push(("User-Agent".to_string(), ua.clone()));
    }
    if let Some(c) = &h.cookie {
        v.push(("Cookie".to_string(), c.clone()));
    }
    v
}

pub fn extras_of(h: &Handoff) -> FileExtras {
    FileExtras { referer: h.referrer.clone(), user_agent: h.user_agent.clone(), cookie: h.cookie.clone() }
}

/// The browser's own file name wins (it saw Content-Disposition), then the server's suggestion.
pub fn pick_name(h: &Handoff, probed: Option<&str>) -> String {
    let raw = h.filename.as_deref().filter(|n| !n.trim().is_empty()).or(probed).unwrap_or("download");
    sanitize_filename(raw)
}

/// Publishes the capture rules for the extension (it reads them through the host).
pub fn publish_config(data_dir: &Path, cfg: &BrowserConfig) -> std::io::Result<()> {
    let path = data_dir.join(CONFIG_FILE);
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(cfg).map_err(std::io::Error::other)?)?;
    std::fs::rename(tmp, path)
}

/// Tells the host which executable to start when a request arrives while Nova is closed.
pub fn write_host_info(data_dir: &Path) -> std::io::Result<()> {
    let app = std::env::current_exe()?;
    std::fs::write(data_dir.join(HOST_FILE), serde_json::to_vec(&json!({ "app": app })).map_err(std::io::Error::other)?)
}

/// Starts the background loop: heartbeat for the host, inbox polling.
pub fn start(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let (inbox, alive) = {
            let state = app.state::<AppState>();
            (state.data_dir.join(INBOX_DIR), state.data_dir.join(ALIVE_FILE))
        };
        let mut tick = tokio::time::interval(POLL);
        let mut n = 0u32;
        loop {
            tick.tick().await;
            if n.is_multiple_of(4) {
                let _ = std::fs::write(&alive, b"1");
            }
            n = n.wrapping_add(1);
            for h in drain(&inbox, 10) {
                process(&app, h).await;
            }
        }
    });
}

async fn process(app: &AppHandle, h: Handoff) {
    let state = app.state::<AppState>();
    if h.kind == HandoffKind::Media {
        show_main(app);
        let _ = app.emit("handoff-media", json!({ "url": h.url }));
        return;
    }
    // Ask the server for name and size so the question can show them.
    let opts = DownloadOptions { headers: headers_of(&h), ..Default::default() };
    let probe = tokio::time::timeout(Duration::from_secs(10), state.env.downloader.probe(&h.url, &opts)).await;
    let probe = match probe {
        Ok(Ok(p)) => Some(p),
        Ok(Err(DownloadError::BlockedHost(host))) => {
            let _ = app.emit("handoff-error", json!({ "code": "blocked_host", "detail": host }));
            return;
        }
        _ => None,
    };
    let name = pick_name(&h, probe.as_ref().map(|p| p.suggested_filename.as_str()));
    let size = h.size.filter(|s| *s > 0).or_else(|| probe.as_ref().and_then(|p| p.total));
    let resumable = probe.as_ref().map(|p| p.accepts_ranges);

    // Something the person already has is always put to them, also when captures start by themselves.
    let auto = !state.env.settings().browser.ask_before_start;
    let mut duplicates = state.manager.find_duplicates(&h.url, Some(&name), size, None);
    duplicates.retain(|d| !d.file_is_gone());
    if auto && duplicates.is_empty() {
        match state.manager.add_file_with(h.url.clone(), name.clone(), extras_of(&h)) {
            Ok(id) => {
                let _ = app.emit("handoff-added", json!({ "name": name, "id": id }));
            }
            Err(e) => {
                let _ = app.emit("handoff-error", json!({ "code": e.code, "detail": e.message }));
            }
        }
        return;
    }

    let token = format!("h{}", state.handoffs.seq.fetch_add(1, Ordering::Relaxed));
    let host = url::Url::parse(&h.url).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_default();
    let payload = json!({
        "token": token,
        "url": h.url,
        "name": name,
        "size": size,
        "mime": h.mime,
        "host": host,
        "resumable": resumable,
        "dir": state.manager.target_dir(&name),
        "auto": auto,
        "duplicates": duplicates,
    });
    {
        let Ok(mut pending) = state.handoffs.pending.lock() else { return };
        if pending.len() >= MAX_PENDING {
            return;
        }
        pending.insert(token, h);
    }
    show_main(app);
    let _ = app.emit("handoff-ask", payload);
}

/// The user pressed "Start" (optionally with a changed name) in the question window.
#[tauri::command]
pub fn handoff_accept(state: State<'_, AppState>, token: String, name: Option<String>) -> CmdResult<String> {
    let h = state
        .handoffs
        .pending
        .lock()
        .ok()
        .and_then(|mut p| p.remove(&token))
        .ok_or_else(|| AppError::other("expired", "this request is no longer pending"))?;
    let name = match name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => sanitize_filename(n),
        None => pick_name(&h, None),
    };
    state.manager.add_file_with(h.url.clone(), name, extras_of(&h))
}

#[tauri::command]
pub fn handoff_dismiss(state: State<'_, AppState>, token: String) {
    if let Ok(mut p) = state.handoffs.pending.lock() {
        p.remove(&token);
    }
}

/// The factory capture rules, for the "restore default list" button.
#[tauri::command]
pub fn browser_defaults() -> BrowserConfig {
    BrowserConfig::default()
}

#[tauri::command]
pub fn browser_status(state: State<'_, AppState>) -> BrowserStatus {
    let host = browser_reg::find_host(state.resource_dir.as_deref());
    browser_reg::status(&state.data_dir, host.as_deref())
}

/// "Repair": writes the manifests and registry entries again.
#[tauri::command]
pub fn browser_register(state: State<'_, AppState>) -> CmdResult<BrowserStatus> {
    let host = browser_reg::find_host(state.resource_dir.as_deref())
        .ok_or_else(|| AppError::other("no_host", "nova-host was not found next to the app"))?;
    browser_reg::register(&state.data_dir, &host)?;
    Ok(browser_reg::status(&state.data_dir, Some(&host)))
}

/// Unpacks `zip_path` into `dest`, refusing entries that would land outside it.
pub fn unpack_extension(zip_path: &Path, dest: &Path) -> std::io::Result<()> {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(zip_path)?).map_err(std::io::Error::other)?;
    if dest.exists() {
        std::fs::remove_dir_all(dest)?;
    }
    std::fs::create_dir_all(dest)?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(std::io::Error::other)?;
        // `enclosed_name` is None for absolute paths and `..` components.
        let Some(rel) = entry.enclosed_name() else {
            return Err(std::io::Error::other("the extension archive contains an unsafe path"));
        };
        let out = dest.join(rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out)?;
        } else {
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::io::copy(&mut entry, &mut std::fs::File::create(&out)?)?;
        }
    }
    Ok(())
}

/// "Load unpacked" needs a folder: unpack the bundled extension and show it.
#[tauri::command]
pub fn browser_export_extension(app: AppHandle, state: State<'_, AppState>, browser: String) -> CmdResult<String> {
    use tauri_plugin_opener::OpenerExt;
    let kind = match browser.as_str() {
        "chrome" | "firefox" => browser.as_str(),
        _ => return Err(AppError::other("bad_browser", "unknown browser")),
    };
    let zip_path = browser_reg::find_resource(state.resource_dir.as_deref(), &format!("nova-extension-{kind}.zip"))
        .ok_or_else(|| AppError::other("no_extension", "the extension package is not part of this build"))?;
    let dest = state.data_dir.join("extension").join(kind);
    unpack_extension(&zip_path, &dest)?;
    app.opener()
        .open_path(dest.to_string_lossy(), None::<&str>)
        .map_err(|e| AppError::other("open_failed", e.to_string()))?;
    Ok(dest.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use nova_native_host::Raw;

    #[test]
    fn unpacking_refuses_paths_that_escape_the_folder() {
        use std::io::Write;
        let d = tempfile::tempdir().unwrap();
        let make = |name: &str| {
            let p = d.path().join(format!("{}.zip", name.replace(['/', '.'], "_")));
            let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
            z.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(b"x").unwrap();
            z.finish().unwrap();
            p
        };
        let good = make("sub/manifest.json");
        unpack_extension(&good, &d.path().join("out")).unwrap();
        assert!(d.path().join("out/sub/manifest.json").is_file());
        let evil = make("../escape.txt");
        assert!(unpack_extension(&evil, &d.path().join("out2")).is_err());
        assert!(!d.path().join("escape.txt").exists());
    }

    fn handoff(f: impl FnOnce(&mut Raw)) -> Handoff {
        let mut raw = Raw { url: "https://example.com/a.zip".into(), ..Default::default() };
        f(&mut raw);
        Handoff::from_raw(HandoffKind::File, raw).unwrap()
    }

    #[test]
    fn browser_details_become_request_headers() {
        let h = handoff(|r| {
            r.referrer = Some("https://example.com/page".into());
            r.cookie = Some("sid=1".into());
            r.user_agent = Some("UA/1".into());
        });
        let hdr = headers_of(&h);
        assert_eq!(hdr.len(), 3);
        assert!(hdr.contains(&("Cookie".to_string(), "sid=1".to_string())));
        assert!(headers_of(&handoff(|_| {})).is_empty());
    }

    #[test]
    fn the_browsers_file_name_wins_and_is_always_made_safe() {
        let h = handoff(|r| r.filename = Some("report final.pdf".into()));
        assert_eq!(pick_name(&h, Some("x.bin")), "report final.pdf");
        assert_eq!(pick_name(&handoff(|_| {}), Some("from-server.iso")), "from-server.iso");
        assert_eq!(pick_name(&handoff(|_| {}), None), "download");
        let evil = handoff(|r| r.filename = Some("..\\..\\Windows\\evil.exe".into()));
        let n = pick_name(&evil, None);
        assert!(!n.contains('\\') && !n.contains('/'), "{n}");
    }

    #[test]
    fn rules_and_host_info_are_published_for_the_host() {
        let d = tempfile::tempdir().unwrap();
        let cfg = BrowserConfig { capture: false, min_size_kb: 5, ..Default::default() };
        publish_config(d.path(), &cfg).unwrap();
        let back: BrowserConfig = serde_json::from_slice(&std::fs::read(d.path().join(CONFIG_FILE)).unwrap()).unwrap();
        assert_eq!(back, cfg);
        write_host_info(d.path()).unwrap();
        assert!(nova_native_host::wake_target(d.path()).is_some(), "the host must find this executable");
    }
}
