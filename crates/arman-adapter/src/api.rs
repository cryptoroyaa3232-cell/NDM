//! The core's loopback HTTP API, authenticated with the local token (`X-Local-Token`).
//!
//! NDM calls only `status`, `settings`, `power`, `session/link` and `app/exit`. It never calls
//! `/api/system-proxy`.

use crate::error::ArmanError;
use reqwest::header::{CONTENT_TYPE, HeaderValue};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use std::net::SocketAddr;
use std::time::Duration;

const TOKEN_HEADER: &str = "X-Local-Token";

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct State {
    pub phase: String,
    #[serde(default)]
    pub code: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct ProxyView {
    pub listen: String,
    pub login_required: bool,
    #[serde(default)]
    pub sleeping_since: Option<String>,
    #[serde(default)]
    pub wake_error_code: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct Warp {
    #[serde(default)]
    pub on: bool,
    #[serde(default)]
    pub only: bool,
    #[serde(default)]
    pub active: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Tun {
    pub state: String,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Status {
    pub state: State,
    #[serde(default)]
    pub proxy: Option<ProxyView>,
    pub system_proxy: String,
    #[serde(default)]
    pub upstream_proxy: Option<String>,
    #[serde(default)]
    pub warp: Warp,
    #[serde(default)]
    pub tun: Option<Tun>,
    #[serde(default)]
    pub accounts: std::collections::HashMap<String, u32>,
    #[serde(default)]
    pub connect_failure: Option<String>,
    pub version: String,
}

// Fields without `serde(default)` are required on purpose: a core that stops reporting one of them is not assumed to
// be safe. Those with a default are `omitempty` on the core's side.
#[derive(Deserialize)]
pub(crate) struct Settings {
    pub config: Config,
    pub dashboard_login_required: bool,
}

#[derive(Deserialize)]
pub(crate) struct Config {
    pub proxy: ProxyConfig,
    pub system_proxy: SystemProxy,
    pub routing: Routing,
    pub network: Network,
}

#[derive(Deserialize)]
pub(crate) struct ProxyConfig {
    pub listen: String,
    pub username: String,
    pub password: String,
}

#[derive(Deserialize)]
pub(crate) struct SystemProxy {
    pub mode: String,
}

#[derive(Deserialize)]
pub(crate) struct Routing {
    pub enabled: bool,
    pub warp_other_ports: bool,
}

#[derive(Deserialize)]
pub(crate) struct Network {
    pub warp_enabled: bool,
    #[serde(default)]
    pub warp_only: bool,
    #[serde(default)]
    pub warp_always: bool,
    pub upstream_proxy_enabled: bool,
    pub shared_relay_enabled: bool,
}

pub(crate) struct Api {
    client: reqwest::Client,
    base: String,
    token: HeaderValue,
}

impl Api {
    pub(crate) fn new(address: SocketAddr, token: &str, timeout: Duration) -> Result<Self, ArmanError> {
        nova_download_core::init_tls();
        let client = reqwest::Client::builder()
            // The API is on loopback: it must never travel through a system or environment proxy.
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(timeout)
            .build()
            .map_err(|e| ArmanError::Api(e.to_string()))?;
        let mut token = HeaderValue::from_str(token).map_err(|_| ArmanError::Api("unusable local token".into()))?;
        token.set_sensitive(true);
        Ok(Self { client, base: format!("http://{address}"), token })
    }

    pub(crate) fn base(&self) -> &str {
        &self.base
    }

    async fn send(&self, request: reqwest::RequestBuilder, path: &str) -> Result<Vec<u8>, ArmanError> {
        let response = request.send().await.map_err(|e| ArmanError::Api(format!("{path}: {}", e.without_url())))?;
        let status = response.status();
        if !status.is_success() {
            return Err(ArmanError::Api(format!("{path}: HTTP {}", status.as_u16())));
        }
        let body = response.bytes().await.map_err(|e| ArmanError::Api(format!("{path}: {}", e.without_url())))?;
        Ok(body.to_vec())
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, ArmanError> {
        let request = self.client.get(format!("{}{path}", self.base)).header(TOKEN_HEADER, self.token.clone());
        let body = self.send(request, path).await?;
        // The serde message is dropped: it can quote a value of the body, and `settings` holds the SOCKS password.
        serde_json::from_slice(&body).map_err(|_| ArmanError::Api(format!("{path}: unexpected answer")))
    }

    async fn post(&self, path: &str, body: &serde_json::Value) -> Result<Vec<u8>, ArmanError> {
        let request = self
            .client
            .post(format!("{}{path}", self.base))
            .header(TOKEN_HEADER, self.token.clone())
            .header(CONTENT_TYPE, "application/json")
            .body(body.to_string());
        self.send(request, path).await
    }

    pub(crate) async fn status(&self) -> Result<Status, ArmanError> {
        self.get("/api/status").await
    }

    pub(crate) async fn settings(&self) -> Result<Settings, ArmanError> {
        self.get("/api/settings").await
    }

    /// The HTTP status of `GET /api/status` **without** the token. Anything but 401 means other local programs can
    /// control the core.
    pub(crate) async fn status_without_token(&self) -> Result<u16, ArmanError> {
        let response = self
            .client
            .get(format!("{}/api/status", self.base))
            .send()
            .await
            .map_err(|e| ArmanError::Api(e.without_url().to_string()))?;
        Ok(response.status().as_u16())
    }

    pub(crate) async fn power(&self, on: bool) -> Result<(), ArmanError> {
        self.post("/api/power", &serde_json::json!({ "on": on })).await.map(|_| ())
    }

    pub(crate) async fn session_link(&self) -> Result<String, ArmanError> {
        #[derive(Deserialize)]
        struct Link {
            path: String,
        }
        let body = self.post("/api/session/link", &serde_json::json!({})).await?;
        serde_json::from_slice::<Link>(&body)
            .map(|l| l.path)
            .map_err(|_| ArmanError::Api("/api/session/link: unexpected answer".into()))
    }

    pub(crate) async fn exit(&self) -> Result<(), ArmanError> {
        self.post("/api/app/exit", &serde_json::json!({})).await.map(|_| ())
    }
}
