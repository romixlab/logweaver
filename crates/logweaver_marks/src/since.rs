//! Spans recorded once, at their end, from a start taken before it was known whether they matter.

use std::marker::PhantomData;

use exact_units::Nanos;

use crate::callsite::{Callsite, Interest, MarkKind};
use crate::clock::now;
use crate::counts::count_overlapped;
use crate::mark::{Marker, Nest, Open, close_span_at, enabled};
use crate::thread::{self, Place};

/// The start of a stretch in which its thread is blocked, taken by [`since`]: [`Since::end`] records the stretch as a
/// span, and dropping it records nothing.
///
/// It stays on its thread.
#[derive(Debug)]
#[must_use = "a stretch is recorded by `end` or `end_past`, and by neither when dropped"]
pub struct Since {
    begun: Option<Begun>,
    _not_send: PhantomData<*const ()>,
}

/// A stretch begun while marks of its callsite may be recorded.
#[derive(Debug)]
struct Begun {
    callsite: &'static Callsite,
    start: Nanos<u64>,
    /// Where its thread stood among its marks at the start.
    place: Place,
}

/// Takes the start of a stretch in which this thread is blocked, to record it as a span of `callsite` once it is over.
///
/// For a wait that is worth a mark only when it was long, such as one for a lock: a span opened before it would be
/// recorded however short it was. Call it only once the thread has to wait, so that no wait costs nothing.
///
/// Off, it costs what [`span`](fn@crate::span) costs and reads no clock.
///
/// ```
/// use std::sync::{Mutex, TryLockError};
///
/// use exact_units::Nanos;
/// use logweaver_marks::{ArgKind, Callsite, Field};
///
/// static WAIT: Callsite = Callsite::span("store.lock.wait").with_fields(&[Field::new("lock", ArgKind::Str)]);
///
/// static RUNS: Mutex<u32> = Mutex::new(7);
///
/// let held = match RUNS.try_lock() {
///     Ok(held) => held,
///     Err(TryLockError::Poisoned(e)) => return Err(e.into()),
///     Err(TryLockError::WouldBlock) => {
///         let wait = logweaver_marks::since(&WAIT);
///         let held = RUNS.lock()?;
///         wait.end_past(Nanos::new(10_000), |wait| {
///             wait.str(0, "runs");
///         });
///         held
///     }
/// };
/// # assert_eq!(*held, 7);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # Panics
///
/// When `callsite` is an instant's callsite, in debug builds.
#[inline]
pub fn since(callsite: &'static Callsite) -> Since {
    debug_assert!(callsite.kind() == MarkKind::Span, "since() takes a span's callsite");
    Since {
        begun: if enabled(callsite) { begin(callsite) } else { None },
        _not_send: PhantomData,
    }
}

/// Takes the start while marks of `callsite` may be on: out of line, so one that is off stays a load and a branch.
#[inline(never)]
fn begin(callsite: &'static Callsite) -> Option<Begun> {
    if callsite.interest() == Interest::Off || thread::suppressed() {
        return None;
    }
    Some(Begun {
        callsite,
        // Before `start` is read, as it registers the thread
        place: thread::place(),
        start: now(),
    })
}

impl Since {
    /// Ends the stretch now and records it as a span, its arguments and cause set by `set`, which is called only while
    /// the span is recorded.
    ///
    /// The thread made no mark and ended no span since the start: it was blocked. A stretch that breaks this would
    /// overlap a span of its thread, so it is not recorded and `set` is not called. It is counted
    /// ([`crate::Counts::overlapped`]).
    #[inline]
    pub fn end(self, set: impl FnOnce(&mut Marker)) {
        self.end_past(Nanos::new(0), set);
    }

    /// The same as [`Since::end`] for a stretch of `least` or longer; a shorter one is left out and not counted.
    #[inline]
    pub fn end_past(self, least: Nanos<u64>, set: impl FnOnce(&mut Marker)) {
        if let Some(begun) = self.begun {
            record(&begun, least, set);
        }
    }

    /// Whether the start was taken: false while the filter does not select the callsite or the thread holds a
    /// suppress guard.
    pub const fn is_on(&self) -> bool {
        self.begun.is_some()
    }
}

/// Records the stretch, out of line as [`begin`] is.
#[inline(never)]
fn record(begun: &Begun, least: Nanos<u64>, set: impl FnOnce(&mut Marker)) {
    let end = now();
    if end.get().saturating_sub(begun.start.get()) < least.get() {
        return;
    }
    if thread::place() != begun.place {
        count_overlapped();
        return;
    }
    let mut marker = Marker {
        open: Open::begun(begun.callsite, Nest::Enter, || begun.start),
    };
    if marker.is_on() {
        set(&mut marker);
    }
    if let Some(open) = &mut marker.open {
        close_span_at(open, end);
        open.args.free();
    }
}
