use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum FinalizeError {
    #[error("size mismatch: expected {expected} bytes, found {actual}")]
    SizeMismatch { expected: u64, actual: u64 },
    #[error("hash mismatch: expected {expected}, computed {actual}")]
    HashMismatch { expected: String, actual: String },
    #[error("destination already exists: {0}")]
    DestinationExists(String),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, Default)]
pub struct FinalizeOptions {
    pub expected_len: Option<u64>,
    /// Lower- or upper-case hex SHA-256 from a trustworthy source.
    pub expected_sha256: Option<String>,
    pub overwrite: bool,
}

/// Streams the file through SHA-256 without loading it into memory.
pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// Verifies `temp` and, only on success, moves it to `dest`.
/// On any failure the temp file is left in place and `dest` is untouched.
pub fn finalize(temp: &Path, dest: &Path, opts: &FinalizeOptions) -> Result<(), FinalizeError> {
    let actual = fs::metadata(temp)?.len();
    if let Some(expected) = opts.expected_len
        && expected != actual
    {
        return Err(FinalizeError::SizeMismatch { expected, actual });
    }
    if let Some(expected) = &opts.expected_sha256 {
        let computed = sha256_file(temp)?;
        if !computed.eq_ignore_ascii_case(expected) {
            return Err(FinalizeError::HashMismatch { expected: expected.clone(), actual: computed });
        }
    }
    if dest.exists() && !opts.overwrite {
        return Err(FinalizeError::DestinationExists(dest.display().to_string()));
    }

    // On Windows, FlushFileBuffers (used by sync_all) requires GENERIC_WRITE.
    // File::open is read-only there and fails with ERROR_ACCESS_DENIED even
    // though the file itself was created and written by this process.
    OpenOptions::new().read(true).write(true).open(temp)?.sync_all()?;
    fs::rename(temp, dest)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write(dir: &Path, name: &str, data: &[u8]) -> std::path::PathBuf {
        let p = dir.join(name);
        File::create(&p).unwrap().write_all(data).unwrap();
        p
    }

    #[test]
    fn publishes_only_after_checks_pass() {
        let d = tempfile::tempdir().unwrap();
        let t = write(d.path(), "a.part", b"hello");
        let dest = d.path().join("a.bin");
        let sha = sha256_file(&t).unwrap();
        let opts = FinalizeOptions { expected_len: Some(5), expected_sha256: Some(sha), overwrite: false };
        finalize(&t, &dest, &opts).unwrap();
        assert!(dest.exists() && !t.exists());
    }

    #[test]
    fn size_mismatch_keeps_temp_and_no_dest() {
        let d = tempfile::tempdir().unwrap();
        let t = write(d.path(), "a.part", b"hell");
        let dest = d.path().join("a.bin");
        let opts = FinalizeOptions { expected_len: Some(5), ..Default::default() };
        assert!(matches!(finalize(&t, &dest, &opts), Err(FinalizeError::SizeMismatch { .. })));
        assert!(t.exists() && !dest.exists());
    }

    #[test]
    fn hash_mismatch_is_rejected() {
        let d = tempfile::tempdir().unwrap();
        let t = write(d.path(), "a.part", b"hello");
        let dest = d.path().join("a.bin");
        let opts = FinalizeOptions { expected_sha256: Some("00".repeat(32)), ..Default::default() };
        assert!(matches!(finalize(&t, &dest, &opts), Err(FinalizeError::HashMismatch { .. })));
        assert!(!dest.exists());
    }

    #[test]
    fn refuses_to_overwrite_by_default() {
        let d = tempfile::tempdir().unwrap();
        let t = write(d.path(), "a.part", b"new");
        let dest = write(d.path(), "a.bin", b"old");
        assert!(matches!(finalize(&t, &dest, &FinalizeOptions::default()), Err(FinalizeError::DestinationExists(_))));
        assert_eq!(fs::read(&dest).unwrap(), b"old");
    }
}
