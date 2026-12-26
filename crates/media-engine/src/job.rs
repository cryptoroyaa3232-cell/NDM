//! Executes a [`DownloadPlan`]: resolve → download every stream → combine →
//! validate → publish. Nothing is published unless validation passes.

use crate::error::MediaError;
use crate::ffmpeg::{Tools, ValidationExpectation, ValidationReport};
use crate::hls::{self, ParsedHls};
use crate::types::{DownloadPlan, PlannedStream, StreamRole, StreamSource};
use futures_util::{StreamExt, TryStreamExt, stream};
use nova_download_core::{CancellationToken, DownloadError, DownloadOptions, Downloader};
use nova_integrity::{FinalizeOptions, finalize};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Resolving,
    Downloading,
    Muxing,
    Validating,
    Publishing,
    Done,
}

#[derive(Debug, Clone)]
pub enum JobEvent {
    Stage(Stage),
    /// Byte progress of a single-file stream.
    Stream {
        index: usize,
        downloaded: u64,
        total: Option<u64>,
    },
    /// Progress of a segmented stream.
    Segments {
        index: usize,
        done: usize,
        total: usize,
    },
}

pub type JobEventFn = Arc<dyn Fn(JobEvent) + Send + Sync>;

#[derive(Debug, Clone)]
pub struct JobSettings {
    pub segment_concurrency: usize,
    pub connections: usize,
    pub deep_decode: bool,
    pub overwrite: bool,
}

impl Default for JobSettings {
    fn default() -> Self {
        Self { segment_concurrency: 6, connections: 4, deep_decode: true, overwrite: false }
    }
}

#[derive(Debug)]
pub struct MediaJobOutcome {
    pub path: PathBuf,
    pub bytes: u64,
    pub report: Option<ValidationReport>,
}

pub struct MediaJob {
    downloader: Arc<Downloader>,
    tools: Arc<Tools>,
    settings: JobSettings,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
enum Resolved {
    File { url: String },
    Segments { init: Option<String>, segments: Vec<String> },
}

fn strip_query(u: &str) -> String {
    Url::parse(u).map_or_else(
        |_| u.to_string(),
        |mut p| {
            p.set_query(None);
            p.set_fragment(None);
            p.to_string()
        },
    )
}

/// Identity of a resolved plan that survives re-signed URLs (query strings).
fn fingerprint(resolved: &[Resolved]) -> String {
    let norm: Vec<_> = resolved
        .iter()
        .map(|r| match r {
            Resolved::File { .. } => "file".to_string(),
            Resolved::Segments { init, segments } => format!(
                "{}|{}",
                init.as_deref().map(strip_query).unwrap_or_default(),
                segments.iter().map(|s| strip_query(s)).collect::<Vec<_>>().join(",")
            ),
        })
        .collect();
    norm.join("\n")
}

impl MediaJob {
    pub fn new(downloader: Arc<Downloader>, tools: Arc<Tools>, settings: JobSettings) -> Self {
        Self { downloader, tools, settings }
    }

    pub async fn run(
        &self,
        plan: &DownloadPlan,
        dest: &Path,
        on_event: Option<JobEventFn>,
        cancel: &CancellationToken,
    ) -> Result<MediaJobOutcome, MediaError> {
        let emit = |e: JobEvent| {
            if let Some(f) = &on_event {
                f(e);
            }
        };
        if dest.exists() && !self.settings.overwrite {
            return Err(MediaError::Download(DownloadError::DestinationExists(dest.to_path_buf())));
        }
        let name = dest.file_name().and_then(|n| n.to_str()).unwrap_or("media");
        let workdir = dest.with_file_name(format!("{name}.nova-work"));
        std::fs::create_dir_all(&workdir)?;

        emit(JobEvent::Stage(Stage::Resolving));
        let mut resolved = Vec::new();
        for s in &plan.streams {
            resolved.push(self.resolve(s).await?);
        }
        self.discard_stale_segments(&workdir, &resolved)?;

        emit(JobEvent::Stage(Stage::Downloading));
        let mut files = Vec::new();
        for (i, (stream, res)) in plan.streams.iter().zip(&resolved).enumerate() {
            let result = self.fetch_stream(i, stream, res, &workdir, on_event.clone(), cancel).await;
            match result {
                Ok(p) => files.push(p),
                Err(MediaError::Cancelled) => return Err(MediaError::Cancelled),
                Err(e @ MediaError::SourceChanged(_)) => return Err(e),
                Err(e) if stream.role == StreamRole::Audio => {
                    tracing::warn!(error = %e, "audio stream failed");
                    return Err(MediaError::AudioStreamMissing);
                }
                Err(e) => return Err(e),
            }
        }

        let out_ext = plan.output_ext.as_str();
        let candidate = workdir.join(format!("out.{out_ext}"));
        let _ = std::fs::remove_file(&candidate);
        let is_file_only = !plan.expects_video() && !plan.expects_audio();
        let single_copy =
            files.len() == 1 && matches!(resolved[0], Resolved::File { .. }) && plan.streams[0].ext == out_ext;

        let report = if is_file_only {
            std::fs::rename(&files[0], &candidate)?;
            emit(JobEvent::Stage(Stage::Validating));
            check_image_magic(&candidate)?;
            None
        } else {
            if single_copy {
                std::fs::rename(&files[0], &candidate)?;
            } else {
                emit(JobEvent::Stage(Stage::Muxing));
                self.tools.mux(&files, &candidate, out_ext, plan.mux.allow_reencode, cancel).await?;
            }
            emit(JobEvent::Stage(Stage::Validating));
            let expect = ValidationExpectation {
                video: plan.expects_video(),
                audio: plan.expects_audio(),
                duration: plan.expected_duration,
                deep_decode: self.settings.deep_decode,
            };
            match self.tools.validate(&candidate, &expect, cancel).await {
                Ok(r) => Some(r),
                Err(e @ MediaError::ValidationFailed(_)) => {
                    // Corrupt input is useless for a retry; start clean next time.
                    let _ = std::fs::remove_dir_all(&workdir);
                    return Err(e);
                }
                Err(e) => return Err(e),
            }
        };

        emit(JobEvent::Stage(Stage::Publishing));
        let bytes = std::fs::metadata(&candidate)?.len();
        finalize(&candidate, dest, &FinalizeOptions { overwrite: self.settings.overwrite, ..Default::default() })
            .map_err(|e| MediaError::Download(e.into()))?;
        let _ = std::fs::remove_dir_all(&workdir);
        emit(JobEvent::Stage(Stage::Done));
        Ok(MediaJobOutcome { path: dest.to_path_buf(), bytes, report })
    }

