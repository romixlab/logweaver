//! The locks of the marks: each a `Mutex` that no code panics under.

use std::sync::{Mutex, MutexGuard};

/// Locks `m`.
///
/// # Panics
///
/// When a thread panicked while holding it. No code under the marks' locks panics, so that means a broken invariant.
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    #[expect(
        clippy::expect_used,
        reason = "a poisoned lock panics: no code under the marks' locks can panic"
    )]
    m.lock().expect("no thread panics while it holds a lock of the marks")
}
