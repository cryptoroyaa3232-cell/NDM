use crate::hotkeys::GlobalHotkeys;
use nova_native_host::BrowserConfig;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// `fa` or `en`.
    pub language: String,
    /// `system`, `light` or `dark`.
    pub theme: String,
    pub download_dir: Option<PathBuf>,
    pub connections: u8,
    pub max_concurrent: u8,
    /// Decode the whole media file before publishing it.
    pub deep_check: bool,
    pub allow_reencode: bool,
    /// Netscape cookie file for content the user's own account may access.
    /// Only used when set; never read otherwise.
    pub cookies_file: Option<PathBuf>,
    /// Combined speed cap in KB/s; `0` means unlimited.
    pub speed_limit_kbps: u32,
    /// Download missing FFmpeg / yt-dlp automatically on first run.
    pub auto_install_tools: bool,
    /// Preferences that only the interface cares about (view, columns,
    /// scheduler, sounds…). Stored here so they survive restarts.
    pub ui: serde_json::Map<String, serde_json::Value>,
    /// How often a failed range request is retried before the download fails.
    pub max_retries: u8,
    /// Custom User-Agent; empty means Nova's own.
    pub user_agent: String,
    /// `http://`, `https://`, `socks5://` or `socks5h://` proxy; empty means the system proxy.
    pub proxy: String,
    /// Save folder per category (`video`, `music`, `compressed`, `documents`, `programs`, `other`).
    pub category_dirs: BTreeMap<String, PathBuf>,
    /// Closing the window keeps Nova running in the tray.
    pub close_to_tray: bool,
    /// Tag finished files as downloaded from the internet (Windows SmartScreen).
    pub mark_of_web: bool,
    /// Seconds to wait for a server to accept a connection.
    pub connect_timeout_secs: u32,
    /// Seconds a connection may stay silent before it is retried.
    pub read_timeout_secs: u32,
    /// Bytes per range request in KB; `0` picks a size automatically.
    pub chunk_kb: u32,
    /// Idle connections take over part of the slowest running one (IDM-style).
    pub dynamic_split: bool,
    /// Rules for the Chrome / Firefox extension.
    pub browser: BrowserConfig,
    /// Program to start after each finished download (a virus scanner, say); `%FILE%` is the saved file. Empty = off.
    pub after_download_command: String,
    /// System-wide shortcuts (desktop only).
    pub global_hotkeys: GlobalHotkeys,
}

pub const CATEGORIES: [&str; 6] = ["video", "music", "compressed", "documents", "programs", "other"];

/// IDM-style category of a file name, by extension.
pub fn category_of(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "mp4" | "mkv" | "avi" | "mov" | "webm" | "flv" | "wmv" | "m4v" | "ts" | "3gp" | "mpg" | "mpeg" | "ogv" => {
            "video"
        }
        "mp3" | "m4a" | "aac" | "flac" | "wav" | "ogg" | "opus" | "wma" | "aiff" | "mka" => "music",
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "iso" | "cab" | "tgz" | "zst" => "compressed",
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "epub" | "csv" | "rtf" | "odt" | "mobi" => {
            "documents"
        }
        "exe" | "msi" | "apk" | "dmg" | "deb" | "rpm" | "appimage" | "bat" | "msix" | "pkg" | "jar" => "programs",
        _ => "other",
    }
}

/// Files that run code when opened. Opening one needs an explicit confirmation.
pub fn is_risky_extension(name: &str) -> bool {
    const RISKY: [&str; 33] = [
        "exe",
        "msi",
        "bat",
        "cmd",
        "com",
        "scr",
        "ps1",
        "psm1",
        "vbs",
        "vbe",
        "js",
        "jse",
        "wsf",
        "wsh",
        "hta",
        "lnk",
        "reg",
        "jar",
        "appx",
        "msix",
        "dll",
        "cpl",
        "msc",
        "pif",
        "application",
        "gadget",
        "url",
        "iso",
        "apk",
        "sh",
        "appimage",
        "deb",
        "rpm",
    ];
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    RISKY.contains(&ext.as_str())
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: "fa".into(),
            theme: "system".into(),
            download_dir: None,
            connections: 4,
            max_concurrent: 3,
            deep_check: true,
            allow_reencode: false,
            cookies_file: None,
            speed_limit_kbps: 0,
            auto_install_tools: true,
            ui: Default::default(),
            max_retries: 6,
            user_agent: String::new(),
            proxy: String::new(),
            category_dirs: BTreeMap::new(),
            close_to_tray: false,
            mark_of_web: true,
            connect_timeout_secs: 15,
            read_timeout_secs: 30,
            chunk_kb: 0,
            dynamic_split: true,
            browser: BrowserConfig::default(),
            after_download_command: String::new(),
            global_hotkeys: GlobalHotkeys::default(),
        }
    }
}

