//! Tauri glue: commands the UI calls and events it listens to.

use crate::analyze::{Analysis, analyze};
use crate::error::AppError;
use crate::manager::{Env, EventSink, Manager, Task};
use crate::settings::Settings;
use crate::tools::{self, ToolPaths};
use nova_download_core::{CancellationToken, Downloader, DownloaderConfig};
use nova_media_engine::DownloadPlan;
use nova_ytdlp_bridge::YtDlp;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager as _, State, WindowEvent};
use tauri_plugin_autostart::ManagerExt as _;
use tauri_plugin_opener::OpenerExt;

struct TauriSink(AppHandle);

impl EventSink for TauriSink {
    fn updated(&self, task: &Task) {
        let _ = self.0.emit("task-updated", task);
    }
    fn removed(&self, id: &str) {
        let _ = self.0.emit("task-removed", id);
    }
}

pub(crate) struct AppState {
    pub(crate) env: Env,
    pub(crate) manager: Manager,
    pub(crate) data_dir: PathBuf,
    pub(crate) resource_dir: Option<PathBuf>,
    settings_path: PathBuf,
    analyzing: Mutex<Option<CancellationToken>>,
    pub(crate) handoffs: crate::handoff::Handoffs,
    pub(crate) grabs: nova_app_core::grabs::Grabs,
    pub(crate) hotkey_status: Mutex<Vec<nova_app_core::hotkeys::HotkeyStatus>>,
    pub(crate) ai: crate::ai::AiState,
    /// The proxy password: Windows Credential Manager, never the settings file.
    pub(crate) proxy: Arc<nova_app_core::proxy_secret::ProxyCredentials>,
}

pub(crate) type CmdResult<T> = Result<T, AppError>;

#[tauri::command]
async fn analyze_link(state: State<'_, AppState>, url: String) -> CmdResult<Analysis> {
    let token = CancellationToken::new();
    if let Ok(mut slot) = state.analyzing.lock()
        && let Some(old) = slot.replace(token.clone())
    {
        old.cancel();
    }
    analyze(&state.env, &url, &token).await
}

#[tauri::command]
fn cancel_analyze(state: State<'_, AppState>) {
    if let Ok(mut slot) = state.analyzing.lock()
        && let Some(t) = slot.take()
    {
        t.cancel();
    }
}

/// What the person already has of a download they are about to add; the page asks before adding it again.
#[tauri::command]
fn find_duplicates(
    state: State<'_, AppState>,
    url: String,
    name: Option<String>,
    size: Option<u64>,
    dir: Option<String>,
) -> Vec<nova_app_core::manager::Duplicate> {
    let mut found =
        state.manager.find_duplicates(&url, name.as_deref(), size, dir.as_deref().map(std::path::Path::new));
    found.retain(|d| !d.file_is_gone());
    found
}

#[tauri::command]
fn add_file(state: State<'_, AppState>, url: String, name: String, dir: Option<String>) -> CmdResult<String> {
    match dir.filter(|d| !d.trim().is_empty()) {
        Some(d) => state.manager.add_file_to(url, name, d.into()),
        None => state.manager.add_file(url, name),
    }
}

#[derive(Deserialize)]
struct MediaRequest {
    source_url: String,
    title: String,
    plan: DownloadPlan,
}

#[tauri::command]
fn add_media(state: State<'_, AppState>, items: Vec<MediaRequest>) -> CmdResult<Vec<String>> {
    items.into_iter().map(|i| state.manager.add_media(i.source_url, i.title, i.plan)).collect()
}

#[tauri::command]
fn list_tasks(state: State<'_, AppState>) -> Vec<Task> {
    state.manager.list()
}

#[tauri::command]
fn pause_task(state: State<'_, AppState>, id: String) {
    state.manager.pause(&id);
}

#[tauri::command]
fn resume_task(state: State<'_, AppState>, id: String) {
    state.manager.resume(&id);
}

#[tauri::command]
fn cancel_task(state: State<'_, AppState>, id: String) {
    state.manager.cancel(&id);
}

#[tauri::command]
fn remove_task(state: State<'_, AppState>, id: String, delete_file: bool) {
    state.manager.remove(&id, delete_file);
}

