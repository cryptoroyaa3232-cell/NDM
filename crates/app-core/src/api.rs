//! One entry point for the UI: `Core::invoke("add_file", {...})`.
//!
//! The web UI of the desktop app talks to its backend by command name and JSON arguments. Android runs the same UI
//! inside a WebView, so it needs the same commands without Tauri; this is that command layer. It owns nothing the
//! queue does not already own, it only decodes arguments, calls the `Manager` and encodes the answer.

use crate::analyze::{Analysis, analyze};
use crate::error::AppError;
use crate::grabs::Grabs;
use crate::manager::{Env, EventSink, Manager, Task};
use crate::proxy_secret::ProxyCredentials;
use crate::settings::Settings;
use crate::tools::{ToolPaths, build_engine};
use nova_download_core::{CancellationToken, Downloader, DownloaderConfig, ProxyAuth};
use nova_media_engine::DownloadPlan;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

pub struct Core {
    env: Env,
    manager: Manager,
    settings_path: PathBuf,
    default_dir: PathBuf,
    analyzing: Mutex<Option<CancellationToken>>,
    grabs: Grabs,
    /// Nova AI: independent of the download engine; it makes no request without a key.
    ai: nova_ai::Ai,
    /// The proxy password: never in the settings file, never in `get_settings`.
    proxy: Arc<ProxyCredentials>,
    /// Plans this core produced for the page: `add_media` accepts nothing else (see [`MAX_ISSUED_PLANS`]).
    issued: Mutex<VecDeque<DownloadPlan>>,
}

/// How many recently issued plans are remembered. A plan is a few kilobytes; a long playlist holds one per option.
const MAX_ISSUED_PLANS: usize = 2048;

#[derive(Deserialize)]
struct MediaRequest {
    source_url: String,
    title: String,
    plan: DownloadPlan,
}

fn args<T: for<'de> Deserialize<'de>>(v: Value) -> Result<T, AppError> {
    serde_json::from_value(v).map_err(|e| AppError::other("bad_arguments", e.to_string()))
}

fn out<T: serde::Serialize>(v: T) -> Result<Value, AppError> {
    serde_json::to_value(v).map_err(|e| AppError::other("encode_failed", e.to_string()))
}

impl Core {
    /// Proxy credentials live in memory only until the app supplies a secure store with
    /// [`Core::with_proxy_credentials`]; they are never written to the settings file.
    pub fn new(env: Env, manager: Manager, settings_path: PathBuf, default_dir: PathBuf) -> Self {
        Self::with_proxy(env, manager, settings_path, default_dir, ProxyCredentials::in_memory())
    }

    fn with_proxy(
        env: Env,
        manager: Manager,
        settings_path: PathBuf,
        default_dir: PathBuf,
        proxy: Arc<ProxyCredentials>,
    ) -> Self {
        let grabs = Grabs::new(manager.runtime());
        let downloader = Arc::clone(&env.downloader);
        let ai = nova_ai::Ai::new(
            Arc::new(move || downloader.ai_http_client().unwrap_or_else(|_| downloader.http_client())),
            None,
        );
        // A failed attach only means no credentials are sent; the proxy address itself still applies.
        let _ = proxy.attach(&env.downloader);
        Self {
            env,
            manager,
            settings_path,
            default_dir,
            analyzing: Mutex::new(None),
            grabs,
            ai,
            proxy,
            issued: Mutex::new(VecDeque::new()),
        }
    }

    /// Uses the app's secure store for the proxy password (Windows Credential Manager, say).
    pub fn with_proxy_credentials(mut self, proxy: Arc<ProxyCredentials>) -> Self {
        let _ = proxy.attach(&self.env.downloader);
        self.proxy = proxy;
        self
    }

