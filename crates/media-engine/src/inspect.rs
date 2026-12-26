//! `MediaEngine`: turns a URL into described, selectable media.

use crate::adapter::{AdapterContext, AdapterRegistry, SiteAdapter};
use crate::dash::{self, DashTrack, DashTrackKind};
use crate::detect::{SourceKind, classify_response, classify_url};
use crate::error::MediaError;
use crate::ffmpeg::Tools;
use crate::hls::{self, HlsVariant, ParsedHls};
use crate::job::{JobSettings, MediaJob};
use crate::types::*;
use crate::ytdlp_map::{MapOptions, media_to_info};
use async_trait::async_trait;
use nova_download_core::{DownloadOptions, Downloader};
use nova_ytdlp_bridge::{CookieFile, ExtractRequest, YtDlp};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use url::Url;

const MANIFEST_LIMIT: u64 = 8 * 1024 * 1024;

#[derive(Default, Clone)]
pub struct InspectOptions {
    pub cookies: Option<Arc<CookieFile>>,
    pub playlist: bool,
}

pub struct MediaEngine {
    downloader: Arc<Downloader>,
    tools: Arc<Tools>,
    ytdlp: Option<Arc<YtDlp>>,
    registry: AdapterRegistry,
}

/// Fallback for any page no dedicated adapter claims.
struct GenericYtDlp;

#[async_trait]
impl SiteAdapter for GenericYtDlp {
    fn id(&self) -> &'static str {
        "generic-ytdlp"
    }
    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }
    fn can_handle(&self, _: &Url) -> bool {
        true
    }
    async fn inspect(&self, url: &Url, ctx: &AdapterContext) -> Result<MediaInfo, MediaError> {
        inspect_with_ytdlp(self.id(), url, ctx, false).await
    }
}

/// Shared by every yt-dlp based adapter.
pub async fn inspect_with_ytdlp(
    adapter_id: &str,
    url: &Url,
    ctx: &AdapterContext,
    playlist: bool,
) -> Result<MediaInfo, MediaError> {
    let ytdlp = ctx.ytdlp.as_ref().ok_or_else(|| MediaError::Tool("yt-dlp is not configured".into()))?;
    let extracted = ytdlp
        .extract(&ExtractRequest { url: url.as_str(), playlist, cookies: ctx.cookies.as_deref() }, &ctx.cancel)
        .await?;
    media_to_info(adapter_id, url.as_str(), &extracted, &MapOptions { forward_cookie_header: ctx.cookies.is_some() })
}

fn single(url: &Url, adapter: &str, title: String, options: Vec<MediaOption>, duration: Option<f64>) -> MediaInfo {
    MediaInfo {
        source_url: url.to_string(),
        adapter_id: adapter.into(),
        title: title.clone(),
        uploader: None,
        thumbnail: None,
        items: vec![MediaItem { id: url.to_string(), title, duration, options }],
    }
}

fn dash_option(v: &DashTrack, audio: Option<&DashTrack>, duration: Option<f64>, title: &str) -> MediaOption {
    let seg = |t: &DashTrack, role| PlannedStream {
        role,
        source: StreamSource::Segments {
            init: t.init.as_ref().map(Url::to_string),
            segments: t.segments.iter().map(Url::to_string).collect(),
        },
        headers: Vec::new(),
        ext: "mp4".into(),
        expect_video: role == StreamRole::Video,
        expect_audio: role == StreamRole::Audio,
        est_size: duration.zip(t.bandwidth).map(|(d, b)| (d * b as f64 / 8.0) as u64),
    };
    let mut streams = vec![seg(v, StreamRole::Video)];
    if let Some(a) = audio {
        streams.push(seg(a, StreamRole::Audio));
    }
    let est = streams.iter().map(|s| s.est_size).sum();
    let compatible = v
        .codecs
        .as_deref()
        .is_none_or(|c| c.starts_with("avc") || c.starts_with("hev") || c.starts_with("hvc") || c.starts_with("av01"));
    let ext = if compatible { "mp4" } else { "mkv" };
    MediaOption {
        id: format!("dash-{}", v.id),
        kind: OptionKind::Video,
        label: v.height.map_or_else(|| format!("{} kbps", v.bandwidth.unwrap_or(0) / 1000), quality_label),
        width: v.width,
        height: v.height,
        fps: v.fps,
        video_codec: v.codecs.clone(),
        audio_codec: audio.and_then(|a| a.codecs.clone()),
        container: ext.into(),
        est_size: est,
        bitrate_kbps: v.bandwidth.map(|b| b as f64 / 1000.0),
        needs_mux: audio.is_some(),
        plan: DownloadPlan {
            title: title.into(),
            streams,
            output_ext: ext.into(),
            expected_duration: duration,
            mux: MuxPolicy::default(),
        },
    }
}