/// The UI passes task ids, never paths, so it cannot ask the shell to open arbitrary files.
#[tauri::command]
fn reveal_task(app: AppHandle, state: State<'_, AppState>, id: String) -> CmdResult<()> {
    let task = state.manager.task(&id).ok_or_else(|| AppError::other("not_found", "task not found"))?;
    app.opener().reveal_item_in_dir(&task.dest).map_err(|e| AppError::other("open_failed", e.to_string()))
}

#[tauri::command]
fn open_task(app: AppHandle, state: State<'_, AppState>, id: String, allow_risky: Option<bool>) -> CmdResult<()> {
    let task = state.manager.task(&id).ok_or_else(|| AppError::other("not_found", "task not found"))?;
    if task.status != crate::manager::Status::Done {
        return Err(AppError::other("not_ready", "the file is not finished yet"));
    }
    // A downloaded program must never start by a stray double-click: the UI asks first.
    let name = task.dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if crate::settings::is_risky_extension(&name) && allow_risky != Some(true) {
        return Err(AppError::other("risky_file", "this file can run code; confirm before opening it"));
    }
    app.opener()
        .open_path(task.dest.to_string_lossy(), None::<&str>)
        .map_err(|e| AppError::other("open_failed", e.to_string()))
}

#[tauri::command]
fn resume_interrupted(state: State<'_, AppState>) -> usize {
    state.manager.resume_interrupted()
}

/// Command line for a power action, per platform. Fixed arguments only.
pub fn power_command(action: &str) -> Option<(&'static str, Vec<&'static str>)> {
    match (action, cfg!(windows)) {
        ("shutdown", true) => Some(("shutdown", vec!["/s", "/t", "10"])),
        ("hibernate", true) => Some(("shutdown", vec!["/h"])),
        ("shutdown", false) if cfg!(target_os = "linux") => Some(("systemctl", vec!["poweroff"])),
        ("hibernate", false) if cfg!(target_os = "linux") => Some(("systemctl", vec!["hibernate"])),
        _ => None,
    }
}

/// What to do when the queue is finished: quit Nova, or power the computer down.
#[tauri::command]
fn power_action(app: AppHandle, action: String) -> CmdResult<()> {
    if action == "exit" {
        app.exit(0);
        return Ok(());
    }
    let (program, args) =
        power_command(&action).ok_or_else(|| AppError::other("unsupported", "this action is not available here"))?;
    std::process::Command::new(program)
        .args(args)
        .spawn()
        .map(|_| ())
        .map_err(|e| AppError::other("power_failed", e.to_string()))
}

#[tauri::command]
fn get_autostart(app: AppHandle) -> bool {
    app.autolaunch().is_enabled().unwrap_or(false)
}

#[tauri::command]
fn set_autostart(app: AppHandle, enabled: bool) -> CmdResult<()> {
    let launcher = app.autolaunch();
    let result = if enabled { launcher.enable() } else { launcher.disable() };
    result.map_err(|e| AppError::other("autostart_failed", e.to_string()))
}

#[derive(Serialize)]
struct SettingsView {
    #[serde(flatten)]
    settings: Settings,
    effective_download_dir: PathBuf,
    /// `saved`, `none`, `needs_reentry` or `unavailable`. The password itself never leaves the credential store.
    proxy_credentials: &'static str,
}

fn view(state: &AppState) -> SettingsView {
    let settings = state.env.settings.read().map(|s| s.clone()).unwrap_or_default();
    let effective = settings.download_dir.clone().unwrap_or_else(|| default_dir(state));
    let proxy_credentials = state.proxy.status(&settings);
    SettingsView { settings, effective_download_dir: effective, proxy_credentials }
}

fn default_dir(state: &AppState) -> PathBuf {
    state.data_dir.join("..").join("Nova Downloads")
}

#[tauri::command]
fn get_settings(state: State<'_, AppState>) -> SettingsView {
    view(&state)
}

