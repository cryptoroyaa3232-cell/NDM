//! FFmpeg/FFprobe integration. Both always run as separate, cancellable,
//! time-limited processes; CPU use is bounded with `-threads`.

use crate::error::MediaError;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone)]
pub struct FfmpegConfig {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    /// Upper bound for encoder/decoder threads (CPU limit).
    pub threads: Option<u32>,
    pub timeout: Duration,
}

impl Default for FfmpegConfig {
    fn default() -> Self {
        Self {
            ffmpeg: "ffmpeg".into(),
            ffprobe: "ffprobe".into(),
            threads: Some(2),
            timeout: Duration::from_secs(60 * 60),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ValidationExpectation {
    pub video: bool,
    pub audio: bool,
    pub duration: Option<f64>,
    /// Decode the whole file once to catch truncation and corrupt packets.
    pub deep_decode: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ValidationReport {
    pub container: String,
    pub duration: f64,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub decoded_fully: bool,
}

#[derive(Debug, Deserialize)]
struct ProbeOut {
    #[serde(default)]
    streams: Vec<ProbeStream>,
    format: Option<ProbeFormat>,
}

#[derive(Debug, Deserialize)]
struct ProbeStream {
    codec_type: Option<String>,
    codec_name: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct ProbeFormat {
    format_name: Option<String>,
    duration: Option<String>,
}

pub struct Tools {
    cfg: FfmpegConfig,
}

struct ToolOutput {
    success: bool,
    stdout: Vec<u8>,
    stderr: String,
}

const READ_CHUNK_SIZE: usize = 16 * 1024;

async fn read_capped<R: AsyncRead + Unpin>(mut r: R, cap: usize) -> std::io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    // Keep the scratch buffer on the heap: this function is embedded in the
    // async tools-status future, and an inline 16 KiB array multiplies its
    // stack footprint when stdout/stderr readers are joined.
    let mut chunk = vec![0u8; READ_CHUNK_SIZE];
    loop {
        let n = r.read(&mut chunk).await?;
        if n == 0 {
            return Ok(buf);
        }
        if buf.len() < cap {
            buf.extend_from_slice(&chunk[..n.min(cap - buf.len())]);
        }
    }
}

fn format_for(ext: &str) -> &'static str {
    match ext {
        "mp4" | "m4v" => "mp4",
        "m4a" => "ipod",
        "mkv" => "matroska",
        "webm" => "webm",
        "mp3" => "mp3",
        "ogg" | "opus" => "ogg",
        "ts" => "mpegts",
        _ => "matroska",
    }
}

impl Tools {
    pub fn new(cfg: FfmpegConfig) -> Self {
        Self { cfg }
    }

    async fn run(&self, program: &Path, args: &[String], cancel: &CancellationToken) -> Result<ToolOutput, MediaError> {
        let mut cmd = Command::new(program);
        cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        let mut child =
            cmd.spawn().map_err(|e| MediaError::Tool(format!("cannot start {}: {e}", program.display())))?;
        let out = child.stdout.take().expect("piped");
        let err = child.stderr.take().expect("piped");
        let work = async {
            let (o, e) = tokio::join!(read_capped(out, 8 * 1024 * 1024), read_capped(err, 64 * 1024));
            let status = child.wait().await?;
            Ok::<_, std::io::Error>(ToolOutput {
                success: status.success(),
                stdout: o?,
                stderr: String::from_utf8_lossy(&e?).into_owned(),
            })
        };
        // Dropping `work` on cancel/timeout kills the child (kill_on_drop).
        tokio::select! {
            _ = cancel.cancelled() => Err(MediaError::Cancelled),
            r = tokio::time::timeout(self.cfg.timeout, work) => match r {
                Err(_) => Err(MediaError::Tool(format!("{} timed out", program.display()))),
                Ok(r) => r.map_err(MediaError::Io),
            },
        }
    }

    /// Confirms both tools start; returns the ffmpeg version line.
    pub async fn check(&self, cancel: &CancellationToken) -> Result<String, MediaError> {
        let out = self.run(&self.cfg.ffmpeg, &["-version".into()], cancel).await?;
        if !out.success {
            return Err(MediaError::Tool("ffmpeg -version failed".into()));
        }
        let probe = self.run(&self.cfg.ffprobe, &["-version".into()], cancel).await?;
        if !probe.success {
            return Err(MediaError::Tool("ffprobe -version failed".into()));
        }
        Ok(String::from_utf8_lossy(&out.stdout).lines().next().unwrap_or("").to_string())
    }

    fn base_args(&self) -> Vec<String> {
        let mut a: Vec<String> = ["-hide_banner", "-nostdin", "-y", "-v", "error"].map(String::from).to_vec();
        if let Some(t) = self.cfg.threads {
            a.extend(["-threads".into(), t.to_string()]);
        }
        a
    }

    /// Combines `inputs` into `out`. Stream copy first; re-encoding only when
    /// `allow_reencode` is set and copying is impossible.
    pub async fn mux(
        &self,
        inputs: &[PathBuf],
        out: &Path,
        ext: &str,
        allow_reencode: bool,
        cancel: &CancellationToken,
    ) -> Result<(), MediaError> {
        let build = |reencode: bool| {
            let mut a = self.base_args();
            for i in inputs {
                a.extend(["-i".into(), i.to_string_lossy().into_owned()]);
            }
            if inputs.len() == 2 {
                a.extend(["-map", "0:v:0", "-map", "1:a:0"].map(String::from));
            } else {
                a.extend(["-map", "0:v:0?", "-map", "0:a:0?"].map(String::from));
            }
            if reencode {
                a.extend(["-c:v", "libx264", "-c:a", "aac"].map(String::from));
            } else {
                a.extend(["-c", "copy"].map(String::from));
            }
            if matches!(ext, "mp4" | "m4a" | "m4v") {
                a.extend(["-movflags", "+faststart"].map(String::from));
            }
            a.extend(["-f".into(), format_for(ext).into(), out.to_string_lossy().into_owned()]);
            a
        };
        let first = self.run(&self.cfg.ffmpeg, &build(false), cancel).await?;
        if first.success {
            return Ok(());
        }
        let _ = std::fs::remove_file(out);
        if !allow_reencode {
            return Err(MediaError::MuxFailed(format!(
                "stream copy failed and re-encoding is not allowed: {}",
                tail(&first.stderr)
            )));
        }
        let second = self.run(&self.cfg.ffmpeg, &build(true), cancel).await?;
        if second.success {
            Ok(())
        } else {
            let _ = std::fs::remove_file(out);
            Err(MediaError::MuxFailed(tail(&second.stderr)))
        }
    }

    pub async fn probe(&self, file: &Path, cancel: &CancellationToken) -> Result<ValidationReport, MediaError> {
        let args = ["-v", "error", "-print_format", "json", "-show_format", "-show_streams"]
            .map(String::from)
            .into_iter()
            .chain([file.to_string_lossy().into_owned()])
            .collect::<Vec<_>>();
        let out = self.run(&self.cfg.ffprobe, &args, cancel).await?;
        if !out.success {
            return Err(MediaError::ValidationFailed(format!("ffprobe cannot read the file: {}", tail(&out.stderr))));
        }
        let parsed: ProbeOut = serde_json::from_slice(&out.stdout)
            .map_err(|e| MediaError::ValidationFailed(format!("unreadable ffprobe output: {e}")))?;
        let video =
            parsed.streams.iter().find(|s| s.codec_type.as_deref() == Some("video") && s.width.unwrap_or(0) > 0);
        let audio = parsed.streams.iter().find(|s| s.codec_type.as_deref() == Some("audio"));
        let fmt = parsed.format.ok_or_else(|| MediaError::ValidationFailed("no container information".into()))?;
        Ok(ValidationReport {
            container: fmt.format_name.unwrap_or_default(),
            duration: fmt.duration.and_then(|d| d.parse().ok()).unwrap_or(0.0),
            video_codec: video.and_then(|s| s.codec_name.clone()),
            audio_codec: audio.and_then(|s| s.codec_name.clone()),
            width: video.and_then(|s| s.width),
            height: video.and_then(|s| s.height),
            decoded_fully: false,
        })
    }

    /// Structural and (optionally) full-decode validation of a finished file.
    pub async fn validate(
        &self,
        file: &Path,
        expect: &ValidationExpectation,
        cancel: &CancellationToken,
    ) -> Result<ValidationReport, MediaError> {
        let mut report = self.probe(file, cancel).await?;
        if expect.video && report.video_codec.is_none() {
            return Err(MediaError::ValidationFailed("the expected video stream is missing".into()));
        }
        if expect.audio && report.audio_codec.is_none() {
            return Err(MediaError::ValidationFailed("the expected audio stream is missing".into()));
        }
        if report.duration <= 0.0 {
            return Err(MediaError::ValidationFailed("the file has no usable duration".into()));
        }
        if let Some(exp) = expect.duration {
            let tolerance = (exp * 0.05).max(2.0);
            if (report.duration - exp).abs() > tolerance {
                return Err(MediaError::ValidationFailed(format!(
                    "duration {:.1}s differs from the expected {:.1}s",
                    report.duration, exp
                )));
            }
        }
        if expect.deep_decode {
            let mut a = self.base_args();
            a.extend([
                "-xerror".into(),
                "-i".into(),
                file.to_string_lossy().into_owned(),
                "-f".into(),
                "null".into(),
                "-".into(),
            ]);
            let out = self.run(&self.cfg.ffmpeg, &a, cancel).await?;
            if !out.success || !out.stderr.trim().is_empty() {
                return Err(MediaError::ValidationFailed(format!("decoding reported errors: {}", tail(&out.stderr))));
            }
            report.decoded_fully = true;
        }
        Ok(report)
    }
}

fn tail(s: &str) -> String {
    let t = s.trim();
    let start = t.len().saturating_sub(300);
    let mut i = start;
    while !t.is_char_boundary(i) {
        i += 1;
    }
    t[i..].to_string()
}


#[cfg(test)]
mod stack_tests {
    use super::read_capped;

    #[test]
    fn read_capped_future_does_not_embed_a_large_scratch_buffer() {
        let future = read_capped(tokio::io::empty(), 1);
        assert!(
            std::mem::size_of_val(&future) < 1024,
            "read_capped future unexpectedly grew to {} bytes",
            std::mem::size_of_val(&future)
        );
    }
}
