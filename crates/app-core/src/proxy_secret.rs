//! Proxy credentials: where they live, how they are saved, migrated and reported.
//!
//! * The settings file holds the proxy **address** only (`scheme://host:port`). A user name or password is
//!   never written to `settings.json`, never returned by `get_settings` and never put into an error message.
//! * The secret lives in a [`ProxyVault`]: the operating system's credential store on Windows
//!   ([`OsProxyVault`]), the Android Keystore on the phone (Kotlin keeps the encrypted copy and hands the
//!   value to the in-memory vault at start), nothing else.
//! * If no secure store is available, saving credentials fails. It never falls back to the settings file.

use crate::error::AppError;
use crate::settings::Settings;
use nova_download_core::{DownloadError, Downloader, ProxyAuth, ProxyAuthProvider};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Where the secret is kept. Errors are plain text without any secret in them.
pub trait ProxyVault: Send + Sync {
    fn load(&self) -> Result<Option<ProxyAuth>, String>;
    fn save(&self, credentials: &ProxyAuth) -> Result<(), String>;
    fn delete(&self) -> Result<(), String>;
    /// Whether credentials are stored. The UI only ever learns this, never the values.
    fn exists(&self) -> Result<bool, String> {
        Ok(self.load()?.is_some())
    }
}

/// Keeps the credentials in memory only: for tests and for the Android core, where Kotlin owns the encrypted
/// copy in the Keystore and restores it into this vault when the app starts.
#[derive(Default)]
pub struct MemoryProxyVault(Mutex<Option<ProxyAuth>>);

impl ProxyVault for MemoryProxyVault {
    fn load(&self) -> Result<Option<ProxyAuth>, String> {
        Ok(self.0.lock().map_err(|_| "credential store poisoned".to_string())?.clone())
    }
    fn save(&self, c: &ProxyAuth) -> Result<(), String> {
        *self.0.lock().map_err(|_| "credential store poisoned".to_string())? = Some(c.clone());
        Ok(())
    }
    fn delete(&self) -> Result<(), String> {
        *self.0.lock().map_err(|_| "credential store poisoned".to_string())? = None;
        Ok(())
    }
}

/// A platform without a secure store: nothing can be saved (never to a file instead), nothing is stored.
pub struct UnavailableVault;

impl ProxyVault for UnavailableVault {
    fn load(&self) -> Result<Option<ProxyAuth>, String> {
        Ok(None)
    }
    fn save(&self, _: &ProxyAuth) -> Result<(), String> {
        Err("no secure credential store is available on this platform".into())
    }
    fn delete(&self) -> Result<(), String> {
        Ok(())
    }
}

/// Windows Credential Manager (and the Secret Service / keyutils on Linux for compile checks).
#[cfg(any(feature = "keyring-windows", feature = "keyring-linux"))]
pub struct OsProxyVault {
    entry: keyring::Entry,
}

#[cfg(any(feature = "keyring-windows", feature = "keyring-linux"))]
impl OsProxyVault {
    pub fn new() -> Result<Self, String> {
        // A separate entry from the AI key: different purpose, different life cycle.
        keyring::Entry::new("Nova download manager", "proxy-credentials")
            .map(|entry| Self { entry })
            .map_err(|e| e.to_string())
    }
}

