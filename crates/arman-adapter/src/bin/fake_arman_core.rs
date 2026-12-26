//! A stand-in for `arman-vpn-core -app`, for the contract tests only. It follows what was observed on the real
//! v1.0.24 core (see `tests/real_core.rs`); it is not the VPN and reaches nothing but the test's own server.
//!
//! The test steers it through `<data dir>/fake-mode` (words, read on every use) and reads back `fake-calls`,
//! `fake-socks`, `fake-exited` and `fake-heartbeat`.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

fn has(dir: &Path, word: &str) -> bool {
    std::fs::read_to_string(dir.join("fake-mode")).is_ok_and(|m| m.split_whitespace().any(|w| w == word))
}

fn record(dir: &Path, file: &str, line: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(file)) {
        let _ = writeln!(f, "{line}");
    }
}

fn leave(dir: &Path, code: i32) -> ! {
    record(dir, "fake-exited", &code.to_string());
    std::process::exit(code);
}

struct Socks {
    stop: Arc<AtomicBool>,
    address: String,
    thread: thread::JoinHandle<()>,
}

struct Core {
    dir: PathBuf,
    token: String,
    config: Value,
    on: bool,
    error: Option<&'static str>,
    socks: Option<Socks>,
}

fn text(v: &Value, pointer: &str) -> String {
    v.pointer(pointer).and_then(Value::as_str).unwrap_or_default().to_owned()
}

fn read_field(from: &mut TcpStream) -> std::io::Result<String> {
    let mut len = [0u8; 1];
    from.read_exact(&mut len)?;
    let mut data = vec![0u8; len[0] as usize];
    from.read_exact(&mut data)?;
    Ok(String::from_utf8_lossy(&data).into_owned())
}

fn serve_socks(mut client: TcpStream, dir: &Path, user: &str, password: &str) -> std::io::Result<()> {
    let mut head = [0u8; 2];
    client.read_exact(&mut head)?;
    let mut methods = vec![0u8; head[1] as usize];
    client.read_exact(&mut methods)?;
    if !methods.contains(&2) {
        return client.write_all(&[5, 0xff]);
    }
    client.write_all(&[5, 2])?;
    // The subnegotiation: VER ULEN UNAME PLEN PASSWD.
    let mut version = [0u8; 1];
    client.read_exact(&mut version)?;
    let (u, p) = (read_field(&mut client)?, read_field(&mut client)?);
    if u != user || p != password {
        return client.write_all(&[1, 1]);
    }
    client.write_all(&[1, 0])?;
    let mut request = [0u8; 4];
    client.read_exact(&mut request)?;
    let host = match request[3] {
        3 => {
            let mut len = [0u8; 1];
            client.read_exact(&mut len)?;
            let mut name = vec![0u8; len[0] as usize];
            client.read_exact(&mut name)?;
            format!("name {}", String::from_utf8_lossy(&name))
        }
        kind => {
            let mut ip = vec![0u8; if kind == 1 { 4 } else { 16 }];
            client.read_exact(&mut ip)?;
            format!("address {ip:?}")
        }
    };
    let mut port = [0u8; 2];
    client.read_exact(&mut port)?;
    record(dir, "fake-socks", &host);
    let upstream = std::fs::read_to_string(dir.join("fake-upstream"))?;
    let server = TcpStream::connect(upstream.trim())?;
    client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])?;
    let (mut from_client, mut to_server) = (client.try_clone()?, server.try_clone()?);
    let up = thread::spawn(move || {
        let _ = std::io::copy(&mut from_client, &mut to_server);
        let _ = to_server.shutdown(Shutdown::Write);
    });
    let (mut from_server, mut to_client) = (server, client);
    let _ = std::io::copy(&mut from_server, &mut to_client);
    let _ = to_client.shutdown(Shutdown::Both);
    let _ = up.join();
    Ok(())
}

impl Core {
    fn power(&mut self, on: bool) {
        self.on = on;
        self.error = None;
        if let Some(socks) = self.socks.take() {
            socks.stop.store(true, Ordering::SeqCst);
            let _ = TcpStream::connect(&socks.address);
            let _ = socks.thread.join();
        }
        if !on || has(&self.dir, "no-accounts") {
            return;
        }
        let address = text(&self.config, "/proxy/listen");
        let Ok(listener) = TcpListener::bind(&address) else {
            self.error = Some("proxy_port_in_use");
            return;
        };
        let stop = Arc::new(AtomicBool::new(false));
        let (stopped, dir) = (Arc::clone(&stop), self.dir.clone());
        let (user, password) = (text(&self.config, "/proxy/username"), text(&self.config, "/proxy/password"));
        let thread = thread::spawn(move || {
            for client in listener.incoming().flatten() {
                if stopped.load(Ordering::SeqCst) {
                    break;
                }
                let (dir, user, password) = (dir.clone(), user.clone(), password.clone());
                thread::spawn(move || serve_socks(client, &dir, &user, &password));
            }
        });
        self.socks = Some(Socks { stop, address, thread });
    }

