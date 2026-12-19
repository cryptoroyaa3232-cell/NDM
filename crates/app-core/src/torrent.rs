//! BitTorrent downloads: magnet links and `.torrent` files.
//!
//! The protocol work is done by `librqbit` (behind the `torrent` Cargo feature, on in the desktop app). Without the
//! feature everything here still compiles and answers "not available in this build", so the queue, the UI
//! and the saved task list never have to care which build they run in.
//!
//! Nova downloads a torrent and then stops sharing it: the files stay, the session forgets the torrent.

use crate::error::AppError;
use serde::Serialize;
use std::path::Path;

/// Whether this build can talk BitTorrent.
pub const AVAILABLE: bool = cfg!(feature = "torrent");

/// What is known about a torrent before it starts.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct TorrentMeta {
    /// Lower-case hex SHA-1 info hash (40 characters).
    pub info_hash: String,
    /// Display name (`dn` of a magnet link, `name` of a `.torrent`); the hash prefix when unknown.
    pub name: String,
    /// Total size, known for `.torrent` files only (a magnet link has to fetch its metadata from peers first).
    pub total: Option<u64>,
    pub files: Option<usize>,
}

pub fn unavailable() -> AppError {
    AppError {
        code: "torrent_unavailable".into(),
        message: "Torrents are not supported in this version of Nova".into(),
        message_fa: "این نسخهٔ Nova از تورنت پشتیبانی نمی‌کند".into(),
    }
}

fn bad_magnet() -> AppError {
    AppError {
        code: "invalid_magnet".into(),
        message: "This is not a valid magnet link (it needs xt=urn:btih:…)".into(),
        message_fa: "این پیوند مگنت معتبر نیست (باید xt=urn:btih:… داشته باشد)".into(),
    }
}

pub fn is_magnet(s: &str) -> bool {
    s.trim_start().get(..8).is_some_and(|p| p.eq_ignore_ascii_case("magnet:?"))
}

fn base32_to_hex(s: &str) -> Option<String> {
    let mut bits: u64 = 0;
    let mut nbits = 0;
    let mut out = Vec::with_capacity(20);
    for c in s.bytes() {
        let v = match c.to_ascii_uppercase() {
            b @ b'A'..=b'Z' => b - b'A',
            b @ b'2'..=b'7' => b - b'2' + 26,
            _ => return None,
        };
        bits = (bits << 5) | u64::from(v);
        nbits += 5;
        if nbits >= 8 {
            nbits -= 8;
            out.push(((bits >> nbits) & 0xff) as u8);
        }
    }
    (out.len() == 20).then(|| out.iter().map(|b| format!("{b:02x}")).collect())
}

/// Validates a magnet link and reads its info hash and display name.
pub fn magnet_meta(magnet: &str) -> Result<TorrentMeta, AppError> {
    let magnet = magnet.trim();
    if !is_magnet(magnet) {
        return Err(bad_magnet());
    }
    let url = url::Url::parse(magnet).map_err(|_| bad_magnet())?;
    let mut hash = None;
    let mut name = None;
    for (k, v) in url.query_pairs() {
        match k.as_ref() {
            "xt" if hash.is_none() => {
                if let Some(h) = v.strip_prefix("urn:btih:") {
                    hash = match h.len() {
                        40 if h.bytes().all(|b| b.is_ascii_hexdigit()) => Some(h.to_ascii_lowercase()),
                        32 => base32_to_hex(h),
                        _ => None,
                    };
                }
            }
            "dn" if name.is_none() => name = Some(v.trim().to_string()).filter(|n| !n.is_empty()),
            _ => {}
        }
    }
    let info_hash = hash.ok_or_else(bad_magnet)?;
    let name = name.unwrap_or_else(|| format!("torrent-{}", &info_hash[..12]));
    Ok(TorrentMeta { info_hash, name, total: None, files: None })
}

/// Reads a `.torrent` file's name, size and info hash.
#[cfg(feature = "torrent")]
pub fn file_meta(bytes: &[u8]) -> Result<TorrentMeta, AppError> {
    let t = librqbit_core::torrent_metainfo::torrent_from_bytes(bytes).map_err(|_| AppError {
        code: "invalid_torrent".into(),
        message: "This is not a valid .torrent file".into(),
        message_fa: "این فایل .torrent معتبر نیست".into(),
    })?;
    let info = &t.info.data;
    let (total, files) = match (&info.files, info.length) {
        (Some(list), _) => (list.iter().map(|f| f.length).sum::<u64>(), list.len()),
        (None, Some(len)) => (len, 1),
        (None, None) => (0, 0),
    };
    let hash = t.info_hash.as_string();
    let name = info
        .name
        .as_ref()
        .map(|n| String::from_utf8_lossy(n.as_ref()).trim().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| format!("torrent-{}", &hash[..12]));
    Ok(TorrentMeta { info_hash: hash, name, total: Some(total), files: Some(files) })
}

