//! Everything the desktop and the Android app share: the download queue (`manager`), settings, link analysis,
//! tool discovery and the error type the UI sees. It has no GUI dependency, so both apps drive the same code.

pub mod after_download;
pub mod ai_bridge;
pub mod analyze;
pub mod api;
pub mod error;
pub mod grabs;
pub mod hotkeys;
pub mod manager;
pub mod multi;
pub mod proxy_secret;
pub mod settings;
pub mod tools;
pub mod torrent;

/// The site grabber's types (options, found files) for apps that talk to it directly.
pub use nova_site_grabber as grabber;
