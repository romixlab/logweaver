//! Async spans as saved: a finished one on an async lane, and one still open on the run's state track.

use shrink_wrap::prelude::*;

#[cfg(feature = "std")]
use crate::MarkItemOwned;
use crate::{MarkItem, ThreadId, Tick};

/// How an async span came to its end.
#[derive_shrink_wrap(
    borrowed,
    owned(feature = "std"),
    derive(Clone, Copy, Debug, PartialEq, Eq, Hash),
    ww_repr = u4
)]
pub enum AsyncEnd {
    /// Its work said it was done.
    Ended,
    /// Its guard was dropped before that: a future was cancelled, the code returned early or panicked.
    Dropped,
    /// It had no end: it was still open when the run was finished.
    Open,
}

/// An async span as an item of one of the run's async lanes.
///
/// Such a span belongs to no thread: it may start on one and end on another, so it lies on a lane of its own and not
/// among a thread's spans. The item's start and end are the span's.
#[derive_shrink_wrap(owned(feature = "std"), derive(Clone, Debug, PartialEq, Eq))]
pub struct AsyncMarkItem<'i> {
    /// The thread that opened it: with the mark's number, its [`crate::MarkId`].
    pub thread: ThreadId,
    /// How it came to its end.
    pub end: AsyncEnd,
    /// Its callsite, number, cause and arguments.
    pub mark: MarkItem<'i>,
}

/// An async span that is still open, as the value of its key on the run's track of open spans.
///
/// The key is deleted when the span ends. After a crash of the process, the keys left name the work it was waiting
/// for.
#[derive_shrink_wrap(owned(feature = "std"), derive(Clone, Debug, PartialEq, Eq))]
pub struct OpenSpanItem<'i> {
    /// When it started, in ticks of the clock its async lane will be on.
    pub start: Tick,
    /// The thread that opened it.
    pub thread: ThreadId,
    /// Its callsite, number and cause, and the arguments it was opened with.
    pub mark: MarkItem<'i>,
}
