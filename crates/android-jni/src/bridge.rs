//! The backend of the Android WebView UI.
//!
//! The UI is the desktop UI; it calls commands by name with JSON arguments and listens for events. `Bridge` owns
//! the same queue as the desktop app (`nova-app-core`) on its own Tokio runtime and reports answers and events
//! through a `Notifier`, which the JNI layer implements by calling back into Kotlin. Nothing here knows about JNI,
//! so it is tested on the host.

use nova_app_core::api::Core;
use nova_app_core::error::AppError;
use nova_app_core::manager::{EventSink, Task};
use nova_app_core::tools::ToolPaths;
use nova_download_core::DownloaderConfig;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;

/// Where answers and events go (on Android: into the WebView).
pub trait Notifier: Send + Sync + 'static {
    /// The result of `invoke`: `ok` with the JSON answer, or `!ok` with the JSON `AppError`.
    fn result(&self, call_id: &str, ok: bool, json: &str);
    /// A pushed event such as `task-updated`; `json` is the payload.
    fn event(&self, name: &str, json: &str);
}

struct Sink(Arc<dyn Notifier>);

impl EventSink for Sink {
    fn updated(&self, task: &Task) {
        if let Ok(json) = serde_json::to_string(task) {
            self.0.event("task-updated", &json);
        }
    }

    fn removed(&self, id: &str) {
        self.0.event("task-removed", &Value::String(id.to_string()).to_string());
    }
}

pub struct Bridge {
    rt: tokio::runtime::Runtime,
    core: Arc<Core>,
    notifier: Arc<dyn Notifier>,
}

impl Bridge {
    pub fn start(data_dir: PathBuf, downloads_dir: PathBuf, notifier: Arc<dyn Notifier>) -> Result<Self, AppError> {
        Self::start_with(data_dir, downloads_dir, notifier, DownloaderConfig::default())
    }

    /// Like `start`, with a custom network configuration (tests allow `127.0.0.1`; the app never does).
    pub fn start_with(
        data_dir: PathBuf,
        downloads_dir: PathBuf,
        notifier: Arc<dyn Notifier>,
        config: DownloaderConfig,
    ) -> Result<Self, AppError> {
        nova_download_core::init_tls();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(3)
            .thread_name("nova-rt")
            .enable_all()
            .build()
            .map_err(|e| AppError::other("runtime_failed", e.to_string()))?;
        // No FFmpeg or yt-dlp on a phone: links to streaming sites report that instead of crashing.
        let tools = ToolPaths { ffmpeg: "ffmpeg".into(), ffprobe: "ffprobe".into(), ytdlp: None, deno: None };
        let core = Core::start(
            data_dir,
            downloads_dir,
            &tools,
            rt.handle().clone(),
            Arc::new(Sink(Arc::clone(&notifier))),
            config,
        )?;
        Ok(Self { rt, core: Arc::new(core), notifier })
    }

    /// Runs a command without blocking the caller; the answer arrives through the notifier.
    pub fn invoke(&self, call_id: String, cmd: String, args_json: &str) {
        let args: Value = if args_json.trim().is_empty() {
            Value::Null
        } else {
            serde_json::from_str(args_json).unwrap_or(Value::Null)
        };
        let (core, notifier) = (Arc::clone(&self.core), Arc::clone(&self.notifier));
        self.rt.spawn(async move {
            // A panic inside a command becomes an error answer instead of silence.
            let run = tokio::spawn(async move { core.invoke(&cmd, args).await });
            let answer = match run.await {
                Ok(r) => r,
                Err(_) => Err(AppError::other("internal", "the command crashed")),
            };
            match answer {
                Ok(v) => notifier.result(&call_id, true, &v.to_string()),
                Err(e) => notifier.result(&call_id, false, &serde_json::to_string(&e).unwrap_or_default()),
            }
        });
    }

    pub fn resume_interrupted(&self) -> usize {
        self.core.manager().resume_interrupted()
    }
}
