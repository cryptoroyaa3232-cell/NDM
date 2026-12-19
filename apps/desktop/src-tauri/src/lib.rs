//! Nova desktop (beta): Tauri glue around the queue and settings that `nova-app-core` shares with Android.

pub mod browser_reg;
pub use nova_app_core::{analyze, error, manager, settings, tools};

mod ai;
mod app;
mod extras;
mod handoff;

pub use app::run;
