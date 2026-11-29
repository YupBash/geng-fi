//! A non-poisoning `Mutex` over `std::sync::Mutex`.
//!
//! This crate deliberately avoids `parking_lot`: parking_lot_core 0.10 imports
//! kernel32 through `raw-dylib`, which on this `windows-gnu` toolchain can
//! corrupt the import table of the final binary (see `ffi.rs`).

/// Mutex whose `lock` ignores poisoning (a panicking holder cannot leave the
/// small values guarded here in an invalid state).
#[derive(Debug, Default)]
pub(crate) struct Mutex<T>(std::sync::Mutex<T>);

impl<T> Mutex<T> {
    pub(crate) fn new(value: T) -> Self {
        Self(std::sync::Mutex::new(value))
    }

    pub(crate) fn lock(&self) -> std::sync::MutexGuard<'_, T> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}
