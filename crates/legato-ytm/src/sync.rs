//! Poison-free wrappers over `std::sync` locks (parking_lot-like API).
//!
//! `parking_lot` is deliberately not used: on the x86_64-pc-windows-gnu toolchain of
//! this project, linking `parking_lot_core` (raw-dylib `kernel32.dll` imports via
//! `windows-link`) together with `windows-sys` 0.61 makes GNU ld emit orphaned
//! import thunks and the binaries crash at startup (see the crate report).

use std::sync::{MutexGuard, RwLockReadGuard, RwLockWriteGuard};

/// Mutex whose `lock` ignores poisoning (a panic while holding the lock leaves
/// the data usable; all protected state here stays consistent between statements).
#[derive(Debug, Default)]
pub struct Mutex<T>(std::sync::Mutex<T>);

impl<T> Mutex<T> {
    /// Wraps `value`.
    pub const fn new(value: T) -> Self {
        Self(std::sync::Mutex::new(value))
    }

    /// Locks, recovering from poisoning.
    pub fn lock(&self) -> MutexGuard<'_, T> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Reader-writer lock ignoring poisoning.
#[derive(Debug, Default)]
pub struct RwLock<T>(std::sync::RwLock<T>);

impl<T> RwLock<T> {
    /// Wraps `value`.
    pub const fn new(value: T) -> Self {
        Self(std::sync::RwLock::new(value))
    }

    /// Shared access.
    pub fn read(&self) -> RwLockReadGuard<'_, T> {
        self.0.read().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Exclusive access.
    pub fn write(&self) -> RwLockWriteGuard<'_, T> {
        self.0.write().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}
