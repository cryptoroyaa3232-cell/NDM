//! The core's `config.json`.
//!
//! The file belongs to the core: it keeps the account order, the chosen location and similar user choices there. So
//! it is **merged**, never replaced: NDM overwrites only the keys below and leaves the rest as they are.

use serde_json::{Map, Value, json};
use std::path::Path;

pub(crate) const FILE_NAME: &str = "config.json";

/// The values that change on every start.
pub(crate) struct Launch<'a> {
    pub socks_listen: &'a str,
    pub socks_username: &'a str,
    pub socks_password: &'a str,
    pub api_listen: &'a str,
    pub api_username: &'a str,
    pub api_password_hash: &'a str,
}

fn section<'a>(root: &'a mut Map<String, Value>, name: &str) -> &'a mut Map<String, Value> {
    let slot = root.entry(name).or_insert_with(|| Value::Object(Map::new()));
    if !slot.is_object() {
        *slot = Value::Object(Map::new());
    }
    match slot {
        Value::Object(map) => map,
        _ => unreachable!("made an object above"),
    }
}

fn set(map: &mut Map<String, Value>, entries: Value) {
    if let Value::Object(entries) = entries {
        map.extend(entries);
    }
}

/// Applies NDM's rules to an existing configuration (or an empty one).
pub(crate) fn enforce(existing: Option<Value>, launch: &Launch<'_>) -> Value {
    let mut root = match existing {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    };
    set(
        section(&mut root, "proxy"),
        json!({
            "listen": launch.socks_listen,
            "username": launch.socks_username,
            "password": launch.socks_password,
        }),
    );
    set(
        section(&mut root, "dashboard"),
        json!({
            "enabled": true,
            "listen": launch.api_listen,
            "username": launch.api_username,
            "password_hash": launch.api_password_hash,
        }),
    );
    // Never touch the computer's proxy settings.
    set(section(&mut root, "system_proxy"), json!({ "mode": "clear" }));
    // No destination goes around Mozilla. The default region (Iran) would send its sites directly.
    set(
        section(&mut root, "routing"),
        json!({
            "enabled": false,
            "region": "",
            "direct": [],
            "warp": [],
            "warp_other_ports": false,
        }),
    );
    // WARP is a separate engine that NDM does not ship yet; a user's own upstream proxy and the shared relays (which
    // would see account requests) are off until the owner decides otherwise.
    set(
        section(&mut root, "network"),
        json!({
            "warp_enabled": false,
            "warp_only": false,
            "warp_always": false,
            "upstream_proxy_enabled": false,
            "shared_relay_enabled": false,
        }),
    );
    Value::Object(root)
}

/// The configuration on disk; `None` when there is none or it is not JSON (the core treats that the same way).
pub(crate) fn read(data_dir: &Path) -> std::io::Result<Option<Value>> {
    match std::fs::read(data_dir.join(FILE_NAME)) {
        Ok(data) => Ok(serde_json::from_slice(&data).ok()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Atomic, owner-only write (on Windows the folder's ACL under `%LOCALAPPDATA%` is what protects it).
pub(crate) fn write(data_dir: &Path, config: &Value) -> std::io::Result<()> {
    use std::io::Write;
    let temp = data_dir.join("config.json.ndm-tmp");
    let _ = std::fs::remove_file(&temp);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp)?;
    file.write_all(&serde_json::to_vec_pretty(config)?)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&temp, data_dir.join(FILE_NAME)).inspect_err(|_| {
        let _ = std::fs::remove_file(&temp);
    })
}

/// Removes the logins of the run that just ended. They are useless without that process, but need not stay on disk.
pub(crate) fn scrub(data_dir: &Path) -> std::io::Result<()> {
    let Some(mut config) = read(data_dir)? else { return Ok(()) };
    if let Value::Object(root) = &mut config {
        set(section(root, "proxy"), json!({ "username": "", "password": "" }));
        set(section(root, "dashboard"), json!({ "username": "", "password_hash": "" }));
    }
    write(data_dir, &config)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launch() -> Launch<'static> {
        Launch {
            socks_listen: "127.0.0.1:41000",
            socks_username: "user",
            socks_password: "pass",
            api_listen: "127.0.0.1:41001",
            api_username: "ndm",
            api_password_hash: "$2b$hash",
        }
    }

    #[test]
    fn a_new_file_gets_every_rule() {
        let c = enforce(None, &launch());
        assert_eq!(c["system_proxy"]["mode"], "clear");
        assert_eq!(c["routing"]["enabled"], false);
        assert_eq!(c["routing"]["region"], "");
        assert_eq!(c["routing"]["direct"], json!([]));
        assert_eq!(c["routing"]["warp_other_ports"], false);
        assert_eq!(c["network"]["warp_enabled"], false);
        assert_eq!(c["network"]["warp_only"], false);
        assert_eq!(c["network"]["upstream_proxy_enabled"], false);
        assert_eq!(c["network"]["shared_relay_enabled"], false);
        assert_eq!(c["proxy"]["password"], "pass");
        assert_eq!(c["dashboard"]["username"], "ndm");
    }

    #[test]
    fn user_choices_stay_and_dangerous_ones_are_overruled() {
        let existing = json!({
            "version": 2,
            "accounts": { "order": [{ "id": "a", "enabled": true }] },
            "proxy": { "country": "DE", "listen": "0.0.0.0:10810", "password": "" },
            "system_proxy": { "mode": "set" },
            "routing": { "enabled": true, "region": "ir" },
            "network": { "warp_only": true, "upstream_proxy_enabled": true, "hello_split": "sni" },
            "dashboard": "not an object"
        });
        let c = enforce(Some(existing), &launch());
        assert_eq!(c["accounts"]["order"][0]["id"], "a");
        assert_eq!(c["proxy"]["country"], "DE");
        assert_eq!(c["network"]["hello_split"], "sni");
        assert_eq!(c["version"], 2);
        assert_eq!(c["proxy"]["listen"], "127.0.0.1:41000");
        assert_eq!(c["system_proxy"]["mode"], "clear");
        assert_eq!(c["routing"]["enabled"], false);
        assert_eq!(c["network"]["warp_only"], false);
        assert_eq!(c["network"]["upstream_proxy_enabled"], false);
        assert_eq!(c["dashboard"]["listen"], "127.0.0.1:41001");
    }

    #[test]
    fn scrub_removes_logins_and_keeps_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), &enforce(Some(json!({ "accounts": { "order": [] } })), &launch())).unwrap();
        scrub(dir.path()).unwrap();
        let c = read(dir.path()).unwrap().unwrap();
        assert_eq!(c["proxy"]["password"], "");
        assert_eq!(c["dashboard"]["password_hash"], "");
        assert_eq!(c["proxy"]["listen"], "127.0.0.1:41000");
        assert!(c["accounts"].is_object());
    }
}
