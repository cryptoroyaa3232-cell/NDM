//! Multi-network downloads: one file over several routes. Each route here is a small SOCKS5 gateway (what the phone
//! runs for each network) that counts the bytes it carried and can be "unplugged".
mod common;

use common::{OriginBuilder, pattern};
use nova_download_core::{
    CancellationToken, DownloadOptions, Downloader, DownloaderConfig, MultipathOptions, Route, RouteTable, SessionStats,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

struct Gateway {
    port: u16,
    carried: Arc<AtomicU64>,
    down: CancellationToken,
}

impl Gateway {
    async fn start(delay_ms: u64) -> Self {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let carried = Arc::new(AtomicU64::new(0));
        let down = CancellationToken::new();
        let (c, d) = (Arc::clone(&carried), down.clone());
        tokio::spawn(async move {
            loop {
                let conn = tokio::select! { _ = d.cancelled() => return, a = l.accept() => a };
                let Ok((s, _)) = conn else { return };
                let (c, d) = (Arc::clone(&c), d.clone());
                tokio::spawn(async move {
                    tokio::select! { _ = d.cancelled() => {}, _ = relay(s, c, delay_ms) => {} }
                });
            }
        });
        Gateway { port, carried, down }
    }
    fn route(&self, id: &str) -> Route {
        Route {
            id: id.into(),
            proxy: Some(format!("socks5h://nova:secret@127.0.0.1:{}", self.port)),
            priority: 2,
            max_connections: 16,
            budget: None,
            fixed: false,
        }
    }
    fn carried(&self) -> u64 {
        self.carried.load(Ordering::SeqCst)
    }
}

async fn relay(mut c: TcpStream, carried: Arc<AtomicU64>, delay_ms: u64) -> std::io::Result<()> {
    let mut b = [0u8; 2];
    c.read_exact(&mut b).await?;
    let mut methods = vec![0; b[1] as usize];
    c.read_exact(&mut methods).await?;
    c.write_all(&[5, 2]).await?; // user name / password only
    c.read_exact(&mut b).await?;
    let mut user = vec![0; b[1] as usize];
    c.read_exact(&mut user).await?;
    let n = c.read_u8().await?;
    let mut pass = vec![0; n as usize];
    c.read_exact(&mut pass).await?;
    let ok = user == b"nova" && pass == b"secret";
    c.write_all(&[1, u8::from(!ok)]).await?;
    if !ok {
        return Ok(());
    }
    let mut h = [0u8; 4];
    c.read_exact(&mut h).await?;
    let host = match h[3] {
        1 => {
            let mut a = [0u8; 4];
            c.read_exact(&mut a).await?;
            std::net::Ipv4Addr::from(a).to_string()
        }
        _ => {
            let n = c.read_u8().await?;
            let mut a = vec![0; n as usize];
            c.read_exact(&mut a).await?;
            String::from_utf8_lossy(&a).into_owned()
        }
    };
    let port = c.read_u16().await?;
    let s = TcpStream::connect((host.as_str(), port)).await?;
    c.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0]).await?;
    let (mut cr, mut cw) = c.into_split();
    let (mut sr, mut sw) = s.into_split();
    tokio::spawn(async move { tokio::io::copy(&mut cr, &mut sw).await });
    let mut buf = vec![0; 16 * 1024];
    loop {
        let n = sr.read(&mut buf).await?;
        if n == 0 {
            return Ok(());
        }
        if delay_ms > 0 {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        }
        cw.write_all(&buf[..n]).await?;
        carried.fetch_add(n as u64, Ordering::SeqCst);
    }
}

fn dl() -> Downloader {
    nova_download_core::init_tls();
    Downloader::new(DownloaderConfig { allow_private_hosts: true, ..Default::default() }).unwrap()
}

