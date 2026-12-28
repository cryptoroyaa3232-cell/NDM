//! Download queue: states, concurrency, pause/resume/cancel, persistence.
//!
//! Independent of Tauri so it can be tested end to end; the app plugs in an
//! [`EventSink`] that forwards updates to the UI.

use crate::error::AppError;
use crate::multi::Multi;
use crate::settings::Settings;
use crate::torrent::{self, TorrentEngine};
use nova_download_core::{CancellationToken, DownloadError, DownloadOptions, Downloader};
use nova_media_engine::{DownloadPlan, JobEvent, JobEventFn, JobSettings, MediaEngine, MediaError, Stage};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Queued,
    Downloading,
    Muxing,
    Validating,
    Paused,
    Done,
    Failed,
    Cancelled,
}

impl Status {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Queued | Self::Downloading | Self::Muxing | Self::Validating)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Job {
    File {
        url: String,
        /// Page the link came from; many servers refuse requests without it.
        #[serde(default)]
        referer: Option<String>,
        #[serde(default)]
        user_agent: Option<String>,
    },
    Media {
        plan: DownloadPlan,
    },
    /// A torrent: a magnet link, or a saved copy of a `.torrent` file. Exactly one of the two is set.
    Torrent {
        #[serde(default)]
        magnet: Option<String>,
        #[serde(default)]
        file: Option<PathBuf>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub source_url: String,
    pub job: Job,
    pub dest: PathBuf,
    pub status: Status,
    /// 0.0 – 1.0
    pub progress: f32,
    pub downloaded: u64,
    pub total: Option<u64>,
    /// Bytes per second, 0 when unknown.
    pub speed: u64,
    pub error: Option<AppError>,
    pub created_ms: u64,
    /// The user's choice of multi-network for this download; `None` follows the general setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multi: Option<bool>,
    /// Bytes each network delivered, when several were used.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub route_bytes: BTreeMap<String, u64>,
    /// Hash of the finished file (multi-network downloads), to compare with the publisher's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

pub trait EventSink: Send + Sync {
    fn updated(&self, task: &Task);
    fn removed(&self, id: &str);
}

/// Everything a task needs from the app.
#[derive(Clone)]
pub struct Env {
    pub downloader: Arc<Downloader>,
    pub engine: Arc<RwLock<Arc<MediaEngine>>>,
    pub settings: Arc<RwLock<Settings>>,
}

impl Env {
    fn engine(&self) -> Arc<MediaEngine> {
        self.engine.read().map(|e| Arc::clone(&e)).unwrap_or_else(|p| Arc::clone(&p.into_inner()))
    }
    pub fn settings(&self) -> Settings {
        self.settings.read().map(|s| s.clone()).unwrap_or_else(|p| p.into_inner().clone())
    }
}

struct Running {
    token: CancellationToken,
    pause: bool,
}

/// Extra request details for a file. The cookie is secret and therefore never
/// written to `tasks.json`: it lives in memory only, for as long as the app runs.
#[derive(Debug, Clone, Default)]
pub struct FileExtras {
    pub referer: Option<String>,
    pub user_agent: Option<String>,
    pub cookie: Option<String>,
}

#[derive(Default)]
struct State {
    tasks: Vec<Task>,
    running: HashMap<String, Running>,
    last_emit: HashMap<String, Instant>,
}

struct Inner {
    /// Runtime that runs the downloads. Tauri calls plain (non-async) commands on the main thread, which is
    /// not inside any Tokio runtime, so `tokio::spawn` there panics and takes the whole app down.
    handle: tokio::runtime::Handle,
    /// Tasks that were running when the app last closed.
    interrupted: Mutex<Vec<String>>,
    env: Env,
    sink: Arc<dyn EventSink>,
    state: Mutex<State>,
    permits: Arc<Semaphore>,
    limit: Mutex<usize>,
    store: PathBuf,
    default_dir: PathBuf,
    counter: AtomicU64,
    cookies: Mutex<HashMap<String, String>>,
    torrents: TorrentEngine,
    multi: Multi,
}

#[derive(Clone)]
pub struct Manager {
    inner: Arc<Inner>,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// `name`, or `name (1)`, `name (2)`… so nothing is ever overwritten.
/// Contents of the `Zone.Identifier` stream Windows uses to remember that a
/// file came from the internet (SmartScreen / "Unblock" in file properties).
/// Credentials and anything unusual in the address are dropped.
pub fn zone_identifier(source_url: &str) -> String {
    let host_url = url::Url::parse(source_url)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .map(|mut u| {
            let _ = u.set_username("");
            let _ = u.set_password(None);
            u.set_fragment(None);
            u.to_string()
        })
        .unwrap_or_default();
    if host_url.is_empty() {
        "[ZoneTransfer]\r\nZoneId=3\r\n".to_string()
    } else {
        format!("[ZoneTransfer]\r\nZoneId=3\r\nHostUrl={host_url}\r\n")
    }
}

/// Best effort: a file system without alternate data streams simply ignores this.
#[cfg(windows)]
fn mark_of_the_web(path: &Path, source_url: &str) {
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    let _ = std::fs::write(PathBuf::from(stream), zone_identifier(source_url));
}

#[cfg(not(windows))]
fn mark_of_the_web(_path: &Path, _source_url: &str) {}

/// Why a download that is about to be added looks like one the person already has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DuplicateReason {
    /// A task with this address.
    SameLink,
    /// A task for a file of this name and size from another address.
    SameFile,
    /// The file is in the destination folder, without a task.
    OnDisk,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Duplicate {
    pub reason: DuplicateReason,
    pub task_id: Option<String>,
    pub name: String,
    pub path: PathBuf,
    pub status: Option<Status>,
    /// Whether the file is at `path`. A finished download can be elsewhere: Android moves it to Downloads.
    pub file_exists: bool,
}

impl Duplicate {
    /// A finished download whose file is no longer there. Apps that do not move finished files leave these out.
    pub fn file_is_gone(&self) -> bool {
        self.status == Some(Status::Done) && !self.file_exists
    }
}

/// An address as compared for duplicates: the fragment never reaches a server.
fn link_key(url: &str) -> String {
    match url::Url::parse(url.trim()) {
        Ok(mut u) => {
            u.set_fragment(None);
            u.to_string()
        }
        Err(_) => url.trim().to_string(),
    }
}

pub fn unique_path(dir: &Path, name: &str, taken: &[PathBuf]) -> PathBuf {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && e.len() <= 8 => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    let mut n = 0;
    loop {
        let candidate = if n == 0 { dir.join(format!("{stem}{ext}")) } else { dir.join(format!("{stem} ({n}){ext}")) };
        if !candidate.exists() && !taken.contains(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

/// Compares two paths that should identify an existing file.
///
/// Windows file systems are commonly case-insensitive, while PathBuf equality is
/// lexical. Resolve the parent and compare the leaf name without ASCII case so a
/// task already found under "a.bin" is not also reported as a second on-disk
/// duplicate when the incoming filename is "A.BIN".
fn same_existing_path(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }

    #[cfg(windows)]
    {
        let same_leaf = left
            .file_name()
            .zip(right.file_name())
            .is_some_and(|(a, b)| a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy()));
        let same_parent = left
            .parent()
            .zip(right.parent())
            .and_then(|(a, b)| std::fs::canonicalize(a).ok().zip(std::fs::canonicalize(b).ok()))
            .is_some_and(|(a, b)| a == b);
        if same_leaf && same_parent {
            return true;
        }
    }

    std::fs::canonicalize(left).ok().zip(std::fs::canonicalize(right).ok()).is_some_and(|(a, b)| a == b)
}

fn cleanup_partials(dest: &Path) {
    let name = dest.file_name().and_then(|n| n.to_str()).unwrap_or("");
    for suffix in [".nova-part", ".nova-state", ".nova-state.tmp"] {
        let _ = std::fs::remove_file(dest.with_file_name(format!("{name}{suffix}")));
    }
    let _ = std::fs::remove_dir_all(dest.with_file_name(format!("{name}.nova-work")));
}

impl Manager {
    /// Uses the runtime of the calling context (tests, async code).
    pub fn new(env: Env, sink: Arc<dyn EventSink>, store: PathBuf, default_dir: PathBuf) -> Self {
        Self::with_handle(env, sink, store, default_dir, tokio::runtime::Handle::current())
    }

    /// Downloads run on `handle`, whichever thread calls the manager.
    pub fn with_handle(
        env: Env,
        sink: Arc<dyn EventSink>,
        store: PathBuf,
        default_dir: PathBuf,
        handle: tokio::runtime::Handle,
    ) -> Self {
        let limit = env.settings().max_concurrent as usize;
        let mut tasks: Vec<Task> =
            std::fs::read(&store).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let mut interrupted = Vec::new();
        for t in &mut tasks {
            // A task that was running when the app closed resumes only when asked to
            // (see `resume_interrupted`), never silently.
            if t.status.is_active() {
                t.status = Status::Paused;
                t.speed = 0;
                interrupted.push(t.id.clone());
            }
        }
        let torrent_root = store.parent().map_or_else(|| PathBuf::from("."), Path::to_path_buf).join("torrent-session");
        let inner = Inner {
            handle,
            interrupted: Mutex::new(interrupted),
            env,
            sink,
            state: Mutex::new(State { tasks, ..Default::default() }),
            permits: Arc::new(Semaphore::new(limit)),
            limit: Mutex::new(limit),
            store,
            default_dir,
            counter: AtomicU64::new(0),
            cookies: Mutex::new(HashMap::new()),
            torrents: TorrentEngine::new(torrent_root),
            multi: Multi::default(),
        };
        Self { inner: Arc::new(inner) }
    }

    /// Restarts the tasks that were running when the app last closed, once.
    /// Tasks the user paused on purpose are not touched. Returns how many started.
    pub fn resume_interrupted(&self) -> usize {
        let ids = self.inner.interrupted.lock().map(|mut v| std::mem::take(&mut *v)).unwrap_or_default();
        for id in &ids {
            self.resume(id);
        }
        ids.len()
    }

    pub(crate) fn multi(&self) -> &Multi {
        &self.inner.multi
    }

    /// Takes effect the next time the download starts.
    pub fn set_task_multi(&self, id: &str, on: bool) {
        self.update(id, true, |t| t.multi = Some(on));
    }

    pub fn list(&self) -> Vec<Task> {
        self.inner.state.lock().map(|s| s.tasks.clone()).unwrap_or_default()
    }

    /// Applies a new concurrency limit to tasks that start from now on.
    pub fn set_max_concurrent(&self, n: usize) {
        let n = n.clamp(1, 16);
        let Ok(mut cur) = self.inner.limit.lock() else { return };
        if n > *cur {
            self.inner.permits.add_permits(n - *cur);
        } else if n < *cur {
            self.inner.permits.forget_permits(*cur - n);
        }
        *cur = n;
    }

    /// The category folder for this file when one is configured, else the general one.
    fn download_dir_for(&self, file_name: &str) -> PathBuf {
        let settings = self.inner.env.settings();
        settings
            .category_dirs
            .get(crate::settings::category_of(file_name))
            .cloned()
            .or(settings.download_dir)
            .unwrap_or_else(|| self.inner.default_dir.clone())
    }

    /// Folder a file with this name would be saved to (category folder or the general one).
    pub fn target_dir(&self, file_name: &str) -> PathBuf {
        self.download_dir_for(file_name)
    }

    /// What the person already has of a download they are about to add, so that the app can ask first. Nothing is
    /// changed, and adding stays allowed: a new copy gets a numbered name and overwrites nothing.
    ///
    /// `dir` is the folder chosen for this download, `None` for the usual one. Cancelled downloads do not count;
    /// see [`Duplicate::file_is_gone`] for finished ones whose file was deleted.
    pub fn find_duplicates(
        &self,
        url: &str,
        file_name: Option<&str>,
        size: Option<u64>,
        dir: Option<&Path>,
    ) -> Vec<Duplicate> {
        let key = link_key(url);
        let name = file_name.map(str::trim).filter(|n| !n.is_empty()).map(nova_download_core::sanitize_filename);
        let same_name = |other: &str| name.as_deref().is_some_and(|n| n.to_lowercase() == other.to_lowercase());
        let mut found: Vec<Duplicate> = self
            .list()
            .into_iter()
            .filter(|t| t.status != Status::Cancelled)
            .filter_map(|t| {
                let linked =
                    link_key(&t.source_url) == key || matches!(&t.job, Job::File { url, .. } if link_key(url) == key);
                let dest_name = t.dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let reason = if linked {
                    DuplicateReason::SameLink
                } else if size.is_some() && t.total == size && same_name(&dest_name) {
                    DuplicateReason::SameFile
                } else {
                    return None;
                };
                Some(Duplicate {
                    reason,
                    task_id: Some(t.id),
                    name: dest_name,
                    file_exists: t.dest.is_file(),
                    path: t.dest,
                    status: Some(t.status),
                })
            })
            .collect();
        if let Some(name) = name {
            let path = dir.map_or_else(|| self.download_dir_for(&name), Path::to_path_buf).join(&name);
            let there = std::fs::metadata(&path).is_ok_and(|m| m.is_file() && size.is_none_or(|s| s == m.len()));
            if there && !found.iter().any(|d| same_existing_path(&d.path, &path)) {
                found.push(Duplicate {
                    reason: DuplicateReason::OnDisk,
                    task_id: None,
                    name,
                    path,
                    status: None,
                    file_exists: true,
                });
            }
        }
        found
    }

    fn new_id(&self) -> String {
        format!("{:x}{:03x}", now_ms(), self.inner.counter.fetch_add(1, Ordering::Relaxed) % 4096)
    }

    fn insert(
        &self,
        title: String,
        source_url: String,
        job: Job,
        file_name: &str,
        cookie: Option<String>,
        subdir: Option<&str>,
    ) -> Result<String, AppError> {
        self.insert_to(title, source_url, job, file_name, cookie, subdir, None, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_to(
        &self,
        title: String,
        source_url: String,
        job: Job,
        file_name: &str,
        cookie: Option<String>,
        subdir: Option<&str>,
        dir_override: Option<PathBuf>,
        multi: Option<bool>,
    ) -> Result<String, AppError> {
        let mut dir = dir_override.unwrap_or_else(|| self.download_dir_for(file_name));
        if let Some(sub) =
            subdir.map(nova_download_core::sanitize_filename).filter(|s| !s.is_empty() && s != "download")
        {
            dir = dir.join(sub);
        }
        std::fs::create_dir_all(&dir)?;
        let id = self.new_id();
        // Stored before the task can start, so the first request already carries it.
        if let Some(c) = cookie
            && let Ok(mut m) = self.inner.cookies.lock()
        {
            m.insert(id.clone(), c);
        }
        let task = {
            let mut st = self.inner.state.lock().map_err(|_| AppError::other("internal", "state poisoned"))?;
            let taken: Vec<PathBuf> = st.tasks.iter().map(|t| t.dest.clone()).collect();
            let task = Task {
                id: id.clone(),
                title,
                source_url,
                job,
                dest: unique_path(&dir, &nova_download_core::sanitize_filename(file_name), &taken),
                status: Status::Queued,
                progress: 0.0,
                downloaded: 0,
                total: None,
                speed: 0,
                error: None,
                created_ms: now_ms(),
                multi,
                route_bytes: BTreeMap::new(),
                sha256: None,
            };
            st.tasks.push(task.clone());
            task
        };
        self.persist();
        self.inner.sink.updated(&task);
        self.start(&id);
        Ok(id)
    }

    pub fn add_file(&self, url: String, file_name: String) -> Result<String, AppError> {
        self.add_file_with(url, file_name, FileExtras::default())
    }

    /// Like [`Manager::add_file`], with the request details a browser knew about the link.
    pub fn add_file_with(&self, url: String, file_name: String, extras: FileExtras) -> Result<String, AppError> {
        let parsed = url::Url::parse(&url).map_err(|_| AppError::other("invalid_url", "invalid URL"))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(AppError::other("invalid_url", "only http and https links are supported"));
        }
        let FileExtras { referer, user_agent, cookie } = extras;
        self.insert(file_name.clone(), url.clone(), Job::File { url, referer, user_agent }, &file_name, cookie, None)
    }

    /// Like [`Manager::add_file_with`], saving into the sub-folder `subdir` of the usual folder (the site grabber
    /// keeps the files of one site together).
    pub fn add_file_in(
        &self,
        url: String,
        file_name: String,
        extras: FileExtras,
        subdir: Option<&str>,
    ) -> Result<String, AppError> {
        let parsed = url::Url::parse(&url).map_err(|_| AppError::other("invalid_url", "invalid URL"))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(AppError::other("invalid_url", "only http and https links are supported"));
        }
        let FileExtras { referer, user_agent, cookie } = extras;
        self.insert(file_name.clone(), url.clone(), Job::File { url, referer, user_agent }, &file_name, cookie, subdir)
    }

    /// Like [`Manager::add_file`], saving into the folder `dir` chosen for this one download (an absolute path),
    /// instead of the usual folder of its category.
    pub fn add_file_to(&self, url: String, file_name: String, dir: PathBuf) -> Result<String, AppError> {
        self.add_file_choice(url, file_name, Some(dir), None)
    }

    /// Like [`Manager::add_file`], with an optional folder and an optional multi-network choice.
    pub fn add_file_choice(
        &self,
        url: String,
        file_name: String,
        dir: Option<PathBuf>,
        multi: Option<bool>,
    ) -> Result<String, AppError> {
        let parsed = url::Url::parse(&url).map_err(|_| AppError::other("invalid_url", "invalid URL"))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(AppError::other("invalid_url", "only http and https links are supported"));
        }
        if dir.as_ref().is_some_and(|d| !d.is_absolute()) {
            return Err(AppError::other("invalid_dir", "the save folder must be a full path"));
        }
        self.insert_to(
            file_name.clone(),
            url.clone(),
            Job::File { url, referer: None, user_agent: None },
            &file_name,
            None,
            None,
            dir,
            multi,
        )
    }

    /// Adds a torrent from a magnet link. The same torrent is never queued twice: the existing task's id is returned.
    pub fn add_torrent_magnet(&self, magnet: String) -> Result<String, AppError> {
        if !torrent::AVAILABLE {
            return Err(torrent::unavailable());
        }
        let meta = torrent::magnet_meta(&magnet)?;
        if let Some(id) = self.torrent_task_for(&meta.info_hash) {
            return Ok(id);
        }
        let magnet = magnet.trim().to_string();
        self.insert(
            meta.name.clone(),
            magnet.clone(),
            Job::Torrent { magnet: Some(magnet), file: None },
            &meta.name,
            None,
            None,
        )
    }

    /// Adds a torrent from the bytes of a `.torrent` file; `origin` is shown as its address.
    pub fn add_torrent_file(&self, bytes: &[u8], origin: String) -> Result<String, AppError> {
        let meta = torrent::file_meta(bytes)?;
        if let Some(id) = self.torrent_task_for(&meta.info_hash) {
            return Ok(id);
        }
        let dir = self.data_dir().join("torrents");
        std::fs::create_dir_all(&dir)?;
        let saved = dir.join(format!("{}.torrent", meta.info_hash));
        std::fs::write(&saved, bytes)?;
        self.insert(meta.name.clone(), origin, Job::Torrent { magnet: None, file: Some(saved) }, &meta.name, None, None)
    }

    /// Adds a torrent from what the user pasted: a magnet link, or the address of a `.torrent` file.
    pub async fn add_torrent(&self, source: &str) -> Result<String, AppError> {
        let source = source.trim();
        if torrent::is_magnet(source) {
            return self.add_torrent_magnet(source.to_string());
        }
        if !torrent::AVAILABLE {
            return Err(torrent::unavailable());
        }
        let parsed = url::Url::parse(source).map_err(|_| AppError::other("invalid_url", "invalid URL"))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(AppError::other("invalid_url", "only magnet, http and https links are supported"));
        }
        let bytes = self.inner.env.downloader.fetch_bytes(source, &[], crate::analyze::MAX_TORRENT_FILE).await?;
        self.add_torrent_file(&bytes, source.to_string())
    }

    /// Queues files found by the site grabber; each remembers the page it was linked from as its Referer.
    pub fn queue_found(&self, files: Vec<nova_site_grabber::FoundFile>, subdir: Option<&str>) -> Vec<String> {
        files
            .into_iter()
            .filter_map(|f| {
                let extras = FileExtras { referer: Some(f.page), ..Default::default() };
                self.add_file_in(f.url, f.name, extras, subdir).ok()
            })
            .collect()
    }

    /// The runtime downloads run on (other background work of the app shares it).
    pub fn runtime(&self) -> tokio::runtime::Handle {
        self.inner.handle.clone()
    }

    fn data_dir(&self) -> PathBuf {
        self.inner.store.parent().map_or_else(|| PathBuf::from("."), Path::to_path_buf)
    }

    fn torrent_task_for(&self, info_hash: &str) -> Option<String> {
        self.list().into_iter().find_map(|t| {
            let same = match &t.job {
                Job::Torrent { magnet: Some(m), .. } => torrent::magnet_meta(m).is_ok_and(|x| x.info_hash == info_hash),
                Job::Torrent { file: Some(f), .. } => {
                    f.file_stem().is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case(info_hash))
                }
                _ => false,
            };
            (same && t.status != Status::Cancelled).then_some(t.id)
        })
    }

    pub fn add_media(&self, source_url: String, title: String, plan: DownloadPlan) -> Result<String, AppError> {
        let name = format!("{}.{}", nova_download_core::sanitize_filename(&title), plan.output_ext);
        self.insert(title, source_url, Job::Media { plan }, &name, None, None)
    }

    fn persist(&self) {
        let Ok(st) = self.inner.state.lock() else { return };
        if let Some(dir) = self.inner.store.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = self.inner.store.with_extension("json.tmp");
        if let Ok(bytes) = serde_json::to_vec(&st.tasks)
            && std::fs::write(&tmp, bytes).is_ok()
        {
            let _ = std::fs::rename(tmp, &self.inner.store);
        }
    }

    /// Mutates a task and notifies the UI. Progress-only changes are throttled.
    fn update(&self, id: &str, force: bool, f: impl FnOnce(&mut Task)) {
        let snapshot = {
            let Ok(mut st) = self.inner.state.lock() else { return };
            let Some(pos) = st.tasks.iter().position(|t| t.id == id) else { return };
            f(&mut st.tasks[pos]);
            let now = Instant::now();
            let due = st.last_emit.get(id).is_none_or(|t| now.duration_since(*t) >= Duration::from_millis(200));
            if !(force || due) {
                return;
            }
            st.last_emit.insert(id.to_string(), now);
            st.tasks[pos].clone()
        };
        if force {
            self.persist();
        }
        self.inner.sink.updated(&snapshot);
    }

    fn start(&self, id: &str) {
        let token = CancellationToken::new();
        {
            let Ok(mut st) = self.inner.state.lock() else { return };
            if st.running.contains_key(id) {
                return;
            }
            st.running.insert(id.to_string(), Running { token: token.clone(), pause: false });
        }
        let (this, id) = (self.clone(), id.to_string());
        self.inner.handle.spawn(async move { this.run(id, token).await });
    }

    async fn run(&self, id: String, token: CancellationToken) {
        let permit = tokio::select! {
            _ = token.cancelled() => None,
            p = Arc::clone(&self.inner.permits).acquire_owned() => p.ok(),
        };
        let result = match permit {
            None => Err(AppError::from(MediaError::Cancelled)),
            Some(_permit) => {
                let Some(task) = self.list().into_iter().find(|t| t.id == id) else { return self.finish_run(&id) };
                self.update(&id, true, |t| {
                    t.status = Status::Downloading;
                    t.error = None;
                    t.speed = 0;
                });
                self.execute(&task, &token).await
            }
        };
        let paused = self.inner.state.lock().ok().and_then(|s| s.running.get(&id).map(|r| r.pause)).unwrap_or(false);
        let found = self.list().into_iter().find(|t| t.id == id);
        let is_torrent = found.as_ref().is_some_and(|t| matches!(t.job, Job::Torrent { .. }));
        let source_url = found.as_ref().map(|t| t.source_url.clone()).unwrap_or_default();
        let dest = found.map(|t| t.dest);
        match result {
            Ok(()) => {
                self.forget_cookie(&id);
                if self.inner.env.settings().mark_of_web
                    && let Some(d) = &dest
                    && d.is_file()
                {
                    mark_of_the_web(d, &source_url);
                }
                if let Some(d) = &dest {
                    crate::after_download::run(&self.inner.env.settings().after_download_command, d);
                }
                self.finish(&id, |t| {
                    t.status = Status::Done;
                    t.progress = 1.0;
                    t.speed = 0;
                    if t.total.is_none() {
                        t.total = Some(t.downloaded);
                    }
                })
            }
            Err(e) if e.code == "cancelled" => {
                if !paused && let Some(d) = &dest {
                    cleanup_partials(d);
                    if is_torrent {
                        let _ = std::fs::remove_dir_all(d);
                    }
                }
                self.finish(&id, |t| {
                    t.status = if paused { Status::Paused } else { Status::Cancelled };
                    t.speed = 0;
                });
            }
            Err(e) => self.finish(&id, |t| {
                t.status = Status::Failed;
                t.speed = 0;
                t.error = Some(e);
            }),
        }
    }

    fn forget_cookie(&self, id: &str) {
        if let Ok(mut m) = self.inner.cookies.lock() {
            m.remove(id);
        }
    }

    /// Ends a run: the task leaves `running` and takes its final state in one step, before anyone is told. A resume
    /// that follows the announcement, however quickly, then finds the task free; were it still listed as running,
    /// `start` would ignore the resume and the task would wait in the queue for ever.
    fn finish(&self, id: &str, f: impl FnOnce(&mut Task)) {
        let snapshot = {
            let Ok(mut st) = self.inner.state.lock() else { return };
            st.running.remove(id);
            let Some(pos) = st.tasks.iter().position(|t| t.id == id) else { return };
            f(&mut st.tasks[pos]);
            st.last_emit.insert(id.to_string(), Instant::now());
            st.tasks[pos].clone()
        };
        self.persist();
        self.inner.sink.updated(&snapshot);
    }

    fn finish_run(&self, id: &str) {
        if let Ok(mut st) = self.inner.state.lock() {
            st.running.remove(id);
        }
    }

    async fn execute(&self, task: &Task, token: &CancellationToken) -> Result<(), AppError> {
        let settings = self.inner.env.settings();
        let id = task.id.clone();
        match &task.job {
            Job::File { url, referer, user_agent } => {
                let meter = Mutex::new(SpeedMeter::default());
                let this = self.clone();
                let mut headers: Vec<(String, String)> = Vec::new();
                if let Some(r) = referer {
                    headers.push(("Referer".into(), r.clone()));
                }
                if let Some(ua) = user_agent {
                    headers.push(("User-Agent".into(), ua.clone()));
                }
                if let Some(c) = self.inner.cookies.lock().ok().and_then(|m| m.get(&id).cloned()) {
                    headers.push(("Cookie".into(), c));
                }
                let (multipath, stats) = self.inner.multi.options(task).unzip();
                let task_id = task.id.clone();
                let opts = DownloadOptions {
                    connections: settings.connections as usize,
                    chunk_size: u64::from(settings.chunk_kb) * 1024,
                    dynamic_split: settings.dynamic_split,
                    headers,
                    max_retries: u32::from(settings.max_retries),
                    progress: Some(Arc::new(move |p| {
                        let speed = meter.lock().map_or(0, |mut m| m.sample(p.downloaded, Instant::now()));
                        this.update(&id, false, |t| {
                            t.downloaded = p.downloaded;
                            t.total = p.total;
                            t.speed = speed;
                            t.progress =
                                p.total.filter(|t| *t > 0).map_or(0.0, |tot| (p.downloaded as f64 / tot as f64) as f32);
                        });
                    })),
                    multipath,
                    ..Default::default()
                };
                let result = self.inner.env.downloader.download(url, &task.dest, &opts, token).await;
                if let Some(stats) = stats {
                    let s = stats.snapshot();
                    self.update(&task_id, true, |t| {
                        t.route_bytes = s.routes.iter().map(|r| (r.id.clone(), r.bytes)).collect();
                        t.sha256 = s.sha256.clone();
                    });
                }
                result.map_err(|e| match e {
                    DownloadError::Cancelled => AppError::from(MediaError::Cancelled),
                    other => other.into(),
                })?;
                Ok(())
            }
            Job::Torrent { magnet, file } => {
                let source = match (magnet, file) {
                    (Some(m), _) => torrent::Source::Magnet(m),
                    (None, Some(f)) => torrent::Source::File(f),
                    (None, None) => return Err(AppError::other("torrent_failed", "the torrent has no source")),
                };
                let this = self.clone();
                let report = move |p: torrent::Progress| {
                    this.update(&id, false, |t| {
                        t.downloaded = p.downloaded;
                        t.total = p.total;
                        t.speed = p.speed;
                        t.progress =
                            p.total.filter(|x| *x > 0).map_or(0.0, |tot| (p.downloaded as f64 / tot as f64) as f32);
                        // A magnet link learns the real name from its peers.
                        if let Some(name) = p.name.filter(|n| !n.is_empty() && *n != t.title) {
                            t.title = name;
                        }
                    });
                };
                let limit = u64::from(settings.speed_limit_kbps) * 1024;
                self.inner.torrents.run(source, &task.dest, limit, token, &report).await
            }
            Job::Media { plan } => {
                let mut plan = plan.clone();
                plan.mux.allow_reencode = settings.allow_reencode;
                let streams = plan.streams.len().max(1);
                let state: Arc<Mutex<MediaMeter>> =
                    Arc::new(Mutex::new((vec![0f32; streams], vec![0u64; streams], SpeedMeter::default())));
                let this = self.clone();
                let cb: JobEventFn = Arc::new(move |ev| {
                    let Ok(mut s) = state.lock() else { return };
                    match ev {
                        JobEvent::Stage(stage) => {
                            drop(s);
                            let status = match stage {
                                Stage::Muxing => Some(Status::Muxing),
                                Stage::Validating | Stage::Publishing => Some(Status::Validating),
                                _ => None,
                            };
                            if let Some(status) = status {
                                this.update(&id, true, |t| {
                                    t.status = status;
                                    t.speed = 0;
                                    t.progress = t.progress.max(0.95);
                                });
                            }
                        }
                        JobEvent::Stream { index, downloaded, total } => {
                            if let Some(slot) = s.0.get_mut(index) {
                                *slot = total.filter(|t| *t > 0).map_or(0.0, |t| (downloaded as f64 / t as f64) as f32);
                            }
                            if let Some(b) = s.1.get_mut(index) {
                                // A stream's first report can carry what an earlier run left on disk.
                                let first = *b == 0;
                                *b = downloaded;
                                if first {
                                    s.2.skip(downloaded);
                                }
                            }
                            let bytes: u64 = s.1.iter().sum();
                            let (progress, speed) = (overall(&s.0), s.2.sample(bytes, Instant::now()));
                            drop(s);
                            this.update(&id, false, |t| {
                                t.downloaded = bytes;
                                t.progress = progress * 0.95;
                                t.speed = speed;
                            });
                        }
                        JobEvent::Segments { index, done, total } => {
                            if let Some(slot) = s.0.get_mut(index) {
                                *slot = if total == 0 { 0.0 } else { done as f32 / total as f32 };
                            }
                            let progress = overall(&s.0);
                            drop(s);
                            this.update(&id, false, |t| t.progress = progress * 0.95);
                        }
                    }
                });
                let job_settings = JobSettings {
                    connections: settings.connections as usize,
                    deep_decode: settings.deep_check,
                    ..Default::default()
                };
                self.inner.env.engine().job(job_settings).run(&plan, &task.dest, Some(cb), token).await?;
                Ok(())
            }
        }
    }

    pub fn pause(&self, id: &str) {
        if let Ok(mut st) = self.inner.state.lock()
            && let Some(r) = st.running.get_mut(id)
        {
            r.pause = true;
            r.token.cancel();
        }
    }

    pub fn resume(&self, id: &str) {
        let resumable = self
            .list()
            .iter()
            .any(|t| t.id == id && matches!(t.status, Status::Paused | Status::Failed | Status::Cancelled));
        if resumable {
            self.update(id, true, |t| {
                t.status = Status::Queued;
                t.error = None;
            });
            self.start(id);
        }
    }

    pub fn cancel(&self, id: &str) {
        let was_running = {
            let Ok(st) = self.inner.state.lock() else { return };
            match st.running.get(id) {
                Some(r) => {
                    r.token.cancel();
                    true
                }
                None => false,
            }
        };
        if !was_running && let Some(t) = self.list().into_iter().find(|t| t.id == id) {
            cleanup_partials(&t.dest);
            self.update(id, true, |t| t.status = Status::Cancelled);
        }
    }

    /// Removes the entry; optionally deletes the finished file too.
    pub fn remove(&self, id: &str, delete_file: bool) {
        let removed = {
            let Ok(mut st) = self.inner.state.lock() else { return };
            if let Some(r) = st.running.get_mut(id) {
                r.pause = false;
                r.token.cancel();
            }
            st.last_emit.remove(id);
            st.tasks.iter().position(|t| t.id == id).map(|p| st.tasks.remove(p))
        };
        self.forget_cookie(id);
        if let Some(t) = removed {
            cleanup_partials(&t.dest);
            if delete_file && t.status == Status::Done {
                if matches!(t.job, Job::Torrent { .. }) && t.dest.is_dir() {
                    let _ = std::fs::remove_dir_all(&t.dest);
                } else {
                    let _ = std::fs::remove_file(&t.dest);
                }
            }
            self.persist();
            self.inner.sink.removed(id);
        }
    }

    pub fn task(&self, id: &str) -> Option<Task> {
        self.list().into_iter().find(|t| t.id == id)
    }
}

fn overall(fractions: &[f32]) -> f32 {
    if fractions.is_empty() { 0.0 } else { fractions.iter().sum::<f32>() / fractions.len() as f32 }
}

/// Smoothed bytes/second from cumulative byte counts.
#[derive(Default)]
struct SpeedMeter {
    /// When and at how many bytes the current measurement began. The first count only sets this: a continued
    /// download starts with everything it already had, and none of that arrived just now.
    from: Option<(Instant, u64)>,
    speed: u64,
}

impl SpeedMeter {
    fn sample(&mut self, bytes: u64, now: Instant) -> u64 {
        let Some((since, before)) = self.from else {
            self.from = Some((now, bytes));
            return self.speed;
        };
        let dt = now.saturating_duration_since(since);
        if dt >= Duration::from_millis(500) {
            let inst = (bytes.saturating_sub(before) as f64 / dt.as_secs_f64()) as u64;
            self.speed = if self.speed == 0 { inst } else { (self.speed * 6 + inst * 4) / 10 };
            self.from = Some((now, bytes));
        }
        self.speed
    }

