#![allow(dead_code)]
//! Test origin serving a directory (with Range support) and ffmpeg fixtures.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

pub struct DirServer {
    pub addr: String,
    stop: Arc<AtomicBool>,
}

impl DirServer {
    pub fn start(root: PathBuf) -> Self {
        Self::start_slow(root, 0)
    }

    /// Like `start`, but sleeps `chunk_delay_ms` after every 16 KiB of body.
    pub fn start_slow(root: PathBuf, chunk_delay_ms: u64) -> Self {
        Self::launch(root, chunk_delay_ms, None)
    }

    /// An origin that answers `401 Unauthorized` unless the request carries HTTP Basic credentials for `user`/`pass`.
    pub fn start_with_auth(root: PathBuf, user: &str, pass: &str) -> Self {
        Self::launch(root, 0, Some(format!("Basic {}", base64(format!("{user}:{pass}").as_bytes()))))
    }

    fn launch(root: PathBuf, chunk_delay_ms: u64, auth: Option<String>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let stop = Arc::new(AtomicBool::new(false));
        let st = Arc::clone(&stop);
        thread::spawn(move || {
            while !st.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((s, _)) => {
                        let (root, auth) = (root.clone(), auth.clone());
                        thread::spawn(move || serve(s, &root, chunk_delay_ms, auth.as_deref()));
                    }
                    Err(_) => thread::sleep(std::time::Duration::from_millis(2)),
                }
            }
        });
        Self { addr, stop }
    }
    pub fn url(&self, path: &str) -> String {
        format!("http://{}/{}", self.addr, path)
    }
}

