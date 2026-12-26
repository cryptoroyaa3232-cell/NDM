//! Where the API key lives. It is never put in the app's settings file, and the page never gets it back.

pub trait KeyVault: Send + Sync {
    fn load(&self) -> Result<Option<String>, String>;
    fn save(&self, key: &str) -> Result<(), String>;
    fn delete(&self) -> Result<(), String>;
}

/// The operating system's credential store: Windows Credential Manager on Windows.
#[cfg(any(feature = "keyring-windows", feature = "keyring-linux"))]
pub struct OsVault {
    entry: keyring::Entry,
}

#[cfg(any(feature = "keyring-windows", feature = "keyring-linux"))]
impl OsVault {
    pub fn new() -> Result<Self, String> {
        keyring::Entry::new("Nova download manager", "gemini-api-key")
            .map(|entry| Self { entry })
            .map_err(|e| e.to_string())
    }
}

#[cfg(any(feature = "keyring-windows", feature = "keyring-linux"))]
impl KeyVault for OsVault {
    fn load(&self) -> Result<Option<String>, String> {
        match self.entry.get_password() {
            Ok(k) => Ok(Some(k)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn save(&self, key: &str) -> Result<(), String> {
        self.entry.set_password(key).map_err(|e| e.to_string())
    }

    fn delete(&self) -> Result<(), String> {
        match self.entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// For tests only: a vault that keeps the key in memory.
#[derive(Default)]
pub struct MemoryVault(pub std::sync::Mutex<Option<String>>);

impl KeyVault for MemoryVault {
    fn load(&self) -> Result<Option<String>, String> {
        Ok(self.0.lock().map_err(|_| "poisoned".to_string())?.clone())
    }

    fn save(&self, key: &str) -> Result<(), String> {
        *self.0.lock().map_err(|_| "poisoned".to_string())? = Some(key.to_string());
        Ok(())
    }

    fn delete(&self) -> Result<(), String> {
        *self.0.lock().map_err(|_| "poisoned".to_string())? = None;
        Ok(())
    }
}