    async fn resolve(&self, s: &PlannedStream) -> Result<Resolved, MediaError> {
        match &s.source {
            StreamSource::Progressive { url } => Ok(Resolved::File { url: url.clone() }),
            StreamSource::Segments { init, segments } => {
                Ok(Resolved::Segments { init: init.clone(), segments: segments.clone() })
            }
            StreamSource::Hls { playlist_url } => {
                let mut url = Url::parse(playlist_url).map_err(|_| MediaError::UnsupportedSource)?;
                for _ in 0..2 {
                    let body = self.downloader.fetch_bytes(url.as_str(), &s.headers, 8 * 1024 * 1024).await?;
                    match hls::parse(&url, &body)? {
                        ParsedHls::Media(m) => {
                            return Ok(Resolved::Segments {
                                init: m.init.map(|u| u.to_string()),
                                segments: m.segments.into_iter().map(|u| u.to_string()).collect(),
                            });
                        }
                        ParsedHls::Master(vars) => {
                            let best = vars
                                .into_iter()
                                .max_by_key(|v| (v.height.unwrap_or(0), v.bandwidth))
                                .expect("parser guarantees a variant");
                            url = best.url;
                        }
                    }
                }
                Err(MediaError::BadManifest("playlist nesting is too deep".into()))
            }
        }
    }

