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

/// The media tools of a phone. There is no FFmpeg on Android: it works only if the APK ships FFmpeg and FFprobe as
/// native libraries (`lib/<abi>/libffmpeg.so` and `libffprobe.so`, extracted to disk so they can be run). Without them
/// the plain names are used, which do not exist on a phone, so media downloads report that the tool is missing and the
/// UI says so before the user starts. There is no yt-dlp on a phone, so sites that need it are not supported.
pub fn android_tools(native_lib_dir: Option<&std::path::Path>) -> ToolPaths {
    let pick = |lib: &str, name: &str| {
        native_lib_dir.map(|d| d.join(lib)).filter(|p| p.is_file()).unwrap_or_else(|| name.into())
    };
    ToolPaths {
        ffmpeg: pick("libffmpeg.so", "ffmpeg"),
        ffprobe: pick("libffprobe.so", "ffprobe"),
        ytdlp: None,
        deno: None,
    }
}

pub struct Bridge {
    rt: tokio::runtime::Runtime,
    core: Arc<Core>,
    notifier: Arc<dyn Notifier>,
    /// Commands that exist only once their feature is switched on (none yet; see `guard`).
    features: crate::guard::Features,
}

impl Bridge {
    pub fn start(data_dir: PathBuf, downloads_dir: PathBuf, notifier: Arc<dyn Notifier>) -> Result<Self, AppError> {
        Self::start_with(data_dir, downloads_dir, notifier, DownloaderConfig::default())
    }

    /// Like `start`, looking for FFmpeg among the app's native libraries (see [`android_tools`]).
    pub fn start_in(
        data_dir: PathBuf,
        downloads_dir: PathBuf,
        notifier: Arc<dyn Notifier>,
        native_lib_dir: Option<PathBuf>,
    ) -> Result<Self, AppError> {
        let tools = android_tools(native_lib_dir.as_deref());
        Self::start_with_tools(data_dir, downloads_dir, notifier, DownloaderConfig::default(), tools)
    }

    /// Like `start`, with a custom network configuration (tests allow `127.0.0.1`; the app never does).
    pub fn start_with(
        data_dir: PathBuf,
        downloads_dir: PathBuf,
        notifier: Arc<dyn Notifier>,
        config: DownloaderConfig,
    ) -> Result<Self, AppError> {
        Self::start_with_tools(data_dir, downloads_dir, notifier, config, android_tools(None))
    }

    /// Like `start_with`, with the media tools given.
    pub fn start_with_tools(
        data_dir: PathBuf,
        downloads_dir: PathBuf,
        notifier: Arc<dyn Notifier>,
        config: DownloaderConfig,
        tools: ToolPaths,
    ) -> Result<Self, AppError> {
        nova_download_core::init_tls();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(3)
            .thread_name("nova-rt")
            .enable_all()
            .build()
            .map_err(|e| AppError::other("runtime_failed", e.to_string()))?;
        let core = Core::start(
            data_dir,
            downloads_dir,
            &tools,
            rt.handle().clone(),
            Arc::new(Sink(Arc::clone(&notifier))),
            config,
        )?;
        Ok(Self { rt, core: Arc::new(core), notifier, features: crate::guard::Features::product() })
    }

    /// Runs a command without blocking the caller; the answer arrives through the notifier.
    ///
    /// Every call is checked first ([`crate::guard::check`]): an unknown command, a command the caller may not use,
    /// arguments that are not valid JSON, too large, too deep or of the wrong shape are answered with an error
    /// and never reach the engine.
    pub fn invoke(&self, call_id: String, cmd: String, args_json: &str) {
        let args = match crate::guard::check(&call_id, &cmd, args_json, &self.features) {
            Ok(v) => v,
            Err(e) => {
                let id: String = call_id.chars().take(80).collect();
                self.notifier.result(&id, false, &serde_json::to_string(&e).unwrap_or_default());
                return;
            }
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
