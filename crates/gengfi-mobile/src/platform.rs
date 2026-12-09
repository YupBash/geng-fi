//! What only Android can do, asked of the Java activity through JNI. On other
//! systems (the desktop preview) these do nothing or have a simple stand-in.

#[cfg(target_os = "android")]
mod imp {
    use jni::JavaVM;
    use jni::objects::{JObject, JString, JValue};

    use std::sync::atomic::{AtomicPtr, Ordering};

    /// The MainActivity (ndk-context's context is the Application, which has
    /// none of our methods). Set at each `android_main`.
    static ACTIVITY: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());

    pub fn set_activity(ptr: *mut std::ffi::c_void) {
        ACTIVITY.store(ptr, Ordering::Release);
    }

    fn with_activity<R>(f: impl FnOnce(&mut jni::JNIEnv<'_>, &JObject<'_>) -> jni::errors::Result<R>) -> Option<R> {
        let ptr = ACTIVITY.load(Ordering::Acquire);
        if ptr.is_null() {
            return None;
        }
        let ctx = ndk_context::android_context();
        // SAFETY: the VM pointer comes from android-activity.
        let vm = unsafe { JavaVM::from_raw(ctx.vm().cast()) }.ok()?;
        let mut env = vm.attach_current_thread().ok()?;
        // SAFETY: a global reference held by the AndroidApp for as long as it runs.
        let activity = unsafe { JObject::from_raw(ptr.cast()) };
        let out = f(&mut env, &activity);
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_describe();
            let _ = env.exception_clear();
        }
        if let Err(e) = &out {
            log::warn!("JNI: {e}");
        }
        out.ok()
    }

    fn call_void(name: &str, sig: &str, args: &[JValue<'_, '_>]) {
        with_activity(|env, a| env.call_method(a, name, sig, args).map(|_| ()));
    }

    pub fn language() -> Option<String> {
        with_activity(|env, a| {
            let s = env.call_method(a, "language", "()Ljava/lang/String;", &[])?.l()?;
            env.get_string(&JString::from(s)).map(String::from)
        })
    }

    pub fn ask_text(title: &str, initial: &str, ok: &str, cancel: &str) {
        with_activity(|env, a| {
            let args = [title, initial, ok, cancel].map(|t| env.new_string(t));
            let [t, i, o, c] = args;
            let (t, i, o, c) = (t?, i?, o?, c?);
            env.call_method(
                a,
                "askText",
                "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V",
                &[JValue::Object(&t), JValue::Object(&i), JValue::Object(&o), JValue::Object(&c)],
            )
            .map(|_| ())
        });
    }

    pub fn take_text() -> Option<String> {
        with_activity(|env, a| {
            let class = env.get_object_class(a)?;
            let s = env.call_static_method(class, "takeText", "()Ljava/lang/String;", &[])?.l()?;
            if s.is_null() {
                return Ok(None);
            }
            env.get_string(&JString::from(s)).map(|s| Some(String::from(s)))
        })
        .flatten()
    }

    pub fn take_back() -> bool {
        with_activity(|env, a| {
            let class = env.get_object_class(a)?;
            env.call_static_method(class, "takeBack", "()Z", &[])?.z()
        })
        .unwrap_or(false)
    }

    pub fn leave() {
        call_void("leave", "()V", &[]);
    }

    /// Status and navigation bar heights, in pixels.
    pub fn insets() -> (i32, i32) {
        with_activity(|env, a| {
            let arr = jni::objects::JIntArray::from(env.call_method(a, "insets", "()[I", &[])?.l()?);
            let mut out = [0i32; 2];
            env.get_int_array_region(&arr, 0, &mut out)?;
            Ok((out[0], out[1]))
        })
        .unwrap_or((0, 0))
    }

    pub fn keep_screen_on(on: bool) {
        call_void("keepScreenOn", "(Z)V", &[JValue::Bool(on.into())]);
    }

    pub fn start_login() {
        call_void("startLogin", "()V", &[]);
    }

    pub fn clear_login() {
        call_void("clearLogin", "()V", &[]);
    }

    pub fn start_playback(base: &str, token: &str) {
        with_activity(|env, a| {
            let (b, t) = (env.new_string(base)?, env.new_string(token)?);
            env.call_method(
                a,
                "startPlayback",
                "(Ljava/lang/String;Ljava/lang/String;)V",
                &[JValue::Object(&b), JValue::Object(&t)],
            )
            .map(|_| ())
        });
    }

    pub fn open_url(url: &str) {
        with_activity(|env, a| {
            let u = env.new_string(url)?;
            env.call_method(a, "openUrl", "(Ljava/lang/String;)V", &[JValue::Object(&u)]).map(|_| ())
        });
    }
}

#[cfg(not(target_os = "android"))]
mod imp {
    use parking_lot::Mutex;

    static TYPED: Mutex<Option<String>> = Mutex::new(None);

    pub fn language() -> Option<String> {
        std::env::var("LANG").ok().map(|l| l.chars().take(2).collect())
    }
    /// Preview: answers with the `GENGFI_PREVIEW_TEXT` variable (or nothing).
    pub fn ask_text(_title: &str, _initial: &str, _ok: &str, _cancel: &str) {
        *TYPED.lock() = std::env::var("GENGFI_PREVIEW_TEXT").ok();
    }
    pub fn take_text() -> Option<String> {
        TYPED.lock().take()
    }
    pub fn take_back() -> bool {
        false
    }
    pub fn leave() {}
    pub fn insets() -> (i32, i32) {
        (0, 0)
    }
    pub fn set_activity(_ptr: *mut std::ffi::c_void) {}
    pub fn keep_screen_on(_on: bool) {}
    pub fn start_login() {}
    pub fn clear_login() {}
    pub fn start_playback(_base: &str, _token: &str) {}
    pub fn open_url(_url: &str) {}
}

pub use imp::*;
