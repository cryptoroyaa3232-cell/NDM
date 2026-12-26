//! C ABI over the Nova download core.
//!
//! Ownership rules (also in `include/nova.h`):
//! * `NovaCore`, `NovaCancel` and error strings are allocated by Rust and must
//!   be released with the matching `*_free` function exactly once.
//! * Every pointer argument is validated; panics never cross the boundary.
//! * `nova_download` blocks, so callers use a worker thread.

use nova_download_core::{CancellationToken, DownloadError, DownloadOptions, Downloader, DownloaderConfig};
mod media;

pub use media::*;

use std::ffi::{CStr, CString, c_char, c_int};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

pub const NOVA_ABI_VERSION: u32 = 2;

const OK: i32 = 0;
const ERR_INVALID_ARGUMENT: i32 = 1;
const ERR_CANCELLED: i32 = 2;
const ERR_NETWORK: i32 = 3;
const ERR_BLOCKED_HOST: i32 = 4;
const ERR_INTEGRITY: i32 = 5;
const ERR_IO: i32 = 6;
const ERR_SOURCE_CHANGED: i32 = 7;
const ERR_OTHER: i32 = 99;
const ERR_PANIC: i32 = 100;

pub struct NovaCore {
    runtime: tokio::runtime::Runtime,
    downloader: Downloader,
}

pub struct NovaCancel {
    token: CancellationToken,
}

impl NovaCancel {
    pub(crate) fn token(&self) -> CancellationToken {
        self.token.clone()
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn nova_abi_version() -> u32 {
    NOVA_ABI_VERSION
}

/// Returns null on failure.
#[unsafe(no_mangle)]
pub extern "C" fn nova_core_new(allow_private_hosts: c_int) -> *mut NovaCore {
    let built = catch_unwind(|| {
        nova_download_core::init_tls();
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().ok()?;
        let downloader =
            Downloader::new(DownloaderConfig { allow_private_hosts: allow_private_hosts != 0, ..Default::default() })
                .ok()?;
        Some(Box::new(NovaCore { runtime, downloader }))
    });
    match built {
        Ok(Some(core)) => Box::into_raw(core),
        _ => std::ptr::null_mut(),
    }
}

/// # Safety
/// `core` must be null or a pointer returned by [`nova_core_new`] that has not
/// been freed, and no call using it may be running.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nova_core_free(core: *mut NovaCore) {
    if !core.is_null() {
        // SAFETY: caller guarantees a live, uniquely owned pointer from `nova_core_new`.
        drop(unsafe { Box::from_raw(core) });
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn nova_cancel_new() -> *mut NovaCancel {
    Box::into_raw(Box::new(NovaCancel { token: CancellationToken::new() }))
}

/// # Safety
/// `cancel` must be null or a live pointer from [`nova_cancel_new`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nova_cancel_trigger(cancel: *const NovaCancel) {
    // SAFETY: non-null and live per the contract; only a shared reference is taken.
    if let Some(c) = unsafe { cancel.as_ref() } {
        c.token.cancel();
    }
}

/// # Safety
/// `cancel` must be null or a pointer from [`nova_cancel_new`] not yet freed,
/// with no download still using it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nova_cancel_free(cancel: *mut NovaCancel) {
    if !cancel.is_null() {
        // SAFETY: unique ownership returns to Rust here.
        drop(unsafe { Box::from_raw(cancel) });
    }
}

/// # Safety
/// `s` must be null or a string produced by this library, not yet freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nova_string_free(s: *mut c_char) {
    if !s.is_null() {
        // SAFETY: strings handed out by this library come from `CString::into_raw`.
        drop(unsafe { CString::from_raw(s) });
    }
}

fn code_of(e: &DownloadError) -> i32 {
    match e {
        DownloadError::Cancelled => ERR_CANCELLED,
        DownloadError::Network(_) | DownloadError::HttpStatus { .. } | DownloadError::Truncated { .. } => ERR_NETWORK,
        DownloadError::BlockedHost(_) | DownloadError::InvalidUrl(_) | DownloadError::ProxyUnverifiable(_) => {
            ERR_BLOCKED_HOST
        }
        DownloadError::Integrity(_) => ERR_INTEGRITY,
        DownloadError::SourceChanged(_) => ERR_SOURCE_CHANGED,
        DownloadError::Io(_) | DownloadError::DestinationExists(_) => ERR_IO,
        _ => ERR_OTHER,
    }
}

pub(crate) fn set_error(out: *mut *mut c_char, msg: &str) {
    if out.is_null() {
        return;
    }
    let text = CString::new(msg.replace('\0', " ")).unwrap_or_default();
    // SAFETY: `out` is non-null and the caller promised it is writable.
    unsafe { *out = text.into_raw() };
}

/// # Safety
/// * `core` must be a live pointer from [`nova_core_new`].
/// * `url` and `dest` must be valid NUL-terminated strings.
/// * `cancel` must be null or a live pointer from [`nova_cancel_new`].
/// * `out_error` must be null or point to a writable `char *`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nova_download(
    core: *const NovaCore,
    url: *const c_char,
    dest: *const c_char,
    connections: u32,
    cancel: *const NovaCancel,
    out_error: *mut *mut c_char,
) -> i32 {
    if !out_error.is_null() {
        // SAFETY: writable per the contract; start from a known value.
        unsafe { *out_error = std::ptr::null_mut() };
    }
    // SAFETY: pointers are checked for null before use; contents are validated as UTF-8.
    let (core, url, dest) = unsafe {
        let Some(core) = core.as_ref() else {
            set_error(out_error, "core is null");
            return ERR_INVALID_ARGUMENT;
        };
        if url.is_null() || dest.is_null() {
            set_error(out_error, "url or dest is null");
            return ERR_INVALID_ARGUMENT;
        }
        match (CStr::from_ptr(url).to_str(), CStr::from_ptr(dest).to_str()) {
            (Ok(u), Ok(d)) => (core, u, d),
            _ => {
                set_error(out_error, "url and dest must be UTF-8");
                return ERR_INVALID_ARGUMENT;
            }
        }
    };
    // SAFETY: null or live per the contract.
    let token = unsafe { cancel.as_ref() }.map_or_else(CancellationToken::new, |c| c.token.clone());
    let opts = DownloadOptions { connections: connections.clamp(1, 16) as usize, ..Default::default() };

    let result = catch_unwind(AssertUnwindSafe(|| {
        core.runtime.block_on(core.downloader.download(url, Path::new(dest), &opts, &token))
    }));
    match result {
        Ok(Ok(_)) => OK,
        Ok(Err(e)) => {
            set_error(out_error, &e.to_string());
            code_of(&e)
        }
        Err(_) => {
            set_error(out_error, "internal panic");
            ERR_PANIC
        }
    }
}
