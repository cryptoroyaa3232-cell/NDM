//! Media half of the C ABI: inspect a URL, download a chosen plan.
//!
//! Data crosses the boundary as UTF-8 JSON so the Kotlin and C# sides need no
//! struct layouts. `nova_media_inspect` returns `MediaInfo`; the app passes one
//! of its `options[].plan` objects back to `nova_media_download`.

use crate::set_error;
use nova_download_core::{CancellationToken, Downloader, DownloaderConfig};
use nova_media_engine::{
    DownloadPlan, FfmpegConfig, InspectOptions, JobEvent, JobEventFn, JobSettings, MediaEngine, MediaError, Stage,
    Tools,
};
use nova_ytdlp_bridge::{BridgeConfig, CookieFile, YtDlp};
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;

const OK: i32 = 0;
const ERR_INVALID_ARGUMENT: i32 = 1;
const ERR_CANCELLED: i32 = 2;
const ERR_MEDIA: i32 = 10;
const ERR_PANIC: i32 = 100;

pub struct NovaMedia {
    runtime: tokio::runtime::Runtime,
    engine: MediaEngine,
}

/// Progress callback. `kind`: 0 = stage change (`a` = [`Stage`] index:
/// 0 resolving, 1 downloading, 2 muxing, 3 validating, 4 publishing, 5 done),
/// 1 = stream bytes (`a` stream, `b` downloaded, `c` total or `u64::MAX`),
/// 2 = segments (`a` stream, `b` done, `c` total).
/// It runs on a Nova worker thread; it must return quickly and not call back into Nova.
pub type NovaProgressFn = Option<unsafe extern "C" fn(user_data: *mut c_void, kind: i32, a: u64, b: u64, c: u64)>;

struct SendPtr(*mut c_void);
// SAFETY: the caller of `nova_media_download` promises `user_data` may be used from any thread.
unsafe impl Send for SendPtr {}
unsafe impl Sync for SendPtr {}

fn cstr<'a>(p: *const c_char) -> Option<&'a str> {
    if p.is_null() {
        return None;
    }
    // SAFETY: non-null; the caller passes a NUL-terminated string valid for the call.
    unsafe { CStr::from_ptr(p) }.to_str().ok()
}

fn media_error_json(e: &MediaError) -> String {
    serde_json::json!({ "code": e.code(), "message": e.to_string(), "message_fa": e.message_fa() }).to_string()
}

/// Returns null on failure. `ytdlp`, `ytdlp_sha256` may be null.
///
/// # Safety
/// Every non-null pointer must be a valid NUL-terminated string for the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nova_media_new(
    ffmpeg: *const c_char,
    ffprobe: *const c_char,
    ytdlp: *const c_char,
    ytdlp_sha256: *const c_char,
    allow_private_hosts: c_int,
) -> *mut NovaMedia {
    let (ffmpeg, ffprobe, ytdlp, sha) = (cstr(ffmpeg), cstr(ffprobe), cstr(ytdlp), cstr(ytdlp_sha256));
    let built = catch_unwind(AssertUnwindSafe(|| {
        nova_download_core::init_tls();
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().ok()?;
        let downloader = Arc::new(
            Downloader::new(DownloaderConfig { allow_private_hosts: allow_private_hosts != 0, ..Default::default() })
                .ok()?,
        );
        let tools = Arc::new(Tools::new(FfmpegConfig {
            ffmpeg: ffmpeg.unwrap_or("ffmpeg").into(),
            ffprobe: ffprobe.unwrap_or("ffprobe").into(),
            ..Default::default()
        }));
        let bridge = match ytdlp {
            Some(path) => {
                let mut cfg = BridgeConfig::new(path);
                cfg.expected_sha256 = sha.map(str::to_owned);
                Some(Arc::new(YtDlp::new(cfg).ok()?))
            }
            None => None,
        };
        let mut engine = MediaEngine::new(downloader, tools, bridge);
        for a in nova_site_adapters::default_adapters() {
            engine.register_adapter(a);
        }
        Some(Box::new(NovaMedia { runtime, engine }))
    }));
    match built {
        Ok(Some(m)) => Box::into_raw(m),
        _ => std::ptr::null_mut(),
    }
}

/// # Safety
/// `media` must be null or a live pointer from [`nova_media_new`], with no call running.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nova_media_free(media: *mut NovaMedia) {
    if !media.is_null() {
        // SAFETY: unique ownership returns to Rust.
        drop(unsafe { Box::from_raw(media) });
    }
}