#[cfg(not(feature = "torrent"))]
pub fn file_meta(_bytes: &[u8]) -> Result<TorrentMeta, AppError> {
    Err(unavailable())
}

/// Where a torrent comes from.
#[derive(Debug, Clone, Copy)]
pub enum Source<'a> {
    Magnet(&'a str),
    /// A saved copy of the `.torrent` file.
    File(&'a Path),
}

/// What a running torrent reports.
#[derive(Debug, Clone, Default)]
pub struct Progress {
    pub downloaded: u64,
    /// `None` while a magnet link still looks for its metadata.
    pub total: Option<u64>,
    /// Bytes per second.
    pub speed: u64,
    pub name: Option<String>,
    pub peers: Option<u32>,
}

#[cfg(feature = "torrent")]
mod engine {
    use super::{Progress, Source};
    use crate::error::AppError;
    use librqbit::api::TorrentIdOrHash;
    use librqbit::limits::LimitsConfig;
    use librqbit::{
        AddTorrent, AddTorrentOptions, DhtSessionConfig, ListenerOptions, Session, SessionOptions, TorrentStatsState,
    };
    use nova_media_engine::MediaError;
    use std::net::{Ipv4Addr, SocketAddr};
    use std::num::NonZeroU32;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::sync::OnceCell;
    use tokio_util::sync::CancellationToken;

    /// One BitTorrent session for the whole app, started the first time a torrent is added (so users who never use
    /// torrents never open a listening port).
    #[derive(Clone)]
    pub struct TorrentEngine {
        root: PathBuf,
        session: Arc<OnceCell<Arc<Session>>>,
        /// Peers to connect to right away. Empty in the app; tests use it to download from a seed on this machine
        /// (and then the internet-facing DHT and local-network discovery are off).
        local_peers: Vec<SocketAddr>,
    }

    fn failed(e: impl std::fmt::Display) -> AppError {
        AppError::other("torrent_failed", e.to_string())
    }

    impl TorrentEngine {
        pub fn new(root: PathBuf) -> Self {
            Self { root, session: Arc::new(OnceCell::new()), local_peers: Vec::new() }
        }

        /// Test hook: only ever talk to `peers`.
        #[doc(hidden)]
        pub fn with_local_peers(mut self, peers: Vec<SocketAddr>) -> Self {
            self.local_peers = peers;
            self
        }

        async fn session(&self) -> Result<Arc<Session>, AppError> {
            // librqbit builds an HTTP client (for trackers) while starting; it needs the TLS provider installed.
            nova_download_core::init_tls();
            let root = self.root.clone();
            let isolated = !self.local_peers.is_empty();
            self.session
                .get_or_try_init(|| async move {
                    std::fs::create_dir_all(&root)?;
                    let options = |ipv4_only: bool| SessionOptions {
                        dht: (!isolated).then(|| DhtSessionConfig { persistence: None, ..Default::default() }),
                        disable_local_service_discovery: isolated,
                        persistence: None,
                        ipv4_only,
                        listen: Some(if ipv4_only {
                            ListenerOptions {
                                listen_addr: (Ipv4Addr::UNSPECIFIED, 0).into(),
                                ipv4_only,
                                ..Default::default()
                            }
                        } else {
                            ListenerOptions::default()
                        }),
                        ..Default::default()
                    };
                    // Dual-stack first; a machine without IPv6 cannot bind `[::]`, so fall back to IPv4 only.
                    match Session::new_with_opts(root.clone(), options(false)).await {
                        Ok(s) => Ok(s),
                        Err(_) => Session::new_with_opts(root, options(true)).await.map_err(failed),
                    }
                })
                .await
                .cloned()
        }

        /// Downloads into the folder `dest` until the torrent is complete, `token` is cancelled or it fails. The
        /// torrent is forgotten afterwards (the files stay), so a paused or finished torrent does not keep sharing.
        pub async fn run(
            &self,
            source: Source<'_>,
            dest: &Path,
            speed_limit_bps: u64,
            token: &CancellationToken,
            report: &(dyn Fn(Progress) + Send + Sync),
        ) -> Result<(), AppError> {
            let session = self.session().await?;
            let add = match source {
                Source::Magnet(m) => AddTorrent::from_url(m.to_string()),
                Source::File(p) => AddTorrent::from_bytes(std::fs::read(p)?),
            };
            std::fs::create_dir_all(dest)?;
            let opts = AddTorrentOptions {
                output_folder: Some(dest.to_string_lossy().into_owned()),
                // The folder is Nova's own; resuming over the pieces already on disk needs this.
                overwrite: true,
                initial_peers: (!self.local_peers.is_empty()).then(|| self.local_peers.clone()),
                ratelimits: LimitsConfig {
                    download_bps: NonZeroU32::new(u32::try_from(speed_limit_bps).unwrap_or(u32::MAX)),
                    upload_bps: None,
                },
                ..Default::default()
            };
            let handle = tokio::select! {
                () = token.cancelled() => return Err(MediaError::Cancelled.into()),
                r = session.add_torrent(add, Some(opts)) => r.map_err(failed)?.into_handle()
                    .ok_or_else(|| failed("the torrent could not be started"))?,
            };
            let id = handle.id();
            let result = loop {
                let st = handle.stats();
                let live = st.live.as_ref();
                report(Progress {
                    downloaded: st.progress_bytes,
                    total: (st.total_bytes > 0).then_some(st.total_bytes),
                    speed: live.map_or(0, |l| l.download_speed.as_bytes()),
                    name: handle.name(),
                    peers: live.map(|l| l.snapshot.peer_stats.live),
                });
                if let Some(e) = &st.error {
                    break Err(failed(e));
                }
                if st.finished {
                    break Ok(());
                }
                if matches!(st.state, TorrentStatsState::Error) {
                    break Err(failed("the torrent stopped with an error"));
                }
                tokio::select! {
                    () = token.cancelled() => break Err(MediaError::Cancelled.into()),
                    () = tokio::time::sleep(Duration::from_millis(500)) => {}
                }
            };
            let _ = session.delete(TorrentIdOrHash::Id(id), false).await;
            result
        }
    }
}

#[cfg(not(feature = "torrent"))]
mod engine {
    use super::{Progress, Source};
    use crate::error::AppError;
    use std::path::{Path, PathBuf};
    use tokio_util::sync::CancellationToken;

    #[derive(Clone)]
    pub struct TorrentEngine;

    impl TorrentEngine {
        pub fn new(_root: PathBuf) -> Self {
            Self
        }

        #[doc(hidden)]
        pub fn with_local_peers(self, _peers: Vec<std::net::SocketAddr>) -> Self {
            self
        }

        pub async fn run(
            &self,
            _source: Source<'_>,
            _dest: &Path,
            _speed_limit_bps: u64,
            _token: &CancellationToken,
            _report: &(dyn Fn(Progress) + Send + Sync),
        ) -> Result<(), AppError> {
            Err(super::unavailable())
        }
    }
}

pub use engine::TorrentEngine;

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "cab507494d02ebb1178b38f2e9d7be299c86b862";

    #[test]
    fn magnet_links_are_validated_and_named() {
        assert!(is_magnet("magnet:?xt=urn:btih:abc"));
        assert!(is_magnet("  MAGNET:?xt=urn:btih:abc"));
        assert!(!is_magnet("https://example.com/a.torrent"));
        assert!(!is_magnet("magnet"));

        let m = magnet_meta(&format!("magnet:?xt=urn:btih:{HASH}&dn=Ubuntu+24.04&tr=udp%3A%2F%2Ftracker.example%3A80"))
            .unwrap();
        assert_eq!((m.info_hash.as_str(), m.name.as_str()), (HASH, "Ubuntu 24.04"));
        assert_eq!(m.total, None);

        let upper = magnet_meta(&format!("magnet:?xt=urn:btih:{}", HASH.to_uppercase())).unwrap();
        assert_eq!(upper.info_hash, HASH);
        assert_eq!(upper.name, format!("torrent-{}", &HASH[..12]));
    }

    #[test]
    fn base32_info_hashes_are_converted() {
        // 20 zero bytes in base32 are 32 'A's; the hash of "all ones" is 32 '7's.
        assert_eq!(magnet_meta(&format!("magnet:?xt=urn:btih:{}", "A".repeat(32))).unwrap().info_hash, "0".repeat(40));
        assert_eq!(magnet_meta(&format!("magnet:?xt=urn:btih:{}", "7".repeat(32))).unwrap().info_hash, "ff".repeat(20));
    }

    #[test]
    fn broken_magnets_are_rejected_with_a_stable_code() {
        for bad in [
            "magnet:?dn=NoHash",
            "magnet:?xt=urn:btih:zzzz",
            "magnet:?xt=urn:sha1:cab507494d02ebb1178b38f2e9d7be299c86b862",
            "magnet:?xt=urn:btih:cab507494d02ebb1178b38f2e9d7be299c86b86",
            "magnet:?xt=urn:btih:ggggggggggggggggggggggggggggggggggggggg1",
            "https://example.com",
            "",
        ] {
            assert_eq!(magnet_meta(bad).unwrap_err().code, "invalid_magnet", "{bad}");
        }
    }
}
