//! Minimal HTTP/1.1 test origin with Range, validators and fault injection.
#![allow(dead_code)]

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

#[derive(Clone)]
pub struct Content {
    pub body: Vec<u8>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

pub struct Origin {
    pub addr: String,
    state: Arc<State>,
}

struct State {
    content: Mutex<Content>,
    ranges: AtomicBool,
    /// The first N responses carrying a body are cut after `cut_after` bytes.
    fail_first: AtomicUsize,
    cut_after: usize,
    log: Mutex<Vec<String>>,
    delay_ms: u64,
    stop: AtomicBool,
}

pub struct OriginBuilder {
    content: Content,
    ranges: bool,
    fail_first: usize,
    cut_after: usize,
    delay_ms: u64,
}

pub fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| ((i * 31 + i / 251) as u8).wrapping_add(seed)).collect()
}

impl OriginBuilder {
    pub fn new(body: Vec<u8>) -> Self {
        Self {
            content: Content { body, etag: Some("\"v1\"".into()), last_modified: None },
            ranges: true,
            fail_first: 0,
            cut_after: 0,
            delay_ms: 0,
        }
    }
    pub fn etag(mut self, e: Option<&str>) -> Self {
        self.content.etag = e.map(str::to_owned);
        self
    }
    pub fn last_modified(mut self, date: &str) -> Self {
        self.content.last_modified = Some(date.to_owned());
        self
    }
    pub fn no_ranges(mut self) -> Self {
        self.ranges = false;
        self
    }
    pub fn fail_first(mut self, n: usize, cut_after: usize) -> Self {
        self.fail_first = n;
        self.cut_after = cut_after;
        self
    }
    pub fn delay_ms(mut self, ms: u64) -> Self {
        self.delay_ms = ms;
        self
    }
    pub fn start(self) -> Origin {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let state = Arc::new(State {
            content: Mutex::new(self.content),
            ranges: AtomicBool::new(self.ranges),
            fail_first: AtomicUsize::new(self.fail_first),
            cut_after: self.cut_after,
            log: Mutex::new(Vec::new()),
            delay_ms: self.delay_ms,
            stop: AtomicBool::new(false),
        });
        let st = Arc::clone(&state);
        thread::spawn(move || {
            while !st.stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((s, _)) => {
                        let st = Arc::clone(&st);
                        thread::spawn(move || handle(s, st));
                    }
                    Err(_) => thread::sleep(std::time::Duration::from_millis(2)),
                }
            }
        });
        Origin { addr, state }
    }
}

impl Origin {
    pub fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.addr, path)
    }
    pub fn replace_content(&self, body: Vec<u8>, etag: Option<&str>) {
        *self.state.content.lock().unwrap() = Content { body, etag: etag.map(str::to_owned), last_modified: None };
    }
    /// The same file as another mirror would date it.
    pub fn set_last_modified(&self, date: &str) {
        self.state.content.lock().unwrap().last_modified = Some(date.to_owned());
    }
    pub fn set_ranges(&self, on: bool) {
        self.state.ranges.store(on, Ordering::Relaxed);
    }
    /// The next `n` responses (other than the probe) end without any body.
    pub fn fail_next(&self, n: usize) {
        self.state.fail_first.store(n, Ordering::SeqCst);
    }
    /// Range header values received so far (`-` for requests without one).
    pub fn range_requests(&self) -> Vec<String> {
        self.state.log.lock().unwrap().clone()
    }
    pub fn clear_log(&self) {
        self.state.log.lock().unwrap().clear();
    }
    /// Total bytes asked for through ranges, excluding the 1-byte probe.
    pub fn requested_bytes(&self, total: u64) -> u64 {
        self.range_requests()
            .iter()
            .filter_map(|r| parse_range(r, total))
            .filter(|(a, b)| !(*a == 0 && *b == 0))
            .map(|(a, b)| b - a + 1)
            .sum()
    }
}

impl Drop for Origin {
    fn drop(&mut self) {
        self.state.stop.store(true, Ordering::Relaxed);
    }
}

fn parse_range(v: &str, total: u64) -> Option<(u64, u64)> {
    let r = v.strip_prefix("bytes=")?;
    let (a, b) = r.split_once('-')?;
    let a: u64 = a.parse().ok()?;
    let b: u64 = if b.is_empty() { total - 1 } else { b.parse().ok()? };
    Some((a, b.min(total.saturating_sub(1))))
}

fn handle(mut s: TcpStream, st: Arc<State>) {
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
    let mut headers: HashMap<String, String> = HashMap::new();
    for line in text.lines().skip(1) {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let content = st.content.lock().unwrap().clone();
    let total = content.body.len() as u64;
    st.log.lock().unwrap().push(headers.get("range").cloned().unwrap_or_else(|| "-".into()));
    if st.delay_ms > 0 {
        thread::sleep(std::time::Duration::from_millis(st.delay_ms));
    }

    let mut head = String::new();
    let mut body: &[u8] = &content.body;
    let mut status = "200 OK";
    let range = headers.get("range").and_then(|r| parse_range(r, total));
    // If-Range: a stale validator means "send the whole file".
    let if_range_ok = headers
        .get("if-range")
        .is_none_or(|v| content.etag.as_ref() == Some(v) || content.last_modified.as_ref() == Some(v));
    if st.ranges.load(Ordering::Relaxed)
        && let Some((a, b)) = range
        && if_range_ok
    {
        status = "206 Partial Content";
        body = &content.body[a as usize..=b as usize];
        head.push_str(&format!("Content-Range: bytes {a}-{b}/{total}\r\n"));
    }
    if st.ranges.load(Ordering::Relaxed) {
        head.push_str("Accept-Ranges: bytes\r\n");
    }
    if let Some(e) = &content.etag {
        head.push_str(&format!("ETag: {e}\r\n"));
    }
    if let Some(d) = &content.last_modified {
        head.push_str(&format!("Last-Modified: {d}\r\n"));
    }
    let resp = format!("HTTP/1.1 {status}\r\n{head}Content-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    if s.write_all(resp.as_bytes()).is_err() {
        return;
    }
    let is_probe = range == Some((0, 0));
    let cut = !is_probe && take_failure(&st.fail_first);
    if cut {
        let n = st.cut_after.min(body.len());
        let _ = s.write_all(&body[..n]);
        let _ = s.flush();
        return; // dropping the socket truncates the body
    }
    for piece in body.chunks(16 * 1024) {
        if s.write_all(piece).is_err() {
            return;
        }
    }
}

/// Atomically consumes one pending failure, if any remain.
fn take_failure(counter: &AtomicUsize) -> bool {
    let mut cur = counter.load(Ordering::SeqCst);
    while cur > 0 {
        match counter.compare_exchange(cur, cur - 1, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return true,
            Err(actual) => cur = actual,
        }
    }
    false
}
