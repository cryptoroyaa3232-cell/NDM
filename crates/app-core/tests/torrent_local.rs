//! Real BitTorrent transfer on this machine: one session seeds a file, Nova's engine downloads it.
//! Needs the `torrent` feature (`cargo test -p nova-app-core --features torrent`).
#![cfg(feature = "torrent")]

use librqbit::spawn_utils::BlockingSpawner;
use librqbit::{
    AddTorrent, AddTorrentOptions, CreateTorrentOptions, ListenerOptions, Session, SessionOptions, create_torrent,
};
use nova_app_core::torrent::{Progress, Source, TorrentEngine, file_meta, magnet_meta};
use std::path::Path;
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

struct Seed {
    _session: Arc<Session>,
    port: u16,
    torrent_bytes: Vec<u8>,
    magnet: String,
    content: Vec<u8>,
}

/// A seeder holding `data/payload.bin` (3 MiB of non-trivial bytes).
async fn seed(dir: &Path) -> Seed {
    nova_download_core::init_tls();
    let data = dir.join("data");
    std::fs::create_dir_all(&data).unwrap();
    let content: Vec<u8> = (0..3 * 1024 * 1024u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    let file = data.join("payload.bin");
    std::fs::write(&file, &content).unwrap();

    let created = create_torrent(
        &file,
        CreateTorrentOptions { name: Some("payload.bin"), piece_length: Some(64 * 1024), ..Default::default() },
        &BlockingSpawner::new(2),
    )
    .await
    .unwrap();
    let torrent_bytes = created.as_bytes().unwrap().to_vec();
    let magnet = created.as_magnet().to_string();

    let session = Session::new_with_opts(
        dir.join("seed-session"),
        SessionOptions {
            dht: None,
            disable_local_service_discovery: true,
            persistence: None,
            ipv4_only: true,
            listen: Some(ListenerOptions {
                listen_addr: ([127, 0, 0, 1], 0).into(),
                ipv4_only: true,
                ..Default::default()
            }),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    session
        .add_torrent(
            AddTorrent::from_bytes(torrent_bytes.clone()),
            Some(AddTorrentOptions {
                output_folder: Some(data.to_string_lossy().into_owned()),
                overwrite: true,
                ..Default::default()
            }),
        )
        .await
        .unwrap();
    let port = session.listen_addr().expect("the seed listens").port();
    Seed { _session: session, port, torrent_bytes, magnet, content }
}

fn engine(dir: &Path, seed: &Seed) -> TorrentEngine {
    let peer = std::net::SocketAddr::from(([127, 0, 0, 1], seed.port));
    TorrentEngine::new(dir.join("leech-session")).with_local_peers(vec![peer])
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn downloads_from_a_torrent_file_and_reports_progress() {
    let dir = tempfile::tempdir().unwrap();
    let seed = seed(dir.path()).await;
    let meta = file_meta(&seed.torrent_bytes).unwrap();
    assert_eq!((meta.name.as_str(), meta.total, meta.files), ("payload.bin", Some(3 * 1024 * 1024), Some(1)));

    let saved = dir.path().join("saved.torrent");
    std::fs::write(&saved, &seed.torrent_bytes).unwrap();
    let dest = dir.path().join("out").join("payload.bin");
    let seen = Arc::new(Mutex::new(Vec::<Progress>::new()));
    let sink = Arc::clone(&seen);
    let report = move |p: Progress| sink.lock().unwrap().push(p);

    let result = tokio::time::timeout(
        std::time::Duration::from_secs(90),
        engine(dir.path(), &seed).run(Source::File(&saved), &dest, 0, &CancellationToken::new(), &report),
    )
    .await
    .expect("finished within the time limit");
    result.unwrap();

    assert_eq!(std::fs::read(dest.join("payload.bin")).unwrap(), seed.content, "bytes are identical");
    let seen = seen.lock().unwrap();
    assert!(!seen.is_empty());
    let last = seen.last().unwrap();
    assert_eq!((last.downloaded, last.total), (3 * 1024 * 1024, Some(3 * 1024 * 1024)));
    assert_eq!(last.name.as_deref(), Some("payload.bin"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn downloads_from_a_magnet_link_fetching_metadata_from_the_peer() {
    let dir = tempfile::tempdir().unwrap();
    let seed = seed(dir.path()).await;
    assert_eq!(magnet_meta(&seed.magnet).unwrap().info_hash, file_meta(&seed.torrent_bytes).unwrap().info_hash);

    let dest = dir.path().join("out-magnet");
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(90),
        engine(dir.path(), &seed).run(Source::Magnet(&seed.magnet), &dest, 0, &CancellationToken::new(), &|_| {}),
    )
    .await
    .expect("finished within the time limit");
    result.unwrap();
    assert_eq!(std::fs::read(dest.join("payload.bin")).unwrap(), seed.content);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_stops_the_download_with_the_cancelled_code() {
    let dir = tempfile::tempdir().unwrap();
    let seed = seed(dir.path()).await;
    let token = CancellationToken::new();
    let stopper = token.clone();
    // A peer that accepts connections and never says a word: the magnet cannot resolve, so the run is still
    // going when it is cancelled.
    let silent = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let dead = silent.local_addr().unwrap();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((sock, _)) = silent.accept().await {
            held.push(sock);
        }
    });
    let engine = TorrentEngine::new(dir.path().join("s")).with_local_peers(vec![dead]);
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(700)).await;
        stopper.cancel();
    });
    let dest = dir.path().join("never");
    let err = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        engine.run(Source::Magnet(&seed.magnet), &dest, 0, &token, &|_| {}),
    )
    .await
    .expect("cancel is honoured promptly")
    .unwrap_err();
    assert_eq!(err.code, "cancelled");
}
