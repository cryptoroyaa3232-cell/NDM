use std::path::PathBuf;

pub const APP_ID: &str = "app.nova.downloader";
/// Folder (inside the app data directory) where the host drops requests.
pub const INBOX_DIR: &str = "inbox";
/// Capture rules the app publishes for the extension.
pub const CONFIG_FILE: &str = "browser-config.json";
/// `{"app": "<path to the Nova executable>"}`, written by the app at start-up.
pub const HOST_FILE: &str = "host.json";
/// Touched by the running app every few seconds so the host knows it is alive.
pub const ALIVE_FILE: &str = "alive";

/// The app's data directory, the same one Tauri uses (`NOVA_DATA_DIR` overrides it for tests).
pub fn data_dir() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("NOVA_DATA_DIR").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    #[cfg(windows)]
    {
        std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join(APP_ID))
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support").join(APP_ID))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::env::var_os("XDG_DATA_HOME")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
            .map(|d| d.join(APP_ID))
    }
}
