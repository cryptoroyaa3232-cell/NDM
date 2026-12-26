//! JNI entry points for `app.nova.android.Bridge` (a Kotlin `object` with `@JvmStatic` members).
//!
//! Kotlin calls `start` once and `invoke` for every UI command. Answers and events come back by calling the static
//! Kotlin methods `Bridge.onResult(callId, ok, json)` and `Bridge.onEvent(name, json)` from Rust threads, which
//! attach to the JVM for the duration of the call.

use crate::bridge::{Bridge, Notifier};
use jni::objects::{GlobalRef, JClass, JObject, JString, JValue};
use jni::sys::{JNI_FALSE, JNI_TRUE, jboolean};
use jni::{JNIEnv, JavaVM};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, OnceLock};

static BRIDGE: OnceLock<Bridge> = OnceLock::new();

struct JavaNotifier {
    vm: JavaVM,
    class: GlobalRef,
}

impl JavaNotifier {
    fn call(
        &self,
        method: &str,
        sig: &str,
        make_args: impl for<'a> FnOnce(&mut JNIEnv<'a>) -> Option<Vec<JObjectOrBool<'a>>>,
    ) {
        let Ok(mut env) = self.vm.attach_current_thread() else { return };
        let Some(args) = make_args(&mut env) else { return };
        let values: Vec<JValue> = args
            .iter()
            .map(|a| match a {
                JObjectOrBool::Obj(o) => JValue::Object(o),
                JObjectOrBool::Bool(b) => JValue::Bool(u8::from(*b)),
            })
            .collect();
        // SAFETY: `class` is a global reference to the `Bridge` class, created from the class Kotlin passed to `start`.
        let class = unsafe { JClass::from_raw(self.class.as_obj().as_raw()) };
        let _ = env.call_static_method(&class, method, sig, &values);
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
    }
}

enum JObjectOrBool<'a> {
    Obj(JObject<'a>),
    Bool(bool),
}

impl Notifier for JavaNotifier {
    fn result(&self, call_id: &str, ok: bool, json: &str) {
        self.call("onResult", "(Ljava/lang/String;ZLjava/lang/String;)V", |env| {
            Some(vec![
                JObjectOrBool::Obj(env.new_string(call_id).ok()?.into()),
                JObjectOrBool::Bool(ok),
                JObjectOrBool::Obj(env.new_string(json).ok()?.into()),
            ])
        });
    }

    fn event(&self, name: &str, json: &str) {
        self.call("onEvent", "(Ljava/lang/String;Ljava/lang/String;)V", |env| {
            Some(vec![
                JObjectOrBool::Obj(env.new_string(name).ok()?.into()),
                JObjectOrBool::Obj(env.new_string(json).ok()?.into()),
            ])
        });
    }
}

fn text(env: &mut JNIEnv, s: &JString) -> Option<String> {
    if s.as_raw().is_null() {
        return None;
    }
    env.get_string(s).ok().map(Into::into)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_nova_android_Bridge_start(
    mut env: JNIEnv,
    class: JClass,
    data_dir: JString,
    downloads_dir: JString,
    native_lib_dir: JString,
) -> jboolean {
    let started = catch_unwind(AssertUnwindSafe(|| {
        if BRIDGE.get().is_some() {
            return true;
        }
        let (Some(data), Some(dl)) = (text(&mut env, &data_dir), text(&mut env, &downloads_dir)) else {
            return false;
        };
        let (Ok(vm), Ok(class)) = (env.get_java_vm(), env.new_global_ref(&class)) else {
            return false;
        };
        let notifier: Arc<dyn Notifier> = Arc::new(JavaNotifier { vm, class });
        let libs = text(&mut env, &native_lib_dir).filter(|d| !d.is_empty()).map(Into::into);
        match Bridge::start_in(data.into(), dl.into(), notifier, libs) {
            Ok(b) => BRIDGE.set(b).is_ok(),
            Err(_) => false,
        }
    }))
    .unwrap_or(false);
    if started { JNI_TRUE } else { JNI_FALSE }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_nova_android_Bridge_invoke(
    mut env: JNIEnv,
    _class: JClass,
    call_id: JString,
    cmd: JString,
    args_json: JString,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let (Some(id), Some(cmd)) = (text(&mut env, &call_id), text(&mut env, &cmd)) else { return };
        let args = text(&mut env, &args_json).unwrap_or_default();
        if let Some(b) = BRIDGE.get() {
            b.invoke(id, cmd, &args);
        }
    }));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_nova_android_Bridge_resumeInterrupted(_env: JNIEnv, _class: JClass) -> jni::sys::jint {
    catch_unwind(|| BRIDGE.get().map_or(0, |b| i32::try_from(b.resume_interrupted()).unwrap_or(0))).unwrap_or(0)
}
