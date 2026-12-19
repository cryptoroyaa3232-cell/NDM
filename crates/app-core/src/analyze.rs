//! Decides what a pasted link is: a plain file or online media.

use crate::error::AppError;
use crate::manager::Env;
use crate::torrent;
use nova_download_core::{CancellationToken, DownloadOptions};
use nova_media_engine::detect::{SourceKind, classify_response, classify_url};
use nova_media_engine::{InspectOptions, MediaInfo};
use nova_ytdlp_bridge::CookieFile;
use serde::Serialize;
use std::sync::Arc;

/// A `.torrent` file is a few hundred kilobytes at most; anything bigger is not one.
pub const MAX_TORRENT_FILE: u64 = 8 * 1024 * 1024;

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Analysis {
    Media {
        info: MediaInfo,
    },
    File {
        url: String,
        name: String,
        size: Option<u64>,
        resumable: bool,
    },
    /// A magnet link or a `.torrent` address; `source` is what to pass to `add_torrent`.
    Torrent {
        source: String,
        name: String,
        info_hash: String,
        size: Option<u64>,
        files: Option<usize>,
    },
}

fn cookies_from(env: &Env) -> Result<Option<Arc<CookieFile>>, AppError> {
    let Some(path) = env.settings.read().ok().and_then(|s| s.cookies_file.clone()) else { return Ok(None) };
    let text = std::fs::read_to_string(&path)
        .map_err(|e| AppError::other("cookies_unreadable", format!("cannot read cookies file: {e}")))?;
    Ok(Some(Arc::new(CookieFile::create(&text)?)))
}

/// Sites whose pages are never a plain file: probing them first only wastes a
/// request (and YouTube answers a bare probe with a consent page).
pub fn is_known_media_host(url: &url::Url) -> bool {
    const HOSTS: [&str; 14] = [
        "youtube.com",
        "youtu.be",
        "youtube-nocookie.com",
        "vimeo.com",
        "dailymotion.com",
        "twitter.com",
        "x.com",
        "facebook.com",
        "fb.watch",
        "reddit.com",
        "soundcloud.com",
        "twitch.tv",
        "bilibili.com",
        "aparat.com",
    ];
    let Some(host) = url.host_str() else { return false };
    let host = host.to_ascii_lowercase();
    HOSTS.iter().any(|h| host == *h || host.ends_with(&format!(".{h}")))
}

pub async fn analyze(env: &Env, url: &str, cancel: &CancellationToken) -> Result<Analysis, AppError> {
    let url = url.trim();
    if torrent::is_magnet(url) {
        let meta = torrent::magnet_meta(url)?;
        if !torrent::AVAILABLE {
            return Err(torrent::unavailable());
        }
        return Ok(Analysis::Torrent {
            source: url.to_string(),
            name: meta.name,
            info_hash: meta.info_hash,
            size: None,
            files: None,
        });
    }
    let parsed = url::Url::parse(url).map_err(|_| AppError::other("invalid_url", "invalid URL"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(AppError::other("invalid_url", "only http and https links are supported"));
    }
    if parsed.path().to_ascii_lowercase().ends_with(".torrent") {
        if !torrent::AVAILABLE {
            return Err(torrent::unavailable());
        }
        let bytes = env.downloader.fetch_bytes(url, &[], MAX_TORRENT_FILE).await?;
        let meta = torrent::file_meta(&bytes)?;
        return Ok(Analysis::Torrent {
            source: url.to_string(),
            name: meta.name,
            info_hash: meta.info_hash,
            size: meta.total,
            files: meta.files,
        });
    }
    let engine = {
        let guard = env.engine.read().map_err(|_| AppError::other("internal", "engine lock poisoned"))?;
        Arc::clone(&guard)
    };
    let inspect_opts = InspectOptions { cookies: cookies_from(env)?, playlist: true };

    // Social sites refuse plain probing; their dedicated adapters handle them.
    if engine.registry().find(&parsed).is_some_and(|a| a.id() != "generic-ytdlp") {
        return Ok(Analysis::Media { info: engine.inspect(url, &inspect_opts, cancel).await? });
    }

    if is_known_media_host(&parsed) {
        return Ok(Analysis::Media { info: engine.inspect(url, &inspect_opts, cancel).await? });
    }

    let probe = match env.downloader.probe(url, &DownloadOptions::default()).await {
        Ok(p) => p,
        Err(nova_download_core::DownloadError::HttpStatus { status: 401 }) => return Err(AppError::auth_required()),
        // The page may still be something yt-dlp understands.
        Err(_) => return Ok(Analysis::Media { info: engine.inspect(url, &inspect_opts, cancel).await? }),
    };
    let kind = match classify_url(&parsed) {
        SourceKind::Unknown => classify_response(probe.content_type.as_deref(), &[]),
        k => k,
    };
    let as_file = |probe: nova_download_core::Probe| Analysis::File {
        url: probe.final_url.to_string(),
        name: probe.suggested_filename,
        size: probe.total,
        resumable: probe.accepts_ranges,
    };
    match kind {
        SourceKind::Hls | SourceKind::Dash | SourceKind::WebPage => {
            Ok(Analysis::Media { info: engine.inspect(url, &inspect_opts, cancel).await? })
        }
        // A direct video or audio file is also just a file. With FFmpeg available it goes through the media
        // engine (checked after download); when the tools are missing or the engine cannot read it, it is
        // still downloaded as a plain file instead of failing.
        SourceKind::DirectVideo | SourceKind::DirectAudio => {
            if engine.tools().check(cancel).await.is_err() {
                return Ok(as_file(probe));
            }
            match engine.inspect(url, &inspect_opts, cancel).await {
                Ok(info) => Ok(Analysis::Media { info }),
                Err(_) if !cancel.is_cancelled() => Ok(as_file(probe)),
                Err(e) => Err(e.into()),
            }
        }
        SourceKind::Unknown => Ok(as_file(probe)),
    }
}

#[cfg(test)]
mod tests {
    use super::is_known_media_host;

    fn host(u: &str) -> bool {
        is_known_media_host(&url::Url::parse(u).unwrap())
    }

    #[test]
    fn recognises_video_sites_and_their_subdomains() {
        assert!(host("https://www.youtube.com/watch?v=abc"));
        assert!(host("https://m.youtube.com/watch?v=abc"));
        assert!(host("https://music.youtube.com/watch?v=abc"));
        assert!(host("https://youtu.be/abc"));
        assert!(host("https://x.com/user/status/1"));
        assert!(host("https://www.aparat.com/v/abc"));
    }

    #[test]
    fn does_not_treat_lookalikes_or_plain_hosts_as_media_sites() {
        assert!(!host("https://notyoutube.com/a.zip"));
        assert!(!host("https://youtube.com.evil.example/a.zip"));
        assert!(!host("https://example.com/setup.exe"));
        assert!(!host("https://box.com/file"));
    }
}