    /// Builds the whole backend the way the desktop app does at start-up, for apps without their own set-up code.
    /// Downloads run on `runtime`, whichever thread calls in.
    pub fn start(
        data_dir: PathBuf,
        default_downloads: PathBuf,
        tools: &ToolPaths,
        runtime: tokio::runtime::Handle,
        sink: Arc<dyn EventSink>,
        config: DownloaderConfig,
    ) -> Result<Self, AppError> {
        Self::start_with_proxy(data_dir, default_downloads, tools, runtime, sink, config, ProxyCredentials::in_memory())
    }

    /// Like [`Core::start`] with the app's own proxy credential store.
    pub fn start_with_proxy(
        data_dir: PathBuf,
        default_downloads: PathBuf,
        tools: &ToolPaths,
        runtime: tokio::runtime::Handle,
        sink: Arc<dyn EventSink>,
        config: DownloaderConfig,
        proxy: Arc<ProxyCredentials>,
    ) -> Result<Self, AppError> {
        std::fs::create_dir_all(&data_dir)?;
        let settings_path = data_dir.join("settings.json");
        // A password left in the file by an older version is moved out before the settings are read.
        proxy.migrate_file(&settings_path);
        let settings = Settings::load(&settings_path);
        let downloader =
            Arc::new(Downloader::new(config).map_err(|e| AppError::other("engine_failed", e.to_string()))?);
        let _ = proxy.attach(&downloader);
        downloader.set_rate_limit(u64::from(settings.speed_limit_kbps) * 1024);
        // A proxy that no longer parses must not stop the app from starting.
        let _ = downloader.set_network(Some(&settings.proxy), Some(&settings.user_agent));
        let _ =
            downloader.set_timeouts(u64::from(settings.connect_timeout_secs), u64::from(settings.read_timeout_secs));
        let engine = Arc::new(build_engine(Arc::clone(&downloader), tools));
        let env = Env { downloader, engine: Arc::new(RwLock::new(engine)), settings: Arc::new(RwLock::new(settings)) };
        let manager =
            Manager::with_handle(env.clone(), sink, data_dir.join("tasks.json"), default_downloads.clone(), runtime);
        Ok(Self::with_proxy(env, manager, settings_path, default_downloads, proxy))
    }

    pub fn manager(&self) -> &Manager {
        &self.manager
    }

    fn settings_view(&self) -> Value {
        let settings = self.env.settings.read().map(|s| s.clone()).unwrap_or_default();
        let effective = settings.download_dir.clone().unwrap_or_else(|| self.default_dir.clone());
        let mut v = serde_json::to_value(&settings).unwrap_or_else(|_| json!({}));
        if let Value::Object(map) = &mut v {
            map.insert("effective_download_dir".into(), json!(effective));
            // Only whether a password is stored; the value never leaves the secure store.
            map.insert("proxy_credentials".into(), json!(self.proxy.status(&settings)));
        }
        v
    }

    fn save_settings(&self, settings: Settings) -> Result<Value, AppError> {
        let old = self.env.settings.read().map(|s| s.clone()).unwrap_or_default();
        // Credentials, network settings and the file change together or not at all.
        let clean = self.proxy.commit(&self.env.downloader, &old, settings, &self.settings_path)?;
        self.manager.set_max_concurrent(clean.max_concurrent as usize);
        self.env.downloader.set_rate_limit(u64::from(clean.speed_limit_kbps) * 1024);
        if let Ok(mut s) = self.env.settings.write() {
            *s = clean;
        }
        Ok(self.settings_view())
    }

    /// Remembers every plan of an analysis so that `add_media` can tell the page's choice from a forged plan.
    fn remember_plans(&self, analysis: &Analysis) {
        let Analysis::Media { info } = analysis else { return };
        let Ok(mut issued) = self.issued.lock() else { return };
        for plan in info.items.iter().flat_map(|i| i.options.iter().map(|o| &o.plan)) {
            if !issued.contains(plan) {
                issued.push_back(plan.clone());
            }
        }
        while issued.len() > MAX_ISSUED_PLANS {
            issued.pop_front();
        }
    }

