//! What can go wrong with the AI service, in words a user can act on.

use serde::Serialize;

/// The connection states the settings page shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AiStatus {
    Connected,
    InvalidKey,
    QuotaExceeded,
    NetworkError,
    ServiceUnavailable,
    PermissionDenied,
    RegionRestricted,
    ModelUnavailable,
    Timeout,
    Cancelled,
    BadRequest,
    /// The model answered, but not in the shape that was asked for.
    BadAnswer,
}

#[derive(Debug, Clone, Serialize)]
pub struct AiError {
    pub status: AiStatus,
    /// Plain English; the app shows its own translated text for each status and this only as a detail.
    pub message: String,
}

impl AiError {
    pub fn new(status: AiStatus, message: impl Into<String>) -> Self {
        Self { status, message: message.into() }
    }
}

impl std::fmt::Display for AiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}: {}", self.status, self.message)
    }
}

impl std::error::Error for AiError {}

/// Maps Google's HTTP answer to a status. `body` is the JSON error body, if any.
pub fn from_http(code: u16, body: &str) -> AiError {
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    let status_text = v["error"]["status"].as_str().unwrap_or("");
    let message = v["error"]["message"].as_str().unwrap_or("").to_string();
    let lower = message.to_ascii_lowercase();
    let key_problem = lower.contains("api key") || body.contains("API_KEY_INVALID");
    let region_problem = [
        "location is not supported",
        "not available in your country",
        "not available in this region",
        "region is not supported",
    ]
    .iter()
    .any(|phrase| lower.contains(phrase));
    let status = match code {
        401 => AiStatus::InvalidKey,
        403 if region_problem => AiStatus::RegionRestricted,
        403 if key_problem => AiStatus::InvalidKey,
        403 => AiStatus::PermissionDenied,
        400 if key_problem => AiStatus::InvalidKey,
        429 => AiStatus::QuotaExceeded,
        404 => AiStatus::ModelUnavailable,
        500 | 502 | 503 | 504 => AiStatus::ServiceUnavailable,
        400 if status_text == "FAILED_PRECONDITION" => AiStatus::BadRequest,
        400 => AiStatus::BadRequest,
        _ => AiStatus::ServiceUnavailable,
    };
    let detail = if message.is_empty() { format!("HTTP {code}") } else { message };
    AiError::new(status, detail)
}

pub fn from_transport(e: &reqwest::Error) -> AiError {
    if e.is_timeout() {
        AiError::new(AiStatus::Timeout, "the request took too long")
    } else {
        // Keep the nested OS/TLS/DNS cause: reqwest's top-level Display often says only
        // "error sending request", which is not enough to diagnose a mobile connection.
        // The API key is a header and is never included in this error chain.
        let kind = if e.is_connect() { "could not connect" } else { "network error" };
        let mut detail = e.to_string();
        let mut source = std::error::Error::source(e);
        let mut causes = Vec::new();
        while let Some(cause) = source {
            let text = cause.to_string();
            if !text.is_empty() && !causes.contains(&text) {
                causes.push(text);
            }
            source = std::error::Error::source(cause);
        }
        if !causes.is_empty() {
            detail.push_str(": ");
            detail.push_str(&causes.join(": "));
        }
        if let Some(url) = e.url() {
            detail = detail.replace(url.as_str(), "[URL redacted]");
        }
        let message = if detail.is_empty() || detail == kind { kind.to_string() } else { format!("{kind}: {detail}") };
        AiError::new(AiStatus::NetworkError, message)
    }
}
