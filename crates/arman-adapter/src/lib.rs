//! Runs the ArmanVPN core as a child process and hands out its local SOCKS5 endpoint.
//!
//! The rules this crate keeps:
//!
//! * the core listens on loopback only, on ports picked for this run (never 10810/10820, which the standalone app
//!   uses);
//! * the SOCKS5 login and the dashboard lock are new random values on every start;
//! * the computer's proxy settings are never touched, and no destination is routed around Mozilla;
//! * [`Arman::endpoint`] answers only after the running core has confirmed all of that, and there is no "direct
//!   instead" path: with no endpoint there is no connection.
//!
//! See `docs/ARMAN.md` for what is verified and what is not.

mod api;
mod config;
mod error;
mod policy;
mod process;

pub use error::ArmanError;

use api::{Api, Status};
use nova_download_core::{ProxyAuth, ProxyAuthProvider};
use process::CoreProcess;
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The core release the checksums below belong to.
pub const CORE_VERSION: &str = "1.0.24";
/// `core/arman-vpn-core.exe` inside `Arman-VPN-Windows-x64.zip` of release v1.0.24.
pub const CORE_SHA256_WINDOWS_X64: &str = "c18ad66a9a64f5bd9f4e7653fe5b5e9249d9cee42d9f4b0f8472f7a9d7f90a23";
/// The binary inside `arman-vpn-core-linux-amd64.tar.gz` of release v1.0.24 (contract tests only).
pub const CORE_SHA256_LINUX_X64: &str = "acb2aa7ec85d1827579411158c910aec5541795be6ac0800fb6c687cc460f55a";

/// Ports of the standalone ArmanVPN app, left to it.
const RESERVED_PORTS: [u16; 2] = [10810, 10820];
const TOKEN_FILE: &str = "local-api.token";

/// The pinned checksum for this build's platform, if there is one.
pub fn pinned_core_sha256() -> Option<&'static str> {
    if cfg!(all(windows, target_arch = "x86_64")) {
        Some(CORE_SHA256_WINDOWS_X64)
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some(CORE_SHA256_LINUX_X64)
    } else {
        None
    }
}

#[derive(Debug, Clone)]
pub struct ArmanOptions {
    /// The core executable, in a folder of its own inside the app's installation.
    pub core_path: PathBuf,
    /// SHA-256 the executable must have; an empty value refuses every file.
    pub core_sha256: String,
    /// NDM's own data folder for the core: settings, accounts, logs. Not the standalone app's.
    pub data_dir: PathBuf,
    /// `(SOCKS5, API)` ports; `None` picks free ones.
    pub ports: Option<(u16, u16)>,
    pub startup_timeout: Duration,
}

impl ArmanOptions {
    pub fn new(core_path: impl Into<PathBuf>, data_dir: impl Into<PathBuf>) -> Self {
        Self {
            core_path: core_path.into(),
            core_sha256: pinned_core_sha256().unwrap_or_default().to_owned(),
            data_dir: data_dir.into(),
            ports: None,
            startup_timeout: Duration::from_secs(30),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Off,
    Starting,
    /// The local SOCKS5 listener is up. This does **not** mean Mozilla is reachable: see [`Link`].
    Running,
    /// Waiting for an account or a network.
    Waiting,
    Error,
    Unknown,
}

/// The connection from the core to Mozilla.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    Down,
    /// The listener is up and will connect when something uses it.
    Idle,
    Connected,
    /// The last attempt failed, with the core's failure code. Connections through the proxy fail meanwhile.
    Failing(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArmanStatus {
    pub phase: Phase,
    /// The core's code for a waiting or error state, or for why the last "power on" was given up.
    pub code: Option<String>,
    pub link: Link,
    pub accounts: u32,
    pub version: String,
}

impl From<Status> for ArmanStatus {
    fn from(s: Status) -> Self {
        let phase = match s.state.phase.as_str() {
            "off" => Phase::Off,
            "starting" => Phase::Starting,
            "running" => Phase::Running,
            "waiting" => Phase::Waiting,
            "error" => Phase::Error,
            _ => Phase::Unknown,
        };
        let link = match (&s.proxy, phase) {
            (Some(p), Phase::Running) => match (&p.wake_error_code, &p.sleeping_since) {
                (Some(code), _) => Link::Failing(code.clone()),
                (None, Some(_)) => Link::Idle,
                (None, None) => Link::Connected,
            },
            _ => Link::Down,
        };
        Self {
            phase,
            code: s.state.code.or(s.connect_failure),
            link,
            accounts: s.accounts.get("total").copied().unwrap_or(0),
            version: s.version,
        }
    }
}

/// Where to send traffic: `socks5h://`, so names are resolved at Mozilla's exit and never on this computer.
///
/// The login is valid for this run of the core only. Drop the endpoint when the proxy is turned off or the core
/// stops: afterwards another local program could take the port.
#[derive(Debug, Clone)]
pub struct ProxyEndpoint {
    url: String,
    auth: ProxyAuth,
}

impl ProxyEndpoint {
    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn auth(&self) -> &ProxyAuth {
        &self.auth
    }
}

impl ProxyAuthProvider for ProxyEndpoint {
    fn credentials(&self) -> Result<Option<ProxyAuth>, String> {
        Ok(Some(self.auth.clone()))
    }
}

/// A one-time link that signs a browser in to the core's dashboard, where the Mozilla account is added.
/// Whoever opens it controls the core: open it, never log or store it.
pub struct SignInUrl(String);

impl SignInUrl {
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for SignInUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SignInUrl(<redacted>)")
    }
}

struct Login {
    listen: SocketAddr,
    username: String,
    password: String,
}

/// A running core. Dropping it closes the core's standard input, on which the core exits; [`Arman::stop`] also waits
/// for that and removes this run's logins from disk.
pub struct Arman {
    process: CoreProcess,
    api: Api,
    data_dir: PathBuf,
    socks: Login,
}

fn random_hex() -> Result<String, ArmanError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| ArmanError::StartFailed(format!("no random numbers: {e}")))?;
    Ok(hex::encode(bytes))
}