#[tauri::command]
fn save_settings(app: AppHandle, state: State<'_, AppState>, settings: Settings) -> CmdResult<SettingsView> {
    let old = state.env.settings.read().map(|s| s.clone()).unwrap_or_default();
    // A password typed into the proxy address goes to the credential store, not the file. Proxy, timeouts, the
    // credential and the file change together or not at all.
    let clean = state.proxy.commit(&state.env.downloader, &old, settings, &state.settings_path)?;
    // The extension reads these rules through the native host.
    let _ = crate::handoff::publish_config(&state.data_dir, &clean.browser);
    state.manager.set_max_concurrent(clean.max_concurrent as usize);
    state.env.downloader.set_rate_limit(u64::from(clean.speed_limit_kbps) * 1024);
    let hotkeys = clean.global_hotkeys.clone();
    if let Ok(mut s) = state.env.settings.write() {
        *s = clean;
    }
    crate::extras::apply_hotkeys(&app, &hotkeys);
    let _ = app.emit("settings-changed", ());
    Ok(view(&state))
}

/// Removes the stored proxy password and keeps the proxy address.
#[tauri::command]
fn clear_proxy_credentials(state: State<'_, AppState>) -> CmdResult<SettingsView> {
    let settings = state.env.settings.read().map(|s| s.clone()).unwrap_or_default();
    state.proxy.clear(&state.env.downloader, &settings)?;
    Ok(view(&state))
}

#[derive(Serialize)]
struct ToolsStatus {
    ffmpeg: Option<String>,
    ffmpeg_error: Option<String>,
    ytdlp: Option<String>,
    /// The tool files exist on disk (a version string can still be missing if they fail to start).
    ffmpeg_found: bool,
    ytdlp_found: bool,
    deno_found: bool,
    /// This platform can download FFmpeg itself (Windows); elsewhere use the package manager.
    can_install_ffmpeg: bool,
    adapters: Vec<AdapterView>,
}

#[derive(Serialize)]
struct AdapterView {
    id: String,
    version: String,
    status: String,
}

fn current_paths(state: &AppState) -> ToolPaths {
    tools::resolve(state.resource_dir.as_deref(), &state.data_dir)
}

#[tauri::command]
async fn tools_status(state: State<'_, AppState>) -> CmdResult<ToolsStatus> {
    let paths = current_paths(&state);
    let token = CancellationToken::new();
    let engine = state.env.engine.read().map(|e| Arc::clone(&e)).map_err(|_| AppError::other("internal", "lock"))?;
    let (ffmpeg, ffmpeg_error) = match engine.tools().check(&token).await {
        Ok(v) => (Some(v), None),
        Err(e) => (None, Some(e.to_string())),
    };
    let ytdlp = match paths.ytdlp.as_ref().and_then(|p| YtDlp::new(tools::bridge_config(p, &paths)).ok()) {
        Some(y) => y.version(&token).await.ok(),
        None => None,
    };
    let adapters = engine
        .registry()
        .list()
        .into_iter()
        .map(|(id, version, status)| AdapterView {
            id: id.into(),
            version: version.into(),
            status: format!("{status:?}"),
        })
        .collect();
    Ok(ToolsStatus {
        ffmpeg,
        ffmpeg_error,
        ytdlp,
        ffmpeg_found: paths.has_ffmpeg(),
        ytdlp_found: paths.has_ytdlp(),
        deno_found: paths.has_deno(),
        can_install_ffmpeg: cfg!(windows),
        adapters,
    })
}

#[tauri::command]
async fn update_ytdlp(state: State<'_, AppState>) -> CmdResult<String> {
    let base = "https://github.com/yt-dlp/yt-dlp/releases/latest/download";
    tools::update_ytdlp(&state.env.downloader, &state.data_dir, base, &CancellationToken::new()).await?;
    let paths = current_paths(&state);
    let engine = Arc::new(tools::build_engine(Arc::clone(&state.env.downloader), &paths));
    if let Ok(mut slot) = state.env.engine.write() {
        *slot = engine;
    }
    let version = match paths.ytdlp.as_ref().and_then(|p| YtDlp::new(tools::bridge_config(p, &paths)).ok()) {
        Some(y) => y.version(&CancellationToken::new()).await.unwrap_or_default(),
        None => String::new(),
    };
    Ok(version)
}

