use nova_integrity::ByteRange;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub(crate) const STATE_VERSION: u32 = 1;

pub(crate) fn temp_path(dest: &Path) -> PathBuf {
    sibling(dest, ".nova-part")
}

pub(crate) fn state_path(dest: &Path) -> PathBuf {
    sibling(dest, ".nova-state")
}

fn sibling(dest: &Path, suffix: &str) -> PathBuf {
    let mut name = dest.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(suffix);
    dest.with_file_name(name)
}

/// What identifies a particular version of the remote file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SourceIdentity {
    pub total: u64,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

impl SourceIdentity {
    /// Resuming is only safe when the server gives us a validator.
    pub fn is_reliable(&self) -> bool {
        self.strong_etag().is_some() || self.last_modified.is_some()
    }

    pub fn strong_etag(&self) -> Option<&str> {
        self.etag.as_deref().filter(|e| !e.starts_with("W/"))
    }

    /// What the validators alone say about data saved from `old`, now that the server reports `self`.
    pub fn compare(&self, old: &Self) -> Saved {
        if old.total != self.total {
            return Saved::Changed;
        }
        if self.is_reliable() && old == self {
            return Saved::Same;
        }
        match (old.strong_etag(), self.strong_etag()) {
            (Some(a), Some(b)) if a != b => Saved::Changed,
            // No validator at all, or only another mirror's date: they cannot tell. The bytes can.
            _ => Saved::Unsure,
        }
    }

    /// Value for the `If-Range` header, if a validator exists.
    pub fn if_range(&self) -> Option<&str> {
        self.strong_etag().or(self.last_modified.as_deref())
    }
}

/// Whether a partial file still belongs to the remote file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Saved {
    Same,
    Changed,
    /// Only comparing bytes can decide.
    Unsure,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct PersistedState {
    pub version: u32,
    pub url: String,
    pub source: SourceIdentity,
    pub ranges: Vec<ByteRange>,
    /// SHA-256 of finished pieces of [`BLOCK`] bytes, so damage on disk is noticed before resuming.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocks: Vec<(u64, String)>,
}

pub(crate) const BLOCK: u64 = 4 * 1024 * 1024;

/// Reads block `index` of a file of `total` bytes and returns its hash.
pub(crate) fn block_hash(file: &std::fs::File, index: u64, total: u64) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Seek, SeekFrom};
    let (start, end) = (index * BLOCK, ((index + 1) * BLOCK).min(total));
    let mut file = file;
    file.seek(SeekFrom::Start(start))?;
    let mut data = vec![0; end.saturating_sub(start) as usize];
    file.read_exact(&mut data)?;
    Ok(Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect())
}

/// `ranges` without the saved pieces whose bytes on disk are no longer what was received.
pub(crate) fn drop_damaged(
    temp: &Path,
    total: u64,
    ranges: Vec<ByteRange>,
    blocks: &[(u64, String)],
) -> std::io::Result<Vec<ByteRange>> {
    let file = std::fs::File::open(temp)?;
    let mut out = ranges;
    for (index, hash) in blocks {
        if index.saturating_mul(BLOCK) >= total || block_hash(&file, *index, total)? == *hash {
            continue;
        }
        tracing::warn!(block = index, "a saved piece is damaged; it will be downloaded again");
        let (start, end) = (index * BLOCK, ((index + 1) * BLOCK).min(total));
        out = out
            .into_iter()
            .flat_map(|r| {
                let before = (r.start < start).then(|| ByteRange::new(r.start, r.end.min(start)));
                let after = (r.end > end).then(|| ByteRange::new(r.start.max(end), r.end));
                before.into_iter().chain(after)
            })
            .collect();
    }
    Ok(out)
}

pub(crate) fn load(path: &Path) -> Option<PersistedState> {
    let data = std::fs::read(path).ok()?;
    let st: PersistedState = serde_json::from_slice(&data).ok()?;
    (st.version == STATE_VERSION).then_some(st)
}

/// Writes atomically so a crash never leaves half a state file.
pub(crate) fn save(path: &Path, state: &PersistedState) -> std::io::Result<()> {
    let tmp = sibling(path, ".tmp");
    std::fs::write(&tmp, serde_json::to_vec(state).map_err(std::io::Error::other)?)?;
    std::fs::rename(&tmp, path)
}

pub(crate) fn remove_all(dest: &Path) {
    let _ = std::fs::remove_file(temp_path(dest));
    let _ = std::fs::remove_file(state_path(dest));
}
