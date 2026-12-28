//! Several network routes for one file (optional; off unless [`crate::DownloadOptions::multipath`] is set).
//!
//! A route is a way to the server: on Android, a small authenticated gateway on 127.0.0.1 whose outgoing sockets are
//! tied to one network (Wi-Fi, mobile data, Ethernet or the VPN). The app keeps the [`RouteTable`] up to date as
//! networks come and go; a running download follows it.

use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// Pieces shown on the dashboard.
const CELLS: usize = 96;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    pub id: String,
    /// `socks5h://user:password@127.0.0.1:port`; `None` uses the engine's own client (the default network).
    pub proxy: Option<String>,
    /// 1 low, 2 normal, 3 high.
    pub priority: u8,
    pub max_connections: usize,
    /// Share connections by priority alone instead of also by measured speed.
    pub fixed: bool,
    /// Data limit: the route is not used once its byte counter ([`RouteTable::used`]) reaches this.
    pub budget: Option<u64>,
}

/// The routes available right now, and how much each has carried since the app started.
#[derive(Default)]
pub struct RouteTable {
    routes: Mutex<Vec<Route>>,
    used: Mutex<HashMap<String, u64>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl RouteTable {
    pub fn set(&self, routes: Vec<Route>) {
        *lock(&self.routes) = routes;
    }

    pub fn routes(&self) -> Vec<Route> {
        lock(&self.routes).clone()
    }

    pub fn used(&self, id: &str) -> u64 {
        lock(&self.used).get(id).copied().unwrap_or(0)
    }

    pub(crate) fn add_used(&self, id: &str, bytes: u64) -> u64 {
        let mut used = lock(&self.used);
        let total = used.entry(id.to_owned()).or_insert(0);
        *total += bytes;
        *total
    }
}

/// What one route did for one download.
#[derive(Debug, Clone, Default, Serialize)]
pub struct RouteStat {
    pub id: String,
    pub bytes: u64,
    /// Bytes per second, smoothed.
    pub speed: u64,
    pub connections: usize,
    pub latency_ms: Option<u64>,
    pub errors: u32,
    /// `checking`, `active`, `idle`, `retrying`, `error`, `limit` or `gone`.
    pub state: &'static str,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct Cell {
    /// Share of this piece of the file that has arrived.
    pub percent: u8,
    /// Route that delivered the latest bytes of it: its position in `routes` plus one; 0 = from before.
    pub route: u8,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Snapshot {
    pub routes: Vec<RouteStat>,
    pub cells: Vec<Cell>,
    /// SHA-256 of the finished file, to compare with what the publisher says.
    pub sha256: Option<String>,
}

#[derive(Default)]
struct Inner {
    routes: Vec<RouteStat>,
    have: Vec<u64>,
    owner: Vec<u8>,
    total: u64,
    sha256: Option<String>,
}

/// Live figures of one download. Survives pause and resume when the caller keeps it.
#[derive(Default)]
pub struct SessionStats(Mutex<Inner>);

fn cell_bounds(i: usize, total: u64) -> (u64, u64) {
    let at = |i: usize| (u128::from(total) * i as u128 / CELLS as u128) as u64;
    (at(i), at(i + 1))
}

impl SessionStats {
    /// Carries over what each route had delivered in earlier runs of the app.
    pub fn seed(&self, bytes: &BTreeMap<String, u64>) {
        for (id, n) in bytes {
            let mut g = lock(&self.0);
            let i = index_of(&mut g.routes, id);
            g.routes[i].bytes = g.routes[i].bytes.max(*n);
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        let g = lock(&self.0);
        let cells = (0..g.have.len())
            .map(|i| {
                let (a, b) = cell_bounds(i, g.total);
                let percent = if b > a { (g.have[i].min(b - a) * 100 / (b - a)) as u8 } else { 100 };
                Cell { percent, route: g.owner[i] }
            })
            .collect();
        Snapshot { routes: g.routes.clone(), cells, sha256: g.sha256.clone() }
    }

    /// A run starts: `done` is what the file already holds.
    pub(crate) fn begin(&self, total: u64, done: &[(u64, u64)]) {
        {
            let mut g = lock(&self.0);
            g.total = total;
            g.have = vec![0; CELLS];
            g.owner = vec![0; CELLS];
            g.sha256 = None;
        }
        for &(a, b) in done {
            self.fill(a, b - a, 0);
        }
    }

    fn fill(&self, offset: u64, len: u64, owner: u8) {
        let mut g = lock(&self.0);
        if g.total == 0 || len == 0 {
            return;
        }
        let end = (offset + len).min(g.total);
        let mut i = (u128::from(offset) * CELLS as u128 / u128::from(g.total)) as usize;
        while i < CELLS {
            let (a, b) = cell_bounds(i, g.total);
            if a >= end {
                break;
            }
            let overlap = end.min(b).saturating_sub(offset.max(a));
            if overlap > 0 {
                g.have[i] += overlap;
                g.owner[i] = owner;
            }
            i += 1;
        }
    }

    pub(crate) fn index(&self, id: &str) -> usize {
        index_of(&mut lock(&self.0).routes, id)
    }

    /// `received` bytes came over the network; `kept` of them, at `offset`, belong to the file.
    pub(crate) fn record(&self, route: usize, received: u64, offset: u64, kept: u64) {
        if let Some(r) = lock(&self.0).routes.get_mut(route) {
            r.bytes += received;
        }
        self.fill(offset, kept, (route + 1).min(255) as u8);
    }

    pub(crate) fn update(&self, route: usize, change: impl FnOnce(&mut RouteStat)) {
        if let Some(r) = lock(&self.0).routes.get_mut(route) {
            change(r);
        }
    }

    pub(crate) fn bytes(&self, route: usize) -> u64 {
        lock(&self.0).routes.get(route).map_or(0, |r| r.bytes)
    }

    pub(crate) fn set_sha256(&self, sha: String) {
        lock(&self.0).sha256 = Some(sha);
    }
}

fn index_of(routes: &mut Vec<RouteStat>, id: &str) -> usize {
    routes.iter().position(|r| r.id == id).unwrap_or_else(|| {
        routes.push(RouteStat { id: id.to_owned(), state: "idle", ..RouteStat::default() });
        routes.len() - 1
    })
}

#[derive(Clone)]
pub struct MultipathOptions {
    pub table: Arc<RouteTable>,
    pub stats: Arc<SessionStats>,
    /// How long a download waits for a usable network before it stops (the part is kept).
    pub no_route_timeout: Duration,
}

/// Splits `total` connections between routes in proportion to their weights (D'Hondt), at least one each while there
/// are enough, never more than a route's own limit. `routes` is `(weight, limit)`.
pub(crate) fn allocate(total: usize, routes: &[(f64, usize)]) -> Vec<usize> {
    let mut out = vec![0usize; routes.len()];
    let mut order: Vec<usize> = (0..routes.len()).collect();
    order.sort_by(|&a, &b| routes[b].0.total_cmp(&routes[a].0));
    let mut left = total;
    for &i in &order {
        if left > 0 && routes[i].1 > 0 {
            out[i] = 1;
            left -= 1;
        }
    }
    while left > 0 {
        let next = order
            .iter()
            .copied()
            .filter(|&i| out[i] < routes[i].1)
            .map(|i| (i, routes[i].0 / (out[i] + 1) as f64))
            .reduce(|best, x| if x.1 > best.1 { x } else { best });
        let Some((i, _)) = next else { break };
        out[i] += 1;
        left -= 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::allocate;

    #[test]
    fn connections_follow_the_weights_and_limits() {
        assert_eq!(allocate(8, &[(3.0, 32), (1.0, 32)]), [6, 2]);
        assert_eq!(allocate(8, &[(100.0, 32), (0.001, 32)]), [7, 1]);
        assert_eq!(allocate(8, &[(1.0, 2), (1.0, 32)]), [2, 6]);
        assert_eq!(allocate(1, &[(1.0, 4), (2.0, 4)]), [0, 1]);
        assert_eq!(allocate(8, &[(1.0, 2), (1.0, 2)]), [2, 2]);
    }
}