impl Drop for DirServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn content_type(p: &str) -> &'static str {
    match p.rsplit('.').next().unwrap_or("") {
        "m3u8" => "application/vnd.apple.mpegurl",
        "mpd" => "application/dash+xml",
        "mp4" | "m4s" => "video/mp4",
        "m4a" => "audio/mp4",
        "ts" => "video/mp2t",
        "html" | "htm" => "text/html; charset=utf-8",
        "txt" => "text/plain",
        "jpg" => "image/jpeg",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in data.chunks(3) {
        let n =
            (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                out.push(T[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn serve(mut s: TcpStream, root: &Path, chunk_delay_ms: u64, auth: Option<&str>) {
    let _ = s.set_nonblocking(false);
    let mut buf = Vec::new();
    let mut tmp = [0u8; 2048];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        match s.read(&mut tmp) {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
        }
    }
    let text = String::from_utf8_lossy(&buf).into_owned();
    let path = text
        .lines()
        .next()
        .and_then(|l| l.split(' ').nth(1))
        .unwrap_or("/")
        .split('?')
        .next()
        .unwrap_or("/")
        .trim_start_matches('/')
        .to_string();
    let range = text.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("range: bytes=").map(str::to_owned));
    if let Some(want) = auth {
        let got =
            text.lines().find_map(|l| l.strip_prefix("Authorization: ").or_else(|| l.strip_prefix("authorization: ")));
        if got.map(str::trim) != Some(want) {
            let _ = s.write_all(
                b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"nova\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
            return;
        }
    }
    let file = root.join(&path);
    if path.contains("..") || !file.is_file() {
        let _ = s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    }
    let body = std::fs::read(&file).unwrap();
    let total = body.len();
    let (status, slice, extra) = match range.as_deref().and_then(|r| r.split_once('-')) {
        Some((a, b)) if !a.is_empty() => {
            let a: usize = a.parse().unwrap_or(0);
            let b: usize = b.parse().unwrap_or(total - 1).min(total - 1);
            ("206 Partial Content", &body[a..=b], format!("Content-Range: bytes {a}-{b}/{total}\r\n"))
        }
        _ => ("200 OK", &body[..], String::new()),
    };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {}\r\nAccept-Ranges: bytes\r\nETag: \"{}-{}\"\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n",
        content_type(&path),
        total,
        path.len(),
        slice.len()
    );
    let _ = s.write_all(head.as_bytes());
    for piece in slice.chunks(16 * 1024) {
        if s.write_all(piece).is_err() {
            return;
        }
        if chunk_delay_ms > 0 {
            thread::sleep(std::time::Duration::from_millis(chunk_delay_ms));
        }
    }
}

/// What running `<tool> -version` said, or why it could not run.
fn tool_version(tool: &str) -> Result<String, String> {
    let out = Command::new(tool).arg("-version").output().map_err(|e| format!("{tool}: cannot be started ({e})"))?;
    if !out.status.success() {
        return Err(format!("{tool}: exited with {}", out.status));
    }
    Ok(String::from_utf8_lossy(&out.stdout).lines().next().unwrap_or("").to_string())
}

/// `Ok(true)` when both tools run; `Ok(false)` when they do not and skipping is allowed; `Err` (with the reason for
/// each tool) when they do not and `require` is set, so that a missing tool in CI is a failure and never a silent skip.
fn check_tools(require: bool, probe: impl Fn(&str) -> Result<String, String>) -> Result<bool, String> {
    let problems: Vec<String> = ["ffmpeg", "ffprobe"].iter().filter_map(|t| probe(t).err()).collect();
    match (problems.is_empty(), require) {
        (true, _) => Ok(true),
        (false, false) => Ok(false),
        (false, true) => Err(format!(
            "FFmpeg is required here (NDM_REQUIRE_FFMPEG is set) but is not usable: {}. PATH = {}",
            problems.join("; "),
            std::env::var("PATH").unwrap_or_default()
        )),
    }
}

/// True when FFmpeg and FFprobe run. If `NDM_REQUIRE_FFMPEG` is set (CI sets it) a missing or broken tool panics with
/// the reason instead of returning false, so the media tests cannot be skipped by accident.
pub fn have_ffmpeg() -> bool {
    let require = std::env::var("NDM_REQUIRE_FFMPEG").is_ok_and(|v| !v.is_empty() && v != "0");
    check_tools(require, tool_version).unwrap_or_else(|why| panic!("{why}"))
}

pub fn ffmpeg(args: &[&str]) {
    ffmpeg_run(None, args);
}

/// Like [`ffmpeg`], but runs inside `dir`, so relative output names land there. Use it for muxers that write several
/// files next to the output (DASH, HLS): ffmpeg's DASH muxer finds "next to the output" by looking for `/` in the
/// path, so on Windows an absolute `C:\dir\manifest.mpd` makes it write the segments into the working directory.
pub fn ffmpeg_in(dir: &Path, args: &[&str]) {
    ffmpeg_run(Some(dir), args);
}

fn ffmpeg_run(dir: Option<&Path>, args: &[&str]) {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-v", "error", "-y"]).args(args);
    if let Some(d) = dir {
        cmd.current_dir(d);
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "ffmpeg failed: {}", String::from_utf8_lossy(&out.stderr));
}

/// 3-second fixtures: `video.mp4` (no audio), `audio.m4a`, `muxed.mp4`.
pub fn make_fixtures(dir: &Path) {
    let p = |n: &str| dir.join(n).to_string_lossy().into_owned();
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "testsrc=duration=3:size=320x240:rate=25",
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "-movflags",
        "+faststart",
        &p("video.mp4"),
    ]);
    ffmpeg(&["-f", "lavfi", "-i", "sine=frequency=440:duration=3", "-c:a", "aac", &p("audio.m4a")]);
    ffmpeg(&["-i", &p("video.mp4"), "-i", &p("audio.m4a"), "-c", "copy", "-movflags", "+faststart", &p("muxed.mp4")]);
}

#[cfg(test)]
mod tool_tests {
    use super::check_tools;

    fn found(_: &str) -> Result<String, String> {
        Ok("ffmpeg version x".into())
    }
    fn only_ffmpeg(t: &str) -> Result<String, String> {
        if t == "ffmpeg" { Ok("v".into()) } else { Err(format!("{t}: cannot be started (not found)")) }
    }
    fn none(t: &str) -> Result<String, String> {
        Err(format!("{t}: cannot be started (not found)"))
    }

    #[test]
    fn both_tools_present_is_true_either_way() {
        assert_eq!(check_tools(false, found), Ok(true));
        assert_eq!(check_tools(true, found), Ok(true));
    }

    #[test]
    fn a_missing_tool_may_skip_locally() {
        assert_eq!(check_tools(false, none), Ok(false));
        assert_eq!(check_tools(false, only_ffmpeg), Ok(false));
    }

    #[test]
    fn a_missing_tool_is_a_failure_when_required_and_says_which() {
        let e = check_tools(true, only_ffmpeg).unwrap_err();
        assert!(e.contains("ffprobe") && !e.contains("ffmpeg: cannot"), "{e}");
        let e = check_tools(true, none).unwrap_err();
        assert!(
            e.contains("NDM_REQUIRE_FFMPEG") && e.contains("ffmpeg") && e.contains("ffprobe") && e.contains("PATH"),
            "{e}"
        );
    }
}