    /// Leaves out bytes that joined the count without being downloaded now.
    fn skip(&mut self, bytes: u64) {
        if let Some((_, before)) = &mut self.from {
            *before += bytes;
        }
    }
}

/// Per-stream progress and byte counts of a media job, and its speed.
type MediaMeter = (Vec<f32>, Vec<u64>, SpeedMeter);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_from_an_earlier_run_are_not_speed() {
        const MB: u64 = 1 << 20;
        let t0 = Instant::now();
        let after = |s| t0 + Duration::from_secs(s);
        let mut meter = SpeedMeter::default();
        assert_eq!(meter.sample(2000 * MB, t0), 0);
        assert_eq!(meter.sample(2001 * MB, after(1)), MB);
        // Another stream of the same job joins with 500 MB it already had.
        meter.skip(500 * MB);
        assert_eq!(meter.sample(2502 * MB, after(2)), MB);
    }

    #[test]
    fn unique_names_never_collide() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.mp4"), b"x").unwrap();
        let taken = vec![d.path().join("a (1).mp4")];
        assert_eq!(unique_path(d.path(), "a.mp4", &taken), d.path().join("a (2).mp4"));
        assert_eq!(unique_path(d.path(), "fresh", &[]), d.path().join("fresh"));
    }

    #[test]
    fn zone_identifier_marks_internet_files_without_leaking_credentials() {
        let z = zone_identifier("https://user:secret@example.com/a/b.zip?x=1#frag");
        assert!(z.starts_with("[ZoneTransfer]\r\nZoneId=3\r\n"));
        assert!(z.contains("HostUrl=https://example.com/a/b.zip?x=1"));
        assert!(!z.contains("secret") && !z.contains("frag"));
        assert_eq!(zone_identifier("file:///etc/passwd"), "[ZoneTransfer]\r\nZoneId=3\r\n");
        assert_eq!(zone_identifier("not a url"), "[ZoneTransfer]\r\nZoneId=3\r\n");
    }
}
