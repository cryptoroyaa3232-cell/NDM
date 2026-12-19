//! One entry point for the UI: `Core::invoke("add_file", {...})`.
//!
//! The web UI of the desktop app talks to its backend by command name and JSON arguments. Android runs the same UI
//! inside a WebView, so it needs the same commands without Tauri; this is that command layer. It owns nothing the
//! queue does not already own, it only decodes arguments, calls the `Manager` and encodes the answer.

use crate::analyze::analyze;
use crate::error::AppError;
use crate::grabs::Grabs;
use crate::manager::{Env, EventSink, Manager, Task};
use crate::settings::Settings;
use crate::tools::{ToolPaths, build_engine};
use nova_download_core::{CancellationToken, Downloader, DownloaderConfig};
use nova_media_engine::DownloadPlan;
use serde::Deserialize;
use serde_json::{Value, json};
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
}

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
    pub fn new(env: Env, manager: Manager, settings_path: PathBuf, default_dir: PathBuf) -> Self {
        let grabs = Grabs::new(manager.runtime());
        let downloader = Arc::clone(&env.downloader);
        let ai = nova_ai::Ai::new(Arc::new(move || downloader.http_client()), None);
        Self { env, manager, settings_path, default_dir, analyzing: Mutex::new(None), grabs, ai }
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
        std::fs::create_dir_all(&data_dir)?;
        let settings_path = data_dir.join("settings.json");
        let settings = Settings::load(&settings_path);
        let downloader =
            Arc::new(Downloader::new(config).map_err(|e| AppError::other("engine_failed", e.to_string()))?);
        downloader.set_rate_limit(u64::from(settings.speed_limit_kbps) * 1024);
        // A proxy that no longer parses must not stop the app from starting.
        let _ = downloader.set_network(Some(&settings.proxy), Some(&settings.user_agent));
        let _ =
            downloader.set_timeouts(u64::from(settings.connect_timeout_secs), u64::from(settings.read_timeout_secs));
        let engine = Arc::new(build_engine(Arc::clone(&downloader), tools));
        let env = Env { downloader, engine: Arc::new(RwLock::new(engine)), settings: Arc::new(RwLock::new(settings)) };
        let manager =
            Manager::with_handle(env.clone(), sink, data_dir.join("tasks.json"), default_downloads.clone(), runtime);
        Ok(Self::new(env, manager, settings_path, default_downloads))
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
        }
        v
    }

    fn save_settings(&self, settings: Settings) -> Result<Value, AppError> {
        let clean = settings.sanitized();
        self.env
            .downloader
            .set_network(Some(&clean.proxy), Some(&clean.user_agent))
            .map_err(|e| AppError::other("invalid_proxy", e.to_string()))?;
        self.env
            .downloader
            .set_timeouts(u64::from(clean.connect_timeout_secs), u64::from(clean.read_timeout_secs))
            .map_err(|e| AppError::other("invalid_network", e.to_string()))?;
        clean.save(&self.settings_path)?;
        self.manager.set_max_concurrent(clean.max_concurrent as usize);
        self.env.downloader.set_rate_limit(u64::from(clean.speed_limit_kbps) * 1024);
        if let Ok(mut s) = self.env.settings.write() {
            *s = clean;
        }
        Ok(self.settings_view())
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
                out(analyze(&self.env, &url, &token).await?)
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
                }
                let A { url, name, dir } = args(a)?;
                match dir.filter(|d| !d.trim().is_empty()) {
                    Some(d) => out(self.manager.add_file_to(url, name, d.into())?),
                    None => out(self.manager.add_file(url, name)?),
                }
            }
            "add_media" => {
                #[derive(Deserialize)]
                struct A {
                    items: Vec<MediaRequest>,
                }
                let A { items } = args(a)?;
                let ids: Result<Vec<String>, AppError> =
                    items.into_iter().map(|i| self.manager.add_media(i.source_url, i.title, i.plan)).collect();
                out(ids?)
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
            // Desktop-only features answer with "nothing here" so the shared UI keeps working.
            "tools_status" => Ok(json!({
                "ffmpeg": null, "ffmpeg_error": null, "ytdlp": null, "ffmpeg_found": false,
                "ytdlp_found": false, "deno_found": false, "can_install_ffmpeg": false, "adapters": []
            })),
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
