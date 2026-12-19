//! Nova media engine: detect media, describe real qualities, produce a
//! [`DownloadPlan`], and execute it (download, mux, validate, publish).
//!
//! The engine never decides *how bytes are fetched* (that is the download
//! core) and never contains site-specific logic (that lives in adapters).

pub mod adapter;
pub mod dash;
pub mod detect;
pub mod error;
pub mod ffmpeg;
pub mod hls;
pub mod inspect;
pub mod job;
pub mod select;
pub mod types;
pub mod ytdlp_map;

pub use error::MediaError;

pub use select::{QualityChoice, select_option};
pub use types::{
    DownloadPlan, MediaInfo, MediaItem, MediaOption, MuxPolicy, OptionKind, PlannedStream, StreamRole, StreamSource,
};

pub use adapter::{AdapterContext, AdapterRegistry, AdapterStatus, SiteAdapter};
pub use ffmpeg::{FfmpegConfig, Tools, ValidationExpectation, ValidationReport};
pub use inspect::{InspectOptions, MediaEngine, inspect_with_ytdlp};
pub use job::{JobEvent, JobEventFn, JobSettings, MediaJob, MediaJobOutcome, Stage};