#[cfg(any(feature = "keyring-windows", feature = "keyring-linux"))]
impl ProxyVault for OsProxyVault {
    fn load(&self) -> Result<Option<ProxyAuth>, String> {
        match self.entry.get_password() {
            Ok(text) => {
                let (u, p) = serde_json::from_str::<(String, String)>(&text)
                    .map_err(|_| "the stored proxy credentials are unreadable".to_string())?;
                Ok(Some(ProxyAuth { username: u, password: p }))
            }
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
    fn save(&self, c: &ProxyAuth) -> Result<(), String> {
        let text = serde_json::to_string(&(&c.username, &c.password)).map_err(|e| e.to_string())?;
        self.entry.set_password(&text).map_err(|e| e.to_string())
    }
    fn delete(&self) -> Result<(), String> {
        match self.entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// Hands the engine the stored credentials when it builds a client.
struct VaultAuth(Arc<dyn ProxyVault>);

impl ProxyAuthProvider for VaultAuth {
    fn credentials(&self) -> Result<Option<ProxyAuth>, String> {
        self.0.load()
    }
}

fn store_error() -> AppError {
    AppError {
        code: "credential_store_failed".into(),
        message: "The proxy password could not be saved securely, so nothing was saved. Enter it again to retry."
            .into(),
        message_fa: "رمز پروکسی به‌صورت امن ذخیره نشد، پس چیزی ذخیره نشد. دوباره وارد کنید.".into(),
    }
}

/// Removes `user:password@` from a proxy address and returns it separately. An address that does not parse is
/// returned unchanged with no credentials. The user name and password are percent-decoded.
pub fn split_userinfo(raw: &str) -> (String, Option<ProxyAuth>) {
    let raw = raw.trim();
    let Ok(mut url) = url::Url::parse(raw) else {
        return (raw.to_string(), None);
    };
    if url.username().is_empty() && url.password().is_none() {
        return (raw.to_string(), None);
    }
    let decode = |s: &str| percent_encoding::percent_decode_str(s).decode_utf8_lossy().into_owned();
    let auth = ProxyAuth { username: decode(url.username()), password: decode(url.password().unwrap_or("")) };
    let _ = url.set_username("");
    let _ = url.set_password(None);
    let mut clean = url.to_string();
    if url.path() == "/" && url.query().is_none() && url.fragment().is_none() {
        clean = clean.trim_end_matches('/').to_string();
    }
    let auth = (!(auth.username.is_empty() && auth.password.is_empty())).then_some(auth);
    (clean, auth)
}

/// The proxy address without credentials; what is safe to store, show and log.
pub fn without_userinfo(raw: &str) -> String {
    split_userinfo(raw).0
}

fn endpoint(proxy: &str) -> Option<(String, String, Option<u16>)> {
    let u = url::Url::parse(proxy.trim()).ok()?;
    Some((u.scheme().to_string(), u.host_str()?.to_ascii_lowercase(), u.port()))
}

enum Action {
    Keep,
    Set(ProxyAuth),
    Delete,
}

/// What a settings save does to the stored credentials, decided before anything is written.
///
/// * a proxy address with `user:password@` → store it (replacing the old one);
/// * the proxy is cleared, or points to another scheme, host or port without new credentials → delete the old
///   ones (they were meant for a different server and must not be sent to this one);
/// * the same proxy, no credentials in the address → keep what is stored.
fn plan(old: &Settings, mut incoming: Settings) -> (Settings, Action) {
    let (clean_url, creds) = split_userinfo(&incoming.proxy);
    incoming.proxy = clean_url;
    let clean = incoming.sanitized();
    let action = if clean.proxy.is_empty() {
        Action::Delete
    } else if let Some(c) = creds {
        Action::Set(c)
    } else if endpoint(&old.proxy) != endpoint(&clean.proxy) {
        Action::Delete
    } else {
        Action::Keep
    };
    (clean, action)
}

/// What became of a password found in a settings file written by an older version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Migration {
    /// No password was in the file.
    NotNeeded,
    /// Moved to the secure store, confirmed by reading it back, and removed from the file.
    Migrated,
    /// The secure store failed. The password is gone from the file anyway; the user must enter it again.
    NeedsReentry,
    /// The password was stored, but the settings file could not be rewritten. Settings loading drops the
    /// password from memory, but the old text is still on disk until the next successful save.
    FileNotCleaned,
}

/// The credentials of the one configured proxy, and the rules around them.
pub struct ProxyCredentials {
    vault: Arc<dyn ProxyVault>,
    needs_reentry: AtomicBool,
    /// Saves and deletes happen one at a time, so an old credential can neither survive nor replace a new one.
    lock: Mutex<()>,
}

impl ProxyCredentials {
    pub fn new(vault: Arc<dyn ProxyVault>) -> Arc<Self> {
        Arc::new(Self { vault, needs_reentry: AtomicBool::new(false), lock: Mutex::new(()) })
    }

    /// Credentials kept in memory only (tests, and the Android core before Kotlin restores them).
    pub fn in_memory() -> Arc<Self> {
        Self::new(Arc::new(MemoryProxyVault::default()))
    }

    /// Lets the downloader fetch the credentials whenever it builds a client.
    pub fn attach(self: &Arc<Self>, downloader: &Downloader) -> Result<(), DownloadError> {
        downloader.set_proxy_auth_provider(Arc::new(VaultAuth(Arc::clone(&self.vault))))
    }

    /// Moves a password from an older settings file into the secure store. Run it before the settings are loaded.
    pub fn migrate_file(&self, path: &Path) -> Migration {
        let Ok(bytes) = std::fs::read(path) else { return Migration::NotNeeded };
        let Ok(mut doc) = serde_json::from_slice::<serde_json::Value>(&bytes) else { return Migration::NotNeeded };
        let Some(raw) = doc.get("proxy").and_then(|v| v.as_str()).map(str::to_owned) else {
            return Migration::NotNeeded;
        };
        let (clean, creds) = split_userinfo(&raw);
        let Some(creds) = creds else { return Migration::NotNeeded };
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        // Stored and read back before the plain text is removed.
        let stored = self.vault.save(&creds).is_ok()
            && self
                .vault
                .load()
                .ok()
                .flatten()
                .is_some_and(|c| c.username == creds.username && c.password == creds.password);
        // Whatever happened, the password does not stay in the file. Everything else in it is kept as it was.
        doc["proxy"] = serde_json::Value::String(clean);
        let rewritten = serde_json::to_vec_pretty(&doc).ok().is_some_and(|out| {
            let tmp = path.with_extension("json.tmp");
            std::fs::write(&tmp, out).and_then(|()| std::fs::rename(&tmp, path)).is_ok()
        });
        match (stored, rewritten) {
            (true, true) => Migration::Migrated,
            (true, false) => Migration::FileNotCleaned,
            (false, true) => {
                self.needs_reentry.store(true, Ordering::SeqCst);
                Migration::NeedsReentry
            }
            (false, false) => Migration::FileNotCleaned,
        }
    }

    /// Applies a settings save: credentials, network and file together. On any failure the stored credentials
    /// and the network are put back as they were and nothing is written to the settings file.
    pub fn commit(
        &self,
        downloader: &Downloader,
        old: &Settings,
        incoming: Settings,
        path: &Path,
    ) -> Result<Settings, AppError> {
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let (clean, action) = plan(old, incoming);
        // What the store held before, so a failure can restore it.
        let previous = match &action {
            Action::Keep => None,
            _ => Some(self.vault.load().map_err(|_| store_error())?),
        };
        match &action {
            Action::Keep => {}
            Action::Set(c) => self.vault.save(c).map_err(|_| store_error())?,
            Action::Delete => self.vault.delete().map_err(|_| store_error())?,
        }
        let outcome = (|| -> Result<(), AppError> {
            downloader
                .set_network(Some(&clean.proxy), Some(&clean.user_agent))
                .map_err(|e| AppError::other("invalid_proxy", e.to_string()))?;
            downloader
                .set_timeouts(u64::from(clean.connect_timeout_secs), u64::from(clean.read_timeout_secs))
                .map_err(|e| AppError::other("invalid_network", e.to_string()))?;
            clean.save(path)?;
            Ok(())
        })();
        if let Err(e) = outcome {
            match previous {
                Some(Some(p)) => {
                    let _ = self.vault.save(&p);
                }
                Some(None) => {
                    let _ = self.vault.delete();
                }
                None => {}
            }
            let _ = downloader.set_network(Some(&old.proxy), Some(&old.user_agent));
            return Err(e);
        }
        if !matches!(action, Action::Keep) {
            self.needs_reentry.store(false, Ordering::SeqCst);
        }
        Ok(clean)
    }

    /// Removes the stored credentials but keeps the proxy address.
    pub fn clear(&self, downloader: &Downloader, settings: &Settings) -> Result<(), AppError> {
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        self.vault.delete().map_err(|_| store_error())?;
        self.needs_reentry.store(false, Ordering::SeqCst);
        downloader
            .set_network(Some(&settings.proxy), Some(&settings.user_agent))
            .map_err(|e| AppError::other("invalid_proxy", e.to_string()))
    }

    /// Puts credentials that the platform keeps elsewhere (the Android Keystore) back into the vault at start.
    /// Ignored when no proxy is configured, or when they were saved for a different proxy address.
    pub fn restore(
        &self,
        downloader: &Downloader,
        settings: &Settings,
        creds: &ProxyAuth,
        saved_for: Option<&str>,
    ) -> Result<(), AppError> {
        // Credentials saved for another server are not sent to this one.
        if settings.proxy.is_empty() || saved_for.is_some_and(|e| endpoint(e) != endpoint(&settings.proxy)) {
            return Ok(());
        }
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        self.vault.save(creds).map_err(|_| store_error())?;
        self.needs_reentry.store(false, Ordering::SeqCst);
        downloader
            .set_network(Some(&settings.proxy), Some(&settings.user_agent))
            .map_err(|e| AppError::other("invalid_proxy", e.to_string()))
    }

    /// `"saved"`, `"none"`, `"needs_reentry"` or `"unavailable"`: all the UI is told about the secret.
    pub fn status(&self, settings: &Settings) -> &'static str {
        if settings.proxy.is_empty() {
            return "none";
        }
        if self.needs_reentry.load(Ordering::SeqCst) {
            return "needs_reentry";
        }
        match self.vault.exists() {
            Ok(true) => "saved",
            Ok(false) => "none",
            Err(_) => "unavailable",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_are_split_from_the_address_and_decoded() {
        let (clean, c) = split_userinfo("http://al%40ice:p%3Ass%2Fw0rd@proxy.example:8080");
        assert_eq!(clean, "http://proxy.example:8080");
        let c = c.unwrap();
        assert_eq!((c.username.as_str(), c.password.as_str()), ("al@ice", "p:ss/w0rd"));
        let (clean, c) = split_userinfo("socks5h://user@127.0.0.1:1080/");
        assert_eq!(clean, "socks5h://127.0.0.1:1080");
        assert_eq!(c.unwrap().password, "");
    }

    #[test]
    fn addresses_without_credentials_are_left_alone() {
        for a in ["http://proxy.example:8080", "socks5://127.0.0.1:1080", "", "not a url", "http://h:1@"] {
            let (clean, c) = split_userinfo(a);
            assert!(c.is_none() || a == "http://h:1@", "{a}");
            if a != "http://h:1@" {
                assert_eq!(clean, a);
            }
        }
    }

    #[test]
    fn debug_output_never_shows_the_secret() {
        let c = ProxyAuth { username: "alice".into(), password: "hunter2".into() };
        let text = format!("{c:?} {:?}", Some(&c));
        assert!(!text.contains("hunter2") && !text.contains("alice"), "{text}");
    }

    #[test]
    fn the_plan_keeps_replaces_or_deletes() {
        let on = |p: &str| Settings { proxy: p.into(), ..Default::default() };
        let kind = |a: Action| match a {
            Action::Keep => "keep",
            Action::Set(_) => "set",
            Action::Delete => "delete",
        };
        let old = on("http://proxy.example:8080");
        assert_eq!(kind(plan(&old, on("http://proxy.example:8080")).1), "keep");
        assert_eq!(kind(plan(&old, on("http://u:p@proxy.example:8080")).1), "set");
        assert_eq!(kind(plan(&old, on("")).1), "delete");
        assert_eq!(kind(plan(&old, on("http://other.example:8080")).1), "delete", "never send them to another server");
        assert_eq!(kind(plan(&old, on("http://proxy.example:3128")).1), "delete");
        assert_eq!(kind(plan(&old, on("ftp://proxy.example")).1), "delete", "an invalid address is dropped");
        assert_eq!(plan(&old, on("http://u:p@proxy.example:8080")).0.proxy, "http://proxy.example:8080");
    }
}