    fn status(&self) -> Value {
        let (phase, code) = match (self.on, &self.socks, self.error) {
            (false, _, _) => ("off", None),
            (true, _, Some(code)) => ("error", Some(code)),
            (true, Some(_), None) => ("running", None),
            (true, None, None) => ("waiting", Some("no_accounts")),
        };
        let mut status = json!({
            "state": { "phase": phase, "code": code },
            "system_proxy": "clear",
            "warp": { "available": false, "on": false, "only": false, "active": false },
            "accounts": { "total": if has(&self.dir, "no-accounts") { 0 } else { 1 } },
            "version": "1.0.24",
        });
        if phase == "running" {
            let mut proxy = json!({ "listen": text(&self.config, "/proxy/listen"), "login_required": true });
            if has(&self.dir, "idle") {
                proxy["sleeping_since"] = json!("2026-01-01T00:00:00Z");
            }
            if has(&self.dir, "unreachable") {
                proxy["wake_error_code"] = json!("no_network");
            }
            status["proxy"] = proxy;
        }
        status
    }

    fn settings(&self) -> Value {
        let mut config = self.config.clone();
        if has(&self.dir, "set-system-proxy") {
            config["system_proxy"]["mode"] = json!("set");
        }
        if has(&self.dir, "routing-on") {
            config["routing"]["enabled"] = json!(true);
        }
        json!({ "config": config, "dashboard_login_required": true })
    }

    /// `(status, body)` for one request.
    fn answer(&mut self, method: &str, path: &str, token: &str, json_body: bool, body: &[u8]) -> (u16, Value) {
        record(&self.dir, "fake-calls", &format!("{method} {path} {}", String::from_utf8_lossy(body)));
        if token != self.token && !has(&self.dir, "open-api") {
            return (401, json!({ "error": "login required" }));
        }
        if method != "GET" && !json_body {
            return (415, json!({ "error": "requests must be JSON" }));
        }
        match (method, path) {
            ("GET", "/api/status") => (200, self.status()),
            ("GET", "/api/settings") => (200, self.settings()),
            ("POST", "/api/power") => {
                let on = serde_json::from_slice::<Value>(body).ok().and_then(|v| v["on"].as_bool()).unwrap_or(false);
                self.power(on);
                (200, json!({ "on": on }))
            }
            ("POST", "/api/session/link") => (200, json!({ "path": "/app/login/0123abcdef", "expires_in": 900 })),
            ("POST", "/api/app/exit") => (200, json!({ "exiting": true })),
            _ => (404, json!({ "error": "not found" })),
        }
    }
}

fn serve_http(stream: TcpStream, core: &Mutex<Core>) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut request = line.split_whitespace();
    let (method, path) = (request.next().unwrap_or_default().to_owned(), request.next().unwrap_or_default().to_owned());
    let (mut token, mut json_body, mut length) = (String::new(), false, 0usize);
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 || header.trim().is_empty() {
            break;
        }
        let Some((name, value)) = header.split_once(':') else { continue };
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "x-local-token" => value.clone_into(&mut token),
            "content-type" => json_body = value.starts_with("application/json"),
            "content-length" => length = value.parse().unwrap_or(0),
            _ => {}
        }
    }
    let mut body = vec![0; length.min(1 << 20)];
    reader.read_exact(&mut body)?;
    let (status, answer, dir) = {
        let mut core = core.lock().map_err(|_| std::io::Error::other("poisoned"))?;
        let (status, answer) = core.answer(&method, &path, &token, json_body, &body);
        (status, answer.to_string(), core.dir.clone())
    };
    let mut stream = reader.into_inner();
    write!(
        stream,
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
        answer.len()
    )?;
    stream.flush()?;
    if path == "/api/app/exit" && status == 200 {
        leave(&dir, 0);
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (Some("-app"), Some("-data-dir"), Some(dir)) =
        (args.get(1).map(String::as_str), args.get(2).map(String::as_str), args.get(3))
    else {
        std::process::exit(2);
    };
    let dir = PathBuf::from(dir);
    let fail = |line: &str, code: i32| -> ! {
        eprintln!("app-error: {line}");
        leave(&dir, code);
    };
    if has(&dir, "exit-running") {
        fail("already_running here", 3);
    }
    if has(&dir, "port-taken") {
        fail("dashboard_port_in_use 127.0.0.1:1", 4);
    }
    if has(&dir, "fail") {
        fail("start_failed boom", 1);
    }

    // The lifeline: the app's end of standard input closing ends the process.
    let watched = dir.clone();
    thread::spawn(move || {
        let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
        leave(&watched, 0);
    });

    if has(&dir, "silent") {
        loop {
            record(&dir, "fake-heartbeat", ".");
            thread::sleep(Duration::from_millis(20));
        }
    }

    let config: Value = std::fs::read(dir.join("config.json"))
        .ok()
        .and_then(|d| serde_json::from_slice(&d).ok())
        .unwrap_or_else(|| fail("start_failed no config", 1));
    let Ok(listener) = TcpListener::bind(text(&config, "/dashboard/listen")) else {
        fail("dashboard_port_in_use", 4);
    };
    let mut bytes = [0u8; 32];
    if getrandom::fill(&mut bytes).is_err() {
        fail("start_failed no random", 1);
    }
    let token = hex::encode(bytes);
    if std::fs::write(dir.join("local-api.token"), &token).is_err() {
        fail("start_failed token", 1);
    }
    let core = Arc::new(Mutex::new(Core { dir: dir.clone(), token, config, on: false, error: None, socks: None }));
    for stream in listener.incoming().flatten() {
        let core = Arc::clone(&core);
        thread::spawn(move || serve_http(stream, &core));
    }
}