/// Describes the media behind `url` as JSON (`MediaInfo`).
/// `cookies_file` (Netscape format) is only read when non-null, i.e. with user consent.
///
/// # Safety
/// `media` live; strings valid; `cancel` null or live; `out_json` and `out_error`
/// null or writable. Strings written there must be freed with `nova_string_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nova_media_inspect(
    media: *const NovaMedia,
    url: *const c_char,
    cookies_file: *const c_char,
    cancel: *const crate::NovaCancel,
    out_json: *mut *mut c_char,
    out_error: *mut *mut c_char,
) -> i32 {
    for out in [out_json, out_error] {
        if !out.is_null() {
            // SAFETY: writable per the contract.
            unsafe { *out = std::ptr::null_mut() };
        }
    }
    // SAFETY: null-checked; live per the contract.
    let Some(media) = (unsafe { media.as_ref() }) else {
        set_error(out_error, "media handle is null");
        return ERR_INVALID_ARGUMENT;
    };
    let Some(url) = cstr(url) else {
        set_error(out_error, "url is null or not UTF-8");
        return ERR_INVALID_ARGUMENT;
    };
    let cookies = match cstr(cookies_file) {
        None => None,
        Some(path) => match std::fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|t| CookieFile::create(&t).map_err(|e| e.to_string()))
        {
            Ok(c) => Some(Arc::new(c)),
            Err(e) => {
                set_error(out_error, &format!("cannot use cookies file: {e}"));
                return ERR_INVALID_ARGUMENT;
            }
        },
    };
    // SAFETY: null or live per the contract.
    let token = unsafe { cancel.as_ref() }.map_or_else(CancellationToken::new, |c| c.token());
    let run = catch_unwind(AssertUnwindSafe(|| {
        media.runtime.block_on(media.engine.inspect(url, &InspectOptions { cookies, playlist: true }, &token))
    }));
    match run {
        Ok(Ok(info)) => match serde_json::to_string(&info).ok().and_then(|j| CString::new(j).ok()) {
            Some(j) => {
                if !out_json.is_null() {
                    // SAFETY: writable per the contract.
                    unsafe { *out_json = j.into_raw() };
                }
                OK
            }
            None => {
                set_error(out_error, "could not encode result");
                ERR_MEDIA
            }
        },
        Ok(Err(MediaError::Cancelled)) => {
            set_error(out_error, &media_error_json(&MediaError::Cancelled));
            ERR_CANCELLED
        }
        Ok(Err(e)) => {
            set_error(out_error, &media_error_json(&e));
            ERR_MEDIA
        }
        Err(_) => {
            set_error(out_error, "internal panic");
            ERR_PANIC
        }
    }
}

/// Downloads, combines, validates and publishes `plan_json` (a `DownloadPlan`).
/// `flags`: bit 0 allow re-encoding, bit 1 overwrite, bit 2 skip the full-decode check.
///
/// # Safety
/// As for [`nova_media_inspect`]; `user_data` is passed to `progress` unchanged
/// and must be usable from any thread until this function returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nova_media_download(
    media: *const NovaMedia,
    plan_json: *const c_char,
    dest: *const c_char,
    flags: u32,
    cancel: *const crate::NovaCancel,
    progress: NovaProgressFn,
    user_data: *mut c_void,
    out_error: *mut *mut c_char,
) -> i32 {
    if !out_error.is_null() {
        // SAFETY: writable per the contract.
        unsafe { *out_error = std::ptr::null_mut() };
    }
    // SAFETY: null-checked; live per the contract.
    let Some(media) = (unsafe { media.as_ref() }) else {
        set_error(out_error, "media handle is null");
        return ERR_INVALID_ARGUMENT;
    };
    let (Some(plan_json), Some(dest)) = (cstr(plan_json), cstr(dest)) else {
        set_error(out_error, "plan or dest is null or not UTF-8");
        return ERR_INVALID_ARGUMENT;
    };
    let mut plan: DownloadPlan = match serde_json::from_str(plan_json) {
        Ok(p) => p,
        Err(e) => {
            set_error(out_error, &format!("invalid plan: {e}"));
            return ERR_INVALID_ARGUMENT;
        }
    };
    plan.mux.allow_reencode = flags & 1 != 0;
    let settings = JobSettings { overwrite: flags & 2 != 0, deep_decode: flags & 4 == 0, ..Default::default() };
    // SAFETY: null or live per the contract.
    let token = unsafe { cancel.as_ref() }.map_or_else(CancellationToken::new, |c| c.token());

    let data = Arc::new(SendPtr(user_data));
    let cb: Option<JobEventFn> = progress.map(|f| {
        let data = Arc::clone(&data);
        Arc::new(move |ev: JobEvent| {
            let (kind, a, b, c) = match ev {
                JobEvent::Stage(s) => (0, s as u64, 0, 0),
                JobEvent::Stream { index, downloaded, total } => {
                    (1, index as u64, downloaded, total.unwrap_or(u64::MAX))
                }
                JobEvent::Segments { index, done, total } => (2, index as u64, done as u64, total as u64),
            };
            // SAFETY: the caller guaranteed the callback and `user_data` are valid for the call.
            unsafe { f(data.0, kind, a, b, c) };
        }) as JobEventFn
    });
    debug_assert_eq!(Stage::Resolving as u64, 0);

    let run = catch_unwind(AssertUnwindSafe(|| {
        media.runtime.block_on(media.engine.job(settings).run(&plan, Path::new(dest), cb, &token))
    }));
    match run {
        Ok(Ok(_)) => OK,
        Ok(Err(MediaError::Cancelled)) => {
            set_error(out_error, &media_error_json(&MediaError::Cancelled));
            ERR_CANCELLED
        }
        Ok(Err(e)) => {
            set_error(out_error, &media_error_json(&e));
            ERR_MEDIA
        }
        Err(_) => {
            set_error(out_error, "internal panic");
            ERR_PANIC
        }
    }
}
