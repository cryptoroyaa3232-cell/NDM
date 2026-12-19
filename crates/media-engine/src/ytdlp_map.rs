//! Turns yt-dlp extraction results into Nova media options and plans.

use crate::error::MediaError;
use crate::types::*;
use nova_ytdlp_bridge::{ExtractedFormat, ExtractedMedia};

const HEADER_ALLOWLIST: [&str; 5] = ["user-agent", "referer", "origin", "accept", "accept-language"];
const IMAGE_EXTS: [&str; 5] = ["jpg", "jpeg", "png", "webp", "gif"];

pub struct MapOptions {
    /// `Cookie` headers from the extractor are dropped unless the user gave
    /// explicit consent to authenticated downloads.
    pub forward_cookie_header: bool,
}

fn headers_of(f: &ExtractedFormat, opts: &MapOptions) -> Vec<(String, String)> {
    f.http_headers
        .iter()
        .filter(|(k, _)| {
            let k = k.to_ascii_lowercase();
            HEADER_ALLOWLIST.contains(&k.as_str()) || (opts.forward_cookie_header && k == "cookie")
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

fn source_of(f: &ExtractedFormat) -> Option<StreamSource> {
    if let Some(frags) = &f.fragments {
        let base = f.fragment_base_url.as_deref().unwrap_or("");
        let urls: Vec<String> = frags
            .iter()
            .filter_map(|fr| match (&fr.url, &fr.path) {
                (Some(u), _) => Some(u.clone()),
                (None, Some(p)) => Some(format!("{base}{p}")),
                _ => None,
            })
            .collect();
        if urls.is_empty() {
            return None;
        }
        return Some(StreamSource::Segments { init: None, segments: urls });
    }
    if f.url.is_empty() {
        return None;
    }
    match f.protocol.as_deref() {
        Some("m3u8" | "m3u8_native") => Some(StreamSource::Hls { playlist_url: f.url.clone() }),
        Some("http" | "https") | None => Some(StreamSource::Progressive { url: f.url.clone() }),
        _ => None, // rtmp, websocket and other protocols are not supported
    }
}

fn stream_of(f: &ExtractedFormat, role: StreamRole, opts: &MapOptions) -> Option<PlannedStream> {
    Some(PlannedStream {
        role,
        source: source_of(f)?,
        headers: headers_of(f, opts),
        ext: f.ext.clone().unwrap_or_else(|| "mp4".into()),
        expect_video: matches!(role, StreamRole::Video | StreamRole::Muxed),
        expect_audio: matches!(role, StreamRole::Audio) || (role == StreamRole::Muxed && f.has_audio()),
        est_size: f.size_hint(),
    })
}

fn container_for(video_ext: &str, audio_ext: Option<&str>) -> &'static str {
    let mp4_family = |e: &str| matches!(e, "mp4" | "m4v" | "m4a" | "mov");
    match audio_ext {
        None if mp4_family(video_ext) => "mp4",
        None if video_ext == "webm" => "webm",
        Some(a) if mp4_family(video_ext) && mp4_family(a) => "mp4",
        Some(a) if video_ext == "webm" && matches!(a, "webm" | "opus" | "ogg") => "webm",
        _ => "mkv",
    }
}

fn audio_rank(f: &ExtractedFormat) -> (u64, u64) {
    (f.tbr.unwrap_or(0.0) as u64, u64::from(matches!(f.ext.as_deref(), Some("m4a" | "mp4"))))
}

fn video_label(f: &ExtractedFormat) -> String {
    let base = f.height.map_or_else(|| f.format_note.clone().unwrap_or_else(|| "Original".into()), quality_label);
    match f.fps {
        Some(fps) if fps >= 50.0 => format!("{base} {}fps", fps.round() as u32),
        _ => base,
    }
}

fn codec(c: &Option<String>) -> Option<String> {
    c.clone().filter(|c| c != "none")
}

pub fn media_to_item(m: &ExtractedMedia, opts: &MapOptions) -> MediaItem {
    let title = m.title.clone().unwrap_or_else(|| m.id.clone());
    let usable: Vec<&ExtractedFormat> = m
        .formats
        .iter()
        .filter(|f| f.has_drm != Some(true) && f.ext.as_deref() != Some("mhtml") && source_of(f).is_some())
        .collect();
    let best_audio = usable.iter().filter(|f| f.has_audio() && !f.has_video()).max_by_key(|f| audio_rank(f)).copied();

    let mut options: Vec<MediaOption> = Vec::new();
    for f in &usable {
        let ext = f.ext.clone().unwrap_or_else(|| "mp4".into());
        let (kind, role) = match (f.has_video(), f.has_audio()) {
            (true, true) => (OptionKind::Video, StreamRole::Muxed),
            (true, false) => (OptionKind::Video, StreamRole::Video),
            (false, true) => (OptionKind::Audio, StreamRole::Audio),
            (false, false) => continue,
        };
        let Some(main) = stream_of(f, role, opts) else { continue };
        let mut streams = vec![main];
        let mut audio_ext = None;
        if role == StreamRole::Video
            && let Some(a) = best_audio
            && let Some(s) = stream_of(a, StreamRole::Audio, opts)
        {
            audio_ext = a.ext.clone();
            streams.push(s);
        }
        let output_ext = match kind {
            OptionKind::Audio => ext.clone(),
            _ => container_for(&ext, audio_ext.as_deref()).to_string(),
        };
        let est = streams.iter().map(|s| s.est_size).sum::<Option<u64>>();
        let label = match kind {
            OptionKind::Audio => format!("Audio {} kbps {}", f.tbr.map_or(0, |t| t as u32), ext),
            _ => video_label(f),
        };
        let id = if streams.len() == 2 {
            format!("{}+{}", f.format_id, best_audio.map_or("", |a| a.format_id.as_str()))
        } else {
            f.format_id.clone()
        };
        options.push(MediaOption {
            id,
            kind,
            label,
            width: f.width,
            height: f.height,
            fps: f.fps,
            video_codec: codec(&f.vcodec),
            audio_codec: codec(&f.acodec)
                .or_else(|| best_audio.and_then(|a| codec(&a.acodec)).filter(|_| streams.len() == 2)),
            container: output_ext.clone(),
            est_size: est,
            bitrate_kbps: f.tbr,
            needs_mux: streams.len() == 2,
            plan: DownloadPlan {
                title: title.clone(),
                streams,
                output_ext,
                expected_duration: m.duration,
                mux: MuxPolicy::default(),
            },
        });
    }

    // Images (photo posts) arrive as a plain URL with an image extension.
    if options.is_empty()
        && let (Some(url), Some(ext)) = (&m.url, &m.ext)
        && IMAGE_EXTS.contains(&ext.as_str())
    {
        options.push(MediaOption {
            id: "image".into(),
            kind: OptionKind::Image,
            label: format!("Image ({ext})"),
            width: None,
            height: None,
            fps: None,
            video_codec: None,
            audio_codec: None,
            container: ext.clone(),
            est_size: None,
            bitrate_kbps: None,
            needs_mux: false,
            plan: DownloadPlan {
                title: title.clone(),
                streams: vec![PlannedStream {
                    role: StreamRole::Muxed,
                    source: StreamSource::Progressive { url: url.clone() },
                    headers: Vec::new(),
                    ext: ext.clone(),
                    expect_video: false,
                    expect_audio: false,
                    est_size: None,
                }],
                output_ext: ext.clone(),
                expected_duration: None,
                mux: MuxPolicy::default(),
            },
        });
    }

    // Best first; keep one option per (kind, height, container-family).
    options.sort_by(|a, b| {
        (b.kind as u8 == OptionKind::Video as u8, b.height, b.bitrate_kbps.map(|x| x as u64)).cmp(&(
            a.kind as u8 == OptionKind::Video as u8,
            a.height,
            a.bitrate_kbps.map(|x| x as u64),
        ))
    });
    let mut seen = std::collections::HashSet::new();
    options.retain(|o| seen.insert((o.kind, o.height, o.audio_codec.is_some() || o.needs_mux)));

    MediaItem { id: m.id.clone(), title, duration: m.duration, options }
}

pub fn media_to_info(
    adapter_id: &str,
    source_url: &str,
    m: &ExtractedMedia,
    opts: &MapOptions,
) -> Result<crate::types::MediaInfo, MediaError> {
    let items: Vec<MediaItem> = if m.is_playlist() {
        m.items().map(|e| media_to_item(e, opts)).filter(|i| !i.options.is_empty()).collect()
    } else {
        vec![media_to_item(m, opts)].into_iter().filter(|i| !i.options.is_empty()).collect()
    };
    if items.is_empty() {
        return Err(MediaError::Unavailable);
    }
    Ok(MediaInfo {
        source_url: source_url.to_string(),
        adapter_id: adapter_id.to_string(),
        title: m.title.clone().unwrap_or_else(|| items[0].title.clone()),
        uploader: m.uploader.clone(),
        thumbnail: m.thumbnail.clone(),
        items,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn media() -> ExtractedMedia {
        serde_json::from_str(
            r#"{"id":"v1","title":"Demo","duration":12.5,"formats":[
              {"format_id":"a64","url":"https://c.test/a64.m4a","ext":"m4a","vcodec":"none","acodec":"mp4a","tbr":64,"protocol":"https"},
              {"format_id":"a128","url":"https://c.test/a128.m4a","ext":"m4a","vcodec":"none","acodec":"mp4a","tbr":128,"protocol":"https"},
              {"format_id":"v1080","url":"https://c.test/v1080.mp4","ext":"mp4","height":1080,"width":1920,"fps":60,"vcodec":"avc1","acodec":"none","tbr":4000,"filesize":4000,"protocol":"https",
               "http_headers":{"User-Agent":"UA","Cookie":"secret=1","X-Weird":"x"}},
              {"format_id":"v720","url":"https://c.test/v720.mp4","ext":"mp4","height":720,"width":1280,"vcodec":"avc1","acodec":"none","tbr":2000,"protocol":"https"},
              {"format_id":"m360","url":"https://c.test/m360.mp4","ext":"mp4","height":360,"vcodec":"avc1","acodec":"mp4a","tbr":600,"protocol":"https"},
              {"format_id":"drm","url":"https://c.test/d.mp4","ext":"mp4","height":2160,"vcodec":"avc1","acodec":"none","has_drm":true},
              {"format_id":"sb","url":"https://c.test/sb.mhtml","ext":"mhtml","height":90}
            ]}"#,
        )
        .unwrap()
    }

    #[test]
    fn only_real_qualities_are_listed_best_first() {
        let item = media_to_item(&media(), &MapOptions { forward_cookie_header: false });
        let labels: Vec<_> = item.options.iter().map(|o| o.label.as_str()).collect();
        assert_eq!(labels[..3], ["1080p Full HD 60fps", "720p HD", "360p"]);
        assert!(!labels.iter().any(|l| l.contains("2160")), "DRM format must not be offered");
        assert!(!labels.iter().any(|l| l.contains("90p")), "storyboards are not media");
    }

    #[test]
    fn video_only_formats_are_paired_with_the_best_audio() {
        let item = media_to_item(&media(), &MapOptions { forward_cookie_header: false });
        let hd = &item.options[0];
        assert!(hd.needs_mux);
        assert_eq!(hd.id, "v1080+a128");
        assert_eq!(hd.plan.streams.len(), 2);
        assert_eq!(hd.plan.output_ext, "mp4");
        let muxed = item.options.iter().find(|o| o.height == Some(360)).unwrap();
        assert!(!muxed.needs_mux);
    }

    #[test]
    fn cookie_header_is_dropped_without_consent() {
        let off = media_to_item(&media(), &MapOptions { forward_cookie_header: false });
        let h = &off.options[0].plan.streams[0].headers;
        assert!(h.iter().any(|(k, _)| k == "User-Agent"));
        assert!(!h.iter().any(|(k, _)| k.eq_ignore_ascii_case("cookie")));
        assert!(!h.iter().any(|(k, _)| k == "X-Weird"));
        let on = media_to_item(&media(), &MapOptions { forward_cookie_header: true });
        assert!(on.options[0].plan.streams[0].headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("cookie")));
    }

    #[test]
    fn audio_only_options_exist_and_image_posts_are_supported() {
        let item = media_to_item(&media(), &MapOptions { forward_cookie_header: false });
        assert!(item.options.iter().any(|o| o.kind == OptionKind::Audio));
        let img: ExtractedMedia =
            serde_json::from_str(r#"{"id":"p","title":"Photo","url":"https://c.test/p.jpg","ext":"jpg"}"#).unwrap();
        let item = media_to_item(&img, &MapOptions { forward_cookie_header: false });
        assert_eq!(item.options[0].kind, OptionKind::Image);
    }

    #[test]
    fn generic_direct_links_without_codec_info_are_still_offered() {
        // Shape produced by yt-dlp's generic HTML5 extractor for a plain <video> tag.
        let m: ExtractedMedia = serde_json::from_str(
            r#"{"id":"page-1","title":"My page","formats":[{"format_id":"0","url":"http://h.test/clip.mp4","ext":"mp4","vcodec":null,
                "video_ext":"mp4","audio_ext":"none","protocol":"http","http_headers":{"Referer":"http://h.test/page.html"}}]}"#,
        )
        .unwrap();
        let item = media_to_item(&m, &MapOptions { forward_cookie_header: false });
        assert_eq!(item.options.len(), 1);
        assert_eq!(item.options[0].kind, OptionKind::Video);
        assert_eq!(item.options[0].plan.output_ext, "mp4");
        assert!(item.options[0].plan.streams[0].headers.iter().any(|(k, _)| k == "Referer"));
    }

    #[test]
    fn nothing_downloadable_is_reported_as_unavailable() {
        let empty: ExtractedMedia = serde_json::from_str(r#"{"id":"x","formats":[]}"#).unwrap();
        assert!(matches!(
            media_to_info("t", "https://x", &empty, &MapOptions { forward_cookie_header: false }),
            Err(MediaError::Unavailable)
        ));
    }
}
