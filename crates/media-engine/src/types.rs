use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StreamRole {
    Video,
    Audio,
    /// Video and audio already combined in one stream.
    Muxed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum StreamSource {
    /// One URL that serves the whole stream (supports the segmented core).
    Progressive { url: String },
    /// An HLS media (or master) playlist resolved when the job runs.
    Hls { playlist_url: String },
    /// Explicit init segment and media segments in order (DASH, fragments).
    Segments { init: Option<String>, segments: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedStream {
    pub role: StreamRole,
    pub source: StreamSource,
    pub headers: Vec<(String, String)>,
    /// File extension hint for the intermediate file (`mp4`, `m4a`, `ts`, ...).
    pub ext: String,
    pub expect_video: bool,
    pub expect_audio: bool,
    pub est_size: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MuxPolicy {
    /// Re-encoding is a last resort and only happens when the user allows it.
    pub allow_reencode: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DownloadPlan {
    pub title: String,
    pub streams: Vec<PlannedStream>,
    /// Final container extension (`mp4`, `m4a`, ...).
    pub output_ext: String,
    pub expected_duration: Option<f64>,
    pub mux: MuxPolicy,
}

impl DownloadPlan {
    pub fn expects_video(&self) -> bool {
        self.streams.iter().any(|s| s.expect_video)
    }
    pub fn expects_audio(&self) -> bool {
        self.streams.iter().any(|s| s.expect_audio)
    }
    pub fn needs_mux(&self) -> bool {
        self.streams.len() > 1
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OptionKind {
    Video,
    Audio,
    Image,
}

/// A selectable quality, built only from facts the source reported.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaOption {
    pub id: String,
    pub kind: OptionKind,
    /// Human label such as `1080p Full HD` or `Audio 128 kbps`.
    pub label: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f64>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub container: String,
    pub est_size: Option<u64>,
    pub bitrate_kbps: Option<f64>,
    /// True when audio and video arrive separately and must be combined.
    pub needs_mux: bool,
    pub plan: DownloadPlan,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaItem {
    pub id: String,
    pub title: String,
    pub duration: Option<f64>,
    pub options: Vec<MediaOption>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaInfo {
    pub source_url: String,
    pub adapter_id: String,
    pub title: String,
    pub uploader: Option<String>,
    pub thumbnail: Option<String>,
    /// More than one item means a playlist or carousel.
    pub items: Vec<MediaItem>,
}

/// Quality label from a real frame height, e.g. `720p HD`.
pub fn quality_label(height: u32) -> String {
    match height {
        h if h >= 2160 => format!("{h}p 4K"),
        h if h >= 1440 => format!("{h}p"),
        h if h >= 1080 => format!("{h}p Full HD"),
        h if h >= 720 => format!("{h}p HD"),
        h => format!("{h}p"),
    }
}

#[cfg(test)]
mod tests {
    use super::quality_label;

    #[test]
    fn labels_follow_the_spec() {
        assert_eq!(quality_label(144), "144p");
        assert_eq!(quality_label(720), "720p HD");
        assert_eq!(quality_label(1080), "1080p Full HD");
        assert_eq!(quality_label(1440), "1440p");
        assert_eq!(quality_label(2160), "2160p 4K");
    }
}
