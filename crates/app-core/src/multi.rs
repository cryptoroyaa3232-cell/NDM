//! Optional multi-network downloading: the app side of `nova_download_core::routes`.
//!
//! Off until the platform says otherwise with [`Manager::set_routes`] (Android does, when the user switches the
//! feature on). The platform owns the routes; the page only chooses per download and reads figures.

use crate::error::AppError;
use crate::manager::{Manager, Task};
use nova_download_core::{MultipathOptions, Route, RouteTable, SessionStats};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// How long a download waits for a network to come back before it stops (and keeps the part).
const NO_ROUTE_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Default)]
pub struct Multi {
    table: Arc<RouteTable>,
    enabled: AtomicBool,
    /// Downloads with no choice of their own use it too.
    all: AtomicBool,
    stats: Mutex<HashMap<String, Arc<SessionStats>>>,
}

#[derive(Deserialize)]
pub struct Plan {
    enabled: bool,
    #[serde(default)]
    all: bool,
    /// Also weigh routes by measured speed (the default).
    #[serde(default = "yes")]
    auto: bool,
    #[serde(default)]
    routes: Vec<PlanRoute>,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
struct PlanRoute {
    id: String,
    proxy: String,
    #[serde(default)]
    priority: u8,
    #[serde(default)]
    max_connections: usize,
    #[serde(default)]
    budget: Option<u64>,
}

impl Multi {
    fn on_for(&self, task: &Task) -> bool {
        self.enabled.load(Ordering::SeqCst) && task.multi.unwrap_or_else(|| self.all.load(Ordering::SeqCst))
    }

    /// What the engine needs to run `task` over several routes, or `None` to download as usual.
    pub(crate) fn options(&self, task: &Task) -> Option<(MultipathOptions, Arc<SessionStats>)> {
        if !self.on_for(task) {
            return None;
        }
        let stats =
            Arc::clone(self.stats.lock().unwrap_or_else(PoisonError::into_inner).entry(task.id.clone()).or_default());
        stats.seed(&task.route_bytes);
        let options = MultipathOptions {
            table: Arc::clone(&self.table),
            stats: Arc::clone(&stats),
            no_route_timeout: NO_ROUTE_TIMEOUT,
        };
        Some((options, stats))
    }
}

impl Manager {
    /// Replaces the routes. Only a gateway on this device is accepted as one.
    pub fn set_routes(&self, plan: Plan) -> Result<(), AppError> {
        let multi = self.multi();
        let mut routes = Vec::new();
        for r in plan.routes {
            let local =
                url::Url::parse(&r.proxy).is_ok_and(|u| u.scheme() == "socks5h" && u.host_str() == Some("127.0.0.1"));
            if !local {
                return Err(AppError::other("bad_route", "a route must be a gateway on this device"));
            }
            routes.push(Route {
                id: r.id,
                proxy: Some(r.proxy),
                priority: r.priority.clamp(1, 3),
                max_connections: r.max_connections.clamp(1, 32),
                budget: r.budget,
                fixed: !plan.auto,
            });
        }
        multi.table.set(routes);
        multi.all.store(plan.all, Ordering::SeqCst);
        multi.enabled.store(plan.enabled, Ordering::SeqCst);
        Ok(())
    }

    /// Bytes each route has carried since the app started, for data-limit accounting.
    pub fn route_usage(&self) -> BTreeMap<String, u64> {
        ["wifi", "mobile", "ethernet", "vpn"]
            .into_iter()
            .map(|id| (id.to_owned(), self.multi().table.used(id)))
            .collect()
    }

    pub fn multi_status(&self, id: &str) -> Result<Value, AppError> {
        let task = self.list().into_iter().find(|t| t.id == id);
        let Some(task) = task else { return Err(AppError::other("not_found", "no such download")) };
        let multi = self.multi();
        let live = multi.stats.lock().unwrap_or_else(PoisonError::into_inner).get(id).map(|s| s.snapshot());
        let mut v = match live {
            Some(s) => serde_json::to_value(s).unwrap_or_default(),
            // Nothing this session: what was saved with the download.
            None => json!({
                "routes": task.route_bytes.iter().map(|(id, n)| json!({ "id": id, "bytes": n, "speed": 0, "connections": 0, "state": "idle" })).collect::<Vec<_>>(),
                "cells": [],
                "sha256": task.sha256,
            }),
        };
        v["enabled"] = json!(multi.enabled.load(Ordering::SeqCst));
        v["on"] = json!(multi.on_for(&task));
        Ok(v)
    }
}
