//! The ranged transfer when several routes are in use. Pieces are taken from one shared queue, so no byte range is
//! ever handed to two routes, and a faster route simply comes back for more. Connections are shared out by measured
//! speed and the user's priority; a route that fails hands its unfinished piece back.

use super::{ByteRange, ChunkCtx, Meter, Probe, Slot, steal};
use crate::error::DownloadError;
use crate::routes::{MultipathOptions, Route, allocate};
use reqwest::Client;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

/// Fetched through every route before it is used: proves it reaches the server and sees the same file.
const SAMPLE: u64 = 64 * 1024;

struct Lane {
    route: Route,
    client: Client,
    index: usize,
    cancel: CancellationToken,
    checked: bool,
    checking: bool,
    dead: bool,
    gone: bool,
    running: usize,
    failures: u32,
    retry_at: Instant,
    /// Bytes per second per connection.
    per_conn: f64,
    seen_bytes: u64,
}

enum Done {
    Checked(usize, Result<(Vec<u8>, Duration, Duration), DownloadError>),
    Piece(usize, Arc<Slot>, u64, Result<(), DownloadError>),
}

pub(super) struct Job<'a> {
    pub probe: &'a Probe,
    /// Everything a connection needs except the client and the route.
    pub ctx: ChunkCtx,
    pub total: u64,
    pub missing: Vec<ByteRange>,
    pub headers: &'a [(String, String)],
    pub connections: usize,
    pub chunk_size: u64,
    pub dynamic: bool,
    pub max_retries: u32,
    pub base_delay: Duration,
}

fn fatal(e: &DownloadError) -> bool {
    matches!(e, DownloadError::Io(_) | DownloadError::WriterClosed | DownloadError::Integrity(_))
}

