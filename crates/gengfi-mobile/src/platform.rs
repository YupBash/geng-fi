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
        let mut env = vm.attach_current_thread_permanently().ok()?;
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

    /// Opens Android's installer on `files/update.apk`.
    pub fn install_update() {
        call_void("installUpdate", "()V", &[]);
    }

    /// Opens Android's picture picker (see `playlists::Mine::picked`).
    pub fn pick_cover() {
        call_void("pickCover", "()V", &[]);
    }

    /// Whether the app may read the phone's music files.
    pub fn has_music_access() -> bool {
        with_activity(|env, a| env.call_method(a, "hasMusicAccess", "()Z", &[])?.z()).unwrap_or(false)
    }

    /// Shows Android's question to read the phone's music files.
    pub fn ask_music_access() {
        call_void("askMusicAccess", "()V", &[]);
    }

    /// The phone's Music and Download folders (full paths).
    pub fn music_dirs() -> Vec<std::path::PathBuf> {
        with_activity(|env, a| {
            let s = env.call_method(a, "musicDirs", "()Ljava/lang/String;", &[])?.l()?;
            env.get_string(&JString::from(s)).map(String::from)
        })
        .map(|s| s.lines().filter(|l| !l.is_empty()).map(std::path::PathBuf::from).collect())
        .unwrap_or_default()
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
    pub fn language() -> Option<String> {
        std::env::var("LANG").ok().map(|l| l.chars().take(2).collect())
    }
    pub fn take_back() -> bool {
        false
    }
    pub fn leave() {}
    pub fn insets() -> (i32, i32) {
        (0, 0)
    }
    pub fn set_activity(_ptr: *mut std::ffi::c_void) {}
    pub fn start_login() {}
    pub fn clear_login() {}
    pub fn start_playback(_base: &str, _token: &str) {}
    pub fn install_update() {}
    pub fn pick_cover() {}
    pub fn open_url(_url: &str) {}
    /// Desktop preview: the user's Music folder.
    pub fn has_music_access() -> bool {
        true
    }
    pub fn ask_music_access() {}
    pub fn music_dirs() -> Vec<std::path::PathBuf> {
        std::env::var_os("HOME").map(|h| vec![std::path::PathBuf::from(h).join("Music")]).unwrap_or_default()
    }
}

pub use imp::*;