fn opts(table: &Arc<RouteTable>, stats: &Arc<SessionStats>) -> DownloadOptions {
    DownloadOptions {
        connections: 8,
        chunk_size: 64 * 1024,
        retry_base_delay: Duration::from_millis(20),
        multipath: Some(MultipathOptions {
            table: Arc::clone(table),
            stats: Arc::clone(stats),
            no_route_timeout: Duration::from_millis(1500),
        }),
        ..Default::default()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn one_file_arrives_over_two_routes_byte_exact_and_each_is_counted() {
    let body = pattern(3_000_000, 3);
    let origin = OriginBuilder::new(body.clone()).start();
    let (a, b) = (Gateway::start(2).await, Gateway::start(2).await);
    let table = Arc::new(RouteTable::default());
    table.set(vec![a.route("wifi"), b.route("mobile")]);
    let stats = Arc::new(SessionStats::default());
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.bin");

    dl().download(&origin.url("/f.bin"), &dest, &opts(&table, &stats), &CancellationToken::new()).await.unwrap();

    assert_eq!(std::fs::read(&dest).unwrap(), body);
    assert!(a.carried() > 500_000 && b.carried() > 500_000, "{} {}", a.carried(), b.carried());
    let s = stats.snapshot();
    let counted: u64 = s.routes.iter().map(|r| r.bytes).sum();
    assert!((3_000_000..3_600_000).contains(&counted), "{counted}");
    assert!(s.routes.iter().all(|r| r.bytes > 500_000), "{:?}", s.routes);
    assert_eq!(s.sha256.as_deref(), Some(nova_integrity::sha256_file(&dest).unwrap().as_str()));
    assert!(s.cells.iter().all(|c| c.percent == 100));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_faster_route_carries_more() {
    let body = pattern(4_000_000, 4);
    let origin = OriginBuilder::new(body.clone()).start();
    let (fast, slow) = (Gateway::start(1).await, Gateway::start(25).await);
    let table = Arc::new(RouteTable::default());
    table.set(vec![fast.route("wifi"), slow.route("mobile")]);
    let stats = Arc::new(SessionStats::default());
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.bin");
    dl().download(&origin.url("/f.bin"), &dest, &opts(&table, &stats), &CancellationToken::new()).await.unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), body);
    assert!(fast.carried() > slow.carried() * 2, "{} {}", fast.carried(), slow.carried());
}

#[tokio::test(flavor = "multi_thread")]
async fn losing_a_route_moves_its_pieces_to_the_other_one() {
    let body = pattern(3_000_000, 5);
    let origin = OriginBuilder::new(body.clone()).start();
    let (a, b) = (Gateway::start(5).await, Gateway::start(5).await);
    let table = Arc::new(RouteTable::default());
    table.set(vec![a.route("wifi"), b.route("mobile")]);
    let stats = Arc::new(SessionStats::default());
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.bin");
    let (carried, kill, t2, keep) = (Arc::clone(&a.carried), a.down.clone(), Arc::clone(&table), b.route("mobile"));
    tokio::spawn(async move {
        while carried.load(Ordering::SeqCst) < 300_000 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        kill.cancel(); // the sockets die first, the system tells the app a moment later
        tokio::time::sleep(Duration::from_millis(100)).await;
        t2.set(vec![keep]);
    });
    dl().download(&origin.url("/f.bin"), &dest, &opts(&table, &stats), &CancellationToken::new()).await.unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), body);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_route_that_comes_back_is_used_again_and_no_route_at_all_keeps_the_part() {
    let body = pattern(2_000_000, 6);
    let origin = OriginBuilder::new(body.clone()).start();
    let a = Gateway::start(5).await;
    let table = Arc::new(RouteTable::default());
    table.set(vec![a.route("wifi")]);
    let stats = Arc::new(SessionStats::default());
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.bin");
    let (carried, t2) = (Arc::clone(&a.carried), Arc::clone(&table));
    tokio::spawn(async move {
        while carried.load(Ordering::SeqCst) < 500_000 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        t2.set(vec![]); // everything is gone (or the VPN dropped): wait, never go around
    });
    let d = dl();
    let err = d.download(&origin.url("/f.bin"), &dest, &opts(&table, &stats), &CancellationToken::new()).await;
    assert!(err.is_err());
    assert!(dir.path().join("f.bin.nova-part").exists() && !dest.exists());

    // "The app is restarted", the network is back: only what is missing is fetched, and saved pieces are checked.
    let b = Gateway::start(0).await;
    table.set(vec![b.route("mobile")]);
    let out = d.download(&origin.url("/f.bin"), &dest, &opts(&table, &stats), &CancellationToken::new()).await.unwrap();
    assert!(out.resumed);
    assert_eq!(std::fs::read(&dest).unwrap(), body);
    assert!(b.carried() < 1_900_000, "{}", b.carried());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_saved_piece_is_downloaded_again() {
    let body = pattern(12_000_000, 7);
    let origin = OriginBuilder::new(body.clone()).start();
    let a = Gateway::start(1).await;
    let table = Arc::new(RouteTable::default());
    table.set(vec![a.route("wifi")]);
    let stats = Arc::new(SessionStats::default());
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.bin");
    let cancel = CancellationToken::new();
    let (carried, c2) = (Arc::clone(&a.carried), cancel.clone());
    tokio::spawn(async move {
        while carried.load(Ordering::SeqCst) < 10_000_000 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        c2.cancel();
    });
    let d = dl();
    let mut o = opts(&table, &stats);
    o.connections = 2;
    o.chunk_size = 1024 * 1024;
    assert!(d.download(&origin.url("/f.bin"), &dest, &o, &cancel).await.is_err());
    // Power cut, bad sector: the first piece on disk is not what was received.
    let part = dir.path().join("f.bin.nova-part");
    let mut data = std::fs::read(&part).unwrap();
    data[1000..1100].fill(0xAA);
    std::fs::write(&part, data).unwrap();
    d.download(&origin.url("/f.bin"), &dest, &o, &CancellationToken::new()).await.unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), body);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_data_limit_stops_a_route_and_the_other_finishes() {
    let body = pattern(3_000_000, 8);
    let origin = OriginBuilder::new(body.clone()).start();
    let (a, b) = (Gateway::start(2).await, Gateway::start(2).await);
    let table = Arc::new(RouteTable::default());
    let mut capped = b.route("mobile");
    capped.budget = Some(400_000);
    table.set(vec![a.route("wifi"), capped]);
    let stats = Arc::new(SessionStats::default());
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.bin");
    dl().download(&origin.url("/f.bin"), &dest, &opts(&table, &stats), &CancellationToken::new()).await.unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), body);
    assert!(table.used("mobile") < 650_000, "{}", table.used("mobile"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_route_that_cannot_reach_the_server_is_left_out() {
    let body = pattern(1_000_000, 9);
    let origin = OriginBuilder::new(body.clone()).start();
    let good = Gateway::start(0).await;
    let dead = Gateway::start(0).await;
    dead.down.cancel();
    let table = Arc::new(RouteTable::default());
    table.set(vec![dead.route("usb"), good.route("wifi")]);
    let stats = Arc::new(SessionStats::default());
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f.bin");
    dl().download(&origin.url("/f.bin"), &dest, &opts(&table, &stats), &CancellationToken::new()).await.unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), body);
    assert_eq!(stats.snapshot().routes.iter().find(|r| r.id == "usb").unwrap().bytes, 0);
}
