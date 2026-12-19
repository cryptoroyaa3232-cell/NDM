use serde::{Deserialize, Serialize};

/// File types captured by default (IDM's list plus a few modern ones).
pub const DEFAULT_EXTENSIONS: &[&str] = &[
    "3gp", "7z", "aac", "ace", "aif", "apk", "appimage", "arj", "asf", "avi", "bin", "bz2", "cab", "deb", "dmg", "exe",
    "flac", "gz", "img", "iso", "lzh", "m4a", "m4v", "mkv", "mov", "mp3", "mp4", "mpa", "mpe", "mpeg", "mpg", "msi",
    "msix", "msu", "ogg", "ogv", "opus", "pdf", "pkg", "ppt", "pptx", "qt", "ra", "rar", "rm", "rmvb", "rpm", "tar",
    "tgz", "tif", "tiff", "wav", "webm", "wma", "wmv", "xz", "z", "zip", "zst",
];

/// Capture rules. The app owns them (Settings → Browser); the extension asks for
/// them through the host, so there is one source of truth.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BrowserConfig {
    /// Take over browser downloads.
    pub capture: bool,
    /// Show the "Download file info" window before starting.
    pub ask_before_start: bool,
    /// Ignore downloads known to be smaller than this (KB); 0 captures everything of a listed type.
    pub min_size_kb: u32,
    /// Lower-case extensions without the dot.
    pub extensions: Vec<String>,
    /// Hosts the extension never touches (a subdomain match counts).
    pub excluded_hosts: Vec<String>,
    /// Show the detected-media list and badge in the extension.
    pub detect_media: bool,
}

impl Default for BrowserConfig {
    fn default() -> Self {
        Self {
            capture: true,
            ask_before_start: true,
            min_size_kb: 0,
            extensions: DEFAULT_EXTENSIONS.iter().map(|e| (*e).to_string()).collect(),
            excluded_hosts: Vec::new(),
            detect_media: true,
        }
    }
}

impl BrowserConfig {
    /// Forces every field into a valid shape (the file can be edited by hand).
    pub fn sanitized(mut self) -> Self {
        self.min_size_kb = self.min_size_kb.min(10_000_000);
        let mut ext: Vec<String> = self
            .extensions
            .iter()
            .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
            .filter(|e| !e.is_empty() && e.len() <= 10 && e.chars().all(|c| c.is_ascii_alphanumeric()))
            .collect();
        ext.sort();
        ext.dedup();
        ext.truncate(300);
        self.extensions = ext;
        let mut hosts: Vec<String> = self
            .excluded_hosts
            .iter()
            .map(|h| h.trim().trim_start_matches("*.").trim_matches('.').to_ascii_lowercase())
            .filter(|h| {
                !h.is_empty() && h.len() <= 253 && h.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
            })
            .collect();
        hosts.sort();
        hosts.dedup();
        hosts.truncate(300);
        self.excluded_hosts = hosts;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_capture_common_archives_and_video() {
        let c = BrowserConfig::default();
        assert!(c.capture && c.ask_before_start && c.detect_media);
        for e in ["zip", "iso", "mp4", "exe", "pdf"] {
            assert!(c.extensions.iter().any(|x| x == e), "{e}");
        }
    }

    #[test]
    fn hand_edited_values_are_cleaned() {
        let c = BrowserConfig {
            min_size_kb: u32::MAX,
            extensions: vec![
                ".ZIP".into(),
                "zip".into(),
                "a b".into(),
                "".into(),
                "waytoolongextension".into(),
                "7z".into(),
            ],
            excluded_hosts: vec!["*.Example.com".into(), "bad host".into(), "bank.test".into(), "bank.test".into()],
            ..Default::default()
        }
        .sanitized();
        assert_eq!(c.min_size_kb, 10_000_000);
        assert_eq!(c.extensions, ["7z", "zip"]);
        assert_eq!(c.excluded_hosts, ["bank.test", "example.com"]);
    }

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        let c: BrowserConfig = serde_json::from_str(r#"{"capture":false}"#).unwrap();
        assert!(!c.capture && c.ask_before_start && !c.extensions.is_empty());
    }
}