impl super::Downloader {
    pub(super) async fn run_routes(&self, job: Job<'_>, mp: &MultipathOptions) -> Result<(), DownloadError> {
        let stop = job.ctx.stop.clone();
        let mut queue: VecDeque<ByteRange> = job.missing.iter().copied().collect();
        let registry: Arc<Mutex<Vec<Arc<Slot>>>> = Arc::default();
        let mut lanes: Vec<Lane> = Vec::new();
        let mut set: JoinSet<Done> = JoinSet::new();
        let mut reference: Option<Vec<u8>> = None;
        let mut pieces_running = 0usize;
        let mut last_progress = Instant::now();
        let mut last_tick = Instant::now();
        let mut last_error: Option<DownloadError> = None;
        let mut tick = tokio::time::interval(Duration::from_millis(100));

        let result = loop {
            if stop.is_cancelled() {
                break Err(DownloadError::Cancelled);
            }
            // 1. Follow the table: routes that left stop at once, new ones are checked first.
            let plan = mp.table.routes();
            for lane in lanes.iter_mut().filter(|l| !l.gone) {
                match plan.iter().find(|r| r.id == lane.route.id && r.proxy == lane.route.proxy) {
                    Some(r) => lane.route = r.clone(),
                    None => {
                        lane.gone = true;
                        lane.cancel.cancel();
                        mp.stats.update(lane.index, |s| s.state = "gone");
                    }
                }
            }
            for route in &plan {
                if lanes.iter().any(|l| !l.gone && l.route.id == route.id) {
                    continue;
                }
                let index = mp.stats.index(&route.id);
                match self.route_client(route) {
                    Ok(client) => lanes.push(Lane {
                        route: route.clone(),
                        client,
                        index,
                        cancel: stop.child_token(),
                        checked: false,
                        checking: false,
                        dead: false,
                        gone: false,
                        running: 0,
                        failures: 0,
                        retry_at: Instant::now(),
                        per_conn: 0.0,
                        seen_bytes: mp.stats.bytes(index),
                    }),
                    Err(e) => last_error = Some(e),
                }
            }
            let over_budget = |l: &Lane| l.route.budget.is_some_and(|b| mp.table.used(&l.route.id) >= b);
            for (i, lane) in lanes.iter_mut().enumerate() {
                if lane.gone
                    || lane.dead
                    || lane.checked
                    || lane.checking
                    || over_budget(lane)
                    || Instant::now() < lane.retry_at
                {
                    continue;
                }
                lane.checking = true;
                mp.stats.update(lane.index, |s| s.state = "checking");
                let (client, url, total, cancel) =
                    (lane.client.clone(), job.probe.final_url.clone(), job.total, lane.cancel.clone());
                let headers = Self::headers(job.headers)?;
                set.spawn(async move {
                    let range = ByteRange::new(0, SAMPLE.min(total));
                    let r = tokio::select! {
                        _ = cancel.cancelled() => Err(DownloadError::Cancelled),
                        r = super::sample(&client, &url, headers, total, range) => r,
                    };
                    Done::Checked(i, r)
                });
            }

            // 2. Give out work.
            let weights: Vec<f64> = {
                let known: Vec<f64> = lanes.iter().filter(|l| l.per_conn > 0.0).map(|l| l.per_conn).collect();
                let typical = if known.is_empty() { 1.0 } else { known.iter().sum::<f64>() / known.len() as f64 };
                lanes
                    .iter()
                    .map(|l| {
                        let priority = [1.0, 1.0, 2.0, 4.0][usize::from(l.route.priority.min(3))];
                        priority
                            * if l.route.fixed {
                                1.0
                            } else if l.per_conn > 0.0 {
                                l.per_conn
                            } else {
                                typical
                            }
                    })
                    .collect()
            };
            let usable: Vec<usize> = (0..lanes.len())
                .filter(|&i| {
                    let l = &lanes[i];
                    !l.gone && !l.dead && l.checked && Instant::now() >= l.retry_at && !over_budget(l)
                })
                .collect();
            let shares = allocate(
                job.connections,
                &usable.iter().map(|&i| (weights[i], lanes[i].route.max_connections)).collect::<Vec<_>>(),
            );
            for (&i, &share) in usable.iter().zip(&shares) {
                while lanes[i].running < share && pieces_running < job.connections {
                    let lane = &mut lanes[i];
                    let want = if job.chunk_size > 0 {
                        job.chunk_size.max(SAMPLE)
                    } else if lane.per_conn > 0.0 {
                        // About four seconds of work: a slow route never sits on a large piece.
                        ((lane.per_conn * 4.0) as u64).clamp(256 * 1024, 16 * 1024 * 1024)
                    } else {
                        1024 * 1024
                    };
                    // Pieces shrink as the queue does, so connections rarely have to take over each other's tails:
                    // every take-over throws away data already on its way, which on mobile data costs money.
                    let queued: u64 = queue.iter().map(|r| r.end - r.start).sum();
                    let want = want.min((queued / (job.connections as u64 * 2)).max(256 * 1024));
                    let range = match queue.pop_front() {
                        Some(r) if r.end - r.start > want => {
                            queue.push_front(ByteRange::new(r.start + want, r.end));
                            ByteRange::new(r.start, r.start + want)
                        }
                        Some(r) => r,
                        None if job.dynamic => match steal(&registry) {
                            Some(r) => r,
                            None => break,
                        },
                        None => break,
                    };
                    let slot = Arc::new(Slot::new(range));
                    registry.lock().unwrap_or_else(PoisonError::into_inner).push(Arc::clone(&slot));
                    let mut ctx = job.ctx.clone();
                    ctx.client = lane.client.clone();
                    ctx.lane = lane.cancel.clone();
                    ctx.max_retries = 0; // a failed piece goes back to the queue; another route may take it
                    ctx.meter = Some(Meter {
                        table: Arc::clone(&mp.table),
                        stats: Arc::clone(&mp.stats),
                        id: lane.route.id.clone(),
                        index: lane.index,
                        budget: lane.route.budget,
                    });
                    lane.running += 1;
                    pieces_running += 1;
                    let start = range.start;
                    set.spawn(async move {
                        let r = ctx.fetch_chunk(&slot).await;
                        Done::Piece(i, slot, start, r)
                    });
                }
            }

            // 3. Finished?
            if queue.is_empty() && pieces_running == 0 {
                break Ok(());
            }

            // 4. Nothing can carry the file any more?
            let alive: Vec<&Lane> = lanes.iter().filter(|l| !l.gone).collect();
            if !alive.is_empty() && alive.iter().all(|l| l.dead) && pieces_running == 0 {
                break Err(last_error.take().unwrap_or_else(no_route));
            }
            let hopeful = alive.iter().any(|l| !l.dead && !over_budget(l) && l.failures <= job.max_retries);
            if !hopeful && last_progress.elapsed() > mp.no_route_timeout {
                break Err(last_error.take().unwrap_or_else(no_route));
            }

            // 5. Wait for something to happen.
            tokio::select! {
                _ = stop.cancelled() => {}
                Some(joined) = set.join_next(), if !set.is_empty() => {
                    let done = match joined {
                        Ok(d) => d,
                        Err(e) => break Err(DownloadError::Protocol(format!("worker panicked: {e}"))),
                    };
                    match done {
                        Done::Checked(i, r) => {
                            let lane = &mut lanes[i];
                            lane.checking = false;
                            if lane.gone { continue; }
                            let r = r.and_then(|(bytes, latency, elapsed)| {
                                mp.table.add_used(&lane.route.id, bytes.len() as u64);
                                if reference.as_ref().is_some_and(|x| *x != bytes) {
                                    return Err(DownloadError::SourceChanged("this route is served a different file".into()));
                                }
                                lane.per_conn = bytes.len() as f64 / elapsed.as_secs_f64().max(0.001);
                                reference.get_or_insert(bytes);
                                Ok(latency)
                            });
                            match r {
                                Ok(latency) => {
                                    lane.checked = true;
                                    lane.failures = 0;
                                    mp.stats.update(lane.index, |s| {
                                        s.latency_ms = Some(latency.as_millis() as u64);
                                        s.state = "active";
                                        s.error = None;
                                    });
                                }
                                Err(e) => {
                                    failed(lane, mp, &e, job.base_delay);
                                    last_error = Some(e);
                                }
                            }
                        }
                        Done::Piece(i, slot, start, r) => {
                            pieces_running -= 1;
                            registry.lock().unwrap_or_else(PoisonError::into_inner).retain(|s| !Arc::ptr_eq(s, &slot));
                            let (next, end) = slot.span();
                            if next < end {
                                queue.push_front(ByteRange::new(next, end));
                            }
                            let lane = &mut lanes[i];
                            lane.running -= 1;
                            if next > start {
                                last_progress = Instant::now();
                            }
                            match r {
                                Ok(()) => lane.failures = 0,
                                // The route left or reached its limit; the piece is already back in the queue.
                                Err(DownloadError::Cancelled) => {}
                                Err(e) if fatal(&e) => break Err(e),
                                Err(e) => {
                                    if next > start {
                                        lane.failures = 0;
                                    }
                                    failed(lane, mp, &e, job.base_delay);
                                    last_error = Some(e);
                                }
                            }
                        }
                    }
                }
                _ = tick.tick() => {
                    let secs = last_tick.elapsed().as_secs_f64();
                    if secs >= 0.5 {
                        last_tick = Instant::now();
                        for lane in &mut lanes {
                            let bytes = mp.stats.bytes(lane.index);
                            let now = (bytes.saturating_sub(lane.seen_bytes)) as f64 / secs;
                            if bytes > lane.seen_bytes {
                                last_progress = Instant::now();
                            }
                            lane.seen_bytes = bytes;
                            if lane.gone { mp.stats.update(lane.index, |s| { s.speed = 0; s.connections = 0; }); continue; }
                            if lane.running > 0 {
                                let each = now / lane.running as f64;
                                lane.per_conn = if lane.per_conn > 0.0 { 0.6 * lane.per_conn + 0.4 * each } else { each };
                            }
                            let limit = over_budget(lane);
                            mp.stats.update(lane.index, |s| {
                                s.speed = now as u64;
                                s.connections = lane.running;
                                if limit { s.state = "limit"; }
                                else if lane.checked && !lane.dead && lane.failures == 0 { s.state = if lane.running > 0 { "active" } else { "idle" }; }
                            });
                        }
                    }
                }
            }
        };

        for lane in &lanes {
            lane.cancel.cancel();
        }
        // Connections still running put nothing more in the file than what their slots already handed out.
        while set.join_next().await.is_some() {}
        for lane in &lanes {
            mp.stats.update(lane.index, |s| {
                s.speed = 0;
                s.connections = 0;
                if s.state == "active" {
                    s.state = "idle";
                }
            });
        }
        result
    }
}

fn no_route() -> DownloadError {
    DownloadError::Protocol("no network connection is available for this download".into())
}

/// Backs a route off, or drops it for this run when trying again cannot help.
fn failed(lane: &mut Lane, mp: &MultipathOptions, e: &DownloadError, base: Duration) {
    let retry = e.is_retryable() || matches!(e, DownloadError::Protocol(_));
    // Many connections of one route break together: that is one failure, not many.
    if Instant::now() >= lane.retry_at {
        lane.failures += 1;
        let delay = base * 2u32.saturating_pow(lane.failures.min(8) - 1);
        lane.retry_at = Instant::now() + delay.min(Duration::from_secs(30));
    }
    lane.dead = !retry;
    let text = e.to_string();
    mp.stats.update(lane.index, |s| {
        s.errors += 1;
        s.state = if retry { "retrying" } else { "error" };
        s.error = Some(text);
    });
}
