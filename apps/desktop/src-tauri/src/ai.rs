//! Nova AI for the Windows app: the `ai_*` commands of the shared core, plus the API key in Windows Credential
//! Manager. The key is read here for each call and is never given back to the page.

use crate::app::{AppState, CmdResult};
use nova_ai::vault::KeyVault;
use nova_app_core::error::AppError;
use serde_json::{Value, json};
use std::sync::Arc;
use tauri::State;

pub(crate) struct AiState {
    ai: nova_ai::Ai,
    vault: Box<dyn KeyVault>,
}

/// Where this build can keep a key safely. Only Windows Credential Manager is used; on any other system the app
/// says so instead of storing the key in a file.
struct NoVault;

impl KeyVault for NoVault {
    fn load(&self) -> Result<Option<String>, String> {
        Ok(None)
    }
    fn save(&self, _key: &str) -> Result<(), String> {
        Err("secure key storage is not available on this system".into())
    }
    fn delete(&self) -> Result<(), String> {
        Ok(())
    }
}

pub(crate) fn make(downloader: Arc<nova_download_core::Downloader>) -> AiState {
    #[cfg(windows)]
    let vault: Box<dyn KeyVault> = match nova_ai::vault::OsVault::new() {
        Ok(v) => Box::new(v),
        Err(_) => Box::new(NoVault),
    };
    #[cfg(not(windows))]
    let vault: Box<dyn KeyVault> = Box::new(NoVault);
    let ai_downloader = Arc::clone(&downloader);
    AiState {
        ai: nova_ai::Ai::new(
            Arc::new(move || ai_downloader.ai_http_client().unwrap_or_else(|_| ai_downloader.http_client())),
            None,
        ),
        vault,
    }
}

/// Runs one `ai_*` command. A missing key is added from the vault; the page never sends it after the first check.
#[tauri::command]
pub(crate) async fn ai_call(state: State<'_, AppState>, cmd: String, args: Value) -> CmdResult<Value> {
    let mut args = args;
    if !nova_app_core::ai_bridge::is_local(&cmd)
        && args["api_key"].as_str().is_none_or(|k| k.trim().is_empty())
        && let Some(key) = state.ai.vault.load().ok().flatten()
    {
        args["api_key"] = json!(key);
    }
    Ok(nova_app_core::ai_bridge::command(&state.ai.ai, &cmd, args)
        .await
        .unwrap_or_else(|| json!({ "ok": false, "status": "bad_request", "message": "unknown command" })))
}

fn key_err(e: String) -> AppError {
    // The text comes from the OS and never contains the key.
    AppError::other("key_store", e)
}

#[tauri::command]
pub(crate) fn ai_key_save(state: State<'_, AppState>, key: String) -> CmdResult<()> {
    let key = key.trim();
    if key.len() < 8 {
        return Err(AppError::other("invalid_key", "that does not look like an API key"));
    }
    state.ai.vault.save(key).map_err(key_err)
}

#[tauri::command]
pub(crate) fn ai_key_has(state: State<'_, AppState>) -> bool {
    state.ai.vault.load().ok().flatten().is_some()
}

#[tauri::command]
pub(crate) fn ai_key_delete(state: State<'_, AppState>) -> CmdResult<()> {
    state.ai.vault.delete().map_err(key_err)
}
