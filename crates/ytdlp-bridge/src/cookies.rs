use std::io::Write;
use std::path::Path;
use tempfile::NamedTempFile;

/// A Netscape-format cookie file that exists only while this value lives.
/// The file is created owner-only and deleted on drop; its content is never
/// logged or exposed through `Debug`.
pub struct CookieFile {
    file: NamedTempFile,
}

impl CookieFile {
    pub fn create(netscape_cookies: &str) -> std::io::Result<Self> {
        let mut file = tempfile::Builder::new().prefix("nova-cookies-").suffix(".txt").tempfile()?;
        file.write_all(netscape_cookies.as_bytes())?;
        file.flush()?;
        Ok(Self { file })
    }

    pub fn path(&self) -> &Path {
        self.file.path()
    }
}

impl std::fmt::Debug for CookieFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CookieFile").field("content", &"<redacted>").finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_is_removed_on_drop_and_redacted_in_debug() {
        let c = CookieFile::create("# Netscape HTTP Cookie File\nsecret").unwrap();
        let p = c.path().to_path_buf();
        assert!(p.exists());
        assert!(!format!("{c:?}").contains("secret"));
        drop(c);
        assert!(!p.exists());
    }

    #[cfg(unix)]
    #[test]
    fn file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let c = CookieFile::create("x").unwrap();
        let mode = std::fs::metadata(c.path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}