fn loopback(port: u16) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, port))
}

fn free_ports() -> std::io::Result<(u16, u16)> {
    loop {
        // Both are held at once, so that they differ.
        let (a, b) = (TcpListener::bind(loopback(0))?, TcpListener::bind(loopback(0))?);
        let ports = (a.local_addr()?.port(), b.local_addr()?.port());
        if !RESERVED_PORTS.contains(&ports.0) && !RESERVED_PORTS.contains(&ports.1) {
            return Ok(ports);
        }
    }
}

fn read_token(data_dir: &Path) -> Option<String> {
    let token = std::fs::read_to_string(data_dir.join(TOKEN_FILE)).ok()?;
    let token = token.trim();
    (token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit())).then(|| token.to_owned())
}

fn remove_token(data_dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(data_dir.join(TOKEN_FILE)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Refuses to start over a live core: rewriting its settings and token would cut its owner off.
async fn refuse_if_served(data_dir: &Path) -> Result<(), ArmanError> {
    let listen = config::read(data_dir)?
        .and_then(|c| c.pointer("/dashboard/listen")?.as_str()?.parse::<SocketAddr>().ok())
        .filter(|a| a.ip().is_loopback());
    let (Some(listen), Some(token)) = (listen, read_token(data_dir)) else { return Ok(()) };
    let api = Api::new(listen, &token, Duration::from_secs(2))?;
    match api.status().await {
        Ok(_) => Err(ArmanError::AlreadyRunning),
        Err(_) => Ok(()),
    }
}

/// The token appears only after the core owns its API port, so a fresh one also shows that the port is our child's.
async fn wait_for_token(process: &mut CoreProcess, data_dir: &Path, timeout: Duration) -> Result<String, ArmanError> {
    let started = Instant::now();
    loop {
        if let Some(status) = process.exited()? {
            return Err(process.start_error(status).await);
        }
        if let Some(token) = read_token(data_dir) {
            return Ok(token);
        }
        if started.elapsed() >= timeout {
            process.kill().await?;
            return Err(ArmanError::StartTimeout);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn check(api: &Api, socks: &Login) -> Result<Status, ArmanError> {
    let status = api.status().await?;
    let settings = api.settings().await?;
    let listen = socks.listen.to_string();
    let expected =
        policy::Expected { socks_listen: &listen, socks_username: &socks.username, socks_password: &socks.password };
    let broken = policy::violations(&status, &settings, &expected);
    if broken.is_empty() { Ok(status) } else { Err(ArmanError::PolicyViolation(broken)) }
}

impl Arman {
    /// Starts the core with the proxy **off**.
    pub async fn start(options: ArmanOptions) -> Result<Self, ArmanError> {
        process::verify_checksum(&options.core_path, &options.core_sha256)?;
        if let Some((a, b)) = options.ports
            && (RESERVED_PORTS.contains(&a) || RESERVED_PORTS.contains(&b))
        {
            return Err(ArmanError::ReservedPort);
        }
        std::fs::create_dir_all(&options.data_dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&options.data_dir, std::fs::Permissions::from_mode(0o700))?;
        }
        refuse_if_served(&options.data_dir).await?;

        // A free port can be taken between picking it and the core binding it; picked ports are then tried again.
        let attempts = if options.ports.is_some() { 1 } else { 3 };
        let mut attempt = 1;
        loop {
            match Self::launch(&options).await {
                Err(ArmanError::PortInUse) if attempt < attempts => attempt += 1,
                result => return result,
            }
        }
    }

    async fn launch(options: &ArmanOptions) -> Result<Self, ArmanError> {
        let (socks_port, api_port) = match options.ports {
            Some(ports) => ports,
            None => free_ports()?,
        };
        let socks = Login { listen: loopback(socks_port), username: random_hex()?, password: random_hex()? };
        // Not a bcrypt hash of anything, on purpose: no password opens the dashboard. It is entered with the local
        // token, or with a one-time link made with that token. A new value also ends earlier browser sessions.
        let lock = format!("!{}", random_hex()?);
        let launch = config::Launch {
            socks_listen: &socks.listen.to_string(),
            socks_username: &socks.username,
            socks_password: &socks.password,
            api_listen: &loopback(api_port).to_string(),
            api_username: "ndm",
            api_password_hash: &lock,
        };
        let data_dir = options.data_dir.clone();
        config::write(&data_dir, &config::enforce(config::read(&data_dir)?, &launch))?;
        remove_token(&data_dir)?;

        let mut process = CoreProcess::spawn(&options.core_path, &data_dir)?;
        let token = wait_for_token(&mut process, &data_dir, options.startup_timeout).await?;
        let verified = async {
            let api = Api::new(loopback(api_port), &token, Duration::from_secs(10))?;
            if api.status_without_token().await? != 401 {
                return Err(ArmanError::PolicyViolation(vec!["api_open"]));
            }
            check(&api, &socks).await?;
            Ok(api)
        }
        .await;
        match verified {
            Ok(api) => Ok(Self { process, api, data_dir, socks }),
            Err(e) => {
                process.shut_down().await?;
                Err(e)
            }
        }
    }

    fn alive(&mut self) -> Result<(), ArmanError> {
        match self.process.exited()? {
            None => Ok(()),
            // Its port may belong to anyone now: nothing more is sent to it.
            Some(_) => Err(ArmanError::CoreExited),
        }
    }

    pub async fn status(&mut self) -> Result<ArmanStatus, ArmanError> {
        self.alive()?;
        Ok(self.api.status().await?.into())
    }

    /// Verifies every rule against the running core. On a violation the proxy is turned off (which also makes the
    /// core restore a system proxy that someone set through its dashboard); a core that cannot be told is shut down.
    /// Call it periodically while the proxy is in use: settings can change through the dashboard.
    pub async fn verify(&mut self) -> Result<ArmanStatus, ArmanError> {
        self.alive()?;
        match check(&self.api, &self.socks).await {
            Ok(status) => Ok(status.into()),
            Err(e) => {
                if self.api.power(false).await.is_err() {
                    self.process.shut_down().await?;
                }
                Err(e)
            }
        }
    }

    /// Asks the core to turn the proxy on. It gives up by itself if it cannot reach Mozilla; follow [`Self::status`].
    pub async fn power_on(&mut self) -> Result<(), ArmanError> {
        self.verify().await?;
        self.api.power(true).await
    }

    pub async fn power_off(&mut self) -> Result<(), ArmanError> {
        self.alive()?;
        self.api.power(false).await
    }

    /// The endpoint to download through, only while the listener is up and every rule holds.
    pub async fn endpoint(&mut self) -> Result<ProxyEndpoint, ArmanError> {
        let status = self.verify().await?;
        if status.phase != Phase::Running {
            return Err(ArmanError::NotReady {
                phase: format!("{:?}", status.phase).to_ascii_lowercase(),
                code: status.code,
            });
        }
        Ok(ProxyEndpoint {
            url: format!("socks5h://{}", self.socks.listen),
            auth: ProxyAuth { username: self.socks.username.clone(), password: self.socks.password.clone() },
        })
    }

    pub async fn sign_in_url(&mut self) -> Result<SignInUrl, ArmanError> {
        self.alive()?;
        let path = self.api.session_link().await?;
        let code = path.strip_prefix("/app/login/").unwrap_or_default();
        if code.is_empty() || !code.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ArmanError::Api("/api/session/link: unexpected path".into()));
        }
        Ok(SignInUrl(format!("{}{path}", self.api.base())))
    }

    pub async fn stop(mut self) -> Result<(), ArmanError> {
        if self.process.exited()?.is_none() {
            // Closing standard input below ends it as well, so a failed request is not an error.
            let _ = self.api.exit().await;
        }
        self.process.shut_down().await?;
        config::scrub(&self.data_dir)?;
        remove_token(&self.data_dir)?;
        Ok(())
    }
}