    /// A plan is acceptable if this core issued it, or it already belongs to a media task (a retry).
    fn plan_is_known(&self, plan: &DownloadPlan) -> bool {
        if self.issued.lock().is_ok_and(|i| i.iter().any(|p| same_plan(p, plan))) {
            return true;
        }
        self.manager
            .list()
            .iter()
            .any(|t| matches!(&t.job, crate::manager::Job::Media { plan: p } if same_plan(p, plan)))
    }

    /// What this device can do with media: FFmpeg/FFprobe (needed to check and merge every download), yt-dlp
    /// (generic and YouTube-class sites) and which site adapters are usable with them.
    async fn tools_status(&self) -> Value {
        let engine = self.env.engine.read().map(|e| Arc::clone(&e)).ok();
        let Some(engine) = engine else {
            return json!({ "ffmpeg": null, "ffmpeg_error": "engine unavailable", "ytdlp": null, "ffmpeg_found": false,
                "ytdlp_found": false, "deno_found": false, "can_install_ffmpeg": false, "adapters": [] });
        };
        let (ffmpeg, ffmpeg_error) = match engine.tools().check(&CancellationToken::new()).await {
            Ok(v) => (Some(v), None),
            Err(e) => (None, Some(e.to_string())),
        };
        let ffmpeg_ok = ffmpeg.is_some();
        let ytdlp_ok = engine.has_ytdlp();
        let adapters: Vec<Value> = engine
            .registry()
            .list()
            .into_iter()
            .map(|(id, version, status)| {
                // A site is usable only with the tools it needs: every download is checked with FFprobe, and the
                // generic extractor is yt-dlp itself.
                let usable = ffmpeg_ok && (id != "generic-ytdlp" || ytdlp_ok);
                json!({ "id": id, "version": version, "status": format!("{status:?}"), "usable": usable })
            })
            .collect();
        json!({
            "ffmpeg": ffmpeg, "ffmpeg_error": ffmpeg_error, "ytdlp": null, "ffmpeg_found": ffmpeg_ok,
            "ytdlp_found": ytdlp_ok, "deno_found": false, "can_install_ffmpeg": false, "adapters": adapters
        })
    }

