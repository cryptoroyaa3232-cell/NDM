//! Desktop-only commands added in 0.5: torrents, the site grabber, system-wide shortcuts and the separate progress
//! window. The queue logic lives in `nova-app-core`; this file is the Tauri glue around it.

use crate::app::{AppState, CmdResult};
use crate::error::AppError;
use nova_app_core::grabber::{FoundFile, GrabOptions};
use nova_app_core::grabs::GrabStatus;
use nova_app_core::hotkeys::{GlobalHotkeys, HotkeyStatus};
use nova_app_core::torrent;
use serde::Serialize;
use serde_json::{Value, json};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager as _, State, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

// ---------------------------------------------------------------- torrents

#[tauri::command]
pub(crate) async fn add_torrent(state: State<'_, AppState>, source: String) -> CmdResult<String> {
    state.manager.add_torrent(&source).await
}

/// Adds a `.torrent` file picked from disk.
#[tauri::command]
pub(crate) fn add_torrent_path(state: State<'_, AppState>, path: String) -> CmdResult<String> {
    let path = std::path::PathBuf::from(&path);
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("torrent")) {
        return Err(AppError::other("invalid_torrent", "this is not a .torrent file"));
    }
    let meta = std::fs::metadata(&path)?;
    if meta.len() > nova_app_core::analyze::MAX_TORRENT_FILE {
        return Err(AppError::other("invalid_torrent", "this is not a .torrent file"));
    }
    let bytes = std::fs::read(&path)?;
    state.manager.add_torrent_file(&bytes, path.display().to_string())
}

#[tauri::command]
pub(crate) fn app_features() -> Value {
    json!({ "torrent": torrent::AVAILABLE, "grabber": true, "global_hotkeys": true, "progress_window": true })
}

// ------------------------------------------------------------ site grabber

#[tauri::command]
pub(crate) fn grab_start(state: State<'_, AppState>, options: GrabOptions) -> CmdResult<String> {
    state.grabs.start(Arc::clone(&state.env.downloader), options)
}

#[tauri::command]
pub(crate) fn grab_status(state: State<'_, AppState>, id: String) -> Option<GrabStatus> {
    state.grabs.status(&id)
}

#[tauri::command]
pub(crate) fn grab_files(state: State<'_, AppState>, id: String) -> Vec<FoundFile> {
    state.grabs.files(&id).unwrap_or_default()
}

#[tauri::command]
pub(crate) fn grab_cancel(state: State<'_, AppState>, id: String) {
    state.grabs.cancel(&id);
}

#[tauri::command]
pub(crate) fn grab_forget(state: State<'_, AppState>, id: String) {
    state.grabs.forget(&id);
}

/// Queues the chosen files (by their position in `grab_files`); returns the new task ids.
#[tauri::command]
pub(crate) fn grab_queue(state: State<'_, AppState>, id: String, indexes: Vec<usize>, subfolder: bool) -> Vec<String> {
    let all = state.grabs.files(&id).unwrap_or_default();
    let chosen: Vec<FoundFile> = indexes.into_iter().filter_map(|i| all.get(i).cloned()).collect();
    let site = if subfolder { state.grabs.site(&id) } else { None };
    state.manager.queue_found(chosen, site.as_deref())
}

// ------------------------------------------------------------ progress window

fn label_for(id: &str) -> String {
    format!("progress-{id}")
}

/// Opens (or raises) a small window of its own for one download, like Internet Download Manager's.
#[tauri::command]
pub(crate) fn open_progress_window(app: AppHandle, state: State<'_, AppState>, id: String) -> CmdResult<()> {
    // Ids are hexadecimal; anything else is not a task of ours and must not become a window label.
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_hexdigit()) || !state.manager.list().iter().any(|t| t.id == id) {
        return Err(AppError::other("not_found", "unknown download"));
    }
    let label = label_for(&id);
    if let Some(w) = app.get_webview_window(&label) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return Ok(());
    }
    // Several downloads started together fan out instead of stacking exactly on top of each other.
    let open = app.webview_windows().keys().filter(|l| l.starts_with("progress-")).count() as f64;
    let title = state.manager.list().into_iter().find(|t| t.id == id).map_or_else(|| "Nova".to_string(), |t| t.title);
    let mut window = WebviewWindowBuilder::new(&app, &label, WebviewUrl::App("progress.html".into()));
    if let Some(list) = crate::app::browser_args(std::env::args()) {
        window = window.additional_browser_args(list);
    }
    window
        .title(format!("Nova — {title}"))
        .inner_size(480.0, 330.0)
        .min_inner_size(380.0, 260.0)
        .maximizable(false)
        .position(140.0 + 28.0 * (open % 8.0), 120.0 + 28.0 * (open % 8.0))
        .build()
        .map_err(|e| AppError::other("window_failed", e.to_string()))?;
    Ok(())
}

// ------------------------------------------------------------ global shortcuts

fn run_action(app: &AppHandle, action: &str) {
    let state = app.state::<AppState>();
    match action {
        "show" => crate::app::show_main(app),
        "add" => {
            crate::app::show_main(app);
            let _ = app.emit("global-action", "add");
        }
        "pause_all" => {
            for t in state.manager.list().iter().filter(|t| t.status.is_active()) {
                state.manager.pause(&t.id);
            }
        }
        "resume_all" => {
            for t in state.manager.list().iter().filter(|t| t.status == nova_app_core::manager::Status::Paused) {
                state.manager.resume(&t.id);
            }
        }
        _ => {}
    }
}

/// Registers the shortcuts with the system (replacing the previous set) and remembers how each one went, so the
/// settings page can say which are taken by another program.
pub(crate) fn apply_hotkeys(app: &AppHandle, hotkeys: &GlobalHotkeys) {
    let gs = app.global_shortcut();
    let _ = gs.unregister_all();
    let mut status = Vec::new();
    for (action, accelerator) in hotkeys.active() {
        let result = accelerator.parse::<Shortcut>().map_err(|e| e.to_string()).and_then(|sc| {
            gs.on_shortcut(sc, move |app, _shortcut, event| {
                if event.state == ShortcutState::Pressed {
                    run_action(app, action);
                }
            })
            .map_err(|e| e.to_string())
        });
        status.push(HotkeyStatus { action: action.to_string(), accelerator, ok: result.is_ok(), error: result.err() });
    }
    if let Ok(mut s) = app.state::<AppState>().hotkey_status.lock() {
        *s = status;
    }
}

#[derive(Serialize)]
pub(crate) struct HotkeysView {
    supported: bool,
    items: Vec<HotkeyStatus>,
}

#[tauri::command]
pub(crate) fn hotkeys_status(state: State<'_, AppState>) -> HotkeysView {
    HotkeysView { supported: true, items: state.hotkey_status.lock().map(|s| s.clone()).unwrap_or_default() }
}
