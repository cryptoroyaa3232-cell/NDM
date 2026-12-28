use crate::engine::ProgressFn;
use crate::error::DownloadError;
use crate::state::{self, PersistedState, STATE_VERSION, SourceIdentity};
use bytes::Bytes;
use nova_integrity::RangeSet;
use std::fs::File;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::Receiver;

/// How often the UI is told about progress.
const PROGRESS_EVERY: Duration = Duration::from_millis(100);
/// `sync_data` blocks the writer (and so every connection) until the disk catches up; a few seconds of
/// re-download after a crash is cheaper than stalling the transfer every second.
const PERSIST_EVERY: Duration = Duration::from_secs(4);

pub(crate) struct Block {
    pub offset: u64,
    pub data: Bytes,
}

#[cfg(unix)]
fn write_all_at(f: &File, buf: &[u8], off: u64) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::write_all_at(f, buf, off)
}

#[cfg(windows)]
fn write_all_at(f: &File, mut buf: &[u8], mut off: u64) -> std::io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        let n = f.seek_write(buf, off)?;
        if n == 0 {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        buf = &buf[n..];
        off += n as u64;
    }
    Ok(())
}

pub(crate) struct WriterSetup {
    pub file: File,
    pub ranges: RangeSet,
    pub state_path: PathBuf,
    pub url: String,
    pub source: SourceIdentity,
    pub progress: Option<ProgressFn>,
    /// Keep a hash of every finished piece in the state file.
    pub hash_blocks: bool,
}

/// Single owner of the output file. A range becomes "done" only after its
/// bytes were written, and state is persisted only after `sync_data`, so the
/// persisted ranges never claim more than the disk holds.
pub(crate) fn run(mut rx: Receiver<Block>, setup: WriterSetup) -> Result<RangeSet, DownloadError> {
    let WriterSetup { file, mut ranges, state_path, url, source, progress, hash_blocks } = setup;
    let mut blocks = std::collections::BTreeMap::<u64, String>::new();
    let mut last_persist = Instant::now();
    let mut last_progress = Instant::now();
    let mut dirty = false;

    let mut persist = |file: &File, ranges: &RangeSet| -> Result<(), DownloadError> {
        file.sync_data()?;
        if hash_blocks {
            let total = ranges.total();
            for r in ranges.ranges() {
                let mut i = r.start.div_ceil(state::BLOCK);
                while i * state::BLOCK < total && ((i + 1) * state::BLOCK).min(total) <= r.end {
                    if let std::collections::btree_map::Entry::Vacant(v) = blocks.entry(i) {
                        v.insert(state::block_hash(file, i, total)?);
                    }
                    i += 1;
                }
            }
        }
        let st = PersistedState {
            version: STATE_VERSION,
            url: url.clone(),
            source: source.clone(),
            ranges: ranges.ranges().to_vec(),
            blocks: blocks.iter().map(|(i, h)| (*i, h.clone())).collect(),
        };
        state::save(&state_path, &st)?;
        Ok(())
    };

    while let Some(block) = rx.blocking_recv() {
        let len = block.data.len() as u64;
        write_all_at(&file, &block.data, block.offset)?;
        ranges.insert(block.offset, block.offset + len).map_err(|e| DownloadError::Protocol(e.to_string()))?;
        dirty = true;
        // The UI only needs a few updates a second; per-block callbacks only burn CPU on locks and events.
        if let Some(cb) = &progress
            && last_progress.elapsed() >= PROGRESS_EVERY
        {
            cb(crate::engine::Progress { downloaded: ranges.completed_bytes(), total: Some(ranges.total()) });
            last_progress = Instant::now();
        }
        if last_persist.elapsed() >= PERSIST_EVERY {
            persist(&file, &ranges)?;
            last_persist = Instant::now();
            dirty = false;
        }
    }
    if let Some(cb) = &progress {
        cb(crate::engine::Progress { downloaded: ranges.completed_bytes(), total: Some(ranges.total()) });
    }
    if dirty {
        persist(&file, &ranges)?;
    }
    Ok(ranges)
}
