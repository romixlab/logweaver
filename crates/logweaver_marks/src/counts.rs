//! What the marks of this process lost: counters every thread adds to on its cold paths.

use std::sync::atomic::{AtomicU64, Ordering};

use exact_units::{Count, units};

static DROPPED: AtomicU64 = AtomicU64::new(0);
static ARGS_LOST: AtomicU64 = AtomicU64::new(0);
static UNREGISTERED: AtomicU64 = AtomicU64::new(0);
static UNLISTED: AtomicU64 = AtomicU64::new(0);
static UNTRACED: AtomicU64 = AtomicU64::new(0);
static OVERLAPPED: AtomicU64 = AtomicU64::new(0);

#[cold]
pub(crate) fn count_dropped() {
    DROPPED.fetch_add(1, Ordering::Relaxed);
}

#[cold]
pub(crate) fn count_args_lost() {
    ARGS_LOST.fetch_add(1, Ordering::Relaxed);
}

#[cold]
pub(crate) fn count_unregistered() {
    UNREGISTERED.fetch_add(1, Ordering::Relaxed);
}

#[cold]
pub(crate) fn count_unlisted() {
    UNLISTED.fetch_add(1, Ordering::Relaxed);
}

#[cold]
pub(crate) fn count_untraced() {
    UNTRACED.fetch_add(1, Ordering::Relaxed);
}

#[cold]
pub(crate) fn count_overlapped() {
    OVERLAPPED.fetch_add(1, Ordering::Relaxed);
}

/// What the marks of this process lost since it started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Counts {
    /// Records dropped on a full thread buffer, or made after their thread's buffer was gone.
    pub dropped: Count<units::Record, u64>,
    /// Arguments cut or left out of their mark: past its room of bytes ([`crate::ARGS_MAX`],
    /// [`crate::ARGS_WIDE_MAX`]) or a field past [`crate::FIELDS_MAX`].
    pub args_lost: Count<units::Item, u64>,
    /// Marks not recorded because [`crate::CALLSITES_MAX`] callsites were registered before theirs.
    pub unregistered: Count<units::Record, u64>,
    /// Async spans not listed while open ([`crate::open_spans`]), past [`crate::OPEN_SPANS_MAX`] of one thread; their
    /// records are made as any other.
    pub unlisted: Count<units::Record, u64>,
    /// Spans that record no trace although one was set or handed on, and polls of async spans that left their
    /// thread out of their trace: [`crate::trace::TRACES_NESTED_MAX`] traces were open on the thread.
    pub untraced: Count<units::Record, u64>,
    /// Stretches ended by [`crate::Since::end`] and not recorded, because their thread made a mark or ended a span
    /// since their start.
    pub overlapped: Count<units::Record, u64>,
}

/// What the marks of this process lost since it started.
pub fn counts() -> Counts {
    Counts {
        dropped: Count::new(DROPPED.load(Ordering::Relaxed)),
        args_lost: Count::new(ARGS_LOST.load(Ordering::Relaxed)),
        unregistered: Count::new(UNREGISTERED.load(Ordering::Relaxed)),
        unlisted: Count::new(UNLISTED.load(Ordering::Relaxed)),
        untraced: Count::new(UNTRACED.load(Ordering::Relaxed)),
        overlapped: Count::new(OVERLAPPED.load(Ordering::Relaxed)),
    }
}