impl Settings {
    /// Forces every field into its valid range (settings files can be edited by hand).
    pub fn sanitized(mut self) -> Self {
        if !matches!(self.language.as_str(), "fa" | "en") {
            self.language = "fa".into();
        }
        if !matches!(self.theme.as_str(), "system" | "light" | "dark") {
            self.theme = "system".into();
        }
        self.after_download_command = self.after_download_command.trim().to_string();
        if self.after_download_command.len() > 1000
            || self.after_download_command.chars().any(|c| c == '\n' || c == '\r')
        {
            self.after_download_command.clear();
        }
        self.connections = self.connections.clamp(1, 32);
        self.max_concurrent = self.max_concurrent.clamp(1, 16);
        self.max_retries = self.max_retries.min(30);
        // A User-Agent ends up in an HTTP header: no control characters, bounded length.
        self.user_agent = self.user_agent.trim().to_string();
        if self.user_agent.len() > 256 || self.user_agent.chars().any(|c| c.is_control()) {
            self.user_agent.clear();
        }
        // The address only: a user name or password never goes into the settings (see `proxy_secret`).
        self.proxy = crate::proxy_secret::without_userinfo(&self.proxy);
        let proxy_ok = url::Url::parse(&self.proxy)
            .map(|u| matches!(u.scheme(), "http" | "https" | "socks5" | "socks5h") && u.host_str().is_some())
            .unwrap_or(false);
        if !proxy_ok {
            self.proxy.clear();
        }
        self.category_dirs.retain(|k, v| CATEGORIES.contains(&k.as_str()) && v.is_absolute());
        self.speed_limit_kbps = self.speed_limit_kbps.min(10_000_000);
        self.connect_timeout_secs = self.connect_timeout_secs.clamp(5, 120);
        self.read_timeout_secs = self.read_timeout_secs.clamp(5, 300);
        // Tiny ranges drown the server in requests; zero means automatic.
        self.chunk_kb = if self.chunk_kb == 0 { 0 } else { self.chunk_kb.clamp(64, 65_536) };
        self.browser = self.browser.sanitized();
        self.global_hotkeys = self.global_hotkeys.sanitized();
        // The UI blob is capped so a runaway script cannot bloat the settings file.
        if serde_json::to_vec(&self.ui).map_or(0, |b| b.len()) > 256 * 1024 {
            self.ui.clear();
        }
        self
    }

    pub fn load(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Settings>(&b).ok())
            .unwrap_or_default()
            .sanitized()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?)?;
        std::fs::rename(tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn out_of_range_values_are_clamped() {
        let s = Settings {
            connections: 200,
            max_concurrent: 0,
            language: "xx".into(),
            theme: "neon".into(),
            ..Default::default()
        }
        .sanitized();
        assert_eq!((s.connections, s.max_concurrent, s.language.as_str(), s.theme.as_str()), (32, 1, "fa", "system"));
    }

    #[test]
    fn round_trips_and_survives_corruption() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("s/settings.json");
        let mut s = Settings { language: "en".into(), connections: 8, speed_limit_kbps: 512, ..Default::default() };
        s.ui.insert("view".into(), serde_json::json!({"cols": ["name", "size"]}));
        s.save(&p).unwrap();
        assert_eq!(Settings::load(&p), s);
        std::fs::write(&p, b"{broken").unwrap();
        assert_eq!(Settings::load(&p), Settings::default());
        assert_eq!(Settings::load(&d.path().join("missing.json")), Settings::default());
    }

    #[test]
    fn unknown_and_missing_fields_use_defaults() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("s.json");
        std::fs::write(&p, br#"{"language":"en","future_option":true}"#).unwrap();
        let s = Settings::load(&p);
        assert_eq!((s.language.as_str(), s.connections), ("en", 4));
    }

    #[test]
    fn categories_follow_idm_groups() {
        assert_eq!(category_of("a.MP4"), "video");
        assert_eq!(category_of("song.flac"), "music");
        assert_eq!(category_of("pack.7z"), "compressed");
        assert_eq!(category_of("r.pdf"), "documents");
        assert_eq!(category_of("setup.exe"), "programs");
        assert_eq!(category_of("photo.png"), "other");
        assert_eq!(category_of("noext"), "other");
    }

    #[test]
    fn risky_files_are_recognised_case_insensitively() {
        assert!(is_risky_extension("Setup.EXE"));
        assert!(is_risky_extension("run.ps1"));
        assert!(is_risky_extension("a.lnk"));
        assert!(!is_risky_extension("movie.mp4"));
        assert!(!is_risky_extension("exe"));
    }

    #[test]
    fn timeouts_chunk_size_and_browser_rules_are_validated() {
        let mut s = Settings { connect_timeout_secs: 0, read_timeout_secs: 99_999, chunk_kb: 3, ..Default::default() };
        s.browser.extensions = vec![".ZIP".into(), "bad ext".into()];
        s.browser.excluded_hosts = vec!["Bank.Example".into(), "x y".into()];
        let c = s.sanitized();
        assert_eq!((c.connect_timeout_secs, c.read_timeout_secs, c.chunk_kb), (5, 300, 64));
        assert_eq!(c.browser.extensions, ["zip"]);
        assert_eq!(c.browser.excluded_hosts, ["bank.example"]);
        let auto = Settings { chunk_kb: 0, ..Default::default() }.sanitized();
        assert_eq!(auto.chunk_kb, 0);
        assert!(auto.dynamic_split);
    }

    #[test]
    fn advanced_fields_are_forced_into_valid_ranges() {
        let mut s = Settings { connections: 200, max_concurrent: 90, max_retries: 250, ..Default::default() };
        s.user_agent = "Bad\r\nInjected: yes".into();
        s.proxy = "ftp://nope".into();
        s.category_dirs.insert("video".into(), "relative/dir".into());
        s.category_dirs.insert("bogus".into(), std::env::temp_dir());
        s.category_dirs.insert("music".into(), std::env::temp_dir());
        let c = s.sanitized();
        assert_eq!((c.connections, c.max_concurrent, c.max_retries), (32, 16, 30));
        assert!(c.user_agent.is_empty() && c.proxy.is_empty());
        assert_eq!(c.category_dirs.keys().collect::<Vec<_>>(), ["music"]);
        let ok = Settings {
            proxy: " socks5h://127.0.0.1:1080 ".into(),
            user_agent: "Mozilla/5.0 X".into(),
            ..Default::default()
        }
        .sanitized();
        assert_eq!(ok.proxy, "socks5h://127.0.0.1:1080");
        assert_eq!(ok.user_agent, "Mozilla/5.0 X");
    }
}
