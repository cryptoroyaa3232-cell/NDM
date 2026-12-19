//! Bridge to the external `yt-dlp` extractor.
//!
//! yt-dlp always runs as a separate, time-limited process and is used only to
//! *extract* metadata and format URLs. Bytes are downloaded by the Rust core so
//! resume and integrity rules stay uniform. A crash, hang or malformed output
//! here fails only the one extraction job.

mod classify;
mod cookies;
mod model;
mod runner;

pub use classify::{FailureClass, classify_failure};
pub use cookies::CookieFile;
pub use model::{ExtractedFormat, ExtractedMedia, Fragment};
pub use runner::{BridgeConfig, BridgeError, ExtractRequest, YtDlp};
