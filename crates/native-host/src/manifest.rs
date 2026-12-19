//! Native-messaging host manifests. They name the only extensions allowed to talk to the host.

use serde_json::{Value, json};
use std::path::Path;

/// Name the extension passes to `sendNativeMessage`.
pub const HOST_NAME: &str = "app.nova.host";

/// Chromium extension IDs allowed to use the host. The first one is derived from
/// the `key` in `extensions/browser/manifest.chrome.json`, so unpacked and
/// packaged builds share it. After publishing to the Chrome Web Store, add the
/// ID the store assigns here and rebuild.
pub const CHROME_EXTENSION_IDS: &[&str] = &["jedmniddcihaoeemlbpbmfkgeiaeapgj"];

/// Firefox add-on ID (`browser_specific_settings.gecko.id` in the Firefox manifest).
pub const FIREFOX_EXTENSION_ID: &str = "nova-downloader@nova.app";

/// Manifest for Chrome, Edge, Brave, Vivaldi… (`allowed_origins`).
pub fn chromium_manifest(host_exe: &Path) -> Value {
    json!({
        "name": HOST_NAME,
        "description": "Nova download manager",
        "path": host_exe,
        "type": "stdio",
        "allowed_origins": CHROME_EXTENSION_IDS.iter().map(|id| format!("chrome-extension://{id}/")).collect::<Vec<_>>(),
    })
}

/// Manifest for Firefox (`allowed_extensions`).
pub fn firefox_manifest(host_exe: &Path) -> Value {
    json!({
        "name": HOST_NAME,
        "description": "Nova download manager",
        "path": host_exe,
        "type": "stdio",
        "allowed_extensions": [FIREFOX_EXTENSION_ID],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifests_allow_only_the_nova_extension() {
        let exe = Path::new("C:\\Nova\\nova-host.exe");
        let c = chromium_manifest(exe);
        assert_eq!(c["name"], HOST_NAME);
        assert_eq!(c["type"], "stdio");
        let origins = c["allowed_origins"].as_array().unwrap();
        assert!(!origins.is_empty());
        assert!(
            origins
                .iter()
                .all(|o| o.as_str().unwrap().starts_with("chrome-extension://") && o.as_str().unwrap().ends_with('/'))
        );
        assert!(origins.iter().all(|o| !o.as_str().unwrap().contains('*')), "wildcards would let any extension in");
        let f = firefox_manifest(exe);
        assert_eq!(f["allowed_extensions"], json!([FIREFOX_EXTENSION_ID]));
        assert!(f.get("allowed_origins").is_none());
    }

    #[test]
    fn chrome_ids_are_32_letters_a_to_p() {
        for id in CHROME_EXTENSION_IDS {
            assert_eq!(id.len(), 32);
            assert!(id.chars().all(|c| ('a'..='p').contains(&c)));
        }
    }
}
