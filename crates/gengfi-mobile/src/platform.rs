//! What only Android can do, asked of the Java activity through JNI. On other
//! systems (the desktop preview) these do nothing or have a simple stand-in.

/// What the phone's keyboard wrote in the hidden text field of the activity.
#[derive(Debug, PartialEq)]
pub struct Typed {
    pub text: String,
    /// How many characters are before the caret.
    pub caret: usize,
    /// "Enter" was pressed.
    pub entered: bool,
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
impl Typed {
    /// Reads the answer of `MainActivity.typed`: Java counts the caret's
    /// place in UTF-16 units.
    fn read(said: &str) -> Option<Self> {
        let (caret, rest) = said.split_once('\n')?;
        let (entered, text) = rest.split_once('\n')?;
        let mut units = caret.parse::<usize>().ok()?;
        let before = text.chars().take_while(|c| {
            let fits = units >= c.len_utf16();
            units = units.saturating_sub(c.len_utf16());
            fits
        });
        Some(Self { caret: before.count(), entered: entered == "1", text: text.to_owned() })
    }
}

#[cfg(target_os = "android")]
mod imp {
    use jni::JavaVM;
    use jni::objects::{JObject, JString, JValue};

    use std::sync::Mutex;
    use std::sync::atomic::{AtomicPtr, Ordering};

    /// The MainActivity (ndk-context's context is the Application, which has
    /// none of our methods). Set at each `android_main`.
    static ACTIVITY: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());

    pub fn set_activity(ptr: *mut std::ffi::c_void) {
        ACTIVITY.store(ptr, Ordering::Release);
    }

    /// The interface, to draw again when Java says that something happened.
    static SCREEN: Mutex<Option<egui::Context>> = Mutex::new(None);

    extern "system" fn wake(_env: jni::JNIEnv<'_>, _class: jni::objects::JClass<'_>) {
        if let Some(ctx) = SCREEN.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            ctx.request_repaint();
        }
    }

    /// Java may wake `ctx` from now on.
    pub fn set_screen(ctx: &egui::Context) {
        *SCREEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(ctx.clone());
        with_activity(|env, a| {
            let class = env.get_object_class(a)?;
            let method =
                jni::NativeMethod { name: "wake".into(), sig: "()V".into(), fn_ptr: wake as *mut std::ffi::c_void };
            env.register_native_methods(class, &[method])
        });
    }

    /// Opens the keyboard on `text` (see [`super::Typed`]).
    pub fn start_typing(text: &str, caret: usize, secret: bool, longest: usize) {
        with_activity(|env, a| {
            let t = env.new_string(text)?;
            let units = text.chars().take(caret).map(char::len_utf16).sum::<usize>();
            env.call_method(
                a,
                "startTyping",
                "(Ljava/lang/String;IZI)V",
                &[
                    JValue::Object(&t),
                    JValue::Int(units as i32),
                    JValue::Bool(secret.into()),
                    JValue::Int(longest.min(10_000) as i32),
                ],
            )
            .map(|_| ())
        });
    }

    fn text_of(method: &str) -> Option<String> {
        with_activity(|env, a| {
            let s = env.call_method(a, method, "()Ljava/lang/String;", &[])?.l()?;
            if s.is_null() {
                return Ok(None);
            }
            env.get_string(&JString::from(s)).map(|s| Some(String::from(s)))
        })
        .flatten()
    }

    /// The text another app shared to Geng-fi, once.
    pub fn take_shared() -> Option<String> {
        text_of("takeShared")
    }

    /// The text that was copied last.
    pub fn clipboard() -> Option<String> {
        text_of("clipboard")
    }

    pub fn stop_typing() {
        call_void("stopTyping", "()V", &[]);
    }

    /// What was typed since the last call, if anything.
    pub fn typed() -> Option<super::Typed> {
        text_of("typed").and_then(|said| super::Typed::read(&said))
    }

    /// The activity `ptr` is gone (the music may go on without it). Another
    /// one may have taken its place already.
    pub fn clear_activity(ptr: *mut std::ffi::c_void) {
        let _ = ACTIVITY.compare_exchange(ptr, std::ptr::null_mut(), Ordering::AcqRel, Ordering::Relaxed);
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

    /// What the bars and the camera take of the screen, in pixels: top,
    /// bottom, left, right; and the keyboard, from the bottom.
    pub fn insets() -> [i32; 5] {
        with_activity(|env, a| {
            let arr = jni::objects::JIntArray::from(env.call_method(a, "insets", "()[I", &[])?.l()?);
            let mut out = [0i32; 5];
            env.get_int_array_region(&arr, 0, &mut out)?;
            Ok(out)
        })
        .unwrap_or_default()
    }

    /// The text size chosen in Android's settings (1: the usual one).
    pub fn font_scale() -> f32 {
        with_activity(|env, a| env.call_method(a, "fontScale", "()F", &[])?.f()).unwrap_or(1.0)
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
    pub fn insets() -> [i32; 5] {
        [0; 5]
    }
    pub fn set_screen(_ctx: &egui::Context) {}
    pub fn stop_typing() {}
    pub fn take_shared() -> Option<String> {
        None
    }
    pub fn clipboard() -> Option<String> {
        None
    }
    pub fn font_scale() -> f32 {
        1.0
    }
    pub fn set_activity(_ptr: *mut std::ffi::c_void) {}
    pub fn clear_activity(_ptr: *mut std::ffi::c_void) {}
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

#[cfg(test)]
mod tests {
    use super::Typed;

    #[test]
    fn what_was_typed_is_read_with_its_caret() {
        let read = |said| Typed::read(said).unwrap();
        assert_eq!(read("3\n0\nété"), Typed { text: "été".into(), caret: 3, entered: false });
        // An emoji counts for two in Java.
        assert_eq!(read("3\n1\n🎵ab"), Typed { text: "🎵ab".into(), caret: 2, entered: true });
        assert_eq!(read("0\n0\n").text, "");
        assert_eq!(Typed::read("nonsense"), None);
    }
}
