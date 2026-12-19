use serde::Deserialize;
use std::collections::HashMap;

/// One downloadable variant as reported by yt-dlp (`--dump-single-json`).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ExtractedFormat {
    #[serde(default)]
    pub format_id: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub ext: Option<String>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub fps: Option<f64>,
    /// `"none"` marks an audio-only format.
    #[serde(default)]
    pub vcodec: Option<String>,
    /// `"none"` marks a video-only format.
    #[serde(default)]
    pub acodec: Option<String>,
    /// yt-dlp's own container hints; the only signal for "generic" direct links
    /// that carry no codec information.
    #[serde(default)]
    pub video_ext: Option<String>,
    #[serde(default)]
    pub audio_ext: Option<String>,
    #[serde(default)]
    pub tbr: Option<f64>,
    #[serde(default)]
    pub filesize: Option<u64>,
    #[serde(default)]
    pub filesize_approx: Option<u64>,
    /// `https`, `m3u8_native`, `http_dash_segments`, ...
    #[serde(default)]
    pub protocol: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub format_note: Option<String>,
    #[serde(default)]
    pub http_headers: HashMap<String, String>,
    #[serde(default)]
    pub has_drm: Option<bool>,
    /// Present for fragmented formats (`http_dash_segments`).
    #[serde(default)]
    pub fragments: Option<Vec<Fragment>>,
    #[serde(default)]
    pub fragment_base_url: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Fragment {
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
}

impl ExtractedFormat {
    pub fn has_video(&self) -> bool {
        match self.vcodec.as_deref() {
            Some("none") => false,
            Some(_) => true,
            None => {
                self.height.is_some() || self.width.is_some() || self.video_ext.as_deref().is_some_and(|e| e != "none")
            }
        }
    }

    pub fn has_audio(&self) -> bool {
        match self.acodec.as_deref() {
            Some("none") => false,
            Some(_) => true,
            None => self.audio_ext.as_deref().is_some_and(|e| e != "none"),
        }
    }

    pub fn size_hint(&self) -> Option<u64> {
        self.filesize.or(self.filesize_approx)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ExtractedMedia {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub uploader: Option<String>,
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(default)]
    pub thumbnail: Option<String>,
    #[serde(default)]
    pub webpage_url: Option<String>,
    #[serde(default)]
    pub extractor_key: Option<String>,
    #[serde(default)]
    pub formats: Vec<ExtractedFormat>,
    /// Present when the URL is a playlist/carousel.
    #[serde(default)]
    pub entries: Option<Vec<Option<ExtractedMedia>>>,
    /// Single-format shortcut used when yt-dlp returns no `formats` list.
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub ext: Option<String>,
}

impl ExtractedMedia {
    pub fn is_playlist(&self) -> bool {
        self.entries.is_some()
    }

    /// Items of a playlist, skipping entries yt-dlp could not extract.
    pub fn items(&self) -> impl Iterator<Item = &ExtractedMedia> {
        self.entries.iter().flatten().flatten()
    }
}