    /// Runs one UI command. Unknown names are an error the UI can show, never a panic.
    pub async fn invoke(&self, cmd: &str, a: Value) -> Result<Value, AppError> {
        if crate::ai_bridge::is_ai(cmd) {
            // The key (when there is one) was added by the phone side from its secure store; it is used for this
            // call only and is not kept here.
            if let Some(v) = crate::ai_bridge::command(&self.ai, cmd, a).await {
                return Ok(v);
            }
            return Err(AppError::other("unknown_command", format!("unknown command: {cmd}")));
        }
        match cmd {
            "analyze_link" => {
                #[derive(Deserialize)]
                struct A {
                    url: String,
                }
                let A { url } = args(a)?;
                let token = CancellationToken::new();
                if let Ok(mut slot) = self.analyzing.lock()
                    && let Some(old) = slot.replace(token.clone())
                {
                    old.cancel();
                }
                let analysis = analyze(&self.env, &url, &token).await?;
                self.remember_plans(&analysis);
                out(analysis)
            }
            "cancel_analyze" => {
                if let Ok(mut slot) = self.analyzing.lock()
                    && let Some(t) = slot.take()
                {
                    t.cancel();
                }
                Ok(Value::Null)
            }
            "add_file" => {
                #[derive(Deserialize)]
                struct A {
                    url: String,
                    name: String,
                    #[serde(default)]
                    dir: Option<String>,
                    #[serde(default)]
                    multi: Option<bool>,
                }
                let A { url, name, dir, multi } = args(a)?;
                let dir = dir.filter(|d| !d.trim().is_empty()).map(std::path::PathBuf::from);
                match (dir, multi) {
                    (None, None) => out(self.manager.add_file(url, name)?),
                    (dir, multi) => out(self.manager.add_file_choice(url, name, dir, multi)?),
                }
            }
            "add_media" => {
                #[derive(Deserialize)]
                struct A {
                    items: Vec<MediaRequest>,
                }
                let A { items } = args(a)?;
                // The page can only pick among plans this core made for it; it cannot write one.
                if let Some(bad) = items.iter().find(|i| !self.plan_is_known(&i.plan)) {
                    let _ = bad;
                    return Err(AppError::other(
                        "plan_not_issued",
                        "this download option is not one the app offered; analyze the link again",
                    ));
                }
                let ids: Result<Vec<String>, AppError> =
                    items.into_iter().map(|i| self.manager.add_media(i.source_url, i.title, i.plan)).collect();
                out(ids?)
            }
            "set_routes" => {
                #[derive(Deserialize)]
                struct A {
                    plan: crate::multi::Plan,
                }
                let A { plan } = args(a)?;
                self.manager.set_routes(plan)?;
                Ok(Value::Null)
            }
            "route_usage" => out(self.manager.route_usage()),
            "multi_status" => {
                #[derive(Deserialize)]
                struct A {
                    id: String,
                }
                let A { id } = args(a)?;
                self.manager.multi_status(&id)
            }
            "set_task_multi" => {
                #[derive(Deserialize)]
                struct A {
                    id: String,
                    on: bool,
                }
                let A { id, on } = args(a)?;
                self.manager.set_task_multi(&id, on);
                Ok(Value::Null)
            }
            "list_tasks" => out::<Vec<Task>>(self.manager.list()),
            "pause_task" | "resume_task" | "cancel_task" => {
                #[derive(Deserialize)]
                struct A {
                    id: String,
                }
                let A { id } = args(a)?;
                match cmd {
                    "pause_task" => self.manager.pause(&id),
                    "resume_task" => self.manager.resume(&id),
                    _ => self.manager.cancel(&id),
                }
                Ok(Value::Null)
            }
            "remove_task" => {
                #[derive(Deserialize)]
                struct A {
                    id: String,
                    #[serde(default)]
                    delete_file: bool,
                }
                let A { id, delete_file } = args(a)?;
                self.manager.remove(&id, delete_file);
                Ok(Value::Null)
            }
            "find_duplicates" => {
                #[derive(Deserialize)]
                struct A {
                    url: String,
                    #[serde(default)]
                    name: Option<String>,
                    #[serde(default)]
                    size: Option<u64>,
                }
                let A { url, name, size } = args(a)?;
                out(self.manager.find_duplicates(&url, name.as_deref(), size, None))
            }
            "resume_interrupted" => out(self.manager.resume_interrupted()),
            "get_settings" => Ok(self.settings_view()),
            "save_settings" => {
                #[derive(Deserialize)]
                struct A {
                    settings: Settings,
                }
                let A { settings } = args(a)?;
                self.save_settings(settings)
            }
            "clear_proxy_credentials" => {
                let settings = self.env.settings.read().map(|s| s.clone()).unwrap_or_default();
                self.proxy.clear(&self.env.downloader, &settings)?;
                Ok(self.settings_view())
            }
            // Android: Kotlin keeps the encrypted copy in the Keystore and hands it back at start.
            "proxy_credentials_restore" => {
                #[derive(Deserialize)]
                struct A {
                    username: String,
                    password: String,
                    /// The proxy address (without credentials) the phone saved them for.
                    #[serde(default)]
                    endpoint: Option<String>,
                }
                let A { username, password, endpoint } = args(a)?;
                let settings = self.env.settings.read().map(|s| s.clone()).unwrap_or_default();
                self.proxy.restore(
                    &self.env.downloader,
                    &settings,
                    &ProxyAuth { username, password },
                    endpoint.as_deref(),
                )?;
                Ok(self.settings_view())
            }
            "tools_status" => Ok(self.tools_status().await),
            // Desktop-only features answer with "nothing here" so the shared UI keeps working.
            "get_autostart" => Ok(json!(false)),
            "add_torrent" => {
                #[derive(Deserialize)]
                struct A {
                    source: String,
                }
                let A { source } = args(a)?;
                out(self.manager.add_torrent(&source).await?)
            }
            "grab_start" => {
                #[derive(Deserialize)]
                struct A {
                    options: nova_site_grabber::GrabOptions,
                }
                let A { options } = args(a)?;
                out(self.grabs.start(Arc::clone(&self.env.downloader), options)?)
            }
            "grab_status" | "grab_files" | "grab_cancel" | "grab_forget" => {
                #[derive(Deserialize)]
                struct A {
                    id: String,
                }
                let A { id } = args(a)?;
                match cmd {
                    "grab_status" => out(self.grabs.status(&id)),
                    "grab_files" => out(self.grabs.files(&id).unwrap_or_default()),
                    "grab_cancel" => {
                        self.grabs.cancel(&id);
                        Ok(Value::Null)
                    }
                    _ => {
                        self.grabs.forget(&id);
                        Ok(Value::Null)
                    }
                }
            }
            "grab_queue" => {
                #[derive(Deserialize)]
                struct A {
                    id: String,
                    indexes: Vec<usize>,
                    #[serde(default)]
                    subfolder: bool,
                }
                let A { id, indexes, subfolder } = args(a)?;
                let all = self.grabs.files(&id).unwrap_or_default();
                let chosen: Vec<_> = indexes.into_iter().filter_map(|i| all.get(i).cloned()).collect();
                let site = if subfolder { self.grabs.site(&id) } else { None };
                out(self.manager.queue_found(chosen, site.as_deref()))
            }
            "app_features" => Ok(json!({
                "torrent": crate::torrent::AVAILABLE, "grabber": true,
                "global_hotkeys": false, "progress_window": false
            })),
            "hotkeys_status" => Ok(json!({ "supported": false, "items": [] })),
            other => Err(AppError::other("unsupported", format!("command '{other}' is not available on this device"))),
        }
    }
}

