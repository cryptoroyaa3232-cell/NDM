//! Browser integration without an open port.
//!
//! The browser extension talks to `nova-host` through the browser's native
//! messaging channel (stdin/stdout, only for extension IDs listed in the host
//! manifest). The host validates the request and drops it as a small JSON file
//! into the app's `inbox` folder; the desktop app picks it up from there. No
//! network listener exists, so nothing a web page does can reach Nova directly.

mod config;
mod host;
mod manifest;
mod paths;
mod protocol;
mod request;
mod spool;

pub use config::{BrowserConfig, DEFAULT_EXTENSIONS};
pub use host::{app_running, handle, wake_target};
pub use manifest::{CHROME_EXTENSION_IDS, FIREFOX_EXTENSION_ID, HOST_NAME, chromium_manifest, firefox_manifest};
pub use paths::{ALIVE_FILE, APP_ID, CONFIG_FILE, HOST_FILE, INBOX_DIR, data_dir};
pub use protocol::{MAX_INCOMING, read_message, write_message};
pub use request::{Handoff, HandoffKind, Incoming, Raw, Reject};
pub use spool::{MAX_INBOX_FILES, drain, enqueue};

/// Version of the message format shared by the extension, host and app.
pub const PROTOCOL: u32 = 1;