    /// Segment files from a different version of the stream must never be mixed in.
    fn discard_stale_segments(&self, workdir: &Path, resolved: &[Resolved]) -> Result<(), MediaError> {
        let fp_path = workdir.join("plan.fingerprint");
        let fp = fingerprint(resolved);
        if std::fs::read_to_string(&fp_path).is_ok_and(|old| old != fp) {
            for entry in std::fs::read_dir(workdir)? {
                let p = entry?.path();
                if p.extension().is_some_and(|e| e == "seg") {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
        std::fs::write(fp_path, fp)?;
        Ok(())
    }

    async fn fetch_stream(
        &self,
        index: usize,
        stream: &PlannedStream,
        res: &Resolved,
        workdir: &Path,
        on_event: Option<JobEventFn>,
        cancel: &CancellationToken,
    ) -> Result<PathBuf, MediaError> {
        let opts = |connections: usize, progress: Option<nova_download_core::ProgressFn>| DownloadOptions {
            connections,
            headers: stream.headers.clone(),
            overwrite: true,
            progress,
            ..Default::default()
        };
        match res {
            Resolved::File { url } => {
                let dest = workdir.join(format!("s{index}.{}", stream.ext));
                if let Ok(meta) = std::fs::metadata(&dest) {
                    // Verified complete in an earlier run. Still reported, or the progress of a continued job would
                    // start from zero.
                    if let Some(f) = &on_event {
                        f(JobEvent::Stream { index, downloaded: meta.len(), total: Some(meta.len()) });
                    }
                    return Ok(dest);
                }
                let ev = on_event.clone();
                let progress: nova_download_core::ProgressFn = Arc::new(move |p| {
                    if let Some(f) = &ev {
                        f(JobEvent::Stream { index, downloaded: p.downloaded, total: p.total });
                    }
                });
                self.downloader.download(url, &dest, &opts(self.settings.connections, Some(progress)), cancel).await?;
                Ok(dest)
            }
            Resolved::Segments { init, segments } => {
                let ext = if init.is_some() { "mp4" } else { "ts" };
                let target = workdir.join(format!("s{index}.{ext}"));
                if target.exists() {
                    if let Some(f) = &on_event {
                        let total = segments.len() + usize::from(init.is_some());
                        f(JobEvent::Segments { index, done: total, total });
                    }
                    return Ok(target);
                }
                let mut jobs: Vec<(PathBuf, String)> = Vec::new();
                if let Some(u) = init {
                    jobs.push((workdir.join(format!("s{index}-init.seg")), u.clone()));
                }
                for (n, u) in segments.iter().enumerate() {
                    jobs.push((workdir.join(format!("s{index}-{n:06}.seg")), u.clone()));
                }
                let total = jobs.len();
                let done = Arc::new(AtomicUsize::new(jobs.iter().filter(|(p, _)| p.exists()).count()));
                let concurrency = self.settings.segment_concurrency.clamp(1, 16);
                stream::iter(jobs.iter().cloned())
                    .map(Ok::<_, MediaError>)
                    .try_for_each_concurrent(concurrency, |(path, url)| {
                        let (done, ev, o) = (Arc::clone(&done), on_event.clone(), opts(1, None));
                        async move {
                            if !path.exists() {
                                self.downloader.download(&url, &path, &o, cancel).await?;
                            }
                            let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                            if let Some(f) = ev {
                                f(JobEvent::Segments { index, done: n.min(total), total });
                            }
                            Ok(())
                        }
                    })
                    .await?;
                let missing = jobs.iter().filter(|(p, _)| !p.exists()).count();
                if missing > 0 {
                    return Err(MediaError::VideoStreamIncomplete(format!("{missing} segments are missing")));
                }
                let parts: Vec<PathBuf> = jobs.into_iter().map(|(p, _)| p).collect();
                let target2 = target.clone();
                tokio::task::spawn_blocking(move || concat_files(&parts, &target2))
                    .await
                    .map_err(|e| MediaError::Tool(format!("concat task failed: {e}")))??;
                Ok(target)
            }
        }
    }
}

/// Concatenates in order into a temp file, then renames, so a half-written
/// stream never carries its final name.
fn concat_files(parts: &[PathBuf], target: &Path) -> Result<(), MediaError> {
    let tmp = target.with_extension("concat-tmp");
    {
        let mut out = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        for p in parts {
            std::io::copy(&mut std::fs::File::open(p)?, &mut out)?;
        }
        std::io::Write::flush(&mut out)?;
    }
    std::fs::rename(&tmp, target)?;
    for p in parts {
        let _ = std::fs::remove_file(p);
    }
    Ok(())
}

fn check_image_magic(path: &Path) -> Result<(), MediaError> {
    let mut head = [0u8; 12];
    let n = std::io::Read::read(&mut std::fs::File::open(path)?, &mut head)?;
    let head = &head[..n];
    let ok = head.starts_with(&[0xFF, 0xD8, 0xFF])
        || head.starts_with(b"\x89PNG")
        || head.starts_with(b"GIF8")
        || (head.starts_with(b"RIFF") && head.len() >= 12 && &head[8..12] == b"WEBP");
    if ok { Ok(()) } else { Err(MediaError::ValidationFailed("the downloaded file is not a valid image".into())) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_ignores_signed_query_strings_but_not_paths() {
        let a = vec![Resolved::Segments {
            init: None,
            segments: vec!["https://c.test/s/1.ts?sig=aaa".into(), "https://c.test/s/2.ts?sig=aaa".into()],
        }];
        let b = vec![Resolved::Segments {
            init: None,
            segments: vec!["https://c.test/s/1.ts?sig=bbb".into(), "https://c.test/s/2.ts?sig=bbb".into()],
        }];
        let c = vec![Resolved::Segments {
            init: None,
            segments: vec!["https://c.test/s/1.ts".into(), "https://c.test/s/3.ts".into()],
        }];
        assert_eq!(fingerprint(&a), fingerprint(&b));
        assert_ne!(fingerprint(&a), fingerprint(&c));
    }

    #[test]
    fn image_magic_bytes_are_checked() {
        let d = tempfile::tempdir().unwrap();
        let good = d.path().join("a.jpg");
        std::fs::write(&good, [0xFF, 0xD8, 0xFF, 0xE0, 0, 0]).unwrap();
        assert!(check_image_magic(&good).is_ok());
        let bad = d.path().join("b.jpg");
        std::fs::write(&bad, b"<html>login</html>").unwrap();
        assert!(check_image_magic(&bad).is_err());
    }
}
