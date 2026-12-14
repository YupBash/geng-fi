//! The macOS app itself: hiding it when its window is closed (the music goes
//! on, the Dock icon brings it back), showing it again, and running something
//! before it quits. No-ops elsewhere.
//!
//! AppKit only works on the main thread: everything here is queued there
//! (`DispatchQueue::main`), so it can be called from any thread. Nothing
//! waits for the main thread, which may itself be waiting for the caller.

/// Runs `work` on the main thread, later (macOS); not at all elsewhere.
#[cfg(target_os = "macos")]
pub(crate) fn on_main(work: impl FnOnce() + Send + 'static) {
    dispatch2::DispatchQueue::main().exec_async(work);
}

/// Hides the app (like Cmd+H): its windows go, the Dock icon stays and
/// clicking it brings them back.
pub fn hide() {
    #[cfg(target_os = "macos")]
    on_main(|| {
        if let Some(mtm) = objc2::MainThreadMarker::new() {
            objc2_app_kit::NSApplication::sharedApplication(mtm).hide(None);
        }
    });
}

/// Shows the app again and brings it to the front.
pub fn show() {
    #[cfg(target_os = "macos")]
    on_main(|| {
        if let Some(mtm) = objc2::MainThreadMarker::new() {
            let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
            app.unhide(None);
            #[allow(deprecated)]
            app.activateIgnoringOtherApps(true);
        }
    });
}

/// Calls `work` on the main thread when the app is about to quit (Cmd+Q, the
/// Dock's Quit, logging out): AppKit ends the process right after, so this
/// is the last moment to save. Call it once, from the main thread, early.
pub fn on_terminate(work: impl Fn() + 'static) {
    #[cfg(target_os = "macos")]
    {
        use objc2_foundation::{NSNotification, NSNotificationCenter, NSString};
        let block = block2::RcBlock::new(move |_: std::ptr::NonNull<NSNotification>| work());
        let name = NSString::from_str("NSApplicationWillTerminateNotification");
        // SAFETY: a plain observer block; the token lives as long as the app.
        let token = unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(&name),
                None,
                None,
                &block,
            )
        };
        std::mem::forget(token);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = work;
}