/// Equal plans, allowing the duration (the one floating-point field) to differ by less than a millisecond: it travels
/// to the page as text and back, and the last bit may not survive that.
fn same_plan(a: &DownloadPlan, b: &DownloadPlan) -> bool {
    let duration = match (a.expected_duration, b.expected_duration) {
        (Some(x), Some(y)) => (x - y).abs() < 1e-3,
        (x, y) => x.is_none() && y.is_none(),
    };
    duration && a.title == b.title && a.streams == b.streams && a.output_ext == b.output_ext && a.mux == b.mux
}

#[cfg(test)]
mod plan_tests {
    use super::same_plan;
    use nova_media_engine::DownloadPlan;
    use serde_json::json;

    fn plan(url: &str, duration: serde_json::Value) -> DownloadPlan {
        serde_json::from_value(json!({
            "title": "t", "output_ext": "mp4", "expected_duration": duration, "mux": { "allow_reencode": false },
            "streams": [{ "role": "Muxed", "source": { "Hls": { "playlist_url": url } }, "headers": [], "ext": "mp4",
                          "expect_video": true, "expect_audio": true, "est_size": null }]
        }))
        .unwrap()
    }

    #[test]
    fn the_last_bit_of_the_duration_does_not_matter_but_everything_else_does() {
        let a = plan("https://e.com/a.m3u8", json!(3600.1234567));
        assert!(same_plan(&a, &plan("https://e.com/a.m3u8", json!(3600.1234567000005))));
        assert!(!same_plan(&a, &plan("https://e.com/a.m3u8", json!(3601.0))));
        assert!(!same_plan(&a, &plan("https://e.com/a.m3u8", json!(null))));
        assert!(!same_plan(&a, &plan("https://evil.example/a.m3u8", json!(3600.1234567))));
        assert!(same_plan(&plan("https://e.com/a", json!(null)), &plan("https://e.com/a", json!(null))));
    }
}
