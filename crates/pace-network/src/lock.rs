//! A lock that one panic does not break for everyone after it.
//!
//! A `std` mutex is poisoned when a thread panics holding it, and
//! `lock().unwrap()` then panics in every thread that takes it next. In the
//! phone apps that turns one bug on a session's thread into a crash of the
//! whole app at the next tap, since a panic in a call from Swift or Kotlin
//! ends the app. What these locks guard is a session's or a transfer's
//! state, which the panic's own report already names as suspect, so the
//! next caller takes it as it was left.

use std::sync::{Mutex, MutexGuard, PoisonError};

pub trait Locked<T: ?Sized> {
    /// The guard, whether or not a thread panicked holding it.
    fn locked(&self) -> MutexGuard<'_, T>;
}

impl<T: ?Sized> Locked<T> for Mutex<T> {
    fn locked(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
