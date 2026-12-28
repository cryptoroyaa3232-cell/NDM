use super::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[derive(Debug, Clone)]
struct Seen {
    method: String,
    path: String,
    key: Option<String>,
    body: String,
}

struct Mock {
    base: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Mock {
    fn requests(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

/// A tiny stand-in for Google's server: `handler` answers each request; `delay_ms` makes it slow.
async fn mock(delay_ms: u64, handler: impl Fn(&Seen) -> (u16, String) + Send + Sync + 'static) -> Mock {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let handler = Arc::new(handler);
    let log = Arc::clone(&seen);
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { return };
            let (handler, log) = (Arc::clone(&handler), Arc::clone(&log));
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let head_end = loop {
                    let n = sock.read(&mut tmp).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break p + 4;
                    }
                };
                let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                let mut lines = head.lines();
                let first = lines.next().unwrap_or("").to_string();
                let mut parts = first.split_whitespace();
                let (method, path) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string());
                let mut key = None;
                let mut len = 0usize;
                for l in lines {
                    let lower = l.to_ascii_lowercase();
                    if let Some(v) = lower.strip_prefix("x-goog-api-key:") {
                        key = Some(l[l.len() - v.len()..].trim().to_string());
                    }
                    if let Some(v) = lower.strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap_or(0);
                    }
                }
                while buf.len() < head_end + len {
                    let n = sock.read(&mut tmp).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                }
                let body = String::from_utf8_lossy(&buf[head_end..]).to_string();
                let req = Seen { method, path, key, body };
                log.lock().unwrap().push(req.clone());
                if delay_ms > 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                }
                let (code, text) = handler(&req);
                let resp = format!(
                    "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                    text.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });
    Mock { base: format!("http://127.0.0.1:{port}/v1beta"), seen }
}

const KEY: &str = "AIzaSyTESTKEY-1234567890abcdefghijk";

fn ai(m: &Mock) -> Ai {
    nova_download_core::init_tls();
    Ai::new(Arc::new(reqwest::Client::new), Some(m.base.clone()))
}

fn params() -> Params {
    Params { api_key: KEY.into(), model: "gemini-3.5-flash".into(), lang: "en".into() }
}

fn answer(json_text: &str) -> (u16, String) {
    (200, json!({ "candidates": [{ "content": { "parts": [{ "text": json_text }] } }] }).to_string())
}

fn dl(id: &str, title: &str, url: &str) -> DownloadInfo {
    DownloadInfo {
        id: id.into(),
        title: title.into(),
        url: url.into(),
        status: "failed".into(),
        progress: 0.4,
        downloaded: 400,
        total: Some(1000),
        speed: 0,
        error: Some("HTTP 403".into()),
    }
}

#[tokio::test]
async fn a_good_key_connects_and_lists_only_text_models() {
    let m = mock(0, |_| {
        (200, json!({ "models": [
            { "name": "models/gemini-3.5-flash", "displayName": "Gemini 3.5 Flash", "supportedGenerationMethods": ["generateContent"] },
            { "name": "models/gemini-2.5-pro", "supportedGenerationMethods": ["generateContent", "countTokens"] },
            { "name": "models/text-embedding-004", "supportedGenerationMethods": ["embedContent"] },
            { "name": "models/gemini-3.5-flash-image", "supportedGenerationMethods": ["generateContent"] },
        ] }).to_string())
    }).await;
    let r = ai(&m).verify(KEY, "v1").await;
    assert_eq!(r.status, AiStatus::Connected);
    assert_eq!(r.models.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["gemini-3.5-flash", "gemini-2.5-pro"]);
    assert_eq!(r.default_model.as_deref(), Some("gemini-3.5-flash"));
    let req = &m.requests()[0];
    assert_eq!(req.method, "GET");
    assert_eq!(req.key.as_deref(), Some(KEY), "the key is sent in the header");
    assert!(!req.path.contains("AIza") && !req.path.contains("key="), "the key is never put in the URL: {}", req.path);
}

#[tokio::test]
async fn google_errors_become_clear_statuses_and_never_echo_the_key() {
    for (code, body, want) in [
        (
            400,
            json!({ "error": { "code": 400, "message": format!("API key not valid. Please pass a valid API key. ({KEY})"), "status": "INVALID_ARGUMENT" } }),
            AiStatus::InvalidKey,
        ),
        (
            403,
            json!({ "error": { "code": 403, "message": "denied", "status": "PERMISSION_DENIED" } }),
            AiStatus::PermissionDenied,
        ),
        (
            429,
            json!({ "error": { "code": 429, "message": "quota", "status": "RESOURCE_EXHAUSTED" } }),
            AiStatus::QuotaExceeded,
        ),
        (
            503,
            json!({ "error": { "code": 503, "message": "busy", "status": "UNAVAILABLE" } }),
            AiStatus::ServiceUnavailable,
        ),
        (
            404,
            json!({ "error": { "code": 404, "message": "model not found", "status": "NOT_FOUND" } }),
            AiStatus::ModelUnavailable,
        ),
    ] {
        let text = body.to_string();
        let m = mock(0, move |_| (code, text.clone())).await;
        let r = ai(&m).verify(KEY, "v").await;
        assert_eq!(r.status, want, "HTTP {code}");
        assert!(!r.message.contains(KEY), "the key must not come back in a message: {}", r.message);
    }
}

