//! The `ai_*` commands, shared by the Android bridge and the Windows app so both call the same code.
//!
//! Every answer is `{"ok": true, "data": …}` or `{"ok": false, "status": "invalid_key", "message": …}`: a problem
//! with the AI service is a normal answer the screen explains, not a crash.

use nova_ai::{Ai, CatItem, Context, DownloadInfo, Msg, Params, Probe, SettingsInfo, dups, risk};
use serde::Deserialize;
use serde_json::{Value, json};

fn ok(v: impl serde::Serialize) -> Value {
    json!({ "ok": true, "data": v })
}

fn err(e: nova_ai::error::AiError) -> Value {
    json!({ "ok": false, "status": e.status, "message": e.message })
}

fn bad(msg: &str) -> Value {
    json!({ "ok": false, "status": "bad_request", "message": msg })
}

fn parse<T: for<'de> Deserialize<'de>>(a: Value) -> Result<T, Value> {
    serde_json::from_value(a).map_err(|e| bad(&format!("bad arguments: {e}")))
}

/// Commands that never leave the device and need no key.
pub fn is_local(cmd: &str) -> bool {
    matches!(cmd, "ai_cancel" | "ai_duplicates" | "ai_link_signals")
}

/// True for every command this module handles.
pub fn is_ai(cmd: &str) -> bool {
    cmd.starts_with("ai_")
}

#[derive(Deserialize)]
struct Rid {
    #[serde(default)]
    request_id: String,
}

pub async fn command(ai: &Ai, cmd: &str, a: Value) -> Option<Value> {
    // The Rust client has its own request deadline; this outer bound guarantees that a native
    // bridge call always completes even if a future gets stuck outside the HTTP operation.
    let deadline = match cmd {
        "ai_verify" => std::time::Duration::from_secs(40),
        "ai_chat" | "ai_link" | "ai_task" | "ai_categorize" => std::time::Duration::from_secs(130),
        _ => std::time::Duration::from_secs(8),
    };
    Some(match tokio::time::timeout(deadline, run(ai, cmd, a)).await {
        Ok(Ok(v)) | Ok(Err(v)) => v,
        Err(_) => err(nova_ai::error::AiError::new(
            nova_ai::error::AiStatus::Timeout,
            "the AI request exceeded its operation deadline",
        )),
    })
}

async fn run(ai: &Ai, cmd: &str, a: Value) -> Result<Value, Value> {
    match cmd {
        "ai_verify" => {
            #[derive(Deserialize)]
            struct A {
                #[serde(default)]
                api_key: String,
                #[serde(flatten)]
                rid: Rid,
            }
            let A { api_key, rid } = parse(a)?;
            Ok(ok(ai.verify(&api_key, &rid.request_id).await))
        }
        "ai_chat" => {
            #[derive(Deserialize)]
            struct A {
                #[serde(flatten)]
                p: Params,
                history: Vec<Msg>,
                #[serde(default)]
                context: Option<Context>,
                #[serde(flatten)]
                rid: Rid,
            }
            let A { p, history, context, rid } = parse(a)?;
            Ok(ai.chat(&p, &rid.request_id, history, context).await.map(ok).unwrap_or_else(err))
        }
        "ai_link" => {
            #[derive(Deserialize)]
            struct A {
                #[serde(flatten)]
                p: Params,
                url: String,
                #[serde(default)]
                probe: Option<Probe>,
                #[serde(flatten)]
                rid: Rid,
            }
            let A { p, url, probe, rid } = parse(a)?;
            Ok(ai.link(&p, &rid.request_id, &url, probe).await.map(ok).unwrap_or_else(err))
        }
        "ai_task" => {
            #[derive(Deserialize)]
            struct A {
                #[serde(flatten)]
                p: Params,
                task: DownloadInfo,
                #[serde(default)]
                settings: Option<SettingsInfo>,
                #[serde(flatten)]
                rid: Rid,
            }
            let A { p, task, settings, rid } = parse(a)?;
            Ok(ai.task_help(&p, &rid.request_id, task, settings).await.map(ok).unwrap_or_else(err))
        }
        "ai_categorize" => {
            #[derive(Deserialize)]
            struct A {
                #[serde(flatten)]
                p: Params,
                items: Vec<CatItem>,
                #[serde(flatten)]
                rid: Rid,
            }
            let A { p, items, rid } = parse(a)?;
            Ok(ai.categorize(&p, &rid.request_id, items).await.map(ok).unwrap_or_else(err))
        }
        "ai_cancel" => {
            let Rid { request_id } = parse(a)?;
            ai.cancel(&request_id);
            Ok(ok(Value::Null))
        }
        "ai_duplicates" => {
            #[derive(Deserialize)]
            struct A {
                items: Vec<dups::Item>,
            }
            let A { items } = parse(a)?;
            Ok(ok(dups::find(&items)))
        }
        "ai_link_signals" => {
            #[derive(Deserialize)]
            struct A {
                url: String,
            }
            let A { url } = parse(a)?;
            Ok(ok(risk::signals(&url)))
        }
        _ => Err(bad("unknown AI command")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn ai() -> Ai {
        nova_download_core::init_tls();
        Ai::new(Arc::new(reqwest::Client::new), Some("http://127.0.0.1:1/v1beta".into()))
    }

    #[tokio::test]
    async fn local_commands_work_without_a_key() {
        let a = ai();
        let r = command(&a, "ai_link_signals", json!({ "url": "https://192.168.1.2/a.exe" })).await.unwrap();
        assert_eq!(r["ok"], true);
        assert!(r["data"].as_array().unwrap().iter().any(|s| s["code"] == "ip_host"));
        let d = command(&a, "ai_duplicates", json!({ "items": [{ "id": "1", "title": "a.zip", "url": "https://h/a" }, { "id": "2", "title": "b.zip", "url": "https://h/a?x=1" }] })).await.unwrap();
        assert_eq!(d["data"][0]["reason"], "same_link");
    }

    #[tokio::test]
    async fn cancel_requires_a_request_id_and_is_a_normal_result() {
        let a = ai();
        let r = command(&a, "ai_cancel", json!({ "request_id": "r123" })).await.unwrap();
        assert_eq!(r["ok"], true);
        let empty = command(&a, "ai_cancel", json!({})).await.unwrap();
        assert_eq!(empty["ok"], true);
        assert_eq!(empty["data"], Value::Null, "an empty request id is a safe no-op at the shared bridge");
    }

    #[tokio::test]
    async fn without_a_key_the_answer_is_invalid_key_not_a_crash() {
        let a = ai();
        let r = command(&a, "ai_verify", json!({})).await.unwrap();
        assert_eq!(r["data"]["status"], "invalid_key");
        let c = command(
            &a,
            "ai_chat",
            json!({ "api_key": "", "model": "m", "history": [{ "role": "user", "text": "hi" }] }),
        )
        .await
        .unwrap();
        assert_eq!(c["ok"], false);
        assert_eq!(c["status"], "invalid_key");
        let bad = command(&a, "ai_chat", json!({ "nonsense": 1 })).await.unwrap();
        assert_eq!(bad["status"], "bad_request");
    }
}