impl MediaEngine {
    pub fn new(downloader: Arc<Downloader>, tools: Arc<Tools>, ytdlp: Option<Arc<YtDlp>>) -> Self {
        let mut registry = AdapterRegistry::new();
        registry.register(Arc::new(GenericYtDlp));
        Self { downloader, tools, ytdlp, registry }
    }

    /// Dedicated adapters must be registered before the generic fallback is
    /// consulted, so they are inserted ahead of it.
    pub fn register_adapter(&mut self, adapter: Arc<dyn SiteAdapter>) {
        let mut fresh = AdapterRegistry::new();
        fresh.register(adapter);
        // Rebuild: dedicated adapters first, then whatever existed (the fallback last).
        let old = std::mem::take(&mut self.registry);
        self.registry = old.into_prepended(fresh);
    }

    pub fn registry(&self) -> &AdapterRegistry {
        &self.registry
    }

    pub fn job(&self, settings: JobSettings) -> MediaJob {
        MediaJob::new(Arc::clone(&self.downloader), Arc::clone(&self.tools), settings)
    }

    pub fn tools(&self) -> &Arc<Tools> {
        &self.tools
    }

    /// Whether a yt-dlp binary is configured (the generic extractor and YouTube-class sites need it).
    pub fn has_ytdlp(&self) -> bool {
        self.ytdlp.is_some()
    }

    pub async fn inspect(
        &self,
        url: &str,
        opts: &InspectOptions,
        cancel: &CancellationToken,
    ) -> Result<MediaInfo, MediaError> {
        let parsed = Url::parse(url).map_err(|_| MediaError::UnsupportedSource)?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(MediaError::UnsupportedSource);
        }
        let ctx = AdapterContext { ytdlp: self.ytdlp.clone(), cookies: opts.cookies.clone(), cancel: cancel.clone() };

        // A dedicated adapter beats generic detection (its pages are HTML).
        if let Some(adapter) = self.registry.find(&parsed)
            && adapter.id() != "generic-ytdlp"
        {
            return self.registry.inspect(&parsed, &ctx).await?.ok_or(MediaError::UnsupportedSource);
        }

