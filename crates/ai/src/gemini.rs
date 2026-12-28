//! The official Google Gemini REST API (generativelanguage.googleapis.com, v1beta). The key travels only in the
//! `x-goog-api-key` header, never in a URL, and every request is HTTPS.

use crate::error::{AiError, AiStatus, from_http, from_transport};
use crate::redact::scrub;
use serde::Serialize;
use serde_json::{Value, json};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub const DEFAULT_BASE: &str = "https://generativelanguage.googleapis.com/v1beta";
// Model discovery should fail fast; generation gets longer because the model must reason and produce a response.
const MODEL_LIST_TIMEOUT: Duration = Duration::from_secs(30);
const GENERATE_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ModelInfo {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct Content {
    /// "user" or "model".
    pub role: &'static str,
    pub text: String,
}

/// Gives the app's current HTTP client (it is replaced when proxy or timeout settings change).
pub type ClientSource = std::sync::Arc<dyn Fn() -> reqwest::Client + Send + Sync>;

#[derive(Clone)]
pub struct Gemini {
    client: ClientSource,
    base: String,
}

/// A key that cannot be sent as a header value is wrong before any request is made.
fn check_key(key: &str) -> Result<(), AiError> {
    let k = key.trim();
    if k.len() < 8 || k.len() > 300 || k.chars().any(|c| c.is_whitespace() || c.is_control() || !c.is_ascii()) {
        return Err(AiError::new(AiStatus::InvalidKey, "the key does not look like a Google API key"));
    }
    Ok(())
}

fn check_model(model: &str) -> Result<(), AiError> {
    let ok = !model.is_empty()
        && model.len() < 80
        && model.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if ok { Ok(()) } else { Err(AiError::new(AiStatus::ModelUnavailable, "the model name is not valid")) }
}

impl Gemini {
    pub fn new(client: ClientSource, base: Option<String>) -> Self {
        Self { client, base: base.unwrap_or_else(|| DEFAULT_BASE.to_string()).trim_end_matches('/').to_string() }
    }

    async fn send(
        &self,
        req: reqwest::RequestBuilder,
        key: &str,
        timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<(u16, String), AiError> {
        let fut = async {
            let resp = req
                .header("x-goog-api-key", key.trim())
                .timeout(timeout)
                .send()
                .await
                .map_err(|e| from_transport(&e))?;
            let code = resp.status().as_u16();
            let body = resp.text().await.map_err(|e| from_transport(&e))?;
            Ok::<_, AiError>((code, body))
        };
        tokio::select! {
            r = fut => r,
            () = cancel.cancelled() => Err(AiError::new(AiStatus::Cancelled, "stopped")),
        }
    }

    /// The models this key can use for text generation (names come from Google, so new ones appear by themselves).
    pub async fn list_models(&self, key: &str, cancel: &CancellationToken) -> Result<Vec<ModelInfo>, AiError> {
        check_key(key)?;
        let (code, body) = self
            .send((self.client)().get(format!("{}/models?pageSize=200", self.base)), key, MODEL_LIST_TIMEOUT, cancel)
            .await?;
        if code != 200 {
            let mut e = from_http(code, &body);
            e.message = scrub(&e.message, key);
            return Err(e);
        }
        let v: Value = serde_json::from_str(&body)
            .map_err(|_| AiError::new(AiStatus::BadAnswer, "the model list could not be read"))?;
        let mut out: Vec<ModelInfo> =
            v["models"].as_array().map(|a| a.iter().filter_map(model_from).collect()).unwrap_or_default();
        out.sort_by(|a, b| b.id.cmp(&a.id));
        Ok(out)
    }

    /// One `generateContent` call. With a `schema` the answer is JSON of that shape.
    pub async fn generate(
        &self,
        key: &str,
        model: &str,
        system: &str,
        contents: &[Content],
        schema: Option<Value>,
        cancel: &CancellationToken,
    ) -> Result<String, AiError> {
        check_key(key)?;
        check_model(model)?;
        let mut body = json!({
            "systemInstruction": { "parts": [{ "text": system }] },
            "contents": contents.iter().map(|c| json!({ "role": c.role, "parts": [{ "text": c.text }] })).collect::<Vec<_>>(),
            "generationConfig": { "temperature": 0.4 },
        });
        if let Some(s) = schema {
            body["generationConfig"]["responseMimeType"] = json!("application/json");
            body["generationConfig"]["responseSchema"] = s;
        }
        let bytes = serde_json::to_vec(&body)
            .map_err(|_| AiError::new(AiStatus::BadRequest, "the request could not be built"))?;
        let url = format!("{}/models/{}:generateContent", self.base, model);
        // Google may temporarily return 503 when the selected model pool is saturated.
        // Retry only that transient capacity error, with a small bounded exponential backoff.
        // Rebuild the request each time because reqwest::RequestBuilder is consumed by send().
        const MAX_503_RETRIES: u32 = 3;
        for attempt in 0..=MAX_503_RETRIES {
            let req = (self.client)()
                .post(&url)
                .header("content-type", "application/json")
                .body(bytes.clone());
            let (code, text) = match self.send(req, key, GENERATE_TIMEOUT, cancel).await {
                Ok(response) => response,
                Err(e)
                    if attempt < MAX_503_RETRIES
                        && matches!(e.status, AiStatus::NetworkError | AiStatus::Timeout) =>
                {
                    // A broken TCP/TLS connection or a transient timeout may recover on a fresh socket.
                    let delay = Duration::from_secs(1_u64 << attempt);
                    tokio::select! {
                        () = tokio::time::sleep(delay) => {},
                        () = cancel.cancelled() => {
                            return Err(AiError::new(AiStatus::Cancelled, "stopped"));
                        }
                    }
                    continue;
                }
                Err(e) => return Err(e),
            };
            if code == 200 {
                return answer_text(&text);
            }
            if code == 503 && attempt < MAX_503_RETRIES {
                let delay = Duration::from_secs(1_u64 << attempt);
                tokio::select! {
                    () = tokio::time::sleep(delay) => {},
                    () = cancel.cancelled() => {
                        return Err(AiError::new(AiStatus::Cancelled, "stopped"));
                    }
                }
                continue;
            }
            let mut e = from_http(code, &text);
            e.message = scrub(&e.message, key);
            return Err(e);
        }
        Err(AiError::new(AiStatus::ServiceUnavailable, "the model is temporarily overloaded; try again shortly"))
    }
}

fn model_from(m: &Value) -> Option<ModelInfo> {
    let name = m["name"].as_str()?;
    let id = name.strip_prefix("models/").unwrap_or(name);
    let can = m["supportedGenerationMethods"].as_array()?.iter().any(|x| x == "generateContent");
    let lower = id.to_ascii_lowercase();
    let text_model = lower.starts_with("gemini")
        && !["tts", "image", "embedding", "live", "audio", "robotics", "computer-use"]
            .iter()
            .any(|w| lower.contains(w));
    (can && text_model)
        .then(|| ModelInfo { id: id.to_string(), name: m["displayName"].as_str().unwrap_or(id).to_string() })
}

/// The text of the first answer; a blocked prompt or an empty answer is reported, not hidden.
fn answer_text(body: &str) -> Result<String, AiError> {
    let v: Value =
        serde_json::from_str(body).map_err(|_| AiError::new(AiStatus::BadAnswer, "the answer could not be read"))?;
    if let Some(reason) = v["promptFeedback"]["blockReason"].as_str() {
        return Err(AiError::new(AiStatus::BadAnswer, format!("the request was blocked ({reason})")));
    }
    let candidate = &v["candidates"][0];
    match candidate["finishReason"].as_str().unwrap_or("") {
        "MAX_TOKENS" => {
            return Err(AiError::new(
                AiStatus::BadAnswer,
                "the answer reached the model output limit; ask a shorter question",
            ));
        }
        "SAFETY" | "RECITATION" => {
            return Err(AiError::new(AiStatus::BadAnswer, "the model could not provide this answer"));
        }
        _ => {}
    }
    let parts = candidate["content"]["parts"].as_array();
    let text: String =
        parts.map(|p| p.iter().filter_map(|x| x["text"].as_str()).collect::<Vec<_>>().join("")).unwrap_or_default();
    if text.trim().is_empty() {
        return Err(AiError::new(AiStatus::BadAnswer, "the model returned no text"));
    }
    Ok(text)
}

/// Prefer the current low-cost/free-tier models when this key's project exposes them.
/// Only models returned by Google's models.list response are selectable.
pub fn pick_default(models: &[ModelInfo]) -> Option<String> {
    const PREFERRED: &[&str] = &["gemini-3.8-flash", "gemini-3.5-flash-lite"];
    for preferred in PREFERRED {
        if let Some(model) = models.iter().find(|m| m.id == *preferred) {
            return Some(model.id.clone());
        }
    }

    fn version(id: &str) -> Vec<u32> {
        id.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty()).filter_map(|s| s.parse().ok()).collect()
    }
    let plain = |m: &&ModelInfo| {
        let l = m.id.to_ascii_lowercase();
        l.contains("flash") && !["lite", "preview", "exp", "thinking", "8b"].iter().any(|w| l.contains(w))
    };
    models.iter().filter(plain).max_by_key(|m| version(&m.id)).or_else(|| models.first()).map(|m| m.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(id: &str) -> ModelInfo {
        ModelInfo { id: id.into(), name: id.into() }
    }

    #[test]
    fn free_tier_flash_models_are_preferred_when_the_project_exposes_them() {
        let list = [
            m("gemini-2.5-pro"),
            m("gemini-3.5-flash"),
            m("gemini-3.5-flash-lite"),
            m("gemini-3.8-flash"),
            m("gemini-3.9-flash-preview"),
        ];
        assert_eq!(pick_default(&list).as_deref(), Some("gemini-3.8-flash"));
        assert_eq!(
            pick_default(&[m("gemini-3.5-flash"), m("gemini-3.5-flash-lite")]).as_deref(),
            Some("gemini-3.5-flash-lite")
        );
        assert_eq!(pick_default(&[m("gemini-3.5-flash")]).as_deref(), Some("gemini-3.5-flash"));
        assert_eq!(pick_default(&[m("gemini-2.5-pro")]).as_deref(), Some("gemini-2.5-pro"));
        assert_eq!(pick_default(&[]), None);
    }

    #[test]
    fn keys_and_models_are_checked_before_any_request() {
        assert!(check_key("AIzaSyD-abcdefghijklmnopqrstuvwxyz012345").is_ok());
        assert!(check_key("short").is_err());
        assert!(check_key("has space in the key 1234567890").is_err());
        assert!(check_key("کلید-فارسی-1234567890").is_err());
        assert!(check_model("gemini-3.5-flash").is_ok());
        assert!(check_model("../etc/passwd").is_err());
        assert!(check_model("a/b:generateContent").is_err());
    }

    #[test]
    fn a_blocked_or_empty_answer_is_an_error() {
        assert_eq!(
            answer_text(r#"{"promptFeedback":{"blockReason":"SAFETY"}}"#).unwrap_err().status,
            AiStatus::BadAnswer
        );
        assert!(answer_text(r#"{"candidates":[{"content":{"parts":[]}}]}"#).is_err());
        assert_eq!(
            answer_text(r#"{"candidates":[{"finishReason":"MAX_TOKENS","content":{"parts":[]}}]}"#).unwrap_err().status,
            AiStatus::BadAnswer
        );
        assert_eq!(
            answer_text(r#"{"candidates":[{"content":{"parts":[{"text":"hi "},{"text":"there"}]}}]}"#).unwrap(),
            "hi there"
        );
    }
}
