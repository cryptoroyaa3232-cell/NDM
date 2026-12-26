//! JNI entry points for `app.nova.android.NativeCore` (a Kotlin `object`).
//!
//! Handles (`Long`) are boxed Rust values owned by Kotlin: `create`/`destroy` for the core and
//! `newTask`/`freeTask` for a download. Nothing here calls back into Java; progress is polled, so no
//! thread ever needs to attach to the JVM. Panics never cross the boundary.

mod api;
pub mod bridge;
pub mod guard;
mod jni_bridge;

pub use api::{Core, Request, Task};

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jint, jlong, jlongArray, jstring};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

fn text(env: &mut JNIEnv, s: &JString) -> Option<String> {
    if s.as_raw().is_null() {
        return None;
    }
    env.get_string(s).ok().map(Into::into)
}

fn reply(env: &mut JNIEnv, json: String) -> jstring {
    env.new_string(json).map_or(std::ptr::null_mut(), |s| s.into_raw())
}

/// Runs `f`, turning a panic into the JSON error reply.
fn guarded(env: &mut JNIEnv, f: impl FnOnce(&mut JNIEnv) -> String) -> jstring {
    let json = catch_unwind(AssertUnwindSafe(|| f(env))).unwrap_or_else(|_| api::panic_reply());
    reply(env, json)
}

/// # Safety
/// `ptr` must be zero or a value previously returned by the matching `create`/`newTask`.
unsafe fn borrow<'a, T>(ptr: jlong) -> Option<&'a T> {
    // SAFETY: the caller (Kotlin) only passes live handles; zero is rejected.
    unsafe { (ptr as *const T).as_ref() }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_nova_android_NativeCore_create(
    _env: JNIEnv,
    _class: JClass,
    allow_private: jboolean,
) -> jlong {
    catch_unwind(|| Core::new(allow_private != 0).map_or(0, |c| Box::into_raw(Box::new(c)) as jlong)).unwrap_or(0)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_nova_android_NativeCore_destroy(_env: JNIEnv, _class: JClass, core: jlong) {
    if core != 0 {
        // SAFETY: Kotlin owns the handle and calls this once, after every download using it ended.
        drop(unsafe { Box::from_raw(core as *mut Core) });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_nova_android_NativeCore_configure(
    _env: JNIEnv,
    _class: JClass,
    core: jlong,
    connect_secs: jint,
    read_secs: jint,
    limit_bytes_per_sec: jlong,
) {
    // SAFETY: live handle from `create`.
    if let Some(core) = unsafe { borrow::<Core>(core) } {
        let _ = core.set_timeouts(connect_secs.max(5) as u64, read_secs.max(5) as u64);
        core.set_rate_limit(limit_bytes_per_sec.max(0) as u64);
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_nova_android_NativeCore_newTask(_env: JNIEnv, _class: JClass) -> jlong {
    Box::into_raw(Box::new(Arc::new(Task::new()))) as jlong
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_nova_android_NativeCore_freeTask(_env: JNIEnv, _class: JClass, task: jlong) {
    if task != 0 {
        // SAFETY: created by `newTask`; freed once, after its download returned.
        drop(unsafe { Box::from_raw(task as *mut Arc<Task>) });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_nova_android_NativeCore_cancel(_env: JNIEnv, _class: JClass, task: jlong) {
    // SAFETY: live handle from `newTask`.
    if let Some(t) = unsafe { borrow::<Arc<Task>>(task) } {
        t.cancel();
    }
}

/// `[downloaded, total]`, total is -1 while unknown.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_nova_android_NativeCore_progress(
    env: JNIEnv,
    _class: JClass,
    task: jlong,
) -> jlongArray {
    // SAFETY: live handle from `newTask`.
    let (done, total) = unsafe { borrow::<Arc<Task>>(task) }.map_or((0, -1), |t| t.progress());
    match env.new_long_array(2) {
        Ok(arr) => {
            let _ = env.set_long_array_region(&arr, 0, &[done, total]);
            arr.into_raw()
        }
        Err(_) => std::ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_nova_android_NativeCore_probe(
    mut env: JNIEnv,
    _class: JClass,
    core: jlong,
    url: JString,
    referer: JString,
    user_agent: JString,
    cookie: JString,
) -> jstring {
    guarded(&mut env, |env| {
        let (url, referer, user_agent, cookie) =
            (text(env, &url), text(env, &referer), text(env, &user_agent), text(env, &cookie));
        // SAFETY: live handle from `create`.
        let (Some(core), Some(url)) = (unsafe { borrow::<Core>(core) }, url) else {
            return serde_json::json!({ "ok": false, "code": "invalid", "message": "bad arguments" }).to_string();
        };
        core.probe(&Request {
            url: &url,
            referer: referer.as_deref(),
            user_agent: user_agent.as_deref(),
            cookie: cookie.as_deref(),
            ..Default::default()
        })
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_nova_android_NativeCore_download(
    mut env: JNIEnv,
    _class: JClass,
    core: jlong,
    task: jlong,
    url: JString,
    dest: JString,
    connections: jint,
    referer: JString,
    user_agent: JString,
    cookie: JString,
) -> jstring {
    guarded(&mut env, |env| {
        let (url, dest) = (text(env, &url), text(env, &dest));
        let (referer, user_agent, cookie) = (text(env, &referer), text(env, &user_agent), text(env, &cookie));
        // SAFETY: live handles from `create` and `newTask`.
        let (Some(core), Some(task), Some(url), Some(dest)) =
            (unsafe { borrow::<Core>(core) }, unsafe { borrow::<Arc<Task>>(task) }, url, dest)
        else {
            return serde_json::json!({ "ok": false, "code": "invalid", "message": "bad arguments" }).to_string();
        };
        core.download(
            task,
            &Request {
                url: &url,
                dest: &dest,
                connections: connections.max(1) as u32,
                referer: referer.as_deref(),
                user_agent: user_agent.as_deref(),
                cookie: cookie.as_deref(),
            },
        )
    })
}
