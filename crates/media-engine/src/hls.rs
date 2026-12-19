//! HLS parsing: master playlist → qualities, media playlist → segment list.

use crate::error::MediaError;
use crate::types::{MediaOption, OptionKind, quality_label};
use m3u8_rs::{AlternativeMediaType, KeyMethod, Playlist};
use url::Url;

pub enum ParsedHls {
    Master(Vec<HlsVariant>),
    Media(HlsSegments),
}

#[derive(Debug, Clone)]
pub struct HlsVariant {
    pub url: Url,
    pub bandwidth: u64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f64>,
    pub codecs: Option<String>,
    /// Separate audio rendition (EXT-X-MEDIA TYPE=AUDIO) when the variant has one.
    pub audio_url: Option<Url>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HlsSegments {
    pub init: Option<Url>,
    pub segments: Vec<Url>,
    pub duration: f64,
}

fn join(base: &Url, rel: &str) -> Result<Url, MediaError> {
    base.join(rel).map_err(|e| MediaError::BadManifest(format!("bad URI '{rel}': {e}")))
}

pub fn parse(base: &Url, body: &[u8]) -> Result<ParsedHls, MediaError> {
    let playlist = m3u8_rs::parse_playlist_res(body)
        .map_err(|e| MediaError::BadManifest(format!("not a valid HLS playlist: {e:?}")))?;
    match playlist {
        Playlist::MasterPlaylist(m) => {
            let mut variants = Vec::new();
            for v in m.variants.iter().filter(|v| !v.is_i_frame) {
                let audio_url = match &v.audio {
                    Some(group) => m
                        .alternatives
                        .iter()
                        .filter(|a| a.media_type == AlternativeMediaType::Audio && &a.group_id == group)
                        .find_map(|a| a.uri.as_deref())
                        .map(|u| join(base, u))
                        .transpose()?,
                    None => None,
                };
                variants.push(HlsVariant {
                    url: join(base, &v.uri)?,
                    bandwidth: v.bandwidth,
                    width: v.resolution.map(|r| r.width as u32),
                    height: v.resolution.map(|r| r.height as u32),
                    fps: v.frame_rate,
                    codecs: v.codecs.clone(),
                    audio_url,
                });
            }
            if variants.is_empty() {
                return Err(MediaError::BadManifest("master playlist has no variants".into()));
            }
            Ok(ParsedHls::Master(variants))
        }
        Playlist::MediaPlaylist(p) => {
            if !p.end_list {
                return Err(MediaError::LiveStream);
            }
            if p.segments.is_empty() {
                return Err(MediaError::BadManifest("media playlist has no segments".into()));
            }
            let mut init: Option<Url> = None;
            let mut segments = Vec::with_capacity(p.segments.len());
            let mut duration = 0f64;
            for seg in &p.segments {
                if let Some(key) = &seg.key {
                    let identity = key.keyformat.as_deref().is_none_or(|f| f == "identity");
                    match (&key.method, identity) {
                        (KeyMethod::None, _) => {}
                        (_, false) | (KeyMethod::SampleAES, _) => return Err(MediaError::Drm),
                        _ => return Err(MediaError::EncryptedStream),
                    }
                }
                if let Some(map) = &seg.map {
                    let u = join(base, &map.uri)?;
                    match &init {
                        None => init = Some(u),
                        Some(first) if *first == u => {}
                        // A changing init segment needs per-segment remuxing.
                        Some(_) => return Err(MediaError::BadManifest("playlist changes its init segment".into())),
                    }
                }
                segments.push(join(base, &seg.uri)?);
                duration += f64::from(seg.duration);
            }
            Ok(ParsedHls::Media(HlsSegments { init, segments, duration }))
        }
    }
}

/// Turns variants into selectable options. Only reported facts are shown.
pub fn variants_to_options(
    variants: &[HlsVariant],
    build: impl Fn(&HlsVariant) -> crate::types::DownloadPlan,
) -> Vec<MediaOption> {
    let mut out: Vec<MediaOption> = Vec::new();
    let mut sorted: Vec<&HlsVariant> = variants.iter().collect();
    sorted.sort_by_key(|v| std::cmp::Reverse((v.height.unwrap_or(0), v.bandwidth)));
    for v in sorted {
        let height = v.height;
        // Keep the best bandwidth per height.
        if out.iter().any(|o| o.height == height && height.is_some()) {
            continue;
        }
        let label = match height {
            Some(h) => quality_label(h),
            None => format!("{} kbps", v.bandwidth / 1000),
        };
        let plan = build(v);
        out.push(MediaOption {
            id: format!("hls-{}-{}", height.unwrap_or(0), v.bandwidth),
            kind: OptionKind::Video,
            label,
            width: v.width,
            height,
            fps: v.fps,
            video_codec: v.codecs.clone(),
            audio_codec: None,
            container: "mp4".into(),
            est_size: None,
            bitrate_kbps: Some(v.bandwidth as f64 / 1000.0),
            needs_mux: v.audio_url.is_some(),
            plan,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const MASTER: &str = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=640x360,CODECS=\"avc1.4d401e,mp4a.40.2\"\nlow/index.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=2800000,RESOLUTION=1280x720,FRAME-RATE=30\nhigh/index.m3u8\n";
    const MEDIA: &str = "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:4\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXTINF:4.0,\nseg0.ts\n#EXTINF:4.0,\nseg1.ts\n#EXTINF:2.5,\nseg2.ts\n#EXT-X-ENDLIST\n";

    fn base() -> Url {
        Url::parse("https://cdn.test/v/master.m3u8").unwrap()
    }

    #[test]
    fn master_lists_real_qualities() {
        let ParsedHls::Master(v) = parse(&base(), MASTER.as_bytes()).unwrap() else { panic!("expected master") };
        assert_eq!(v.len(), 2);
        assert_eq!(v[1].height, Some(720));
        assert_eq!(v[1].url.as_str(), "https://cdn.test/v/high/index.m3u8");
        assert_eq!(v[0].codecs.as_deref(), Some("avc1.4d401e,mp4a.40.2"));
    }

    #[test]
    fn media_playlist_resolves_segments_in_order() {
        let ParsedHls::Media(m) = parse(&base(), MEDIA.as_bytes()).unwrap() else { panic!("expected media") };
        assert_eq!(m.segments.len(), 3);
        assert_eq!(m.segments[2].as_str(), "https://cdn.test/v/seg2.ts");
        assert!((m.duration - 10.5).abs() < 0.01);
    }

    #[test]
    fn live_and_encrypted_playlists_are_rejected_clearly() {
        let live = MEDIA.replace("#EXT-X-ENDLIST\n", "");
        assert!(matches!(parse(&base(), live.as_bytes()), Err(MediaError::LiveStream)));
        let enc =
            MEDIA.replace("#EXTINF:4.0,\nseg0.ts", "#EXT-X-KEY:METHOD=AES-128,URI=\"k.bin\"\n#EXTINF:4.0,\nseg0.ts");
        assert!(matches!(parse(&base(), enc.as_bytes()), Err(MediaError::EncryptedStream)));
        let drm = MEDIA.replace("#EXTINF:4.0,\nseg0.ts", "#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://x\",KEYFORMAT=\"com.apple.streamingkeydelivery\"\n#EXTINF:4.0,\nseg0.ts");
        assert!(matches!(parse(&base(), drm.as_bytes()), Err(MediaError::Drm)));
    }

    #[test]
    fn garbage_is_a_manifest_error_not_a_panic() {
        assert!(matches!(parse(&base(), b"<html>nope</html>"), Err(MediaError::BadManifest(_))));
        assert!(matches!(parse(&base(), b""), Err(MediaError::BadManifest(_))));
    }
}