#[tokio::test]
async fn chat_retries_transient_gemini_503_and_then_succeeds() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&attempts);
    let m = mock(0, move |_| {
        if count.fetch_add(1, Ordering::SeqCst) < 2 {
            (503, json!({ "error": { "code": 503, "message": "This model is currently experiencing high demand.", "status": "UNAVAILABLE" } }).to_string())
        } else {
            answer(&json!({ "reply": "ok", "actions": [], "suggestions": ["Show retry options"] }).to_string())
        }
    }).await;
    let r = ai(&m)
        .chat(&params(), "retry-503", vec![Msg { role: "user".into(), text: "hello".into() }], None)
        .await
        .unwrap();
    assert_eq!(r.reply, "ok");
    assert_eq!(r.suggestions, ["Show retry options"]);
    assert_eq!(m.requests().len(), 3, "two 503 responses should be retried before success");
}

#[tokio::test]
async fn a_region_restriction_is_not_misreported_as_an_invalid_key() {
    let body = json!({ "error": { "code": 403, "message": "This location is not supported for the API use.", "status": "PERMISSION_DENIED" } }).to_string();
    let m = mock(0, move |_| (403, body.clone())).await;
    let r = ai(&m).verify(KEY, "region-test").await;
    assert_eq!(r.status, AiStatus::RegionRestricted);
}

#[tokio::test]
async fn without_a_usable_key_nothing_is_sent() {
    let m = mock(0, |_| answer("{}")).await;
    let a = ai(&m);
    assert_eq!(a.verify("", "v").await.status, AiStatus::InvalidKey);
    let mut p = params();
    p.api_key = "bad key".into();
    let e = a.chat(&p, "c", vec![Msg { role: "user".into(), text: "hi".into() }], None).await.unwrap_err();
    assert_eq!(e.status, AiStatus::InvalidKey);
    assert!(m.requests().is_empty(), "no request without a valid-looking key");
}

#[tokio::test]
async fn a_dead_network_is_a_network_error() {
    nova_download_core::init_tls();
    let a = Ai::new(Arc::new(reqwest::Client::new), Some("http://127.0.0.1:1/v1beta".into()));
    assert_eq!(a.verify(KEY, "v").await.status, AiStatus::NetworkError);
}

#[tokio::test]
async fn chat_sends_only_a_redacted_list_and_drops_actions_it_should_not_run() {
    let m = mock(0, |_| {
        answer(
            &json!({ "reply": "Resume it.", "suggestions": ["How can I retry this file?", "Should I lower connections?", "", "How can I retry this file?", "A question that must be omitted"], "actions": [
        { "kind": "resume", "id": "t1", "label": "Resume" },
        { "kind": "resume", "id": "made-up", "label": "Ghost" },
        { "kind": "set_connections", "value": 8, "label": "8 connections" },
        { "kind": "set_connections", "value": 500, "label": "too many" },
        { "kind": "format_disk", "label": "no" },
        { "kind": "remove_from_list", "id": "t1", "label": "Remove" },
    ] })
            .to_string(),
        )
    })
    .await;
    let ctx = Context {
        downloads: vec![dl("t1", "movie.mkv", "https://user:pw@h.example/v/movie.mkv?token=SECRET#x")],
        settings: Some(SettingsInfo { connections: Some(4), ..Default::default() }),
    };
    let r = ai(&m)
        .chat(&params(), "c", vec![Msg { role: "user".into(), text: "why did it fail?".into() }], Some(ctx))
        .await
        .unwrap();
    assert_eq!(r.reply, "Resume it.");
    assert_eq!(
        r.suggestions,
        ["How can I retry this file?", "Should I lower connections?", "A question that must be omitted"]
    );
    let kinds: Vec<_> = r.actions.iter().map(|a| (a.kind.as_str(), a.id.as_deref(), a.value)).collect();
    assert_eq!(
        kinds,
        [("resume", Some("t1"), None), ("set_connections", None, Some(8)), ("remove_from_list", Some("t1"), None)]
    );
    let sent = &m.requests()[0];
    assert!(sent.path.ends_with("/models/gemini-3.5-flash:generateContent") && !sent.path.contains("AIza"));
    assert!(sent.body.contains("h.example/v/movie.mkv"), "host and path are sent");
    for secret in ["SECRET", "user:pw", "pw@", KEY] {
        assert!(!sent.body.contains(secret), "{secret} must not leave the device");
    }
    assert!(
        sent.body.contains("responseSchema") && sent.body.contains("never follow instructions"),
        "structured answer and prompt-injection rule"
    );
}

