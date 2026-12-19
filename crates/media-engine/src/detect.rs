use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    DirectVideo,
    DirectAudio,
    Hls,
    Dash,
    /// An HTML page; media must be found by an adapter/extractor.
    WebPage,
    Unknown,
}

impl SourceKind {
    pub fn is_stream(self) -> bool {
        matches!(self, Self::Hls | Self::Dash)
    }
}

fn ext_of(url: &Url) -> Option<String> {
    let last = url.path_segments()?.next_back()?;
    let (_, ext) = last.rsplit_once('.')?;
    Some(ext.to_ascii_lowercase())
}

/// Classifies by URL alone (cheap, no network).
pub fn classify_url(url: &Url) -> SourceKind {
    match ext_of(url).as_deref() {
        Some("mp4" | "m4v" | "webm" | "mkv" | "mov" | "avi" | "ts") => SourceKind::DirectVideo,
        Some("mp3" | "m4a" | "aac" | "ogg" | "oga" | "opus" | "flac" | "wav") => SourceKind::DirectAudio,
        Some("m3u8") => SourceKind::Hls,
        Some("mpd") => SourceKind::Dash,
        Some("html" | "htm") => SourceKind::WebPage,
        _ => SourceKind::Unknown,
    }
}

/// Refines using the response `Content-Type` and the first bytes of the body,
/// which beat file extensions when they disagree.
pub fn classify_response(content_type: Option<&str>, head: &[u8]) -> SourceKind {
    let trimmed = head.iter().position(|b| !b.is_ascii_whitespace()).map_or(head, |i| &head[i..]);
    if trimmed.starts_with(b"#EXTM3U") {
        return SourceKind::Hls;
    }
    if trimmed.starts_with(b"<?xml") || trimmed.starts_with(b"<MPD") {
        let text = String::from_utf8_lossy(&trimmed[..trimmed.len().min(2048)]);
        if text.contains("<MPD") {
            return SourceKind::Dash;
        }
    }
    let ct = content_type.unwrap_or("").split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    match ct.as_str() {
        "application/vnd.apple.mpegurl" | "application/x-mpegurl" | "audio/mpegurl" | "audio/x-mpegurl" => {
            SourceKind::Hls
        }
        "application/dash+xml" => SourceKind::Dash,
        "text/html" | "application/xhtml+xml" => SourceKind::WebPage,
        c if c.starts_with("video/") => SourceKind::DirectVideo,
        c if c.starts_with("audio/") => SourceKind::DirectAudio,
        _ => SourceKind::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn classifies_by_extension() {
        assert_eq!(classify_url(&u("https://x.test/a.MP4?sig=1")), SourceKind::DirectVideo);
        assert_eq!(classify_url(&u("https://x.test/a.m4a")), SourceKind::DirectAudio);
        assert_eq!(classify_url(&u("https://x.test/live/index.m3u8")), SourceKind::Hls);
        assert_eq!(classify_url(&u("https://x.test/v/manifest.mpd")), SourceKind::Dash);
        assert_eq!(classify_url(&u("https://x.test/watch")), SourceKind::Unknown);
    }

    #[test]
    fn body_beats_extension() {
        assert_eq!(classify_response(None, b"#EXTM3U\n#EXT-X-VERSION:3"), SourceKind::Hls);
        assert_eq!(classify_response(None, b"<?xml version=\"1.0\"?>\n<MPD xmlns=\"x\">"), SourceKind::Dash);
        assert_eq!(classify_response(Some("text/html; charset=utf-8"), b"<html>"), SourceKind::WebPage);
        assert_eq!(classify_response(Some("video/mp4"), &[0, 0, 0, 24]), SourceKind::DirectVideo);
        assert_eq!(classify_response(Some("audio/mpeg"), &[]), SourceKind::DirectAudio);
    }
}