#[derive(Serialize, Clone)]
struct ToolProgress {
    tool: &'static str,
    downloaded: u64,
    total: Option<u64>,
}

fn rebuild_engine(state: &AppState) {
    let paths = current_paths(state);
    let engine = Arc::new(tools::build_engine(Arc::clone(&state.env.downloader), &paths));
    if let Ok(mut slot) = state.env.engine.write() {
        *slot = engine;
    }
}

/// Downloads whatever of FFmpeg / yt-dlp is missing, verifying checksums, and
/// reports progress through `tools-progress` events.
#[tauri::command]
async fn install_tools(app: AppHandle, state: State<'_, AppState>) -> CmdResult<()> {
    let paths = current_paths(&state);
    let cancel = CancellationToken::new();
    let progress = |tool: &'static str| -> nova_download_core::ProgressFn {
        let app = app.clone();
        Arc::new(move |p| {
            let _ = app.emit("tools-progress", ToolProgress { tool, downloaded: p.downloaded, total: p.total });
        })
    };
    if !paths.has_ytdlp() {
        let base = "https://github.com/yt-dlp/yt-dlp/releases/latest/download";
        tools::update_ytdlp_with(&state.env.downloader, &state.data_dir, base, &cancel, Some(progress("ytdlp")))
            .await?;
        rebuild_engine(&state);
    }
    if !paths.has_ffmpeg() {
        if !cfg!(windows) {
            return Err(AppError::other(
                "install_unsupported",
                "FFmpeg must be installed with your system package manager (for example: sudo apt install ffmpeg)",
            ));
        }
        tools::install_ffmpeg(
            &state.env.downloader,
            &state.data_dir,
            tools::FFMPEG_BASE,
            tools::FFMPEG_ARCHIVE,
            &cancel,
            Some(progress("ffmpeg")),
        )
        .await?;
        rebuild_engine(&state);
    }
    if !paths.has_deno() && cfg!(windows) {
        // Best effort: without Deno, YouTube may offer fewer formats, but nothing else breaks.
        if tools::install_deno(
            &state.env.downloader,
            &state.data_dir,
            tools::DENO_BASE,
            tools::DENO_ARCHIVE,
            &cancel,
            Some(progress("deno")),
        )
        .await
        .is_ok()
        {
            rebuild_engine(&state);
        }
    }
    Ok(())
}

/// The window may only show the app's own bundled files. Anything else (a
/// dropped link, a redirect, a script-set location) is refused, so a page
/// from the internet can never get hold of the command bridge.
pub fn is_allowed_navigation(url: &url::Url) -> bool {
    match url.scheme() {
        "tauri" | "about" => true,
        "http" | "https" => url.host_str() == Some("tauri.localhost"),
        _ => false,
    }
}

fn navigation_guard<R: tauri::Runtime>() -> tauri::plugin::TauriPlugin<R> {
    tauri::plugin::Builder::new("nova-navigation-guard")
        .on_navigation(|_webview, url| cfg!(debug_assertions) || is_allowed_navigation(url))
        .build()
}

pub(crate) fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