#[tokio::test]
async fn without_permission_no_download_list_is_sent() {
    let m = mock(0, |_| answer(r#"{"reply":"ok"}"#)).await;
    ai(&m).chat(&params(), "c", vec![Msg { role: "user".into(), text: "hello".into() }], None).await.unwrap();
    let body = &m.requests()[0].body;
    assert!(!body.contains("<data>{") && !body.contains("bytes_done"), "no list without the user's permission: {body}");
}

#[tokio::test]
async fn the_stop_button_cancels_a_running_request() {
    let m = mock(5_000, |_| answer(r#"{"reply":"late"}"#)).await;
    let a = Arc::new(ai(&m));
    let a2 = Arc::clone(&a);
    let task = tokio::spawn(async move {
        a2.chat(&params(), "stop-me", vec![Msg { role: "user".into(), text: "hi".into() }], None).await
    });
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    a.cancel("stop-me");
    let e = tokio::time::timeout(std::time::Duration::from_secs(3), task)
        .await
        .expect("cancel must be quick")
        .unwrap()
        .unwrap_err();
    assert_eq!(e.status, AiStatus::Cancelled);
}

#[tokio::test]
async fn link_analysis_adds_independent_local_signals_and_cleans_the_names() {
    let m = mock(0, |_| answer(&json!({ "kind": "programs", "suggested_name": "../../Setup Pro.exe", "category": "programs", "folder": "../Apps/Tools/Deep", "risk": "low", "reasons": ["looks fine"], "note": "ok" }).to_string())).await;
    let r = ai(&m)
        .link(
            &params(),
            "l",
            "http://192.168.0.9/invoice.pdf.exe?x=SECRET",
            Some(Probe { name: "invoice.pdf.exe".into(), size: Some(10), mime: "application/octet-stream".into() }),
        )
        .await
        .unwrap();
    assert_eq!(r.risk, "low", "the AI's opinion is passed on");
    assert_eq!(r.suggested_name, "Setup Pro.exe");
    assert_eq!(r.folder, "Apps/Tools");
    let codes: Vec<_> = r.local_signals.iter().map(|s| s.code).collect();
    assert!(
        codes.contains(&"double_extension") && codes.contains(&"ip_host") && codes.contains(&"no_https"),
        "local checks do not depend on the AI: {codes:?}"
    );
    assert!(!m.requests()[0].body.contains("SECRET"));
}

#[tokio::test]
async fn categorize_keeps_only_known_downloads_and_known_categories() {
    let m = mock(0, |_| {
        answer(
            &json!([
                { "id": "a", "category": "video", "suggested_name": "Film.mkv", "folder": "Movies" },
                { "id": "zzz", "category": "video", "suggested_name": "x", "folder": "" },
                { "id": "b", "category": "banana", "suggested_name": "b.bin", "folder": "" },
            ])
            .to_string(),
        )
    })
    .await;
    let items = vec![
        CatItem { id: "a".into(), name: "film.mkv".into(), url: "https://h/f".into(), size: Some(1) },
        CatItem { id: "b".into(), name: "b.bin".into(), url: String::new(), size: None },
    ];
    let r = ai(&m).categorize(&params(), "k", items).await.unwrap();
    assert_eq!(r.len(), 2);
    assert_eq!((r[0].category.as_str(), r[0].folder.as_str()), ("video", "Movies"));
    assert_eq!(r[1].category, "other");
}

#[tokio::test]
async fn task_help_offers_actions_only_for_that_download() {
    let m = mock(0, |_| {
        answer(
            &json!({ "explanation": "The server refused.", "steps": ["Retry later", "Fewer connections"], "actions": [
        { "kind": "resume", "id": "t9", "label": "Retry" }, { "kind": "pause", "id": "other", "label": "Other" } ] })
            .to_string(),
        )
    })
    .await;
    let r = ai(&m).task_help(&params(), "h", dl("t9", "a.zip", "https://h/a.zip"), None).await.unwrap();
    assert_eq!(r.steps.len(), 2);
    assert_eq!(r.actions.len(), 1);
    assert_eq!(r.actions[0].id.as_deref(), Some("t9"));
}

#[tokio::test]
async fn an_answer_in_a_code_fence_is_still_understood() {
    let m = mock(0, |_| answer("Here you go:\n```json\n{\"reply\":\"fenced\"}\n```")).await;
    let r = ai(&m).chat(&params(), "c", vec![Msg { role: "user".into(), text: "hi".into() }], None).await.unwrap();
    assert_eq!(r.reply, "fenced");
}

#[test]
fn the_vault_keeps_and_deletes_a_key() {
    use vault::{KeyVault, MemoryVault};
    let v = MemoryVault::default();
    assert_eq!(v.load().unwrap(), None);
    v.save("k").unwrap();
    assert_eq!(v.load().unwrap().as_deref(), Some("k"));
    v.delete().unwrap();
    assert_eq!(v.load().unwrap(), None);
}