        let mut kind = classify_url(&parsed);
        let dl_opts = DownloadOptions::default();
        let mut probe = None;
        if matches!(kind, SourceKind::Unknown | SourceKind::WebPage) {
            let p = self.downloader.probe(url, &dl_opts).await?;
            kind = classify_response(p.content_type.as_deref(), &[]);
            probe = Some(p);
        }
        match kind {
            SourceKind::Hls => self.inspect_hls(&parsed).await,
            SourceKind::Dash => self.inspect_dash(&parsed).await,
            SourceKind::DirectVideo | SourceKind::DirectAudio => {
                let p = match probe {
                    Some(p) => p,
                    None => self.downloader.probe(url, &dl_opts).await?,
                };
                // Some servers label manifests as video; trust the body when it is text.
                Ok(direct_info(&parsed, kind, &p))
            }
            SourceKind::WebPage | SourceKind::Unknown => {
                self.registry.inspect(&parsed, &ctx).await?.ok_or(MediaError::UnsupportedSource)
            }
        }
    }

    async fn inspect_hls(&self, url: &Url) -> Result<MediaInfo, MediaError> {
        let body = self.downloader.fetch_bytes(url.as_str(), &[], MANIFEST_LIMIT).await?;
        let title = file_stem(url);
        match hls::parse(url, &body)? {
            ParsedHls::Master(vars) => {
                let options = hls::variants_to_options(&vars, |v: &HlsVariant| {
                    let mut streams = vec![PlannedStream {
                        role: if v.audio_url.is_some() { StreamRole::Video } else { StreamRole::Muxed },
                        source: StreamSource::Hls { playlist_url: v.url.to_string() },
                        headers: Vec::new(),
                        ext: "ts".into(),
                        expect_video: true,
                        expect_audio: v.audio_url.is_none(),
                        est_size: None,
                    }];
                    if let Some(a) = &v.audio_url {
                        streams.push(PlannedStream {
                            role: StreamRole::Audio,
                            source: StreamSource::Hls { playlist_url: a.to_string() },
                            headers: Vec::new(),
                            ext: "ts".into(),
                            expect_video: false,
                            expect_audio: true,
                            est_size: None,
                        });
                    }
                    DownloadPlan {
                        title: title.clone(),
                        streams,
                        output_ext: "mp4".into(),
                        expected_duration: None,
                        mux: MuxPolicy::default(),
                    }
                });
                Ok(single(url, "hls", title, options, None))
            }
            ParsedHls::Media(m) => {
                let plan = DownloadPlan {
                    title: title.clone(),
                    streams: vec![PlannedStream {
                        role: StreamRole::Muxed,
                        source: StreamSource::Segments {
                            init: m.init.map(|u| u.to_string()),
                            segments: m.segments.iter().map(Url::to_string).collect(),
                        },
                        headers: Vec::new(),
                        ext: "ts".into(),
                        expect_video: true,
                        expect_audio: false,
                        est_size: None,
                    }],
                    output_ext: "mp4".into(),
                    expected_duration: Some(m.duration),
                    mux: MuxPolicy::default(),
                };
                let opt = MediaOption {
                    id: "hls-media".into(),
                    kind: OptionKind::Video,
                    label: "Original".into(),
                    width: None,
                    height: None,
                    fps: None,
                    video_codec: None,
                    audio_codec: None,
                    container: "mp4".into(),
                    est_size: None,
                    bitrate_kbps: None,
                    needs_mux: false,
                    plan,
                };
                Ok(single(url, "hls", title, vec![opt], Some(m.duration)))
            }
        }
    }

    async fn inspect_dash(&self, url: &Url) -> Result<MediaInfo, MediaError> {
        let body = self.downloader.fetch_bytes(url.as_str(), &[], MANIFEST_LIMIT).await?;
        let xml = String::from_utf8_lossy(&body);
        let manifest = dash::parse(url, &xml)?;
        let title = file_stem(url);
        let best_audio =
            manifest.tracks.iter().filter(|t| t.kind == DashTrackKind::Audio).max_by_key(|t| t.bandwidth.unwrap_or(0));
        let mut videos: Vec<&DashTrack> = manifest.tracks.iter().filter(|t| t.kind == DashTrackKind::Video).collect();
        videos.sort_by_key(|t| std::cmp::Reverse((t.height.unwrap_or(0), t.bandwidth.unwrap_or(0))));
        videos.dedup_by_key(|t| t.height);
        let mut options: Vec<MediaOption> =
            videos.iter().map(|v| dash_option(v, best_audio, manifest.duration, &title)).collect();
        if let Some(a) = best_audio {
            let mut o = dash_option(a, None, manifest.duration, &title);
            o.kind = OptionKind::Audio;
            o.id = format!("dash-audio-{}", a.id);
            o.label = format!("Audio {} kbps", a.bandwidth.unwrap_or(0) / 1000);
            o.container = "m4a".into();
            o.plan.output_ext = "m4a".into();
            o.plan.streams[0].role = StreamRole::Audio;
            o.plan.streams[0].expect_video = false;
            o.plan.streams[0].expect_audio = true;
            options.push(o);
        }
        Ok(single(url, "dash", title, options, manifest.duration))
    }
}

fn file_stem(url: &Url) -> String {
    let last = url.path_segments().and_then(|mut s| s.next_back()).unwrap_or("media");
    last.rsplit_once('.').map_or(last, |(s, _)| s).to_string()
}

fn direct_info(url: &Url, kind: SourceKind, p: &nova_download_core::Probe) -> MediaInfo {
    let name = &p.suggested_filename;
    let (stem, ext) = name.rsplit_once('.').map_or((name.as_str(), "mp4"), |(s, e)| (s, e));
    let audio = kind == SourceKind::DirectAudio;
    let plan = DownloadPlan {
        title: stem.to_string(),
        streams: vec![PlannedStream {
            role: StreamRole::Muxed,
            source: StreamSource::Progressive { url: p.final_url.to_string() },
            headers: Vec::new(),
            ext: ext.to_string(),
            expect_video: !audio,
            expect_audio: audio,
            est_size: p.total,
        }],
        output_ext: ext.to_string(),
        expected_duration: None,
        mux: MuxPolicy::default(),
    };
    let opt = MediaOption {
        id: "direct".into(),
        kind: if audio { OptionKind::Audio } else { OptionKind::Video },
        label: "Original".into(),
        width: None,
        height: None,
        fps: None,
        video_codec: None,
        audio_codec: None,
        container: ext.to_string(),
        est_size: p.total,
        bitrate_kbps: None,
        needs_mux: false,
        plan,
    };
    single(url, "direct", stem.to_string(), vec![opt], None)
}