fn build_tray(app: &tauri::App, fa: bool) -> tauri::Result<()> {
    let (show_l, pause_l, quit_l) = if fa {
        ("نمایش Nova", "توقف همهٔ دانلودها", "خروج")
    } else {
        ("Show Nova", "Stop all downloads", "Quit")
    };
    let show = MenuItem::with_id(app, "show", show_l, true, None::<&str>)?;
    let pause = MenuItem::with_id(app, "pause", pause_l, true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", quit_l, true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &pause, &quit])?;
    let mut tray = TrayIconBuilder::with_id("nova")
        .tooltip("Nova download manager")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => show_main(app),
            "pause" => {
                let state = app.state::<AppState>();
                for t in state.manager.list().iter().filter(|t| t.status.is_active()) {
                    state.manager.pause(&t.id);
                }
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

/// What WebView2 is started with for `--no-gpu`: the windows are then drawn by the processor. For a computer whose
/// display driver stalls, and to find out whether it does. The other switches are wry's own defaults, which giving any
/// list replaces. `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` cannot be used instead: wry's explicit list overrides it.
const NO_GPU_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
     --autoplay-policy=no-user-gesture-required --disable-gpu";

/// Every window must be given the same list: they share one WebView2 data folder, which refuses a second one.
pub(crate) fn browser_args(mut command_line: impl Iterator<Item = String>) -> Option<&'static str> {
    command_line.any(|a| a == "--no-gpu").then_some(NO_GPU_ARGS)
}

fn context() -> tauri::Context<tauri::Wry> {
    let mut context = tauri::generate_context!();
    if let Some(list) = browser_args(std::env::args()) {
        for window in &mut context.config_mut().app.windows {
            window.additional_browser_args = Some(list.into());
        }
    }
    context
}

pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()))
        .init();
    nova_download_core::init_tls();

    tauri::Builder::default()
        // A second launch (or the Windows start-up entry) focuses the running window
        // instead of starting another process that would fight over tasks.json.
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            // A request from the browser extension must not pop the window up by itself:
            // the inbox poller shows the question only when one is needed.
            if !args.iter().any(|a| a == "--handoff") {
                show_main(app);
            }
        }))
        .plugin(navigation_guard())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--minimized"]),
        ))
        .on_window_event(|window, event| {
            // With "keep running in the tray" the main window only hides; progress windows simply close.
            if window.label() == "main"
                && let WindowEvent::CloseRequested { api, .. } = event
            {
                let keep = window.app_handle().state::<AppState>().env.settings().close_to_tray;
                if keep {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .setup(|app| {
            let handle = app.handle().clone();
            let data_dir = handle.path().app_data_dir()?;
            std::fs::create_dir_all(&data_dir)?;
            let resource_dir = handle.path().resource_dir().ok();
            let settings_path = data_dir.join("settings.json");
            // Windows Credential Manager holds the proxy password. Without it nothing can be saved (never to a file).
            #[cfg(windows)]
            let vault: Arc<dyn nova_app_core::proxy_secret::ProxyVault> =
                match nova_app_core::proxy_secret::OsProxyVault::new() {
                    Ok(v) => Arc::new(v),
                    Err(_) => Arc::new(nova_app_core::proxy_secret::UnavailableVault),
                };
            #[cfg(not(windows))]
            let vault: Arc<dyn nova_app_core::proxy_secret::ProxyVault> =
                Arc::new(nova_app_core::proxy_secret::UnavailableVault);
            let proxy = nova_app_core::proxy_secret::ProxyCredentials::new(vault);
            // A password left in the file by an older version is moved to the store before the settings are read.
            proxy.migrate_file(&settings_path);
            let settings = Settings::load(&settings_path);

            let downloader = Arc::new(Downloader::new(DownloaderConfig::default())?);
            let _ = proxy.attach(&downloader);
            downloader.set_rate_limit(u64::from(settings.speed_limit_kbps) * 1024);
            // A proxy that no longer parses must not stop the app from starting.
            let _ = downloader.set_network(Some(&settings.proxy), Some(&settings.user_agent));
            let _ = downloader
                .set_timeouts(u64::from(settings.connect_timeout_secs), u64::from(settings.read_timeout_secs));
            let paths = tools::resolve(resource_dir.as_deref(), &data_dir);
            let engine = Arc::new(tools::build_engine(Arc::clone(&downloader), &paths));
            let env =
                Env { downloader, engine: Arc::new(RwLock::new(engine)), settings: Arc::new(RwLock::new(settings)) };

            let default_downloads = handle.path().download_dir().unwrap_or_else(|_| data_dir.clone()).join("Nova");
            // Plain commands run on the main thread, outside Tokio: give the manager Tauri's runtime explicitly.
            let runtime = tauri::async_runtime::handle().inner().clone();
            let grabs = nova_app_core::grabs::Grabs::new(runtime.clone());
            let manager = Manager::with_handle(
                env.clone(),
                Arc::new(TauriSink(handle)),
                data_dir.join("tasks.json"),
                default_downloads,
                runtime,
            );
            let fa = env.settings().language == "fa";
            let close_to_tray = env.settings().close_to_tray;
            // Browser integration: publish the rules, say where this executable is, and make sure
            // Chrome / Edge / Firefox know the host. All best effort: the app works without them.
            let _ = crate::handoff::publish_config(&data_dir, &env.settings().browser);
            let _ = crate::handoff::write_host_info(&data_dir);
            if let Some(host) = crate::browser_reg::find_host(resource_dir.as_deref()) {
                let _ = crate::browser_reg::register(&data_dir, &host);
            }
            let ai = crate::ai::make(Arc::clone(&env.downloader));
            app.manage(AppState {
                env,
                manager,
                data_dir,
                resource_dir,
                settings_path,
                analyzing: Mutex::new(None),
                handoffs: Default::default(),
                grabs,
                hotkey_status: Mutex::new(Vec::new()),
                ai,
                proxy,
            });
            let hotkeys = app.state::<AppState>().env.settings().global_hotkeys;
            crate::extras::apply_hotkeys(app.handle(), &hotkeys);
            crate::handoff::start(app.handle().clone());
            build_tray(app, fa)?;
            if close_to_tray
                && std::env::args().any(|a| a == "--minimized")
                && let Some(w) = app.get_webview_window("main")
            {
                let _ = w.hide();
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            crate::ai::ai_call,
            crate::ai::ai_key_save,
            crate::ai::ai_key_has,
            crate::ai::ai_key_delete,
            clear_proxy_credentials,
            analyze_link,
            cancel_analyze,
            add_file,
            find_duplicates,
            add_media,
            list_tasks,
            pause_task,
            resume_task,
            cancel_task,
            remove_task,
            reveal_task,
            open_task,
            get_settings,
            save_settings,
            tools_status,
            update_ytdlp,
            install_tools,
            resume_interrupted,
            power_action,
            get_autostart,
            set_autostart,
            crate::extras::add_torrent,
            crate::extras::add_torrent_path,
            crate::extras::app_features,
            crate::extras::grab_start,
            crate::extras::grab_status,
            crate::extras::grab_files,
            crate::extras::grab_cancel,
            crate::extras::grab_forget,
            crate::extras::grab_queue,
            crate::extras::open_progress_window,
            crate::extras::hotkeys_status,
            crate::handoff::handoff_accept,
            crate::handoff::handoff_dismiss,
            crate::handoff::browser_defaults,
            crate::handoff::browser_status,
            crate::handoff::browser_register,
            crate::handoff::browser_export_extension,
        ])
        .run(context())
        .expect("error while running Nova");
}

#[cfg(test)]
mod tests {
    use super::{is_allowed_navigation, power_command};

    #[test]
    fn power_actions_use_fixed_commands_only() {
        assert!(power_command("rm -rf /").is_none());
        assert!(power_command("").is_none());
        if cfg!(windows) {
            assert_eq!(power_command("shutdown").unwrap().0, "shutdown");
        } else if cfg!(target_os = "linux") {
            assert_eq!(power_command("shutdown").unwrap(), ("systemctl", vec!["poweroff"]));
        }
    }

    #[test]
    fn only_bundled_pages_may_be_navigated_to() {
        let ok = |u: &str| is_allowed_navigation(&url::Url::parse(u).unwrap());
        assert!(ok("tauri://localhost/index.html"));
        assert!(ok("http://tauri.localhost/index.html"));
        assert!(ok("https://tauri.localhost/"));
        assert!(ok("about:blank"));
        assert!(!ok("https://evil.example/"));
        assert!(!ok("https://tauri.localhost.evil.example/"));
        assert!(!ok("http://127.0.0.1:8080/"));
        assert!(!ok("file:///C:/Windows/win.ini"));
        assert!(!ok("javascript:alert(1)"));
    }
}

#[cfg(test)]
mod no_gpu_tests {
    use super::browser_args;

    #[test]
    fn the_gpu_is_only_turned_off_when_asked() {
        let line = |a: &[&str]| browser_args(a.iter().map(|s| (*s).to_owned()));
        assert_eq!(line(&["nova-desktop.exe"]), None);
        assert_eq!(line(&["nova-desktop.exe", "--minimized"]), None);
        let list = line(&["nova-desktop.exe", "--no-gpu"]).unwrap();
        assert!(list.ends_with(" --disable-gpu") && list.contains("msSmartScreenProtection"));
    }
}
